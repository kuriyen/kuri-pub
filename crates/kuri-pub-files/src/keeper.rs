//! The services' processes: started, started again when they end, and stopped.
//!
//! **Whether a service runs** is not written down beside whether it is
//! paired: one that has a pairing runs, one that has none does not. What a
//! pairing leaves is the gateway's address in the service's folder, so there
//! is one record, and none that could say otherwise.
//!
//! The state:
//!
//! | Path | What |
//! |---|---|
//! | `own/` | this program's own key and address |
//! | `own/lock` | held while it runs: two would start each service twice |
//! | `own/updating` | held while a newer one is tried in its place |
//! | `own/ask` | where it is asked on this machine ([`crate::local`]) |
//! | `depot/` | the depot's key and address; its store is where the configuration says |
//! | `drive/` | the drive's, and the list of its places |

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kuri_link::NodeKey;
use kuri_pub::files::Standing;
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::child::{AS_SERVICE, GATEWAY, Job, KEY, REGISTERED, Release, TICKET, Told};
use crate::config::{Config, Name, OWN, Service, Settings};
use crate::folder;

/// How long a service may take to pair. A gateway that is there answers in a
/// second or two.
const PAIRING: Duration = Duration::from_secs(30);
/// How long a service that is told to end may take before it is made to.
const ENDING: Duration = Duration::from_secs(10);
/// The wait before a service that ended is started again; twice as long each
/// time it ends soon again.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest such wait, and how long a service has to have run for the next
/// one to be the first again.
const LAST_WAIT: Duration = Duration::from_secs(60);
/// How many of the last lines a service said are kept, and how long one is.
const LINES: usize = 20;
const LINE: usize = 500;

/// What is locked in the program's own folder for as long as it runs.
const LOCK: &str = "lock";
/// What is locked there as well while a newer program is tried in this one's
/// place: the state is let go of in between, and this one is not gone.
const UPDATING: &str = "updating";

/// The services this machine can run.
#[derive(Debug)]
pub struct Keeper {
    services: BTreeMap<Name, Kept>,
    /// Lets go of the state when this does.
    lock: File,
    /// Set once nothing is to be started any more.
    ended: AtomicBool,
}

/// One service.
#[derive(Debug)]
struct Kept {
    it: Arc<It>,
    /// Held while the service is started or stopped.
    running: tokio::sync::Mutex<Option<Running>>,
}

#[derive(Debug)]
struct It {
    name: Name,
    /// Its own folder.
    at: PathBuf,
    service: Service,
    up: AtomicBool,
    /// Whether the gateway has it, by its own word.
    registered: AtomicBool,
    said: Mutex<VecDeque<String>>,
}

/// How a service stands, as this machine is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stands {
    /// Its name.
    pub service: String,
    /// Whether it has a pairing, so that it is to run.
    pub paired: bool,
    /// Whether its process is there.
    pub up: bool,
    /// Whether the gateway has it, so that the home reaches it.
    pub registered: bool,
}

/// The task that keeps a service's process.
#[derive(Debug)]
struct Running {
    /// Told to stop once this is dropped.
    stop: watch::Sender<()>,
    /// How many of its processes have ended.
    ended: watch::Receiver<u32>,
    task: JoinHandle<()>,
}

impl Running {
    async fn stop(self) {
        drop(self.stop);
        let _ = self.task.await;
    }
}

fn storage(at: &Path, e: &io::Error) -> Fault {
    Fault::new(Code::Storage, format!("{}: {e}", at.display()))
}

