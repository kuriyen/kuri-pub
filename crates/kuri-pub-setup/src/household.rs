//! The household, as the changes in kuri-dot's log say it.
//!
//! kuri-dot keeps the log and every rule of the household: that an owner is
//! an adult, that a name is never given twice, that one owner stays. Setup is
//! the only one that writes the log, and folds the same changes to know whom
//! the gateway is to serve. [`Home::take`] repeats none of those rules. It
//! refuses what does not follow from the changes before it, or what could
//! not be said to the gateway: either says that this is not the log setup
//! takes it for.
//!
//! [`Change`] is kuri-dot's, entry for entry, but for one thing asked of it:
//! the role `agent`, and the agent's name on the ticket that pairs one. A
//! change it writes and this does not know stops setup, so each of its kinds
//! is here, those that change nothing for the gateway as well.
//!
//! **An agent** is of one of two kinds. One the household has ([`Agent`]) is a
//! dot, as a person is: it is one adult's, has a name no one else ever had,
//! and talks in chat as itself. Any other name on an agent's ticket is a
//! program that only acts for the person: the assistant's, say, which is
//! called the same whoever it acts for.
//!
//! See `docs/setup.md`, "The household".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kuri_link::{PeerId, Person, Scope};
use kuri_pub::setup;
use serde::{Deserialize, Deserializer, Serialize};

use crate::catalog::{IN_TURN, PUB};
use crate::forgets::Forgets;
use crate::grants::{self, Holder, Services};

/// What a device is paired as. It never changes: a device paired as one is
/// removed, and paired again to be another.
///
/// It is in the log and in the gateway's words, and has no other but these: a
/// device is given what its role may use, so one whose role this setup does
/// not know is not let in as something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The native app on a person's phone or computer.
    App,
    /// The setup page, for its person.
    Setup,
    /// The app's web page, for its person.
    Page,
    /// The preview page.
    Preview,
    /// A program that acts for a person, and is no device of theirs.
    Agent,
}

impl Role {
    /// The role as the log and the gateway say it.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::App => "app",
            Role::Setup => "setup",
            Role::Page => "page",
            Role::Preview => "preview",
            Role::Agent => "agent",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// As an owner is told it.
impl From<Role> for setup::Role {
    fn from(role: Role) -> setup::Role {
        match role {
            Role::App => setup::Role::App,
            Role::Setup => setup::Role::Setup,
            Role::Page => setup::Role::Page,
            Role::Preview => setup::Role::Preview,
            Role::Agent => setup::Role::Agent,
        }
    }
}

/// As an owner asks for it.
impl TryFrom<setup::Role> for Role {
    type Error = Unfit;

    fn try_from(role: setup::Role) -> Result<Role, Unfit> {
        Ok(match role {
            setup::Role::App => Role::App,
            setup::Role::Setup => Role::Setup,
            setup::Role::Page => Role::Page,
            setup::Role::Preview => Role::Preview,
            setup::Role::Agent => Role::Agent,
            setup::Role::Other => {
                return unfit("a device is app, setup, page, preview or agent");
            }
        })
    }
}

/// One change to the household, as its log keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// A person is added.
    AddPerson {
        /// Their name.
        person: String,
        /// Whether they are under age.
        minor: bool,
        /// Whether they are an owner.
        owner: bool,
    },
    /// A person is removed, with their agents, their devices, their tickets
    /// and what they were given. The names stay used.
    RemovePerson {
        /// Their name.
        person: String,
    },
    /// A person is said to be under age, or not. No agent is for a minor, so
    /// the programs that act for whoever is made one are unpaired.
    SetMinor {
        /// Their name.
        person: String,
        /// Whether they are.
        minor: bool,
    },
    /// A person is made an owner, or stops being one.
    SetOwner {
        /// Their name.
        person: String,
        /// Whether they are.
        owner: bool,
    },
    /// What a person or an agent is called, or that it is nothing but their
    /// name.
    SetDisplay {
        /// The person's name, or the agent's.
        name: String,
        /// What they are called, for people to read.
        #[serde(deserialize_with = "said")]
        display: Option<String>,
    },
    /// Which account outside the home is a person's, or that none is. Setup
    /// writes none of these. kuri-dot says what an account is for.
    SetAccount {
        /// Their name.
        person: String,
        /// The account, by the id its own service has for it.
        #[serde(deserialize_with = "said")]
        account: Option<String>,
    },
    /// An agent of a person's is added.
    AddAgent {
        /// Its name.
        agent: String,
        /// Whose it is.
        #[serde(rename = "for")]
        person: String,
    },
    /// An agent is removed, with the programs paired as it. Its name stays
    /// used.
    RemoveAgent {
        /// Its name.
        agent: String,
    },
    /// Whether a minor may have programs act for them. None may now, whatever a
    /// log from before says: it changes nothing, and no one writes another.
    SetAgents {
        /// Their name.
        person: String,
        /// Whether they might.
        allowed: bool,
    },
    /// The gateway issued a ticket that pairs one device.
    IssueTicket {
        /// The ticket's name, which pairs nothing.
        ticket: String,
        /// Whom it pairs the device for.
        person: String,
        /// What it pairs the device as.
        role: Role,
        /// The agent's name, on an agent's ticket and no other.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// Until when it can be redeemed, in seconds since 1970. The gateway
        /// judges it; this is for people.
        expires: u64,
    },
    /// A ticket not yet redeemed is withdrawn.
    WithdrawTicket {
        /// The ticket's name.
        ticket: String,
    },
    /// A device redeemed a ticket, and is what the ticket says.
    PairDevice {
        /// The device's key.
        device: String,
        /// The ticket's name.
        ticket: String,
    },
    /// A device is unpaired.
    RemoveDevice {
        /// The device's key.
        device: String,
    },
    /// The home runs a service.
    AddService {
        /// The service's name.
        service: String,
    },
    /// The home stops running a service, and no one keeps it.
    RemoveService {
        /// The service's name.
        service: String,
    },
    /// A person is given a service by name.
    Grant {
        /// Their name.
        person: String,
        /// The service's name.
        service: String,
    },
    /// A service given by name is taken back.
    Revoke {
        /// Their name.
        person: String,
        /// The service's name.
        service: String,
    },
}

