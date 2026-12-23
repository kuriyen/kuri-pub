//! Has the services that run where the files are started and stopped.
//!
//! What is to be done about each is [`Account::step`]'s to say. Here is when:
//! once the gateway has been brought to the newest change, so that no device
//! can use a service that is about to stop, and one call at a time to the
//! program that runs them, so that what it says of them is not of before the
//! last.
//!
//! **The log comes first.** A service is added there, and then started. The
//! other way round, one that setup had started as it stopped would run with
//! nothing to say that anyone asked for it. And what an owner asked for while
//! that machine was off would be kept nowhere. So one that cannot start is in
//! the log for a moment: while the owner who added it waits, setup takes it
//! out again and tells them why. Later, with no one there to tell, it stays,
//! the household says why it does not run, and setup goes on trying.

use std::collections::BTreeMap;
use std::time::Duration;

use kuri_pub::files::Standing;
use kuri_pub::library::Need;
use kuri_pub::{Code, Fault};
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use super::{Again, Answer, Forgetful, Runner, SERVICE_WAIT};
use crate::catalog::{Catalog, DRIVE};
use crate::files::{Files, Held, Missed, Next};
use crate::folders::Folders;
use crate::gateway::{self, Control};
use crate::household::Change;
use crate::log::Log;
use crate::state::Disk;

/// How often that program is asked how its services stand when each stood as
/// it was to.
const LOOK_THERE: Duration = Duration::from_secs(60);
/// How long an owner who adds a service waits for it to run. It pairs within
/// half a minute or not at all.
const STARTING: Duration = Duration::from_secs(60);

/// What that program answered.
enum Heard {
    /// How its services stand.
    Stand(Result<Vec<Standing>, Missed>),
    /// To `start` of a service.
    Started(String, Result<Standing, Missed>),
    /// To `stop` of one.
    Stopped(String, Result<Standing, Missed>),
}

/// How a service stands that runs where the files are, or that no device may
/// use before the drive was told the library's folders; or the library, if
/// something is in its way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stood {
    /// Whether it ran, when that was last asked.
    pub runs: bool,
    /// Why it does not stand as the household has it; nothing before that was
    /// asked.
    pub why: Option<String>,
    /// The change that waits for it to start, or to stop.
    pub owed: Option<u64>,
    /// What it needs before it is of use, as it said last.
    pub needs: Option<Need>,
}

/// An owner who added a service and has yet to hear what came of it.
struct Adding {
    number: u64,
    answer: oneshot::Sender<Answer>,
    until: Instant,
}

/// What setup knows of these services since it started.
pub(super) struct There {
    /// Whether that program is being asked something.
    busy: bool,
    again: Again,
    stood: BTreeMap<String, Stood>,
    adding: BTreeMap<String, Adding>,
    asking: JoinSet<Heard>,
}

impl There {
    pub(super) fn new() -> There {
        There {
            busy: false,
            again: Again::now(SERVICE_WAIT),
            stood: BTreeMap::new(),
            adding: BTreeMap::new(),
            asking: JoinSet::new(),
        }
    }

    /// What was heard of that program, once something is.
    pub(super) async fn heard(&mut self) -> Option<Result<Came, JoinError>> {
        let heard = self.asking.join_next().await?;
        Some(heard.map(Came))
    }

    /// When there is something to do about them; `asked`, if that program can
    /// be asked.
    pub(super) fn wake(&self, asked: bool) -> Option<Instant> {
        let again = (asked && !self.busy).then_some(self.again.at);
        let adding = self.adding.values().map(|adding| adding.until);
        adding.chain(again).min()
    }

    /// `service` was added or removed: what was heard of it is of before.
    pub(super) fn changed(&mut self, service: &str) {
        self.stood.remove(service);
        self.again = Again::now(SERVICE_WAIT);
    }

    /// Holds the answer to whoever added `service` by change `number` until
    /// it runs, or cannot.
    pub(super) fn hold(&mut self, service: String, number: u64, answer: oneshot::Sender<Answer>) {
        let until = Instant::now() + STARTING;
        let adding = Adding {
            number,
            answer,
            until,
        };
        self.adding.insert(service, adding);
    }

    fn stands(&mut self, service: &str, runs: bool, why: Option<String>) {
        let owed = None;
        let stood = Stood {
            runs,
            why,
            owed,
            needs: None,
        };
        self.stood.insert(service.to_owned(), stood);
    }

