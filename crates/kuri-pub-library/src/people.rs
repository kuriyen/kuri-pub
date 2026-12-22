//! The persons the bridge answers, and the Kavita user behind each
//! (docs/library.md, "Who reads").
//!
//! A person is answered as the Kavita user whose key the bridge has for
//! them. A user the bridge made is kept in step: they may read what the
//! rules give an adult, or a minor, whichever the household says the person
//! is now. So before a request is answered, a user last given anything else
//! is changed in Kavita, and if that cannot be done the request is refused. A
//! user made in Kavita by hand is an admin's to keep, and is left as they
//! are.
//!
//! Whether they are an adult every request says anew. What the last one that
//! came says holds for all of the person's that are not answered yet: it is
//! the newer word.
//!
//! **No answer is of two minds.** What a request is answered is several
//! things asked of Kavita, one after another, and a user may be changed
//! between two of them. So a request that is under way when its
//! person's user changes is not answered with what it has: it begins again,
//! and is answered by what is so then ([`People::reading`]).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kuri_link::{Caller, Person};
use kuri_pub::{Code, Fault};
use tokio::sync::watch;

use crate::admin::Admin;
use crate::asker::Asker;
use crate::config::{self, Given, Persons};
use crate::kavita::{self, Access, GiveError, Kavita, MakeError, Session};
use crate::rules::Rulebook;
use crate::service::{fault, storage};
use crate::state::Files;

/// How often a request begins again before it is refused instead.
pub(crate) const TRIES: u32 = 5;

/// The persons the bridge answers.
#[derive(Clone)]
pub(crate) struct People {
    kavita: Kavita,
    /// How a user is made or changed, once there is one.
    pub(crate) admin: Arc<Admin>,
    /// Who reads what.
    pub(crate) rules: Arc<Rulebook>,
    /// Where what follows is written down, if anywhere.
    files: Option<Files>,
    /// Each person's session, for those the bridge has a key for.
    sessions: Arc<Mutex<BTreeMap<Person, Arc<Session>>>>,
    /// Whose each person's user is. No entry: not looked at yet.
    users: Arc<Mutex<BTreeMap<Person, User>>>,
    /// How each person's requests hear of what changes for them.
    places: Arc<Mutex<BTreeMap<Person, Arc<Place>>>>,
    /// Held while a user is looked at, made or changed.
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// Whose a person's Kavita user is.
enum User {
    /// Made by hand: an admin's to keep.
    ByHand,
    /// Made by the bridge, and last given this, if that is known.
    Ours(Option<Access>),
}

/// What is so of a person, and what has changed for them since the bridge
/// started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Now {
    /// Whether the last request that came for them says that they are an
    /// adult. What it says is newer than what one that came before it says.
    adult: bool,
    /// How often what they may read was about to change.
    changes: u64,
    /// Whether it changes at this moment.
    changing: bool,
}

/// A person's place: what their requests watch.
#[derive(Debug, Default)]
struct Place(watch::Sender<Now>);

impl Place {
    /// Tells the requests under way that what they may read changes, and
    /// keeps new ones waiting until it has.
    fn changing(&self) -> Changing<'_> {
        self.0.send_modify(|now| {
            now.changes += 1;
            now.changing = true;
        });
        Changing(self)
    }

    /// Tells them that it may have changed.
    fn changed(&self) {
        self.0.send_modify(|now| now.changes += 1);
    }
}

/// A change to a person's user under way; over when this goes, however it
/// went.
struct Changing<'a>(&'a Place);

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        self.0.0.send_modify(|now| now.changing = false);
    }
}

/// Someone who asks.
#[derive(Clone)]
pub(crate) struct Asked {
    person: Person,
    place: Arc<Place>,
}

/// A request that is answered as `session`'s user, for as long as what they
/// may read stays what it was when it began.
pub(crate) struct Reading {
    pub(crate) session: Arc<Session>,
    place: Arc<Place>,
    changes: u64,
}

impl Reading {
    /// Whether what the user may read is about to change, or has.
    pub(crate) fn is_over(&self) -> bool {
        self.place.0.borrow().changes != self.changes
    }
}

