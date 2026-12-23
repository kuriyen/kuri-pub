//! Setup stopped at every step it takes, and every answer to it lost.
//!
//! The runner and what it keeps on disk run as they are. Everything outside
//! them is a model in one [`World`]: the household's log, the gateway, the
//! services and the disk. Each thing asked of any of them is one step, and at
//! a step something can go wrong ([`Fate`]). A short story of a household
//! ([`Story`]) runs once with nothing wrong, and then once for each step and
//! each thing that can go wrong there. More runs draw several at once.
//!
//! After every step, the model is held against the log ([`World::check`]):
//!
//! - what a device can use is what a household since the last change that was
//!   shown as done gives it, and never less than what all of those give it;
//! - a service knows no one it was to forget in a change shown as done;
//! - whoever loses pub is forgotten by the builder, the depot and the
//!   previewer one after another;
//! - a service that runs where the files are, and that a change shown as done
//!   removed, does not run, and the gateway lets it in no more;
//! - no device can use the drive, or the library, before the drive was told
//!   the library's folders since that was added, and no library is made of a
//!   folder that the drive does not keep out;
//! - what was shown as done stays done, whoever dies.
//!
//! At the end of each run everything asked for is done, and setup, started
//! once more, says so at once.
//!
//! The model's gateway answers as Kuri Link's own does. `tests/gateway.rs`
//! asks both the same and compares.

mod dot;
mod model;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kuri_link::NodeKey;
use kuri_link::Ticket;
use kuri_pub::Fault;
use kuri_pub::access::{Method, MethodKind};
use kuri_pub::drive::PlaceMet;
use kuri_pub::files::Standing;
use kuri_pub::library::{AddLibraryArgs, Checked, LibraryFolders};
use kuri_pub_setup::catalog::{Catalog, DRIVE, IN_TURN, LIBRARY, PUB};
use kuri_pub_setup::files::{self, Missed};
use kuri_pub_setup::folders::Folders;
use kuri_pub_setup::forgets::{Forget, Forgets};
use kuri_pub_setup::gateway::{Command, Control, ControlError};
use kuri_pub_setup::grants::{Served, Services};
use kuri_pub_setup::household::{Change, Device, Home, Role};
use kuri_pub_setup::log::{Log, LogError, Page, PairsAs, State};
use kuri_pub_setup::runner::{Forgetful, Handle, Runner, View};
use kuri_pub_setup::state::{Disk, ReadError, Store};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use dot::Dot;
use model::{Files, Gateway, Loss, ORIGIN, PREVIEW, Program, Shelves};

/// What goes wrong at a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// Setup dies before the step is taken, or once it is.
    SetupDies { taken: bool },
    /// The machine does, and with it the gateway. Of what was not brought to
    /// the disk, some is lost.
    MachineDies { taken: bool, loss: Loss },
    /// The step is not taken, and setup hears nothing of it.
    NotTaken,
    /// It is taken, and setup hears nothing of it.
    NotHeard,
    /// Setup hears nothing of it, and it is taken so many steps later.
    Late(usize),
    /// The gateway starts again just before it.
    GatewayStarts,
    /// Nothing outside the machine's disk answers for a while.
    Outage,
}

/// Whom a step is asked of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    /// The log, to read it.
    Log,
    /// The log, a service or the program that starts some, to change
    /// something.
    Remote,
    Gateway,
    Disk,
}

impl Of {
    /// What can go wrong with it.
    fn fates(self) -> Vec<Fate> {
        let mut fates = vec![Fate::NotTaken, Fate::NotHeard];
        for taken in [false, true] {
            fates.push(Fate::SetupDies { taken });
            fates.push(Fate::MachineDies {
                taken,
                loss: Loss::All,
            });
            if self == Of::Disk {
                let loss = Loss::Contents;
                fates.push(Fate::MachineDies { taken, loss });
                let loss = Loss::Names;
                fates.push(Fate::MachineDies { taken, loss });
            }
        }
        if self != Of::Disk {
            fates.extend([Fate::GatewayStarts, Fate::Outage]);
        }
        if self == Of::Remote {
            fates.extend([Fate::Late(1), Fate::Late(4), Fate::Late(12)]);
        }
        fates
    }
}

/// What goes wrong in a run.
#[derive(Clone, Debug, Default)]
struct Plan {
    /// By the number of the step.
    fates: BTreeMap<usize, Fate>,
    /// How many of setup's steps a phone waits before it redeems a ticket.
    phone_waits: usize,
}

/// A service of the home, which knows whoever uses it until it is asked to
/// forget them.
#[derive(Debug, Default)]
struct Service {
    knows: BTreeSet<String>,
    /// The last number it was asked to forget each person for.
    forgot: BTreeMap<String, u64>,
}

type Taken = Box<dyn FnOnce(&mut World) + Send>;

/// Everything outside setup, and what is to hold in it.
struct World {
    dot: Dot,
    gateway: Gateway,
    services: BTreeMap<String, Service>,
    /// What runs where the files are, and which services do.
    program: Program,
    there: Names,
    /// Whether the home's kuri-dot has chat.
    chat: bool,
    shelves: Shelves,
    /// The newest change when the drive was told last.
    told_folders: Option<u64>,
    files: Files,

    plan: Plan,
    /// The steps taken so far, each with whom it was asked of.
    steps: Vec<Of>,
    /// Those to be taken yet, each with the step it waits for.
    late: Vec<(usize, Taken)>,
    /// Until when nothing answers.
    outage: Option<Instant>,
    /// Which life of setup this is, and whether it goes on.
    life: u32,
    alive: bool,

    /// The last change an owner was shown as done.
    told: u64,
    /// The newest change setup could know when the gateway last started: it
    /// serves no device by an older household from then on.
    floor: u64,
    /// The first change that was written late, if setup cannot know of it.
    unknown: Option<u64>,
    /// By number, what each device is and may use.
    entitled: Vec<BTreeMap<String, (Device, BTreeSet<String>)>>,
    /// Devices that redeemed a ticket, by key, with its name. The gateway
    /// allows such a device nothing until setup has seen to it.
    redeemed: BTreeMap<String, String>,
    /// As whose the gateway had each device when setup last asked, and those
    /// given something as whose they no longer were.
    seen: BTreeMap<String, Device>,
    raced: BTreeSet<String>,

    trace: Vec<String>,
    wrong: Option<String>,
}

/// What came of a step.
enum Came<T> {
    Answer(T),
    /// No answer.
    Nothing,
    /// Setup died, and waits for none.
    Dead,
}

