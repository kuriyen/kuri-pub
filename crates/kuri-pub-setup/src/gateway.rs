//! Bringing the home's gateway to a change in the household.
//!
//! The gateway is told what is to be true, not what changed: the whole of
//! what each device may use, and the whole household, each time. So saying
//! it again after a restart, or after an answer that was lost, does no harm.
//! Only what is to be gone has to be remembered, a device unpaired and a
//! ticket withdrawn, since the household no longer names it: [`AtGateway`]
//! keeps those until the gateway has answered for each.
//!
//! **The household is said last.** After a start, the gateway serves no
//! device until it is given the household again. Given it first, it would
//! serve every device at once with what the device had before, one whose
//! person just lost a service included.
//!
//! **Whose a device is, the gateway is asked.** A phone that redeems a ticket
//! made for someone else is theirs from then on, and its requests say so,
//! before the household holds it as theirs. Given what the person before had,
//! it would reach for the new one what they were never given. So a device
//! that the gateway holds as anything but what the household says is given
//! nothing.
//!
//! See `docs/setup.md`, "The household".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use kuri_link::{Scope, Ticket, TicketState};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::apart::Apart;
use crate::forgets::Forgets;
use crate::grants::Services;
use crate::household::{Device, Home, Role};

/// Why the gateway did not do as told.
#[derive(Debug)]
pub enum ControlError {
    /// It could not be asked, or its answer did not come: to be tried again.
    Unreachable(io::Error),
    /// It refused, and says why.
    Refused(String),
    /// Its answer is not one this setup reads: another version's, say.
    Unreadable(String),
    /// It was not asked, since this cannot be one word of a [`Command`].
    NotAWord(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::Unreachable(e) => write!(f, "the gateway did not answer: {e}"),
            ControlError::Refused(why) => write!(f, "the gateway refused: {why}"),
            ControlError::Unreadable(what) => {
                write!(f, "the gateway's answer does not read: {what:?}")
            }
            ControlError::NotAWord(what) => {
                write!(f, "the gateway was not asked: {what:?} is not one word")
            }
        }
    }
}

impl std::error::Error for ControlError {}

/// A command for the gateway: one line, which it takes apart at its blanks.
///
/// What a command is about comes from elsewhere: a name from the household or
/// from setup's own file, a key, an app, an address. Each goes in as one word
/// or the command is not made; none is changed to fit. With a blank in it, a
/// name would say more than a name, such as what a device may use. The
/// gateway reads one line, so the end of one would leave out whoever comes
/// after it. With an `=` it would say what someone is, and with a hyphen
/// first it could be read as an option. The gateway cannot tell any of these
/// from what setup means, and nothing else makes a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command(String);

impl Command {
    /// The command that begins with `words`, which are the program's own.
    pub fn new(words: &'static str) -> Command {
        Command(words.to_owned())
    }

    /// The same with `word` after it.
    pub fn word(mut self, word: &str) -> Result<Command, ControlError> {
        let fits = !word.is_empty()
            && !word.starts_with('-')
            && word.bytes().all(|b| b.is_ascii_graphic() && b != b'=');
        if !fits {
            return Err(ControlError::NotAWord(word.to_owned()));
        }
        self.0.push(' ');
        self.0.push_str(word);
        Ok(self)
    }

    /// The same with an option, such as `--person`, that says `word`.
    pub fn option(mut self, option: &'static str, word: &str) -> Result<Command, ControlError> {
        self.0.push(' ');
        self.0.push_str(option);
        self.word(word)
    }

    /// The same with what a device may use. Everything is said as nothing:
    /// setup never works it out ([`grants`](crate::grants)).
    pub fn allowing(mut self, scope: &Scope) -> Result<Command, ControlError> {
        let mut rules = scope.rules().peekable();
        if rules.peek().is_none() {
            self.0.push_str(" --nothing");
        }
        rules.try_fold(self, |command, rule| command.option("--app", rule))
    }

    /// The same with `name=what`.
    fn entry(self, name: &str, what: &'static str) -> Result<Command, ControlError> {
        let mut command = self.word(name)?;
        command.0.push('=');
        command.0.push_str(what);
        Ok(command)
    }

