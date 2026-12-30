//! What setup does for as long as it runs: it follows the household's log,
//! brings the gateway to it, has services forget whom they lost, and has those
//! that run where the files are started and stopped ([`crate::files`]).
//!
//! One task does all of it ([`Runner::run`]), so changes are made one after
//! another, in the log's order. What owners ask for reaches it through a
//! [`Handle`], which also shows where things stand ([`View`]).
//!
//! **The log is read to its end first.** Every change is taken in, in order,
//! and the gateway is told nothing until the newest is. A gateway that has
//! started again serves no person's device until it is given the household;
//! given one from before the newest change, it would serve a device removed
//! since. For the same reason a change whose write was not answered stops
//! setup from telling the gateway anything until the log says whether it was
//! made.
//!
//! **Nothing is shown as done before it is kept.** [`View::done`] says only
//! what the [`Store`] has on disk, so what an owner was told is done is so
//! after any crash.
//!
//! **Every step can be taken twice.** Setup may stop between any two, and
//! any answer may be lost. The gateway is told what is to be true and not
//! what changed, a write names the change it follows, and a `forget` the
//! change it is owed for.
//!
//! See `docs/setup.md`, "The household" and "Pairing a device".

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kuri_link::TicketState;
use kuri_pub::library::{AddLibraryArgs, LibraryFolders};
use kuri_pub::{Code, Fault};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use crate::apart::Apart;
use crate::catalog::{Catalog, DOTS, DRIVE, LIBRARY};
use crate::files::Files;
use crate::folders::Folders;
use crate::forgets::Forget;
use crate::gateway::{self, BackEnds, Control, Phones, Stands, TICKET_LIFE};
use crate::grants::{Services, asks_for_previews};
use crate::household::{Change, Device, Home, Role};
use crate::log::{Entry, Log, LogError, MOVED};
use crate::state::{Disk, Kept, NotTaken, ReadError, Store};

mod checks;
mod folders;
mod there;

use checks::Checking;
use folders::Telling;
pub use there::Stood;
use there::There;

/// How often the gateway is asked where it stands, which is how setup learns
/// that it has started again.
const LOOK: Duration = Duration::from_secs(2);
/// How often a ticket not yet redeemed is asked about. A device just paired
/// may use nothing until setup has heard of it.
const LOOK_FOR_DEVICES: Duration = Duration::from_secs(1);
/// How often the log is read when nothing asks for it. Only setup writes it,
/// so this finds nothing, unless something else did as setup.
const FOLLOW: Duration = Duration::from_secs(60);
/// The wait before what failed is tried again, twice as long each time.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest wait before the log is read again. A gateway that started
/// again serves no one until it was.
const LOG_WAIT: Duration = Duration::from_secs(8);
/// For how long a ticket to look is given again to the device that asked for
/// it. It can be redeemed for a while after that, by whoever is given it last.
const LOOK_AGAIN: Duration = TICKET_LIFE.checked_div(2).unwrap();
/// The longest wait before a service that did not answer is asked again.
const SERVICE_WAIT: Duration = Duration::from_secs(60);
/// For how long a change whose write is not answered is tried again, and the
/// pause between two tries.
const WRITING: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(500);

/// The services of the home, as setup calls them.
pub trait Forgetful: Send + Sync + 'static {
    /// Asks `app` to forget the person. Whether it has answered that it did;
    /// if not, why.
    fn forget(&self, app: &str, forget: &Forget)
    -> impl Future<Output = Result<(), String>> + Send;
}

/// What came of a `forget`.
struct Forgot {
    forget: Forget,
    /// The services that were asked, the one that owes it among them.
    asked: BTreeSet<String>,
    /// Whether all have answered that they did; if not, why.
    answer: Result<(), String>,
}

/// Has `apps`, each with the service whose it is, forget the person one after
/// another: none is asked before the one before it has answered. Begun again
/// after a failure, it begins with the first, which answers again. With no
/// `apps` there is nothing to ask, and it is done. They are `None` for a
/// service this setup does not know, which has not forgotten anyone.
async fn forget_in_turn(
    services: Arc<impl Forgetful>,
    forget: Forget,
    apps: Option<Vec<(String, String)>>,
) -> Forgot {
    let mut answer = match apps {
        None => Err(format!("this setup does not know {}", forget.service)),
        Some(_) => Ok(()),
    };
    let apps = apps.unwrap_or_default();
    let services_of = apps.iter().map(|(service, _)| service.clone());
    let asked = services_of.chain([forget.service.clone()]).collect();
    for (_, app) in &apps {
        answer = services.forget(app, &forget).await;
        if let Err(why) = &mut answer {
            if apps.len() > 1 {
                *why = format!("{app}: {why}");
            }
            break;
        }
    }
    Forgot {
        forget,
        asked,
        answer,
    }
}

/// Where things stand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The household after the last change taken in.
    pub home: Home,
    /// That change's number.
    pub number: u64,
    /// The last change that is done, as are all before it.
    pub done: u64,
    /// The devices of the household that the gateway does not hold as what
    /// they are there, and that may use nothing.
    pub astray: BTreeSet<String>,
    /// By device, the apps it may use as what the household has it as; none
    /// of one that may not ask which.
    pub apps: BTreeMap<String, BTreeSet<String>>,
    /// What services have yet to forget, each with why it has not, if it
    /// was asked.
    pub owed: Vec<(Forget, Option<String>)>,
    /// How those services stand that run where the files are, of those the
    /// household has and those that have yet to stop; and any other that no
    /// device may use yet.
    pub there: BTreeMap<String, Stood>,
    /// What keeps setup from going on.
    pub trouble: Option<String>,
}

