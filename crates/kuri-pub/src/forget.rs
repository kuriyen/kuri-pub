//! `forget`, which a home's setup asks of each of its services when someone
//! no longer has the service (docs/setup.md, "The household").
//!
//! A device loses what its person lost at the gateway, before this is asked.
//! What is left is what the service itself keeps of the person.

use serde::{Deserialize, Serialize};

/// `call`, of every app of every service, by setup alone: the person no
/// longer has the service, which drops what it keeps of them;
/// [`ForgetArgs`]. What it answers is not read. A service that has answered
/// the same number for that person, or a later one, answers again and does
/// nothing: the person may have been given the service back since.
pub const FORGET: &str = "forget";

/// Arguments of [`FORGET`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetArgs {
    /// The person's name.
    pub person: String,
    /// The number of the change that took the service from them.
    pub number: u64,
}