impl World {
    /// One step of setup in its life `life`.
    fn step<T: 'static>(
        &mut self,
        life: u32,
        of: Of,
        what: &str,
        take: impl FnOnce(&mut World) -> T + Send + 'static,
    ) -> Came<T> {
        if !self.lives(life) {
            return Came::Dead;
        }
        self.steps.push(of);
        let step = self.steps.len();
        while let Some(i) = self.late.iter().position(|(due, _)| *due <= step) {
            let (_, take) = self.late.remove(i);
            self.trace.push("      one that was late is taken".into());
            take(self);
            self.check();
        }
        let outage = self.outage.is_some_and(|until| Instant::now() < until);
        let fate = match self.plan.fates.get(&step) {
            None if outage && of != Of::Disk => Some(Fate::NotTaken),
            // The gateway takes its commands one after another, and a disk
            // does nothing after the next thing asked of it.
            Some(Fate::Late(_)) if of != Of::Remote => Some(Fate::NotHeard),
            fate => fate.copied(),
        };
        let but = fate.map(|fate| format!("   <- {fate:?}"));
        let but = but.unwrap_or_default();
        self.trace.push(format!("{step:>4}  {what}{but}"));
        match fate {
            None => {}
            Some(Fate::SetupDies { taken }) => {
                if taken {
                    take(self);
                }
                self.check();
                self.alive = false;
                return Came::Dead;
            }
            Some(Fate::MachineDies { taken, loss }) => {
                if taken {
                    take(self);
                }
                self.files.lose(loss);
                self.gateway_starts();
                self.check();
                self.alive = false;
                return Came::Dead;
            }
            Some(Fate::NotTaken) => return Came::Nothing,
            Some(Fate::NotHeard) => {
                take(self);
                self.check();
                return Came::Nothing;
            }
            Some(Fate::Late(by)) => {
                let late: Taken = Box::new(move |world| {
                    let newest = world.dot.newest();
                    take(world);
                    if world.dot.newest() > newest {
                        world.unknown = Some(newest + 1);
                    }
                });
                self.late.push((step + by, late));
                return Came::Nothing;
            }
            Some(Fate::GatewayStarts) => self.gateway_starts(),
            Some(Fate::Outage) => {
                self.outage = Some(Instant::now() + Duration::from_secs(25));
                return Came::Nothing;
            }
        }
        let answer = take(self);
        self.check();
        Came::Answer(answer)
    }

    fn lives(&self, life: u32) -> bool {
        self.alive && self.life == life
    }

    fn gateway_starts(&mut self) {
        self.gateway.start_again();
        let known = self.unknown.map(|number| number - 1);
        self.floor = known.unwrap_or(self.dot.newest());
    }

    /// Setup has heard of every change up to `number`.
    fn knows(&mut self, number: u64) {
        if self.unknown.is_some_and(|unknown| unknown <= number) {
            self.unknown = None;
        }
    }

    fn read(&mut self, after: u64) -> Page {
        let page = self.dot.read(after);
        if let Some(entry) = page.entries.last() {
            self.knows(entry.number);
        }
        page
    }

    fn state(&mut self) -> State {
        self.dot.state()
    }

    fn write(&mut self, after: u64, change: &Change) -> Result<u64, Fault> {
        let written = self.dot.write(after, change);
        if let Ok(number) = written {
            self.knows(number);
            let services = &self.dot.home(number).services;
            if self.chat && !services.is_empty() && !services.contains("chat") {
                self.wrong("kuri-dot has chat for no one".into());
            }
        }
        written
    }

    fn ask(&mut self, line: &str) -> Result<String, String> {
        let served = line
            .strip_prefix("unpair ")
            .and_then(|key| self.served_by(key));
        let answer = self.gateway.answer(line);
        let words: Vec<&str> = line.split(' ').collect();
        match (words.as_slice(), &answer) {
            (["status"], Ok(_)) => self.seen = self.gateway.devices(),
            (["scope", key, rest @ ..], Ok(_)) => {
                let now = self.gateway.devices();
                if rest != ["--nothing"] && now.get(*key) != self.seen.get(*key) {
                    self.raced.insert((*key).to_owned());
                } else {
                    self.raced.remove(*key);
                }
            }
            (["unpair", key], Ok(_)) => {
                self.raced.remove(*key);
                if let Some(service) = served {
                    self.unpaired(service);
                }
            }
            (["household", "set", ..], Ok(_)) => {
                if let Some(key) = self.raced.first() {
                    self.wrong(format!("{key} became someone else's and was left as it is"));
                }
            }
            _ => {}
        }
        answer
    }

    /// The service there that the back end `key` serves.
    fn served_by(&self, key: &str) -> Option<&'static str> {
        let mut there = self.there.iter().copied();
        there.find(|service| self.gateway.holds(service) == Some(key))
    }

    /// The gateway lets go of the back end of `service`. If that is because it
    /// was removed, no device is left that can use it.
    fn unpaired(&mut self, service: &str) {
        let newest = self.dot.home(self.dot.newest());
        if newest.services.contains(service) || self.unknown.is_some() {
            return;
        }
        let devices = self.gateway.devices();
        let mut others = devices.keys().filter(|key| !self.raced.contains(*key));
        let uses = |key: &&String| {
            let mut may_use = self.gateway.may_use(key).iter();
            may_use.any(|rule| of_service(rule).is_some_and(|of| of == service))
        };
        if let Some(key) = others.find(uses) {
            let short = short(key);
            self.wrong(format!("{service} was unpaired while {short} can use it"));
        }
    }

    /// Whether `home` runs pub and `person` was not given it.
    fn without_pub(home: &Home, person: &str) -> bool {
        let holder = home.holder(person, &Forgets::default());
        home.services.contains(PUB) && holder.is_none_or(|holder| !holder.was_given(PUB))
    }

    /// `app` is about to be asked to forget someone. If that is since they
    /// lost pub, whatever is asked before it has answered as much. What came to
    /// that since, from someone who has it again, is of after.
    fn asked(&mut self, app: &str, forget: &Forget) {
        let Forget { person, number, .. } = forget;
        let before = match app {
            PUB => IN_TURN[0],
            _ if app == IN_TURN[2] => PUB,
            _ => return,
        };
        let mut since = (*number..=self.dot.newest()).map(|n| self.dot.home(n));
        let lost =
            since.all(|home| home.services.contains(before) && World::without_pub(home, person));
        let before_it = self.services.get(before);
        let answered = before_it.and_then(|service| service.forgot.get(person));
        if lost && answered.is_none_or(|last| last < number) {
            self.wrong(format!(
                "{app} was asked to forget {person} before {before} had"
            ));
        }
    }

    /// `forget`, asked of `service`, whose app has its name.
    fn forget(&mut self, service: &String, forget: &Forget) {
        let Forget { person, number, .. } = forget;
        let at = self.services.entry(service.clone()).or_default();
        if at.forgot.get(person).is_some_and(|last| last >= number) {
            return;
        }
        at.forgot.insert(person.clone(), *number);
        at.knows.remove(person);
        // Whoever can use it now would lose what they just put there, or be
        // known again at once.
        if self.gateway.scopes().any(|(device, rules)| {
            device.person == *person && rules.iter().any(|rule| of_service(rule) == Some(service))
        }) {
            self.wrong(format!(
                "{service} was asked to forget {person}, who can use it"
            ));
        }
    }

    /// The drive is told that `folders` are the library's.
    fn tell(&mut self, folders: &BTreeSet<String>) -> Result<(), Fault> {
        let told = self.shelves.tell(folders);
        if told.is_ok() {
            self.told_folders = Some(self.dot.newest());
        }
        told
    }

    /// The library is asked for a new one, by now or long ago. What it makes is
    /// never in a folder that a drive in use may share.
    fn add_library(&mut self, new: &AddLibraryArgs) -> Result<LibraryFolders, Fault> {
        let before = self.shelves.libraries.len();
        let made = self.shelves.add_library(new);
        let is_new = self.shelves.libraries.len() > before;
        if is_new && self.may_serve(DRIVE, self.dot.newest()) && !self.shelves.keeps_out() {
            self.wrong(format!("the drive may share {}", new.folder));
        }
        made
    }

    /// Whether some household from `low` on lets `service` be used, as far as
    /// what the drive was told goes: the drive once it was told since it was
    /// added, and a library as long as no one can use the drive, or else once
    /// the drive was told since that was added.
    fn may_serve(&self, service: &str, low: u64) -> bool {
        let runs = |n: u64, service: &str| self.dot.home(n).services.contains(service);
        let told_since_added = |n: u64, service: &str| {
            // The change that added it is the first since it did not run.
            let without = (0..=n).rev().find(|n| !runs(*n, service));
            let added = without.map_or(0, |n| n + 1);
            self.told_folders.is_some_and(|told| told >= added)
        };
        (low..=self.dot.newest()).any(|n| {
            let told = !runs(n, DRIVE) || told_since_added(n, service);
            runs(n, service) && (told || service != DRIVE && !told_since_added(n, DRIVE))
        })
    }

    /// The device `key` redeems the ticket `name`; whether it could.
    fn redeem(&mut self, name: &str, key: &str) -> bool {
        let paired = self.gateway.redeem(name, key, Instant::now());
        self.trace
            .push(format!("      {} redeems a ticket: {paired}", short(key)));
        if paired {
            self.redeemed.insert(key.to_owned(), name.to_owned());
        }
        self.check();
        paired
    }

    /// An owner is shown `view`.
    fn shown(&mut self, life: u32, view: &View) {
        if !self.lives(life) {
            return;
        }
        if view.done < self.told {
            self.wrong(format!(
                "change {} was shown as done, and now only {} is",
                self.told, view.done
            ));
        }
        if view.done > self.told {
            self.trace.push(format!("      shown: {} done", view.done));
        }
        if view.number > self.dot.newest() || view.home != *self.dot.home(view.number) {
            self.wrong(format!("shown a household that never was: {view:?}"));
        }
        self.told = self.told.max(view.done);
        self.check();
    }

    /// The number of the change that settled the ticket `name`, if one has.
    fn settled(&self, name: &str) -> Option<u64> {
        let newest = self.dot.newest();
        let issued = (1..=newest).find(|n| self.dot.home(*n).tickets.contains_key(name))?;
        (issued..=newest).find(|n| !self.dot.home(*n).tickets.contains_key(name))
    }

    /// What is to hold after every step.
    fn check(&mut self) {
        while self.entitled.len() as u64 <= self.dot.newest() {
            let home = self.dot.home(self.entitled.len() as u64);
            self.entitled.push(entitled(home));
        }
        if let Err(wrong) = self.holds() {
            self.wrong(wrong);
        }
        // Every device uses all it can, all the time. What one could in the
        // moment it became someone else's, only the gateway could prevent.
        for (key, device) in self.gateway.devices() {
            if self.raced.contains(&key) {
                continue;
            }
            for rule in self.gateway.may_use(&key) {
                if let Some(service) = of_service(rule) {
                    let service = self.services.entry(service.clone()).or_default();
                    service.knows.insert(device.person.clone());
                }
            }
        }
    }

    /// Whether `rule` is of a service that `device`'s person may be kept from
    /// though they have it, since they lost pub after what was shown as done.
    fn kept_from(&self, rule: &str, device: &Device) -> bool {
        let with_pub = of_service(rule).and_then(|service| Catalog::asked_with(service));
        let without = |n: u64| World::without_pub(self.dot.home(n), &device.person);
        let mut since = self.told + 1..=self.dot.newest();
        with_pub.is_some() && since.any(|n| without(n) && !without(n - 1))
    }

    fn holds(&self) -> Result<(), String> {
        let newest = self.dot.newest();
        let at = |number: u64| &self.entitled[usize::try_from(number).unwrap()];
        let low = self.told.max(self.floor).min(newest);
        // No device can use what no household since then gives it, nor say
        // of its person what none says.
        for (key, device) in self.gateway.devices() {
            let may_use = self.gateway.may_use(&key);
            if may_use.is_empty() || self.raced.contains(&key) {
                continue;
            }
            for rule in may_use {
                let folders = of_service(rule).filter(|of| [DRIVE, LIBRARY].contains(&of.as_str()));
                if let Some(service) = folders.filter(|service| !self.may_serve(service, low)) {
                    return Err(format!(
                        "{} can use {service}, and the drive was not told the folders",
                        short(&key)
                    ));
                }
                let given = (low..=newest).any(|n| {
                    let entitled = at(n).get(&key);
                    entitled.is_some_and(|(is, rules)| *is == device && rules.contains(rule))
                });
                if !given {
                    return Err(format!(
                        "{} of {} can use {rule}, which no household from {low} to {newest} gives it",
                        short(&key),
                        device.person
                    ));
                }
            }
            let claims = self.gateway.claims(&device.person);
            let said = (low..=newest).any(|n| claims == claims_by(self.dot.home(n), &device));
            if !said {
                return Err(format!("the gateway says {claims:?} of {device:?}"));
            }
        }
        // What every household since the last one shown as done gives, a
        // device has.
        let serves = !self.gateway.held();
        for (key, (device, rules)) in at(self.told).iter().filter(|_| serves) {
            let name = self.redeemed.get(key);
            if name.is_some_and(|name| self.settled(name).is_none_or(|n| n > self.told)) {
                continue;
            }
            let devices = self.gateway.devices();
            let Some(is) = devices.get(key) else {
                let still = (self.told..=newest).all(|n| at(n).contains_key(key));
                match still {
                    true => return Err(format!("{} was unpaired", short(key))),
                    false => continue,
                }
            };
            if is != device {
                continue;
            }
            let may_use = self.gateway.may_use(key);
            for rule in rules {
                let still = (self.told..=newest).all(|n| {
                    let entitled = at(n).get(key);
                    entitled.is_some_and(|(is, rules)| is == device && rules.contains(rule))
                });
                if still && !may_use.contains(rule) && !self.kept_from(rule, device) {
                    return Err(format!(
                        "{} of {} cannot use {rule}, though {} was shown as done",
                        short(key),
                        device.person,
                        self.told
                    ));
                }
            }
        }
        // What was removed in a change shown as done is gone.
        for service in self.there {
            let mut since = (self.told..=newest).map(|n| self.dot.home(n));
            if since.any(|home| home.services.contains(*service)) {
                continue;
            }
            if self.stands(service).paired || self.gateway.holds(service).is_some() {
                return Err(format!(
                    "{service} was not stopped, though {} was shown as done",
                    self.told
                ));
            }
        }
        // Who was to be forgotten in a change shown as done is.
        for (name, service) in &self.services {
            if !self.dot.home(self.told).services.contains(name) {
                continue;
            }
            for person in &service.knows {
                let given = (self.told..=newest).any(|n| {
                    let holder = self.dot.home(n).holder(person, &Forgets::default());
                    holder.is_some_and(|holder| holder.was_given(name))
                });
                if !given {
                    return Err(format!(
                        "{name} still knows {person}, though {} was shown as done",
                        self.told
                    ));
                }
            }
        }
        Ok(())
    }

    /// How `service`, which runs where the files are, stands there.
    fn stands(&self, service: &str) -> Standing {
        let called = Catalog::called_there(service).unwrap();
        let mut services = self.program.services().into_iter();
        services.find(|stands| stands.service == called).unwrap()
    }

    /// What is to hold once setup has nothing left to do.
    fn at_rest(&mut self) {
        let newest = self.dot.newest();
        let mut back_ends = BTreeSet::new();
        for service in self.there {
            let stands = self.stands(service);
            let added = self.dot.home(newest).services.contains(*service);
            if stands.up != added || self.gateway.holds(service) != stands.key.as_deref() {
                self.wrong(format!(
                    "{service} is added: {added}, and stands so: {stands:?}"
                ));
            }
            back_ends.extend(stands.key);
        }
        back_ends.extend(self.gateway.holds("dot").map(str::to_owned));
        if *self.gateway.back_ends() != back_ends {
            self.wrong("the gateway lets in a back end that is no service's".into());
        }
        if self.told != newest {
            self.wrong(format!("of {newest} changes, {} are done", self.told));
        }
        if self.gateway.held() || self.gateway.number() != Some(newest) {
            self.wrong("the gateway does not stand at the newest change".into());
        }
        if !self.dot.home(newest).tickets.is_empty() {
            self.wrong("tickets that no one can redeem were left".into());
        }
        let services = &self.dot.home(newest).services;
        let folders: BTreeSet<String> = match services.contains(LIBRARY) {
            true => self.shelves.libraries.values().cloned().collect(),
            false => BTreeSet::new(),
        };
        if services.contains(DRIVE) && self.shelves.told.as_ref() != Some(&folders) {
            self.wrong(format!(
                "the drive is to keep out {folders:?}: {:?}",
                self.shelves
            ));
        }
        let paired = self.gateway.devices();
        let paired = paired.iter().map(|(k, d)| (k.clone(), PairsAs::from(d)));
        if self.dot.state().household.devices != paired.collect() {
            self.wrong("other devices are paired than kuri-dot has".into());
        }
        let entitled = entitled(self.dot.home(newest));
        for (key, device) in self.gateway.devices() {
            let has = self.gateway.may_use(&key);
            let should = match entitled.get(&key) {
                Some((is, rules)) if *is == device => rules.clone(),
                _ => BTreeSet::new(),
            };
            if *has != should {
                self.wrong(format!(
                    "{} of {device:?} can use {has:?} and should {should:?}",
                    short(&key)
                ));
            }
        }
        for key in entitled.keys() {
            if !self.gateway.devices().contains_key(key) {
                self.wrong(format!("{} is not paired", short(key)));
            }
        }
    }

    fn wrong(&mut self, what: String) {
        if self.wrong.is_none() {
            self.trace.push(format!("WRONG {what}"));
            self.wrong = Some(what);
        }
    }
}

