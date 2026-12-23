//! Has the drive told the library's folders, and the library make new ones.
//!
//! [`folders`](crate::folders) says what they are told and asked. Here is
//! when: once the gateway has been brought to the newest change, so that no
//! device can use what is held back, and one at a time, so that what the drive
//! is told is never of before a library was asked for.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use kuri_pub::library::{AddLibraryArgs, LibraryFolders};
use kuri_pub::{Code, Fault};
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use super::{Again, Forgetful, Runner, SERVICE_WAIT, Stood, WRITING};
use crate::catalog::{DRIVE, LIBRARY};
use crate::files::Files;
use crate::folders::{self, Folders, Made, Told};
use crate::gateway::Control;
use crate::log::Log;
use crate::state::Disk;

/// How often the drive is told again. It may have been started by hand since.
const TELL: Duration = Duration::from_secs(60);

/// A library an owner asks for.
pub(super) struct Wanted {
    /// The owner, as in [`Request`](super::Request).
    pub(super) by: Option<String>,
    pub(super) new: AddLibraryArgs,
    pub(super) answer: oneshot::Sender<Result<LibraryFolders, Fault>>,
}

/// What one of the two was told or asked.
pub(super) enum Came {
    Told(Told),
    Made(Vec<Made>),
}

/// What setup knows of the drive and the library since it started.
pub(super) struct Telling {
    /// Whether one of them is being told or asked.
    busy: bool,
    again: Again,
    /// How often the drive or the library was added or removed, or the drive
    /// was started, and that when the drive was last asked: what was heard
    /// before is of others.
    services: u64,
    asked: u64,
    /// Why the drive could not be told, when that was last tried.
    why: Option<String>,
    /// Those that wait for their turn, and the one whose it is.
    waiting: VecDeque<Wanted>,
    wanted: Option<Wanted>,
    going: JoinSet<Came>,
}

impl Telling {
    pub(super) fn new() -> Telling {
        Telling {
            busy: false,
            again: Again::now(SERVICE_WAIT),
            services: 0,
            asked: 0,
            why: None,
            waiting: VecDeque::new(),
            wanted: None,
            going: JoinSet::new(),
        }
    }

    /// What came of it, once something has.
    pub(super) async fn heard(&mut self) -> Option<Result<Came, JoinError>> {
        self.going.join_next().await
    }

    /// When there is something to do; `asked`, if anything can be.
    pub(super) fn wake(&self, asked: bool) -> Option<Instant> {
        (asked && !self.busy).then_some(self.again.at)
    }

    /// The drive or the library was added or removed, or the drive runs since:
    /// it is told at once, and why it could not be says nothing any more.
    pub(super) fn changed(&mut self) {
        self.services += 1;
        self.why = None;
        self.soon();
    }

    /// The drive is to be told at once.
    fn soon(&mut self) {
        self.again = Again::now(SERVICE_WAIT);
    }

    pub(super) fn wants(&mut self, wanted: Wanted) {
        self.waiting.push_back(wanted);
    }
}