impl People {
    /// The persons whose keys are `persons`, on `kavita`, of whom nothing is
    /// written down and to whom no one is added.
    pub(crate) fn new(kavita: Kavita, persons: Persons) -> People {
        let admin = Admin::open(kavita.clone(), None).expect("no file to read");
        People::with(kavita, persons, admin, Rulebook::default())
    }

    /// The persons in `files`, on `kavita`.
    pub(crate) fn open(kavita: Kavita, files: Files) -> Result<People, String> {
        let persons = if files.persons.exists() {
            config::read_persons(&files.persons)?
        } else {
            Persons::new()
        };
        // Only a record: without it, Kavita is asked what each person has.
        let given = config::read_given(&files.given).unwrap_or_else(|e| {
            eprintln!("kuri-pub-library: {e}: asking Kavita again what each person was given");
            Given::new()
        });
        let admin = Admin::open(kavita.clone(), Some(files.clone()))?;
        let rules = Rulebook::open(files.rules.clone())?;
        let mut people = People::with(kavita, persons, admin, rules);
        let users = given
            .into_iter()
            .map(|(person, access)| (person, User::Ours(Some(access))))
            .collect();
        people.users = Arc::new(Mutex::new(users));
        people.files = Some(files);
        Ok(people)
    }

    fn with(kavita: Kavita, persons: Persons, admin: Admin, rules: Rulebook) -> People {
        let sessions = persons
            .into_iter()
            .map(|(person, key)| (person, Arc::new(Session::new(key))))
            .collect();
        People {
            kavita,
            admin: Arc::new(admin),
            rules: Arc::new(rules),
            files: None,
            sessions: Arc::new(Mutex::new(sessions)),
            users: Arc::default(),
            places: Arc::default(),
            turn: Arc::default(),
        }
    }

    /// Who has a key.
    pub(crate) fn names(&self) -> Vec<Person> {
        locked(&self.sessions).keys().cloned().collect()
    }

    /// Any one person's session.
    pub(crate) fn anyone(&self) -> Option<Arc<Session>> {
        locked(&self.sessions).values().next().cloned()
    }

    /// `person`'s place, made if this is the first there is of them.
    fn place(&self, person: &Person) -> Arc<Place> {
        locked(&self.places)
            .entry(person.clone())
            .or_default()
            .clone()
    }

    /// Tells every request under way that who reads what may have changed.
    pub(crate) fn rules_changed(&self) {
        let places = locked(&self.places);
        places.values().for_each(|place| place.changed());
    }

    /// Forgets what anyone was given while it named the library `name`, which
    /// is not there any more: another is about to be made under that name, and
    /// whoever was given the old one was not given that. What each was given
    /// is known by name, so without this it would seem to be the same.
    pub(crate) async fn is_gone(&self, name: &str) -> Result<(), Fault> {
        let _turn = self.turn.lock().await;
        let given = given(&locked(&self.users));
        let had = |access: &Access| access.libraries.iter().any(|had| had == name);
        for (person, _) in given.iter().filter(|(_, access)| had(access)) {
            self.unsure(person)?;
        }
        Ok(())
    }

    /// Who asks, noted before anything is done for them.
    pub(crate) fn asked(&self, caller: &Caller) -> Result<Asked, Fault> {
        let asker = Asker::of(caller)?;
        let place = self.place(asker.person());
        place.0.send_modify(|now| now.adult = asker.adult());
        Ok(Asked {
            person: asker.person().clone(),
            place,
        })
    }

    /// The caller's person as a reader: their user made first, if they have
    /// none and the bridge may make one, or changed first, if what they may
    /// read is not what it should be now.
    pub(crate) async fn reading(&self, asked: &Asked) -> Result<Reading, Fault> {
        for _ in 0..TRIES {
            // Counted before anything is looked at, so that nothing changes
            // unseen after it was.
            let mut now = asked.place.0.subscribe();
            let begun = now.wait_for(|now| !now.changing).await;
            let begun = *begun.expect("the sender is in the person's place");
            if let Some(session) = self.in_step(&asked.person, begun.adult) {
                return Ok(Reading {
                    session,
                    place: asked.place.clone(),
                    changes: begun.changes,
                });
            }
            // On a task of its own, so a caller that gives up does not leave a
            // user half-made or half-changed: it goes on to the end.
            let (people, asked) = (self.clone(), asked.clone());
            let person = asked.person.clone();
            tokio::spawn(async move { people.step(&asked).await })
                .await
                .map_err(|e| storage(format!("{person}'s place in the library: {e}")))??;
        }
        Err(asked.unsettled())
    }

