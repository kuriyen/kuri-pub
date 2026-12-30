//! Models of the home's gateway, of the program that runs services where the
//! files are, of the library and the drive as far as folders go, and of a
//! disk.

// Each test uses a part of it.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use kuri_link::{NodeKey, Pairing, PeerAddr, PeerSet};
use kuri_pub::drive::PlaceMet;
use kuri_pub::files::Standing;
use kuri_pub::library::{AddLibraryArgs, Checked, LibraryFolders, Need, Needed};
use kuri_pub::{Code, Fault};
use kuri_pub_setup::household::{Device, Role};
use tokio::time::Instant;

/// Where the setup page of the model home is opened.
pub const ORIGIN: &str = "https://setup.example";
/// Where the previews are.
pub const PREVIEW: &str = "https://preview.example";

/// Where the page of a device paired as `role` is.
fn origin(role: Role) -> &'static str {
    match role {
        Role::Page => "https://pub.example",
        Role::Preview => PREVIEW,
        _ => ORIGIN,
    }
}

/// How long a ticket can be redeemed.
const LIFE: Duration = Duration::from_secs(10 * 60);

/// The gateway, as Kuri Link's own answers setup's commands.
#[derive(Debug, Default)]
pub struct Gateway {
    /// The number of the household setup gave it.
    number: Option<u64>,
    held: bool,
    members: BTreeMap<String, String>,
    removed: BTreeSet<String>,
    phones: BTreeMap<String, Phone>,
    tickets: BTreeMap<String, Ticket>,
    back_ends: BTreeSet<String>,
    /// By app, the back end that holds it.
    apps: BTreeMap<String, String>,
}

#[derive(Debug)]
struct Phone {
    device: Device,
    scope: BTreeSet<String>,
}

#[derive(Debug)]
struct Ticket {
    /// What it pairs; nothing for a back end's.
    pairs: Option<Device>,
    until: Instant,
    by: Option<String>,
}