/// The start of a key, for a trace.
fn short(key: &str) -> &str {
    &key[..6]
}

/// What the claims of `device`'s requests say of its person by `home`.
fn claims_by(home: &Home, device: &Device) -> (bool, bool, bool) {
    match home.persons.get(&device.person) {
        Some(resident) => (true, resident.minor, resident.owner),
        None => (false, true, false),
    }
}

/// Each device of `home`, and what it may use.
fn entitled(home: &Home) -> BTreeMap<String, (Device, BTreeSet<String>)> {
    let serving = catalog().serving(&home.services);
    let entitled = home.devices.iter().map(|(key, device)| {
        let scope = home.allows(device, &Forgets::default(), &serving);
        let rules = scope.rules().map(|rule| rule.to_string()).collect();
        (key.clone(), (device.clone(), rules))
    });
    entitled.collect()
}

/// The services of the model home. Each serves one app of the same name.
const NAMES: [&str; 6] = ["drive", "library", "builder", "pub", "previewer", "chat"];

const fn method(name: &'static str, kind: MethodKind) -> Method {
    let services = &[];
    Method {
        name,
        kind,
        services,
    }
}

/// Names of services.
type Names = &'static [&'static str];

/// Those a home can run, of which `there` run where the files are.
fn catalog_with(there: Names) -> Catalog {
    let there = there.iter().map(|name| (*name).to_owned());
    catalog().running_there(there).unwrap()
}