/// A ticket the gateway issued, once the household holds it.
#[derive(Clone)]
pub struct Paired {
    /// The number of the change that says so.
    pub number: u64,
    /// The ticket, which whoever holds it can redeem.
    pub ticket: kuri_link::Ticket,
    /// Until when, in seconds since 1970.
    pub expires: u64,
}

/// What is asked for: a preview by the device it names, and the rest by an
/// owner.
enum Wanted {
    Change(Change),
    Pair { device: Device, origin: String },
    Preview { by: String, origin: String },
}

/// What came of it: a change's number, and the ticket of a pairing.
type Answer = Result<(u64, Option<Paired>), Fault>;

/// What reaches setup through a [`Handle`].
enum Asked {
    Request(Request),
    Library(folders::Wanted),
}

struct Request {
    /// The owner who asks, whom the household must still hold as one when
    /// their turn comes; none for whoever runs setup's machine, and for what
    /// takes no owner.
    by: Option<String>,
    wanted: Wanted,
    answer: oneshot::Sender<Answer>,
}

/// Where owners' requests go in and what they are shown comes out.
#[derive(Clone)]
pub struct Handle {
    requests: mpsc::Sender<Asked>,
    view: watch::Receiver<Arc<View>>,
}

impl Handle {
    /// Where things stand now.
    pub fn view(&self) -> Arc<View> {
        self.view.borrow().clone()
    }

    /// Where things stand, as it changes.
    pub fn views(&self) -> watch::Receiver<Arc<View>> {
        self.view.clone()
    }

    /// Makes `change` for the owner `by`, or for whoever runs this machine;
    /// its number, once the household's log holds it.
    pub async fn change(&self, by: Option<&str>, change: Change) -> Result<u64, Fault> {
        let (number, _) = self.ask(by, Wanted::Change(change)).await?;
        Ok(number)
    }

    /// A ticket that makes the device that redeems it `device`. A page's is
    /// good on the page at `origin` alone.
    pub async fn pair(
        &self,
        by: Option<&str>,
        device: Device,
        origin: &str,
    ) -> Result<Paired, Fault> {
        let origin = origin.to_owned();
        let (_, paired) = self.ask(by, Wanted::Pair { device, origin }).await?;
        paired.ok_or_else(stopping)
    }

    /// A ticket for a preview page, for whoever the device `by` is paired for
    /// and good on the page at `origin` alone. While one that it was given is
    /// out, it is given that one again.
    pub async fn preview(&self, by: &str, origin: &str) -> Result<Paired, Fault> {
        let (by, origin) = (by.to_owned(), origin.to_owned());
        let wanted = Wanted::Preview { by, origin };
        let (_, paired) = self.ask(None, wanted).await?;
        paired.ok_or_else(stopping)
    }

    /// Has the library make one of a folder, for the owner `by`, or for
    /// whoever runs this machine, once the drive was told to keep the folder
    /// out. What the library says it made.
    pub async fn add_library(
        &self,
        by: Option<&str>,
        new: AddLibraryArgs,
    ) -> Result<LibraryFolders, Fault> {
        let (answer, answered) = oneshot::channel();
        let by = by.map(str::to_owned);
        let wanted = Asked::Library(folders::Wanted { by, new, answer });
        self.requests.send(wanted).await.map_err(|_| stopping())?;
        answered.await.map_err(|_| stopping())?
    }

    async fn ask(&self, by: Option<&str>, wanted: Wanted) -> Answer {
        let (answer, answered) = oneshot::channel();
        let request = Request {
            by: by.map(str::to_owned),
            wanted,
            answer,
        };
        let request = Asked::Request(request);
        self.requests.send(request).await.map_err(|_| stopping())?;
        answered.await.map_err(|_| stopping())?
    }

    /// Waits until change `number` is done, for `wait` at most; whether it
    /// is. Not while it waits for something that has just failed: that is
    /// tried again, and may take as long as a machine is off.
    pub async fn done(&self, number: u64, wait: Duration) -> bool {
        let mut view = self.view.clone();
        let over = view.wait_for(|view| view.done >= number || view.waits(number));
        let over = tokio::time::timeout(wait, over).await;
        matches!(over, Ok(Ok(view)) if view.done >= number)
    }
}

impl View {
    /// Whether change `number` waits for what an earlier one does, or for a
    /// service to start or stop, that was tried and failed. What was in the way
    /// before that change was taken in may not be since.
    fn waits(&self, number: u64) -> bool {
        let mut forgets = self.owed.iter();
        let mut there = self.there.values();
        self.number >= number
            && (forgets.any(|(forget, why)| why.is_some() && forget.number < number)
                || there.any(|s| s.why.is_some() && s.owed.is_some_and(|n| n <= number)))
    }
}

/// A preview page of `person`'s.
fn preview_of(person: &str) -> Device {
    Device {
        person: person.to_owned(),
        role: Role::Preview,
        agent: None,
    }
}

