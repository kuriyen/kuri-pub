//! Who reads what, as the home's owners say it (docs/library.md, "What each
//! reads").
//!
//! The rules are the bridge's own, kept in its state and changed by the
//! owner's methods. What they do not say is no one's: a library Kavita has
//! and no rule names is given to nobody, and until an owner says otherwise a
//! minor reads the lowest rating alone and no series that has none.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use kuri_pub::library::Readers;
use serde::{Deserialize, Serialize};

use crate::config::{self, MAX_AGE_RATING};
use crate::kavita::Access;
use crate::state;

/// The lowest age rating a series can be given: Kavita's Early Childhood.
/// Below it are the two that say no one has rated it.
pub const LOWEST: i32 = 2;

/// Who reads each library, and what a minor is kept from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Who reads each library, by its name in Kavita.
    pub libraries: BTreeMap<String, Readers>,
    /// The highest age rating a minor reads, as Kavita numbers it.
    pub minor_age_rating: i32,
    /// Whether a minor is shown a series with no age rating.
    pub minor_unrated: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            libraries: BTreeMap::new(),
            minor_age_rating: LOWEST,
            minor_unrated: false,
        }
    }
}

impl From<&config::Readers> for Rules {
    /// What the lists of a config from before say.
    fn from(readers: &config::Readers) -> Rules {
        let adults = readers.adult_libraries.iter();
        let minors = readers.minor_libraries.iter();
        Rules {
            libraries: adults
                .map(|name| (name.clone(), Readers::Adults))
                .chain(minors.map(|name| (name.clone(), Readers::Everyone)))
                .collect(),
            minor_age_rating: readers.minor_age_rating,
            minor_unrated: readers.minor_include_unknowns,
        }
    }
}

impl Rules {
    /// What a person is to read: an adult's, or a minor's.
    pub fn access(&self, adult: bool) -> Access {
        let theirs = |readers: &Readers| match readers {
            Readers::Everyone => true,
            Readers::Adults => adult,
            Readers::Nobody | Readers::Other => false,
        };
        let named = self.libraries.iter().filter(|(_, r)| theirs(r));
        Access {
            libraries: named.map(|(name, _)| name.clone()).collect(),
            age_rating: (!adult).then_some(self.minor_age_rating),
            include_unknowns: adult || self.minor_unrated,
        }
    }

    /// Whether they give anyone anything.
    pub fn give_any(&self) -> bool {
        !self.access(true).libraries.is_empty()
    }

    /// Refuses what no owner could have said: rules someone wrote by hand, or
    /// a later bridge.
    fn check(self) -> Result<Rules, String> {
        if !(0..=MAX_AGE_RATING).contains(&self.minor_age_rating) {
            return Err(format!(
                "minor_age_rating is one of Kavita's ratings, 0 to {MAX_AGE_RATING}"
            ));
        }
        let unknown = |(_, r): &(&String, &Readers)| **r == Readers::Other;
        match self.libraries.iter().find(unknown) {
            Some((name, _)) => Err(format!("who reads {name:?} is a word it does not know")),
            None => Ok(self),
        }
    }
}

/// The rules as they are now, and the file they are kept in.
#[derive(Debug, Default)]
pub(crate) struct Rulebook {
    now: RwLock<Rules>,
    file: Option<PathBuf>,
}

impl Rulebook {
    /// Those kept in the file at `path`, or an owner's first ones to come.
    pub(crate) fn open(path: PathBuf) -> Result<Rulebook, String> {
        let kept: Option<Rules> = state::read(&path)?;
        let now = kept
            .unwrap_or_default()
            .check()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Rulebook {
            now: RwLock::new(now),
            file: Some(path),
        })
    }

    /// The rules now.
    pub(crate) fn now(&self) -> Rules {
        self.now
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Changes the rules: in the file first, so what is in force now is in
    /// force after the next start too. Whether they are other than they were.
    pub(crate) fn change(&self, change: impl FnOnce(&mut Rules)) -> Result<bool, String> {
        let mut now = self.now.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = now.clone();
        change(&mut next);
        if next == *now {
            return Ok(false);
        }
        if let Some(file) = &self.file {
            state::write(file, &next)?;
        }
        *now = next;
        Ok(true)
    }
}

/// Moves the lists a config from before has, `readers`, into the rules kept
/// at `path`, if there are none there yet. Whether it did: rules that are
/// there are an owner's, and stay what they are.
pub fn move_in(path: &Path, readers: &config::Readers) -> Result<bool, String> {
    if state::read::<Rules>(path)?.is_some() {
        return Ok(false);
    }
    state::write(path, &Rules::from(readers))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists() -> config::Readers {
        let names = |of: &[&str]| of.iter().map(|n| (*n).to_owned()).collect();
        config::Readers {
            adult_libraries: names(&["Comics", "Books", "Children"]),
            minor_libraries: names(&["Children"]),
            minor_age_rating: 3,
            minor_include_unknowns: true,
            adults: false,
        }
    }

    #[test]
    fn an_adult_is_given_the_adults_libraries_and_anyone_else_a_minors() {
        let rules = Rules::from(&lists());
        let adult = rules.access(true);
        assert_eq!(adult.libraries, ["Books", "Children", "Comics"]);
        assert_eq!((adult.age_rating, adult.include_unknowns), (None, true));
        let minor = rules.access(false);
        assert_eq!(minor.libraries, ["Children"]);
        assert_eq!((minor.age_rating, minor.include_unknowns), (Some(3), true));
    }

    #[test]
    fn what_no_owner_said_is_no_ones() {
        let rules = Rules::default();
        assert!(!rules.give_any());
        assert!(rules.access(true).libraries.is_empty());
        let minor = rules.access(false);
        assert_eq!((minor.age_rating, minor.include_unknowns), (Some(2), false));
        let closed = Rules {
            libraries: [("Comics".to_owned(), Readers::Nobody)].into(),
            ..rules
        };
        assert!(!closed.give_any());
    }

    #[test]
    fn the_lists_of_a_config_are_moved_in_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules");
        assert!(move_in(&file, &lists()).unwrap());
        let book = Rulebook::open(file.clone()).unwrap();
        assert_eq!(book.now(), Rules::from(&lists()));
        // What an owner says after that is what counts at the next start too.
        book.change(|rules| {
            rules.libraries.insert("Children".into(), Readers::Adults);
        })
        .unwrap();
        assert!(!move_in(&file, &lists()).unwrap());
        let book = Rulebook::open(file).unwrap();
        assert!(book.now().access(false).libraries.is_empty());
    }

    #[test]
    fn rules_no_owner_could_have_said_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rules");
        for (what, words) in [
            (r#"{"Comics": "teens"}, "minor_age_rating": 2"#, "Comics"),
            (r#"{}, "minor_age_rating": 15"#, "minor_age_rating"),
            (r#"{}, "minor_age_rating": -1"#, "minor_age_rating"),
            (r#"{}, "minor_age_rating": 2, "teens": []"#, "unknown field"),
        ] {
            let text = format!(r#"{{"libraries": {what}, "minor_unrated": false}}"#);
            std::fs::write(&file, text).unwrap();
            let e = Rulebook::open(file.clone()).unwrap_err();
            assert!(e.contains(words), "{e}");
        }
    }

    #[test]
    fn rules_that_cannot_be_kept_are_not_in_force() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let book = Rulebook {
            file: Some(gone.join("rules")),
            ..Rulebook::default()
        };
        assert!(book.change(|rules| rules.minor_unrated = true).is_err());
        assert!(!book.now().minor_unrated);
    }
}