/// Reads what may be nothing and may not be left out: a change that forgot it
/// would take away what is there.
fn said<'de, D: Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(from)
}

/// The household as the log says it up to some number.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Home {
    /// Who lives in the home, by name.
    pub persons: BTreeMap<String, Resident>,
    /// The names of persons removed.
    pub removed: BTreeSet<String>,
    /// Their agents, by name.
    pub agents: BTreeMap<String, Agent>,
    /// The names of agents removed.
    pub removed_agents: BTreeSet<String>,
    /// The paired devices, by key.
    pub devices: BTreeMap<String, Device>,
    /// The tickets not yet redeemed or withdrawn, by name.
    pub tickets: BTreeMap<String, Ticket>,
    /// The services the home runs, by name.
    pub services: BTreeSet<String>,
    /// Those it ran and runs no longer.
    pub removed_services: BTreeSet<String>,
}

/// A person in the household.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resident {
    /// Whether they are under age.
    pub minor: bool,
    /// Whether they are an owner.
    pub owner: bool,
    /// The services given to them by name.
    pub given: BTreeSet<String>,
    /// What they are called, if it is not their name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// Their account outside the home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// An agent in the household.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Whose it is.
    pub person: String,
    /// What it is called, if it is not its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// A paired device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    /// Whose it is, or whom an agent acts for.
    pub person: String,
    /// What it is paired as.
    pub role: Role,
    /// The agent's name, for one, and for nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// A ticket issued, and not yet redeemed or withdrawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// What it makes the device that redeems it.
    pub pairs: Device,
    /// Until when it can be redeemed, in seconds since 1970.
    pub expires: u64,
}

/// A change that does not follow from those before it, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfit(String);

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unfit {}

fn unfit<T>(why: impl Into<String>) -> Result<T, Unfit> {
    Err(Unfit(why.into()))
}

/// Refuses a name that is not one as Kuri Link and kuri-dot take it, or that
/// begins with a hyphen, which they let one do. Names are words of the
/// gateway's commands, where such a one could be read as an option.
fn name(text: &str) -> Result<(), Unfit> {
    match Person::new(text) {
        Ok(_) if !text.starts_with('-') => Ok(()),
        _ => unfit(format!(
            "{text:?} is not a name: 1 to 64 of a-z, 0-9 and -, the first no -"
        )),
    }
}

/// Refuses a key that is not one as the gateway writes it.
fn key(text: &str) -> Result<(), Unfit> {
    match text.parse::<PeerId>() {
        Ok(key) if key.to_string() == text => Ok(()),
        _ => unfit(format!("{text:?} is not a device's key")),
    }
}

/// Refuses what cannot be a ticket's name.
fn ticket_name(text: &str) -> Result<(), Unfit> {
    let fits = !text.is_empty() && !text.starts_with('-') && text.bytes().all(in_a_ticket);
    match fits {
        true => Ok(()),
        false => unfit(format!("{text:?} is not a ticket's name")),
    }
}