impl Gateway {
    /// It forgets its tickets, and serves no person's device until setup has
    /// given it the household.
    pub fn start_again(&mut self) {
        self.tickets.clear();
        self.held = self.number.is_some();
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn number(&self) -> Option<u64> {
        self.number
    }

    /// Everything paired with it, by key.
    pub fn devices(&self) -> BTreeMap<String, Device> {
        let phones = self.phones.iter();
        phones
            .map(|(key, phone)| (key.clone(), phone.device.clone()))
            .collect()
    }

    /// What each device was given.
    pub fn scopes(&self) -> impl Iterator<Item = (&Device, &BTreeSet<String>)> {
        self.phones.values().map(|p| (&p.device, &p.scope))
    }

    /// What the device `key` can use now.
    pub fn may_use(&self, key: &str) -> &BTreeSet<String> {
        const NOTHING: &BTreeSet<String> = &BTreeSet::new();
        match self.phones.get(key) {
            Some(phone) if !self.held && !self.removed.contains(&phone.device.person) => {
                &phone.scope
            }
            _ => NOTHING,
        }
    }

    /// Whether requests of `person`'s devices say that they are in the
    /// household, under age, and an owner.
    pub fn claims(&self, person: &str) -> (bool, bool, bool) {
        match self.members.get(person) {
            Some(what) => (true, what == "minor", what == "owner"),
            None => (false, true, false),
        }
    }

    /// The device `key` redeems the ticket `name`; whether it could. One
    /// paired already becomes the ticket's person's, and stays the kind of
    /// device it is. A ticket is spent once it is presented, whatever comes
    /// of it.
    pub fn redeem(&mut self, name: &str, key: &str, now: Instant) -> bool {
        let live = |ticket: &&mut Ticket| ticket.by.is_none() && now < ticket.until;
        let Some(ticket) = self.tickets.get_mut(name).filter(live) else {
            return false;
        };
        let Some(device) = ticket.pairs.clone() else {
            return false;
        };
        let another_kind = self.phones.get(key).is_some_and(|phone| {
            let was = &phone.device;
            was.role != device.role || (was.role == Role::Agent && *was != device)
        });
        if self.held || self.removed.contains(&device.person) || another_kind {
            self.tickets.remove(name);
            return false;
        }
        ticket.by = Some(key.to_owned());
        let scope = BTreeSet::new();
        self.phones.insert(key.to_owned(), Phone { device, scope });
        true
    }

    /// The back end `key` redeems the ticket `name`; whether it could.
    pub fn redeem_back_end(&mut self, name: &str, key: &str, now: Instant) -> bool {
        let live = |t: &&mut Ticket| t.pairs.is_none() && t.by.is_none() && now < t.until;
        let Some(ticket) = self.tickets.get_mut(name).filter(live) else {
            return false;
        };
        ticket.by = Some(key.to_owned());
        self.back_ends.insert(key.to_owned());
        true
    }

    /// The back end `key` comes to serve `app`; whether it does. The first
    /// one that did holds it until it is unpaired.
    pub fn serve(&mut self, key: &str, app: &str) -> bool {
        if !self.back_ends.contains(key) {
            return false;
        }
        let held = self.apps.entry(app.to_owned());
        held.or_insert_with(|| key.to_owned()) == key
    }

    /// Has a kuri-dot that serves the household's log and chat, as one
    /// program with one key.
    pub fn has_kuri_dot(&mut self) {
        let key = NodeKey::from_bytes(&[250; 32]).public().to_string();
        self.back_ends.insert(key.clone());
        for app in ["dot", "chat"] {
            self.apps.insert(app.to_owned(), key.clone());
        }
    }

    /// Has the same kuri-dot serve calendars and notes as well.
    pub fn has_calendars_and_notes(&mut self) {
        self.has_kuri_dot();
        let key = self.apps["dot"].clone();
        for app in ["calendar", "note"] {
            self.apps.insert(app.to_owned(), key.clone());
        }
    }

    /// What is paired to serve apps.
    pub fn back_ends(&self) -> &BTreeSet<String> {
        &self.back_ends
    }

    /// The back end that holds `app`.
    pub fn holds(&self, app: &str) -> Option<&str> {
        self.apps.get(app).map(String::as_str)
    }

    /// Its answer to a command.
    pub fn answer(&mut self, line: &str) -> Result<String, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let ok = || Ok("ok\n".to_owned());
        match words.as_slice() {
            ["household"] => {
                let count = self.members.len();
                let mut answer = match (self.number, self.held) {
                    (None, _) => format!("household by hand ({count}):\n"),
                    (Some(n), false) => format!("household from setup at {n} ({count}):\n"),
                    (Some(n), true) => format!(
                        "household from setup at {n}, held until setup gives it again ({count}):\n"
                    ),
                };
                for (name, what) in &self.members {
                    let article = if what == "minor" { "a" } else { "an" };
                    answer += &format!("  {name}, {article} {what}\n");
                }
                Ok(answer)
            }
            ["household", "set", number, given @ ..] => {
                self.set(number.parse().map_err(|_| "not a number")?, given)?;
                ok()
            }
            ["status"] => {
                let mut status = format!("gateway model\napps ({}):\n", self.apps.len());
                for (app, by) in &self.apps {
                    status += &format!("  {app} served by {by}\n");
                }
                status += &format!("phones ({}):\n", self.phones.len());
                for (key, phone) in &self.phones {
                    let scope: Vec<&str> = phone.scope.iter().map(String::as_str).collect();
                    let may = match scope.as_slice() {
                        [] => "nothing".to_owned(),
                        some => format!("only {}", some.join(" ")),
                    };
                    status += &format!("  {key} {}, may use {may}\n", what(&phone.device));
                }
                status += &format!("back ends ({}):\n", self.back_ends.len());
                for key in &self.back_ends {
                    status += &format!("  {key}\n");
                }
                Ok(status)
            }
            ["pair", "back-end"] => Ok(self.ticket(None)),
            [
                "pair",
                "phone",
                "--role",
                "app",
                "--person",
                person,
                "--nothing",
            ] => self.issue(person, Role::App, None),
            [
                "pair",
                "browser",
                "--role",
                role,
                "--origin",
                at,
                "--person",
                person,
                "--nothing",
            ] => {
                let roles = [Role::Setup, Role::Page, Role::Preview];
                let role = roles.into_iter().find(|r| r.as_str() == *role);
                let role = role.ok_or("no such role")?;
                if *at != origin(role) {
                    return Err(format!("the {role} is not at {at}"));
                }
                self.issue(person, role, None)
            }
            ["pair", "agent", name, "--person", person, "--nothing"] => {
                if !self.members.contains_key(*person) {
                    return Err(format!("no {person} in the household"));
                }
                self.issue(person, Role::Agent, Some((*name).to_owned()))
            }
            ["ticket", name] => {
                let ticket = self.tickets.get(*name);
                Ok(match ticket {
                    Some(Ticket { by: Some(by), .. }) => format!("redeemed {by}\n"),
                    Some(ticket) if Instant::now() < ticket.until => "live\n".into(),
                    _ => "gone\n".into(),
                })
            }
            ["withdraw", name] => {
                let live = |t: &Ticket| t.by.is_none() && Instant::now() < t.until;
                if !self.tickets.get(*name).is_some_and(live) {
                    return Err(format!("no ticket named {name} can still be redeemed"));
                }
                self.tickets.remove(*name);
                ok()
            }
            ["unpair", key] => {
                if self.phones.remove(*key).is_none() && !self.back_ends.remove(*key) {
                    return Err(format!("no phone or back end is paired with the key {key}"));
                }
                self.apps.retain(|_, by| self.back_ends.contains(by));
                ok()
            }
            ["scope", key, rest @ ..] => {
                let Some(phone) = self.phones.get_mut(*key) else {
                    return Err(format!("no phone is paired with the key {key}"));
                };
                if self.removed.contains(&phone.device.person) {
                    return Err(format!("{} was removed", phone.device.person));
                }
                let rules = rest.chunks(2).map(|rule| match rule {
                    ["--app", rule] => Ok(Some((*rule).to_owned())),
                    ["--nothing"] if rest.len() == 1 => Ok(None),
                    _ => Err(format!("not a scope: {rest:?}")),
                });
                let scope: Result<Option<BTreeSet<String>>, String> = rules.collect();
                phone.scope = scope?.unwrap_or_default();
                ok()
            }
            _ => Err(format!("no such command: {line}")),
        }
    }

