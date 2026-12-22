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
//! See `docs/setup.md`, "The household".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use kuri_link::{Role, Scope};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::forgets::Forgets;
use crate::grants::{self, Holder, Services};

/// The household as kuri-dot's log says it up to some number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Home {
    /// Who lives in the home, by name.
    pub persons: BTreeMap<String, Resident>,
    /// The names of persons removed.
    pub removed: BTreeSet<String>,
    /// The paired devices, by key.
    pub devices: BTreeMap<String, Device>,
    /// The names of the tickets not yet redeemed or withdrawn.
    pub tickets: BTreeSet<String>,
}

/// A person in the household.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resident {
    /// Whether they are under age.
    pub minor: bool,
    /// Whether they are an owner.
    pub owner: bool,
    /// The services given to them by name.
    pub given: BTreeSet<String>,
}

/// A paired device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Whose it is.
    pub person: String,
    /// What it is paired as.
    pub role: Role,
}

impl Home {
    /// What `person` has of the services, with what `forgets` still keeps
    /// them from; `None` for someone the household does not hold.
    pub fn holder(&self, person: &str, forgets: &Forgets) -> Option<Holder> {
        self.persons.get(person).map(|resident| Holder {
            owner: resident.owner,
            given: resident.given.clone(),
            withheld: forgets.withheld(person),
        })
    }

    /// The household as the gateway's `household set` takes it.
    fn words(&self) -> impl Iterator<Item = String> {
        let persons = self.persons.iter().map(|(name, resident)| {
            let what = match (resident.owner, resident.minor) {
                (true, false) => "owner",
                (false, false) => "adult",
                // kuri-dot lets no minor be an owner. Were one ever said to
                // be, they would be the narrower of the two.
                (_, true) => "minor",
            };
            format!("{name}={what}")
        });
        persons.chain(self.removed.iter().map(|name| format!("{name}=removed")))
    }
}

/// Why the gateway did not do as told.
#[derive(Debug)]
pub enum ControlError {
    /// It could not be asked, or its answer did not come: to be tried again.
    Unreachable(io::Error),
    /// It refused, and says why.
    Refused(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::Unreachable(e) => write!(f, "the gateway did not answer: {e}"),
            ControlError::Refused(why) => write!(f, "the gateway refused: {why}"),
        }
    }
}

impl std::error::Error for ControlError {}

/// The gateway's control commands.
pub trait Control {
    /// The gateway's answer to one command line.
    fn ask(&self, line: &str) -> impl Future<Output = Result<String, ControlError>> + Send;
}

/// The control socket of a gateway on this machine.
#[derive(Clone, Debug)]
pub struct Socket(PathBuf);

/// The longest the gateway may take to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

impl Socket {
    /// The socket of the gateway that keeps its state in `dir`.
    pub fn of(dir: impl Into<PathBuf>) -> Socket {
        Socket(dir.into().join("control"))
    }
}

impl Control for Socket {
    async fn ask(&self, line: &str) -> Result<String, ControlError> {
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

/// How far the gateway has been brought, and what it has yet to let go.
/// Kept on disk with [`Forgets`], after each change and each time the
/// gateway has been brought to one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AtGateway {
    /// The last change the gateway has answered for in full.
    number: u64,
    /// The devices and tickets of the last change taken in.
    devices: BTreeSet<String>,
    tickets: BTreeSet<String>,
    /// Devices to unpair and tickets to withdraw.
    unpair: BTreeSet<String>,
    withdraw: BTreeSet<String>,
}

impl AtGateway {
    /// The last change the gateway has answered for in full; `0` before the
    /// first.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// Takes in the household after one more change, as
    /// [`Forgets::take`] does.
    pub fn take(&mut self, home: &Home) {
        let devices: BTreeSet<String> = home.devices.keys().cloned().collect();
        self.unpair
            .extend(self.devices.difference(&devices).cloned());
        // One paired again since is to stay.
        self.unpair.retain(|device| !devices.contains(device));
        self.withdraw
            .extend(self.tickets.difference(&home.tickets).cloned());
        self.devices = devices;
        self.tickets = home.tickets.clone();
    }