impl Keeper {
    /// Takes the state of `config`, which no other such program may have.
    /// Nothing runs yet.
    pub fn open(config: Config) -> Result<Keeper, String> {
        let Config { state, services } = config;
        let said = |at: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", at.display());
        // A service that runs as another user has to get to its own folder in
        // here; what is in it is that user's alone.
        let others = services.values().any(|s| s.user.is_some());
        let mode = if others { 0o711 } else { 0o700 };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(&state)
            .map_err(|e| said(&state, &e))?;
        folder::only_ours(&state, mode).map_err(|e| said(&state, &e))?;
        // Whoever could open this could pass for this program, or have it do
        // what is asked for in there.
        let own = state.join(OWN);
        folder::make(&own, 0o700, None).map_err(|e| said(&own, &e))?;
        folder::only_ours(&own, 0o700).map_err(|e| said(&own, &e))?;
        let lock = own.join(LOCK);
        let held = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(|e| said(&lock, &e))?;
        match held.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(said(&lock, &"this program runs already"));
            }
            Err(TryLockError::Error(e)) => return Err(said(&lock, &e)),
        }
        let services = services.into_iter().map(|(name, service)| {
            let it = It {
                name,
                at: state.join(name.as_str()),
                service,
                up: AtomicBool::new(false),
                registered: AtomicBool::new(false),
                said: Mutex::default(),
            };
            let kept = Kept {
                it: Arc::new(it),
                running: tokio::sync::Mutex::default(),
            };
            (name, kept)
        });
        Ok(Keeper {
            services: services.collect(),
            lock: held,
            ended: AtomicBool::new(false),
        })
    }

    /// Whether no program has the state whose own folder is `own`.
    pub fn is_free(own: &Path) -> Result<bool, String> {
        // In this order: a look has the lock for a moment itself, and a newer
        // one that begins just then would find the state taken.
        for name in [UPDATING, LOCK] {
            let lock = own.join(name);
            let said = |e: io::Error| format!("{}: {e}", lock.display());
            let there = match File::open(&lock) {
                // None ever ran, or gave its place to another.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                there => there.map_err(said)?,
            };
            match there.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(false),
                Err(TryLockError::Error(e)) => return Err(said(e)),
            }
        }
        Ok(true)
    }

    /// Has [`Keeper::is_free`] say no of the state whose own folder is `own`
    /// until what this gives is dropped, though the state is let go of.
    pub async fn updating(own: &Path) -> Result<File, String> {
        let at = own.join(UPDATING);
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", at.display());
        let made = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&at)
            .map_err(|e| said(&e))?;
        // Whoever only looks whether anyone has it, has it for a moment.
        for _ in 0..100 {
            match made.try_lock() {
                Ok(()) => return Ok(made),
                Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(10)).await,
                Err(TryLockError::Error(e)) => return Err(said(&e)),
            }
        }
        Err(said(&"something else holds it"))
    }

    /// Starts each service that has a pairing, or a ticket for one that was
    /// left in its folder.
    pub async fn begin(&self) {
        for kept in self.services.values() {
            let it = &kept.it;
            if it.at.join(GATEWAY).exists() || it.at.join(TICKET).exists() {
                *kept.running.lock().await = Some(it.clone().keep(None));
            }
        }
    }

    /// Stops all of them, each to be started again when this program is.
    /// Nothing can be started here after that.
    pub async fn end(&self) {
        // Before the first is stopped: whoever is starting one now has it
        // locked, and whoever comes after sees this.
        self.ended.store(true, Ordering::SeqCst);
        let mut ending = Vec::new();
        for kept in self.services.values() {
            if let Some(running) = kept.running.lock().await.take() {
                ending.push(tokio::spawn(running.stop()));
            }
        }
        for one in ending {
            let _ = one.await;
        }
    }

    /// Lets go of the state while this program still runs, for another to
    /// take it. That is after [`Keeper::end`].
    pub fn let_go(&self) {
        if let Err(e) = self.lock.unlock() {
            eprintln!("letting go of the state: {e}");
        }
    }

    /// Makes the folders that are not there, each its service's own, and has
    /// each service try all of its own. Nothing that is there is changed, so
    /// it may be done again.
    pub async fn prepare(&self) -> Result<(), String> {
        let mut wrong = 0;
        for Kept { it, .. } in self.services.values() {
            if rustix::process::geteuid().is_root() && it.service.user.is_none() {
                it.say("no user is named for it, so it runs as root".into());
            }
            let made = it.make_folder().map_err(|e| storage(&it.at, &e).detail);
            let made = made.and_then(|()| it.make_folders());
            let tried = match made {
                Ok(()) => it.clone().once(Job::Try).await,
                Err(e) => Err(e),
            };
            if let Err(e) = tried {
                it.say(e);
                wrong += 1;
            }
        }
        match wrong {
            0 => Ok(()),
            _ => Err("not every service could work here".into()),
        }
    }

    /// Puts a version in the depot's store before the depot first starts.
    pub async fn publish(&self, release: Release) -> Result<(), String> {
        let depot = self.services.get(&Name::Depot);
        let Kept { it, .. } = depot.ok_or("the configuration has no depot")?;
        it.make_folder().map_err(|e| storage(&it.at, &e).detail)?;
        it.clone().once(Job::Publish(release)).await
    }

    /// How each stands.
    pub fn services(&self) -> Vec<Standing> {
        self.services.values().map(|s| s.it.standing()).collect()
    }

    /// How each stands, for this machine.
    pub fn stand(&self) -> Vec<Stands> {
        let all = self.services.values().map(|kept| &kept.it);
        all.map(|it| {
            let up = it.up.load(Ordering::Acquire);
            Stands {
                service: it.name.to_string(),
                paired: it.paired(),
                up,
                registered: it.registered.load(Ordering::Relaxed),
            }
        })
        .collect()
    }

    fn named(&self, service: &str) -> Result<&Kept, Fault> {
        let mut all = self.services.iter();
        let found = all.find(|(name, _)| name.as_str() == service);
        found.map(|(_, kept)| kept).ok_or_else(|| {
            let why = format!("no service {service:?} can run on this machine");
            Fault::new(Code::NotFound, why)
        })
    }

    /// Pairs `service` by `ticket` and starts it.
    pub async fn start(&self, service: &str, ticket: String) -> Result<Standing, Fault> {
        let Kept { it, running } = self.named(service)?;
        let mut running = running.lock().await;
        if self.ended.load(Ordering::SeqCst) {
            let why = "this program is ending: ask again once it runs";
            return Err(Fault::new(Code::Storage, why));
        }
        if it.paired() {
            return Err(Fault::new(
                Code::Conflict,
                format!("{service} has a pairing: stop it first"),
            ));
        }
        // One that a ticket was left for by hand, and that did not pair.
        if let Some(running) = running.take() {
            running.stop().await;
        }
        it.unpair()?;
        it.make_folder().map_err(|e| storage(&it.at, &e))?;
        let mut now = it.clone().keep(Some(ticket));
        let ended = now.ended.wait_for(|ended| *ended > 0);
        let paired = async {
            while !it.paired() {
                sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            () = paired => {}
            _ = ended => {}
            () = sleep(PAIRING) => it.say(format!("it did not pair in {} seconds", PAIRING.as_secs())),
        }
        // It may have paired and ended at once, by its store's fault say. Then
        // it is kept: the ticket is used up.
        if it.paired() {
            *running = Some(now);
        } else {
            now.stop().await;
            it.unpair()?;
        }
        Ok(it.standing())
    }

    /// Stops `service` and drops its pairing.
    pub async fn stop(&self, service: &str) -> Result<Standing, Fault> {
        let Kept { it, running } = self.named(service)?;
        let mut running = running.lock().await;
        if let Some(running) = running.take() {
            running.stop().await;
        }
        it.unpair()?;
        Ok(it.standing())
    }
}

