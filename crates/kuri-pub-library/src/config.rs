//! What the bridge reads at start: its config, and the persons it serves.
//!
//! The config is TOML and names no secret:
//!
//! ```toml
//! # Kavita's address on the home network.
//! kavita = "http://127.0.0.1:5000"
//! # Where the bridge keeps its key, the gateway's address, its persons and
//! # its cache.
//! state = "/var/lib/kuri-pub-library"
//! # The most the cache holds, in MiB (default 4096).
//! cache_mib = 4096
//! # The width a drawn page is drawn at, in pixels (default 1600).
//! page_width = 1600
//!
//! # The books share, mounted read-only on the bridge's host: for reading a
//! # PDF's pages without Kavita copying the file whole first, and for setup
//! # to make libraries of its folders. Without it, neither.
//! [disk]
//! # Where Kavita has the share, as its paths start.
//! kavita = "/media"
//! # Where the bridge has the same share mounted, read-only.
//! mount = "/library"
//! # Where the machine that stores the files has it. Only setup needs it.
//! share = "/volume1/books"
//! ```
//!
//! Who reads what is not said here: an owner says it in the app, and the
//! bridge keeps it in its state ([`crate::rules`]). A config from before said
//! it in a table `[readers]`, which is moved there at the first start and read
//! no more after that.
//!
//! The persons are the file `persons` in the state: one line each, a
//! person's name (as the gateway pairs devices for them) and their Kavita
//! user's API key, separated by a space; `#` starts a comment. It is the
//! most valuable secret the bridge keeps, so the bridge starts only if the
//! file is its own user's and no one else may read or write it (mode 0600 or
//! narrower), and never shows a key.
//!
//! The file `admin` in the state holds one Kavita admin user's API key, on a
//! line of its own, kept as `persons` is. The bridge writes it when it makes
//! itself an admin, or someone puts one there by hand. With
//! it, the bridge makes a Kavita user for a person it has no key for, the
//! first time that person's device asks, and adds them to `persons` itself. It
//! weighs more than `persons`: whoever holds it holds the whole of Kavita.
//!
//! A user the bridge made is given what the rules say: an adult the adults'
//! libraries with no age limit, anyone else the minors' and their age limit.
//! Who is an adult the gateway says on each request
//! ([`Asker`](crate::asker::Asker)); there is no list of them here.
//!
//! What each was last given is kept in `given` in the state. When what the
//! rules and the household say is something else, the bridge changes the user
//! before it answers them; until then, what an admin changes for them in
//! Kavita stands. Without `given`, or without a person in it, the bridge asks
//! Kavita what they have, and changes it if need be.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kuri_link::Person;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::kavita::{Access, ApiKey, Password};

/// What the bridge last gave each Kavita user it made.
pub type Given = BTreeMap<Person, Access>;

/// The cache's default size, in MiB.
pub const DEFAULT_CACHE_MIB: u64 = 4096;
/// The default width of a drawn page, in pixels.
pub const DEFAULT_PAGE_WIDTH: u32 = 1600;
/// The widest a page is drawn, in pixels.
pub const MAX_PAGE_WIDTH: u32 = 6000;

/// The bridge's config.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Kavita's address.
    pub kavita: String,
    /// Where the bridge keeps what it keeps.
    pub state: PathBuf,
    /// The most the cache holds, in MiB.
    #[serde(default = "default_cache")]
    pub cache_mib: u64,
    /// The width a drawn page is drawn at, in pixels.
    #[serde(default = "default_width")]
    pub page_width: u32,
    /// Who reads what, as a config from before says it.
    #[serde(default)]
    pub readers: Option<Readers>,
    /// The books share, mounted read-only for the bridge.
    #[serde(default)]
    pub disk: Option<DiskConfig>,
}

