//! What the drive reads at start: its config, and the places it serves
//! (docs/drive.md, "Places" and "Running it").
//!
//! ```toml
//! # Where the drive keeps its key and the gateway's address.
//! state = "/var/lib/kuri-pub-drive"
//! # Who `adults` means. Everyone else is a minor.
//! adults = ["ana"]
//! # The folders pub's library serves, `[]` if none: required. No place is,
//! # holds or is inside one of them: only the library keeps a book from a reader
//! # by its age rating.
//! library = ["/volume1/books"]
//! # The largest file a put takes, in GiB (default 64).
//! max_file_gib = 64
//!
//! [[place]]
//! name = "Mine"
//! path = "/volume1/home/{person}"   # each person's own folder
//! write = "self"
//!
//! [[place]]
//! name = "Family"
//! path = "/volume1/family"
//! read = "everyone"
//! write = ["ana", "bo"]
//!
//! [[place]]
//! name = "Books"
//! path = "/volume1/books"
//! read = "adults"
//! kind = "books"
//! ```
//!
//! Who may read and who may write is a list of persons, or one of the words
//! `everyone`, `adults` or `self`, `self` only for a place with `{person}`,
//! which must be the last name of its path. Write takes in read. A place no
//! one may read is refused, as is one whose folder is, holds or is inside
//! another place's: each file is under one rule.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use kuri_link::Person;
use kuri_pub::drive::PlaceKind;
use serde::Deserialize;

/// The default of the largest file a put takes, in GiB.
pub const DEFAULT_MAX_FILE_GIB: u64 = 64;

/// What stands for each person's name in a place's path.
pub const PERSON: &str = "{person}";

/// The config as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    #[serde(default)]
    adults: Vec<String>,
    /// Required, `[]` if there is no library: left out, it would keep
    /// nothing from anyone without a word.
    library: Vec<PathBuf>,
    #[serde(default = "default_max")]
    max_file_gib: u64,
    #[serde(default)]
    place: Vec<WrittenPlace>,
}

fn default_max() -> u64 {
    DEFAULT_MAX_FILE_GIB
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenPlace {
    name: String,
    path: String,
    #[serde(default)]
    read: Option<WrittenWho>,
    #[serde(default)]
    write: Option<WrittenWho>,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum WrittenWho {
    Word(String),
    Names(Vec<String>),
}

/// Who may do something in a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// No one.
    Nobody,
    /// Every person.
    Everyone,
    /// The persons the config names adults.
    Adults,
    /// In a place with `{person}`, the person whose folder it is.
    Owner,
    /// These persons.
    Named(BTreeSet<String>),
}

/// Where a place's folder is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    /// One folder, the same for everyone.
    Shared(PathBuf),
    /// A folder for each person, by their name, in this one.
    PerPerson(PathBuf),
}

/// A place, as the drive serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRule {
    /// What the front shows; also the id a request names it by.
    pub name: String,
    /// Which app opens what is inside.
    pub kind: PlaceKind,
    /// Its folder.
    pub folder: Folder,
    /// Who may read it, besides those who may write it.
    pub read: Who,
    /// Who may change it.
    pub write: Who,
}

/// The drive's config, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Where the drive keeps what it keeps.
    pub state: PathBuf,
    /// Who `adults` means.
    pub adults: BTreeSet<String>,
    /// The folders the library serves.
    pub library: Vec<PathBuf>,
    /// The largest file a put takes, in bytes.
    pub max_file: u64,
    /// The places, in the order written.
    pub places: Vec<PlaceRule>,
}

impl Config {
    /// Reads and checks the config at `path`, against the folders on disk.
    pub fn read(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let config = Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        config.check_disk()?;
        Ok(config)
    }

    /// Reads and checks a config's text, without looking at the disk.
    pub fn parse(text: &str) -> Result<Config, String> {
        let written: Written = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut adults = BTreeSet::new();
        for name in &written.adults {
            person(name, "adults")?;
            if !adults.insert(name.clone()) {
                return Err(format!("adults names {name:?} twice"));
            }
        }
        for folder in &written.library {
            absolute(folder, "library")?;
        }
        if written.max_file_gib == 0 {
            return Err("max_file_gib must be at least 1".into());
        }
        let mut places = Vec::new();
        let mut names = BTreeSet::new();
        for place in written.place {
            let rule = place_rule(place, &adults)?;
            if !names.insert(rule.name.clone()) {
                return Err(format!("two places are named {:?}", rule.name));
            }
            places.push(rule);
        }
        if places.is_empty() {
            return Err("no [[place]]: the drive would serve nothing".into());
        }
        Ok(Config {
            state: written.state,
            adults,
            library: written.library,
            max_file: written.max_file_gib.saturating_mul(1 << 30),
            places,
        })
    }

