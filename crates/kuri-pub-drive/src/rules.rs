//! One place: which folder it is, and who reads it and changes it, as the
//! home's owners said (docs/drive.md, "Places").

use kuri_link::Person;
use kuri_pub::drive::{Group, MAX_PERSONS, PlaceKind, Who, check_place_name};
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};

use crate::asker::Asker;

/// A place, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The id a request names it by, which no other place ever has.
    pub place: String,
    /// The number of its last change.
    pub changed: u64,
    /// What the front shows.
    pub name: String,
    /// Which app opens what is inside.
    pub kind: PlaceKind,
    /// The root its folder is in.
    pub root: String,
    /// Its folder, from the root.
    pub dir: String,
    /// Whether it is each person's own: a folder for each in this one.
    pub each: bool,
    /// Who reads it, besides those who change it.
    pub read: Who,
    /// Who changes it.
    pub write: Who,
}

impl Rule {
    /// Whether `asker` may read it.
    pub fn may_read(&self, asker: &Asker) -> bool {
        takes_in(&self.read, asker) || self.may_write(asker)
    }

    /// Whether `asker` may change it.
    pub fn may_write(&self, asker: &Asker) -> bool {
        takes_in(&self.write, asker)
    }

    /// Whether no one may change it, so that the drive only ever reads it.
    pub fn is_only_read(&self) -> bool {
        self.write.group == Group::Nobody
    }

    /// Its tag, as its owners see it.
    pub fn tag(&self) -> String {
        self.changed.to_string()
    }
}

/// Whether `who` takes in `asker`. The home's owners are in every group but
/// nobody: they say who is in it.
fn takes_in(who: &Who, asker: &Asker) -> bool {
    let group = match who.group {
        Group::Nobody | Group::Other => return false,
        Group::Owners => false,
        Group::Adults => asker.adult(),
        Group::Everyone => true,
    };
    group || asker.owner() || who.persons.iter().any(|p| p == asker.person())
}

fn bad(why: impl Into<String>) -> Fault {
    Fault::new(Code::BadName, why)
}

/// Refuses a name no place may have.
pub fn check_name(name: &str) -> Result<(), Fault> {
    check_place_name(name).map_err(bad)
}

/// `who` as it is kept, each person once: refused if it names no one that
/// could be, or says nobody of someone. `reads` if it is who reads a place.
pub fn checked(mut who: Who, reads: bool) -> Result<Who, Fault> {
    match who.group {
        Group::Other => return Err(bad("this drive knows no such group")),
        Group::Nobody if reads => return Err(bad("a place no one reads is none: remove it")),
        Group::Nobody if !who.persons.is_empty() => {
            return Err(bad("nobody and these persons is not a group"));
        }
        _ => {}
    }
    let mut seen = std::collections::BTreeSet::new();
    who.persons.retain(|person| seen.insert(person.clone()));
    if who.persons.len() > MAX_PERSONS {
        return Err(Fault::new(
            Code::TooLarge,
            format!(
                "{} persons in one list, over {MAX_PERSONS}",
                who.persons.len()
            ),
        ));
    }
    for person in &who.persons {
        Person::new(person.as_str()).map_err(|e| bad(e.to_string()))?;
    }
    Ok(who)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(group: Group, persons: &[&str]) -> Who {
        Who {
            group,
            persons: persons.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    fn rule(read: Who, write: Who) -> Rule {
        Rule {
            place: "1".into(),
            changed: 1,
            name: "A".into(),
            kind: PlaceKind::Files,
            root: "/srv".into(),
            dir: "a".into(),
            each: false,
            read,
            write,
        }
    }

    #[test]
    fn a_group_is_who_the_household_says_and_the_owners() {
        let owner = Asker::known("di", true).an_owner();
        // By hand someone may be said to be both.
        let young_owner = Asker::known("ed", false).an_owner();
        let (adult, minor) = (Asker::known("ana", true), Asker::known("bo", false));
        let all = [&owner, &young_owner, &adult, &minor];
        for (who, in_it) in [
            (who(Group::Nobody, &[]), [false, false, false, false]),
            (who(Group::Other, &["bo"]), [false, false, false, false]),
            (who(Group::Owners, &[]), [true, true, false, false]),
            (who(Group::Owners, &["bo"]), [true, true, false, true]),
            (who(Group::Adults, &[]), [true, true, true, false]),
            (who(Group::Adults, &["bo"]), [true, true, true, true]),
            (who(Group::Everyone, &[]), [true, true, true, true]),
        ] {
            assert_eq!(all.map(|asker| takes_in(&who, asker)), in_it, "{who:?}");
        }
    }

    #[test]
    fn whoever_changes_a_place_reads_it() {
        let place = rule(who(Group::Owners, &[]), who(Group::Owners, &["bo"]));
        let (ana, bo) = (Asker::known("ana", true), Asker::known("bo", false));
        assert!(place.may_read(&bo) && place.may_write(&bo));
        assert!(!place.may_read(&ana) && !place.may_write(&ana));
        let film = rule(who(Group::Adults, &[]), who(Group::Nobody, &[]));
        let owner = Asker::known("di", true).an_owner();
        assert!(film.may_read(&owner) && !film.may_write(&owner));
        assert!(film.is_only_read() && !place.is_only_read());
    }

    #[test]
    fn a_list_that_names_no_one_is_refused() {
        let twice = who(Group::Adults, &["bo", "ana", "bo"]);
        assert_eq!(checked(twice, true), Ok(who(Group::Adults, &["bo", "ana"])));
        assert_eq!(
            checked(who(Group::Nobody, &[]), false),
            Ok(who(Group::Nobody, &[]))
        );
        let many: Vec<String> = (0..=MAX_PERSONS).map(|n| format!("p{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for (list, reads, code) in [
            (who(Group::Nobody, &[]), true, Code::BadName),
            (who(Group::Nobody, &["bo"]), false, Code::BadName),
            (who(Group::Other, &[]), true, Code::BadName),
            (who(Group::Owners, &["Bo"]), true, Code::BadName),
            (who(Group::Owners, &["a b"]), false, Code::BadName),
            (who(Group::Owners, &[""]), false, Code::BadName),
            (who(Group::Owners, &many), true, Code::TooLarge),
        ] {
            assert_eq!(
                checked(list.clone(), reads).unwrap_err().code,
                code,
                "{list:?}"
            );
        }
        assert!(checked(who(Group::Owners, &many[1..]), true).is_ok());
    }
}
