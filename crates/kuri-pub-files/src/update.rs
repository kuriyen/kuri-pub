//! How a newer version of this program takes its place.
//!
//! The one that runs sees to it, so it goes on though whoever asked is gone,
//! as when a connection to this machine breaks. In this order:
//!
//! 1. The newer one is copied beside this one, as `kuri-pub-files.new`, and
//!    has to read the configuration. Until here everything goes on.
//! 2. This one stops its services and lets go of the state. It starts the
//!    newer one from there, which runs as it would for good.
//! 3. If that one does all that this one did, and still does a moment later,
//!    it is given this one's name; this one is kept as `kuri-pub-files.old`.
//! 4. This process begins again as whatever has the name by then: the newer
//!    one, or itself.
//!
//! So the newer one is given the name only once it has been seen to work.
//! Cut short at any moment, by a power failure too, the program that starts
//! next is the one before or the newer one, whole.

use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::BufReader;
use tokio::net::unix::OwnedWriteHalf;
use tokio::process::{Child, ChildStderr, Command};
use tokio::signal::unix::Signal;
use tokio::time::{Instant, sleep, timeout};

use crate::folder;
use crate::keeper::next_line;
use crate::local::{Answer, Now, Paths, say, standing};

/// The first argument of a program that is tried in another's place.
pub const ON_TRIAL: &str = "--on-trial";
/// How long a newer one may take to come up, in seconds, if it is not said.
pub const WITHIN: u32 = 120;
/// How long it has to go on doing what this one did.
const STAYS: Duration = Duration::from_secs(5);
/// How long it may take to read the configuration.
const READING: Duration = Duration::from_secs(30);
/// How long it may take to end, its services with it.
const ENDING: Duration = Duration::from_secs(20);
/// How many of the last lines it said are told if it does not come up.
const LINES: usize = 10;
/// How long a line of it is passed on in one piece.
const LINE: usize = 4096;

/// A program that is ready to be tried.
#[derive(Debug)]
pub struct Update {
    /// Where it is.
    pub new: PathBuf,
    /// What the one before did last, which it has to do as well.
    pub does: Now,
    /// How long it may take to do so.
    pub within: Duration,
    /// Where the one before is.
    pub paths: Paths,
    /// Who asked.
    pub asked: OwnedWriteHalf,
    /// What says that the one before is not gone ([`Keeper::updating`]).
    pub held: File,
}

/// What this process does after an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// It ends: it was told to meanwhile.
    End,
    /// It begins again, as the program that has its name now.
    Again,
}

/// `program`'s path with `.ending` after its name.
fn beside(program: &Path, ending: &str) -> PathBuf {
    let mut name = program.as_os_str().to_owned();
    name.push(".");
    name.push(ending);
    name.into()
}

/// Copies the program at `from` beside the one at `paths`, and has it read
/// the configuration. Nothing is answered if it is the same program.
pub async fn make_ready(paths: &Paths, from: &Path) -> Result<Option<PathBuf>, String> {
    // Neither would start again, and this one still runs.
    paths.are_roots_alone()?;
    folder::only_roots(from)?;
    let (program, from) = (paths.program.clone(), from.to_owned());
    let copied = tokio::task::spawn_blocking(move || {
        let said = |e: io::Error| format!("{}: {e}", from.display());
        // One file from here on, whatever has its name later.
        let mut from = File::open(&from).map_err(said)?;
        if same(&from, &program).map_err(said)? {
            return Ok(None);
        }
        from.rewind().map_err(said)?;
        let new = beside(&program, "new");
        copy(&mut from, &new)?;
        Ok(Some(new))
    });
    let copied: Result<_, String> = copied.await.map_err(|e| e.to_string())?;
    let Some(new) = copied? else {
        return Ok(None);
    };
    match reads(&new, &paths.config).await {
        Ok(()) => Ok(Some(new)),
        Err(why) => {
            let _ = fs::remove_file(&new);
            Err(format!("it does not run here: {why}"))
        }
    }
}

/// Whether `one` has the same bytes as the file at `other`.
fn same(one: &File, other: &Path) -> io::Result<bool> {
    let other = File::open(other)?;
    let kind = one.metadata()?;
    if !kind.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    if kind.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut one, mut other) = (io::BufReader::new(one), io::BufReader::new(other));
    let (mut a, mut b) = ([0; 8192], [0; 8192]);
    loop {
        let n = one.read(&mut a)?;
        if n == 0 {
            return Ok(true);
        }
        other.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }
}

/// Copies a program to `to`, down to the disk.
fn copy(from: &mut File, to: &Path) -> Result<(), String> {
    let said = |e: io::Error| format!("{}: {e}", to.display());
    match fs::remove_file(to) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(said(e)),
        _ => {}
    }
    let options = File::options().write(true).create_new(true).to_owned();
    let mut file = options.open(to).map_err(said)?;
    io::copy(from, &mut file)
        .and_then(|_| file.set_permissions(fs::Permissions::from_mode(0o755)))
        .and_then(|()| file.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(to);
            said(e)
        })
}

/// Has the program at `new` read `config`, which needs nothing the one that
/// runs has.
async fn reads(new: &Path, config: &Path) -> Result<(), String> {
    let mut command = Command::new(new);
    command
        .arg("check")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let done = timeout(READING, command.output()).await;
    let done = done.map_err(|_| format!("it read for over {} s", READING.as_secs()))?;
    let done = done.map_err(|e| e.to_string())?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(format!("{}: {}", done.status, said.trim()))
}

