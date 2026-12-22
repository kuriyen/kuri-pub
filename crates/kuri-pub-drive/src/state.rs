//! What the drive keeps on disk besides its key: the places, the folders of
//! the library's it was told, and whom it was asked to forget (docs/drive.md,
//! "What the drive keeps").
//!
//! It is one file, written whole for each change, so its lists never
//! disagree. A new one is written beside the old, brought to the disk, and
//! only then takes the old one's name; that it has the name is brought to
//! the disk as well before anyone is told of the change. So the drive may be
//! killed or lose its power at any moment, and what is there when it starts
//! again is the list before the change or the one after, whole. All of it is
//! done with calls that Linux 3.10 has.
//!
//! A file that is there and cannot be understood stops the drive from
//! starting. Starting empty would share nothing, but it would also forget
//! which folders are the library's.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;

use kuri_pub::drive::{Group, PlaceKind, Who};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::folders;
use crate::rules::{self, Rule};

/// The file's name.
pub const FILE: &str = "places.json";
/// The next file's name, until it takes the other's.
const NEXT: &str = "places.json.next";

/// How the file is laid out. Raised when that changes; the drive reads no
/// other.
const FORMAT: u32 = 1;

/// What is kept across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    format: u32,
    /// How many times a place was added or changed. The number of a place's
    /// last change is its tag, so none is given twice.
    pub changes: u64,
    /// The places, in the order they were added.
    pub places: Vec<Rule>,
    /// The library's folders, as setup told them last; `None` until it has.
    pub library: Option<Vec<PathBuf>>,
    /// By person, the newest change that took the drive from them.
    pub forgotten: BTreeMap<String, u64>,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            format: FORMAT,
            changes: 0,
            places: Vec::new(),
            library: None,
            forgotten: BTreeMap::new(),
        }
    }
}

impl Kept {
    /// What `bytes` say, if this drive could have written them.
    fn read(bytes: &[u8]) -> Result<Kept, String> {
        let kept: Kept = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        kept.check()?;
        // A later drive's may say more, as who of a group is left out, and
        // the contract's types pass over what they do not know. Here that
        // would show a place to more people than its owners said.
        let said: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let taken = serde_json::to_value(&kept).map_err(|e| e.to_string())?;
        if !holds(&taken, &said) {
            return Err("it says something this drive does not know".into());
        }
        Ok(kept)
    }

    /// Refuses what the drive would never have written.
    fn check(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!(
                "it is laid out as {}, and this drive reads {FORMAT}",
                self.format
            ));
        }
        let (mut ids, mut names) = (BTreeSet::new(), BTreeSet::new());
        for rule in &self.places {
            let what = |why: &str| format!("place {:?}: {why}", rule.name);
            if !ids.insert(&rule.place) || !names.insert(rule.name.to_lowercase()) {
                return Err(what("it is there twice"));
            }
            if rule.changed > self.changes {
                return Err(what("it changed after the last change"));
            }
            rules::check_name(&rule.name).map_err(|e| what(&e.detail))?;
            for (who, reads) in [(&rule.read, true), (&rule.write, false)] {
                let same = rules::checked(who.clone(), reads).map_err(|e| what(&e.detail))?;
                if same != *who {
                    return Err(what("a person is listed twice"));
                }
            }
            if rule.kind == PlaceKind::Other {
                return Err(what("its kind is not known"));
            }
        }
        Ok(())
    }
}

/// Whether all that `said` says is in `taken` too, which may say more: a field
/// an earlier drive had not is there with what it is when nobody says.
fn holds(taken: &Value, said: &Value) -> bool {
    match (taken, said) {
        (Value::Object(taken), Value::Object(said)) => {
            (said.iter()).all(|(key, said)| taken.get(key).is_some_and(|taken| holds(taken, said)))
        }
        (Value::Array(taken), Value::Array(said)) => {
            taken.len() == said.len() && taken.iter().zip(said).all(|(t, s)| holds(t, s))
        }
        _ => taken == said,
    }
}

/// Which step of a write is done: a test stops after one, as a crash would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The new file is there, and part of what goes in it.
    Begun,
    /// All of it is written.
    Written,
    /// It is on the disk.
    Synced,
    /// It has the old one's name.
    Renamed,
}