fn catalog() -> Catalog {
    const METHODS: &[Method] = &[
        method("look", MethodKind::Read),
        method("use", MethodKind::Member),
        method("share", MethodKind::Owner),
        method("make", MethodKind::Agent),
    ];
    let services = NAMES.map(|name| {
        let app = name.to_owned();
        let methods = METHODS;
        (name.to_owned(), vec![Served { app, methods }])
    });
    Catalog::from(Services::from(services))
}

/// The service whose app `rule` names; none for setup's own.
fn of_service(rule: &str) -> Option<&String> {
    static ALL: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| NAMES.map(str::to_owned).to_vec());
    let (app, _) = rule.split_once('/')?;
    ALL.iter().find(|name| *name == app)
}

/// The world, as everyone in a run shares it.
#[derive(Clone)]
struct Shared {
    world: Arc<Mutex<World>>,
    /// Setup died, or something is wrong.
    news: Arc<Notify>,
}

impl Shared {
    fn new(plan: Plan, story: Story) -> Shared {
        let Story { there, chat, .. } = story;
        let called = |service| Catalog::called_there(service).unwrap();
        let mut gateway = Gateway::default();
        if chat {
            gateway.has_kuri_dot();
        }
        let world = World {
            program: Program::of(there.iter().map(|service| (called(service), *service))),
            there,
            chat,
            shelves: Shelves::default(),
            told_folders: None,
            dot: Dot::default(),
            gateway,
            services: BTreeMap::new(),
            files: Files::default(),
            plan,
            steps: Vec::new(),
            late: Vec::new(),
            outage: None,
            life: 0,
            alive: false,
            told: 0,
            floor: 0,
            unknown: None,
            entitled: Vec::new(),
            redeemed: BTreeMap::new(),
            seen: BTreeMap::new(),
            raced: BTreeSet::new(),
            trace: Vec::new(),
            wrong: None,
        };
        Shared {
            world: Arc::new(Mutex::new(world)),
            news: Arc::new(Notify::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn wrong(&self, what: String) {
        self.lock().wrong(what);
        self.news.notify_waiters();
    }

    /// Waits until `until` holds of the world.
    async fn news(&self, until: impl Fn(&World) -> bool) {
        loop {
            let news = self.news.notified();
            if until(&self.lock()) {
                return;
            }
            news.await;
        }
    }
}

/// The world as setup reaches it in one of its lives.
#[derive(Clone)]
struct Reach {
    shared: Shared,
    life: u32,
}

impl Reach {
    fn take<T: 'static>(
        &self,
        of: Of,
        what: &str,
        take: impl FnOnce(&mut World) -> T + Send + 'static,
    ) -> Came<T> {
        let mut world = self.shared.lock();
        let came = world.step(self.life, of, what, take);
        let news = !world.lives(self.life) || world.wrong.is_some();
        drop(world);
        if news {
            self.shared.news.notify_waiters();
        }
        came
    }

    /// The answer to one that takes a moment; `None` if none comes.
    async fn wait<T: 'static>(
        &self,
        of: Of,
        what: String,
        take: impl FnOnce(&mut World) -> T + Send + 'static,
    ) -> Option<T> {
        // Longer than nothing, so that what else is ready goes first, in the
        // same order each time.
        tokio::time::sleep(Duration::from_millis(1)).await;
        match self.take(of, &what, take) {
            Came::Answer(answer) => Some(answer),
            Came::Nothing => None,
            Came::Dead => std::future::pending().await,
        }
    }
}

impl Log for Reach {
    async fn read(&self, after: u64) -> Result<Page, LogError> {
        let what = format!("read the log after {after}");
        let page = self.wait(Of::Log, what, move |w| w.read(after)).await;
        page.ok_or_else(|| LogError::Unanswered("no answer".into()))
    }

