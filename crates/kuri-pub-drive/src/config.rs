//! What the drive reads at start: its config, and the places it serves
//! (docs/drive.md, "Places" and "Running it").
//!
//! ```toml
//! # Where the drive keeps its key and the gateway's address.
//! state = "/var/lib/kuri-pub-drive"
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
//! name = "Films"
//! path = "/volume1/films"
//! read = "adults"
//! kind = "video"
//! ```
//!
//! Who may read and who may write is a list of persons, or one of the words
//! `everyone`, `adults` or `self`, `self` only for a place with `{person}`,
//! which must be the last name of its path. Who is of the household, and who
//! of them is an adult, the gateway says on each request ([`Asker`]); the
//! config has no list of adults. Write takes in read. A place no one may read
//! is refused, as is one whose folder is, holds or is inside another place's:
//! each file is under one rule.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use kuri_link::Person;
use kuri_pub::drive::PlaceKind;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::asker::Asker;

/// The default of the largest file a put takes, in GiB.
pub const DEFAULT_MAX_FILE_GIB: u64 = 64;

/// What stands for each person's name in a place's path.
pub const PERSON: &str = "{person}";

/// The config as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    /// Only to say what to do instead: see [`ADULTS_MOVED`].
    #[serde(default)]
    adults: Option<IgnoredAny>,
    /// Required, `[]` if there is no library: left out, it would keep
    /// nothing from anyone without a word.
    library: Vec<PathBuf>,
    #[serde(default = "default_max")]
    max_file_gib: u64,
    #[serde(default)]
    place: Vec<WrittenPlace>,
}

/// What a config that still lists the adults is told. It is refused, not
/// passed over: whoever wrote the list would take it to be in force.
const ADULTS_MOVED: &str = "adults is no longer read here: who is an adult is said once, for the \
    whole home, to its gateway. Say it there for each person this lists \
    (`kuri-link-gateway pair phone --nothing --person NAME --adult`), then take the line out \
    (docs/drive.md, \"Who\")";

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
    /// Every person of the household.
    Everyone,
    /// The persons the household says are adults.
    Adults,
    /// In a place with `{person}`, the person whose folder it is.
    Owner,
    /// These persons, while they are of the household.
    Named(BTreeSet<String>),
}

impl Who {
    fn takes_in(&self, asker: &Asker) -> bool {
        match self {
            Who::Nobody => false,
            Who::Everyone | Who::Owner => true,
            Who::Adults => asker.adult(),
            Who::Named(names) => names.contains(asker.person()),
        }
    }

    /// Whether it can be no one, whoever is in the household.
    fn is_no_one(&self) -> bool {
        match self {
            Who::Nobody => true,
            Who::Named(names) => names.is_empty(),
            Who::Everyone | Who::Adults | Who::Owner => false,
        }
    }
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

impl PlaceRule {
    /// Whether `asker` may read it.
    pub fn may_read(&self, asker: &Asker) -> bool {
        self.read.takes_in(asker) || self.may_write(asker)
    }

    /// Whether `asker` may change it.
    pub fn may_write(&self, asker: &Asker) -> bool {
        self.write.takes_in(asker)
    }
}

/// The drive's config, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Where the drive keeps what it keeps.
    pub state: PathBuf,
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
        if written.adults.is_some() {
            return Err(ADULTS_MOVED.into());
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
            let rule = place_rule(place)?;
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
            library: written.library,
            max_file: written.max_file_gib.saturating_mul(1 << 30),
            places,
        })
    }

    /// Checks the folders on disk: each place's folder (for a place with
    /// `{person}`, the one that holds them) and the library's are there,
    /// and no place's is, holds or is inside another's, or the library's.
    ///
    /// No place meets the library's folders, whoever may read it: only the
    /// library knows a book's age rating, and a place for adults alone would
    /// be one word in this file away from giving every book to a minor.
    /// Adults manage the library's files at home, over the share.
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

fn place_rule(place: WrittenPlace) -> Result<PlaceRule, String> {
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
    if read.is_no_one() && write.is_no_one() {
        return Err(format!("{what}: no one may read it"));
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
            "state = \"/var/lib/d\"\nlibrary = [\"/books\"]\n{places}"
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
        let [ana, bo, cy] = [("ana", true), ("bo", false), ("cy", false)]
            .map(|(person, adult)| Asker::known(person, adult));
        assert!(mine.may_read(&cy) && mine.may_write(&cy));
        assert!(family.may_read(&cy) && !family.may_write(&cy));
        assert!(family.may_write(&bo));
        assert!(films.may_read(&ana) && !films.may_read(&bo));
        assert!(!films.may_write(&ana));
        // Who is an adult is the household's to say, not a name's.
        assert!(!films.may_read(&Asker::known("ana", false)));
        assert!(films.may_read(&Asker::known("bo", true)));
        assert_eq!(films.kind, PlaceKind::Video);
        assert_eq!(family.kind, PlaceKind::Files);
        assert_eq!(c.max_file, DEFAULT_MAX_FILE_GIB << 30);
    }

    /// A list from before says nothing now, so a config that has one is not
    /// taken: its writer is told where to say it.
    #[test]
    fn a_config_with_a_list_of_adults_of_its_own_is_refused() {
        for list in ["[\"ana\"]", "[]", "\"ana\""] {
            let e = Config::parse(&format!(
                "state = \"/s\"\nadults = {list}\nlibrary = []\n\
                 [[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n"
            ))
            .unwrap_err();
            assert!(e.contains("said once") && e.contains("--adult"), "{e}");
        }
    }

    #[test]
    fn write_takes_in_read() {
        let c = config("[[place]]\nname = \"A\"\npath = \"/a\"\nwrite = [\"bo\"]\n").unwrap();
        assert!(c.places[0].may_read(&Asker::known("bo", false)));
        assert!(!c.places[0].may_read(&Asker::known("ana", true)));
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
            "state = \"{r}/state\"\nlibrary = [\"{r}/books\"]\n{places}"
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
            // Even for adults alone: books are read through the library.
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
            "state = \"/s\"\n[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n",
        )
        .unwrap_err();
        assert!(e.contains("library"), "{e}");
        Config::parse(
            "state = \"/s\"\nlibrary = []\n[[place]]\nname = \"A\"\npath = \"/a\"\nread = \"adults\"\n",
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
            "state = \"/s\"\nlibrary = [\"{r}/shelves\"]\n[[place]]\nname = \"A\"\npath = \"{r}/films\"\nread = \"adults\"\n"
        ))
        .unwrap()
        .check_disk()
        .unwrap_err();
        assert!(e.contains("library"), "{e}");
    }
}