impl Change {
    /// Refuses a change that calls someone or something what they cannot be
    /// called, whatever the household is. Setup asks before it writes one:
    /// what the log has and setup does not take in stops it for good.
    pub fn names(&self) -> Result<(), Unfit> {
        match self {
            Change::AddPerson { person, .. }
            | Change::RemovePerson { person }
            | Change::SetMinor { person, .. }
            | Change::SetOwner { person, .. }
            | Change::SetAccount { person, .. }
            | Change::SetAgents { person, .. } => name(person),
            Change::SetDisplay { name: whose, .. } => name(whose),
            Change::AddAgent { agent, person } => {
                name(agent)?;
                name(person)
            }
            Change::RemoveAgent { agent } => name(agent),
            Change::IssueTicket {
                ticket,
                person,
                agent,
                ..
            } => {
                ticket_name(ticket)?;
                name(person)?;
                agent.as_deref().map_or(Ok(()), name)
            }
            Change::WithdrawTicket { ticket } => ticket_name(ticket),
            Change::PairDevice { device, ticket } => {
                key(device)?;
                ticket_name(ticket)
            }
            Change::RemoveDevice { device } => key(device),
            Change::AddService { service } | Change::RemoveService { service } => name(service),
            Change::Grant { person, service } | Change::Revoke { person, service } => {
                name(person)?;
                name(service)
            }
        }
    }
}

impl Home {
    /// The household after `change`. Refused, it is left as it was.
    pub fn take(&mut self, change: &Change) -> Result<(), Unfit> {
        change.names()?;
        match change {
            Change::AddPerson {
                person,
                minor,
                owner,
            } => {
                self.unused(person)?;
                let resident = Resident {
                    minor: *minor,
                    owner: *owner,
                    ..Resident::default()
                };
                self.persons.insert(person.clone(), resident);
            }
            Change::RemovePerson { person } => {
                self.resident(person)?;
                self.persons.remove(person);
                self.removed.insert(person.clone());
                let theirs = self
                    .agents
                    .extract_if(.., |_, agent| agent.person == *person);
                self.removed_agents.extend(theirs.map(|(name, _)| name));
                self.drop_devices(|device| device.person == *person);
            }
            Change::SetMinor { person, minor } => {
                self.resident(person)?.minor = *minor;
                if *minor {
                    self.drop_programs_of(person);
                }
            }
            Change::SetOwner { person, owner } => self.resident(person)?.owner = *owner,
            Change::SetDisplay { name, display } => {
                let called = match self.agents.get_mut(name) {
                    Some(agent) => &mut agent.display,
                    None => &mut self.resident(name)?.display,
                };
                called.clone_from(display);
            }
            Change::SetAccount { person, account } => {
                self.resident(person)?.account.clone_from(account);
            }
            Change::AddAgent { agent, person } => {
                self.unused(agent)?;
                self.resident(person)?;
                let new = Agent {
                    person: person.clone(),
                    display: None,
                };
                self.agents.insert(agent.clone(), new);
            }
            Change::RemoveAgent { agent } => {
                if self.agents.remove(agent).is_none() {
                    return unfit(format!("no agent {agent} in the household"));
                }
                self.removed_agents.insert(agent.clone());
                self.drop_devices(|device| device.agent.as_ref() == Some(agent));
            }
            Change::SetAgents { person, .. } => {
                self.resident(person)?;
            }
            Change::IssueTicket {
                ticket,
                person,
                role,
                agent,
                expires,
            } => {
                self.resident(person)?;
                if self.tickets.contains_key(ticket) {
                    return unfit(format!("the ticket {ticket} was issued already"));
                }
                if agent.is_none() && *role == Role::Agent {
                    return unfit("an agent has no name");
                }
                if agent.is_some() && *role != Role::Agent {
                    return unfit(format!("a device paired as {role} names an agent"));
                }
                let pairs = Device {
                    person: person.clone(),
                    role: *role,
                    agent: agent.clone(),
                };
                let expires = *expires;
                self.tickets
                    .insert(ticket.clone(), Ticket { pairs, expires });
            }
            Change::WithdrawTicket { ticket } => {
                if self.tickets.remove(ticket).is_none() {
                    return unfit(format!("no ticket {ticket} waits to be redeemed"));
                }
            }
            Change::PairDevice { device, ticket } => {
                if self.devices.contains_key(device) {
                    return unfit(format!("the device {device} is paired already"));
                }
                let Some(ticket) = self.tickets.remove(ticket) else {
                    return unfit(format!("no ticket {ticket} waits to be redeemed"));
                };
                self.devices.insert(device.clone(), ticket.pairs);
            }
            Change::RemoveDevice { device } => {
                if self.devices.remove(device).is_none() {
                    return unfit(format!("no device {device} is paired"));
                }
            }
            Change::AddService { service } => {
                if !self.services.insert(service.clone()) {
                    return unfit(format!("the home runs {service} already"));
                }
                self.removed_services.remove(service);
            }
            Change::RemoveService { service } => {
                if !self.services.remove(service) {
                    return unfit(format!("the home runs no {service}"));
                }
                self.removed_services.insert(service.clone());
                for resident in self.persons.values_mut() {
                    resident.given.remove(service);
                }
            }
            Change::Grant { person, service } => {
                if !self.services.contains(service) {
                    return unfit(format!("the home runs no {service}"));
                }
                if !self.resident(person)?.given.insert(service.clone()) {
                    return unfit(format!("{person} was given {service} already"));
                }
            }
            Change::Revoke { person, service } => {
                if !self.resident(person)?.given.remove(service) {
                    return unfit(format!("{person} was not given {service}"));
                }
            }
        }
        Ok(())
    }