    /// `person`'s session, if there is one and what its user may read is,
    /// as far as the bridge knows, what an adult or a minor is to read.
    fn in_step(&self, person: &Person, adult: bool) -> Option<Arc<Session>> {
        let session = locked(&self.sessions).get(person)?.clone();
        let users = locked(&self.users);
        self.fits(users.get(person)?, adult).then_some(session)
    }

    /// Whether `user` is as an adult's, or a minor's, is to be.
    fn fits(&self, user: &User, adult: bool) -> bool {
        match (user, self.admin.known()) {
            (User::ByHand, _) => true,
            (User::Ours(given), Some(_)) => given.as_ref() == Some(&self.rules.now().access(adult)),
            // No admin to change them as, so what they were given stays: an
            // adult may read any of it, a minor only a minor's.
            (User::Ours(given), None) => {
                adult || given.as_ref().is_some_and(|given| !given.adult())
            }
        }
    }

    /// Makes the one who asks a user, or brings the one they have in step.
    /// One at a time, so two first requests make one user.
    async fn step(&self, asked: &Asked) -> Result<(), Fault> {
        let _turn = self.turn.lock().await;
        let adult = asked.place.0.borrow().adult;
        let person = &asked.person;
        if self.in_step(person, adult).is_some() {
            return Ok(());
        }
        let session = locked(&self.sessions).get(person).cloned();
        let Some(session) = session else {
            return self.make(asked, adult).await;
        };
        // Asked as the person, so it is about the key they are answered
        // with, whatever its user is called.
        if !self.made_here(person, &session).await? {
            self.note(person, User::ByHand);
            return Ok(());
        }
        let Some(admin) = self.admin.known() else {
            return self.leave(person, adult);
        };
        let _changing = asked.place.changing();
        let access = self.rules.now().access(adult);
        self.unsure(person)?;
        let changed = self
            .kavita
            .give(&admin, person.as_str(), &access)
            .await
            .map_err(|e| not_given(person, e))?;
        if changed {
            eprintln!(
                "kuri-pub-library: {person} now reads in Kavita as {}",
                what(&access)
            );
        }
        self.note(person, User::Ours(Some(access)));
        Ok(())
    }

    /// Whether the user `session` is of is the one the bridge made for
    /// `person`.
    async fn made_here(&self, person: &Person, session: &Session) -> Result<bool, Fault> {
        let email = self.kavita.email(session).await.map_err(fault)?;
        Ok(is_marker(&email, person))
    }

    /// Answers for a user the bridge made and, with no admin key, cannot
    /// change: an adult reads what they were given; a minor is refused,
    /// for all the bridge knows is that it may be an adult's.
    fn leave(&self, person: &Person, adult: bool) -> Result<(), Fault> {
        if adult {
            let mut users = locked(&self.users);
            users.entry(person.clone()).or_insert(User::Ours(None));
            return Ok(());
        }
        Err(Fault::new(
            Code::NoPerson,
            format!(
                "{person} is under age, and the bridge cannot see to it that they are given \
                 only what a minor is: it has no admin key"
            ),
        ))
    }

    /// Makes the person who asks a Kavita user, keeps their key and adds
    /// their session.
    async fn make(&self, asked: &Asked, adult: bool) -> Result<(), Fault> {
        let person = &asked.person;
        let (Some(admin), Some(files)) = (self.admin.known(), &self.files) else {
            return Err(Fault::new(
                Code::NoPerson,
                format!("{person} has no place in the library"),
            ));
        };
        let _changing = asked.place.changing();
        let access = self.rules.now().access(adult);
        // One whose key was taken out of the persons file may be in the
        // record still.
        self.unsure(person)?;
        let key = self
            .kavita
            .make_user(&admin, person.as_str(), &access, |key| {
                config::add_person(&files.persons, person, key)
            })
            .await
            .map_err(|e| not_made(person, e))?;
        eprintln!(
            "kuri-pub-library: made {person} a reader in Kavita, as {}",
            what(&access)
        );
        let session = Arc::new(Session::new(key));
        locked(&self.sessions).insert(person.clone(), session);
        self.note(person, User::Ours(Some(access)));
        Ok(())
    }