    /// Whether `person` is a minor: anyone not named an adult.
    pub fn minor(&self, person: &str) -> bool {
        !self.adults.contains(person)
    }

    /// Whether `person` may read `place`.
    pub fn may_read(&self, place: &PlaceRule, person: &str) -> bool {
        self.has(&place.read, person) || self.may_write(place, person)
    }

    /// Whether `person` may change `place`.
    pub fn may_write(&self, place: &PlaceRule, person: &str) -> bool {
        self.has(&place.write, person)
    }

    fn has(&self, who: &Who, person: &str) -> bool {
        match who {
            Who::Nobody => false,
            Who::Everyone | Who::Owner => true,
            Who::Adults => !self.minor(person),
            Who::Named(names) => names.contains(person),
        }
    }

    /// Checks the folders on disk: each place's folder (for a place with
    /// `{person}`, the one that holds them) and the library's are there,
    /// and no place's is, holds or is inside another's, or the library's.
    ///
    /// No place meets the library's folders, whoever may read it: only the
    /// library keeps a book from a minor, by its age rating, and a place
    /// for adults alone would still stand on the drive's own list of who is
    /// an adult, one more list to get wrong. Adults manage the library's
    /// files at home, over the share.
    pub fn check_disk(&self) -> Result<(), String> {
        let real = |path: &Path, what: &str| -> Result<PathBuf, String> {
            let real = std::fs::canonicalize(path)
                .map_err(|e| format!("{what} {}: {e}", path.display()))?;
            if !real.is_dir() {
                return Err(format!("{what} {} is not a folder", path.display()));
            }
            Ok(real)
        };
        let library: Vec<PathBuf> = self
            .library
            .iter()
            .map(|p| real(p, "library"))
            .collect::<Result<_, _>>()?;
        let mut seen: Vec<(&str, PathBuf)> = Vec::new();
        for place in &self.places {
            let folder = match &place.folder {
                Folder::Shared(p) | Folder::PerPerson(p) => p,
            };
            let at = real(folder, &format!("place {:?}:", place.name))?;
            if let Some((other, _)) = seen.iter().find(|(_, p)| meets(p, &at)) {
                return Err(format!(
                    "places {other:?} and {:?} share a folder, or one holds the other: \
                     a file would be under two rules",
                    place.name
                ));
            }
            if let Some(books) = library.iter().find(|l| meets(l, &at)) {
                return Err(format!(
                    "place {:?} meets the library's {}: books are read through the \
                     library, which alone keeps a book from a minor by its age rating",
                    place.name,
                    books.display()
                ));
            }
            seen.push((&place.name, at));
        }
        Ok(())
    }

    /// A file in the state.
    pub fn kept(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }
}

/// Whether one folder is, holds or is inside the other.
fn meets(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn person(name: &str, list: &str) -> Result<(), String> {
    Person::new(name)
        .map(|_| ())
        .map_err(|e| format!("{list}: {name:?} is not a person's name: {e}"))
}

fn absolute(path: &Path, what: &str) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(format!(
            "{what}: {} must be an absolute path, without ..",
            path.display()
        ));
    }
    Ok(())
}