impl It {
    /// Whether it has paired: it keeps the address before it removes the
    /// ticket, so with both there it would pair again.
    fn paired(&self) -> bool {
        self.at.join(GATEWAY).exists() && !self.at.join(TICKET).exists()
    }

    /// Drops what a pairing leaves, the key too: the next one is another
    /// node's, so nothing the gateway kept of this one is that one's.
    fn unpair(&self) -> Result<(), Fault> {
        for name in [TICKET, GATEWAY, KEY] {
            let at = self.at.join(name);
            match std::fs::remove_file(&at) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(storage(&at, &e)),
                _ => {}
            }
        }
        Ok(())
    }

    fn make_folder(&self) -> io::Result<()> {
        folder::make(&self.at, 0o700, self.service.user.as_ref())
    }

    /// Makes those of the folders it works in that are not there. Not what
    /// they are in: where a disk is not mounted, or a name is mistyped, that
    /// would be made too, and filled in the wrong place.
    fn make_folders(&self) -> Result<(), String> {
        // The share is for the whole home, the store for no one else. The
        // drive has none but the home's own, which are there or are not.
        let folders: Vec<(&PathBuf, u32)> = match &self.service.settings {
            Settings::Depot { store, share } => {
                let share = share.iter().map(|share| (share, 0o755));
                [(store, 0o700)].into_iter().chain(share).collect()
            }
            Settings::Drive(_) => Vec::new(),
        };
        let mut wrong = Vec::new();
        for (at, mode) in folders {
            if let Err(e) = folder::make(at, mode, self.service.user.as_ref()) {
                let why = match e.kind() {
                    io::ErrorKind::NotFound => "the folder it is to be in is not there".into(),
                    _ => e.to_string(),
                };
                wrong.push(format!("{}: {why}", at.display()));
            }
        }
        if wrong.is_empty() {
            Ok(())
        } else {
            Err(wrong.join("\n"))
        }
    }

    /// The key the gateway knows it by.
    fn key(&self) -> Option<String> {
        let key = folder::read_theirs(&self.at.join(KEY), 32).ok()?;
        let key = NodeKey::from_bytes(key.as_slice().try_into().ok()?);
        Some(key.public().to_string())
    }

    fn standing(&self) -> Standing {
        let paired = self.paired();
        Standing {
            service: self.name.to_string(),
            paired,
            key: paired.then(|| self.key()).flatten(),
            up: self.up.load(Ordering::Relaxed),
            said: self.lines().iter().cloned().collect(),
        }
    }

    fn lines(&self) -> MutexGuard<'_, VecDeque<String>> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says a line of the service's, or of what became of it, on this
    /// program's own standard error, and keeps it for setup.
    fn say(&self, line: String) {
        eprintln!("{}: {line}", self.name);
        let mut lines = self.lines();
        if lines.len() == LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// Keeps a process of it there until the task is told to stop. The first
    /// one is given `ticket` to pair with.
    fn keep(self: Arc<It>, mut ticket: Option<String>) -> Running {
        let (stop, mut stopped) = watch::channel(());
        let (ends, ended) = watch::channel(0);
        let task = tokio::spawn(async move {
            let mut wait = FIRST_WAIT;
            loop {
                let since = Instant::now();
                let ticket = ticket.take();
                let end = match self.spawn(Job::Serve { ticket }).await {
                    Ok(child) => self.attend(child, &mut stopped).await,
                    Err(e) => Some(format!("it could not be started: {e}")),
                };
                let Some(end) = end else {
                    return;
                };
                if since.elapsed() >= LAST_WAIT {
                    wait = FIRST_WAIT;
                }
                self.say(format!("{end}; again in {} s", wait.as_secs()));
                ends.send_modify(|n| *n += 1);
                tokio::select! {
                    // Nothing is ever sent: it is dropped.
                    _ = stopped.changed() => return,
                    () = sleep(wait) => {}
                }
                wait = LAST_WAIT.min(wait * 2);
            }
        });
        Running { stop, ended, task }
    }

    /// Has a process of it do `job` and end.
    async fn once(self: Arc<It>, job: Job) -> Result<(), String> {
        let lost = |e: io::Error| format!("it could not be started: {e}");
        let mut child = self.spawn(job).await.map_err(lost)?;
        // See `attend`.
        let _here = child.stdin.take();
        let hearing = tokio::spawn(self.clone().hear(child.stderr.take().expect("piped")));
        let end = child.wait().await.map_err(lost)?;
        let _ = hearing.await;
        if end.success() {
            Ok(())
        } else {
            Err(format!("it ended: {end}"))
        }
    }

    async fn spawn(&self, job: Job) -> io::Result<Child> {
        // Itself as it runs now, though its file was replaced since: both
        // ends of the pipe are then of one version.
        let mut command = Command::new("/proc/self/exe");
        command
            .arg0("kuri-pub-files")
            .arg(AS_SERVICE)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn()?;
        let told = Told {
            state: self.at.clone(),
            settings: self.service.settings.clone(),
            user: self.service.user.clone(),
            job,
        };
        let mut line = serde_json::to_vec(&told)?;
        line.push(b'\n');
        let to = child.stdin.as_mut().expect("piped");
        to.write_all(&line).await?;
        Ok(child)
    }

    /// Hears what the process says until it ends, and answers how it did, or
    /// nothing if it was told to.
    async fn attend(
        self: &Arc<It>,
        mut child: Child,
        stopped: &mut watch::Receiver<()>,
    ) -> Option<String> {
        self.up.store(true, Ordering::Relaxed);
        // Taken out: waiting for a process closes what is left in it first,
        // and that tells this one to end.
        let here = child.stdin.take();
        let heard = child.stderr.take().expect("piped");
        let hearing = tokio::spawn(self.clone().hear(heard));
        let words = child.stdout.take().expect("piped");
        let words = tokio::spawn(self.clone().hear_registered(words));
        let end = tokio::select! {
            end = child.wait() => Some(match end {
                Ok(status) => format!("it ended: {status}"),
                Err(e) => format!("it is lost: {e}"),
            }),
            _ = stopped.changed() => None,
        };
        if end.is_none() {
            drop(here);
            if timeout(ENDING, child.wait()).await.is_err() {
                self.say(format!("it did not end in {} s", ENDING.as_secs()));
                let _ = child.kill().await;
            }
        }
        words.abort();
        let _ = words.await;
        self.registered.store(false, Ordering::Relaxed);
        // After that: one that is not there is never said to be registered.
        self.up.store(false, Ordering::Release);
        // What it said last. Not for ever: a process of its own might hold
        // the pipe.
        let _ = timeout(Duration::from_secs(1), hearing).await;
        end
    }

    async fn hear_registered(self: Arc<It>, from: ChildStdout) {
        let mut from = BufReader::new(from);
        while let Some(line) = next_line(&mut from, LINE).await {
            self.registered.store(line == REGISTERED, Ordering::Relaxed);
        }
    }

    async fn hear(self: Arc<It>, from: ChildStderr) {
        let mut from = BufReader::new(from);
        while let Some(line) = next_line(&mut from, LINE).await {
            self.say(line);
        }
    }
}

