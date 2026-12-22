//! A stand-in for the household's log: kuri-dot's rules for its two methods,
//! in memory, with every household it ever said. [`Served`] is the same as a
//! service, behind the gateway.

// Each test uses a part of it.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use kuri_link::{AppError, BoxFuture, Caller, Person, Service, Value, from_value, to_value};
use kuri_pub::{Fault, access};
use kuri_pub_setup::household::{Change, Home};
use kuri_pub_setup::log::{Entry, MOVED, Page, READ, ReadArgs, WRITE, WriteArgs, Written};

/// The most entries one read is answered with: few, so that setup has to ask
/// again.
const PAGE: usize = 3;

/// The log, and the household after each of its changes.
#[derive(Debug)]
pub struct Dot {
    changes: Vec<Change>,
    homes: Vec<Home>,
}

impl Default for Dot {
    fn default() -> Dot {
        Dot {
            changes: Vec::new(),
            homes: vec![Home::default()],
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
        refuse(home, change).map_err(|(code, why)| fault(code, &why))?;
        let mut home = home.clone();
        home.take(change)
            .expect("setup takes in what the log allows");
        self.homes.push(home);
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
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}

fn fault(code: &str, detail: &str) -> Fault {
    Fault::parse(&format!("{code}: {detail}"))
}

/// Why kuri-dot would refuse `change`, if it would.
fn refuse(home: &Home, change: &Change) -> Result<(), (&'static str, String)> {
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
    match change {
        Change::AddPerson {
            person,
            minor,
            owner,
        } => {
            // Its names are Kuri Link's, which may begin with a hyphen.
            Person::new(person.as_str()).map_err(|e| ("bad_name", e.to_string()))?;
            if home.persons.contains_key(person) || home.removed.contains(person) {
                return refused("name_used", format!("{person} was given already"));
            }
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
        Change::IssueTicket { ticket, person, .. } => {
            held(person)?;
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