    /// The line, without its end.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The gateway's control commands.
pub trait Control {
    /// The gateway's answer to one command.
    fn ask(&self, command: &Command) -> impl Future<Output = Result<String, ControlError>> + Send;
}

/// The control socket of a gateway on this machine.
#[derive(Clone, Debug)]
pub struct Socket(PathBuf);

/// The longest the gateway may take to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// What the gateway says when a command does not follow within two seconds of
/// the connection, as on a machine that is very busy. It refused nothing then:
/// taken for a refusal, this would unpair a device that is to lose what it may
/// use.
const NOT_READ: &str = "error: no command";

impl Socket {
    /// The socket of the gateway that keeps its state in `dir`.
    pub fn of(dir: impl Into<PathBuf>) -> Socket {
        Socket(dir.into().join("control"))
    }
}

impl Control for Socket {
    async fn ask(&self, command: &Command) -> Result<String, ControlError> {
        let line = command.as_str();
        let exchange = async {
            let mut stream = UnixStream::connect(&self.0).await?;
            stream.write_all(format!("{line}\n").as_bytes()).await?;
            stream.shutdown().await?;
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await?;
            // Every answer ends its line. One that does not was cut off.
            if !answer.ends_with('\n') {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            // Nor did it read the command, if it came too late.
            if answer.trim_end() == NOT_READ {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(answer)
        };
        let answer = tokio::time::timeout(ANSWER_WAIT, exchange)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            .map_err(ControlError::Unreachable)?;
        match answer.strip_prefix("error: ") {
            Some(why) => Err(ControlError::Refused(why.trim_end().to_owned())),
            None => Ok(answer),
        }
    }
}

/// Where the gateway's copy of the household stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// Setup has never given it one: each pairing made by hand says whose it
    /// is.
    ByHand,
    /// At this change.
    At(u64),
    /// At this change, and serving no person's device until it is given the
    /// household again, as after a start.
    Held(u64),
}

/// Where the copy of the household stands.
pub async fn stands(gateway: &impl Control) -> Result<Stands, ControlError> {
    let answer = gateway.ask(&Command::new("household")).await?;
    let line = answer.lines().next().unwrap_or_default();
    if line.starts_with("household by hand (") {
        return Ok(Stands::ByHand);
    }
    let read = line
        .strip_prefix("household from setup at ")
        .and_then(|rest| {
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            let number = rest[..end].parse().ok()?;
            match &rest[end..] {
                after if after.starts_with(" (") => Some(Stands::At(number)),
                after if after.starts_with(", held ") => Some(Stands::Held(number)),
                _ => None,
            }
        });
    read.ok_or_else(|| ControlError::Unreadable(line.to_owned()))
}

/// How long a ticket of the gateway's can be redeemed.
pub const TICKET_LIFE: Duration = Duration::from_secs(10 * 60);

/// A ticket that makes the device that redeems it `device`, and allows it
/// nothing. A page's is good on the page at `origin` alone.
pub async fn issue(
    gateway: &impl Control,
    device: &Device,
    origin: &str,
) -> Result<Ticket, ControlError> {
    let pair = match (device.role, &device.agent) {
        (_, Some(name)) => Command::new("pair agent").word(name)?,
        (Role::App, None) => Command::new("pair phone --role app"),
        (role, None) => Command::new("pair browser")
            .option("--role", role.as_str())?
            .option("--origin", origin)?,
    };
    let pair = pair.option("--person", &device.person)?;
    let answer = gateway.ask(&pair.allowing(&Scope::none())?).await?;
    // What it answered is a secret, and is not in the error.
    let unreadable = |e: kuri_link::TicketError| ControlError::Unreadable(e.to_string());
    answer.trim().parse().map_err(unreadable)
}

/// A ticket that pairs a back end, as which a service serves its apps through
/// the gateway.
pub async fn issue_back_end(gateway: &impl Control) -> Result<Ticket, ControlError> {
    let answer = gateway.ask(&Command::new("pair back-end")).await?;
    // What it answered is a secret, and is not in the error.
    let unreadable = |e: kuri_link::TicketError| ControlError::Unreadable(e.to_string());
    answer.trim().parse().map_err(unreadable)
}

/// Where the ticket named `ticket` stands.
pub async fn ticket(gateway: &impl Control, ticket: &str) -> Result<TicketState, ControlError> {
    let answer = gateway.ask(&Command::new("ticket").word(ticket)?).await?;
    let state = match answer.trim_end().split_once(' ') {
        Some(("redeemed", key)) => key.parse().ok().map(TicketState::Redeemed),
        Some(_) => None,
        None => match answer.trim_end() {
            "live" => Some(TicketState::Live),
            "redeeming" => Some(TicketState::Redeeming),
            "gone" => Some(TicketState::Gone),
            _ => None,
        },
    };
    state.ok_or(ControlError::Unreadable(answer))
}

/// Withdraws the ticket named `ticket`; whether it could still be redeemed.
pub async fn withdraw(gateway: &impl Control, ticket: &str) -> Result<bool, ControlError> {
    match gateway.ask(&Command::new("withdraw").word(ticket)?).await {
        Ok(_) => Ok(true),
        Err(ControlError::Refused(why)) if why.starts_with(NO_TICKET) => Ok(false),
        Err(e) => Err(e),
    }
}

/// What is paired with the gateway to use services, by key, each in the
/// gateway's words for it: `ana's app`, `the service builder`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Phones(BTreeMap<String, Phone>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Phone {
    what: String,
    /// What it may use.
    may: Scope,
}

impl Phones {
    /// What the gateway has paired now.
    pub async fn of(gateway: &impl Control) -> Result<Phones, ControlError> {
        let answer = gateway.ask(&Command::new("status")).await?;
        Phones::read(&answer).ok_or_else(|| {
            let line = answer.lines().find(|line| line.starts_with("phones ("));
            ControlError::Unreadable(line.unwrap_or("no phones listed").to_owned())
        })
    }

    /// `status` lists them as
    ///
    /// ```text
    /// phones (2):
    ///   KEY ana's app, may use only pub/get
    ///   KEY bo's setup at https://setup.example, may use nothing
    /// ```
    fn read(status: &str) -> Option<Phones> {
        let mut lines = status.lines();
        let count = lines.find_map(|line| line.strip_prefix("phones ("))?;
        let count: usize = count.strip_suffix("):")?.parse().ok()?;
        let phones: BTreeMap<String, Phone> = lines
            .take(count)
            .map(|line| {
                let (key, rest) = line.strip_prefix("  ")?.split_once(' ')?;
                let (what, may) = rest.split_once(", may use ")?;
                let may = match may.split_once(' ') {
                    None if may == "nothing" => Scope::none(),
                    Some(("only", rules)) => Scope::only(rules.split(' ')).ok()?,
                    _ if may == "all apps" => Scope::all(),
                    _ => return None,
                };
                let what = what.to_owned();
                Some((key.to_owned(), Phone { what, may }))
            })
            .collect::<Option<_>>()?;
        (phones.len() == count).then_some(Phones(phones))
    }

    /// Whether the gateway holds `key` as `device`.
    pub fn hold(&self, key: &str, device: &Device) -> bool {
        let person = &device.person;
        let said = match &device.agent {
            Some(name) => format!("{person}'s agent {name}"),
            None => format!("{person}'s {}", device.role),
        };
        self.0
            .get(key)
            .and_then(|phone| phone.what.strip_prefix(&said))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(" at "))
    }

    /// Whether anything is paired with the key `key`.
    fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Of `scope`, what the device `key` may use already.
    fn no_more(&self, key: &str, scope: &Scope) -> Scope {
        let Some(Phone { may, .. }) = self.0.get(key) else {
            return Scope::none();
        };
        // A rule is an app, with all its methods, or one method of it.
        let within = |rule: &str, scope: &Scope| {
            let app = rule.split_once('/').map(|(app, _)| app);
            scope.is_all() || scope.rules().any(|had| had == rule || Some(had) == app)
        };
        let both = scope.rules().chain(may.rules());
        let both = both.filter(|rule| within(rule, scope) && within(rule, may));
        // There is no scope of no rules, but nothing.
        Scope::only(both).unwrap_or(Scope::none())
    }
}

/// What is paired with the gateway to serve apps, by key, and which back end
/// each app is held by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackEnds {
    keys: BTreeSet<String>,
    apps: BTreeMap<String, String>,
}

impl BackEnds {
    /// What the gateway has paired now.
    pub async fn of(gateway: &impl Control) -> Result<BackEnds, ControlError> {
        let answer = gateway.ask(&Command::new("status")).await?;
        let read = BackEnds::read(&answer);
        read.ok_or_else(|| ControlError::Unreadable("no back ends listed".into()))
    }