    /// Forgets what `person` was given, in the record first, before it is
    /// changed. So whatever comes of the change, and wherever the bridge
    /// stops in it, nothing says a user was given what they may no longer
    /// have, and Kavita is asked about one of whom nothing is said. While the
    /// record cannot be written, nothing is changed.
    fn unsure(&self, person: &Person) -> Result<(), Fault> {
        let mut users = locked(&self.users);
        let mut now = given(&users);
        if now.remove(person).is_none() {
            return Ok(());
        }
        if let Some(files) = &self.files
            && let Err(e) = config::write_given(&files.given, &now)
        {
            eprintln!("kuri-pub-library: before changing what {person} is given: {e}");
            return Err(storage(format!(
                "what {person} may read is to change, and the bridge cannot write in its state"
            )));
        }
        users.insert(person.clone(), User::Ours(None));
        Ok(())
    }

    /// Notes that the user of the person `name` was made by hand, without
    /// asking Kavita.
    #[cfg(test)]
    pub(crate) fn left_alone(&self, name: &str) {
        let person = Person::new(name).unwrap();
        locked(&self.users).insert(person, User::ByHand);
    }

    /// Notes whose `person`'s user is, and writes down what was given if
    /// that changed. The record says nothing of someone whose user was just
    /// changed ([`People::unsure`]), so one that cannot be written now costs
    /// only asking Kavita again after the next start: it is said, and is not
    /// an error.
    fn note(&self, person: &Person, user: User) {
        let mut users = locked(&self.users);
        let before = given(&users);
        users.insert(person.clone(), user);
        let now = given(&users);
        drop(users);
        if let Some(files) = &self.files
            && now != before
            && let Err(e) = config::write_given(&files.given, &now)
        {
            eprintln!("kuri-pub-library: writing down what {person} was given: {e}");
        }
    }
}

impl Asked {
    /// What it is told if it began again too often.
    pub(crate) fn unsettled(&self) -> Fault {
        storage(format!(
            "what {} may read changed again and again while this was asked",
            self.person
        ))
    }
}

/// What `mutex` holds. None of it is ever half-changed, so a panic elsewhere
/// that poisoned it left it as good as before.
pub(crate) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `email` is the one the bridge gives the user it makes for
/// `person`.
fn is_marker(email: &str, person: &Person) -> bool {
    email.eq_ignore_ascii_case(&kavita::marker(person.as_str()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use kuri_link::{Origin, Value};
    use std::time::Duration;

    /// While what someone may read changes, no request of theirs begins; and
    /// one that began before is over.
    #[tokio::test]
    async fn no_one_reads_while_they_are_changed() {
        let persons = config::parse_persons("ana ANA-KEY\n").unwrap();
        let nowhere = Kavita::new("http://127.0.0.1:1").unwrap();
        let people = People::new(nowhere, persons);
        let ana = Person::new("ana").unwrap();
        people.left_alone("ana");
        let text = |s: &str| Value::Text(s.into());
        let caller = Caller {
            origin: Origin::InProcess,
            claims: Value::Map(vec![
                (text("person"), text("ana")),
                (text("household"), Value::Bool(true)),
            ]),
        };
        let asked = people.asked(&caller).unwrap();
        let before = people.reading(&asked).await.unwrap();
        assert!(!before.is_over());

        let place = people.place(&ana);
        let changing = place.changing();
        assert!(before.is_over());
        let mut begins = std::pin::pin!(people.reading(&asked));
        let waited = tokio::time::timeout(Duration::from_millis(50), &mut begins);
        assert!(waited.await.is_err(), "it did not wait");
        drop(changing);
        assert!(!begins.await.unwrap().is_over());
    }
}