    fn issue(&mut self, person: &str, role: Role, agent: Option<String>) -> Result<String, String> {
        if self.removed.contains(person) {
            return Err(format!("{person} was removed"));
        }
        if self.held {
            return Err("held until setup has brought the household up to date".into());
        }
        Ok(self.ticket(Some(Device {
            person: person.to_owned(),
            role,
            agent,
        })))
    }

    fn ticket(&mut self, pairs: Option<Device>) -> String {
        let id = NodeKey::from_bytes(&[200; 32]).public();
        let ticket = Pairing::new(PeerSet::new()).issue(PeerAddr::new(id), LIFE);
        let until = Instant::now() + LIFE;
        let by = None;
        self.tickets
            .insert(ticket.id(), Ticket { pairs, until, by });
        format!("{ticket}\n")
    }

    fn set(&mut self, number: u64, words: &[&str]) -> Result<(), String> {
        let mut members = BTreeMap::new();
        let mut removed = BTreeSet::new();
        for word in words {
            let (name, what) = word.split_once('=').ok_or("not NAME=WHAT")?;
            match what {
                "owner" | "adult" | "minor" => {
                    members.insert(name.to_owned(), what.to_owned());
                }
                "removed" => drop(removed.insert(name.to_owned())),
                _ => return Err(format!("{what} is not known")),
            }
        }
        if let Some(at) = self.number {
            if number < at {
                return Err(format!("the household is at {at}, past {number}"));
            }
            if number == at && (members != self.members || removed != self.removed) {
                return Err(format!("the household at {at} says otherwise"));
            }
            if members.keys().any(|name| self.removed.contains(name)) {
                return Err("a name is never given again".into());
            }
            if !self.removed.is_subset(&removed) {
                return Err("the household must go on saying who was removed".into());
            }
        }
        (self.number, self.held) = (Some(number), false);
        (self.members, self.removed) = (members, removed);
        Ok(())
    }
}

/// `device` in the gateway's words.
fn what(device: &Device) -> String {
    let person = &device.person;
    match (device.role, &device.agent) {
        (_, Some(name)) => format!("{person}'s agent {name}"),
        (Role::App, None) => format!("{person}'s app"),
        (role, None) => format!("{person}'s {role} at {}", origin(role)),
    }
}

/// The program that runs services where the files are, as `kuri-pub-files`
/// does.
#[derive(Debug, Default)]
pub struct Program {
    services: BTreeMap<String, Runs>,
    keys: u8,
}

/// A service it can run.
#[derive(Debug)]
struct Runs {
    /// What it serves.
    app: String,
    /// Its key, while it is paired.
    key: Option<String>,
    /// The key it is said to have instead, if that is no true one.
    says: Option<String>,
    /// Why it cannot start, if it cannot.
    cannot: Option<String>,
    /// Why it ends as soon as it has paired, if it does.
    ends: Option<String>,
    said: Vec<String>,
}