fn stopping() -> Fault {
    Fault::new(
        Code::Unanswered,
        "setup is stopping; the change may have been made, or not",
    )
}

/// When to do something again.
struct Again {
    at: Instant,
    wait: Duration,
    longest: Duration,
}

impl Again {
    /// Due now, and after failures `longest` later at most.
    fn now(longest: Duration) -> Again {
        Again {
            at: Instant::now(),
            wait: FIRST_WAIT,
            longest,
        }
    }

    fn due(&self) -> bool {
        self.at <= Instant::now()
    }

    fn failed(&mut self) {
        self.at = Instant::now() + self.wait;
        self.wait = (self.wait * 2).min(self.longest);
    }

    fn worked(&mut self, next: Duration) {
        self.at = Instant::now() + next;
        self.wait = FIRST_WAIT;
    }
}

/// A service that owes a `forget`.
struct Owing {
    busy: bool,
    again: Again,
    /// Whom it was asked about last, so that one it cannot forget keeps it
    /// from forgetting no one else.
    last: Option<String>,
    /// Why it did not answer that it forgot them, by person.
    why: BTreeMap<String, String>,
}

/// A ticket to look at what was made for someone, and until when the device
/// that asked for it is given it again.
struct Look {
    paired: Paired,
    until: Instant,
}

/// What keeps setup from going on.
#[derive(Default)]
struct Troubles {
    log: Option<String>,
    apart: Option<String>,
    gateway: Option<String>,
    disk: Option<String>,
}

/// Setup at work.
pub struct Runner<L, G, S, D> {
    log: L,
    gateway: G,
    services: Arc<S>,
    catalog: Catalog,
    store: Store<D>,
    kept: Kept,
    /// Whether the store has `kept`.
    saved: bool,
    /// Whether the last change of `kept` is the log's newest.
    at_end: bool,
    /// Whether the gateway was found to serve by `kept`, or brought to it,
    /// since setup started, and not found otherwise since.
    brought: bool,
    astray: BTreeSet<String>,
    /// The last change after which kuri-dot was found to have the same devices
    /// as setup.
    agreed: u64,
    /// Another one, after which it was not, and what was apart.
    apart: Option<(u64, Apart)>,
    compare: Again,
    follow: Again,
    look: Instant,
    look_for_devices: Instant,
    asked: BTreeMap<String, Owing>,
    asking: JoinSet<Forgot>,
    /// By device that asked for one, the ticket to look that it was given
    /// last. A ticket is a secret, and is kept nowhere else.
    looks: BTreeMap<String, Look>,
    there: There,
    telling: Telling,
    checking: Checking,
    troubles: Troubles,
    requests: mpsc::Receiver<Asked>,
    view: watch::Sender<Arc<View>>,
    done: u64,
}