/// What a test runs after each [`Step`]: nothing, but in a test.
#[derive(Default)]
struct Hook(#[cfg(test)] Option<Arc<dyn Fn(Step) -> io::Result<()> + Send + Sync>>);

impl Hook {
    #[cfg(test)]
    fn run(&self, step: Step) -> io::Result<()> {
        self.0.as_ref().map_or(Ok(()), |f| f(step))
    }

    #[cfg(not(test))]
    fn run(&self, _: Step) -> io::Result<()> {
        Ok(())
    }
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

/// The directory the drive keeps its state in, this drive's alone while it
/// is open.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    /// Locked, and synced for each new name in it.
    dir: File,
    hook: Hook,
}

/// Why a list was not kept.
#[derive(Debug)]
pub enum NotKept {
    /// The one before is there still.
    Before(io::Error),
    /// The new one is there, and may not be after a power failure.
    Unsure(io::Error),
}

impl Store {
    /// Opens the directory at `path`, made if it is not there, and reads what
    /// was kept in it: nothing yet, if this is the first time.
    pub fn open(path: &Path) -> Result<(Store, Kept), String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|e| at(&e))?;
        let dir = File::open(path).map_err(|e| at(&e))?;
        let mode = dir.metadata().map_err(|e| at(&e))?.permissions().mode();
        // Whoever may put another file in it would say who reads what.
        if mode & 0o022 != 0 {
            return Err(at(&format!(
                "other users may change what is in it (mode {:o}), and it says who may read \
                 what: chmod 700",
                mode & 0o777
            )));
        }
        folders::hold(&dir, "another drive runs with this state").map_err(|e| at(&e))?;
        let file = path.join(FILE);
        let kept = match std::fs::read(&file) {
            Ok(bytes) => Kept::read(&bytes).map_err(|e| {
                format!(
                    "{}: {e}. The drive does not start on a damaged list of places, nor on one of \
                     a later drive's. Put back a copy of it, or move it away to begin with no \
                     place: the files stay where they are",
                    file.display()
                )
            })?,
            Err(e) if e.kind() == ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let store = Store {
            path: path.to_owned(),
            dir,
            hook: Hook::default(),
        };
        Ok((store, kept))
    }

    /// Puts `kept` in the file, whole or not at all.
    pub fn write(&self, kept: &Kept) -> Result<(), NotKept> {
        self.replace(kept).map_err(NotKept::Before)?;
        // Until here a power failure may bring the old one back.
        self.dir.sync_all().map_err(NotKept::Unsure)
    }

    fn replace(&self, kept: &Kept) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(kept)?;
        let next = self.path.join(NEXT);
        // One a crash left, or anything else by that name, is not written
        // into: its permissions may be others.
        match std::fs::remove_file(&next) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&next)?;
        let (some, rest) = bytes.split_at(bytes.len() / 2);
        file.write_all(some)?;
        self.hook.run(Step::Begun)?;
        file.write_all(rest)?;
        self.hook.run(Step::Written)?;
        file.sync_all()?;
        self.hook.run(Step::Synced)?;
        std::fs::rename(&next, self.path.join(FILE))?;
        self.hook.run(Step::Renamed)
    }
}

/// Takes `person` out of every list, for the change `number`: whether
/// anything changed. Nothing does if that change or a later one was answered
/// before, since the person may have been let in again meanwhile.
pub fn forget(kept: &mut Kept, person: &str, number: u64) -> bool {
    if kept.forgotten.get(person).is_some_and(|at| *at >= number) {
        return false;
    }
    kept.forgotten.insert(person.to_owned(), number);
    for rule in &mut kept.places {
        let mut named = false;
        for who in [&mut rule.read, &mut rule.write] {
            let before = who.persons.len();
            who.persons.retain(|p| p != person);
            named |= who.persons.len() != before;
        }
        if named {
            kept.changes += 1;
            rule.changed = kept.changes;
        }
    }
    true
}