    /// `status` lists them as
    ///
    /// ```text
    /// apps (1):
    ///   pub served by KEY
    /// back ends (2):
    ///   KEY
    ///   KEY
    /// ```
    fn read(status: &str) -> Option<BackEnds> {
        let listed = |name: &str| -> Option<Vec<&str>> {
            let mut lines = status.lines();
            let count = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(" ("))?;
            let count: usize = count.strip_suffix("):")?.parse().ok()?;
            let listed: Option<Vec<&str>> = (lines.take(count))
                .map(|line| line.strip_prefix("  "))
                .collect();
            listed.filter(|listed| listed.len() == count)
        };
        let apps = listed("apps")?.into_iter().map(|line| {
            let (rest, key) = line.rsplit_once(" by ")?;
            let (app, _served_or_offline) = rest.rsplit_once(' ')?;
            Some((app.to_owned(), key.to_owned()))
        });
        Some(BackEnds {
            keys: listed("back ends")?
                .into_iter()
                .map(str::to_owned)
                .collect(),
            apps: apps.collect::<Option<_>>()?,
        })
    }

    /// Whether `key` is a back end's.
    pub fn has(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    /// Whether a back end holds `app`, connected now or not.
    pub fn serve(&self, app: &str) -> bool {
        self.apps.contains_key(app)
    }

    /// An app that the back end `key` holds, if it holds one that is not of
    /// `apps`.
    pub fn serves_other(&self, key: &str, apps: &[String]) -> Option<&str> {
        let mut held = self.apps.iter().filter(|(_, by)| *by == key);
        let other = held.find(|(app, _)| !apps.contains(app))?;
        Some(other.0.as_str())
    }

    /// One of `apps` that a back end other than `key` holds, and which.
    pub fn taken(&self, apps: &[String], key: &str) -> Option<(&str, &str)> {
        let mut held = self.apps.iter().filter(|(app, _)| apps.contains(app));
        let taken = held.find(|(_, by)| *by != key)?;
        Some((taken.0.as_str(), taken.1.as_str()))
    }
}

/// How far the gateway has been brought, and what it has yet to let go.
/// Kept on disk with [`Forgets`], after each change and each time the
/// gateway has been brought to one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AtGateway {
    /// The last change the gateway has answered for in full.
    number: u64,
    /// The first change whose `forget` was answered after someone was given
    /// the service back, if the gateway has not been told since that they
    /// have it.
    again: Option<u64>,
    /// The devices and tickets of the last change taken in.
    devices: BTreeSet<String>,
    tickets: BTreeSet<String>,
    /// Devices to unpair and tickets to withdraw.
    unpair: BTreeSet<String>,
    withdraw: BTreeSet<String>,
}

/// How often whose the devices are may change while they are given what they
/// may use, before that is left for later.
const TRIES: usize = 4;

impl AtGateway {
    /// The last change the gateway has answered for in full; `0` before the
    /// first.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The last change that every device has what it says of it.
    pub fn settled(&self) -> u64 {
        let before = self.again.map(|number| number.saturating_sub(1));
        before.unwrap_or(self.number).min(self.number)
    }

    /// Whether nothing is left to be said to it about change `number`.
    pub fn stands_at(&self, number: u64) -> bool {
        self.number == number && self.again.is_none()
    }

    /// Someone given a service back has it from now on, since the service
    /// has answered the `forget` owed for change `number`: the gateway is to
    /// be told what their devices may use.
    pub fn say_again(&mut self, number: u64) {
        self.again = Some(self.again.map_or(number, |first| first.min(number)));
    }

    /// Takes in the household after one more change, as
    /// [`Forgets::take`] does.
    pub fn take(&mut self, home: &Home) {
        let devices: BTreeSet<String> = home.devices.keys().cloned().collect();
        let tickets: BTreeSet<String> = home.tickets.keys().cloned().collect();
        self.unpair
            .extend(self.devices.difference(&devices).cloned());
        // One paired again since is to stay.
        self.unpair.retain(|device| !devices.contains(device));
        self.withdraw
            .extend(self.tickets.difference(&tickets).cloned());
        self.devices = devices;
        self.tickets = tickets;
    }

    /// Brings the gateway to change `number`, after which the household is
    /// `home`, and says which of its devices the gateway does not hold as
    /// what they are there: unpaired by hand, or paired again as someone
    /// else's. Those may use nothing.
    ///
    /// Stops at the first thing the gateway does not do. All of it is then
    /// to be said again; what it let go of meanwhile stays noted.
    ///
    /// With `apart`, `home` may be wrong. Then no one is given more than they
    /// have, what is apart is given nothing, and the gateway is not taken to
    /// be brought anywhere: all of it is to be said again without.
    pub async fn bring(
        &mut self,
        gateway: &impl Control,
        number: u64,
        home: &Home,
        services: &Services,
        forgets: &Forgets,
        apart: Option<&Apart>,
    ) -> Result<BTreeSet<String>, ControlError> {
        // Made before anything is said, so that a household that cannot be
        // said changes nothing.
        let set = Command::new("household set").word(&number.to_string())?;
        let set = members(home).try_fold(set, |set, (name, what)| set.entry(name, what))?;
        for ticket in self.withdraw.clone() {
            let_go(gateway, &ticket, home).await?;
            self.withdraw.remove(&ticket);
        }
        if !self.unpair.is_empty() {
            let redeemed = redeemed(gateway, home).await?;
            for device in self.unpair.clone() {
                if redeemed.contains(&device) {
                    // It redeemed another ticket, and is about to be written
                    // down as what that one says. Unpaired now, it would have
                    // to be paired once more.
                    nothing(gateway, &device).await?;
                } else {
                    unpair(gateway, &device).await?;
                    self.unpair.remove(&device);
                }
            }
        }
        for ticket in apart.iter().flat_map(|apart| apart.tickets.keys()) {
            withdraw(gateway, ticket).await?;
        }
        let astray = scopes(gateway, home, services, forgets, apart).await?;
        if apart.is_some() && makes_more(gateway, home).await? {
            return Ok(astray);
        }
        gateway.ask(&set).await?;
        if apart.is_none() {
            self.number = number;
            self.again = None;
        }
        Ok(astray)
    }
}

/// Whether `home` says someone is more than the gateway has them as, a minor
/// before an adult, and that before an owner. To anyone it does not have yet,
/// setup has given nothing there.
async fn makes_more(gateway: &impl Control, home: &Home) -> Result<bool, ControlError> {
    let answer = gateway.ask(&Command::new("household")).await?;
    let now = has_them_as(&answer);
    let now = now.ok_or_else(|| ControlError::Unreadable("no household listed".into()))?;
    let more =
        |(name, what): (&str, &str)| now.get(name).is_some_and(|now| rank(what) > Some(*now));
    Ok(members(home).any(more))
}

/// Everyone in the gateway's household, which it lists as
///
/// ```text
/// household from setup at 7 (2):
///   ana, an owner
///   bo, a minor
/// ```
fn has_them_as(household: &str) -> Option<BTreeMap<&str, usize>> {
    let mut lines = household.lines();
    let (_, count) = lines.next()?.rsplit_once(" (")?;
    let count: usize = count.strip_suffix("):")?.parse().ok()?;
    let listed = lines.map(|line| {
        let (name, what) = line.strip_prefix("  ")?.split_once(", ")?;
        let (_article, what) = what.split_once(' ')?;
        Some((name, rank(what)?))
    });
    let listed: BTreeMap<_, _> = listed.collect::<Option<_>>()?;
    (listed.len() == count).then_some(listed)
}