    /// Removes the devices that `which` picks, and the tickets that would make
    /// one. The gateway lets go of them as it is brought to this household.
    fn drop_devices(&mut self, which: impl Fn(&Device) -> bool) {
        self.devices.retain(|_, device| !which(device));
        self.tickets.retain(|_, ticket| !which(&ticket.pairs));
    }

    /// Removes the programs that act for `person`, who is to have none.
    fn drop_programs_of(&mut self, person: &str) {
        self.drop_devices(|device| device.person == person && device.agent.is_some());
    }

    /// Whether `name` was ever given to a person or an agent, one removed
    /// since included.
    pub fn used(&self, name: &str) -> bool {
        self.persons.contains_key(name)
            || self.removed.contains(name)
            || self.agents.contains_key(name)
            || self.removed_agents.contains(name)
    }

    fn unused(&self, name: &str) -> Result<(), Unfit> {
        match self.used(name) {
            true => unfit(format!("{name} was in the household already")),
            false => Ok(()),
        }
    }

    fn resident(&mut self, person: &str) -> Result<&mut Resident, Unfit> {
        match self.persons.get_mut(person) {
            Some(resident) => Ok(resident),
            None => unfit(format!("no {person} in the household")),
        }
    }

    /// What `person` has of the services, with what `forgets` still keeps
    /// them from; `None` for someone the household does not hold.
    pub fn holder(&self, person: &str, forgets: &Forgets) -> Option<Holder> {
        let resident = self.persons.get(person)?;
        let mut withheld = forgets.withheld(person);
        // The builder and the previewer are asked to forget whoever has yet to
        // be forgotten by the depot, whatever they were given of the two.
        // Used by them meanwhile, either would know them again.
        if withheld.contains(PUB) && self.services.contains(PUB) {
            withheld.extend(IN_TURN.map(str::to_owned));
        }
        Some(Holder {
            owner: resident.owner,
            given: resident.given.clone(),
            withheld,
        })
    }

    /// Whether `person` is under age. Someone the household does not hold is
    /// not said to be.
    pub fn is_minor(&self, person: &str) -> bool {
        self.persons.get(person).is_some_and(|p| p.minor)
    }

    /// The changes that take from every minor the programs paired for them, or
    /// about to be: only a log from when a minor could be let have one
    /// ([`Change::SetAgents`]) leaves any.
    pub fn without_minors_programs(&self) -> Vec<Change> {
        let is = |device: &Device| device.role == Role::Agent && self.is_minor(&device.person);
        let tickets = self.tickets.iter().filter(|(_, ticket)| is(&ticket.pairs));
        let tickets = tickets.map(|(name, _)| Change::WithdrawTicket {
            ticket: name.clone(),
        });
        let devices = self.devices.iter().filter(|(_, device)| is(device));
        let devices = devices.map(|(key, _)| Change::RemoveDevice {
            device: key.clone(),
        });
        tickets.chain(devices).collect()
    }

    /// What `device` may use of `services`, for whom it is and with what
    /// `forgets` still keeps them from.
    pub fn allows(&self, device: &Device, forgets: &Forgets, services: &Services) -> Scope {
        // Whatever kuri-dot has let the log say.
        if device.role == Role::Agent && self.is_minor(&device.person) {
            return Scope::none();
        }
        let holder = self.holder(&device.person, forgets);
        let dot = device.agent.as_ref().and_then(|name| self.agents.get(name));
        match dot {
            Some(dot) if dot.person == device.person => grants::dot(holder.as_ref(), services),
            _ => grants::device(device.role, holder.as_ref(), services),
        }
    }

    /// Everyone in the household and what they were given, as
    /// [`Forgets::take`] asks for it.
    pub fn holders(&self) -> BTreeMap<String, Holder> {
        let nothing = Forgets::default();
        self.persons
            .keys()
            .filter_map(|person| Some((person.clone(), self.holder(person, &nothing)?)))
            .collect()
    }
}

