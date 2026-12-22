//! What this program is asked on its own machine: how its services stand, and
//! to end.
//!
//! It listens on a socket in its own folder, `own/ask`, which nobody but root
//! and the user it runs as can open. So none of this is asked over the
//! network.
//!
//! A question is one line of JSON, and so is its answer.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::process::{Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::keeper::{Keeper, Stands};

/// The socket's name in the program's own folder.
const SOCKET: &str = "ask";
/// The longest line of a question or an answer.
const MAX_LINE: u64 = 64 * 1024;
/// How long whoever connects may take to ask.
const ASKING: Duration = Duration::from_secs(5);

/// What it is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// How it stands: [`Answer::Now`].
    Standing,
    /// To end, and its services with it.
    End,
}

/// What it says to that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// How it stands.
    Now(Now),
    /// It is done.
    Done(String),
    /// It is not done, and why.
    Failed(String),
}

/// How the program and its services stand.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Now {
    /// Whether the gateway has this program, so that setup reaches it.
    pub registered: bool,
    /// Each service it can run.
    pub services: Vec<Stands>,
}

/// Where the program is asked.
#[derive(Debug)]
pub struct Desk {
    keeper: Arc<Keeper>,
    registered: AtomicBool,
}

/// Where the program is, and what it was started with.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Its own folder in the state.
    pub own: PathBuf,
    /// Its file.
    pub program: PathBuf,
    /// Its configuration.
    pub config: PathBuf,
}

/// The task that listens. It ends with this, and the socket goes.
#[derive(Debug)]
pub struct Listening {
    at: PathBuf,
    task: JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.at);
    }
}

impl Desk {
    /// Where the program is asked, which `keeper` keeps the services of.
    pub fn new(keeper: Arc<Keeper>) -> Arc<Desk> {
        Arc::new(Desk {
            keeper,
            registered: AtomicBool::new(false),
        })
    }

    /// Begins to listen in the program's own folder. The state is this
    /// program's alone by now, so a socket that is there is one that an
    /// earlier program left.
    pub fn listen(self: &Arc<Desk>, own: &Path) -> Result<Listening, String> {
        let at = own.join(SOCKET);
        let said = |e: io::Error| format!("{}: {e}", at.display());
        match std::fs::remove_file(&at) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(said(e)),
            _ => {}
        }
        let listener = UnixListener::bind(&at).map_err(said)?;
        let desk = self.clone();
        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => drop(tokio::spawn(desk.clone().answer(stream))),
                    // Too many files open, say. It may pass.
                    Err(_) => sleep(Duration::from_secs(1)).await,
                }
            }
        });
        Ok(Listening { at, task })
    }

    /// Says whether the gateway has this program.
    pub fn registered(&self, is: bool) {
        self.registered.store(is, Ordering::Relaxed);
    }

    fn now(&self) -> Now {
        Now {
            registered: self.registered.load(Ordering::Relaxed),
            services: self.keeper.stand(),
        }
    }

    async fn answer(self: Arc<Desk>, stream: UnixStream) {
        let (from, mut to) = stream.into_split();
        let mut line = String::new();
        let mut from = BufReader::new(from.take(MAX_LINE));
        if !matches!(timeout(ASKING, from.read_line(&mut line)).await, Ok(Ok(_))) {
            return;
        }
        let answer = match serde_json::from_str(&line) {
            Ok(Ask::Standing) => Answer::Now(self.now()),
            Ok(Ask::End) => {
                say(&mut to, &Answer::Done("it is ending".into())).await;
                return end();
            }
            Err(e) => Answer::Failed(format!("what was asked is not known here: {e}")),
        };
        say(&mut to, &answer).await;
    }
}

/// Ends this program as a machine that shuts down does.
fn end() {
    let _ = kill_process(getpid(), Signal::TERM);
}

/// Says one thing to who asked. They may have gone, which changes nothing.
async fn say(to: &mut (impl AsyncWriteExt + Unpin), answer: &Answer) {
    let mut line = serde_json::to_vec(answer).expect("text and numbers");
    line.push(b'\n');
    let _ = to.write_all(&line).await;
}

/// Asks the program whose own folder is `own`, and gives its answer; nothing,
/// if none runs.
pub async fn ask(own: &Path, ask: &Ask) -> Result<Option<Answer>, String> {
    let at = own.join(SOCKET);
    let lost = |e: io::Error| format!("{}: {e}", at.display());
    let stream = match UnixStream::connect(&at).await {
        Ok(stream) => stream,
        // The second is what one that was killed leaves.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(lost(e)),
    };
    let (from, mut to) = stream.into_split();
    let mut line = serde_json::to_vec(ask).expect("text and numbers");
    line.push(b'\n');
    to.write_all(&line).await.map_err(lost)?;
    let mut line = String::new();
    let mut from = BufReader::new(from.take(MAX_LINE));
    if from.read_line(&mut line).await.map_err(lost)? == 0 {
        return Err("it went before it had answered".into());
    }
    let answer = serde_json::from_str(&line).map_err(|e| format!("its answer: {e}"))?;
    Ok(Some(answer))
}

/// How the program whose own folder is `own` stands, if one runs.
pub async fn standing(own: &Path) -> Result<Option<Now>, String> {
    match timeout(ASKING, ask(own, &Ask::Standing)).await {
        Err(_) => Err(format!("no answer in {} s", ASKING.as_secs())),
        Ok(Ok(Some(Answer::Now(now)))) => Ok(Some(now)),
        Ok(Ok(None)) => Ok(None),
        Ok(Ok(Some(other))) => Err(format!("it answers {other:?}")),
        Ok(Err(e)) => Err(e),
    }
}