/// The next line a process says, or none once it has ended. One longer than
/// `most` comes in pieces: a service may run as someone else, and must not
/// have this program keep all it cares to say.
pub(crate) async fn next_line(
    from: &mut (impl AsyncBufRead + Unpin),
    most: usize,
) -> Option<String> {
    let mut line = Vec::new();
    let read = from.take(most as u64).read_until(b'\n', &mut line).await;
    let read = read.ok().filter(|n| *n > 0);
    read.map(|_| String::from_utf8_lossy(&line).trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    use super::*;
    use crate::config::User;

    /// The service `name` in the state `state`, as `uid` and `gid`, with its
    /// folders, or the drive's one root, in `with`.
    fn it(name: Name, state: &Path, with: &Path, (uid, gid): (u32, u32)) -> It {
        let settings = match name {
            Name::Depot => Settings::Depot {
                store: with.join("store"),
                share: Some(with.join("mods")),
            },
            Name::Drive => {
                let root = with.join("root").to_str().unwrap().to_owned();
                let of = state.join("drive");
                let drive = kuri_pub_drive::config::Config::new(of, vec![root], vec![], None);
                Settings::Drive(drive.unwrap())
            }
        };
        let groups = vec![gid];
        It {
            name,
            at: state.join(name.as_str()),
            service: Service {
                settings,
                user: Some(User { uid, gid, groups }),
            },
            up: AtomicBool::new(false),
            registered: AtomicBool::new(false),
            said: Mutex::default(),
        }
    }

    #[tokio::test]
    async fn a_line_that_does_not_end_is_heard_in_pieces() {
        let said = [&[b'x'; 1200][..], b"\nlast"].concat();
        let (mut from, mut heard) = (&said[..], Vec::new());
        while let Some(line) = next_line(&mut from, LINE).await {
            heard.push(line.len());
        }
        assert_eq!(heard, [500, 500, 200, 4]);
    }

    /// Whatever root makes for a service is made by the one function that
    /// looks where that leads ([`crate::folder`]).
    #[test]
    fn nothing_is_made_for_a_service_where_others_can_turn_the_way() {
        let home = tempfile::tempdir().unwrap();
        let (open, within) = (home.path().join("open"), home.path().join("open/in"));
        std::fs::create_dir_all(&within).unwrap();
        let all = std::fs::Permissions::from_mode(0o777);
        std::fs::set_permissions(&open, all).unwrap();
        let is = home.path().metadata().unwrap();
        let which = format!("others can change {}", open.display());
        for name in [Name::Depot, Name::Drive] {
            let it = it(name, &within, &within, (is.uid(), is.gid()));
            let said = it.make_folder().unwrap_err().to_string();
            assert!(said.starts_with(&which), "{name}: {said}");
            match name {
                Name::Depot => {
                    let said = it.make_folders().unwrap_err();
                    assert_eq!(said.matches(&which).count(), 2, "{said}");
                }
                // A root is the home's: it is there, or it is not.
                Name::Drive => it.make_folders().unwrap(),
            }
        }
        assert_eq!(std::fs::read_dir(&within).unwrap().count(), 0);
    }

    /// `sudo` or a container; it changes nothing outside its own folder.
    #[test]
    #[ignore = "needs root"]
    fn only_folders_it_made_are_the_services() {
        let home = tempfile::tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        let owner = |name: &str| {
            let is = at(name).symlink_metadata().unwrap();
            (is.uid(), is.gid())
        };
        std::fs::create_dir(at("theirs")).unwrap();
        symlink(at("nowhere"), at("mods")).unwrap();

        // The drive's, which something else has the name of first.
        let drive = it(Name::Drive, home.path(), home.path(), (7103, 7104));
        symlink(at("theirs"), at("drive")).unwrap();
        drive.make_folder().unwrap();
        assert_eq!((owner("drive"), owner("theirs")), ((0, 0), (0, 0)));
        std::fs::remove_file(at("drive")).unwrap();
        drive.make_folder().unwrap();
        drive.make_folders().unwrap();
        assert_eq!(owner("drive"), (7103, 7104));
        assert!(!at("root").exists());

        let it = it(Name::Depot, home.path(), home.path(), (7101, 7102));
        it.make_folder().unwrap();
        it.make_folders().unwrap();
        assert_eq!(owner("depot"), (7101, 7102));
        assert_eq!(owner("store"), (7101, 7102));
        // A link that leads nowhere yet, and to a folder of root's then.
        assert_eq!(owner("mods"), (0, 0));
        assert!(!at("nowhere").exists());
        std::fs::remove_file(at("mods")).unwrap();
        symlink(at("theirs"), at("mods")).unwrap();
        it.make_folders().unwrap();
        assert_eq!((owner("mods"), owner("theirs")), ((0, 0), (0, 0)));
    }
}