    async fn write(&self, after: u64, change: &Change) -> Result<u64, LogError> {
        let change = change.clone();
        let what = format!("write after {after}: {change:?}");
        let written = self.wait(Of::Remote, what, move |w| w.write(after, &change));
        match written.await {
            Some(written) => written.map_err(LogError::Refused),
            None => Err(LogError::Unanswered("no answer".into())),
        }
    }

    async fn state(&self) -> Result<State, LogError> {
        let what = "read the household".to_owned();
        let state = self.wait(Of::Log, what, |w| w.state()).await;
        state.ok_or_else(|| LogError::Unanswered("no answer".into()))
    }
}

impl Control for Reach {
    async fn ask(&self, command: &Command) -> Result<String, ControlError> {
        let line = command.as_str().to_owned();
        let what = format!("gateway: {line}");
        let answer = self.wait(Of::Gateway, what, move |w| w.ask(&line)).await;
        match answer {
            Some(answer) => answer.map_err(ControlError::Refused),
            None => Err(ControlError::Unreachable(io::ErrorKind::TimedOut.into())),
        }
    }
}

impl Forgetful for Reach {
    async fn forget(&self, app: &str, forget: &Forget) -> Result<(), String> {
        let (app, forget) = (app.to_owned(), forget.clone());
        let what = format!("{app}: {forget:?}");
        self.shared.lock().asked(&app, &forget);
        let answer = self.wait(Of::Remote, what, move |w| w.forget(&app, &forget));
        answer.await.ok_or_else(|| "no answer".into())
    }
}

impl files::Files for Reach {
    async fn services(&self) -> Result<Vec<Standing>, Missed> {
        let what = "how do the services there stand".to_owned();
        let answer = self.wait(Of::Remote, what, |w| w.program.services());
        answer.await.ok_or_else(no_answer)
    }

    async fn start(&self, service: &str, ticket: &Ticket) -> Result<Standing, Missed> {
        let what = format!("start {service} there");
        let (service, ticket) = (service.to_owned(), ticket.id());
        let start = move |w: &mut World| w.program.start(&mut w.gateway, &service, &ticket);
        let answer = self.wait(Of::Remote, what, start).await;
        answer.ok_or_else(no_answer)?.map_err(Missed::Refused)
    }

    async fn stop(&self, service: &str) -> Result<Standing, Missed> {
        let what = format!("stop {service} there");
        let service = service.to_owned();
        let answer = self.wait(Of::Remote, what, move |w| w.program.stop(&service));
        let answer = answer.await.ok_or_else(no_answer)?;
        answer.map_err(Missed::Refused)
    }
}

/// What only asks or tells is no [`Of::Remote`]: the drive takes what it is told
/// last, and has no way to say that something is of before. Told again within a
/// minute, it has the newest.
impl Folders for Reach {
    /// No step: it changes nothing, and only an owner's page goes by it.
    async fn check(&self) -> Result<Checked, Missed> {
        Ok(Shelves::default().check())
    }

    async fn libraries(&self) -> Result<Vec<LibraryFolders>, Missed> {
        let what = "which libraries there are".to_owned();
        let answer = self.wait(Of::Log, what, |w| w.shelves.libraries()).await;
        answer.ok_or_else(no_answer)?.map_err(Missed::Refused)
    }

    async fn add_library(&self, new: &AddLibraryArgs) -> Result<LibraryFolders, Missed> {
        let what = format!("make the library {new:?}");
        let new = new.clone();
        let answer = self.wait(Of::Remote, what, move |w| w.add_library(&new));
        let answer = answer.await.ok_or_else(no_answer)?;
        answer.map_err(Missed::Refused)
    }

    async fn meets(&self, folder: &str) -> Result<Vec<PlaceMet>, Missed> {
        let what = format!("which places meet {folder}");
        let folder = folder.to_owned();
        let answer = self.wait(Of::Log, what, move |w| w.shelves.meets(&folder));
        let answer = answer.await.ok_or_else(no_answer)?;
        answer.map_err(Missed::Refused)
    }

    async fn tell(&self, folders: &BTreeSet<String>) -> Result<(), Missed> {
        let what = format!("tell the drive of {folders:?}");
        let folders = folders.clone();
        let answer = self.wait(Of::Log, what, move |w| w.tell(&folders)).await;
        answer.ok_or_else(no_answer)?.map_err(Missed::Refused)
    }
}

fn no_answer() -> Missed {
    Missed::Unanswered("no answer".into())
}

impl Reach {
    fn disk<T: 'static>(
        &self,
        what: &str,
        take: impl FnOnce(&mut Files) -> T + Send + 'static,
    ) -> io::Result<T> {
        match self.take(Of::Disk, what, move |w| take(&mut w.files)) {
            Came::Answer(answer) => Ok(answer),
            Came::Nothing | Came::Dead => Err(io::Error::other("the disk failed")),
        }
    }
}

impl Disk for Reach {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let file = name.to_owned();
        self.disk(&format!("read {name}"), move |f| f.read(&file))
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let (file, bytes) = (name.to_owned(), bytes.to_vec());
        self.disk(&format!("write {name}"), move |f| f.write(&file, bytes))
    }

    fn sync(&self, name: &str) -> io::Result<()> {
        let file = name.to_owned();
        if !self.disk(&format!("sync {name}"), move |f| f.sync(&file))? {
            self.shared.wrong(format!("there is no {name} to sync"));
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let names = (from.to_owned(), to.to_owned());
        let what = format!("rename {from} to {to}");
        self.disk(&what, move |f| f.rename(&names.0, &names.1))
    }

    fn sync_names(&self) -> io::Result<()> {
        self.disk("sync the names", Files::sync_names)
    }
}