/// The owners alone.
pub fn owners() -> Who {
    Group::Owners.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn rule(name: &str, changed: u64) -> Rule {
        Rule {
            place: format!("id of {name}"),
            changed,
            name: name.into(),
            kind: PlaceKind::Files,
            root: "/srv".into(),
            dir: name.into(),
            each: false,
            read: owners(),
            write: owners(),
        }
    }

    fn kept(names: &[&str]) -> Kept {
        let places: Vec<Rule> = (names.iter().zip(1..)).map(|(n, i)| rule(n, i)).collect();
        Kept {
            changes: places.len() as u64,
            places,
            library: Some(vec!["/srv/books".into()]),
            ..Kept::default()
        }
    }

    /// The drive's own directory, in one that goes when it is dropped.
    fn state() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        (root, path)
    }

    fn written(path: &Path, lists: &[&Kept]) {
        let (store, _) = Store::open(path).unwrap();
        for kept in lists {
            store.write(kept).unwrap();
        }
    }

    #[test]
    fn what_is_kept_is_there_again_and_no_one_elses_to_read() {
        let (_root, path) = state();
        assert_eq!(Store::open(&path).unwrap().1, Kept::default());
        let (one, two) = (kept(&["a"]), kept(&["a", "b"]));
        written(&path, &[&one, &two]);
        assert_eq!(Store::open(&path).unwrap().1, two);
        let mode = |at: &Path| std::fs::metadata(at).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(&path.join(FILE))), (0o700, 0o600));
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
    }

    /// However far a write came when the drive was killed, the list it finds
    /// is one of the two, whole; and what the crash left is no hindrance.
    #[test]
    fn a_crash_at_any_step_leaves_the_old_list_or_the_new_one() {
        let (old, new) = (kept(&["a"]), kept(&["b", "c"]));
        for (at, after) in [
            (Step::Begun, &old),
            (Step::Written, &old),
            (Step::Synced, &old),
            (Step::Renamed, &new),
        ] {
            let (_root, path) = state();
            written(&path, &[&old]);
            let (mut store, _) = Store::open(&path).unwrap();
            store.hook = Hook(Some(Arc::new(move |step| {
                if step == at {
                    return Err(io::Error::other("killed"));
                }
                Ok(())
            })));
            store.write(&new).unwrap_err();
            drop(store);
            assert_eq!(Store::open(&path).unwrap().1, *after, "{at:?}");
            let third = kept(&["d"]);
            written(&path, &[&third]);
            assert_eq!(Store::open(&path).unwrap().1, third, "after {at:?}");
        }
    }

    /// The new list is on the disk before it has the name, or a power
    /// failure could leave the name with nothing behind it.
    #[test]
    fn a_list_is_whole_before_it_has_the_name() {
        let (_root, path) = state();
        written(&path, &[&kept(&["a"])]);
        let (mut store, _) = Store::open(&path).unwrap();
        let steps = Arc::new(Mutex::new(Vec::new()));
        let (seen, new) = (steps.clone(), kept(&["b"]));
        let (next, bytes) = (path.join(NEXT), serde_json::to_vec_pretty(&new).unwrap());
        store.hook = Hook(Some(Arc::new(move |step| {
            let there = std::fs::read(&next).ok();
            seen.lock()
                .unwrap()
                .push((step, there.map(|there| there == bytes)));
            Ok(())
        })));
        store.write(&new).unwrap();
        assert_eq!(
            *steps.lock().unwrap(),
            [
                (Step::Begun, Some(false)),
                (Step::Written, Some(true)),
                (Step::Synced, Some(true)),
                (Step::Renamed, None),
            ]
        );
    }

    #[test]
    fn a_list_may_say_less_than_was_taken_from_it_and_not_more() {
        let holds = |taken: &str, said: &str| {
            let read = |text: &str| serde_json::from_str(text).unwrap();
            holds(&read(taken), &read(said))
        };
        let taken = r#"{"a": [{"b": 1, "new": false}, 2], "c": null}"#;
        assert!(holds(taken, taken));
        assert!(holds(taken, r#"{"a": [{"b": 1}, 2]}"#));
        for said in [
            r#"{"a": [{"b": 1, "more": false}, 2]}"#,
            r#"{"a": [{"b": 1}, 2], "more": null}"#,
            r#"{"a": [{"b": 2}, 2]}"#,
            r#"{"a": [{"b": 1}]}"#,
            r#"{"a": [{"b": 1}, 2, 3]}"#,
            r#"{"a": {"b": 1}}"#,
        ] {
            assert!(!holds(taken, said), "{said}");
        }
    }

    #[test]
    fn a_damaged_list_is_refused_and_never_taken_for_none() {
        let whole = serde_json::to_string_pretty(&kept(&["a", "b"])).unwrap();
        let without = |from: &str, to: &str| {
            assert!(whole.contains(from), "{from}");
            whole.replacen(from, to, 1)
        };
        for damaged in [
            String::new(),
            whole[..whole.len() / 2].to_owned(),
            whole[..whole.len() - 2].to_owned(),
            "\0".repeat(whole.len()),
            "{}".to_owned(),
            // One of a later drive's.
            without("\"format\": 1", "\"format\": 2"),
            without("\"owners\"", "\"guests\""),
            without("\"owners\"", "\"other\""),
            without("\"owners\"", "\"everyone\", \"but\": [\"bo\"]"),
            without("\"files\"", "\"photos\""),
            without("\"files\"", "\"other\""),
            without("\"name\": \"b\"", "\"name\": \"A\""),
            without("\"id of b\"", "\"id of a\""),
            without("\"changes\": 2", "\"changes\": 1"),
            without("\"dir\"", "\"dir2\""),
        ] {
            let (_root, path) = state();
            written(&path, &[]);
            std::fs::write(path.join(FILE), &damaged).unwrap();
            let e = Store::open(&path).unwrap_err();
            assert!(
                e.contains(FILE) && e.contains("does not start"),
                "{damaged:?}: {e}"
            );
            // Nor is it written over.
            assert_eq!(std::fs::read(path.join(FILE)).unwrap(), damaged.as_bytes());
        }
    }

    /// Another user who may write there could put a list of their own in the
    /// place of this one.
    #[test]
    fn a_state_that_others_may_change_is_refused() {
        let (_root, path) = state();
        written(&path, &[]);
        for (mode, taken) in [(0o755, true), (0o770, false), (0o702, false), (0o700, true)] {
            std::fs::set_permissions(&path, PermissionsExt::from_mode(mode)).unwrap();
            let open = Store::open(&path).map(drop);
            assert_eq!(open.is_ok(), taken, "{mode:o}: {open:?}");
        }
    }

    #[test]
    fn one_drive_at_a_time_has_a_state() {
        let (_root, path) = state();
        let first = Store::open(&path).unwrap();
        let e = Store::open(&path).unwrap_err();
        assert!(e.contains("another drive runs"), "{e}");
        drop(first);
        Store::open(&path).unwrap();
    }

    #[test]
    fn someone_forgotten_is_out_of_every_list_once() {
        let mut all = kept(&["a", "b", "c"]);
        let named = |persons: &[&str]| Who {
            group: Group::Owners,
            persons: persons.iter().map(|p| (*p).to_owned()).collect(),
        };
        all.places[0].read = named(&["ana", "bo"]);
        all.places[1].write = named(&["bo"]);
        let before = all.clone();

        assert!(forget(&mut all, "bo", 7));
        assert_eq!(all.places[0].read, named(&["ana"]));
        assert_eq!(all.places[1].write, owners());
        // Those that changed have a new tag, each its own.
        let tags = |kept: &Kept| -> Vec<u64> { kept.places.iter().map(|p| p.changed).collect() };
        assert_eq!((tags(&before), tags(&all)), (vec![1, 2, 3], vec![4, 5, 3]));

        // Let in again, and asked again for the same change or one before.
        all.places[2].read = named(&["bo"]);
        for number in [7, 6] {
            let same = all.clone();
            assert!(!forget(&mut all, "bo", number));
            assert_eq!(all, same);
        }
        assert!(forget(&mut all, "bo", 8));
        assert_eq!(all.places[2].read, owners());
        // One no list names is taken down as well: they may be named later,
        // before this is asked again.
        assert!(forget(&mut all, "cy", 9));
        assert_eq!(all.forgotten.len(), 2);
    }
}