fn place_rule(place: WrittenPlace, adults: &BTreeSet<String>) -> Result<PlaceRule, String> {
    let what = format!("place {:?}", place.name);
    if place.name.trim().is_empty() {
        return Err("a place has an empty name".into());
    }
    let folder = match place.path.strip_suffix(PERSON) {
        Some(parent) if parent.ends_with('/') && !parent.contains(PERSON) => {
            Folder::PerPerson(PathBuf::from(parent))
        }
        _ if place.path.contains(PERSON) => {
            return Err(format!(
                "{what}: {PERSON} may only be the last name of the path"
            ));
        }
        _ => Folder::Shared(PathBuf::from(&place.path)),
    };
    let (Folder::Shared(at) | Folder::PerPerson(at)) = &folder;
    absolute(at, &what)?;
    let per_person = matches!(folder, Folder::PerPerson(_));
    let who = |written: Option<WrittenWho>, verb: &str| -> Result<Option<Who>, String> {
        let Some(written) = written else {
            return Ok(None);
        };
        Ok(Some(match written {
            WrittenWho::Word(word) => match word.as_str() {
                "everyone" | "adults" if per_person => {
                    return Err(format!(
                        "{what}: a place with {PERSON} is its person's alone; {verb} \
                         must be \"self\""
                    ));
                }
                "everyone" => Who::Everyone,
                "adults" => Who::Adults,
                "self" if per_person => Who::Owner,
                "self" => {
                    return Err(format!(
                        "{what}: {verb} = \"self\" is for a place with {PERSON}"
                    ));
                }
                other => {
                    return Err(format!(
                        "{what}: {verb} is {other:?}: a list of persons, or everyone, \
                         adults or self"
                    ));
                }
            },
            WrittenWho::Names(_) if per_person => {
                return Err(format!(
                    "{what}: a place with {PERSON} is its person's alone; {verb} must \
                     be \"self\""
                ));
            }
            WrittenWho::Names(names) => {
                let mut set = BTreeSet::new();
                for name in names {
                    person(&name, &format!("{what}: {verb}"))?;
                    if !set.insert(name.clone()) {
                        return Err(format!("{what}: {verb} names {name:?} twice"));
                    }
                }
                Who::Named(set)
            }
        }))
    };
    let read = who(place.read, "read")?;
    let write = who(place.write, "write")?.unwrap_or(Who::Nobody);
    let read = match read {
        Some(read) => read,
        None if per_person => Who::Owner,
        None => Who::Nobody,
    };
    let empty = |w: &Who| {
        matches!(w, Who::Nobody)
            || matches!(w, Who::Named(n) if n.is_empty())
            || (matches!(w, Who::Adults) && adults.is_empty())
    };
    if empty(&read) && empty(&write) {
        return Err(format!(
            "{what}: no one may read it{}",
            if matches!(read, Who::Adults) {
                ": `adults` names no one"
            } else {
                ""
            }
        ));
    }
    let kind = match place.kind.as_deref() {
        None | Some("files") => PlaceKind::Files,
        Some("books") => PlaceKind::Books,
        Some("video") => PlaceKind::Video,
        Some("music") => PlaceKind::Music,
        Some("games") => PlaceKind::Games,
        Some(other) => {
            return Err(format!(
                "{what}: kind is {other:?}: files, books, video, music or games"
            ));
        }
    };
    Ok(PlaceRule {
        name: place.name,
        kind,
        folder,
        read,
        write,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(places: &str) -> Result<Config, String> {
        Config::parse(&format!(
            "state = \"/var/lib/d\"\nadults = [\"ana\"]\nlibrary = [\"/books\"]\n{places}"
        ))
    }

    #[test]
    fn a_place_says_who_reads_and_who_writes() {
        let c = config(
            r#"
            [[place]]
            name = "Mine"
            path = "/home/{person}"
            write = "self"

            [[place]]
            name = "Family"
            path = "/family"
            read = "everyone"
            write = ["ana", "bo"]

            [[place]]
            name = "Films"
            path = "/films"
            read = "adults"
            kind = "video"
            "#,
        )
        .unwrap();
        let [mine, family, films] = &c.places[..] else {
            panic!()
        };
        assert_eq!(mine.folder, Folder::PerPerson("/home/".into()));
        assert!(c.may_read(mine, "cy") && c.may_write(mine, "cy"));
        assert!(c.may_read(family, "cy") && !c.may_write(family, "cy"));
        assert!(c.may_write(family, "bo"));
        assert!(c.may_read(films, "ana") && !c.may_read(films, "bo"));
        assert!(!c.may_write(films, "ana"));
        assert_eq!(films.kind, PlaceKind::Video);
        assert_eq!(family.kind, PlaceKind::Files);
        assert_eq!(c.max_file, DEFAULT_MAX_FILE_GIB << 30);
    }

    #[test]
    fn a_place_for_adults_when_none_is_named_is_refused() {
        let e = Config::parse(
            "state = \"/s\"\nlibrary = []\n[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n",
        )
        .unwrap_err();
        assert!(e.contains("names no one"), "{e}");
    }

    #[test]
    fn write_takes_in_read() {
        let c = config("[[place]]\nname = \"A\"\npath = \"/a\"\nwrite = [\"bo\"]\n").unwrap();
        assert!(c.may_read(&c.places[0], "bo"));
        assert!(!c.may_read(&c.places[0], "ana"));
    }

    #[test]
    fn a_config_that_says_less_than_it_seems_is_refused() {
        for (places, why) in [
            ("", "no [[place]]"),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\n",
                "no one may read",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = []\n",
                "no one may read",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"a\"\nread = \"everyone\"\n",
                "absolute",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a/../b\"\nread = \"everyone\"\n",
                "absolute",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a/{person}/x\"\nread = \"self\"\n",
                "last name",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"self\"\n",
                "is for a place",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a/{person}\"\nread = \"everyone\"\n",
                "alone",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a/{person}\"\nwrite = [\"ana\"]\n",
                "alone",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"all\"\n",
                "a list of persons",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = [\"a b\"]\n",
                "not a person",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = [\"bo\", \"bo\"]\n",
                "twice",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"everyone\"\n[[place]]\nname = \"A\"\npath = \"/b\"\nread = \"everyone\"\n",
                "two places",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nreed = \"everyone\"\n",
                "unknown field",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\nkind = \"videos\"\n",
                "kind is",
            ),
            (
                "[[place]]\nname = \"A\"\npath = \"/a/{person}/{person}\"\nread = \"self\"\n",
                "last name",
            ),
        ] {
            let e = config(places).unwrap_err();
            assert!(e.contains(why), "{places:?}: {e}");
        }
    }

    /// A tree on disk: the library, and folders to make places of.
    fn disk() -> (tempfile::TempDir, String) {
        let root = tempfile::tempdir().unwrap();
        for dir in ["books/kids", "home", "family", "films"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let r = root.path().display().to_string();
        (root, r)
    }

    fn on_disk(r: &str, places: &str) -> Result<(), String> {
        Config::parse(&format!(
            "state = \"{r}/state\"\nadults = [\"ana\"]\nlibrary = [\"{r}/books\"]\n{places}"
        ))
        .unwrap()
        .check_disk()
    }

    #[test]
    fn no_place_meets_the_library_whoever_reads_it() {
        let (_root, r) = disk();
        let place = |path: &str, read: &str| {
            format!("[[place]]\nname = \"B\"\npath = \"{r}{path}\"\nread = {read}\n")
        };
        for (path, read) in [
            // Even for adults alone: the drive's list of adults is not the
            // library's.
            ("/books", "\"adults\""),
            ("/books", "[\"ana\"]"),
            ("/books", "\"everyone\""),
            ("/books/kids", "\"everyone\""),
            // A place that holds the library holds its books too.
            ("", "\"adults\""),
        ] {
            let e = on_disk(&r, &place(path, read)).unwrap_err();
            assert!(e.contains("age rating"), "{path} {read}: {e}");
        }
        let e = on_disk(
            &r,
            &format!(
                "[[place]]\nname = \"M\"\npath = \"{r}/books/{{person}}\"\nwrite = \"self\"\n"
            ),
        )
        .unwrap_err();
        assert!(e.contains("age rating"), "{e}");
        assert_eq!(on_disk(&r, &place("/films", "\"adults\"")), Ok(()));
    }

    #[test]
    fn a_config_that_says_nothing_of_the_library_is_refused() {
        let e = Config::parse(
            "state = \"/s\"\nadults = [\"ana\"]\n[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n",
        )
        .unwrap_err();
        assert!(e.contains("library"), "{e}");
        Config::parse(
            "state = \"/s\"\nadults = [\"ana\"]\nlibrary = []\n[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n",
        )
        .unwrap();
    }

    #[test]
    fn a_link_to_the_library_is_the_library() {
        let (root, r) = disk();
        std::os::unix::fs::symlink(root.path().join("books"), root.path().join("shelf")).unwrap();
        let e = on_disk(
            &r,
            &format!("[[place]]\nname = \"S\"\npath = \"{r}/shelf\"\nread = \"everyone\"\n"),
        )
        .unwrap_err();
        assert!(e.contains("age rating"), "{e}");
    }

    #[test]
    fn each_file_is_under_one_rule() {
        let (_root, r) = disk();
        let two = |a: &str, b: &str| {
            format!(
                "[[place]]\nname = \"A\"\npath = \"{r}{a}\"\nread = \"adults\"\n\
                 [[place]]\nname = \"B\"\npath = \"{r}{b}\"\nread = \"adults\"\n"
            )
        };
        assert_eq!(on_disk(&r, &two("/family", "/films")), Ok(()));
        for (a, b) in [
            ("/family", "/family"),
            ("/home", "/home/{person}"),
            // The second holds the first (and the library: the overlap is
            // found first).
            ("/films", ""),
        ] {
            let places = two(a, b).replace(
                &format!("\"{r}/home/{{person}}\"\nread = \"adults\""),
                &format!("\"{r}/home/{{person}}\"\nread = \"self\""),
            );
            let e = on_disk(&r, &places).unwrap_err();
            assert!(e.contains("two rules"), "{a} {b}: {e}");
        }
    }

    #[test]
    fn a_folder_that_is_not_there_is_refused() {
        let (_root, r) = disk();
        let e = on_disk(
            &r,
            &format!("[[place]]\nname = \"A\"\npath = \"{r}/nope\"\nread = \"adults\"\n"),
        )
        .unwrap_err();
        assert!(e.contains("nope"), "{e}");
        let e = Config::parse(&format!(
            "state = \"/s\"\nadults = [\"ana\"]\nlibrary = [\"{r}/shelves\"]\n[[place]]\nname = \"A\"\npath = \"{r}/films\"\nread = \"adults\"\n"
        ))
        .unwrap()
        .check_disk()
        .unwrap_err();
        assert!(e.contains("library"), "{e}");
    }
}
