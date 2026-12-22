//! The services that run where the files are: setup has the program on that
//! machine start and stop them (`kuri_pub::files`, docs/files.md), and pairs
//! each with the gateway.
//!
//! What is to run is what the household's log says, and what runs is what
//! that program says when it is asked. Setup brings the one to the other a
//! step at a time ([`Account::step`]), and asks again after each, so it does
//! not matter where it, that machine or the gateway stopped last.
//!
//! **A ticket is noted before it is given away.** A service that has paired
//! holds its app at the gateway until its key is unpaired there, and the next
//! one is refused. If the answer to `start` is lost, and the service is gone
//! again before setup looks, nobody could say which key that was, but the
//! gateway: it knows a ticket by its name, and which key redeemed it. And a
//! `start` that arrives after the service was removed finds its ticket
//! withdrawn.
//!
//! **The gateway lets go of a service before that program does.** The key is
//! dropped with the service, and it is what the gateway unpairs by.
//!
//! **Only a service's own back end is unpaired.** Which key it has, that
//! program says. Taken at its word, whoever had that machine could have any
//! back end or device of the home unpaired. So one that the gateway knows to
//! serve anything else is left alone, and so is a key that is no back end's.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use kuri_link::{Ticket, TicketState};
use kuri_pub::Fault;
use kuri_pub::files::Standing;
use serde::{Deserialize, Serialize};

use crate::gateway::{self, BackEnds, Control, ControlError};

/// The program that runs services where the files are.
pub trait Files: Send + Sync + 'static {
    /// How each service there stands.
    fn services(&self) -> impl Future<Output = Result<Vec<Standing>, Missed>> + Send;
    /// Has it pair a service by a back end's ticket, and start it.
    fn start(
        &self,
        service: &str,
        ticket: &Ticket,
    ) -> impl Future<Output = Result<Standing, Missed>> + Send;
    /// Has it stop a service and drop its pairing.
    fn stop(&self, service: &str) -> impl Future<Output = Result<Standing, Missed>> + Send;
}

/// Why that program did not do as asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missed {
    /// No answer came, or none that reads. It may have been done, or not.
    Unanswered(String),
    /// It refused.
    Refused(Fault),
}

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Missed::Unanswered(why) => write!(f, "no answer: {why}"),
            Missed::Refused(fault) => fault.fmt(f),
        }
    }
}

/// What setup owes of these services, and what of theirs the gateway may have
/// yet. Kept on disk with the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account(BTreeMap<String, Kept>);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    /// The changes that added or removed it and are not done.
    owed: Option<Owed>,
    /// The names of the tickets issued for it that are not known to be spent.
    tickets: BTreeSet<String>,
    /// The keys it has or had that the gateway may still know.
    keys: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owed {
    /// The first of them. None from it on is done.
    first: u64,
    /// The last, which says what is to be.
    last: u64,
}

/// What is to be done next about one service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing: it stands as the household has it.
    Nothing,
    /// It is paired and does not run, though that program starts it again and
    /// again.
    Wait,
    /// That program is to start it, with a new ticket.
    Start,
    /// That program is to stop it.
    Stop,
}

/// Why nothing could be done about a service.
#[derive(Debug)]
pub enum Held {
    /// The gateway did not do as told.
    Gateway(ControlError),
    /// Something else, for people.
    Other(String),
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Held::Gateway(e) => e.fmt(f),
            Held::Other(why) => f.write_str(why),
        }
    }
}

impl From<ControlError> for Held {
    fn from(e: ControlError) -> Held {
        Held::Gateway(e)
    }
}

impl Account {
    /// Change `number` added `service` or removed it.
    pub fn changed(&mut self, service: &str, number: u64) {
        let owed = &mut self.0.entry(service.to_owned()).or_default().owed;
        let first = owed.map_or(number, |owed| owed.first);
        *owed = Some(Owed {
            first,
            last: number,
        });
    }

    /// The last change about `service`, while it is not done.
    pub fn owed(&self, service: &str) -> Option<u64> {
        Some(self.0.get(service)?.owed?.last)
    }

    /// The first change that is not done; every one before it may be.
    pub fn first(&self) -> Option<u64> {
        let owed = self.0.values().filter_map(|kept| kept.owed);
        owed.map(|owed| owed.first).min()
    }

    /// Forgets the services that `run` does not name: they run elsewhere now.
    pub fn only(&mut self, run: impl Fn(&str) -> bool) {
        self.0.retain(|service, _| run(service));
    }

    /// A ticket named `ticket` is about to be given away for `service`.
    pub fn issued(&mut self, service: &str, ticket: String) {
        let kept = self.0.entry(service.to_owned()).or_default();
        kept.tickets.insert(ticket);
    }

    /// `service` stands as the household has it. Whether that was owed.
    pub fn settled(&mut self, service: &str) -> bool {
        let kept = self.0.get_mut(service);
        kept.is_some_and(|kept| kept.owed.take().is_some())
    }

    /// Has the gateway let go of what of `service` is not to stay, now that
    /// it `stands` so where it runs and is `wanted` or not, and says what is
    /// next. `apps` are those the service serves.
    pub async fn step(
        &mut self,
        gateway: &impl Control,
        service: &str,
        apps: &[String],
        wanted: bool,
        stands: &Standing,
    ) -> Result<Next, Held> {
        let kept = self.0.entry(service.to_owned()).or_default();
        for ticket in kept.tickets.clone() {
            match gateway::ticket(gateway, &ticket).await? {
                TicketState::Live => {
                    if !gateway::withdraw(gateway, &ticket).await? {
                        return Err(Held::Other("its ticket was just redeemed".into()));
                    }
                }
                TicketState::Redeeming => {
                    return Err(Held::Other("its ticket is being redeemed".into()));
                }
                TicketState::Redeemed(key) => drop(kept.keys.insert(key.to_string())),
                TicketState::Gone => {}
            }
            kept.tickets.remove(&ticket);
        }
        // Asked after the tickets, of which none can be redeemed any more.
        let paired = BackEnds::of(gateway).await?;
        let key = match (&stands.key, stands.paired) {
            (Some(key), true) => Some(key),
            (None, true) => {
                let why = "it says that it is paired, and not with which key";
                return Err(Held::Other(why.into()));
            }
            (_, false) => None,
        };
        if let Some(key) = key {
            kept.keys.insert(key.clone());
        }
        let stays = key.filter(|key| wanted && paired.has(key));
        let mut not_its = None;
        for old in kept.keys.clone() {
            if Some(&old) == stays {
                continue;
            }
            if paired.has(&old) {
                match paired.serves_other(&old, apps) {
                    None => gateway::unpair(gateway, &old).await?,
                    Some(other) if key == Some(&old) => {
                        not_its = Some(format!(
                            "{old}, which it says it is, serves {other} at the gateway, and is \
                             not unpaired"
                        ));
                        continue;
                    }
                    // It said so once, and does not any more.
                    Some(_) => {}
                }
            }
            kept.keys.remove(&old);
        }
        if let Some(why) = not_its {
            return Err(Held::Other(why));
        }
        Ok(match (key, stays) {
            (Some(_), Some(stays)) => {
                if let Some((app, other)) = paired.taken(apps, stays) {
                    return Err(Held::Other(format!(
                        "{app} is served at the gateway by another back end, {other}: stop \
                         that one, and unpair it"
                    )));
                }
                match stands.up {
                    true => Next::Nothing,
                    false => Next::Wait,
                }
            }
            // The gateway does not know it, or no longer.
            (Some(_), None) => Next::Stop,
            (None, _) if wanted => Next::Start,
            (None, _) => Next::Nothing,
        })
    }
}