fn rank(what: &str) -> Option<usize> {
    let ranks = ["removed", "minor", "adult", "owner"];
    ranks.iter().position(|rank| *rank == what)
}

/// Everyone who is or was in the household, and what the gateway's `household
/// set` is to say each is.
fn members(home: &Home) -> impl Iterator<Item = (&str, &'static str)> {
    let persons = home.persons.iter().map(|(name, resident)| {
        let what = match (resident.owner, resident.minor) {
            (true, false) => "owner",
            (false, false) => "adult",
            // kuri-dot lets no minor be an owner. Were one ever said to be,
            // they would be the narrower of the two.
            (_, true) => "minor",
        };
        (name.as_str(), what)
    });
    persons.chain(home.removed.iter().map(|name| (name.as_str(), "removed")))
}

/// Gives each device of `home` what it may use, and says which of them the
/// gateway does not hold as what they are there. With `apart`, none is given
/// more than it has.
async fn scopes(
    gateway: &impl Control,
    home: &Home,
    services: &Services,
    forgets: &Forgets,
    apart: Option<&Apart>,
) -> Result<BTreeSet<String>, ControlError> {
    let mut phones = Phones::of(gateway).await?;
    for _ in 0..TRIES {
        for key in apart.iter().flat_map(|apart| apart.devices.keys()) {
            if phones.has(key) {
                nothing(gateway, key).await?;
            }
        }
        let mut astray = BTreeSet::new();
        for (key, device) in &home.devices {
            if !phones.hold(key, device) {
                astray.insert(key.clone());
                if phones.has(key) {
                    nothing(gateway, key).await?;
                }
                continue;
            }
            let mut scope = home.allows(device, forgets, services);
            if let Some(apart) = apart {
                if apart.devices.contains_key(key) {
                    continue;
                }
                scope = phones.no_more(key, &scope);
            }
            if !give(gateway, key, &scope).await? {
                astray.insert(key.clone());
            }
        }
        // One may have become someone else's while they were said.
        let now = Phones::of(gateway).await?;
        let same =
            |(key, device): (&String, &Device)| phones.hold(key, device) == now.hold(key, device);
        if home.devices.iter().all(same) {
            return Ok(astray);
        }
        phones = now;
    }
    Err(ControlError::Refused(
        "whose the devices are changed each time they were told what they may use".into(),
    ))
}