/// Setup, started again each time it dies.
async fn setup(shared: Shared, handles: watch::Sender<Option<Handle>>) {
    let there = shared.lock().there;
    loop {
        let life = {
            let mut world = shared.lock();
            world.life += 1;
            world.alive = true;
            world.trace.push("      setup starts".into());
            world.life
        };
        let reach = Reach {
            shared: shared.clone(),
            life,
        };
        let runner = Runner::new(
            reach.clone(),
            reach.clone(),
            reach.clone(),
            catalog_with(there),
            Store::new(reach),
        );
        match runner {
            Ok((runner, handle)) => {
                let mut views = handle.views();
                shared.lock().shown(life, &handle.view());
                handles.send_replace(Some(handle));
                let show = async {
                    while views.changed().await.is_ok() {
                        let view = views.borrow_and_update().clone();
                        shared.lock().shown(life, &view);
                    }
                };
                tokio::select! {
                    biased;
                    () = show => {}
                    () = shared.news(|w| !w.lives(life)) => {}
                    () = runner.run() => shared.wrong("setup stopped by itself".into()),
                }
                handles.send_replace(None);
            }
            Err(ReadError::Unreadable(why)) => {
                shared.wrong(format!("what setup kept does not read: {why}"));
            }
            Err(ReadError::Disk(_)) => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// An owner at their setup page, and everyone's devices.
struct Owner {
    shared: Shared,
    handles: watch::Receiver<Option<Handle>>,
}

/// How long an owner waits before they try again.
const AGAIN: Duration = Duration::from_secs(1);
/// How often someone looks whether something has come about.
const GLANCE: Duration = Duration::from_millis(40);

impl Owner {
    /// Setup, once it runs.
    async fn setup(&mut self) -> Handle {
        let handle = self.handles.wait_for(Option::is_some).await;
        handle.unwrap().clone().unwrap()
    }

    /// Makes `change`, and asks again until it is made; its number.
    async fn ask(&mut self, by: Option<&str>, change: Change) -> u64 {
        let mut before = self.shared.lock().dot.newest();
        // Whether setup has said that it may have been made.
        let mut unsure = false;
        loop {
            let setup = self.setup().await;
            let answer = setup.change(by, change.clone()).await;
            let made = {
                let world = self.shared.lock();
                let mut since = before + 1..=world.dot.newest();
                since.find(|n| world.dot.change(*n) == Some(&change))
            };
            match (answer, made) {
                (Ok(number), Some(made)) if number == made => return made,
                (Ok(number), made) => {
                    let wrong = format!("said to be change {number}, it is {made:?}: {change:?}");
                    self.shared.wrong(wrong);
                }
                // It is said to be undone, and it is.
                (Err(fault), Some(_)) if fault.code.as_str() == "not_started" => {
                    let world = self.shared.lock();
                    before = world.dot.newest();
                    let undone = match &change {
                        Change::AddService { service } => {
                            !world.dot.home(before).services.contains(service)
                        }
                        _ => false,
                    };
                    drop(world);
                    if !undone {
                        self.shared
                            .wrong(format!("{change:?} was not undone: {fault}"));
                    }
                }
                // Refused as made already, if it was asked for before.
                (Err(fault), Some(made)) => {
                    if !unsure && fault.code.as_str() != "unanswered" {
                        self.shared
                            .wrong(format!("change {made} was made, and setup said: {fault}"));
                    }
                    return made;
                }
                (Err(fault), None) => match fault.code.as_str() {
                    "unanswered" => unsure = true,
                    "storage" => {}
                    // Whether the home is to run chat first is asked there.
                    "gateway" if matches!(change, Change::AddService { .. }) => {}
                    _ => self.shared.wrong(format!("{change:?}: {fault}")),
                },
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// Makes `change` and waits until it is shown as done.
    async fn make(&mut self, by: Option<&str>, change: Change) {
        let number = self.ask(by, change).await;
        self.until(|w| w.told >= number).await;
    }

    async fn until(&self, holds: impl Fn(&World) -> bool) {
        while !holds(&self.shared.lock()) {
            tokio::time::sleep(GLANCE).await;
        }
    }

    /// Has the library make `name` of `folder`, for as long as it takes.
    async fn library(&mut self, by: Option<&str>, name: &str, folder: &str) {
        let (name, folder) = (name.to_owned(), folder.to_owned());
        let new = AddLibraryArgs { name, folder };
        loop {
            let setup = self.setup().await;
            let answer = setup.add_library(by, new.clone()).await;
            let made = self.shared.lock().shelves.libraries.contains_key(&new.name);
            match answer {
                Ok(_) if made => return,
                Ok(_) => self.shared.wrong(format!("{new:?} was not made")),
                Err(fault) => {
                    let unsure = ["unanswered", "storage", "gateway", "not_ready"];
                    if !unsure.contains(&fault.code.as_str()) {
                        self.shared.wrong(format!("{new:?}: {fault}"));
                    }
                }
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// A ticket for `device`, for as long as it takes to get one; its name.
    async fn ticket(&mut self, by: Option<&str>, device: &Device) -> String {
        loop {
            let setup = self.setup().await;
            match setup.pair(by, device.clone(), ORIGIN).await {
                Ok(paired) => return paired.ticket.id(),
                Err(fault) => {
                    let unsure = ["unanswered", "storage", "gateway"];
                    if !unsure.contains(&fault.code.as_str()) {
                        self.shared.wrong(format!("pairing {device:?}: {fault}"));
                    }
                }
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// A ticket for a preview of whoever has the device `by`, for as long as
    /// it takes to get one; its name.
    async fn look(&mut self, by: &str) -> String {
        loop {
            let setup = self.setup().await;
            match setup.preview(by, PREVIEW).await {
                Ok(paired) => return paired.ticket.id(),
                Err(fault) => {
                    let unsure = ["unanswered", "storage", "gateway"];
                    if !unsure.contains(&fault.code.as_str()) {
                        self.shared.wrong(format!("a preview for {by}: {fault}"));
                    }
                }
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// Pairs the device `key` as `device`, with as many tickets as it takes,
    /// and waits until that is done.
    async fn pair(&mut self, by: Option<&str>, device: Device, key: &str) {
        self.pair_from(by, None, device, key).await;
    }

    /// The same, with tickets that `phone` asks for if it is named.
    async fn pair_from(
        &mut self,
        by: Option<&str>,
        phone: Option<&str>,
        device: Device,
        key: &str,
    ) {
        loop {
            let name = match phone {
                Some(phone) => self.look(phone).await,
                None => self.ticket(by, &device).await,
            };
            let wait = {
                let world = self.shared.lock();
                world.steps.len() + world.plan.phone_waits
            };
            self.until(|w| w.steps.len() >= wait).await;
            tokio::time::sleep(Duration::from_micros(1500)).await;
            if self.shared.lock().redeem(&name, key) {
                // Until the household holds it, or no longer waits for it.
                self.until(|w| {
                    let newest = w.dot.home(w.dot.newest());
                    w.dot.newest() == w.told && !newest.tickets.contains_key(&name)
                })
                .await;
                let world = self.shared.lock();
                if world.dot.home(world.dot.newest()).devices.get(key) == Some(&device) {
                    return;
                }
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// Waits until setup has nothing left to do.
    async fn rest(&mut self) {
        self.until(|w| {
            let newest = w.dot.newest();
            w.told == newest && w.dot.home(newest).tickets.is_empty() && w.late.is_empty()
        })
        .await;
        {
            // Nothing goes wrong from here on.
            let mut world = self.shared.lock();
            world.plan.fates.clear();
            world.outage = None;
        }
        // Long enough for setup to notice that a gateway started again, or
        // that a service stopped, with the longest wait of its own before
        // that.
        let notices = {
            let world = self.shared.lock();
            let services = &world.dot.home(world.dot.newest()).services;
            match (world.there, services.contains(DRIVE)) {
                ([], false) => 20,
                _ => 80,
            }
        };
        tokio::time::sleep(Duration::from_secs(notices)).await;
        self.shared.lock().at_rest();
    }
}

fn add(person: &str, minor: bool, owner: bool) -> Change {
    let person = person.into();
    Change::AddPerson {
        person,
        minor,
        owner,
    }
}

fn service(service: &str) -> Change {
    let service = service.into();
    Change::AddService { service }
}

fn give(person: &str, service: &str) -> Change {
    let (person, service) = (person.into(), service.into());
    Change::Grant { person, service }
}

fn take_back(person: &str, service: &str) -> Change {
    let (person, service) = (person.into(), service.into());
    Change::Revoke { person, service }
}

fn owns(person: &str, owner: bool) -> Change {
    let person = person.into();
    Change::SetOwner { person, owner }
}

fn device(person: &str, role: Role) -> Device {
    Device {
        person: person.into(),
        role,
        agent: None,
    }
}

fn key(seed: u8) -> String {
    NodeKey::from_bytes(&[seed; 32]).public().to_string()
}

/// What a household goes through in a run.
#[derive(Clone, Copy)]
struct Story {
    tell: Tell,
    /// The services that run where the files are.
    there: Names,
    /// Whether its kuri-dot has chat.
    chat: bool,
}

type Tell = for<'a> fn(&'a mut Owner) -> Pin<Box<dyn Future<Output = ()> + 'a>>;

/// A home where someone starts each service by hand.
const fn by_hand(tell: Tell) -> Story {
    let there = &[];
    let chat = false;
    Story { tell, there, chat }
}

/// The same, whose kuri-dot has chat.
const fn with_chat(tell: Tell) -> Story {
    let chat = true;
    Story {
        chat,
        ..by_hand(tell)
    }
}

/// A home where setup has pub started where the files are.
const fn with_files(tell: Tell) -> Story {
    let there = &[PUB];
    Story {
        there,
        ..by_hand(tell)
    }
}

/// Someone is added, pairs their phone, is given a service, loses it, has it
/// back before it was forgotten, and is removed.
fn someone_comes_and_goes(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        home.make(None, add("ana", false, true)).await;
        home.make(None, service("drive")).await;
        home.make(ana, add("bo", true, false)).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        home.make(ana, give("bo", "drive")).await;
        home.ask(ana, take_back("bo", "drive")).await;
        home.ask(ana, give("bo", "drive")).await;
        home.make(ana, take_back("bo", "drive")).await;
        let (person, minor) = ("bo".into(), false);
        home.make(ana, Change::SetMinor { person, minor }).await;
        home.make(ana, give("bo", "drive")).await;
        let person = "bo".into();
        home.make(ana, Change::RemovePerson { person }).await;
    })
}

/// A home is installed, with a service before it has an owner. Someone is
/// given chat, and loses it.
fn a_home_is_installed(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        home.ask(None, service("drive")).await;
        home.make(None, add("ana", false, true)).await;
        home.pair(None, device("ana", Role::App), &key(1)).await;
        home.ask(ana, add("bo", false, false)).await;
        home.make(ana, give("bo", "chat")).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        home.make(ana, take_back("bo", "chat")).await;
    })
}

/// Someone becomes an owner, with a setup page, and stops being one. Their
/// assistant keeps to its own methods, and goes when they are made a minor.
fn an_owner_for_a_while(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let (ana, bo) = (Some("ana"), Some("bo"));
        home.make(None, add("ana", false, true)).await;
        home.ask(None, service("drive")).await;
        home.ask(None, service("builder")).await;
        home.ask(ana, add("bo", false, false)).await;
        home.make(ana, give("bo", "drive")).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        let mut helper = device("bo", Role::Agent);
        helper.agent = Some("helper".into());
        home.make(ana, owns("bo", true)).await;
        home.pair(bo, helper, &key(3)).await;
        home.pair(bo, device("bo", Role::Setup), &key(4)).await;
        // A page of theirs that no one has opened yet.
        home.ticket(bo, &device("bo", Role::Setup)).await;
        home.make(ana, owns("bo", false)).await;
        let (person, minor) = ("bo".into(), true);
        home.make(ana, Change::SetMinor { person, minor }).await;
    })
}

/// A phone is passed on, paired once more as what it is, and unpaired; a
/// ticket is withdrawn; a service is removed, and run again.
fn a_phone_is_passed_on(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        home.ask(None, add("ana", false, true)).await;
        home.ask(None, service("drive")).await;
        home.ask(ana, add("bo", false, false)).await;
        home.ask(ana, add("cy", true, false)).await;
        home.make(ana, give("bo", "drive")).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        home.pair(ana, device("cy", Role::App), &key(2)).await;
        home.make(ana, give("cy", "drive")).await;
        home.pair(ana, device("cy", Role::App), &key(2)).await;
        let service = "drive".to_owned();
        home.make(ana, Change::RemoveService { service }).await;
        let service = "drive".to_owned();
        home.make(ana, Change::AddService { service }).await;
        let ticket = home.ticket(ana, &device("cy", Role::App)).await;
        home.make(ana, Change::WithdrawTicket { ticket }).await;
        let device = key(2);
        home.make(ana, Change::RemoveDevice { device }).await;
    })
}

/// Someone who is no owner looks at what was made for them, more than once
/// and from one browser. Then their phone is lost.
fn someone_looks(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        home.ask(None, add("ana", false, true)).await;
        home.ask(None, service("builder")).await;
        home.ask(None, service("drive")).await;
        home.ask(ana, add("bo", true, false)).await;
        home.make(ana, give("bo", "drive")).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        // One never opened, and then one that is.
        home.look(&key(2)).await;
        let preview = device("bo", Role::Preview);
        let phone = key(2);
        home.pair_from(None, Some(&phone), preview.clone(), &key(5))
            .await;
        home.pair_from(None, Some(&phone), preview, &key(5)).await;
        home.look(&phone).await;
        home.make(ana, Change::RemoveDevice { device: phone }).await;
    })
}

/// Someone who has pub loses it, has it back before it was forgotten, and
/// loses it again, with the builder theirs all along. Then they have it once
/// more, the previewer goes, and they are removed.
fn someone_loses_pub(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        home.ask(None, add("ana", false, true)).await;
        for each in IN_TURN {
            home.ask(None, service(each)).await;
        }
        home.ask(ana, add("bo", false, false)).await;
        home.ask(ana, give("bo", "builder")).await;
        home.make(ana, give("bo", "pub")).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        home.ask(ana, take_back("bo", "pub")).await;
        home.ask(ana, give("bo", "pub")).await;
        home.make(ana, take_back("bo", "pub")).await;
        home.make(ana, give("bo", "pub")).await;
        let service = "previewer".to_owned();
        home.make(ana, Change::RemoveService { service }).await;
        let person = "bo".into();
        home.make(ana, Change::RemovePerson { person }).await;
    })
}

/// pub is added where the files are, used, removed, and added again, with no
/// one waiting for it to stop. Then it goes for good.
fn a_service_comes_and_goes(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        let remove = || {
            let service = PUB.to_owned();
            Change::RemoveService { service }
        };
        home.ask(None, add("ana", false, true)).await;
        home.make(None, service(PUB)).await;
        home.ask(ana, add("bo", false, false)).await;
        home.make(ana, give("bo", PUB)).await;
        home.pair(ana, device("bo", Role::App), &key(2)).await;
        home.make(ana, remove()).await;
        home.make(ana, service(PUB)).await;
        home.ask(ana, remove()).await;
        home.ask(ana, service(PUB)).await;
        home.make(ana, remove()).await;
    })
}

/// The library and the drive are added, and each has another library made
/// while the other is there or is not. Either goes and comes back.
fn books_and_files(home: &mut Owner) -> Pin<Box<dyn Future<Output = ()> + '_>> {
    Box::pin(async {
        let ana = Some("ana");
        let remove = |service: &str| {
            let service = service.to_owned();
            Change::RemoveService { service }
        };
        home.ask(None, add("ana", false, true)).await;
        home.make(None, service(LIBRARY)).await;
        home.pair(ana, device("ana", Role::App), &key(1)).await;
        home.library(ana, "Novels", "/books/novels").await;
        home.make(ana, service(DRIVE)).await;
        home.library(ana, "Comics", "/books/comics").await;
        home.make(ana, remove(DRIVE)).await;
        home.library(ana, "Papers", "/papers").await;
        home.ask(ana, service(DRIVE)).await;
        home.make(ana, remove(LIBRARY)).await;
        home.make(ana, service(LIBRARY)).await;
    })
}

/// Runs `story` with what goes wrong in `plan`; whom each step of it was
/// asked of.
fn run(story: Story, plan: &Plan) -> Vec<Of> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    runtime.block_on(async {
        let shared = Shared::new(plan.clone(), story);
        let (handles_in, handles) = watch::channel(None);
        let mut home = Owner {
            shared: shared.clone(),
            handles,
        };
        let mut steps = 0;
        let whole = async {
            (story.tell)(&mut home).await;
            steps = shared.lock().steps.len();
            home.rest().await;
            // Started once more, setup says at once what it had said.
            let told = shared.lock().told;
            shared.lock().alive = false;
            shared.news.notify_waiters();
            home.handles.wait_for(Option::is_none).await.unwrap();
            let done = home.setup().await.view().done;
            if done != told {
                shared.wrong(format!("{told} was done, and after a start {done} is"));
            }
            home.rest().await;
        };
        // Hours of the household's time, which take none of ours.
        let whole = tokio::time::timeout(Duration::from_secs(3 * 60 * 60), whole);
        tokio::select! {
            biased;
            () = shared.news(|w| w.wrong.is_some()) => {}
            ended = whole => if ended.is_err() {
                shared.wrong("what was asked for is not done after three hours".into());
            },
            () = setup(shared.clone(), handles_in) => {}
        }
        let mut world = shared.lock();
        if let Some(wrong) = &world.wrong {
            let from = world.trace.len().saturating_sub(70);
            let trace = world.trace[from..].join("\n");
            panic!("{plan:?}\n{trace}\n{wrong}");
        }
        world.steps.truncate(steps);
        std::mem::take(&mut world.steps)
    })
}

/// Runs `story` once for each step and each thing that can go wrong there.
fn one_thing_goes_wrong(story: Story) {
    let steps = run(story, &Plan::default());
    let mut runs = 0;
    for (step, of) in (1..).zip(&steps) {
        for fate in of.fates() {
            let fates = [(step, fate)].into();
            // Up to that step it is the run above, so that each step meets
            // all that can go wrong with it.
            let phone_waits = 0;
            run(story, &Plan { fates, phone_waits });
            runs += 1;
        }
    }
    println!("{} steps, {runs} runs", steps.len());
    assert!(runs > 500, "{runs}");
}

/// Runs `story` with setup stopped at each step it keeps something in, and
/// the machine soon after: what a setup left half kept, the next one has
/// read and shown.
fn setup_dies_and_then_the_machine(story: Story) {
    let steps = run(story, &Plan::default());
    let kept = (1..)
        .zip(&steps)
        .filter(|(_, of)| **of == Of::Disk)
        .map(|(step, _)| step);
    let mut runs = 0;
    for step in kept {
        for later in 2..=11 {
            let setup = Fate::SetupDies { taken: true };
            let loss = Loss::All;
            let machine = Fate::MachineDies { taken: true, loss };
            let fates = [(step, setup), (step + later, machine)].into();
            let phone_waits = 0;
            run(story, &Plan { fates, phone_waits });
            runs += 1;
        }
    }
    assert!(runs > 300, "{runs}");
}

/// How many ways of several things going wrong each story is run with. More
/// are for whoever changed what setup does: set `KURI_SETUP_RUNS`.
fn runs() -> u64 {
    let asked = std::env::var("KURI_SETUP_RUNS").ok();
    asked.map_or(100, |runs| runs.parse().expect("a number"))
}

/// Runs `story` many times, with several things going wrong in each.
fn several_things_go_wrong(story: Story) {
    let of_all = [Of::Log, Of::Remote, Of::Gateway, Of::Disk];
    let fates: Vec<Fate> = of_all.into_iter().flat_map(Of::fates).collect();
    for seed in 1..=runs() {
        // xorshift64*, for runs that can be run again.
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut draw = |below: usize| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let drawn = state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33;
            usize::try_from(drawn).unwrap() % below
        };
        let apart = [3, 8, 20, 60][draw(4)];
        let mut plan = Plan {
            phone_waits: draw(12),
            ..Plan::default()
        };
        let mut step = 0;
        while step < 400 {
            step += 1 + draw(2 * apart);
            plan.fates.insert(step, fates[draw(fates.len())]);
        }
        run(story, &plan);
    }
}