/// Where the books share is: for the bridge, for Kavita, and where the files
/// are stored.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskConfig {
    /// Where Kavita has the share: the start of the paths it gives.
    pub kavita: PathBuf,
    /// Where the bridge has the same share mounted, read-only.
    pub mount: PathBuf,
    /// Where the machine that stores the files has it: the start of the paths
    /// setup gives.
    #[serde(default)]
    pub share: Option<PathBuf>,
}

/// The highest age rating Kavita knows (X18+).
pub const MAX_AGE_RATING: i32 = 14;

/// Who reads what, as a config from before says it: read once, into the
/// bridge's own rules ([`crate::rules::move_in`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Readers {
    /// The libraries, by name, an adult's user may read.
    pub adult_libraries: Vec<String>,
    /// The libraries, by name, a minor's user may read.
    pub minor_libraries: Vec<String>,
    /// The highest age rating a minor's user may read, as Kavita numbers it.
    pub minor_age_rating: i32,
    /// Whether a minor's user is shown series with no age rating.
    pub minor_include_unknowns: bool,
    /// Whether it lists the adults too, as one did before the household said
    /// who they are. Whatever is in the list says nothing any more, and does
    /// not keep the bridge from starting.
    #[serde(default, deserialize_with = "is_there")]
    pub adults: bool,
}

fn is_there<'de, D: serde::Deserializer<'de>>(list: D) -> Result<bool, D::Error> {
    IgnoredAny::deserialize(list).map(|_| true)
}

impl Readers {
    fn check(&self) -> Result<(), String> {
        if !(0..=MAX_AGE_RATING).contains(&self.minor_age_rating) {
            return Err(format!(
                "readers.minor_age_rating must be one of Kavita's ratings, 0 to {MAX_AGE_RATING}"
            ));
        }
        for (list, names) in [
            ("adult_libraries", &self.adult_libraries),
            ("minor_libraries", &self.minor_libraries),
        ] {
            let mut seen = std::collections::BTreeSet::new();
            for name in names {
                if name.trim().is_empty() {
                    return Err(format!("readers.{list} has an empty name"));
                }
                if !seen.insert(name) {
                    return Err(format!("readers.{list} names {name:?} twice"));
                }
            }
        }
        // A library only minors were given would go to anyone the gateway
        // does not say is an adult, and to no adult: refused, so that what
        // is not said only ever gives less.
        if let Some(name) = self
            .minor_libraries
            .iter()
            .find(|m| !self.adult_libraries.contains(m))
        {
            return Err(format!(
                "readers.minor_libraries names {name:?}, which adult_libraries does not: \
                 give adults every library minors are given"
            ));
        }
        Ok(())
    }
}

fn default_cache() -> u64 {
    DEFAULT_CACHE_MIB
}

fn default_width() -> u32 {
    DEFAULT_PAGE_WIDTH
}

impl Config {
    /// Reads and checks the config at `path`.
    pub fn read(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Reads and checks a config's text.
    pub fn parse(text: &str) -> Result<Config, String> {
        let config: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.cache_mib == 0 {
            return Err("cache_mib must be at least 1".into());
        }
        if !(1..=MAX_PAGE_WIDTH).contains(&config.page_width) {
            return Err(format!("page_width must be 1 to {MAX_PAGE_WIDTH}"));
        }
        if let Some(readers) = &config.readers {
            readers.check()?;
        }
        if let Some(disk) = &config.disk {
            let given = [("kavita", &disk.kavita), ("mount", &disk.mount)];
            let share = disk.share.iter().map(|share| ("share", share));
            for (name, path) in given.into_iter().chain(share) {
                let plain = path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                });
                if !path.is_absolute() || !plain {
                    return Err(format!(
                        "disk.{name} must be an absolute path of plain names"
                    ));
                }
            }
        }
        Ok(config)
    }

    /// A file the bridge keeps in its state.
    pub fn kept(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }

    /// The cache's size limit in bytes.
    pub fn cache_bytes(&self) -> u64 {
        self.cache_mib.saturating_mul(1 << 20)
    }
}

