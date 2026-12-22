//! Which services have yet to forget whom.
//!
//! When a person loses a service, setup asks that service to `forget` them,
//! and keeps asking until it answers. Until it has, the person is not given
//! that service again, whatever later changes say: a `forget` still on its
//! way must not take away what a later change gave back.
//!
//! [`Forgets`] is setup's account of this. It follows kuri-dot's log one
//! change at a time, never from one state to a later one: a service taken
//! back and given again between two looks was still taken back, and what the
//! service kept of the person still goes. It is kept on disk after each
//! change and each answer, so a restart goes on where it stopped.
//!
//! A `forget` carries the number of the change it is owed for, and a service
//! that has answered that number for that person, or a later one, answers
//! again without doing anything. So one that setup gave up waiting for, and
//! that arrives late, does nothing either.
//!
//! See `docs/setup.md`, "The household".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::grants::Holder;

/// One service to be asked to forget one person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forget {
    /// The service's name.
    pub service: String,
    /// The person's name.
    pub person: String,
    /// The number of the change that took the service from them.
    pub number: u64,
}

/// A change that does not follow the last one taken in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfOrder {
    /// The last number taken in.
    pub through: u64,
    /// The number given.
    pub number: u64,
}

impl fmt::Display for OutOfOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "change {} does not follow {}", self.number, self.through)
    }
}

impl std::error::Error for OutOfOrder {}

/// Which services know whom, and which have yet to forget whom.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Forgets {
    /// The last change taken in.
    through: u64,
    /// The persons in the household after it.
    persons: BTreeSet<String>,
    /// By service the home ran after it, the persons who had been given it,
    /// kept from it or not.
    given: BTreeMap<String, BTreeSet<String>>,
    /// By service, the persons who have it, or had it and are not forgotten:
    /// those it may keep something of. A service the home stops running
    /// stays, since it may be run again with what it kept.
    known: BTreeMap<String, BTreeSet<String>>,
    /// By service, the persons it has yet to forget, each with the number of
    /// the change that took it from them. One given it again and losing it
    /// once more in the meantime had none of it in between, so the first
    /// number stands and one `forget` answers for both.
    owed: BTreeMap<String, BTreeMap<String, u64>>,
}

impl Forgets {
    /// The last change taken in; `0` before the first.
    pub fn through(&self) -> u64 {
        self.through
    }

    /// Takes in change `number`, after which the household is `persons` and
    /// the home runs `running`. Of a [`Holder`], what it is still kept from
    /// is not read: that is this account's to say.
    pub fn take(
        &mut self,
        number: u64,
        persons: &BTreeMap<String, Holder>,
        running: &BTreeSet<String>,
    ) -> Result<(), OutOfOrder> {
        if self.through.checked_add(1) != Some(number) {
            return Err(OutOfOrder {
                through: self.through,
                number,
            });
        }
        self.given.clear();
        for service in running {
            let known = self.known.entry(service.clone()).or_default();
            // Someone removed is forgotten everywhere, had they the service
            // or not.
            known.extend(
                self.persons
                    .iter()
                    .filter(|p| !persons.contains_key(*p))
                    .cloned(),
            );
            let owed = self.owed.entry(service.clone()).or_default();
            for person in known.iter() {
                let has = persons.get(person).is_some_and(|h| h.was_given(service));
                if !has {
                    owed.entry(person.clone()).or_insert(number);
                }
            }
            let given: BTreeSet<String> = persons
                .iter()
                .filter(|(_, holder)| holder.was_given(service))
                .map(|(person, _)| person.clone())
                .collect();
            known.extend(given.iter().cloned());
            self.given.insert(service.clone(), given);
        }
        self.persons = persons.keys().cloned().collect();
        self.through = number;
        Ok(())
    }

    /// The services `person` is kept from until each has forgotten them:
    /// their [`Holder::withheld`].
    pub fn withheld(&self, person: &str) -> BTreeSet<String> {
        self.owed
            .iter()
            .filter(|(_, persons)| persons.contains_key(person))
            .map(|(service, _)| service.clone())
            .collect()
    }

    /// What to ask now, of the services the home runs, once the gateway has
    /// been brought to change `gateway`. A `forget` waits for the gateway:
    /// asked before the person's devices are narrowed, their next request
    /// could have the service know them again.
    pub fn due(&self, gateway: u64) -> Vec<Forget> {
        self.owed
            .iter()
            .filter(|(service, _)| self.given.contains_key(*service))
            .flat_map(|(service, persons)| {
                persons.iter().map(|(person, number)| Forget {
                    service: service.clone(),
                    person: person.clone(),
                    number: *number,
                })
            })
            .filter(|f| f.number <= gateway)
            .collect()
    }

    /// `forget` was answered. Whether it was still owed: an answer to one
    /// asked before the account moved on changes nothing.
    pub fn answered(&mut self, forget: &Forget) -> bool {
        let Some(owed) = self.owed.get_mut(&forget.service) else {
            return false;
        };
        if owed.get(&forget.person) != Some(&forget.number) {
            return false;
        }
        owed.remove(&forget.person);
        // Given back while the answer was awaited: from now on they have it,
        // and the service may come to know them again.
        let has = (self.given.get(&forget.service)).is_some_and(|g| g.contains(&forget.person));
        if !has && let Some(known) = self.known.get_mut(&forget.service) {
            known.remove(&forget.person);
        }
        true
    }