/// Runs `test`, and fails if it takes longer than it may.
fn within(limit: Duration, test: impl FnOnce() + Send + 'static) {
    let (done_in, done) = std::sync::mpsc::channel();
    let test = std::thread::spawn(move || {
        test();
        let _ = done_in.send(());
    });
    match done.recv_timeout(limit) {
        Err(RecvTimeoutError::Timeout) => panic!("not finished within {limit:?}"),
        // Finished, or it panicked.
        _ => test.join().unwrap(),
    }
}

const LIMIT: Duration = Duration::from_secs(15 * 60);

#[test]
fn one_thing_goes_wrong_as_someone_comes_and_goes() {
    within(LIMIT, || {
        one_thing_goes_wrong(by_hand(someone_comes_and_goes))
    });
}

#[test]
fn one_thing_goes_wrong_as_a_home_is_installed() {
    within(LIMIT, || {
        one_thing_goes_wrong(with_chat(a_home_is_installed))
    });
}

#[test]
fn one_thing_goes_wrong_while_someone_is_an_owner() {
    within(LIMIT, || {
        one_thing_goes_wrong(by_hand(an_owner_for_a_while))
    });
}

#[test]
fn one_thing_goes_wrong_as_a_phone_is_passed_on() {
    within(LIMIT, || {
        one_thing_goes_wrong(by_hand(a_phone_is_passed_on))
    });
}