    /// Brings the gateway to change `number`, after which the household is
    /// `home`, and says which of its devices the gateway does not know:
    /// unpaired there by hand, so they reach nothing.
    ///
    /// Stops at the first thing the gateway does not do. All of it is then
    /// to be said again; what it let go of meanwhile stays noted.
    pub async fn bring(
        &mut self,
        gateway: &impl Control,
        number: u64,
        home: &Home,
        services: &Services,
        forgets: &Forgets,
    ) -> Result<Vec<String>, ControlError> {
        for ticket in self.withdraw.clone() {
            withdraw(gateway, &ticket, home).await?;
            self.withdraw.remove(&ticket);
        }
        for device in self.unpair.clone() {
            unpair(gateway, &device).await?;
            self.unpair.remove(&device);
        }
        let mut unknown = Vec::new();
        for (key, device) in &home.devices {
            let holder = home.holder(&device.person, forgets);
            let scope = grants::device(device.role, holder.as_ref(), services);
            match gateway.ask(&format!("scope {key}{}", flags(&scope))).await {
                Ok(_) => {}
                Err(ControlError::Refused(why)) if why.starts_with(NOT_A_PHONE) => {
                    unknown.push(key.clone());
                }
                Err(e) => return Err(e),
            }
        }
        let mut line = format!("household set {number}");
        for word in home.words() {
            line.push(' ');
            line.push_str(&word);
        }
        gateway.ask(&line).await?;
        self.number = number;
        Ok(unknown)
    }
}

/// How the gateway begins its refusals about a key that is not paired.
const NOT_A_PHONE: &str = "no phone is paired";
const NOT_PAIRED: &str = "no phone or back end is paired";

/// Unpairs `device`. One not paired is unpaired already.
async fn unpair(gateway: &impl Control, device: &str) -> Result<(), ControlError> {
    match gateway.ask(&format!("unpair {device}")).await {
        Err(ControlError::Refused(why)) if why.starts_with(NOT_PAIRED) => Ok(()),
        other => other.map(drop),
    }
}

/// Withdraws `ticket`. If a device redeemed it first and the household does
/// not hold that device, the device is unpaired.
async fn withdraw(gateway: &impl Control, ticket: &str, home: &Home) -> Result<(), ControlError> {
    match gateway.ask(&format!("withdraw {ticket}")).await {
        Err(ControlError::Refused(_)) => {}
        other => return other.map(drop),
    }
    let state = gateway.ask(&format!("ticket {ticket}")).await?;
    match state.trim_end().split_once(' ') {
        Some(("redeemed", device)) if home.devices.contains_key(device) => Ok(()),
        Some(("redeemed", device)) => unpair(gateway, device).await,
        None if state.trim_end() == "gone" => Ok(()),
        // Being redeemed at this moment: whom it pairs is not known yet.
        _ => Err(ControlError::Refused(format!(
            "the ticket {ticket} is {}",
            state.trim_end()
        ))),
    }
}

/// `scope` as the gateway's commands take it, with a space before each word.
/// Everything is said as nothing: setup never works it out ([`grants`]).
fn flags(scope: &Scope) -> String {
    let rules: String = scope.rules().map(|rule| format!(" --app {rule}")).collect();
    if rules.is_empty() {
        " --nothing".into()
    } else {
        rules
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use kuri_pub::access;

    use super::*;
    use crate::grants::Served;

    /// A gateway that notes what it is told, and answers what a test says
    /// for lines that begin a certain way, or `ok`.
    #[derive(Default)]
    struct Told {
        lines: Mutex<Vec<String>>,
        answers: Vec<(&'static str, Option<&'static str>)>,
    }

    impl Told {
        fn answering(answers: &[(&'static str, Option<&'static str>)]) -> Told {
            Told {
                answers: answers.to_vec(),
                ..Told::default()
            }
        }

        fn lines(&self) -> Vec<String> {
            self.lines.lock().unwrap().clone()
        }
    }

    impl Control for Told {
        async fn ask(&self, line: &str) -> Result<String, ControlError> {
            self.lines.lock().unwrap().push(line.to_owned());
            let answer = (self.answers.iter()).find(|(start, _)| line.starts_with(*start));
            match answer.map_or(Some("ok"), |(_, answer)| *answer) {
                None => Err(ControlError::Unreachable(io::ErrorKind::BrokenPipe.into())),
                Some(answer) => match answer.strip_prefix("error: ") {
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

    /// Ana, an owner, with a phone; bo, given the drive, with a phone and a
    /// ticket; and cy, who is gone.
    fn home() -> Home {
        let resident = |owner: bool, given: &[&str]| Resident {
            minor: !owner,
            owner,
            given: given.iter().map(|s| s.to_string()).collect(),
        };
        let phone = |person: &str| Device {
            person: person.into(),
            role: Role::App,
        };
        Home {
            persons: BTreeMap::from([
                ("ana".into(), resident(true, &[])),
                ("bo".into(), resident(false, &["drive"])),
            ]),
            removed: ["cy".to_owned()].into(),
            devices: BTreeMap::from([("a1".into(), phone("ana")), ("b1".into(), phone("bo"))]),
            tickets: ["t1".to_owned()].into(),
        }
    }

    async fn bring(at: &mut AtGateway, told: &Told, home: &Home) -> Result<Vec<String>, String> {
        at.bring(told, 7, home, &services(), &Forgets::default())
            .await
            .map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn devices_are_narrowed_before_the_household_is_said() {
        let mut at = AtGateway::default();
        at.take(&home());
        let mut after = home();
        after.persons.get_mut("bo").unwrap().given.clear();
        after.devices.remove("a1");
        after.tickets.clear();
        at.take(&after);
        let told = Told::default();
        assert_eq!(bring(&mut at, &told, &after).await, Ok(vec![]));
        assert_eq!(
            told.lines(),
            [
                "withdraw t1",
                "unpair a1",
                "scope b1 --nothing",
                "household set 7 ana=owner bo=minor cy=removed",
            ]
        );
        assert_eq!(at.number(), 7);
        // Said again, it lets go of nothing twice.
        let told = Told::default();
        bring(&mut at, &told, &after).await.unwrap();
        assert_eq!(told.lines().len(), 2);
    }

    #[tokio::test]
    async fn a_device_gets_what_its_person_has() {
        let mut at = AtGateway::default();
        at.take(&home());
        let told = Told::default();
        bring(&mut at, &told, &home()).await.unwrap();
        let method = access::DRIVE[0].name;
        assert_eq!(told.lines()[1], format!("scope b1 --app dot/{method}"));
        // Kept from the drive until it has forgotten them.
        let mut forgets = Forgets::default();
        let running = ["drive".to_owned()].into();
        let bo = |given: &[&str]| {
            let given = given.iter().map(|s| s.to_string()).collect();
            let holder = Holder {
                given,
                ..Holder::default()
            };
            BTreeMap::from([("bo".to_owned(), holder)])
        };
        for (number, given) in [(1, &["drive"][..]), (2, &[]), (3, &["drive"])] {
            forgets.take(number, &bo(given), &running).unwrap();
        }
        let told = Told::default();
        at.bring(&told, 8, &home(), &services(), &forgets)
            .await
            .unwrap();
        assert_eq!(told.lines()[1], "scope b1 --nothing");
    }

    /// What was not answered is said again; what was, is not.
    #[tokio::test]
    async fn what_the_gateway_did_not_answer_is_still_to_do() {
        let mut at = AtGateway::default();
        at.take(&home());
        at.take(&Home::default());
        for stop in ["unpair b1", "household"] {
            let told = Told::answering(&[(stop, None)]);
            bring(&mut at, &told, &Home::default()).await.unwrap_err();
            assert!(told.lines().last().unwrap().starts_with(stop));
            assert_eq!(at.number(), 0);
        }
        let told = Told::default();
        bring(&mut at, &told, &Home::default()).await.unwrap();
        assert_eq!(told.lines(), ["household set 7"]);
    }

    #[tokio::test]
    async fn what_is_gone_already_stops_nothing() {
        let mut at = AtGateway::default();
        at.take(&home());
        let mut after = home();
        after.devices.remove("a1");
        after.tickets.clear();
        at.take(&after);
        let told = Told::answering(&[
            (
                "withdraw",
                Some("error: no ticket named t1 can still be redeemed"),
            ),
            ("ticket", Some("gone")),
            (
                "unpair",
                Some("error: no phone or back end is paired with the key a1"),
            ),
            ("scope", Some("error: no phone is paired with the key b1")),
        ]);
        assert_eq!(bring(&mut at, &told, &after).await, Ok(vec!["b1".into()]));
        // Any other refusal does.
        let told = Told::answering(&[("scope", Some("error: the disk is full"))]);
        bring(&mut at, &told, &after).await.unwrap_err();
        assert!(!told.lines().iter().any(|l| l.starts_with("household")));
    }

    /// A ticket withdrawn too late paired a device the household does not
    /// hold: it is unpaired. One the household holds stays.
    #[tokio::test]
    async fn a_ticket_redeemed_before_it_was_withdrawn_leaves_no_device() {
        let spent = "error: no ticket named t1 can still be redeemed";
        for (key, unpaired) in [("redeemed x9", true), ("redeemed a1", false)] {
            let mut at = AtGateway::default();
            at.take(&home());
            let mut after = home();
            after.tickets.clear();
            at.take(&after);
            let told = Told::answering(&[("withdraw", Some(spent)), ("ticket", Some(key))]);
            bring(&mut at, &told, &after).await.unwrap();
            assert_eq!(told.lines().contains(&"unpair x9".into()), unpaired);
            assert!(!told.lines().contains(&"unpair a1".into()));
        }
        let mut at = AtGateway::default();
        at.take(&home());
        at.take(&Home::default());
        let told = Told::answering(&[("withdraw", Some(spent)), ("ticket", Some("redeeming"))]);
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
}
