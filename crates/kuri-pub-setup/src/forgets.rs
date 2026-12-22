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
//! A `forget` carries the number of the last change that took the service
//! from the person, and a service that has answered that number for that
//! person, or a later one, answers again without doing anything. So one that
//! setup gave up waiting for, and that arrives late, does nothing either.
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
    /// The number of the last change that took the service from them.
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
    /// By service, the persons it has yet to forget.
    owed: BTreeMap<String, BTreeMap<String, Owed>>,
}

/// What a service owes about one person. One given it again and losing it
/// once more in the meantime is one debt, and one `forget` settles it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owed {
    /// The first change that took it from them. None from it on is done.
    first: u64,
    /// The last that did, by which the service is asked. It may have
    /// answered an earlier one before setup stopped, with the answer lost,
    /// and have come to know them again since. Asked by that number, it
    /// would do nothing.
    last: u64,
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
        let before = std::mem::take(&mut self.given);
        for service in running {
            // Of one that did not run, who had it when it stopped is not
            // known any more.
            let had = |person: &String| before.get(service).is_none_or(|g| g.contains(person));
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
                if has {
                    continue;
                }
                let new = Owed {
                    first: number,
                    last: number,
                };
                let owed = owed.entry(person.clone()).or_insert(new);
                if had(person) {
                    owed.last = number;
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
        let forgets = self.of_running().map(|(service, person, owed)| Forget {
            service: service.clone(),
            person: person.clone(),
            number: owed.last,
        });
        forgets.filter(|f| f.number <= gateway).collect()
    }

    /// What the services the home runs owe, and about whom.
    fn of_running(&self) -> impl Iterator<Item = (&String, &String, &Owed)> {
        let running = (self.owed.iter()).filter(|(service, _)| self.given.contains_key(*service));
        running.flat_map(|(service, persons)| {
            let persons = persons.iter();
            persons.map(move |(person, owed)| (service, person, owed))
        })
    }

    /// `forget` was answered. Whether that settles what was owed: an answer
    /// to one asked before the account moved on changes nothing. One that was
    /// asked for a later change than this account owes covers it.
    pub fn answered(&mut self, forget: &Forget) -> bool {
        let Some(owed) = self.owed.get_mut(&forget.service) else {
            return false;
        };
        let last = owed.get(&forget.person).map(|owed| owed.last);
        if last.is_none_or(|last| last > forget.number) {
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

    /// The last change that may be shown to the owner as done, with the
    /// gateway brought to change `gateway`; every one before it may as well.
    /// `0` for none.
    pub fn done(&self, gateway: u64) -> u64 {
        let brought = self.through.min(gateway);
        let first = self.of_running().map(|(_, _, owed)| owed.first).min();
        first.map_or(brought, |first| brought.min(first.saturating_sub(1)))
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

        /// The last change that is done, with the gateway up to date.
        fn done(&self) -> u64 {
            self.account.done(self.number)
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
        assert_eq!(home.done(), taken - 1);
        assert!(home.answer("library", "bo", taken));
        assert!(home.due().is_empty() && home.done() == taken);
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
        assert_eq!(home.account.done(taken - 1), taken - 1);
        assert_eq!(home.account.due(taken).len(), 1);
    }

    #[test]
    fn what_is_given_back_waits_for_the_forget_before_it() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let taken = home.change(&["ana*", "bo"], &["library"]);
        let back = home.change(&["ana*", "bo:library"], &["library"]);
        assert_eq!(home.account.withheld("bo"), ["library".to_owned()].into());
        assert_eq!(home.done(), taken - 1);
        home.answer("library", "bo", taken);
        assert!(home.account.withheld("bo").is_empty());
        assert_eq!(home.done(), back);
        // They have it again, so taking it again is owed again, by its own
        // number, and an answer to the first says nothing of it.
        let again = home.change(&["ana*", "bo"], &["library"]);
        assert_eq!(home.due(), [format!("library bo {again}")]);
        assert!(!home.answer("library", "bo", taken));
        assert_eq!(home.done(), back);
    }

    /// Setup stopped after the service had answered, before it had kept the
    /// answer, and with the person given the service again: the service may
    /// know them again, and would not do anything for the number it has
    /// answered.
    #[test]
    fn what_was_lost_twice_is_asked_by_the_last_number() {
        let mut home = Home::new();
        home.change(&["ana*", "bo:library"], &["library"]);
        let first = home.change(&["ana*", "bo"], &["library"]);
        home.change(&["ana*", "bo:library"], &["library"]);
        let last = home.change(&["ana*", "bo"], &["library"]);
        assert_eq!(home.due(), [format!("library bo {last}")]);
        assert_eq!(home.done(), first - 1);
        assert!(home.account.due(last - 1).is_empty(), "nor before");
        assert!(!home.answer("library", "bo", first));
        assert_eq!(home.done(), first - 1);
        assert!(home.answer("library", "bo", last));
        assert_eq!(home.done(), last);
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
        assert!(home.due().is_empty() && home.done() == stopped);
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
        assert!(home.due().is_empty() && home.done() == stopped);
        home.change(&["ana*", "bo"], &["library"]);
        assert_eq!(home.due(), ["library bo 4"]);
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
