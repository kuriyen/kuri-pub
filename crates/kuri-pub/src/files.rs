//! The contract of the program that runs pub's services where the files are
//! (docs/files.md), as the Kuri Link app [`APP`].
//!
//! Setup alone calls it. A call names a service and carries its ticket, and
//! nothing else: which services there are, which folders each has and which
//! user each runs as are in the program's configuration, which the installer
//! wrote. So whoever could call it in setup's place could start and stop what
//! the owner had agreed to, and reach no other folder.
//!
//! - [`Code::NotFound`](crate::Code::NotFound): no service of that name is in
//!   the configuration.
//! - [`Code::Conflict`](crate::Code::Conflict): the service has a pairing
//!   already; stop it first.
//! - [`Code::BadName`](crate::Code::BadName): what was sent is no ticket.
//! - [`Code::Storage`](crate::Code::Storage): the program's own folder could
//!   not be read or written.
//! - [`Code::ReadOnly`](crate::Code::ReadOnly): anyone but setup asked.

use serde::{Deserialize, Serialize};

/// The Kuri Link app it serves.
pub const APP: &str = "pub-files";

/// How each service stands, in the order of their names: () →
/// `Vec<`[`Standing`]`>`.
pub const SERVICES: &str = "services";
/// Pairs a service with the gateway and starts it: [`StartArgs`] →
/// [`Standing`], once it has paired or could not. A pairing that fails is
/// told by [`Standing::paired`] and why in [`Standing::said`]; the service is
/// then as it was before, without one.
pub const START: &str = "start";
/// Stops a service and drops its pairing: [`StopArgs`] → [`Standing`]. What
/// the service keeps besides stays, and so do the files it serves. One that
/// is stopped already is answered alike.
pub const STOP: &str = "stop";

/// The methods, all of them calls.
pub const CALLS: [&str; 3] = [SERVICES, START, STOP];

/// How a service stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    /// Its name.
    pub service: String,
    /// Whether it has a pairing with the gateway. One that has runs, after a
    /// restart of the machine too, until it is stopped.
    pub paired: bool,
    /// The key the gateway knows it by, by which it is unpaired there; there
    /// if [`Standing::paired`]. Unpair it before [`STOP`], which drops the
    /// key: an app belongs to the back end that registered it first, and the
    /// gateway refuses the next one until that is unpaired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Whether its process is there now. One that ended is started again
    /// after a while.
    pub up: bool,
    /// The last lines it said, for a person to read who wants to know why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said: Vec<String>,
}

/// What [`START`] starts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartArgs {
    /// The service.
    pub service: String,
    /// A back end's ticket from the home's gateway, which pairs it.
    pub ticket: String,
}

/// Without the ticket: it is a way in for whoever reads it.
impl std::fmt::Debug for StartArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let service = &self.service;
        f.debug_struct("StartArgs")
            .field("service", service)
            .finish_non_exhaustive()
    }
}

/// What [`STOP`] stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopArgs {
    /// The service.
    pub service: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_is_not_in_what_is_printed() {
        let args = StartArgs {
            service: "depot".into(),
            ticket: "a way in".into(),
        };
        let printed = format!("{args:?}");
        assert!(printed.contains("depot") && !printed.contains("way"));
    }
}
