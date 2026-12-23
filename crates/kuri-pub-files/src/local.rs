//! What this program is asked on its own machine: how its services stand, to
//! end, and to let a newer one take its place ([`crate::update`]).
//!
//! It listens on a socket in its own folder, `own/ask`, which nobody but root
//! and the user it runs as can open. So none of this is asked over the
//! network, by setup neither: whoever could have this program replaced could
//! have anything run as its user.
//!
//! A question is one line of JSON, and so is each thing said in answer.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::child::GATEWAY;
use crate::folder;
use crate::keeper::{Keeper, Stands};
use crate::update::{self, Update};

/// The socket's name in the program's own folder.
const SOCKET: &str = "ask";
/// The longest line of a question or an answer.
const MAX_LINE: u64 = 64 * 1024;
/// How long whoever connects may take to ask.
const ASKING: Duration = Duration::from_secs(5);
/// How long a program that began just now is given to reach the gateway,
/// before what it does is taken for all it does.
const SETTLING: Duration = Duration::from_secs(15);

/// What it is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// How it stands: [`Answer::Now`].
    Standing,
    /// To end, and its services with it.
    End,
    /// To let another program take its place, if that comes up.
    Update {
        /// The file it is in.
        program: PathBuf,
        /// How many seconds it may take to come up.
        within: u32,
    },
}

/// What it says to that. All but [`Answer::Said`] are the last it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// How it stands.
    Now(Now),
    /// What it is doing, for a person to read.
    Said(String),
    /// It is done, and what became of it.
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

impl Now {
    /// What `before` did and this does not.
    pub fn misses(&self, before: &Now) -> Vec<String> {
        let mut missing = Vec::new();
        if before.registered && !self.registered {
            missing.push("the program itself".to_owned());
        }
        for did in before.services.iter().filter(|s| s.registered) {
            let mut all = self.services.iter();
            if !all.any(|s| s.service == did.service && s.registered) {
                missing.push(did.service.clone());
            }
        }
        missing
    }

    /// Whether everything that has a pairing is reached.
    fn settled(&self) -> bool {
        self.registered && self.services.iter().all(|s| s.registered || !s.paired)
    }
}

/// Where the program is asked.
#[derive(Debug)]
pub struct Desk {
    keeper: Arc<Keeper>,
    registered: AtomicBool,
    paths: Paths,
    /// Whether this is a program that is tried in another's place.
    on_trial: bool,
    /// Whether another is about to take this one's place.
    updating: AtomicBool,
    next: Mutex<Option<Update>>,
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

impl Paths {
    /// Refuses a program or a configuration that others can change, if it is
    /// root who runs the one and goes by the other.
    pub fn are_roots_alone(&self) -> Result<(), String> {
        folder::only_roots(&self.program)?;
        folder::only_roots(&self.config)
    }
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
    /// Where the program at `paths` is asked, which `keeper` keeps the
    /// services of.
    pub fn new(paths: Paths, keeper: Arc<Keeper>, on_trial: bool) -> Arc<Desk> {
        Arc::new(Desk {
            keeper,
            registered: AtomicBool::new(false),
            paths,
            on_trial,
            updating: AtomicBool::new(false),
            next: Mutex::default(),
        })
    }

    /// Begins to listen. The state is this program's alone by now, so a
    /// socket that is there is one that an earlier program left.
    pub fn listen(self: &Arc<Desk>) -> Result<Listening, String> {
        let at = self.paths.own.join(SOCKET);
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

    /// The update this program ended for, if it did.
    pub fn next(&self) -> Option<Update> {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        next.take()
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
            Ok(_) if self.on_trial => under_way(),
            Ok(Ask::End) => {
                say(&mut to, &Answer::Done("it is ending".into())).await;
                return end();
            }
            Ok(Ask::Update { program, within }) => return self.update(program, within, to).await,
            Err(e) => Answer::Failed(format!("what was asked is not known here: {e}")),
        };
        say(&mut to, &answer).await;
    }