    /// Whether change `number` may be shown to the owner as done, with the
    /// gateway brought to change `gateway`.
    pub fn done(&self, number: u64, gateway: u64) -> bool {
        number <= self.through
            && number <= gateway
            && self.due(gateway).iter().all(|f| f.number > number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A household as a test writes it: each person `NAME` or `NAME*` for an
    /// owner, with the services given by name after a colon.
    struct Home {
        account: Forgets,
        number: u64,
    }

    impl Home {
        fn new() -> Home {
            Home {
                account: Forgets::default(),
                number: 0,
            }
        }

        fn change(&mut self, persons: &[&str], running: &[&str]) -> u64 {
            let persons = persons
                .iter()
                .map(|p| {
                    let (name, given) = p.split_once(':').unwrap_or((p, ""));
                    let holder = Holder {
                        owner: name.ends_with('*'),
                        given: given.split_terminator(',').map(str::to_owned).collect(),
                        withheld: BTreeSet::new(),
                    };
                    (name.trim_end_matches('*').to_owned(), holder)
                })
                .collect();
            let running = running.iter().map(|s| s.to_string()).collect();
            self.number += 1;
            self.account.take(self.number, &persons, &running).unwrap();
            self.number
        }

        /// What is due with the gateway up to date, as `SERVICE PERSON NUMBER`.
        fn due(&self) -> Vec<String> {
            let due = self.account.due(self.number).into_iter();
            due.map(|f| format!("{} {} {}", f.service, f.person, f.number))
                .collect()
        }

        fn answer(&mut self, service: &str, person: &str, number: u64) -> bool {
            self.account.answered(&Forget {
                service: service.into(),
                person: person.into(),
                number,
            })
        }
    }

    #[test]
    fn a_service_taken_back_is_owed_until_it_answers() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library", "drive"]);
        assert!(home.due().is_empty());
        let taken = home.change(&["ana*", "bo"], &["library", "drive"]);
        assert_eq!(home.due(), ["library bo 2"]);
        assert!(!home.account.done(taken, taken));
        assert!(home.answer("library", "bo", taken));
        assert!(home.due().is_empty() && home.account.done(taken, taken));
        assert!(
            !home.answer("library", "bo", taken),
            "answered once already"
        );
    }

    #[test]
    fn nothing_is_asked_before_the_gateway_has_the_change() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let taken = home.change(&["ana*", "bo"], &["library"]);
        assert!(home.account.due(taken - 1).is_empty());
        assert!(!home.account.done(taken, taken - 1));
        assert_eq!(home.account.due(taken).len(), 1);
    }

    #[test]
    fn what_is_given_back_waits_for_the_forget_before_it() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let taken = home.change(&["ana*", "bo"], &["library"]);
        let back = home.change(&["ana*", "bo:library"], &["library"]);
        assert_eq!(home.account.withheld("bo"), ["library".to_owned()].into());
        assert!(!home.account.done(back, back));
        home.answer("library", "bo", taken);
        assert!(home.account.withheld("bo").is_empty());
        assert!(home.account.done(back, back));
        // They have it again, so taking it again is owed again, by its own
        // number, and an answer to the first says nothing of it.
        let again = home.change(&["ana*", "bo"], &["library"]);
        assert_eq!(home.due(), [format!("library bo {again}")]);
        assert!(!home.answer("library", "bo", taken));
        assert!(!home.account.done(again, again));
    }

    #[test]
    fn who_stops_being_an_owner_keeps_what_was_given_by_name() {
        let mut home = Home::new();
        home.change(&["ana*", "bo*:drive"], &["library", "drive"]);
        home.change(&["ana*", "bo:drive"], &["library", "drive"]);
        assert_eq!(home.due(), ["library bo 2"]);
    }

    #[test]
    fn someone_removed_is_forgotten_by_every_service() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library", "drive"]);
        home.change(&["ana*"], &["library", "drive"]);
        assert_eq!(home.due(), ["drive bo 2", "library bo 2"]);
    }

    /// A service stopped cannot be asked, and holds up nothing. Run again,
    /// it is asked about those who lost it meanwhile, and only them.
    #[test]
    fn a_service_run_again_forgets_who_lost_it_meanwhile() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let stopped = home.change(&["ana*", "bo"], &[]);
        assert!(home.due().is_empty() && home.account.done(stopped, stopped));
        home.change(&["ana*"], &[]);
        home.change(&["ana*"], &["library"]);
        assert_eq!(home.due(), ["library bo 4"]);
    }

    #[test]
    fn a_service_stopped_while_it_owes_is_not_asked_until_it_runs() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        home.change(&["ana*", "bo"], &["library"]);
        let stopped = home.change(&["ana*", "bo"], &[]);
        assert!(home.due().is_empty() && home.account.done(stopped, stopped));
        home.change(&["ana*", "bo"], &["library"]);
        assert_eq!(home.due(), ["library bo 2"]);
    }

    /// A change that has nothing to do with it leaves what is owed as it
    /// was, so an answer on its way still counts.
    #[test]
    fn a_later_change_does_not_renumber_what_is_owed() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let taken = home.change(&["ana*", "bo"], &["library"]);
        home.change(&["ana*", "bo", "cy"], &["library"]);
        assert_eq!(home.due(), ["library bo 2"]);
        assert!(home.answer("library", "bo", taken));
    }

    #[test]
    fn changes_are_taken_one_after_another() {
        let mut home = Home::new();
        home.change(&["ana*"], &[]);
        for number in [0, 1, 3] {
            let refused = home
                .account
                .take(number, &BTreeMap::new(), &BTreeSet::new());
            assert_eq!(refused, Err(OutOfOrder { through: 1, number }));
        }
        assert_eq!(home.account.through(), 1);
    }
}