/// Gives the program at `new` the name `program`, and keeps the one that had
/// it. At every moment there is a whole one of that name.
fn place(new: &Path, program: &Path) -> Result<PathBuf, String> {
    let (old, next) = (beside(program, "old"), beside(program, "old.next"));
    let said = |e: io::Error| format!("{}: {e}", program.display());
    copy(&mut File::open(program).map_err(said)?, &next)?;
    fs::rename(&next, &old).map_err(said)?;
    fs::rename(new, program).map_err(said)?;
    // It has the name now, whatever comes of this: without it, a power failure
    // may bring back the one before.
    let dir = program.parent().expect("a file is in a folder");
    if let Err(e) = File::open(dir).and_then(|dir| dir.sync_all()) {
        eprintln!("{}: {e}", dir.display());
    }
    Ok(old)
}

impl Update {
    /// Tries the newer program in this one's place, which this one has left,
    /// and gives it the name if it does what this one did. If this one is
    /// `told_to_end` meanwhile, it does neither.
    pub async fn run(mut self, mut told_to_end: Signal) -> Result<Next, String> {
        let tried = tokio::select! {
            tried = self.try_it() => tried,
            // The newer one ends with this. What it was at is as safe as in
            // a power failure.
            _ = told_to_end.recv() => {
                let _ = fs::remove_file(&self.new);
                return Ok(Next::End);
            }
        };
        let answer = match tried.and_then(|()| place(&self.new, &self.paths.program)) {
            Ok(old) => Answer::Done(format!(
                "it came up and is in place; the one before is {}",
                old.display()
            )),
            Err(why) => {
                let _ = fs::remove_file(&self.new);
                Answer::Failed(format!("{why}\nthe one before goes on"))
            }
        };
        if let Answer::Done(said) | Answer::Failed(said) = &answer {
            eprintln!("the newer program: {said}");
        }
        say(&mut self.asked, &answer).await;
        Ok(Next::Again)
    }

    async fn try_it(&mut self) -> Result<(), String> {
        let trying = Answer::Said("it is tried in place of the one that ran".into());
        say(&mut self.asked, &trying).await;
        let mut child = Command::new(&self.new)
            .arg(ON_TRIAL)
            .arg(&self.paths.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("it does not start: {e}"))?;
        // Taken out: waiting for a process closes what is left in it first,
        // and that tells this one to end.
        let here = child.stdin.take();
        let heard = child.stderr.take().expect("piped");
        let hearing = tokio::spawn(hear(heard));
        let came_up = self.comes_up(&mut child).await;
        drop(here);
        if timeout(ENDING, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        let last = timeout(Duration::from_secs(1), hearing).await;
        let last = last.ok().and_then(Result::ok).unwrap_or_default();
        came_up.map_err(|why| match last.is_empty() {
            true => why,
            false => format!("{why}. The last it said:\n{}", last.join("\n")),
        })
    }

    /// Waits until the program does all it has to, and goes on doing it.
    async fn comes_up(&self, child: &mut Child) -> Result<(), String> {
        let until = Instant::now() + self.within;
        let mut since = None;
        loop {
            tokio::select! {
                end = child.wait() => {
                    let end = end.map_or_else(|e| e.to_string(), |end| end.to_string());
                    return Err(format!("it ended: {end}"));
                }
                () = sleep(Duration::from_millis(100)) => {}
            }
            let missing = match standing(&self.paths.own).await {
                Ok(Some(now)) => now.misses(&self.does),
                Ok(None) => vec!["the program itself".into()],
                Err(e) => vec![format!("the program itself ({e})")],
            };
            if missing.is_empty() {
                if since.get_or_insert_with(Instant::now).elapsed() >= STAYS {
                    return Ok(());
                }
                continue;
            }
            since = None;
            if Instant::now() > until {
                let (missing, within) = (missing.join(", "), self.within.as_secs());
                return Err(format!("it did not come up in {within} s: {missing}"));
            }
        }
    }
}

/// Passes on what the program says, and gives the last of it at its end.
async fn hear(from: ChildStderr) -> Vec<String> {
    let mut from = BufReader::new(from);
    let mut last = Vec::new();
    while let Some(line) = next_line(&mut from, LINE).await {
        eprintln!("the newer program: {line}");
        if last.len() == LINES {
            last.remove(0);
        }
        last.push(line);
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_one_is_given_the_name_and_the_one_before_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let text = |name: &str| fs::read_to_string(at(name)).unwrap();
        let open = |name: &str| File::open(at(name)).unwrap();
        fs::write(at("p"), "first").unwrap();
        for (new, before) in [("second", "first"), ("third", "second")] {
            fs::write(at("from"), new).unwrap();
            // What an update that was cut short left.
            fs::write(at("p.new"), "half").unwrap();
            fs::write(at("p.old.next"), "half").unwrap();
            assert!(!same(&open("from"), &at("p")).unwrap());
            copy(&mut open("from"), &at("p.new")).unwrap();
            let old = place(&at("p.new"), &at("p")).unwrap();
            assert_eq!(old, at("p.old"));
            assert_eq!((text("p"), text("p.old")), (new.into(), before.into()));
            assert!(same(&open("from"), &at("p")).unwrap());
            for name in ["p", "p.old"] {
                let mode = at(name).metadata().unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o755, "{name}");
            }
            let mut names: Vec<_> = (fs::read_dir(dir.path()).unwrap())
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            assert_eq!(names, ["from", "p", "p.old"]);
        }
        // Of one length, and another's bytes at the end.
        let long = |last: char| "x".repeat(10_000) + &last.to_string();
        fs::write(at("a"), long('a')).unwrap();
        fs::write(at("b"), long('b')).unwrap();
        assert!(!same(&open("a"), &at("b")).unwrap());
        assert!(same(&open("."), &at("a")).is_err());
    }
}
