//! The admin of Kavita the bridge acts as (docs/library.md, "Kavita's
//! admin").
//!
//! A Kavita that has just been put up has no admin, and makes one of whoever
//! asks first. The bridge asks first: with a password it makes, and then with
//! a key it makes itself in that admin's name, and both stay in its state.
//! Each is written down before the next step needs it, and each step looks
//! first at what is there, so a bridge that stopped anywhere goes on from
//! there. An admin someone else made is theirs: the bridge takes them over
//! only if it is given their key.

use std::sync::{Arc, PoisonError, RwLock};

use kuri_pub::{Code, Fault};
use tokio::sync::Mutex;

use crate::config;
use crate::kavita::{self, Kavita, Password, Session, Statistics};
use crate::service::storage;
use crate::state::{self, Files};

/// The admin's name in Kavita. No person's is like it: theirs has no dot.
const NAME: &str = "pub.library";
/// Their email, in a domain that is no one's, and not that of the persons'
/// ([`kavita::marker`]).
const EMAIL: &str = "admin@bridge.kuri-pub-library.invalid";

/// Why there is no admin to act as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoAdmin {
    /// Kavita has one, and nothing here says who they are.
    Unknown,
    /// Kavita does not take the key there is of one.
    Refused,
    /// The state cannot keep one.
    State(String),
    /// Kavita did not make one, or did not say.
    Kavita(kavita::Error),
}

/// What to do about an admin the bridge does not know.
pub(crate) const UNKNOWN: &str = "the library's server has an admin already, and the library does \
    not know them: it makes itself one only in a server that has none. Give it a fresh Kavita of \
    its own, or put an API key of that admin's in the file admin in the library's state";

/// What to do about one whose key is no good any more.
pub(crate) const REFUSED: &str = "the library's server does not take the key the library has of \
    its admin: put an API key of an admin's there in the file admin in the library's state, and \
    start the library again";

impl From<NoAdmin> for Fault {
    fn from(no: NoAdmin) -> Fault {
        match no {
            NoAdmin::Unknown => Fault::new(Code::NotReady, UNKNOWN),
            NoAdmin::Refused => Fault::new(Code::NotReady, REFUSED),
            NoAdmin::State(e) => {
                eprintln!("kuri-pub-library: {e}");
                storage("the library's state cannot keep the key of an admin of its server")
            }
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

/// The admin, if the bridge knows one yet.
#[derive(Debug)]
pub(crate) struct Admin {
    kavita: Kavita,
    /// Where their key and their password are kept. None: never one.
    files: Option<Files>,
    known: RwLock<Option<Arc<Session>>>,
    /// Held while one is looked for or made.
    turn: Mutex<()>,
}

impl Admin {
    /// The one whose key is in `files`, if it is there yet.
    pub(crate) fn open(kavita: Kavita, files: Option<Files>) -> Result<Admin, String> {
        let admin = Admin {
            kavita,
            files,
            known: RwLock::default(),
            turn: Mutex::default(),
        };
        admin.read()?;
        Ok(admin)
    }

    /// The admin's session, if the bridge knows them.
    pub(crate) fn known(&self) -> Option<Arc<Session>> {
        self.known
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Reads the key, if there is one.
    fn read(&self) -> Result<Option<Arc<Session>>, String> {
        let Some(files) = &self.files else {
            return Ok(None);
        };
        let session = config::read_admin(&files.admin)?.map(|key| Arc::new(Session::new(key)));
        let mut known = self.known.write().unwrap_or_else(PoisonError::into_inner);
        known.clone_from(&session);
        Ok(session)
    }

    /// The admin's session; of one made now, if Kavita has none.
    pub(crate) async fn session(&self) -> Result<Arc<Session>, NoAdmin> {
        if let Some(session) = self.known() {
            return Ok(session);
        }
        let _turn = self.turn.lock().await;
        // Made while this waited, or put there by hand since the start.
        if let Some(session) = self.read().map_err(NoAdmin::State)? {
            return Ok(session);
        }
        let Some(files) = &self.files else {
            return Err(NoAdmin::Unknown);
        };
        let token = self.sign_in(files).await?;
        // The key is there already if the bridge stopped just after it.
        let key = self.kavita.key_of(&token).await.map_err(NoAdmin::Kavita)?;
        config::write_admin(&files.admin, &key).map_err(NoAdmin::State)?;
        eprintln!("kuri-pub-library: Kavita had no admin, and has the bridge's now");
        self.read().map_err(NoAdmin::State)?.ok_or(NoAdmin::Unknown)
    }

    /// Turns off the statistics Kavita sends its makers, unless that was done
    /// before. Once, and only in a Kavita whose admin the bridge made: the
    /// home's owner may turn them on again there, and one that was someone's
    /// before is set as they set it.
    pub(crate) async fn quiet(&self) -> Result<(), NoAdmin> {
        let Some(files) = &self.files else {
            return Ok(());
        };
        let done = state::read::<bool>(&files.statistics).map_err(NoAdmin::State)?;
        let ours = config::read_password(&files.password).map_err(NoAdmin::State)?;
        if done.is_some() || ours.is_none() {
            return Ok(());
        }
        let admin = self.session().await?;
        match self.kavita.stop_statistics(&admin).await? {
            Statistics::WereOff => {}
            Statistics::TurnedOff => {
                eprintln!("kuri-pub-library: Kavita sends its makers no statistics any more");
            }
            Statistics::Stay(why) => {
                eprintln!(
                    "kuri-pub-library: Kavita may be sending its makers statistics, and could \
                     not be told not to: {why}"
                );
                return Ok(());
            }
        }
        state::write(&files.statistics, &false).map_err(NoAdmin::State)
    }

    /// A token of the bridge's own admin, made if Kavita has none at all.
    async fn sign_in(&self, files: &Files) -> Result<String, NoAdmin> {
        let has_one = self.kavita.has_admin().await.map_err(NoAdmin::Kavita)?;
        let password = config::read_password(&files.password).map_err(NoAdmin::State)?;
        if has_one {
            // The bridge's own, if a password of its own signs them in.
            let Some(password) = password else {
                return Err(NoAdmin::Unknown);
            };
            let token = self.kavita.sign_in(NAME, &password).await;
            return token.map_err(NoAdmin::Kavita)?.ok_or(NoAdmin::Unknown);
        }
        let password = match password {
            Some(password) => password,
            None => {
                // Kept before it is anyone's: else, stopped in between, there
                // would be an admin no one can sign in as.
                config::check_state(&files.password).map_err(NoAdmin::State)?;
                let password = Password::new().map_err(NoAdmin::Kavita)?;
                config::write_password(&files.password, &password).map_err(NoAdmin::State)?;
                password
            }
        };
        // This Kavita is new, whatever was done in one before it.
        state::remove(&files.statistics).map_err(NoAdmin::State)?;
        let token = self.kavita.register(NAME, EMAIL, &password).await;
        token.map_err(NoAdmin::Kavita)
    }
}
