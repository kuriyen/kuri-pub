//! What the process of one service does.
//!
//! It is this same program, started with [`AS_SERVICE`] and nothing else, as
//! the user the service runs as. On its standard input it is told, in one
//! line, which service it is ([`Told`]). That stays open for as long as the
//! program that started it is there. Once it closes, the service ends by
//! itself: so it is told to stop without a signal, which another user's
//! process could not be sent, and it does not outlive a program that was
//! killed and hold the store against the next one.

use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kuri_pub_client::resident;
use kuri_pub_depot::{Depot, DepotService};
use rustix::process::{Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};

use crate::config::Settings;

/// The one argument a service's process has.
pub const AS_SERVICE: &str = "--as-service";

/// The gateway's address in a service's folder. It is there once the service
/// has paired.
pub const GATEWAY: &str = "gateway";
/// A ticket that waits in a service's folder until it has paired.
pub const TICKET: &str = "gateway.ticket";
/// The key a service is known by.
pub const KEY: &str = "backend.key";

/// The longest line it reads.
const MAX_TOLD: u64 = 64 * 1024;

/// What a service's process is told.
#[derive(Clone, Serialize, Deserialize)]
pub struct Told {
    /// Its own folder, where its key and the gateway's address are.
    pub state: PathBuf,
    /// A ticket to pair with first, if it is to pair.
    pub ticket: Option<String>,
    /// Which service it is.
    pub settings: Settings,
}

/// The process of a service, from its start to its end.
pub fn main() -> Result<(), String> {
    let told = told(&mut std::io::stdin().lock())?;
    let service = async {
        end_with_the_program();
        serve(told).await
    };
    let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    threads.block_on(service)
}

/// The one line that says which service it is.
fn told(from: &mut impl BufRead) -> Result<Told, String> {
    let mut line = String::new();
    from.take(MAX_TOLD)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    // Not the parser's own words: they may quote the line, and a ticket is
    // in it.
    serde_json::from_str(&line)
        .map_err(|_| format!("{AS_SERVICE} is for this program itself, not for a person"))
}

/// Ends this process as SIGTERM does, once nobody holds its standard input.
fn end_with_the_program() {
    // Not a task: a read of the standard input cannot be given up, and the
    // runtime would wait for it at the end.
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = kill_process(getpid(), Signal::TERM);
    });
}

async fn serve(told: Told) -> Result<(), String> {
    let Told {
        state,
        ticket,
        settings,
    } = told;
    if let Some(ticket) = ticket {
        let at = state.join(TICKET);
        write_own(&at, &ticket).map_err(|e| format!("{}: {e}", at.display()))?;
    }
    match settings {
        Settings::Depot { store, share } => {
            let settings = kuri_pub_depot::Settings {
                share,
                ..Default::default()
            };
            let depot = Depot::open(&store, settings);
            let depot = depot.map_err(|e| format!("{}: {e}", store.display()))?;
            let serve = |node: kuri_link::NodeBuilder| {
                node.serve(kuri_pub::APP, DepotService(Arc::new(depot)))
            };
            resident::run_alone(&state, serve).await
        }
    }
}

/// Writes a file that no other user reads.
fn write_own(at: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(at)?;
    writeln!(file, "{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_is_told_is_not_repeated_in_an_error() {
        for line in [
            r#"{"state":"/s","ticket":"a way in","settings":{"depot":{"stor"#,
            // The parser's own words have this one in them.
            r#"{"state":"/s","settings":"a way in"}"#,
        ] {
            let e = told(&mut line.as_bytes()).err().unwrap();
            assert!(!e.contains("way in"), "{e}");
        }
        assert!(told(&mut &b""[..]).is_err());
    }
}