/// Lets the device with the key `key` use `scope`; whether it is paired.
async fn give(gateway: &impl Control, key: &str, scope: &Scope) -> Result<bool, ControlError> {
    let scope = Command::new("scope").word(key)?.allowing(scope)?;
    match gateway.ask(&scope).await {
        Ok(_) => Ok(true),
        Err(ControlError::Refused(why)) if why.starts_with(NOT_A_PHONE) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Lets the device with the key `key` use nothing. The gateway narrows no
/// device of a person it knows was removed, so that one is unpaired.
async fn nothing(gateway: &impl Control, key: &str) -> Result<(), ControlError> {
    match give(gateway, key, &Scope::none()).await {
        Err(ControlError::Refused(_)) => unpair(gateway, key).await,
        other => other.map(drop),
    }
}

/// How the gateway begins its refusals about a key that is not paired, and
/// about a ticket that cannot be redeemed any more.
const NOT_A_PHONE: &str = "no phone is paired";
const NOT_PAIRED: &str = "no phone or back end is paired";
const NO_TICKET: &str = "no ticket named";

/// Unpairs `device`. One not paired is unpaired already.
pub(crate) async fn unpair(gateway: &impl Control, device: &str) -> Result<(), ControlError> {
    match gateway.ask(&Command::new("unpair").word(device)?).await {
        Err(ControlError::Refused(why)) if why.starts_with(NOT_PAIRED) => Ok(()),
        other => other.map(drop),
    }
}

/// Withdraws `ticket`. If a device redeemed it first and the household does
/// not hold that device, the device is unpaired.
async fn let_go(gateway: &impl Control, name: &str, home: &Home) -> Result<(), ControlError> {
    if withdraw(gateway, name).await? {
        return Ok(());
    }
    match ticket(gateway, name).await? {
        TicketState::Redeemed(key) if home.devices.contains_key(&key.to_string()) => Ok(()),
        TicketState::Redeemed(key) => unpair(gateway, &key.to_string()).await,
        TicketState::Gone => Ok(()),
        // Whom it pairs is not known yet.
        TicketState::Live | TicketState::Redeeming => Err(ControlError::Refused(format!(
            "the ticket {name} is being redeemed"
        ))),
    }
}

/// The devices that redeemed a ticket of `home`, which it is thus about to
/// hold.
async fn redeemed(gateway: &impl Control, home: &Home) -> Result<BTreeSet<String>, ControlError> {
    let mut keys = BTreeSet::new();
    for name in home.tickets.keys() {
        if let TicketState::Redeemed(key) = ticket(gateway, name).await? {
            keys.insert(key.to_string());
        }
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use kuri_link::NodeKey;
    use kuri_pub::access;

    use super::*;
    use crate::grants::Served;
    use crate::household::{Resident, Ticket as Issued};

    /// A device's key.
    fn key(seed: u8) -> String {
        NodeKey::from_bytes(&[seed; 32]).public().to_string()
    }

    /// Ana's phone, bo's phone, and one the household does not hold.
    fn keys() -> (String, String, String) {
        (key(1), key(2), key(9))
    }

    /// A gateway that notes what it is told, and answers what a test says
    /// for lines that begin a certain way, or `ok`.
    #[derive(Default)]
    struct Told {
        lines: Mutex<Vec<String>>,
        answers: Vec<(String, Option<String>)>,
        /// What it lists as paired, each time it is asked; the last again.
        phones: Mutex<Vec<Vec<(String, String)>>>,
    }

    impl Told {
        fn new(phones: &[(&str, &str)]) -> Told {
            let told = Told::default();
            told.lists(phones);
            told
        }

        /// The phones of [`home`].
        fn home() -> Told {
            let (a, b, _) = keys();
            Told::new(&[(&a, "ana's app"), (&b, "bo's app")])
        }

        fn lists(&self, phones: &[(&str, &str)]) {
            let phones = phones.iter().map(|(k, w)| (k.to_string(), w.to_string()));
            self.phones.lock().unwrap().push(phones.collect());
        }

        fn answering(mut self, start: &str, answer: Option<&str>) -> Told {
            self.answers.push((start.into(), answer.map(str::to_owned)));
            self
        }

        /// What it was told, without what it was only asked.
        fn lines(&self) -> Vec<String> {
            let lines = self.lines.lock().unwrap();
            let told = lines.iter().filter(|l| *l != "status");
            told.cloned().collect()
        }

        fn status(&self) -> String {
            let mut lists = self.phones.lock().unwrap();
            let phones = match lists.len() {
                0 => Vec::new(),
                1 => lists[0].clone(),
                _ => lists.remove(0),
            };
            let mut status = format!("gateway g\napps (0):\nphones ({}):\n", phones.len());
            for (key, what) in phones {
                let may = if what.contains(", may use ") {
                    ""
                } else {
                    ", may use nothing"
                };
                status += &format!("  {key} {what}{may}\n");
            }
            status + "back ends (0):\n"
        }
    }

    impl Control for Told {
        async fn ask(&self, command: &Command) -> Result<String, ControlError> {
            let line = command.as_str();
            self.lines.lock().unwrap().push(line.to_owned());
            let answer = (self.answers.iter()).find(|(start, _)| line.starts_with(start));
            match answer {
                None if line == "status" => Ok(self.status()),
                None => Ok("ok\n".into()),
                Some((_, None)) => Err(ControlError::Unreachable(io::ErrorKind::BrokenPipe.into())),
                Some((_, Some(answer))) => match answer.strip_prefix("error: ") {
                    Some(why) => Err(ControlError::Refused(why.to_owned())),
                    None => Ok(format!("{answer}\n")),
                },
            }
        }
    }

    fn services() -> Services {
        let served = Served {
            app: "dot".into(),
            methods: &access::DRIVE[..1],
        };
        BTreeMap::from([("drive".into(), vec![served])])
    }

    fn phone(person: &str) -> Device {
        Device {
            person: person.into(),
            role: Role::App,
            agent: None,
        }
    }

    /// Ana, an owner, with a phone; bo, given the drive, with a phone and a
    /// ticket; and cy, who is gone.
    fn home() -> Home {
        let resident = |owner: bool, given: &[&str]| Resident {
            minor: !owner,
            owner,
            given: given.iter().map(|s| s.to_string()).collect(),
            ..Resident::default()
        };
        let (a, b, _) = keys();
        Home {
            persons: BTreeMap::from([
                ("ana".into(), resident(true, &[])),
                ("bo".into(), resident(false, &["drive"])),
            ]),
            removed: ["cy".to_owned()].into(),
            devices: BTreeMap::from([(a, phone("ana")), (b, phone("bo"))]),
            tickets: BTreeMap::from([(
                "t1".into(),
                Issued {
                    pairs: phone("bo"),
                    expires: 600,
                },
            )]),
            services: ["drive".to_owned()].into(),
            ..Home::default()
        }
    }

    /// As the gateway lists them. What is cut short is not taken for a gateway
    /// that has fewer.
    #[test]
    fn who_serves_what_is_read_whole() {
        let (depot, chat, phone) = keys();
        let status = format!(
            "gateway {chat}\n  address 192.0.2.7:4433\napps (2):\n  dot offline by {chat}\n  \
             pub served by {depot}\nhousehold from setup at 7 (1):\n  ana owner\nphones (1):\n  \
             {phone} ana's app, may use nothing\nback ends (2):\n  {chat}\n  {depot}\n"
        );
        let paired = BackEnds::read(&status).unwrap();
        assert!(paired.has(&depot) && paired.has(&chat) && !paired.has(&phone));
        let apps = ["pub".to_owned()];
        assert_eq!(paired.serves_other(&depot, &apps), None);
        assert_eq!(paired.serves_other(&chat, &apps), Some("dot"));
        assert_eq!(paired.taken(&apps, &depot), None);
        assert_eq!(paired.taken(&apps, &chat), Some(("pub", depot.as_str())));
        assert!(paired.serve("pub") && paired.serve("dot") && !paired.serve("chat"));

        let none = "apps (0):\nphones (0):\nback ends (0):\n";
        assert_eq!(BackEnds::read(none), Some(BackEnds::default()));
        let last = status.trim_end().rfind('\n').unwrap();
        for cut in [&status[..last], &status[..status.len() / 2], ""] {
            assert_eq!(BackEnds::read(cut), None, "{cut}");
        }
        let strange = status.replace(" served by ", " is ");
        assert_eq!(BackEnds::read(&strange), None);
    }

    async fn bring(at: &mut AtGateway, told: &Told, home: &Home) -> Result<Vec<String>, String> {
        at.bring(told, 7, home, &services(), &Forgets::default(), None)
            .await
            .map(|astray| astray.into_iter().collect())
            .map_err(|e| e.to_string())
    }

    /// The words by which bo's phone is told what they have.
    fn has_the_drive(key: &str) -> String {
        format!("scope {key} --app dot/{}", access::DRIVE[0].name)
    }

    #[tokio::test]
    async fn devices_are_narrowed_before_the_household_is_said() {
        let (a, b, _) = keys();
        let mut at = AtGateway::default();
        at.take(&home());
        let mut after = home();
        after.persons.get_mut("bo").unwrap().given.clear();
        after.devices.remove(&a);
        after.tickets.clear();
        at.take(&after);
        let told = Told::home();
        assert_eq!(bring(&mut at, &told, &after).await, Ok(vec![]));
        assert_eq!(
            told.lines(),
            [
                "withdraw t1".to_owned(),
                format!("unpair {a}"),
                format!("scope {b} --nothing"),
                "household set 7 ana=owner bo=minor cy=removed".to_owned(),
            ]
        );
        assert_eq!(at.number(), 7);
        // Said again, it lets go of nothing twice.
        let told = Told::home();
        bring(&mut at, &told, &after).await.unwrap();
        assert_eq!(told.lines().len(), 2);
    }

    /// Whoever the household says is both is what may do less.
    #[test]
    fn a_minor_is_said_to_be_no_owner() {
        let said = |owner, minor| {
            let given = BTreeSet::new();
            let resident = Resident {
                minor,
                owner,
                given,
                ..Resident::default()
            };
            let persons = BTreeMap::from([("bo".into(), resident)]);
            let home = Home {
                persons,
                ..Home::default()
            };
            let (name, what) = members(&home).next().unwrap();
            assert_eq!(name, "bo");
            what
        };
        assert_eq!(said(true, true), "minor");
        assert_eq!(said(false, true), "minor");
        assert_eq!(said(true, false), "owner");
        assert_eq!(said(false, false), "adult");
    }

    #[tokio::test]
    async fn a_device_gets_what_its_person_has() {
        let (_, b, _) = keys();
        let mut at = AtGateway::default();
        at.take(&home());
        let told = Told::home();
        bring(&mut at, &told, &home()).await.unwrap();
        assert!(told.lines().contains(&has_the_drive(&b)));
        // Kept from the drive until it has forgotten them.
        let mut forgets = Forgets::default();
        let running = ["drive".to_owned()].into();
        for (number, given) in [(1, &["drive"][..]), (2, &[]), (3, &["drive"])] {
            let mut home = home();
            home.persons.get_mut("bo").unwrap().given =
                given.iter().map(|s| s.to_string()).collect();
            forgets.take(number, &home.holders(), &running).unwrap();
        }
        let told = Told::home();
        at.bring(&told, 8, &home(), &services(), &forgets, None)
            .await
            .unwrap();
        assert!(told.lines().contains(&format!("scope {b} --nothing")));
    }

    /// What was not answered is said again; what was, is not.
    #[tokio::test]
    async fn what_the_gateway_did_not_answer_is_still_to_do() {
        let (_, b, _) = keys();
        let mut at = AtGateway::default();
        at.take(&home());
        at.take(&Home::default());
        for stop in [format!("unpair {b}"), "household".to_owned()] {
            let told = Told::home().answering(&stop, None);
            bring(&mut at, &told, &Home::default()).await.unwrap_err();
            assert!(told.lines().last().unwrap().starts_with(&stop));
            assert_eq!(at.number(), 0);
        }
        let told = Told::default();
        bring(&mut at, &told, &Home::default()).await.unwrap();
        assert_eq!(told.lines(), ["household set 7"]);
    }

    #[tokio::test]
    async fn what_is_gone_already_stops_nothing() {
        let (a, b, _) = keys();
        let mut at = AtGateway::default();
        at.take(&home());
        let mut after = home();
        after.devices.remove(&a);
        after.tickets.clear();
        at.take(&after);
        let gone = || {
            Told::home()
                .answering(
                    "withdraw",
                    Some("error: no ticket named t1 can still be redeemed"),
                )
                .answering("ticket", Some("gone"))
                .answering(
                    "unpair",
                    Some("error: no phone or back end is paired with the key"),
                )
        };
        let told = gone().answering("scope", Some("error: no phone is paired with the key"));
        assert_eq!(bring(&mut at, &told, &after).await, Ok(vec![b]));
        // Any other refusal does.
        let mut at = AtGateway::default();
        at.take(&after);
        let told = gone().answering("scope", Some("error: the disk is full"));
        bring(&mut at, &told, &after).await.unwrap_err();
        assert!(!told.lines().iter().any(|l| l.starts_with("household")));
    }

    /// A ticket withdrawn too late paired a device the household does not
    /// hold: it is unpaired. One the household holds stays.
    #[tokio::test]
    async fn a_ticket_redeemed_before_it_was_withdrawn_leaves_no_device() {
        let (a, _, x) = keys();
        let spent = Some("error: no ticket named t1 can still be redeemed");
        for (by, unpaired) in [(&x, true), (&a, false)] {
            let mut at = AtGateway::default();
            at.take(&home());
            let mut after = home();
            after.tickets.clear();
            at.take(&after);
            let told = Told::home()
                .answering("withdraw", spent)
                .answering("ticket", Some(&format!("redeemed {by}")));
            bring(&mut at, &told, &after).await.unwrap();
            assert_eq!(told.lines().contains(&format!("unpair {x}")), unpaired);
            assert!(!told.lines().contains(&format!("unpair {a}")));
        }
        let mut at = AtGateway::default();
        at.take(&home());
        at.take(&Home::default());
        let told = Told::home()
            .answering("withdraw", spent)
            .answering("ticket", Some("redeeming"));
        bring(&mut at, &told, &Home::default()).await.unwrap_err();
        // Not withdrawn for another reason is not withdrawn.
        let told = Told::home().answering("withdraw", Some("error: the disk is full"));
        bring(&mut at, &told, &Home::default()).await.unwrap_err();
    }

    #[test]
    fn a_device_paired_again_is_not_unpaired() {
        let mut at = AtGateway::default();
        at.take(&home());
        at.take(&Home::default());
        at.take(&home());
        assert!(at.unpair.is_empty());
    }

    /// Bo's phone redeemed a ticket of cy's, or was paired as something else:
    /// what bo has is not for them.
    #[tokio::test]
    async fn a_device_that_became_someone_elses_gets_nothing() {
        let (a, b, _) = keys();
        for else_ in ["cy's app", "bo's page at https://pub.example", "bob's app"] {
            let told = Told::new(&[(&a, "ana's app"), (&b, else_)]);
            let astray = bring(&mut AtGateway::default(), &told, &home()).await;
            assert_eq!(astray, Ok(vec![b.clone()]), "{else_}");
            assert!(told.lines().contains(&format!("scope {b} --nothing")));
            assert!(!told.lines().contains(&has_the_drive(&b)), "{else_}");
        }
        // One of a person the gateway knows was removed it narrows no more.
        let told = Told::new(&[(&a, "ana's app"), (&b, "cy's app")])
            .answering(&format!("scope {b}"), Some("error: cy was removed"));
        bring(&mut AtGateway::default(), &told, &home())
            .await
            .unwrap();
        assert!(told.lines().contains(&format!("unpair {b}")));
        // One not paired at all is told nothing.
        let told = Told::new(&[(&a, "ana's app")]);
        let astray = bring(&mut AtGateway::default(), &told, &home()).await;
        assert_eq!(astray, Ok(vec![b.clone()]));
        assert!(!told.lines().iter().any(|l| l.contains(&b)));
    }

    /// As the gateway says it, and what two lists have in common.
    #[test]
    fn what_a_device_may_use_is_read_and_never_grows() {
        let phones = |may: &str| {
            Phones::read(&format!("phones (1):\n  k ana's app, may use {may}\n")).unwrap()
        };
        let scope = |rules: &str| match rules {
            "nothing" => Scope::none(),
            _ => Scope::only(rules.split(' ')).unwrap(),
        };
        for (has, wants, gets) in [
            ("all apps", "a b/one", "a b/one"),
            ("nothing", "a b/one", "nothing"),
            ("only a b/one", "a b/one", "a b/one"),
            ("only a", "a b/one", "a"),
            ("only a b", "a/one c", "a/one"),
            ("only a/one a/two b/one", "a b/two", "a/one a/two"),
            ("only a", "ab a-b/one", "nothing"),
            ("only a b", "nothing", "nothing"),
        ] {
            assert_eq!(
                phones(has).no_more("k", &scope(wants)),
                scope(gets),
                "{has}"
            );
            assert_eq!(phones(has).no_more("other", &scope(wants)), Scope::none());
        }
        for unread in ["what it likes", "only", "only a/b/c", "nothing much"] {
            let status = format!("phones (1):\n  k ana's app, may use {unread}\n");
            assert_eq!(Phones::read(&status), None, "{unread}");
        }
    }

    /// As the gateway lists its household. What is not read as that is not
    /// taken for a smaller one.
    #[test]
    fn whom_the_gateway_has_is_read_whole() {
        let list = "household from setup at 7, held until setup gives it again (3):\n  \
                    ana, an owner\n  bo, a minor\n  cy, an adult\n";
        let has = has_them_as(list).unwrap();
        assert!(has["ana"] > has["cy"] && has["cy"] > has["bo"]);
        assert_eq!(has.len(), 3);
        let none = has_them_as("household by hand (0):\n");
        assert_eq!(none, Some(BTreeMap::new()));
        for unread in [
            "",
            "ok\n",
            &list[..list.len() - 15],
            &list.replace("a minor", "a cat"),
        ] {
            assert_eq!(has_them_as(unread), None, "{unread}");
        }
    }

    /// Kuri-dot may have it otherwise: what is apart may use nothing, everyone
    /// else no more than they do, and it all has to be said again.
    #[tokio::test]
    async fn while_kuri_dot_is_apart_no_one_is_given_more() {
        let (a, b, x) = keys();
        let some = |names: &[&str]| -> BTreeMap<String, String> {
            let names = names.iter().map(|name| (name.to_string(), String::new()));
            names.collect()
        };
        let list =
            |anas: &str| format!("household from setup at 6 (2):\n  ana, {anas}\n  bo, a minor\n");
        let set = "household set 7 ana=owner bo=minor cy=removed".to_owned();
        for (anas, said) in [("an owner", true), ("an adult", false), ("a minor", false)] {
            let told = Told::new(&[
                (&a, "ana's app, may use only dot other"),
                (&b, "bo's app"),
                (&x, "cy's app"),
            ]);
            let told = told
                .answering("household set", Some("ok"))
                .answering("household", Some(list(anas).trim_end()));
            let mut at = AtGateway::default();
            at.take(&home());
            let apart = Apart {
                devices: some(&[&x]),
                tickets: some(&["t1"]),
            };
            let (home, services, forgets) = (home(), services(), Forgets::default());
            let brought = at.bring(&told, 7, &home, &services, &forgets, Some(&apart));
            assert_eq!(brought.await.unwrap(), BTreeSet::new());
            let mut lines = vec![
                "withdraw t1".to_owned(),
                format!("scope {x} --nothing"),
                has_the_drive(&a),
                format!("scope {b} --nothing"),
                "household".to_owned(),
            ];
            let order = |mut lines: Vec<String>| {
                lines.sort();
                lines
            };
            lines.extend(said.then(|| set.clone()));
            assert_eq!(order(told.lines()), order(lines), "{anas}");
            assert_eq!(at.number(), 0);
        }
        // One of the household's own that kuri-dot has otherwise.
        let told = Told::new(&[(&a, "ana's app, may use only dot"), (&b, "bo's app")])
            .answering("household set", Some("ok"))
            .answering("household", Some(list("an owner").trim_end()));
        let apart = Apart {
            devices: some(&[&a]),
            tickets: some(&[]),
        };
        let mut at = AtGateway::default();
        let (home, services, forgets) = (home(), services(), Forgets::default());
        let brought = at.bring(&told, 7, &home, &services, &forgets, Some(&apart));
        brought.await.unwrap();
        assert!(told.lines().contains(&format!("scope {a} --nothing")));
        assert!(!told.lines().contains(&has_the_drive(&a)));
    }

    /// The ticket was redeemed after the gateway was asked and before the
    /// device was given what bo has.
    #[tokio::test]
    async fn a_device_that_becomes_someone_elses_meanwhile_gets_nothing() {
        let (a, b, _) = keys();
        let told = Told::home();
        told.lists(&[(&a, "ana's app"), (&b, "cy's app")]);
        let astray = bring(&mut AtGateway::default(), &told, &home()).await;
        assert_eq!(astray, Ok(vec![b.clone()]));
        let lines = told.lines();
        let of_bo: Vec<&String> = lines.iter().filter(|l| l.contains(&b)).collect();
        assert_eq!(
            of_bo,
            [&has_the_drive(&b), &format!("scope {b} --nothing")],
            "{lines:?}"
        );
        assert!(lines.last().unwrap().starts_with("household set"));
    }

    /// A phone passed on is taken from one person and given to another in
    /// two changes. Between them it is kept paired, with nothing.
    #[tokio::test]
    async fn a_device_about_to_be_paired_anew_is_not_unpaired() {
        let (a, b, _) = keys();
        let mut at = AtGateway::default();
        at.take(&home());
        let mut between = home();
        between.devices.remove(&a);
        at.take(&between);
        let told = Told::new(&[(&a, "bo's app"), (&b, "bo's app")])
            .answering("ticket t1", Some(&format!("redeemed {a}")));
        bring(&mut at, &told, &between).await.unwrap();
        assert!(told.lines().contains(&format!("scope {a} --nothing")));
        assert!(!told.lines().contains(&format!("unpair {a}")));
        // The ticket withdrawn instead, it goes.
        between.tickets.clear();
        at.take(&between);
        let told = Told::new(&[(&a, "bo's app"), (&b, "bo's app")]);
        bring(&mut at, &told, &between).await.unwrap();
        assert!(told.lines().contains(&format!("unpair {a}")));
    }

    /// Given back what they had to wait for, they have it once the gateway
    /// has been told, and not before.
    #[tokio::test]
    async fn what_is_to_be_said_again_is_not_settled() {
        let mut at = AtGateway::default();
        at.take(&home());
        bring(&mut at, &Told::home(), &home()).await.unwrap();
        assert!(at.stands_at(7) && at.settled() == 7);
        at.say_again(4);
        at.say_again(5);
        assert!(!at.stands_at(7));
        assert_eq!((at.number(), at.settled()), (7, 3));
        let cut = Told::home().answering("household", None);
        bring(&mut at, &cut, &home()).await.unwrap_err();
        assert_eq!(at.settled(), 3);
        bring(&mut at, &Told::home(), &home()).await.unwrap();
        assert!(at.stands_at(7) && at.settled() == 7);
    }

    #[tokio::test]
    async fn the_gateway_says_where_it_stands() {
        for (line, stand) in [
            ("household by hand (0):", Some(Stands::ByHand)),
            ("household from setup at 12 (3):", Some(Stands::At(12))),
            (
                "household from setup at 12, held until setup gives it again (3):",
                Some(Stands::Held(12)),
            ),
            ("household from setup at 12 and waiting (3):", None),
            ("household from setup at (3):", None),
            ("households", None),
        ] {
            let told = Told::default().answering("household", Some(line));
            assert_eq!(stands(&told).await.ok(), stand, "{line}");
        }
    }

    #[tokio::test]
    async fn a_ticket_is_asked_for_nothing() {
        let told = Told::default().answering("pair", Some("not a ticket"));
        let mut asked = Vec::new();
        for (role, agent) in [
            (Role::App, None),
            (Role::Setup, None),
            (Role::Page, None),
            (Role::Preview, None),
            (Role::Agent, Some("helper".to_owned())),
        ] {
            let person = "ana".into();
            let device = Device {
                person,
                role,
                agent,
            };
            let error = issue(&told, &device, "https://setup.example").await;
            assert!(matches!(error, Err(ControlError::Unreadable(_))));
            asked = told.lines();
        }
        let at = "--origin https://setup.example --person ana --nothing";
        assert_eq!(
            asked,
            [
                "pair phone --role app --person ana --nothing".to_owned(),
                format!("pair browser --role setup {at}"),
                format!("pair browser --role page {at}"),
                format!("pair browser --role preview {at}"),
                "pair agent helper --person ana --nothing".to_owned(),
            ]
        );
    }

    /// What a name, a key, an app or an address must not be, each with what
    /// it would be taken for.
    const NOT_WORDS: [&str; 7] = [
        // One that says more.
        "bo --all-apps",
        // The end of the line.
        "bo\ncy",
        "bo\r",
        // Another's entry, or one's own.
        "bo=owner",
        // An option.
        "--all-apps",
        // Nothing, so that what follows is taken for it.
        "",
        "\u{a0}",
    ];

    fn not_a_word<T: fmt::Debug>(answer: Result<T, ControlError>, word: &str) {
        match answer {
            Err(ControlError::NotAWord(what)) => assert_eq!(what, word),
            other => panic!("{word:?}: {other:?}"),
        }
    }

    #[tokio::test]
    async fn what_is_not_one_word_is_in_no_command() {
        let (a, ..) = keys();
        for bad in NOT_WORDS {
            let told = Told::home();
            not_a_word(ticket(&told, bad).await, bad);
            not_a_word(withdraw(&told, bad).await, bad);
            not_a_word(unpair(&told, bad).await, bad);
            not_a_word(give(&told, bad, &Scope::none()).await, bad);
            not_a_word(nothing(&told, bad).await, bad);

            let origin = "https://setup.example";
            let agent = |person: &str, name: &str| Device {
                role: Role::Agent,
                agent: Some(name.to_owned()),
                ..phone(person)
            };
            let page = |person: &str| Device {
                role: Role::Setup,
                ..phone(person)
            };
            for device in [phone(bad), page(bad), agent(bad, "helper")] {
                not_a_word(issue(&told, &device, origin).await, bad);
            }
            not_a_word(issue(&told, &agent("ana", bad), "").await, bad);
            not_a_word(issue(&told, &page("ana"), bad).await, bad);

            // Of what a device may use. Kuri Link lets no rule have a blank.
            if let Ok(scope) = Scope::only([bad]) {
                not_a_word(give(&told, &a, &scope).await, bad);
            }
            assert_eq!(told.lines.lock().unwrap().as_slice(), [""; 0]);
        }
    }

    /// Nor is anything said of a household with such a name in it, wherever
    /// it came from: what the others have stays as it was.
    #[tokio::test]
    async fn a_household_with_no_name_for_someone_is_not_said() {
        for bad in NOT_WORDS {
            let mut one = home();
            one.persons.insert(bad.into(), Resident::default());
            let mut other = home();
            other.removed.insert(bad.into());
            for home in [one, other] {
                let told = Told::home();
                let mut at = AtGateway::default();
                let brought = at
                    .bring(&told, 1, &home, &services(), &Forgets::default(), None)
                    .await;
                not_a_word(brought, bad);
                assert_eq!(told.lines.lock().unwrap().as_slice(), [""; 0]);
                assert_eq!(at.number(), 0);
            }
        }
    }

    #[test]
    fn a_command_is_one_line() {
        let scope = Scope::only(["pub/get", "pub-build:app:page/base"]).unwrap();
        let scope = Command::new("scope").word("k").unwrap().allowing(&scope);
        let line = "scope k --app pub-build:app:page/base --app pub/get";
        assert_eq!(scope.unwrap().as_str(), line);
        let at = "https://[::1]:8093";
        let pair = Command::new("pair browser").option("--origin", at).unwrap();
        assert_eq!(pair.as_str(), "pair browser --origin https://[::1]:8093");
    }

    #[test]
    fn what_is_paired_is_read_whole_or_not_at_all() {
        let (a, b, x) = keys();
        let status = format!(
            "gateway g\n  address 127.0.0.1:1\napps (1):\n  dot served by d\n\
             household from setup at 3 (2):\n  ana, an owner\n  bo, a minor\n\
             phones (3):\n  {a} ana's setup at https://setup.example, may use only dot\n  \
             {b} bo's agent helper, may use nothing\n  {x} the service setup, may use all apps\n\
             back ends (1):\n  d\n"
        );
        let phones = Phones::read(&status).unwrap();
        let mut ana = phone("ana");
        ana.role = Role::Setup;
        assert!(phones.hold(&a, &ana) && !phones.hold(&a, &phone("ana")));
        let mut bo = phone("bo");
        assert!(!phones.hold(&b, &bo));
        (bo.role, bo.agent) = (Role::Agent, Some("helper".into()));
        assert!(phones.hold(&b, &bo) && !phones.hold(&x, &bo));
        bo.agent = Some("help".into());
        assert!(!phones.hold(&b, &bo));
        for (from, to) in [
            ("phones (3)", "phones (4)"),
            ("phones (3)", "devices (3)"),
            (", may use nothing", ""),
        ] {
            assert_eq!(Phones::read(&status.replace(from, to)), None, "{from}");
        }
        // Cut off after the second.
        let cut = status.find(&format!("  {x}")).unwrap();
        assert_eq!(Phones::read(&status[..cut]), None);
    }

    /// An answer that stops within a line was cut off, and says nothing. Nor
    /// does one to a command that was never read.
    #[tokio::test]
    async fn an_answer_cut_short_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::UnixListener::bind(dir.path().join("control")).unwrap();
        let gateway = Socket::of(dir.path());
        for (says, answers) in [
            ("ok\n", true),
            ("household from setup at 1", false),
            ("error: no command\n", false),
        ] {
            let answer = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut asked = String::new();
                stream.read_to_string(&mut asked).await.unwrap();
                stream.write_all(says.as_bytes()).await.unwrap();
                asked
            };
            let household = Command::new("household");
            let (answer, asked) = tokio::join!(gateway.ask(&household), answer);
            assert_eq!(asked, "household\n");
            match answer {
                Ok(_) => assert!(answers, "{says}"),
                Err(e) => assert!(!answers && matches!(e, ControlError::Unreachable(_)), "{e}"),
            }
        }
    }
}
