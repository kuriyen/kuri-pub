//! Setup's methods for whoever runs the machine it is on, through a socket
//! in its own directory, `STATE/control`.
//!
//! The installer writes the first owner through it, and pairs their first
//! device: until then the household has no one who could ask from a device.
//! After that it is the way back in, when an owner has lost every device.
//! Only the user setup runs as can open the socket, and whoever is that user
//! can read setup's keys as well; so it asks no one who they are.
//!
//! One connection carries one request, a line of JSON, and its answer:
//!
//! ```text
//! {"method": "add_person", "args": {"person": "ana", "minor": false, "owner": true}}
//! {"ok": {"number": 1, "done": true}}
//! {"error": "name_used: ana was given to someone already"}
//! ```

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::service::Setup;

/// The socket's name in setup's directory.
pub const CONTROL: &str = "control";

/// The longest request read, and how long one may take to arrive.
const MAX_ASK: u64 = 64 * 1024;
const ASK_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    method: String,
    #[serde(default)]
    args: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Ok(serde_json::Value),
    Error(String),
}

/// The socket in the directory `state`, which this setup alone has.
pub fn listen(state: &Path) -> io::Result<UnixListener> {
    let path = state.join(CONTROL);
    // Left by a setup that was stopped short.
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Answers what comes to `listener`, for as long as it is polled.
pub async fn serve(listener: UnixListener, setup: Setup) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let setup = setup.clone();
                tokio::spawn(async move {
                    // Whoever asked may be gone. What they asked for is done.
                    let _ = answer(stream, &setup).await;
                });
            }
            Err(e) => {
                eprintln!("a request could not connect: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn answer(mut stream: UnixStream, setup: &Setup) -> io::Result<()> {
    let mut asked = Vec::new();
    let mut read = (&mut stream).take(MAX_ASK);
    tokio::time::timeout(ASK_WAIT, read.read_to_end(&mut asked)).await??;
    let answer = match serde_json::from_slice::<Ask>(&asked) {
        Err(e) => Err(format!("bad_name: not a request: {e}")),
        Ok(Ask { method, args }) => {
            let answered = setup.answer(None, &method, args).await;
            answered
                .map_err(|fault| fault.to_string())
                .and_then(|reply| serde_json::to_value(reply).map_err(|e| e.to_string()))
        }
    };
    let mut line = serde_json::to_vec(&match answer {
        Ok(reply) => Answer::Ok(reply),
        Err(why) => Answer::Error(why),
    })?;
    line.push(b'\n');
    stream.write_all(&line).await?;
    stream.shutdown().await
}

/// Asks the setup that runs with the directory `state` for `method`.
pub async fn ask(
    state: &Path,
    method: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let path = state.join(CONTROL);
    let at = |e: io::Error| format!("{}: {e}", path.display());
    let mut stream = UnixStream::connect(&path)
        .await
        .map_err(|e| format!("no setup runs with {} ({e})", state.display()))?;
    let method = method.to_owned();
    let ask = serde_json::to_vec(&Ask { method, args }).map_err(|e| e.to_string())?;
    stream.write_all(&ask).await.map_err(at)?;
    stream.shutdown().await.map_err(at)?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.map_err(at)?;
    match serde_json::from_slice(&answer) {
        Ok(Answer::Ok(reply)) => Ok(reply),
        Ok(Answer::Error(why)) => Err(why),
        Err(_) => Err("setup stopped before it answered; ask again".into()),
    }
}