/// Whether `byte` can be in a ticket's name.
fn in_a_ticket(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

#[cfg(test)]
mod tests {
    use kuri_link::NodeKey;

    use super::*;
    use crate::catalog::Catalog;

    fn s(text: &str) -> String {
        text.to_owned()
    }

    fn key(seed: u8) -> String {
        NodeKey::from_bytes(&[seed; 32]).public().to_string()
    }

    fn issue(ticket: &str, person: &str, role: Role) -> Change {
        Change::IssueTicket {
            ticket: s(ticket),
            person: s(person),
            role,
            agent: None,
            expires: 600,
        }
    }

    fn after(changes: &[Change]) -> Home {
        let mut home = Home::default();
        for change in changes {
            home.take(change).unwrap();
        }
        home
    }

    /// Ana, an owner with a phone; bo, a minor with a page, a ticket, and the
    /// drive.
    fn home() -> Home {
        after(&[
            Change::AddPerson {
                person: s("ana"),
                minor: false,
                owner: true,
            },
            Change::AddPerson {
                person: s("bo"),
                minor: true,
                owner: false,
            },
            Change::AddService {
                service: s("drive"),
            },
            Change::Grant {
                person: s("bo"),
                service: s("drive"),
            },
            issue("t1", "ana", Role::App),
            Change::PairDevice {
                device: key(1),
                ticket: s("t1"),
            },
            issue("t2", "bo", Role::Page),
            Change::PairDevice {
                device: key(2),
                ticket: s("t2"),
            },
            issue("t3", "bo", Role::App),
        ])
    }

    #[test]
    fn a_device_is_what_its_ticket_says() {
        let home = home();
        assert_eq!(home.devices[&key(1)].role, Role::App);
        let page = &home.devices[&key(2)];
        assert_eq!((page.person.as_str(), page.role), ("bo", Role::Page));
        assert_eq!(home.tickets.keys().collect::<Vec<_>>(), ["t3"]);
    }

    #[test]
    fn a_person_leaves_with_all_that_was_theirs() {
        let mut home = home();
        home.take(&Change::RemovePerson { person: s("bo") })
            .unwrap();
        assert!(!home.persons.contains_key("bo") && home.removed.contains("bo"));
        assert_eq!(home.devices.keys().collect::<Vec<_>>(), [&key(1)]);
        assert!(home.tickets.is_empty());
    }

    #[test]
    fn a_service_the_home_stops_running_is_no_ones() {
        let mut home = home();
        home.take(&Change::RemoveService {
            service: s("drive"),
        })
        .unwrap();
        assert!(home.services.is_empty() && home.persons["bo"].given.is_empty());
        assert_eq!(home.removed_services, [s("drive")].into());
        let service = s("drive");
        home.take(&Change::AddService { service }).unwrap();
        assert!(home.removed_services.is_empty());
    }

    #[test]
    fn a_person_is_changed_in_place() {
        let mut home = home();
        for change in [
            Change::SetMinor {
                person: s("bo"),
                minor: false,
            },
            Change::SetOwner {
                person: s("bo"),
                owner: true,
            },
            Change::Revoke {
                person: s("bo"),
                service: s("drive"),
            },
            Change::RemoveDevice { device: key(2) },
            Change::WithdrawTicket { ticket: s("t3") },
        ] {
            home.take(&change).unwrap();
        }
        let bo = &home.persons["bo"];
        assert!(!bo.minor && bo.owner && bo.given.is_empty());
        assert!(!home.devices.contains_key(&key(2)) && home.tickets.is_empty());
    }

    /// What does not follow from the log so far is not guessed at, and
    /// nothing of it is kept.
    #[test]
    fn a_change_that_does_not_follow_is_refused_whole() {
        let mut gone = home();
        gone.take(&Change::RemovePerson { person: s("bo") })
            .unwrap();
        let bo_again = Change::AddPerson {
            person: s("bo"),
            minor: true,
            owner: false,
        };
        assert!(gone.take(&bo_again).is_err(), "a name is never given again");

        let (cy, music) = (s("cy"), s("music"));
        for change in [
            bo_again,
            Change::RemovePerson { person: cy.clone() },
            Change::SetMinor {
                person: cy.clone(),
                minor: true,
            },
            Change::SetOwner {
                person: cy.clone(),
                owner: false,
            },
            issue("t4", "cy", Role::App),
            issue("t3", "bo", Role::App),
            issue("t4", "bo", Role::Agent),
            Change::WithdrawTicket { ticket: s("t1") },
            Change::PairDevice {
                device: key(3),
                ticket: s("t1"),
            },
            Change::PairDevice {
                device: key(1),
                ticket: s("t3"),
            },
            Change::RemoveDevice { device: key(3) },
            Change::AddService {
                service: s("drive"),
            },
            Change::RemoveService {
                service: music.clone(),
            },
            Change::Grant {
                person: s("bo"),
                service: s("drive"),
            },
            Change::Grant {
                person: s("bo"),
                service: music.clone(),
            },
            Change::Grant {
                person: cy.clone(),
                service: s("drive"),
            },
            Change::Revoke {
                person: s("ana"),
                service: s("drive"),
            },
        ] {
            let mut home = home();
            home.take(&change).expect_err(&format!("{change:?}"));
            assert_eq!(home, self::home(), "{change:?}");
        }
    }

    /// Each of these would be more than one word, or another word than the
    /// one meant, in a line said to the gateway.
    #[test]
    fn what_cannot_be_said_to_the_gateway_is_refused() {
        let upper = key(3).to_uppercase();
        for change in [
            Change::AddPerson {
                person: s("cy=owner di"),
                minor: true,
                owner: false,
            },
            Change::AddPerson {
                person: s("--all-apps"),
                minor: true,
                owner: false,
            },
            Change::AddService { service: s("a b") },
            Change::AddService { service: s("-a") },
            issue("t4 --all-apps", "bo", Role::App),
            issue("-t4", "bo", Role::App),
            issue("", "bo", Role::App),
            Change::PairDevice {
                device: s("k --all-apps"),
                ticket: s("t3"),
            },
            Change::PairDevice {
                device: upper,
                ticket: s("t3"),
            },
            Change::IssueTicket {
                ticket: s("t4"),
                person: s("bo"),
                role: Role::Agent,
                agent: Some(s("helper --owner")),
                expires: 600,
            },
            Change::IssueTicket {
                ticket: s("t4"),
                person: s("bo"),
                role: Role::App,
                agent: Some(s("helper")),
                expires: 600,
            },
        ] {
            let mut home = home();
            home.take(&change).expect_err(&format!("{change:?}"));
            assert_eq!(home, self::home(), "{change:?}");
        }
    }

    /// What kuri-dot may write, one of each kind, as it is in the log; the
    /// first three as kuri-dot's own tests have them. One that did not read
    /// would stop setup for good.
    #[test]
    fn every_change_kuri_dot_keeps_is_read() {
        let device = key(3);
        let changes = [
            r#"{"change":"add_agent","agent":"helper","for":"ana"}"#.to_owned(),
            r#"{"change":"add_person","person":"bo","minor":true,"owner":false}"#.into(),
            r#"{"change":"set_account","person":"bo","account":null}"#.into(),
            r#"{"change":"set_account","person":"bo","account":"1234:5678"}"#.into(),
            r#"{"change":"set_display","name":"helper","display":"Den lille hjælper"}"#.into(),
            r#"{"change":"set_display","name":"bo","display":null}"#.into(),
            r#"{"change":"set_agents","person":"bo","allowed":true}"#.into(),
            r#"{"change":"remove_agent","agent":"helper"}"#.into(),
            r#"{"change":"set_minor","person":"bo","minor":false}"#.into(),
            r#"{"change":"set_owner","person":"bo","owner":true}"#.into(),
            r#"{"change":"issue_ticket","ticket":"T1","person":"bo","role":"app","expires":600}"#
                .into(),
            r#"{"change":"withdraw_ticket","ticket":"T1"}"#.into(),
            format!(r#"{{"change":"pair_device","device":"{device}","ticket":"T1"}}"#),
            format!(r#"{{"change":"remove_device","device":"{device}"}}"#),
            r#"{"change":"add_service","service":"drive"}"#.into(),
            r#"{"change":"grant","person":"bo","service":"drive"}"#.into(),
            r#"{"change":"revoke","person":"bo","service":"drive"}"#.into(),
            r#"{"change":"remove_service","service":"drive"}"#.into(),
            r#"{"change":"remove_person","person":"bo"}"#.into(),
        ];
        let mut home = after(&[Change::AddPerson {
            person: s("ana"),
            minor: false,
            owner: true,
        }]);
        for text in &changes {
            let change: Change = serde_json::from_str(text).expect(text);
            let as_json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
            let again = serde_json::to_string(&change).unwrap();
            assert_eq!(as_json(&again), as_json(text), "said the same way");
            let paired_again = matches!(change, Change::PairDevice { .. });
            if paired_again {
                home.take(&issue("T1", "bo", Role::App)).unwrap();
            }
            home.take(&change).expect(text);
        }
        for refused in [
            r#"{"change":"set_account","person":"bo"}"#,
            r#"{"change":"set_display","name":"bo"}"#,
            r#"{"change":"add_person","person":"bo","owner":false}"#,
            r#"{"change":"add_person","person":"bo","minor":true,"owner":false,"x":1}"#,
            r#"{"change":"add_agent","agent":"helper","person":"ana"}"#,
        ] {
            assert!(
                serde_json::from_str::<Change>(refused).is_err(),
                "{refused}"
            );
        }
        for not_a_name in [
            r#"{"change":"add_person","person":"Bo","minor":true,"owner":false}"#,
            r#"{"change":"add_agent","agent":"-a","for":"ana"}"#,
            r#"{"change":"set_display","name":"a b","display":null}"#,
            r#"{"change":"pair_device","device":"nope","ticket":"T1"}"#,
        ] {
            let change: Change = serde_json::from_str(not_a_name).unwrap();
            assert!(change.names().is_err(), "{not_a_name}");
        }
    }

    fn add_agent(agent: &str, person: &str) -> Change {
        Change::AddAgent {
            agent: s(agent),
            person: s(person),
        }
    }

    fn pairs(ticket: &str, person: &str, agent: &str) -> Change {
        Change::IssueTicket {
            ticket: s(ticket),
            person: s(person),
            role: Role::Agent,
            agent: Some(s(agent)),
            expires: 600,
        }
    }

    /// The home, with a program paired and another about to be, for ana as an
    /// agent of hers, and for each as one that only acts for them. Bo, a minor,
    /// was let have one: such a log is from before no one could be.
    fn home_with_programs() -> Home {
        let mut home = home();
        for change in [set_agents(true), add_agent("helper", "ana")] {
            home.take(&change).unwrap();
        }
        for (seed, person, agent) in [
            (3, "ana", "helper"),
            (4, "ana", "tinker"),
            (5, "bo", "tinker"),
        ] {
            home.take(&pairs("T", person, agent)).unwrap();
            let pair = Change::PairDevice {
                device: key(seed),
                ticket: s("T"),
            };
            home.take(&pair).unwrap();
            home.take(&pairs(&format!("T{seed}"), person, agent))
                .unwrap();
        }
        home
    }

    fn set_agents(allowed: bool) -> Change {
        let person = s("bo");
        Change::SetAgents { person, allowed }
    }

    fn set_minor(minor: bool) -> Change {
        let person = s("bo");
        Change::SetMinor { person, minor }
    }

    /// An agent that is removed, and someone made a minor, leave no program
    /// behind that is paired as it, or for them. Everyone else's stay, and so
    /// does what is no agent's.
    #[test]
    fn programs_go_with_their_agent_and_with_what_their_person_is() {
        let home = home_with_programs();
        let remove = Change::RemoveAgent { agent: s("helper") };
        for (change, seeds) in [
            (remove, &[3][..]),
            (set_minor(true), &[5]),
            (set_minor(false), &[]),
            (set_agents(true), &[]),
            (set_agents(false), &[]),
        ] {
            let mut after = home.clone();
            if change == set_minor(true) {
                after.persons.get_mut("bo").unwrap().minor = false;
            }
            let (mut devices, mut tickets) = (home.devices.clone(), home.tickets.clone());
            for seed in seeds {
                devices.remove(&key(*seed)).unwrap();
                tickets.remove(&format!("T{seed}")).unwrap();
            }
            after.take(&change).unwrap();
            assert_eq!((&after.devices, &after.tickets), (&devices, &tickets));
        }
    }

    /// Two called the same could be taken for each other, in chat and at the
    /// gateway, so a name is one person's or one agent's while they are here.
    #[test]
    fn no_person_is_called_as_an_agent_nor_the_other_way() {
        let mut home = home();
        home.take(&add_agent("helper", "ana")).unwrap();
        let person = |name| Change::AddPerson {
            person: s(name),
            minor: false,
            owner: false,
        };
        let before = home.clone();
        for change in [
            person("helper"),
            person("bo"),
            add_agent("bo", "ana"),
            add_agent("helper", "ana"),
        ] {
            assert!(home.take(&change).is_err(), "{change:?}");
            assert_eq!(home, before, "{change:?}");
        }
    }

    /// An agent goes with its person, and no one is ever called as it was.
    #[test]
    fn an_agent_goes_with_its_person_and_its_name_stays_used() {
        let mut home = home();
        for change in [add_agent("helper", "ana"), add_agent("other", "bo")] {
            home.take(&change).unwrap();
        }
        let display = Some(s("Bo's own"));
        let called = Change::SetDisplay {
            name: s("other"),
            display: display.clone(),
        };
        home.take(&called).unwrap();
        assert_eq!(home.agents["other"].display, display);
        home.take(&Change::RemovePerson { person: s("bo") })
            .unwrap();
        assert_eq!(home.agents.keys().collect::<Vec<_>>(), ["helper"]);
        home.take(&Change::RemoveAgent { agent: s("helper") })
            .unwrap();
        assert!(home.agents.is_empty());
        let again = Change::AddPerson {
            person: s("helper"),
            minor: true,
            owner: false,
        };
        for change in [
            again,
            add_agent("helper", "ana"),
            add_agent("other", "ana"),
            add_agent("bo", "ana"),
            Change::RemoveAgent { agent: s("helper") },
            called,
        ] {
            assert!(home.take(&change).is_err(), "{change:?}");
        }
        assert!(home.used("helper") && home.used("other") && !home.used("cy"));
    }

    /// A program that a log from before let a minor have may use nothing, and
    /// is to go, paired or not yet. It is an adult's again once they are one.
    #[test]
    fn no_program_acts_for_a_minor_whatever_the_log_says() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let mut home = home_with_programs();
        let service = s("builder");
        home.take(&Change::AddService {
            service: service.clone(),
        })
        .unwrap();
        let person = s("bo");
        home.take(&Change::Grant { person, service }).unwrap();
        let makes = |home: &Home, seed| {
            let serving = catalog.serving(&home.services);
            let scope = home.allows(&home.devices[&key(seed)], &Forgets::default(), &serving);
            scope.allows("pub-build:app:page", "make")
        };
        assert!(home.is_minor("bo") && !home.is_minor("ana") && !home.is_minor("cy"));
        assert!(makes(&home, 4) && !makes(&home, 5));
        let mut adult = home.clone();
        adult.take(&set_minor(false)).unwrap();
        assert!(makes(&adult, 5) && adult.without_minors_programs().is_empty());

        let (device, ticket) = (key(5), s("T5"));
        let gone = [
            Change::WithdrawTicket { ticket },
            Change::RemoveDevice { device },
        ];
        assert_eq!(home.without_minors_programs(), gone);
        for change in &gone {
            home.take(change).unwrap();
        }
        assert!(home.without_minors_programs().is_empty());
        // Their page and what they were to pair next is no program.
        assert!(home.devices.contains_key(&key(2)) && home.tickets.contains_key("t3"));
    }

    /// Only an agent the household has, and only for the person whose it is,
    /// is more than a program that acts for someone.
    #[test]
    fn an_agent_of_the_household_talks_in_chat() {
        let catalog = Catalog::new(["pub-build:app:page".to_owned()]);
        let mut home = home();
        for service in ["chat", "builder"] {
            let service = s(service);
            home.take(&Change::AddService { service }).unwrap();
        }
        home.take(&add_agent("helper", "ana")).unwrap();
        let scope = |home: &Home, name: &str, person: &str| {
            let device = Device {
                person: s(person),
                role: Role::Agent,
                agent: Some(s(name)),
            };
            let serving = catalog.serving(&home.services);
            home.allows(&device, &Forgets::default(), &serving)
        };
        let makes = |scope: &Scope| scope.allows("pub-build:app:page", "make");
        let talks = |scope: &Scope| scope.allows("chat", "chat.say");
        let own = scope(&home, "helper", "ana");
        assert!(talks(&own) && makes(&own));
        assert!(!own.allows("chat", "chat.forget") && !own.allows("pub-setup", "apps"));
        assert!(!own.allows("pub-drive", "put"), "what ana may, it may not");
        let program = scope(&home, "tinker", "ana");
        assert!(!talks(&program) && makes(&program));
        assert!(scope(&home, "helper", "bo").is_none(), "it is ana's");
        // Nor does it talk for an adult who has all that ana has.
        home.take(&Change::SetMinor {
            person: s("bo"),
            minor: false,
        })
        .unwrap();
        for service in ["chat", "builder"] {
            let (person, service) = (s("bo"), s(service));
            home.take(&Change::Grant { person, service }).unwrap();
        }
        let of_bos = scope(&home, "helper", "bo");
        assert!(!talks(&of_bos) && makes(&of_bos), "it is ana's");
        // Someone who has no chat has no agent that talks there.
        home.take(&Change::SetOwner {
            person: s("ana"),
            owner: false,
        })
        .unwrap();
        assert!(!talks(&scope(&home, "helper", "ana")));
    }

    /// The log's own words, which kuri-dot refuses when they differ.
    #[test]
    fn a_change_is_written_as_the_log_keeps_it() {
        let written = serde_json::to_value(issue("t3", "bo", Role::Page)).unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "change": "issue_ticket", "ticket": "t3", "person": "bo", "role": "page",
                "expires": 600,
            })
        );
        let agent = Change::IssueTicket {
            ticket: s("t4"),
            person: s("bo"),
            role: Role::Agent,
            agent: Some(s("helper")),
            expires: 600,
        };
        let written = serde_json::to_value(&agent).unwrap();
        assert_eq!(written["role"], "agent");
        assert_eq!(written["agent"], "helper");
        // A change this setup does not know is not read as one it does.
        for unknown in [
            serde_json::json!({"change": "rename_person", "person": "bo", "to": "cy"}),
            serde_json::json!({"change": "remove_person", "person": "bo", "until": 5}),
        ] {
            assert!(serde_json::from_value::<Change>(unknown).is_err());
        }
    }
}
