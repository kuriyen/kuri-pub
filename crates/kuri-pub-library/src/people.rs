//! The persons the bridge answers, and the Kavita user behind each
//! (docs/library.md, "Who reads").
//!
//! A person is answered as the Kavita user whose key the bridge has for
//! them. A user the bridge made is kept in step: they may read what the
//! config's `[readers]` gives an adult, or a minor, whichever the household
//! says the person is now. So before a request is answered, a user last
//! given anything else is changed in Kavita, and if that cannot be done the
//! request is refused. A user made in Kavita by hand is an admin's to keep,
//! and is left as they are.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use kuri_link::{Caller, Person};
use kuri_pub::{Code, Fault};
use tokio::sync::{Mutex, RwLock};

use crate::asker::Asker;
use crate::config::{self, Given, Persons, Readers};
use crate::kavita::{self, Access, ApiKey, GiveError, Kavita, MakeError, Session};
use crate::service::{fault, storage};

/// The persons the bridge answers.
#[derive(Clone)]
pub(crate) struct People {
    kavita: Kavita,
    /// Each person's session, for those the bridge has a key for.
    sessions: Arc<RwLock<BTreeMap<Person, Arc<Session>>>>,
    /// Whose each person's user is. No entry: not looked at yet.
    users: Arc<RwLock<BTreeMap<Person, User>>>,
    /// Where what was last given is written down, if anywhere.
    record: Option<PathBuf>,
    /// How a user is made or changed, if the bridge may.
    maker: Option<Arc<Maker>>,
    /// Held while a user is looked at, made or changed.
    turn: Arc<Mutex<()>>,
}

/// What the bridge needs to make a person a Kavita user, and to change one.
struct Maker {
    /// An admin's session.
    admin: Session,
    /// The persons file, where a person made is added.
    persons: PathBuf,
    /// Who reads what.
    readers: Readers,
}

/// Whose a person's Kavita user is.
enum User {
    /// Made by hand: an admin's to keep.
    ByHand,
    /// Made by the bridge, and last given this, if that is known.
    Ours(Option<Access>),
}

impl People {
    /// The persons whose keys are `persons`, on `kavita`.
    pub(crate) fn new(kavita: Kavita, persons: Persons) -> People {
        let sessions = persons
            .into_iter()
            .map(|(person, key)| (person, Arc::new(Session::new(key))))
            .collect();
        People {
            kavita,
            sessions: Arc::new(RwLock::new(sessions)),
            users: Arc::default(),
            record: None,
            maker: None,
            turn: Arc::default(),
        }
    }

    /// Writes down at `record` what each user the bridge made was last
    /// given, going on from `given`, which it read there.
    pub(crate) fn remembering(mut self, record: PathBuf, given: Given) -> People {
        let users = given
            .into_iter()
            .map(|(person, access)| (person, User::Ours(Some(access))))
            .collect();
        self.users = Arc::new(RwLock::new(users));
        self.record = Some(record);
        self
    }

    /// Makes and changes users as the admin whose key `admin` is, giving
    /// them what `readers` says; the persons made are added to the file at
    /// `persons`.
    pub(crate) fn making(mut self, admin: ApiKey, persons: PathBuf, readers: Readers) -> People {
        self.maker = Some(Arc::new(Maker {
            admin: Session::new(admin),
            persons,
            readers,
        }));
        self
    }

    /// Checks, as the admin, that Kavita has every library `[readers]`
    /// names: `Ok(Err(name))` names the first it has not. `Ok(Ok(()))` when
    /// the bridge makes no one.
    pub(crate) async fn check_readers(&self) -> Result<Result<(), String>, kavita::Error> {
        let Some(maker) = &self.maker else {
            return Ok(Ok(()));
        };
        Ok(self
            .kavita
            .library_ids(&maker.admin, &maker.readers.libraries())
            .await?
            .map(|_| ()))
    }

    /// Kavita's version, asked as any one person, or as the admin when there
    /// is no one yet.
    pub(crate) async fn version(&self) -> Result<String, Fault> {
        let any = self.sessions.read().await.values().next().cloned();
        match (&any, &self.maker) {
            (Some(session), _) => self.kavita.version(session).await,
            (None, Some(maker)) => self.kavita.version(&maker.admin).await,
            (None, None) => return Err(Fault::new(Code::NoPerson, "no person has a key")),
        }
        .map_err(fault)
    }

