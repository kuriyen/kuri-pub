//! A stand-in for the household's log: kuri-dot's rules for its methods, in
//! memory, with every household it ever said. [`Served`] is the same as a
//! service, behind the gateway.
//!
//! What becomes of the devices it works out by itself, as kuri-dot does, and
//! not by setup's own code, so that setup is held against something. It also
//! lets a minor have programs that act for them, once its log says they may
//! ([`Change::SetAgents`]), as a kuri-dot from before no one could: that none
//! has any is for setup to see to by itself.

// Each test uses a part of it.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use kuri_link::{AppError, BoxFuture, Caller, Person, Service, Value, from_value, to_value};
use kuri_pub::{Fault, access};
use kuri_pub_setup::household::{Change, Home, Role};
use kuri_pub_setup::log::{
    Entry, MOVED, Page, Pairings, PairsAs, READ, ReadArgs, STATE, State, WRITE, WriteArgs, Written,
};

/// The most entries one read is answered with: few, so that setup has to ask
/// again.
const PAGE: usize = 3;

/// The log, and the household after each of its changes.
#[derive(Debug)]
pub struct Dot {
    changes: Vec<Change>,
    homes: Vec<Home>,
    pairings: Pairings,
    /// The minors that programs may act for.
    allowed: BTreeSet<String>,
}

impl Default for Dot {
    fn default() -> Dot {
        Dot {
            changes: Vec::new(),
            homes: vec![Home::default()],
            pairings: Pairings::default(),
            allowed: BTreeSet::new(),
        }
    }
}

impl Dot {
    /// The newest number.
    pub fn newest(&self) -> u64 {
        self.changes.len() as u64
    }

    /// The change with the number `number`.
    pub fn change(&self, number: u64) -> Option<&Change> {
        self.changes
            .get(usize::try_from(number).ok()?.checked_sub(1)?)
    }

    /// The household after change `number`.
    pub fn home(&self, number: u64) -> &Home {
        &self.homes[usize::try_from(number).unwrap()]
    }

    /// `household.read`.
    pub fn read(&self, after: u64) -> Page {
        let entries = (after + 1..).zip(self.changes.iter().skip(after as usize));
        Page {
            newest: self.newest(),
            entries: entries
                .take(PAGE)
                .map(|(number, change)| Entry {
                    number,
                    change: change.clone(),
                })
                .collect(),
        }
    }

    /// `household.state`.
    pub fn state(&self) -> State {
        State {
            number: self.newest(),
            household: self.pairings.clone(),
        }
    }

    /// `household.write`.
    pub fn write(&mut self, after: u64, change: &Change) -> Result<u64, Fault> {
        if self.change(after + 1) == Some(change) {
            return Ok(after + 1);
        }
        if after != self.newest() {
            let newest = self.newest();
            return Err(fault(MOVED, &format!("the newest is {newest}")));
        }
        let home = self.homes.last().unwrap();
        refuse(home, &self.allowed, change).map_err(|(code, why)| fault(code, &why))?;
        let mut home = home.clone();
        home.take(change)
            .expect("setup takes in what the log allows");
        self.homes.push(home);
        pair(&mut self.pairings, change);
        match change {
            Change::SetAgents {
                person,
                allowed: true,
            } => drop(self.allowed.insert(person.clone())),
            Change::SetAgents { person, .. } | Change::SetMinor { person, .. } => {
                self.allowed.remove(person);
            }
            _ => {}
        }
        self.changes.push(change.clone());
        Ok(self.newest())
    }
}

/// The log, served as kuri-dot serves it: to setup alone.
#[derive(Clone, Default)]
pub struct Served(pub Arc<Mutex<Dot>>);