    /// Lets whoever added `service` go: it is in the log, and that is all
    /// there is to say yet.
    fn let_go(&mut self, service: &str) {
        if let Some(adding) = self.adding.remove(service) {
            let _ = adding.answer.send(Ok((adding.number, None)));
        }
    }
}

/// Something that program answered.
pub(super) struct Came(Heard);

impl<L, G, S, D> Runner<L, G, S, D>
where
    L: Log + Send + Sync,
    G: Control + Send + Sync,
    S: Forgetful + Files + Folders,
    D: Disk + Send + Sync + 'static,
{
    /// Whether that program can be asked for anything: the home has one, and
    /// the gateway serves by the newest change.
    pub(super) fn can_ask_there(&self) -> bool {
        let there = self.catalog.there().next().is_some();
        there && self.at_end && self.brought && self.kept.stands()
    }

    /// Asks that program how its services stand, if it is time to.
    pub(super) fn ask_there(&mut self) {
        if self.there.busy || !self.there.again.due() || !self.can_ask_there() {
            return;
        }
        self.there.busy = true;
        let services = self.services.clone();
        let ask = async move { Heard::Stand(services.services().await) };
        self.there.asking.spawn(ask);
    }

    /// Takes in what that program answered, and does what is next.
    pub(super) async fn heard_there(&mut self, came: Result<Came, JoinError>) {
        self.there.busy = false;
        let Ok(Came(heard)) = came else {
            self.there.again.failed();
            return;
        };
        match heard {
            // The gateway stands somewhere else meanwhile: asked again once it
            // was brought to where the household is.
            Heard::Stand(Ok(_)) if !self.can_ask_there() => {
                self.there.again.at = Instant::now();
            }
            Heard::Stand(Ok(stand)) => self.step_there(&stand).await,
            Heard::Stand(Err(missed)) => {
                let why = format!("the program that runs it, where the files are: {missed}");
                let services: Vec<String> = self.catalog.there().map(str::to_owned).collect();
                for service in services {
                    self.there.stands(&service, false, Some(why.clone()));
                    self.there.let_go(&service);
                }
                self.there.again.failed();
            }
            Heard::Started(service, Ok(standing)) if !standing.paired => {
                self.not_started(&service, said(&standing)).await;
            }
            // What came of it, `services` says.
            Heard::Started(service, Ok(_)) => {
                self.there.again.at = Instant::now();
                // It may have lost what it was told.
                if service == DRIVE {
                    self.telling.changed();
                }
            }
            Heard::Stopped(_, Ok(_)) => self.there.again.at = Instant::now(),
            // One that was thought lost has paired it meanwhile.
            Heard::Started(service, Err(Missed::Refused(fault)))
                if fault.code != Code::Conflict =>
            {
                self.not_started(&service, fault.to_string()).await;
            }
            Heard::Started(service, Err(missed)) => {
                self.there.stands(&service, false, Some(missed.to_string()));
                self.there.again.failed();
            }
            Heard::Stopped(service, Err(missed)) => {
                self.there.stands(&service, true, Some(missed.to_string()));
                self.there.again.failed();
            }
        }
    }

    /// Does what is next about the services, now that they `stand` so.
    async fn step_there(&mut self, stand: &[Standing]) {
        // One call at a time: how the others stand is asked again after it.
        let mut next: Option<(String, Next)> = None;
        let mut settled = true;
        let services: Vec<String> = self.catalog.there().map(str::to_owned).collect();
        for service in services {
            let wanted = self.kept.home.services.contains(&service);
            // Something that setup did not start is not its to stop.
            if !wanted && self.kept.files.owed(&service).is_none() {
                self.there.stood.remove(&service);
                continue;
            }
            let called = called(&service);
            let stands = stand.iter().find(|stands| stands.service == called);
            if stands.is_none() && wanted {
                let why = format!("no service called {called} can run where the files are");
                self.not_started(&service, why).await;
                settled = false;
                continue;
            }
            let gone = Standing {
                service: called.to_owned(),
                paired: false,
                key: None,
                up: false,
                said: Vec::new(),
            };
            let stands = stands.unwrap_or(&gone);
            let apps = self.catalog.apps(&service);
            let before = self.kept.files.clone();
            let files = &mut self.kept.files;
            let step = files.step(&self.gateway, &service, &apps, wanted, stands);
            let step = step.await;
            if matches!(step, Ok(Next::Nothing)) {
                let was_owed = self.kept.files.settled(&service);
                // It could not be told before it ran.
                if was_owed && self.kept.folders.holds_back(&service) {
                    self.telling.changed();
                }
            }
            self.saved &= self.kept.files == before;
            match step {
                Ok(Next::Nothing) => self.there.stands(&service, wanted, None),
                Ok(Next::Wait) => {
                    self.there.stands(&service, false, Some(said(stands)));
                    settled = false;
                }
                Ok(step @ (Next::Start | Next::Stop)) => {
                    next.get_or_insert((service, step));
                }
                Err(held) => {
                    let why = held.to_string();
                    if matches!(held, Held::Gateway(_)) {
                        self.troubles.gateway = Some(why.clone());
                    }
                    self.there.stands(&service, false, Some(why));
                    settled = false;
                }
            }
        }
        match next {
            Some((service, Next::Start)) => self.start_there(service).await,
            Some((service, _)) => {
                let services = self.services.clone();
                self.there.busy = true;
                self.there.asking.spawn(async move {
                    let answer = services.stop(called(&service)).await;
                    Heard::Stopped(service, answer)
                });
            }
            None if settled => self.there.again.worked(LOOK_THERE),
            None => self.there.again.failed(),
        }
    }

    /// Has that program start `service`, with a ticket of its own.
    async fn start_there(&mut self, service: String) {
        let ticket = match gateway::issue_back_end(&self.gateway).await {
            Ok(ticket) => ticket,
            Err(e) => {
                self.troubles.gateway = Some(e.to_string());
                self.there.stands(&service, false, Some(e.to_string()));
                self.there.again.failed();
                return;
            }
        };
        // Kept before it is given away: see `files`.
        self.kept.files.issued(&service, ticket.id());
        self.saved = false;
        self.save().await;
        if !self.saved {
            let why = self.troubles.disk.clone();
            self.there.stands(&service, false, why);
            self.there.again.failed();
            return;
        }
        let services = self.services.clone();
        self.there.busy = true;
        self.there.asking.spawn(async move {
            let answer = services.start(called(&service), &ticket).await;
            Heard::Started(service, answer)
        });
    }

    /// `service` cannot start. Whoever is waiting for it is told, and it is
    /// taken out of the log again.
    async fn not_started(&mut self, service: &str, why: String) {
        self.there.stands(service, false, Some(why.clone()));
        self.there.again.failed();
        // Someone removed it meanwhile, or no one waits any more.
        if !self.kept.home.services.contains(service) {
            return;
        }
        let Some(adding) = self.there.adding.remove(service) else {
            return;
        };
        let undo = Change::RemoveService {
            service: service.to_owned(),
        };
        let answer = match self.write(None, &undo).await {
            Ok(_) => Err(Fault::new(Code::NotStarted, why)),
            // It is in the log still, and is tried again.
            Err(_) => Ok((adding.number, None)),
        };
        let _ = adding.answer.send(answer);
    }

    /// Lets those go who wait for a service that runs by now, was removed
    /// meanwhile, or takes too long.
    pub(super) fn answer_those_who_added(&mut self) {
        let now = Instant::now();
        let waiting = self.there.adding.iter();
        let over: Vec<String> = waiting
            .filter(|(service, adding)| {
                let added = self.kept.home.services.contains(*service);
                let owed = self.kept.files.owed(service).is_some();
                !added || !owed || adding.until <= now
            })
            .map(|(service, _)| service.clone())
            .collect();
        for service in over {
            self.there.let_go(&service);
        }
    }

    /// How each of these services stands that the household has, or that has
    /// yet to stop, and any other that no device may use yet.
    pub(super) fn stood(&self) -> BTreeMap<String, Stood> {
        let services = self.catalog.there().filter_map(|service| {
            let owed = self.kept.files.owed(service);
            if owed.is_none() && !self.kept.home.services.contains(service) {
                return None;
            }
            let stood = self.there.stood.get(service).cloned();
            let stood = Stood {
                needs: None,
                owed,
                ..stood.unwrap_or_default()
            };
            Some((service.to_owned(), stood))
        });
        let mut stood: BTreeMap<String, Stood> = services.collect();
        self.held_back(&mut stood);
        self.library_stands(&mut stood);
        stood
    }
}

/// What the program there calls `service`.
fn called(service: &str) -> &str {
    Catalog::called_there(service).unwrap_or(service)
}

/// What a service last said, for people.
fn said(stands: &Standing) -> String {
    match stands.said.is_empty() {
        true => "it did not say why it does not run".into(),
        false => stands.said.join("\n"),
    }
}