    /// The session of the caller's person: their user made first, if they
    /// have none and the bridge may make one, or changed first, if what they
    /// may read is not what it should be now.
    pub(crate) async fn session(&self, caller: &Caller) -> Result<Arc<Session>, Fault> {
        let asker = Asker::of(caller)?;
        if let Some(session) = self.in_step(&asker).await {
            return Ok(session);
        }
        // On a task of its own, so a caller that gives up does not leave a
        // user half-made or half-changed: it goes on to the end.
        let people = self.clone();
        let person = asker.person().clone();
        tokio::spawn(async move { people.step(&asker).await })
            .await
            .map_err(|e| storage(format!("{person}'s place in the library: {e}")))?
    }

    /// `asker`'s session, if there is one and what its user may read is,
    /// as far as the bridge knows, what they are to read.
    async fn in_step(&self, asker: &Asker) -> Option<Arc<Session>> {
        let person = asker.person();
        let session = self.sessions.read().await.get(person)?.clone();
        let users = self.users.read().await;
        self.fits(users.get(person)?, asker.adult())
            .then_some(session)
    }

    /// Whether `user` is as an adult's, or a minor's, is to be.
    fn fits(&self, user: &User, adult: bool) -> bool {
        match (user, &self.maker) {
            (User::ByHand, _) => true,
            (User::Ours(given), Some(maker)) => {
                given.as_ref() == Some(&maker.readers.access(adult))
            }
            // No admin key to change them with, so what they were given
            // stays: an adult may read any of it, a minor only a minor's.
            (User::Ours(given), None) => {
                adult || given.as_ref().is_some_and(|given| !given.adult())
            }
        }
    }

    /// Makes `asker` a user, or brings the one they have in step. One at a
    /// time, so two first requests make one user.
    async fn step(&self, asker: &Asker) -> Result<Arc<Session>, Fault> {
        let _turn = self.turn.lock().await;
        if let Some(session) = self.in_step(asker).await {
            return Ok(session);
        }
        let person = asker.person();
        let session = self.sessions.read().await.get(person).cloned();
        let Some(session) = session else {
            return self.make(asker).await;
        };
        // Asked as the person, so it is about the key they are answered
        // with, whatever its user is called.
        let email = self.kavita.email(&session).await.map_err(fault)?;
        if !email.eq_ignore_ascii_case(&kavita::marker(person.as_str())) {
            self.note(person, User::ByHand).await;
            return Ok(session);
        }
        let Some(maker) = &self.maker else {
            return self.leave(asker, session).await;
        };
        let access = maker.readers.access(asker.adult());
        self.unsure(person).await?;
        let changed = self
            .kavita
            .give(&maker.admin, person.as_str(), &access)
            .await
            .map_err(|e| not_given(person, e))?;
        if changed {
            eprintln!(
                "kuri-pub-library: {person} now reads in Kavita as {}",
                what(&access)
            );
        }
        self.note(person, User::Ours(Some(access))).await;
        Ok(session)
    }

    /// Answers for a user the bridge made and, with no admin key, cannot
    /// change: an adult reads what they were given; a minor is refused,
    /// for all the bridge knows is that it may be an adult's.
    async fn leave(&self, asker: &Asker, session: Arc<Session>) -> Result<Arc<Session>, Fault> {
        let person = asker.person();
        if asker.adult() {
            let mut users = self.users.write().await;
            users.entry(person.clone()).or_insert(User::Ours(None));
            return Ok(session);
        }
        Err(Fault::new(
            Code::NoPerson,
            format!(
                "{person} is under age, and the bridge cannot see to it that they are given \
                 only what a minor is: it has no admin key"
            ),
        ))
    }