impl<L, G, S, D> Runner<L, G, S, D>
where
    L: Log + Send + Sync,
    G: Control + Send + Sync,
    S: Forgetful + Files + Folders,
    D: Disk + Send + Sync + 'static,
{
    /// Setup as `store` has it, for a home whose services are `catalog`'s.
    pub fn new(
        log: L,
        gateway: G,
        services: S,
        catalog: Catalog,
        store: Store<D>,
    ) -> Result<(Self, Handle), ReadError> {
        let kept = store.read()?;
        let saved = kept.is_some();
        let mut kept = kept.unwrap_or_default();
        let (requests_in, requests) = mpsc::channel(16);
        let (view, view_out) = watch::channel(Arc::default());
        let now = Instant::now();
        let done = kept.done();
        // One that is started by hand from now on is no longer setup's to
        // wait for.
        kept.files.only(|service| catalog.is_there(service));
        let mut runner = Runner {
            log,
            gateway,
            services: Arc::new(services),
            catalog,
            store,
            done,
            kept,
            saved,
            at_end: false,
            brought: false,
            astray: BTreeSet::new(),
            agreed: 0,
            apart: None,
            compare: Again::now(LOG_WAIT),
            follow: Again::now(LOG_WAIT),
            look: now,
            look_for_devices: now,
            asked: BTreeMap::new(),
            asking: JoinSet::new(),
            looks: BTreeMap::new(),
            there: There::new(),
            telling: Telling::new(),
            checking: Checking::new(),
            troubles: Troubles::default(),
            requests,
            view,
        };
        runner.show();
        let handle = Handle {
            requests: requests_in,
            view: view_out,
        };
        Ok((runner, handle))
    }

    /// Runs until every [`Handle`] is gone.
    pub async fn run(mut self) {
        loop {
            self.go_on().await;
            let wake = self.wake();
            tokio::select! {
                biased;
                Some(answer) = self.asking.join_next(), if !self.asking.is_empty() => {
                    self.heard(answer);
                }
                Some(came) = self.there.heard() => self.heard_there(came).await,
                Some(came) = self.telling.heard() => self.came(came).await,
                Some(found) = self.checking.heard() => self.checked(found),
                asked = self.requests.recv() => match asked {
                    Some(Asked::Request(request)) => self.serve(request).await,
                    Some(Asked::Library(wanted)) => self.telling.wants(wanted),
                    None => return,
                },
                () = tokio::time::sleep_until(wake) => {}
            }
        }
    }

    /// Does what can be done now.
    async fn go_on(&mut self) {
        if self.follow.due() {
            self.follow().await;
            if self.at_end
                && let Err(e) = self.mend().await
            {
                // That the gateway is away is said by itself.
                let why = (e.code != Code::Gateway).then(|| e.to_string());
                self.troubles.log = why;
                self.follow.failed();
            }
        }
        if self.look <= Instant::now() {
            self.look().await;
        }
        self.bring().await;
        if self.look_for_devices <= Instant::now() {
            self.tickets().await;
            self.bring().await;
        }
        self.save().await;
        self.ask();
        self.ask_there();
        self.tell().await;
        self.check_library();
        self.show();
        self.answer_those_who_added();
    }

    /// When there is something to do without anyone asking.
    fn wake(&self) -> Instant {
        let mut wake = self.follow.at.min(self.look).min(self.look_for_devices);
        if self.brought {
            let resting = self.asked.values().filter(|asked| !asked.busy);
            wake = resting.map(|asked| asked.again.at).fold(wake, Instant::min);
        }
        let there = self.there.wake(self.can_ask_there());
        let telling = self.telling.wake(self.tells());
        let checking = self.checking.wake(self.checks());
        let more = there.into_iter().chain(telling).chain(checking);
        more.fold(wake, Instant::min)
    }

    /// Takes in what the log has after the last change taken in, and says
    /// what that was.
    async fn follow(&mut self) -> Vec<Entry> {
        let mut taken = Vec::new();
        let followed = self.read_to_the_end(&mut taken).await;
        self.troubles.log = followed.as_ref().err().map(LogError::to_string);
        match followed {
            Ok(()) => {
                self.at_end = true;
                self.follow.worked(FOLLOW);
            }
            Err(e) => {
                // One that only did not answer says nothing about its end.
                if !matches!(e, LogError::Unanswered(_)) {
                    self.at_end = false;
                }
                self.follow.failed();
            }
        }
        taken
    }

    async fn read_to_the_end(&mut self, taken: &mut Vec<Entry>) -> Result<(), LogError> {
        loop {
            let after = self.kept.number();
            let page = self.log.read(after).await?;
            if page.newest == after {
                return Ok(());
            }
            self.at_end = false;
            if page.newest < after {
                return Err(LogError::Unreadable(format!(
                    "it ends at change {}, and setup has taken in {after}",
                    page.newest
                )));
            }
            if page.entries.is_empty() {
                return Err(LogError::Unreadable(format!(
                    "it has changes up to {}, and shows none after {after}",
                    page.newest
                )));
            }
            for entry in page.entries {
                self.take(entry.number, &entry.change)
                    .map_err(|e| LogError::Unreadable(e.to_string()))?;
                taken.push(entry);
            }
        }
    }

    /// Takes in `change`, the one with `number`.
    fn take(&mut self, number: u64, change: &Change) -> Result<(), NotTaken> {
        self.kept.take(number, change)?;
        self.saved = false;
        if let Change::AddService { service } | Change::RemoveService { service } = change {
            if self.catalog.is_there(service) {
                self.kept.files.changed(service, number);
                self.there.changed(service);
            }
            if [DRIVE, LIBRARY].contains(&service.as_str()) {
                self.telling.changed();
            }
            if service == LIBRARY {
                self.checking.changed();
            }
        }
        Ok(())
    }

    /// Asks the gateway where it stands.
    async fn look(&mut self) {
        let stands = gateway::stands(&self.gateway).await;
        self.troubles.gateway = stands.as_ref().err().map(|e| e.to_string());
        if stands.ok() != Some(Stands::At(self.kept.gateway.number())) {
            self.brought = false;
        }
        self.look = Instant::now() + LOOK;
    }

    /// Asks kuri-dot whether it has the same devices as setup after the newest
    /// change, if that was not found yet and it is time to. Whether there is
    /// anything new to tell the gateway.
    async fn compare(&mut self) -> bool {
        let number = self.kept.number();
        if self.agreed == number {
            return true;
        }
        let asked = self.apart.as_ref().is_some_and(|(at, _)| *at == number);
        if asked && !self.compare.due() {
            return false;
        }
        let (apart, why) = match self.log.state().await {
            Ok(state) if state.number == number => {
                let apart = Apart::between(&self.kept.home, &state.household);
                if apart.is_none() {
                    self.agreed = number;
                    self.apart = None;
                    self.troubles.apart = None;
                    self.compare = Again::now(LOG_WAIT);
                    return true;
                }
                let why = apart.to_string();
                (apart, why)
            }
            // Not only setup writes it, or it was lost.
            Ok(state) => {
                let at = state.number;
                let why = format!("the household's log stands at change {at}, not at {number}");
                (Apart::default(), why)
            }
            Err(e) => (Apart::default(), e.to_string()),
        };
        self.apart = Some((number, apart));
        self.troubles.apart = Some(why);
        self.compare.failed();
        true
    }

    /// What devices may use now, by service: the drive not before it was told
    /// which folders to keep out.
    fn serving(&self) -> Services {
        let mut running = self.kept.home.services.clone();
        running.retain(|service| !self.kept.folders.holds_back(service));
        self.catalog.serving(&running)
    }

    /// Brings the gateway to the newest change, unless it is there. As long as
    /// kuri-dot is not known to have the same devices, no one is given
    /// anything by that.
    async fn bring(&mut self) {
        if !self.at_end || self.kept.number() == 0 || (self.brought && self.kept.stands()) {
            return;
        }
        if !self.compare().await {
            return;
        }
        let serving = self.serving();
        let before = self.kept.gateway.clone();
        let apart = self.apart.as_ref().map(|(_, apart)| apart);
        let brought = self.kept.bring(&self.gateway, &serving, apart).await;
        self.saved &= self.kept.gateway == before;
        self.brought = brought.is_ok() && self.apart.is_none();
        match brought {
            Ok(astray) => {
                self.astray = astray;
                self.troubles.gateway = None;
            }
            Err(e) => self.troubles.gateway = Some(e.to_string()),
        }
    }

    /// Writes down which tickets were redeemed, and by which device, and
    /// lets go of those that cannot be redeemed any more. Whether those the
    /// household has now are the ones no one has redeemed.
    async fn tickets(&mut self) -> bool {
        self.look_for_devices = Instant::now()
            + match self.kept.home.tickets.is_empty() {
                true => LOOK,
                false => LOOK_FOR_DEVICES,
            };
        if !self.at_end {
            return false;
        }
        for (name, ticket) in self.kept.home.tickets.clone() {
            // Of one that kuri-dot does not have, it takes no word.
            let apart = self.apart.as_ref();
            if apart.is_some_and(|(_, apart)| apart.tickets.contains_key(&name)) {
                continue;
            }
            let changes = match gateway::ticket(&self.gateway, &name).await {
                Ok(TicketState::Live | TicketState::Redeeming) => continue,
                Ok(TicketState::Gone) => Ok(vec![Change::WithdrawTicket { ticket: name }]),
                Ok(TicketState::Redeemed(key)) => {
                    self.redeemed(name, &ticket.pairs, key.to_string()).await
                }
                Err(e) => Err(e),
            };
            let changes = match changes {
                Ok(changes) => changes,
                Err(e) => {
                    self.troubles.gateway = Some(e.to_string());
                    return false;
                }
            };
            for change in changes {
                if let Err(e) = self.write(None, &change).await {
                    self.troubles.log = Some(e.to_string());
                    return false;
                }
            }
        }
        true
    }

    /// What is to be written of the ticket `ticket`, which pairs a device as
    /// `pairs`, now that the device with the key `device` has redeemed it.
    async fn redeemed(
        &self,
        ticket: String,
        pairs: &Device,
        device: String,
    ) -> Result<Vec<Change>, gateway::ControlError> {
        let phones = Phones::of(&self.gateway).await?;
        let held = self.kept.home.devices.get(&device);
        // Unpaired since, or made something else by another ticket; or what
        // it was already, and to be given again what the ticket took.
        if !phones.hold(&device, pairs) || held == Some(pairs) {
            return Ok(vec![Change::WithdrawTicket { ticket }]);
        }
        let pair = Change::PairDevice {
            device: device.clone(),
            ticket,
        };
        // Passed on from one person to another.
        Ok(match held {
            Some(_) => vec![Change::RemoveDevice { device }, pair],
            None => vec![pair],
        })
    }

    /// Keeps what is not kept yet.
    async fn save(&mut self) {
        if self.saved {
            return;
        }
        let written = self.store.write(&self.kept).await;
        self.saved = written.is_ok();
        self.troubles.disk = written
            .err()
            .map(|e| format!("what setup knows cannot be kept on disk: {e}"));
    }

    /// Asks each service that owes a `forget` for one of those it owes,
    /// unless it is being asked, or has just not answered.
    fn ask(&mut self) {
        let owed = self.kept.due();
        // Those that another's asks for are asked with it, and not before.
        let with_another = |forget: &Forget| {
            Catalog::asked_with(&forget.service).is_some_and(|with| {
                let mut owed = owed.iter();
                owed.any(|other| other.service == with && other.person == forget.person)
            })
        };
        let due: Vec<&Forget> = owed.iter().filter(|f| !with_another(f)).collect();
        let owes = |service: &str| due.iter().any(|f| f.service == service);
        self.asked
            .retain(|service, asked| asked.busy || owes(service));
        // What the gateway was told is as good as undone while it is not
        // known to stand there.
        if !self.brought {
            return;
        }
        let services: BTreeSet<&String> = due.iter().map(|f| &f.service).collect();
        for service in services {
            let asked = self.asked.entry(service.clone()).or_insert_with(|| Owing {
                busy: false,
                again: Again::now(SERVICE_WAIT),
                last: None,
                why: BTreeMap::new(),
            });
            if asked.busy || !asked.again.due() {
                continue;
            }
            let owed = || due.iter().filter(|f| f.service == *service);
            let next = owed().find(|f| Some(&f.person) > asked.last.as_ref());
            let Some(&forget) = next.or_else(|| owed().next()) else {
                continue;
            };
            asked.busy = true;
            asked.last = Some(forget.person.clone());
            let apps = self.catalog.in_turn(service, &self.kept.home.services);
            self.asking
                .spawn(forget_in_turn(self.services.clone(), forget.clone(), apps));
        }
    }

    /// Takes in what a service answered to a `forget`.
    fn heard(&mut self, answer: Result<Forgot, JoinError>) {
        let Ok(Forgot {
            forget,
            asked: services,
            answer,
        }) = answer
        else {
            // Which it was is not known. Asked twice, none is worse off.
            for asked in self.asked.values_mut().filter(|asked| asked.busy) {
                asked.busy = false;
                asked.again.failed();
            }
            return;
        };
        if let Some(asked) = self.asked.get_mut(&forget.service) {
            asked.busy = false;
            match &answer {
                Ok(()) => {
                    asked.again.worked(Duration::ZERO);
                    asked.why.remove(&forget.person);
                }
                Err(why) => {
                    asked.again.failed();
                    asked.why.insert(forget.person.clone(), why.clone());
                }
            }
        }
        if answer.is_err() {
            return;
        }
        // What others owed about the same person was asked for with it.
        for service in services {
            let theirs = Forget {
                service,
                ..forget.clone()
            };
            if self.kept.answered(&theirs) {
                self.saved = false;
            }
        }
    }

    /// Says where things stand.
    fn show(&mut self) {
        // What is not on disk may be lost, and is not told.
        if self.saved {
            self.done = self.kept.done();
        }
        let owed = self.kept.due().into_iter().map(|forget| {
            let asked = self.asked.get(&forget.service);
            let why = asked.and_then(|asked| asked.why.get(&forget.person).cloned());
            (forget, why)
        });
        let Troubles {
            log,
            apart,
            gateway,
            disk,
        } = &self.troubles;
        let troubles: Vec<&str> = [log, apart, gateway, disk]
            .into_iter()
            .filter_map(Option::as_deref)
            .collect();
        let serving = self.serving();
        let view = View {
            apps: self.kept.apps(&serving),
            home: self.kept.home.clone(),
            number: self.kept.number(),
            done: self.done,
            astray: self.astray.clone(),
            owed: owed.collect(),
            there: self.stood(),
            trouble: (!troubles.is_empty()).then(|| troubles.join("; ")),
        };
        self.view.send_if_modified(|shown| {
            let changed = **shown != view;
            if changed {
                *shown = Arc::new(view);
            }
            changed
        });
    }

    /// Does what an owner asks for.
    async fn serve(&mut self, request: Request) {
        let by = request.by.as_deref();
        // By the household as it is now, and not as it was when setup
        // stopped last.
        let until = Instant::now() + WRITING;
        let answer = match self.catch_up(until, &mut Vec::new()).await {
            Err(e) => Err(e),
            Ok(()) => match request.wanted {
                Wanted::Change(change) => {
                    let starts = match &change {
                        Change::AddService { service } => Some(service.clone()),
                        _ => None,
                    };
                    let made = self.change(by, change).await;
                    let starts = starts.filter(|service| self.catalog.is_there(service));
                    if let (Some(service), Ok(number)) = (starts, &made) {
                        // Answered once it runs, or cannot.
                        self.there.hold(service, *number, request.answer);
                        return;
                    }
                    made.map(|number| (number, None))
                }
                Wanted::Pair { device, origin } => {
                    let paired = self.pair(by, device, &origin).await;
                    paired.map(|paired| (paired.number, Some(paired)))
                }
                Wanted::Preview { by, origin } => {
                    let paired = self.preview(&by, &origin).await;
                    paired.map(|paired| (paired.number, Some(paired)))
                }
            },
        };
        // Whoever asked may have given up waiting. It is done all the same.
        let _ = request.answer.send(answer);
    }

    async fn change(&mut self, by: Option<&str>, change: Change) -> Result<u64, Fault> {
        change
            .names()
            .map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        match &change {
            Change::AddService { service } if !self.catalog.knows(service) => {
                return Err(Fault::new(
                    Code::NotFound,
                    format!("this home cannot run a service called {service:?}"),
                ));
            }
            Change::AddAgent { person, .. } => {
                self.check(by)?;
                self.refuse_minor(person)?;
            }
            // Kuri-dot may have come since setup looked last.
            Change::AddService { service } => self.run_dots(Some(service)).await?,
            // It would be nothing they can use. And someone who then stops
            // being an owner would still have it, by name, so it would never
            // be asked to forget them.
            Change::Grant { service, .. }
                if self.catalog.knows(service) && !self.catalog.is_given(service) =>
            {
                return Err(Fault::new(
                    Code::NotOwner,
                    format!("{service} is for owners alone, and they all have it"),
                ));
            }
            // No ticket is to make a device that its person could no longer
            // have. An owner who cannot stop being one keeps theirs.
            Change::SetOwner {
                person,
                owner: false,
            } if self.has_another_owner(person) => {
                let role = Role::Setup;
                self.withdraw(by, |d| d.person == *person && d.role == role)
                    .await?;
            }
            Change::RemoveDevice { device } => {
                // One that has just redeemed another ticket would be back at
                // once if that were found out after it was removed.
                self.tickets().await;
                // Nor is what it may have asked for to outlive it: a phone
                // is removed when it is lost.
                let removed = self.kept.home.devices.get(device);
                if let Some(removed) = removed.filter(|d| asks_for_previews(d.role)) {
                    let theirs = preview_of(&removed.person);
                    self.withdraw(by, |device| *device == theirs).await?;
                }
            }
            _ => {}
        }
        self.write(by, &change).await
    }

    /// Writes what a log from before this setup may lack: that no program acts
    /// for a minor, and that the home runs what its kuri-dot serves.
    async fn mend(&mut self) -> Result<(), Fault> {
        for change in self.kept.home.without_minors_programs() {
            self.write(None, &change).await?;
        }
        self.run_dots(None).await
    }

    /// Has the home run each of [`DOTS`] that its kuri-dot serves and the log
    /// never said whether the home runs. Without that, kuri-dot would have
    /// it for no one from the first other service on. A home that stopped
    /// running one stays without. `but` is a service that is about to be added
    /// as an owner asked, and not here.
    async fn run_dots(&mut self, but: Option<&str>) -> Result<(), Fault> {
        let home = &self.kept.home;
        let said = |dot: &str| home.services.contains(dot) || home.removed_services.contains(dot);
        let others = DOTS.into_iter().filter(|dot| Some(*dot) != but);
        let unsaid: Vec<&str> = others.filter(|dot| !said(dot)).collect();
        if unsaid.is_empty() {
            return Ok(());
        }
        let paired = BackEnds::of(&self.gateway).await;
        let paired = paired.map_err(|e| Fault::new(Code::Gateway, e.to_string()))?;
        for dot in unsaid {
            if paired.serve(dot) {
                let service = dot.to_owned();
                self.write(None, &Change::AddService { service }).await?;
            }
        }
        Ok(())
    }

    /// Refuses an agent for `person`, of either kind, if they are a minor:
    /// whatever kuri-dot would allow, and before it is asked.
    fn refuse_minor(&self, person: &str) -> Result<(), Fault> {
        match self.kept.home.is_minor(person) {
            true => Err(Fault::new(
                Code::MinorAgent,
                format!("{person} is a minor, and no agent is for one"),
            )),
            false => Ok(()),
        }
    }

    /// Refuses to pair a program called `name` for `person` as kuri-dot does:
    /// under the name of anyone it is not.
    fn check_agent(&self, name: &str, person: &str) -> Result<(), Fault> {
        let home = &self.kept.home;
        let refused = |code, why| Err(Fault::new(code, why));
        match home.agents.get(name) {
            Some(agent) if agent.person == person => Ok(()),
            Some(agent) => {
                let whose = &agent.person;
                let why = format!("{name} is {whose}'s agent, and acts for no one else");
                refused(Code::NotFound, why)
            }
            None if home.used(name) => {
                let why = format!("{name} is or was the name of someone else in the household");
                refused(Code::NameUsed, why)
            }
            None => Ok(()),
        }
    }

    fn has_another_owner(&self, person: &str) -> bool {
        let mut persons = self.kept.home.persons.iter();
        persons.any(|(name, resident)| resident.owner && name != person)
    }

    /// Refuses `by` if the household does not hold them as an owner. The
    /// claims a request came with may be of a moment ago.
    fn check(&self, by: Option<&str>) -> Result<(), Fault> {
        let Some(by) = by else {
            return Ok(());
        };
        let owner = self.kept.home.persons.get(by).is_some_and(|r| r.owner);
        if owner {
            Ok(())
        } else {
            Err(Fault::new(Code::NotOwner, format!("{by} is not an owner")))
        }
    }

    async fn pair(
        &mut self,
        by: Option<&str>,
        device: Device,
        origin: &str,
    ) -> Result<Paired, Fault> {
        self.check(by)?;
        let person = &device.person;
        let Some(resident) = self.kept.home.persons.get(person) else {
            return Err(Fault::new(
                Code::NotFound,
                format!("no {person} in the household"),
            ));
        };
        if device.role == Role::Setup && !resident.owner {
            return Err(Fault::new(
                Code::NotOwner,
                format!("{person} is not an owner, so a setup page of theirs could set nothing up"),
            ));
        }
        if device.role == Role::Agent {
            self.refuse_minor(person)?;
        }
        if let Some(agent) = &device.agent {
            self.check_agent(agent, person)?;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let expires = (now.unwrap_or_default() + TICKET_LIFE).as_secs();
        let issued = |ticket: &str| Change::IssueTicket {
            ticket: ticket.to_owned(),
            person: device.person.clone(),
            role: device.role,
            agent: device.agent.clone(),
            expires,
        };
        // What the household would not hold is refused before the gateway
        // is asked, in words that are to be names and no more.
        let mut home = self.kept.home.clone();
        home.take(&issued("checked"))
            .map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        let refused = |e: gateway::ControlError| Fault::new(Code::Gateway, e.to_string());
        let ticket = gateway::issue(&self.gateway, &device, origin)
            .await
            .map_err(refused)?;
        let name = ticket.id();
        match self.write(by, &issued(&name)).await {
            Ok(number) => Ok(Paired {
                number,
                ticket,
                expires,
            }),
            Err(e) => {
                // No one was given it, and no one is to be.
                let _ = gateway::withdraw(&self.gateway, &name).await;
                Err(e)
            }
        }
    }

    /// Withdraws the tickets that would each pair a device such as `pairs`
    /// picks.
    async fn withdraw(
        &mut self,
        by: Option<&str>,
        pairs: impl Fn(&Device) -> bool,
    ) -> Result<(), Fault> {
        let tickets = self.kept.home.tickets.iter();
        let picked = tickets.filter(|(_, ticket)| pairs(&ticket.pairs));
        let names: Vec<String> = picked.map(|(name, _)| name.clone()).collect();
        for ticket in names {
            self.write(by, &Change::WithdrawTicket { ticket }).await?;
        }
        Ok(())
    }

    async fn preview(&mut self, by: &str, origin: &str) -> Result<Paired, Fault> {
        // As the household has it now: it may have been removed since it
        // asked.
        let asks = self.kept.home.devices.get(by);
        let Some(asks) = asks.filter(|device| asks_for_previews(device.role)) else {
            return Err(Fault::new(
                Code::NoPerson,
                "only the native app and the setup page of someone in this home may ask for this",
            ));
        };
        let device = preview_of(&asks.person);
        // A page that has just redeemed one is a device by now, and stays: its
        // ticket withdrawn, it would be unpaired.
        if self.kept.home.tickets.values().any(|t| t.pairs == device) && !self.tickets().await {
            let why = "it did not say whether the ticket before was redeemed; ask again";
            return Err(Fault::new(Code::Gateway, why));
        }
        let home = &self.kept.home;
        self.looks
            .retain(|_, look| home.tickets.contains_key(&look.paired.ticket.id()));
        // Asked again, there is one ticket still, and nothing to write. One
        // about to run out would do whoever is given it no good. One from
        // before the device was passed on is for the person who had it.
        if let Some(look) = self.looks.get(by)
            && home.tickets[&look.paired.ticket.id()].pairs == device
            && Instant::now() < look.until
        {
            return Ok(look.paired.clone());
        }
        // So this one goes, and any that no device can be given again: those
        // of a setup that ran before.
        let others = self.looks.iter().filter(|(device, _)| *device != by);
        let others: BTreeSet<String> = others.map(|(_, look)| look.paired.ticket.id()).collect();
        let tickets = self.kept.home.tickets.iter();
        let old: Vec<String> = tickets
            .filter(|(name, ticket)| ticket.pairs == device && !others.contains(*name))
            .map(|(name, _)| name.clone())
            .collect();
        for ticket in old {
            self.write(None, &Change::WithdrawTicket { ticket }).await?;
        }
        let until = Instant::now() + LOOK_AGAIN;
        let paired = self.pair(None, device, origin).await?;
        let look = Look {
            paired: paired.clone(),
            until,
        };
        self.looks.insert(by.to_owned(), look);
        Ok(paired)
    }

    /// Reads the log to its end, unless it has been; tries until `until`.
    /// Adds what it took in to `taken`, however it ends.
    async fn catch_up(&mut self, until: Instant, taken: &mut Vec<Entry>) -> Result<(), Fault> {
        loop {
            if !self.at_end {
                taken.extend(self.follow().await);
            }
            if self.at_end {
                return Ok(());
            }
            if Instant::now() >= until {
                let trouble = self.troubles.log.as_deref().unwrap_or_default();
                return Err(Fault::new(
                    Code::Storage,
                    format!("{trouble}; this changed nothing"),
                ));
            }
            tokio::time::sleep(PAUSE).await;
        }
    }

    /// Writes `change` into the log and takes it in; its number.
    async fn write(&mut self, by: Option<&str>, change: &Change) -> Result<u64, Fault> {
        let until = Instant::now() + WRITING;
        // Why the last try is not known to have made it, or not to have.
        let mut tried: Option<LogError> = None;
        // Why it may be made yet, if it may: a write that was not answered
        // can still arrive.
        let mut late: Option<String> = None;
        // What the log had after the last try, by whichever reading.
        let mut taken = Vec::new();
        let unsure = |why: String| {
            Fault::new(
                Code::Unanswered,
                format!("{why}; the change may have been made, or not"),
            )
        };
        loop {
            let caught_up = self.catch_up(until, &mut taken).await;
            if tried.is_some()
                && let Some(entry) = taken.first()
            {
                if entry.change == *change {
                    return Ok(entry.number);
                }
                // One that names a number no longer the newest is refused,
                // however late it arrives.
                late = None;
            }
            if let Err(e) = caught_up {
                return Err(late.map_or(e, unsure));
            }
            if let Some(e) = tried.take() {
                if Instant::now() >= until {
                    let not_made = format!("{e}; this changed nothing");
                    return Err(late.map_or(Fault::new(Code::Storage, not_made), unsure));
                }
                tokio::time::sleep(PAUSE).await;
            }
            self.check(by)?;
            let after = self.kept.number();
            taken.clear();
            let e = match self.log.write(after, change).await {
                Ok(number) => match self.take(number, change) {
                    Ok(()) => return Ok(number),
                    Err(e) => LogError::Unreadable(e.to_string()),
                },
                Err(LogError::Refused(fault)) if !in_doubt(&fault) => return Err(fault),
                Err(e) => e,
            };
            if !matches!(e, LogError::Refused(_)) {
                late = Some(e.to_string());
            }
            // It may have been written, or something else was. The log says.
            self.at_end = false;
            tried = Some(e);
        }
    }
}

/// Whether a refusal of the log leaves open what it holds: something else was
/// written, or its disk failed.
fn in_doubt(fault: &Fault) -> bool {
    fault.code == Code::Storage || fault.code.as_str() == MOVED
}
