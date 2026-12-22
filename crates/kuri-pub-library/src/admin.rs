//! The admin of Kavita the bridge acts as: whoever's key is in its state.

use std::sync::Arc;

use kuri_pub::{Code, Fault};

use crate::config;
use crate::kavita::{self, Session};
use crate::service::storage;
use crate::state::Files;

/// Why there is no admin to act as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoAdmin {
    /// Nothing here says who they are.
    Unknown,
    /// Kavita does not take the key there is of one.
    Refused,
    /// Kavita did not do what it was asked as one.
    Kavita(kavita::Error),
}

impl From<NoAdmin> for Fault {
    fn from(no: NoAdmin) -> Fault {
        let refused = |why| Fault::new(Code::NotReady, why);
        match no {
            NoAdmin::Unknown => refused("the library has no key of an admin of its server"),
            NoAdmin::Refused => refused("the library's server does not take the admin key"),
            NoAdmin::Kavita(e) => storage(format!("asked as its admin: {e}")),
        }
    }
}

impl From<kavita::Error> for NoAdmin {
    /// What went wrong when Kavita was asked as the admin the bridge knows.
    fn from(e: kavita::Error) -> NoAdmin {
        match e {
            kavita::Error::Refused => NoAdmin::Refused,
            e => NoAdmin::Kavita(e),
        }
    }
}

/// The admin, if the bridge knows one.
#[derive(Debug, Default)]
pub(crate) struct Admin(Option<Arc<Session>>);

impl Admin {
    /// The one whose key is in `files`, if it is there.
    pub(crate) fn open(files: &Files) -> Result<Admin, String> {
        let key = config::read_admin(&files.admin)?;
        Ok(Admin(key.map(|key| Arc::new(Session::new(key)))))
    }

    /// The admin's session, if the bridge knows them.
    pub(crate) fn known(&self) -> Option<Arc<Session>> {
        self.0.clone()
    }

    /// The same, or why there is none.
    pub(crate) async fn session(&self) -> Result<Arc<Session>, NoAdmin> {
        self.known().ok_or(NoAdmin::Unknown)
    }
}