impl Program {
    /// One that can run `services`, each with the app it serves.
    pub fn of<'a>(services: impl IntoIterator<Item = (&'a str, &'a str)>) -> Program {
        let services = services.into_iter().map(|(name, app)| {
            let runs = Runs {
                app: app.to_owned(),
                key: None,
                says: None,
                cannot: None,
                ends: None,
                said: Vec::new(),
            };
            (name.to_owned(), runs)
        });
        Program {
            services: services.collect(),
            keys: 100,
        }
    }

    /// From now on `service` cannot start, or can.
    pub fn cannot(&mut self, service: &str, why: Option<&str>) {
        self.services.get_mut(service).unwrap().cannot = why.map(str::to_owned);
    }

    /// From now on `service` ends as soon as it runs, or does not.
    pub fn ends(&mut self, service: &str, why: Option<&str>) {
        self.services.get_mut(service).unwrap().ends = why.map(str::to_owned);
    }

    /// From now on `service` is said to have `key`, or the one it has.
    pub fn says(&mut self, service: &str, key: Option<&str>) {
        self.services.get_mut(service).unwrap().says = key.map(str::to_owned);
    }

    fn standing(name: &str, runs: &Runs) -> Standing {
        Standing {
            service: name.to_owned(),
            paired: runs.key.is_some(),
            key: (runs.key.as_ref()).map(|key| runs.says.as_ref().unwrap_or(key).clone()),
            up: runs.key.is_some() && runs.ends.is_none(),
            said: runs.said.iter().chain(&runs.ends).cloned().collect(),
        }
    }

    pub fn services(&self) -> Vec<Standing> {
        let services = self.services.iter();
        services
            .map(|(name, runs)| Program::standing(name, runs))
            .collect()
    }

    fn named(&mut self, service: &str) -> Result<&mut Runs, Fault> {
        let runs = self.services.get_mut(service);
        runs.ok_or_else(|| Fault::new(Code::NotFound, "no such service"))
    }

    /// Starts `service` with the ticket called `ticket`, which it redeems at
    /// `gateway`.
    pub fn start(
        &mut self,
        gateway: &mut Gateway,
        service: &str,
        ticket: &str,
    ) -> Result<Standing, Fault> {
        self.keys += 1;
        let key = NodeKey::from_bytes(&[self.keys; 32]).public().to_string();
        let runs = self.named(service)?;
        if runs.key.is_some() {
            return Err(Fault::new(Code::Conflict, "it has a pairing"));
        }
        runs.said.clear();
        if let Some(why) = &runs.cannot {
            runs.said.push(why.clone());
        } else if gateway.redeem_back_end(ticket, &key, Instant::now()) {
            gateway.serve(&key, &runs.app);
            runs.key = Some(key);
        } else {
            runs.said.push("the gateway refused the ticket".into());
        }
        Ok(Program::standing(service, runs))
    }

    pub fn stop(&mut self, service: &str) -> Result<Standing, Fault> {
        let runs = self.named(service)?;
        runs.key = None;
        Ok(Program::standing(service, runs))
    }
}

/// The library and the drive, as each answers setup about folders.
#[derive(Debug, Default)]
pub struct Shelves {
    /// The library's libraries, each with its folder.
    pub libraries: BTreeMap<String, String>,
    /// Whether the library has yet to be set up.
    pub fresh: bool,
    /// The drive's places, each with its folder.
    pub places: BTreeMap<String, String>,
    /// The folders the drive was told last.
    pub told: Option<BTreeSet<String>>,
}