#[test]
fn one_thing_goes_wrong_as_someone_looks() {
    within(LIMIT, || one_thing_goes_wrong(by_hand(someone_looks)));
}

#[test]
fn one_thing_goes_wrong_as_someone_loses_pub() {
    within(LIMIT, || one_thing_goes_wrong(by_hand(someone_loses_pub)));
}

#[test]
fn one_thing_goes_wrong_as_a_service_comes_and_goes() {
    within(LIMIT, || {
        one_thing_goes_wrong(with_files(a_service_comes_and_goes));
    });
}

#[test]
fn one_thing_goes_wrong_with_books_and_files() {
    within(LIMIT, || one_thing_goes_wrong(by_hand(books_and_files)));
}

#[test]
fn setup_dies_as_it_keeps_what_is_to_be_made_and_then_the_machine_does() {
    within(LIMIT, || {
        setup_dies_and_then_the_machine(by_hand(books_and_files));
    });
}

#[test]
fn setup_dies_as_it_keeps_what_it_gives_away_and_then_the_machine_does() {
    within(LIMIT, || {
        setup_dies_and_then_the_machine(with_files(a_service_comes_and_goes));
    });
}

#[test]
fn setup_dies_as_it_keeps_something_and_then_the_machine_does() {
    within(LIMIT, || {
        setup_dies_and_then_the_machine(by_hand(someone_comes_and_goes));
    });
}

#[test]
fn several_things_go_wrong_in_each_story() {
    within(LIMIT.max(Duration::from_secs(2 * runs())), || {
        for story in [
            by_hand(someone_comes_and_goes),
            with_chat(a_home_is_installed),
            by_hand(an_owner_for_a_while),
            by_hand(a_phone_is_passed_on),
            by_hand(someone_looks),
            by_hand(someone_loses_pub),
            with_files(a_service_comes_and_goes),
            by_hand(books_and_files),
        ] {
            several_things_go_wrong(story);
        }
    });
}