/// Each person the bridge serves, with their Kavita key.
pub type Persons = BTreeMap<Person, ApiKey>;

/// Reads the persons file at `path`, which must be the running user's and
/// no one else's.
pub fn read_persons(path: &Path) -> Result<Persons, String> {
    let text = read_private(path)?;
    parse_persons(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// What a file that holds a secret says. It must be the running user's and no
/// one else's.
fn read_private(path: &Path) -> Result<String, String> {
    check_private(path)?;
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads the admin key at `path`, if there is one: `None` when no such
/// file exists. The file must be the running user's and no one else's.
pub fn read_admin(path: &Path) -> Result<Option<ApiKey>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = read_private(path)?;
    let mut keys = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty());
    match (keys.next(), keys.next()) {
        (Some(key), None) if !key.contains(char::is_whitespace) => Ok(Some(ApiKey::new(key))),
        _ => Err(format!("{}: one key on a line of its own", path.display())),
    }
}

/// Writes `key` as the admin key at `path`, for good once this returns. An
/// error never shows it.
pub fn write_admin(path: &Path, key: &ApiKey) -> Result<(), String> {
    if !key.fits() {
        return Err(format!("{}: the admin's key is not one", path.display()));
    }
    keep(path, &format!("{}\n", key.secret()))
}

/// Reads the password of the admin the bridge made from the file at `path`,
/// if there is one, as [`read_admin`] reads their key.
pub fn read_password(path: &Path) -> Result<Option<Password>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = read_private(path)?;
    Password::read(text.trim())
        .map(Some)
        .ok_or_else(|| format!("{}: not a password the bridge made", path.display()))
}

/// Writes the password of the admin the bridge is about to make at `path`,
/// for good once this returns. An error never shows it.
pub fn write_password(path: &Path, password: &Password) -> Result<(), String> {
    keep(path, &format!("{}\n", password.secret()))
}

/// Refuses to put a secret where the file at `path` goes, if others may look
/// into the directory.
pub fn check_state(path: &Path) -> Result<(), String> {
    check_private(path.parent().unwrap_or(Path::new(".")))
}

/// Takes `person` out of the persons file at `path`, for good once this
/// returns, and leaves everyone else's line as it is. Whether they were in
/// it.
pub fn remove_person(path: &Path, person: &Person) -> Result<bool, String> {
    if !path.exists() {
        return Ok(false);
    }
    let text = read_private(path)?;
    let theirs = |line: &&str| {
        let line = line.split('#').next().unwrap_or("");
        line.split_whitespace().next() == Some(person.as_str())
    };
    let kept: String = text
        .split_inclusive('\n')
        .filter(|line| !theirs(line))
        .collect();
    if kept == text {
        return Ok(false);
    }
    keep(path, &kept)?;
    Ok(true)
}

/// Adds `person` with `key` to the persons file at `path`, made if it is
/// not there. An error never shows the key.
pub fn add_person(path: &Path, person: &Person, key: &ApiKey) -> Result<(), String> {
    let original = if path.exists() {
        read_private(path)?
    } else {
        String::new()
    };
    let mut text = original.clone();
    if !key.fits() {
        return Err(format!("{}: {person}'s key is not one", path.display()));
    }
    if parse_persons(&text)?.contains_key(person) {
        return Err(format!("{}: {person} is there already", path.display()));
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("{person}  {}\n", key.secret()));
    // Changed meanwhile? Then keep that, and fail this one: the caller
    // undoes it, and the next try reads it. This narrows the window, and
    // does not close it: `persons` is changed by hand only while the bridge
    // is stopped.
    replace(path, &text, || {
        let now = std::fs::read_to_string(path).unwrap_or_default();
        if now == original {
            Ok(())
        } else {
            Err(std::io::Error::other(
                "changed while the bridge was adding to it",
            ))
        }
    })
}

