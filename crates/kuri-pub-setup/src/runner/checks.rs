//! Asks the library whether it is set up, and what it needs.
//!
//! An owner's page goes by it, and nothing else does: who may use the library
//! is the same whatever it answers. So it is asked beside the rest, and what it
//! said is not kept on disk.

use std::collections::BTreeMap;
use std::time::Duration;

use kuri_pub::Code;
use kuri_pub::library::{Checked, Need};
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use super::{Again, Forgetful, Runner, SERVICE_WAIT, Stood};
use crate::catalog::LIBRARY;
use crate::files::{Files, Missed};
use crate::folders::Folders;
use crate::gateway::Control;
use crate::log::Log;
use crate::state::Disk;

/// How often a library that needs nothing is asked again.
const CHECK: Duration = Duration::from_secs(60);

/// What the library answered, or why it did not, when it was asked last.
#[derive(Default)]
struct Found {
    needs: Option<Need>,
    /// Why it did not answer.
    silent: Option<String>,
    /// What it refused with.
    refused: Option<String>,
}

/// What setup knows of how the library stands since it started.
pub(super) struct Checking {
    busy: bool,
    again: Again,
    /// How often the library was added or removed, or made a library, and that
    /// when it was asked: what it said before is of no use.
    changes: u64,
    asked: u64,
    found: Found,
    going: JoinSet<Result<Checked, Missed>>,
}

impl Checking {
    pub(super) fn new() -> Checking {
        Checking {
            busy: false,
            again: Again::now(SERVICE_WAIT),
            changes: 0,
            asked: 0,
            found: Found::default(),
            going: JoinSet::new(),
        }
    }

    /// What it answered, once it has.
    pub(super) async fn heard(&mut self) -> Option<Result<Result<Checked, Missed>, JoinError>> {
        self.going.join_next().await
    }

    /// When it is to be asked; `asked`, if it can be.
    pub(super) fn wake(&self, asked: bool) -> Option<Instant> {
        (asked && !self.busy).then_some(self.again.at)
    }

    /// It was added or removed: nothing is known of it any more.
    pub(super) fn changed(&mut self) {
        self.found = Found::default();
        self.soon();
    }

    /// It is to be asked at once, as it stands otherwise than when it was.
    pub(super) fn soon(&mut self) {
        self.changes += 1;
        self.again = Again::now(SERVICE_WAIT);
    }
}

impl<L, G, S, D> Runner<L, G, S, D>
where
    L: Log + Send + Sync,
    G: Control + Send + Sync,
    S: Forgetful + Files + Folders,
    D: Disk + Send + Sync + 'static,
{
    /// Whether the library is asked how it stands, now or later.
    pub(super) fn checks(&self) -> bool {
        self.at_end && self.brought && self.kept.home.services.contains(LIBRARY)
    }

    /// Asks the library how it stands, if it is time to.
    pub(super) fn check_library(&mut self) {
        if self.checking.busy || !self.checks() || !self.checking.again.due() {
            return;
        }
        self.checking.busy = true;
        self.checking.asked = self.checking.changes;
        let services = self.services.clone();
        let asked = async move { services.check().await };
        self.checking.going.spawn(asked);
    }

    /// Takes in what the library answered.
    pub(super) fn checked(&mut self, answer: Result<Result<Checked, Missed>, JoinError>) {
        let checking = &mut self.checking;
        checking.busy = false;
        if checking.asked != checking.changes {
            return;
        }
        checking.found = match answer {
            Ok(Ok(checked)) => Found {
                needs: checked.needs,
                ..Found::default()
            },
            // One that has no such method is of before setup asked.
            Ok(Err(Missed::Refused(fault))) => Found {
                refused: (!matches!(fault.code, Code::Unknown(_))).then(|| fault.to_string()),
                ..Found::default()
            },
            Ok(Err(missed)) => Found {
                silent: Some(missed.to_string()),
                ..Found::default()
            },
            Err(_) => Found::default(),
        };
        let Found {
            needs,
            silent,
            refused,
        } = &checking.found;
        // It is asked sooner while an owner may be seeing to it.
        match needs.is_none() && silent.is_none() && refused.is_none() {
            true => checking.again.worked(CHECK),
            false => checking.again.failed(),
        }
    }

    /// Says in `stood` how the library stands, unless there is nothing to say.
    pub(super) fn library_stands(&self, stood: &mut BTreeMap<String, Stood>) {
        let Found {
            needs,
            silent,
            refused,
        } = &self.checking.found;
        let why = silent.as_ref().or(refused.as_ref());
        if needs.is_none() && why.is_none() {
            return;
        }
        let used = Stood {
            runs: true,
            ..Stood::default()
        };
        let stood = stood.entry(LIBRARY.to_owned()).or_insert(used);
        stood.runs &= silent.is_none();
        stood.why = stood.why.take().or_else(|| why.cloned());
        stood.needs.clone_from(needs);
    }
}