    /// Makes `asker`'s person a Kavita user, keeps their key and adds their
    /// session.
    async fn make(&self, asker: &Asker) -> Result<Arc<Session>, Fault> {
        let person = asker.person();
        let Some(maker) = &self.maker else {
            return Err(Fault::new(
                Code::NoPerson,
                format!("{person} has no place in the library"),
            ));
        };
        let access = maker.readers.access(asker.adult());
        // One whose key was taken out of the persons file may be in the
        // record still.
        self.unsure(person).await?;
        let key = self
            .kavita
            .make_user(&maker.admin, person.as_str(), &access, |key| {
                config::add_person(&maker.persons, person, key)
            })
            .await
            .map_err(|e| not_made(person, e))?;
        eprintln!(
            "kuri-pub-library: made {person} a reader in Kavita, as {}",
            what(&access)
        );
        let session = Arc::new(Session::new(key));
        let mut sessions = self.sessions.write().await;
        sessions.insert(person.clone(), session.clone());
        drop(sessions);
        self.note(person, User::Ours(Some(access))).await;
        Ok(session)
    }

    /// Forgets what `person` was given, in the record first, before it is
    /// changed. So whatever comes of the change, and wherever the bridge
    /// stops in it, nothing says a user was given what they may no longer
    /// have, and Kavita is asked about one of whom nothing is said. While the
    /// record cannot be written, nothing is changed.
    async fn unsure(&self, person: &Person) -> Result<(), Fault> {
        let mut users = self.users.write().await;
        let mut now = given(&users);
        if now.remove(person).is_none() {
            return Ok(());
        }
        if let Some(record) = &self.record
            && let Err(e) = config::write_given(record, &now)
        {
            eprintln!("kuri-pub-library: before changing what {person} is given: {e}");
            return Err(storage(format!(
                "what {person} may read is to change, and the bridge cannot write in its state"
            )));
        }
        users.insert(person.clone(), User::Ours(None));
        Ok(())
    }

    /// Notes whose `person`'s user is, and writes down what was given if
    /// that changed. The record says nothing of someone whose user was just
    /// changed ([`People::unsure`]), so one that cannot be written now costs
    /// only asking Kavita again after the next start: it is said, and is not
    /// an error.
    async fn note(&self, person: &Person, user: User) {
        let mut users = self.users.write().await;
        let before = given(&users);
        users.insert(person.clone(), user);
        let now = given(&users);
        drop(users);
        if let Some(record) = &self.record
            && now != before
            && let Err(e) = config::write_given(record, &now)
        {
            eprintln!("kuri-pub-library: writing down what {person} was given: {e}");
        }
    }
}

/// What each of `users` was last given, where that is known.
fn given(users: &BTreeMap<Person, User>) -> Given {
    users
        .iter()
        .filter_map(|(person, user)| match user {
            User::Ours(Some(access)) => Some((person.clone(), access.clone())),
            _ => None,
        })
        .collect()
}

/// Whose `access` is, in a word.
fn what(access: &Access) -> &'static str {
    if access.adult() {
        "an adult"
    } else {
        "a minor"
    }
}

/// Why `person` was not made a user, as they are told it.
fn not_made(person: &Person, e: MakeError) -> Fault {
    let detail = match e {
        MakeError::Taken => {
            "its server already has a user by that name: that user's key goes into the \
             bridge's persons by hand"
                .to_owned()
        }
        MakeError::NoLibrary(name) => format!(
            "the bridge is to give them the library {name:?}, and its server has none by \
             that name"
        ),
        MakeError::Failed(kavita::Error::Refused) => {
            "the library's server does not take the bridge's admin key to make one".to_owned()
        }
        MakeError::Failed(e) => {
            return storage(format!("making {person} a place in the library: {e}"));
        }
    };
    Fault::new(
        Code::NoPerson,
        format!("{person} has no place in the library, and {detail}"),
    )
}

/// Why what `person` may read was not brought in step, as they are told it.
fn not_given(person: &Person, e: GiveError) -> Fault {
    let detail = match e {
        GiveError::Admin => {
            "they are under age, and their user there is an admin, who reads everything".to_owned()
        }
        GiveError::NoLibrary(name) => {
            format!("it has no library named {name:?} to give them")
        }
        GiveError::Failed(kavita::Error::Refused) => {
            "it does not take the bridge's admin key".to_owned()
        }
        GiveError::Failed(e) => {
            return storage(format!("changing what {person} may read: {e}"));
        }
    };
    Fault::new(
        Code::NoPerson,
        format!("what {person} may read cannot be changed on the library's server: {detail}"),
    )
}