impl Service for Served {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if caller.service().is_none_or(|s| s.as_str() != access::SETUP) {
                return Err(AppError::Failed("not_setup: only setup may".into()));
            }
            let mut dot = self.0.lock().unwrap();
            match method.as_str() {
                READ => {
                    let ReadArgs { after } = from_value(args)?;
                    to_value(&dot.read(after))
                }
                WRITE => {
                    let WriteArgs { after, change } = from_value(args)?;
                    let number = dot.write(after, &change);
                    let number = number.map_err(|f| AppError::Failed(f.to_string()))?;
                    to_value(&Written { number })
                }
                STATE => to_value(&dot.state()),
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}

/// Makes of the devices what `change` makes of them.
fn pair(pairings: &mut Pairings, change: &Change) {
    let Pairings { devices, tickets } = pairings;
    let mut drop_all = |which: &dyn Fn(&PairsAs) -> bool| {
        devices.retain(|_, device| !which(device));
        tickets.retain(|_, ticket| !which(ticket));
    };
    match change {
        Change::RemovePerson { person } => drop_all(&|is| is.person == *person),
        Change::RemoveAgent { agent } => drop_all(&|is| is.agent.as_ref() == Some(agent)),
        Change::SetMinor {
            person,
            minor: true,
        } => drop_all(&|is| is.person == *person && is.role == "agent"),
        Change::IssueTicket {
            ticket,
            person,
            role,
            agent,
            ..
        } => {
            let pairs = PairsAs {
                person: person.clone(),
                role: role.to_string(),
                agent: agent.clone(),
            };
            tickets.insert(ticket.clone(), pairs);
        }
        Change::WithdrawTicket { ticket } => drop(tickets.remove(ticket)),
        Change::PairDevice { device, ticket } => {
            let pairs = tickets.remove(ticket).expect("it was allowed");
            devices.insert(device.clone(), pairs);
        }
        Change::RemoveDevice { device } => drop(devices.remove(device)),
        _ => {}
    }
}

/// Whether kuri-dot lets someone be called this.
fn can_be_called(text: &str) -> bool {
    let turns = |c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let odd = |c: char| c.is_control() || turns(c);
    text.trim() == text && (1..=64).contains(&text.chars().count()) && !text.contains(odd)
}

fn fault(code: &str, detail: &str) -> Fault {
    Fault::parse(&format!("{code}: {detail}"))
}

/// Why kuri-dot would refuse `change`, if it would. Of the minors in `home`,
/// programs may act for those in `may`.
fn refuse(
    home: &Home,
    may: &BTreeSet<String>,
    change: &Change,
) -> Result<(), (&'static str, String)> {
    let held = |person: &String| match home.persons.get(person) {
        Some(resident) => Ok(resident),
        None => Err(("not_found", format!("no {person} in the household"))),
    };
    let another_owner = |person: &String| {
        let mut others = home.persons.iter().filter(|(name, _)| *name != person);
        match others.any(|(_, resident)| resident.owner) {
            true => Ok(()),
            false => Err(("last_owner", format!("{person} is the last owner"))),
        }
    };
    let runs = |service: &String| match home.services.contains(service) {
        true => Ok(()),
        false => Err(("not_found", format!("the home runs no {service}"))),
    };
    let refused = |code, why: String| Err((code, why));
    // Whether a program that acts for someone goes by this name now.
    let acts = |name: &String| {
        let tickets = home.tickets.values().map(|ticket| &ticket.pairs);
        let mut paired = home.devices.values().chain(tickets);
        paired.any(|device| device.agent.as_ref() == Some(name))
    };
    let unused = |name: &String| {
        // Its names are Kuri Link's, which may begin with a hyphen.
        Person::new(name.as_str()).map_err(|e| ("bad_name", e.to_string()))?;
        match home.used(name) {
            true => Err(("name_used", format!("{name} was given already"))),
            false if acts(name) => Err(("name_used", format!("a program is called {name}"))),
            false => Ok(()),
        }
    };
    let agents_of = |person: &String| home.agents.values().any(|a| a.person == *person);
    match change {
        Change::AddPerson {
            person,
            minor,
            owner,
        } => {
            unused(person)?;
            if *minor && *owner {
                return refused("minor_owner", format!("{person} is a minor"));
            }
            if home.persons.is_empty() && !owner {
                return refused("last_owner", "the first person is an owner".into());
            }
        }
        Change::RemovePerson { person } => {
            if held(person)?.owner {
                another_owner(person)?;
            }
        }
        Change::SetMinor { person, minor } => {
            if held(person)?.minor == *minor {
                return refused("no_change", format!("{person} is that already"));
            }
            if *minor && held(person)?.owner {
                return refused("minor_owner", format!("{person} is an owner"));
            }
            if *minor && agents_of(person) {
                return refused("minor_agent", format!("{person} has an agent"));
            }
        }
        Change::SetOwner { person, owner } => {
            if held(person)?.owner == *owner {
                return refused("no_change", format!("{person} is that already"));
            }
            if *owner && held(person)?.minor {
                return refused("minor_owner", format!("{person} is a minor"));
            }
            if !owner {
                another_owner(person)?;
            }
        }
        Change::SetDisplay { name, display } => {
            let called = match home.agents.get(name) {
                Some(agent) => &agent.display,
                None => &held(name)?.display,
            };
            if display.as_ref().is_some_and(|text| !can_be_called(text)) {
                return refused(
                    "bad_name",
                    format!("{display:?} is not what to call someone"),
                );
            }
            if called == display {
                return refused("no_change", format!("{name} is called that already"));
            }
        }
        Change::SetAccount { person, account } => {
            if held(person)?.account == *account {
                return refused("no_change", format!("{person} has that account already"));
            }
            let mut others = home.persons.values();
            if account.is_some() && others.any(|other| other.account == *account) {
                return refused("conflict", "that account is someone's".into());
            }
        }
        Change::AddAgent { agent, person } => {
            unused(agent)?;
            if held(person)?.minor {
                return refused("minor_agent", format!("{person} is a minor"));
            }
        }
        Change::RemoveAgent { agent } => {
            if !home.agents.contains_key(agent) {
                return refused("not_found", format!("no agent {agent} in the household"));
            }
        }
        Change::SetAgents { person, allowed } => {
            if !held(person)?.minor || may.contains(person) == *allowed {
                return refused("no_change", format!("{person} is that already"));
            }
        }
        Change::IssueTicket {
            ticket,
            person,
            role,
            agent,
            ..
        } => {
            held(person)?;
            if agent.is_some() != (*role == Role::Agent) {
                return refused(
                    "bad_name",
                    "an agent's ticket names it, and no other".into(),
                );
            }
            if agent.is_some() && held(person)?.minor && !may.contains(person) {
                return refused("minor_agent", format!("{person} may not reach agents"));
            }
            // One the household has is that person's own, or no one's to
            // pair. A name no one has or had is a program's that acts for
            // them.
            if let Some(name) = agent {
                match home.agents.get(name) {
                    Some(agent) if agent.person == *person => {}
                    Some(_) => {
                        return refused("not_found", format!("{person} has no agent {name}"));
                    }
                    None if home.used(name) => {
                        return refused("name_used", format!("{name} was given already"));
                    }
                    None => {}
                }
            }
            if home.tickets.contains_key(ticket) {
                return refused("conflict", format!("ticket {ticket} is written already"));
            }
        }
        Change::WithdrawTicket { ticket } => {
            if !home.tickets.contains_key(ticket) {
                return refused("not_found", format!("no ticket {ticket}"));
            }
        }
        Change::PairDevice { device, ticket } => {
            if !home.tickets.contains_key(ticket) {
                return refused("not_found", format!("no ticket {ticket}"));
            }
            if home.devices.contains_key(device) {
                return refused("conflict", format!("{device} is paired already"));
            }
        }
        Change::RemoveDevice { device } => {
            if !home.devices.contains_key(device) {
                return refused("not_found", format!("no device {device}"));
            }
        }
        Change::AddService { service } => {
            if home.services.contains(service) {
                return refused("conflict", format!("the home runs {service} already"));
            }
        }
        Change::RemoveService { service } => runs(service)?,
        Change::Grant { person, service } => {
            runs(service)?;
            if held(person)?.given.contains(service) {
                return refused("conflict", format!("{person} was given {service} already"));
            }
        }
        Change::Revoke { person, service } => {
            if !held(person)?.given.contains(service) {
                return refused("not_found", format!("{person} was not given {service}"));
            }
        }
    }
    Ok(())
}