/// Whether one of two folders is, holds or is inside the other.
fn meet(one: &str, other: &str) -> bool {
    let holds = |one: &str, other: &str| {
        let rest = other.strip_prefix(one);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    holds(one, other) || holds(other, one)
}

impl Shelves {
    fn library(name: &str, folder: &str) -> LibraryFolders {
        LibraryFolders {
            id: 1,
            name: name.to_owned(),
            folders: vec![folder.to_owned()],
            // Where its own server runs, which is nowhere to the drive.
            elsewhere: vec!["/media/other".to_owned()],
        }
    }

    pub fn check(&self) -> Checked {
        let without = self.fresh || self.libraries.is_empty();
        let needs = without.then(|| Need {
            what: Needed::Library,
            detail: "pick a folder for the first".to_owned(),
        });
        Checked {
            ready: !without,
            server: Some("1.0".to_owned()),
            needs,
        }
    }

    pub fn libraries(&self) -> Result<Vec<LibraryFolders>, Fault> {
        if self.fresh {
            return Err(Fault::new(Code::NotReady, "it is not set up"));
        }
        let libraries = self.libraries.iter();
        Ok(libraries.map(|(n, f)| Shelves::library(n, f)).collect())
    }

    pub fn add_library(&mut self, new: &AddLibraryArgs) -> Result<LibraryFolders, Fault> {
        let AddLibraryArgs { name, folder } = new;
        match self.libraries.get(name) {
            Some(there) if there == folder => return Ok(Shelves::library(name, folder)),
            Some(_) => return Err(Fault::new(Code::Conflict, "another has the name")),
            None => {}
        }
        if self.libraries.values().any(|there| meet(there, folder)) {
            return Err(Fault::new(Code::NotApart, "another library has it"));
        }
        self.libraries.insert(name.clone(), folder.clone());
        Ok(Shelves::library(name, folder))
    }

    pub fn meets(&self, folder: &str) -> Result<Vec<PlaceMet>, Fault> {
        if self.told.is_none() {
            return Err(Fault::new(Code::NotReady, "it was told no folders"));
        }
        let places = self.places.iter().filter(|(_, at)| meet(at, folder));
        let met = places.map(|(name, _)| PlaceMet {
            place: format!("id of {name}"),
            name: name.clone(),
        });
        Ok(met.collect())
    }

    pub fn tell(&mut self, folders: &BTreeSet<String>) -> Result<(), Fault> {
        for folder in folders {
            let mut places = self.places.iter();
            if let Some((name, _)) = places.find(|(_, at)| meet(at, folder)) {
                let why = format!("{folder} meets the place {name}");
                return Err(Fault::new(Code::NotApart, why));
            }
        }
        self.told = Some(folders.clone());
        Ok(())
    }

    /// Whether the drive keeps out every folder of the library's.
    pub fn keeps_out(&self) -> bool {
        let told = self.told.as_ref();
        let mut folders = self.libraries.values();
        told.is_some_and(|told| folders.all(|folder| told.contains(folder)))
    }
}

/// What a machine that dies loses of what was not brought to its disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loss {
    /// All of it.
    All,
    /// What files hold, though they have their new names.
    Contents,
    /// Which names they have, though what they hold is there.
    Names,
}

/// A directory, with what of it is on the disk.
#[derive(Debug, Default)]
pub struct Files {
    files: Vec<File>,
    names: BTreeMap<String, usize>,
    names_on_disk: BTreeMap<String, usize>,
}

#[derive(Debug)]
struct File {
    holds: Vec<u8>,
    on_disk: Option<Vec<u8>>,
}

impl Files {
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let file = self.names.get(name)?;
        Some(self.files[*file].holds.clone())
    }

    pub fn write(&mut self, name: &str, bytes: Vec<u8>) {
        match self.names.get(name) {
            Some(file) => self.files[*file].holds = bytes,
            None => {
                self.names.insert(name.to_owned(), self.files.len());
                self.files.push(File {
                    holds: bytes,
                    on_disk: None,
                });
            }
        }
    }

    /// Whether there is such a file.
    pub fn sync(&mut self, name: &str) -> bool {
        let Some(file) = self.names.get(name) else {
            return false;
        };
        let file = &mut self.files[*file];
        file.on_disk = Some(file.holds.clone());
        true
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        if let Some(file) = self.names.remove(from) {
            self.names.insert(to.to_owned(), file);
        }
    }

    pub fn sync_names(&mut self) {
        self.names_on_disk = self.names.clone();
    }

    /// The machine dies.
    pub fn lose(&mut self, loss: Loss) {
        if loss != Loss::Names {
            for file in &mut self.files {
                if file.on_disk.as_ref() != Some(&file.holds) {
                    // Of what was being written, a part may be there.
                    file.holds.truncate(file.holds.len() / 2);
                }
            }
        }
        if loss != Loss::Contents {
            self.names = self.names_on_disk.clone();
        }
        for file in &mut self.files {
            file.on_disk = Some(file.holds.clone());
        }
        self.names_on_disk = self.names.clone();
    }
}