/// Reads what the bridge last gave each user it made from the file at
/// `path`; nothing if there is none.
pub fn read_given(path: &Path) -> Result<Given, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Given::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let given: BTreeMap<String, Access> =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    given
        .into_iter()
        .map(|(name, access)| {
            let person = Person::new(name).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok((person, access))
        })
        .collect()
}

/// Writes `given` as the file at `path`, whole and in one step, and there for
/// good once this returns: the one before never comes back, not even after a
/// power failure, to say what is no longer so.
pub fn write_given(path: &Path, given: &Given) -> Result<(), String> {
    let given: BTreeMap<&str, &Access> = given
        .iter()
        .map(|(person, access)| (person.as_str(), access))
        .collect();
    let mut text =
        serde_json::to_string_pretty(&given).map_err(|e| format!("{}: {e}", path.display()))?;
    text.push('\n');
    keep(path, &text)
}

/// Makes `text` the file at `path`, whole and in one step, and there for good
/// once this returns.
pub(crate) fn keep(path: &Path, text: &str) -> Result<(), String> {
    replace(path, text, || Ok(()))?;
    sync_dir(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Makes `text` the file at `path`, if `still` agrees just before: written
/// whole beside it and renamed into place, so it is never seen half-written,
/// and private from its first byte.
fn replace(
    path: &Path,
    text: &str,
    still: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    use std::io::Write;
    // A name no one else's write takes: this process's, and this moment's.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let new = path.with_extension(format!("new-{}-{stamp}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&new).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let renamed = written
        .and_then(|()| still())
        .and_then(|()| std::fs::rename(&new, path));
    if let Err(e) = renamed {
        let _ = std::fs::remove_file(&new);
        return Err(format!("{}: {e}", path.display()));
    }
    // It has the name, so whatever this says it is written.
    let _ = sync_dir(path);
    Ok(())
}

/// Brings the names in the directory of the file at `path` to the disk: a
/// rename lasts once its directory does.
fn sync_dir(path: &Path) -> std::io::Result<()> {
    // Elsewhere a directory cannot be opened to be synced.
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Removes what a write of the file at `path` left beside it when the bridge
/// stopped in the middle of it: for the persons file, a copy of every key.
pub fn clear_unfinished(path: &Path) -> Result<(), String> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(());
    };
    let prefix = format!("{}.new-", name.to_string_lossy());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    // Only names `replace` gives: the prefix, then a number, `-` and a
    // number.
    let its = |name: &str| {
        name.strip_prefix(&prefix)
            .and_then(|rest| rest.split_once('-'))
            .is_some_and(|(pid, stamp)| {
                let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                digits(pid) && digits(stamp)
            })
    };
    for entry in entries.flatten() {
        if its(&entry.file_name().to_string_lossy()) {
            std::fs::remove_file(entry.path())
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Reads the persons file's text. An error names the line, never its key.
pub fn parse_persons(text: &str) -> Result<Persons, String> {
    let mut persons = Persons::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let n = n + 1;
        let mut words = line.split_whitespace();
        let (Some(name), Some(key), None) = (words.next(), words.next(), words.next()) else {
            return Err(format!("line {n}: not a person's name and their key"));
        };
        let person = Person::new(name).map_err(|_| format!("line {n}: not a person's name"))?;
        if persons.insert(person, ApiKey::new(key)).is_some() {
            return Err(format!("line {n}: a person listed before"));
        }
    }
    Ok(persons)
}

/// Refuses a file, or a directory, that someone other than its owner may read
/// or write, or that is not the running user's.
#[cfg(unix)]
pub fn check_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{} holds keys: others may open it (mode {:o}); make it {}",
            path.display(),
            meta.mode() & 0o777,
            if meta.is_dir() { "0700" } else { "0600" }
        ));
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { geteuid() };
    if meta.uid() != me {
        return Err(format!(
            "{} holds keys and is another user's; it must be the bridge's own",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
unsafe extern "C" {
    fn geteuid() -> u32;
}

/// The bridge keeps keys only where a file can be its owner's alone.
#[cfg(not(unix))]
pub fn check_private(path: &Path) -> Result<(), String> {
    Err(format!(
        "{}: this host cannot keep a file private to one user",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rules;

    #[test]
    fn a_config_needs_kavita_and_state_and_takes_nothing_unknown() {
        let config = Config::parse("kavita = \"http://k\"\nstate = \"/s\"\n").unwrap();
        assert_eq!(config.cache_mib, DEFAULT_CACHE_MIB);
        assert_eq!(config.page_width, DEFAULT_PAGE_WIDTH);
        assert!(Config::parse("state = \"/s\"\n").is_err());
        assert!(Config::parse("kavita = \"http://k\"\nstate = \"/s\"\nkey = \"x\"\n").is_err());
        assert!(Config::parse("kavita = \"k\"\nstate = \"/s\"\ncache_mib = 0\n").is_err());
        assert!(Config::parse("kavita = \"k\"\nstate = \"/s\"\npage_width = 0\n").is_err());
        assert!(Config::parse("kavita = \"k\"\nstate = \"/s\"\npage_width = 6001\n").is_err());
    }

    #[test]
    fn persons_are_a_name_and_a_key_a_line_and_an_error_never_shows_a_key() {
        let persons = parse_persons("# who\nana KEY-A\n\nbo KEY-B # his\n").unwrap();
        assert_eq!(persons.len(), 2);
        assert_eq!(persons[&Person::new("ana").unwrap()], ApiKey::new("KEY-A"));
        assert_eq!(format!("{persons:?}").matches("KEY").count(), 0);
        for (text, secret) in [
            ("ana\n", ""),
            ("ana SECRET-1 extra\n", "SECRET-1"),
            ("Ana SECRET-2\n", "SECRET-2"),
            ("ana SECRET-3\nana SECRET-4\n", "SECRET-4"),
        ] {
            let e = parse_persons(text).unwrap_err();
            assert!(secret.is_empty() || !e.contains(secret), "{e}");
            // Only the line is named: not the name, not the key.
            assert!(!e.to_lowercase().contains("ana"), "{e}");
            assert!(e.starts_with("line "), "{e}");
        }
    }

    const READERS: &str = "kavita = \"k\"\nstate = \"/s\"\n[readers]\n\
        adult_libraries = [\"Comics\", \"Books\", \"Children\"]\n\
        minor_libraries = [\"Children\"]\n\
        minor_age_rating = 2\n\
        minor_include_unknowns = true\n";

    #[test]
    fn the_lists_of_a_config_from_before_are_read() {
        let readers = Config::parse(READERS).unwrap().readers.unwrap();
        assert_eq!(readers.adult_libraries, ["Comics", "Books", "Children"]);
        assert_eq!(readers.minor_libraries, ["Children"]);
        assert_eq!(readers.minor_age_rating, 2);
        assert!(readers.minor_include_unknowns && !readers.adults);
        let none = Config::parse("kavita = \"k\"\nstate = \"/s\"\n").unwrap();
        assert_eq!(none.readers, None);
    }

    #[test]
    fn the_disk_table_names_absolute_plain_paths() {
        let base = "kavita = \"k\"\nstate = \"/s\"\n[disk]\n";
        let disk = Config::parse(&format!(
            "{base}kavita = \"/media\"\nmount = \"/library\"\n"
        ))
        .unwrap()
        .disk
        .unwrap();
        assert_eq!(disk.kavita, Path::new("/media"));
        assert_eq!(disk.mount, Path::new("/library"));
        assert_eq!(disk.share, None);
        let both = "kavita = \"/media\"\nmount = \"/library\"\n";
        let shared = Config::parse(&format!("{base}{both}share = \"/volume1/books\"\n"));
        let share = shared.unwrap().disk.unwrap().share.unwrap();
        assert_eq!(share, Path::new("/volume1/books"));
        for share in ["books", "/volume1/../etc"] {
            let text = format!("{base}{both}share = \"{share}\"\n");
            assert!(Config::parse(&text).unwrap_err().contains("disk.share"));
        }
        for bad in [
            "kavita = \"media\"\nmount = \"/library\"\n",
            "kavita = \"/media\"\nmount = \"/library/../etc\"\n",
            "kavita = \"/media\"\n",
            "kavita = \"/media\"\nmount = \"/library\"\nwrite = true\n",
        ] {
            assert!(Config::parse(&format!("{base}{bad}")).is_err(), "{bad}");
        }
    }

    /// A list of the adults says nothing any more. A home whose config still
    /// has one goes on running, and is told so.
    #[test]
    fn a_list_of_adults_is_seen_and_not_read() {
        for list in ["[\"ana\"]", "[]", "\"ana\"", "[{ a = 1 }]"] {
            let config = Config::parse(&format!("{READERS}adults = {list}\n")).unwrap();
            assert!(config.readers.unwrap().adults, "{list}");
        }
    }

    #[test]
    fn what_was_given_is_read_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("given");
        assert_eq!(read_given(&at).unwrap(), Given::new(), "none yet");
        let rules = Rules::from(&Config::parse(READERS).unwrap().readers.unwrap());
        let person = |name: &str| Person::new(name).unwrap();
        let mut given = Given::from([(person("ana"), rules.access(true))]);
        write_given(&at, &given).unwrap();
        assert_eq!(read_given(&at).unwrap(), given);
        given.insert(person("bo"), rules.access(false));
        write_given(&at, &given).unwrap();
        assert_eq!(read_given(&at).unwrap(), given);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&at).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        for broken in [
            "",
            "{",
            "[]",
            "{\"Ana\": {}}",
            "{\"ana\": {\"libraries\": []}}",
        ] {
            std::fs::write(&at, broken).unwrap();
            assert!(read_given(&at).is_err(), "{broken}");
        }
    }

    #[test]
    fn a_readers_table_that_cannot_be_meant_is_refused() {
        for (from, to) in [
            ("minor_age_rating = 2", "minor_age_rating = 15"),
            ("minor_age_rating = 2", "minor_age_rating = -1"),
            ("[\"Children\"]", "[\"Children\", \"Children\"]"),
            ("[\"Children\"]", "[\" \"]"),
            // A library only minors are given.
            (
                "minor_libraries = [\"Children\"]",
                "minor_libraries = [\"Attic\"]",
            ),
            ("minor_include_unknowns = true\n", ""),
            ("minor_age_rating", "minor_age"),
        ] {
            let text = READERS.replace(from, to);
            assert_ne!(text, READERS);
            assert!(Config::parse(&text).is_err(), "{to}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_secret_is_read_as_it_was_written_and_only_if_it_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (admin, word) = (dir.path().join("admin"), dir.path().join("admin-password"));
        assert_eq!(read_admin(&admin).unwrap(), None);
        assert!(read_password(&word).unwrap().is_none());
        let (key, password) = (
            ApiKey::new("KEY-A-0123456789abcdef"),
            Password::new().unwrap(),
        );
        write_admin(&admin, &key).unwrap();
        write_password(&word, &password).unwrap();
        assert_eq!(read_admin(&admin).unwrap(), Some(key));
        assert_eq!(read_password(&word).unwrap(), Some(password.clone()));
        let shown = format!("{password:?}");
        assert!(!shown.contains(password.secret()), "{shown}");
        // One that is not a key at all, or not a password of the bridge's.
        let broken = ApiKey::new("SECRET-KEY-0123456\nbo SECRET-KEY-6543210");
        let e = write_admin(&admin, &broken).unwrap_err();
        assert!(!e.contains("SECRET"), "{e}");
        assert!(read_admin(&admin).unwrap().is_some(), "as it was");
        for path in [&admin, &word] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        assert!(read_admin(&admin).unwrap_err().contains("0600"));
        assert!(read_password(&word).unwrap_err().contains("0600"));
        std::fs::set_permissions(&word, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&word, "SECRET").unwrap();
        let e = read_password(&word).unwrap_err();
        assert!(!e.contains("SECRET"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_person_taken_out_leaves_everyone_else_as_they_are() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("persons");
        let person = |name: &str| Person::new(name).unwrap();
        assert!(!remove_person(&path, &person("bo")).unwrap());
        let text = "# who\nbob KEY-1\n  bo  KEY-2 # his\n# bo was here\nana KEY-3";
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(remove_person(&path, &person("bo")).unwrap());
        let left = std::fs::read_to_string(&path).unwrap();
        assert_eq!(left, "# who\nbob KEY-1\n# bo was here\nana KEY-3");
        assert!(!remove_person(&path, &person("bo")).unwrap());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_person_added_is_read_back_and_the_file_stays_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("persons");
        let ana = Person::new("ana").unwrap();
        let bo = Person::new("bo").unwrap();
        add_person(&path, &ana, &ApiKey::new("KEY-A-0123456789abcdef")).unwrap();
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap() + "# kept\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        add_person(&path, &bo, &ApiKey::new("KEY-B-0123456789abcdef")).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let persons = read_persons(&path).unwrap();
        assert_eq!(persons[&ana], ApiKey::new("KEY-A-0123456789abcdef"));
        assert_eq!(persons[&bo], ApiKey::new("KEY-B-0123456789abcdef"));
        assert!(std::fs::read_to_string(&path).unwrap().contains("# kept"));
        let e = add_person(&path, &bo, &ApiKey::new("SECRET-C-0123456789abcdef")).unwrap_err();
        assert!(!e.contains("SECRET"), "{e}");
        assert_eq!(
            read_persons(&path).unwrap()[&bo],
            ApiKey::new("KEY-B-0123456789abcdef")
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "persons")
            .collect();
        assert!(left.is_empty(), "{left:?}");
        // A key that could break the file is not written.
        let cy = Person::new("cy").unwrap();
        for bad in [
            "SHORT-KEY",
            "SECRET-KEY-0123456\nbo  SECRET-KEY-6543210",
            "SECRET-KEY-0123#456",
        ] {
            let e = add_person(&path, &cy, &ApiKey::new(bad)).unwrap_err();
            assert!(!e.contains("SECRET"), "{e}");
        }
        assert_eq!(read_persons(&path).unwrap().len(), 2);
        // Into a file others may open, nothing is added.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(add_person(&path, &cy, &ApiKey::new("KEY-C-0123456789abcdef")).is_err());
    }

    #[test]
    fn what_a_stopped_write_left_is_cleared_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("persons");
        for name in [
            "persons",
            "persons.new-12-345",
            "persons.new-9-1",
            "persons.new-backup",
            "persons.new-12-",
            "personsx",
            "admin",
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        clear_unfinished(&path).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "admin",
                "persons",
                "persons.new-12-",
                "persons.new-backup",
                "personsx"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_admin_key_is_one_private_line_or_none() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("admin");
        assert_eq!(read_admin(&path).unwrap(), None);
        std::fs::write(&path, "# Kavita admin\nADMIN-KEY\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_admin(&path).unwrap(), Some(ApiKey::new("ADMIN-KEY")));
        for bad in ["\n", "A B\n", "SECRET-1\nSECRET-2\n"] {
            std::fs::write(&path, bad).unwrap();
            let e = read_admin(&path).unwrap_err();
            assert!(!e.contains("SECRET"), "{e}");
        }
        std::fs::write(&path, "ADMIN-KEY\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(read_admin(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_persons_file_others_may_open_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("persons");
        std::fs::write(&path, "ana KEY\n").unwrap();
        for mode in [0o644, 0o640, 0o604, 0o620, 0o602] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(read_persons(&path).is_err(), "{mode:o}");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_persons(&path).unwrap().len(), 1);
    }
}