impl<L, G, S, D> Runner<L, G, S, D>
where
    L: Log + Send + Sync,
    G: Control + Send + Sync,
    S: Forgetful + Files + Folders,
    D: Disk + Send + Sync + 'static,
{
    /// Whether the drive and the library can be asked for anything.
    fn can_tell(&self) -> bool {
        self.at_end && self.brought && self.kept.stands()
    }

    /// Whether the drive is to be told by itself, now or later.
    pub(super) fn tells(&self) -> bool {
        self.can_tell() && self.kept.folders.asks(&self.kept.home)
    }

    /// Tells the drive, if it is time to or an owner waits for a library.
    pub(super) async fn tell(&mut self) {
        if self.telling.busy {
            return;
        }
        while let Some(wanted) = self.telling.waiting.pop_front() {
            match self.may_make(&wanted).await {
                Ok(()) => {
                    self.telling.wanted = Some(wanted);
                    break;
                }
                // Whoever asked may have given up waiting.
                Err(refused) => drop(wanted.answer.send(Err(refused))),
            }
        }
        let new = self.telling.wanted.as_ref();
        let new = new.map(|wanted| wanted.new.clone());
        if new.is_none() && !(self.tells() && self.telling.again.due()) {
            return;
        }
        self.telling.busy = true;
        self.telling.asked = self.telling.services;
        let services = self.services.clone();
        let tells = self.kept.folders.tells(&self.kept.home);
        self.telling.going.spawn(async move {
            let told = tells.tell(&*services, new.as_ref()).await;
            Came::Told(told)
        });
    }

    /// Whether whoever asks for a library may have one made now.
    async fn may_make(&mut self, wanted: &Wanted) -> Result<(), Fault> {
        // By the household as it is now, as every change is made.
        let until = Instant::now() + WRITING;
        self.catch_up(until, &mut Vec::new()).await?;
        self.bring().await;
        self.check(wanted.by.as_deref())?;
        if !self.kept.home.services.contains(LIBRARY) {
            let why = "this home does not run the library";
            return Err(Fault::new(Code::NotFound, why));
        }
        if !self.can_tell() {
            let why = "it does not stand at the newest change yet; this changed nothing";
            return Err(Fault::new(Code::Gateway, why));
        }
        Ok(())
    }

    /// Notes on disk that the library is to be asked for `new`, or says why it
    /// is not: were that lost, the drive might be told no more of a folder
    /// that the library has by then.
    async fn keep(&mut self, new: &AddLibraryArgs) -> Result<(), Fault> {
        if !self.kept.folders.wants(new) {
            return Ok(());
        }
        self.saved = false;
        self.save().await;
        if self.saved {
            return Ok(());
        }
        self.kept.folders.over(new, None);
        let why = self.troubles.disk.as_deref().unwrap_or_default();
        let why = format!("{why}; this changed nothing");
        Err(Fault::new(Code::Storage, why))
    }

    /// Says in `stood` what no device may use yet, and why; and why a drive
    /// that is used was not told of other folders since.
    pub(super) fn held_back(&self, stood: &mut BTreeMap<String, Stood>) {
        let why = &self.telling.why;
        for (service, number) in self.kept.folders.held_back() {
            let stood = stood.entry(service.to_owned()).or_default();
            stood.runs = false;
            stood.why = stood.why.take().or_else(|| why.clone());
            stood.owed = stood.owed.max(Some(number));
        }
        if why.is_some() && self.kept.home.services.contains(DRIVE) {
            let used = Stood {
                runs: true,
                ..Stood::default()
            };
            let stood = stood.entry(DRIVE.to_owned()).or_insert(used);
            stood.why = stood.why.take().or_else(|| why.clone());
        }
    }

    /// Takes in what the drive or the library answered.
    pub(super) async fn came(&mut self, came: Result<Came, JoinError>) {
        self.telling.busy = false;
        match came {
            Ok(Came::Told(told)) => self.told(told).await,
            Ok(Came::Made(made)) => self.made(made),
            Err(_) => {
                self.telling.wanted = None;
                self.telling.again.failed();
            }
        }
    }

    async fn told(&mut self, came: Told) {
        let wanted = self.telling.wanted.take();
        if self.telling.asked != self.telling.services {
            // Of a home that has others now.
            self.telling.waiting.extend(wanted);
            self.telling.soon();
            return;
        }
        let before = self.kept.folders.clone();
        if let Some(said) = came.said {
            self.kept.folders.heard(said);
        }
        let refused = match came.told {
            Some(Err(why)) => Some(why),
            Some(Ok(())) => {
                if let Some(first) = self.kept.folders.told() {
                    // Devices may use from now on what was held back.
                    self.kept.gateway.say_again(first);
                }
                None
            }
            None => None,
        };
        self.saved &= self.kept.folders == before;
        if let Some(wanted) = wanted {
            let kept = match came.room.unwrap_or(Ok(())) {
                Ok(()) => self.keep(&wanted.new).await,
                refused => refused,
            };
            match kept {
                Ok(()) => self.telling.wanted = Some(wanted),
                Err(refused) => drop(wanted.answer.send(Err(refused))),
            }
        }
        let making = self.kept.folders.making().to_vec();
        self.telling.why = refused;
        if self.telling.why.is_some() {
            self.telling.again.failed();
        } else if making.is_empty() {
            self.telling.again.worked(TELL);
        } else {
            self.telling.busy = true;
            let services = self.services.clone();
            self.telling.going.spawn(async move {
                let made = folders::make(&*services, making).await;
                Came::Made(made)
            });
        }
    }

    fn made(&mut self, all: Vec<Made>) {
        let mut wanted = self.telling.wanted.take();
        let mut unsure = false;
        for (new, made) in all {
            if matches!(&made, Err(fault) if fault.code == Code::Unanswered) {
                unsure = true;
            } else {
                self.kept.folders.over(&new, made.as_ref().ok());
                self.checking.soon();
                self.saved = false;
            }
            if let Some(wanted) = wanted.take_if(|wanted| wanted.new == new) {
                let _ = wanted.answer.send(made);
            }
        }
        match unsure {
            true => self.telling.again.failed(),
            // The drive is to keep out no longer what was refused.
            false => self.telling.soon(),
        }
    }
}
