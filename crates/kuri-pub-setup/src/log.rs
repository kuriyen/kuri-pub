//! The household's log, which kuri-dot keeps and only setup writes: its
//! methods as setup calls them, and [`Log`], what setup asks of it.
//!
//! A write names the number it follows, so none is ever made twice: kuri-dot
//! answers the same change after the same number with the number it has, and
//! refuses any other one after a number that is no longer the newest with
//! `moved`. So setup can ask again for a write whose answer was lost.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;

use kuri_pub::Fault;
use kuri_pub::access::{self, Method, MethodKind};
use serde::{Deserialize, Serialize};

use crate::household::{Change, Device};

/// The Kuri Link app kuri-dot serves.
pub const APP: &str = "dot";
/// `call`: the entries after a number; [`ReadArgs`], [`Page`].
pub const READ: &str = "household.read";
/// `call`: writes a change after a number; [`WriteArgs`], [`Written`].
pub const WRITE: &str = "household.write";

/// `call`: the household as kuri-dot has it after the newest change; nothing,
/// [`State`].
pub const STATE: &str = "household.state";

/// The methods setup calls, each for setup alone.
pub const METHODS: &[Method] = &[setups(READ), setups(WRITE), setups(STATE)];

const fn setups(name: &'static str) -> Method {
    Method {
        name,
        kind: MethodKind::Service,
        services: &[access::SETUP],
    }
}

/// Arguments of [`READ`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadArgs {
    /// The last number setup has.
    pub after: u64,
}

/// The reply to [`READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    /// The newest number in the log.
    pub newest: u64,
    /// The entries after the number asked for, oldest first; as many as one
    /// answer holds, so perhaps not up to the newest.
    pub entries: Vec<Entry>,
}

/// One entry of the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its number: one more than the entry's before it.
    pub number: u64,
    /// What changed.
    pub change: Change,
}

/// Arguments of [`WRITE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteArgs {
    /// The newest number setup knows of.
    pub after: u64,
    /// The change to write as the next.
    pub change: Change,
}

/// The reply to [`WRITE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    /// The number the change was given.
    pub number: u64,
}

/// The reply to [`STATE`], or what setup reads of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The newest number, up to which the household is worked out.
    pub number: u64,
    /// The household.
    pub household: Pairings,
}

/// What pairs with the gateway, of the household as kuri-dot has it. There is
/// more in it, which setup has from the changes themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairings {
    /// The paired devices, by key.
    pub devices: BTreeMap<String, PairsAs>,
    /// The tickets not yet redeemed or withdrawn, by name.
    pub tickets: BTreeMap<String, PairsAs>,
}

/// What a device is paired as, or is to be by a ticket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairsAs {
    /// Whose it is, or whom an agent acts for.
    pub person: String,
    /// Its role, which may be one this setup does not know.
    pub role: String,
    /// The agent's name, for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl From<&Device> for PairsAs {
    fn from(device: &Device) -> PairsAs {
        PairsAs {
            person: device.person.clone(),
            role: device.role.to_string(),
            agent: device.agent.clone(),
        }
    }
}

impl fmt::Display for PairsAs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}'s {}", self.person, self.role)?;
        self.agent.iter().try_for_each(|name| write!(f, " {name}"))
    }
}

/// Why the log did not do as asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogError {
    /// No answer came. A change asked for may have been written, or not.
    Unanswered(String),
    /// It refused, for this reason, and wrote nothing.
    Refused(Fault),
    /// It answered with something this setup does not read, such as a change
    /// of a kind that is newer than it.
    Unreadable(String),
}

/// The code kuri-dot refuses a write with that follows a number no longer
/// the newest.
pub const MOVED: &str = "moved";

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LogError::Unanswered(why) => write!(f, "the household's log did not answer: {why}"),
            LogError::Refused(fault) => write!(f, "the household's log refused: {fault}"),
            LogError::Unreadable(why) => {
                write!(
                    f,
                    "the household's log holds what this setup cannot read: {why}"
                )
            }
        }
    }
}

impl std::error::Error for LogError {}

/// The household's log.
pub trait Log {
    /// The entries after `after`, and the newest number.
    fn read(&self, after: u64) -> impl Future<Output = Result<Page, LogError>> + Send;

    /// Writes `change` as the entry after `after`, and says its number.
    fn write(
        &self,
        after: u64,
        change: &Change,
    ) -> impl Future<Output = Result<u64, LogError>> + Send;

    /// The household as kuri-dot has it.
    fn state(&self) -> impl Future<Output = Result<State, LogError>> + Send;
}