    /// Makes `program` ready to take this one's place and ends, for it to be
    /// tried. If it cannot even be made ready, this one goes on as it was.
    async fn update(self: Arc<Desk>, program: PathBuf, within: u32, mut to: OwnedWriteHalf) {
        if self.updating.swap(true, Ordering::SeqCst) {
            return say(&mut to, &under_way()).await;
        }
        let ready = if self.paths.own.join(GATEWAY).exists() {
            match Keeper::updating(&self.paths.own).await {
                Ok(held) => update::make_ready(&self.paths, &program)
                    .await
                    .map(|new| new.map(|new| (new, held))),
                Err(why) => Err(why),
            }
        } else {
            // Until then a signal kills it, and nothing would come after.
            Err(
                "this program has not paired with the gateway yet: stop it, and put \
                 the other in its place"
                    .into(),
            )
        };
        let answer = match ready {
            Err(why) => Answer::Failed(why),
            Ok(None) => Answer::Done("it is the one that runs already".into()),
            Ok(Some((new, held))) => {
                let until = Instant::now() + SETTLING;
                while !self.now().settled() && Instant::now() < until {
                    sleep(Duration::from_millis(100)).await;
                }
                let update = Update {
                    new,
                    does: self.now(),
                    within: Duration::from_secs(within.into()),
                    paths: self.paths.clone(),
                    asked: to,
                    held,
                };
                *self.next.lock().unwrap_or_else(PoisonError::into_inner) = Some(update);
                return end();
            }
        };
        self.updating.store(false, Ordering::SeqCst);
        say(&mut to, &answer).await;
    }
}

fn under_way() -> Answer {
    Answer::Failed("another program is taking this one's place: ask again in a minute".into())
}

/// Ends this program as a machine that shuts down does.
fn end() {
    let _ = kill_process(getpid(), Signal::TERM);
}

/// Says one thing to who asked. They may have gone, which changes nothing.
pub(crate) async fn say(to: &mut OwnedWriteHalf, answer: &Answer) {
    let mut line = serde_json::to_vec(answer).expect("text and numbers");
    line.push(b'\n');
    let _ = to.write_all(&line).await;
}

/// Asks the program whose own folder is `own`, and answers the last it says;
/// nothing, if none runs. What it says before goes to `said`.
pub async fn ask(
    own: &Path,
    ask: &Ask,
    mut said: impl FnMut(&str),
) -> Result<Option<Answer>, String> {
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
    let mut from = BufReader::new(from);
    loop {
        let mut line = String::new();
        let mut from = (&mut from).take(MAX_LINE);
        if from.read_line(&mut line).await.map_err(lost)? == 0 {
            return Err("it went before it had answered".into());
        }
        match serde_json::from_str(&line).map_err(|e| format!("its answer: {e}"))? {
            Answer::Said(text) => said(&text),
            last => return Ok(Some(last)),
        }
    }
}

/// How the program whose own folder is `own` stands, if one runs.
pub async fn standing(own: &Path) -> Result<Option<Now>, String> {
    match timeout(ASKING, ask(own, &Ask::Standing, |_| {})).await {
        Err(_) => Err(format!("no answer in {} s", ASKING.as_secs())),
        Ok(Ok(Some(Answer::Now(now)))) => Ok(Some(now)),
        Ok(Ok(None)) => Ok(None),
        Ok(Ok(Some(other))) => Err(format!("it answers {other:?}")),
        Ok(Err(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;

    use super::*;

    fn stands(service: &str, paired: bool, registered: bool) -> Stands {
        Stands {
            service: service.into(),
            paired,
            up: paired,
            registered,
        }
    }

    #[test]
    fn a_newer_one_has_to_do_what_the_one_before_did_and_no_more() {
        let now = |registered, services: &[Stands]| Now {
            registered,
            services: services.to_vec(),
        };
        let (depot, drive) = (stands("depot", true, true), stands("drive", true, true));
        let before = now(true, &[depot.clone(), drive.clone()]);
        assert_eq!(before.misses(&before), [""; 0]);
        let less = now(false, &[depot.clone(), stands("drive", true, false)]);
        assert_eq!(less.misses(&before), ["the program itself", "drive"]);
        assert_eq!(now(true, from_ref(&drive)).misses(&before), ["depot"]);
        // What did not work before is not asked of the next.
        assert_eq!(before.misses(&less), [""; 0]);
        assert_eq!(now(false, from_ref(&depot)).misses(&less), [""; 0]);

        assert!(before.settled() && !less.settled());
        assert!(!now(false, &[]).settled());
        assert!(now(true, &[depot, stands("drive", false, false)]).settled());
    }
}
