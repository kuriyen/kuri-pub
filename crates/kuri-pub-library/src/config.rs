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
//! ```
//!
//! The persons are the file `persons` in the state: one line each, a
//! person's name (as the gateway pairs devices for them) and their Kavita
//! user's API key, separated by a space; `#` starts a comment. It is the
//! most valuable secret the bridge keeps, so the bridge starts only if the
//! file is its own user's and no one else may read or write it (mode 0600 or
//! narrower), and never shows a key.
//!
//! The file `admin` in the state, if it is there, holds one Kavita admin
//! user's API key, on a line of its own, kept as `persons` is. With it, the
//! bridge makes a Kavita user for a person it has no key for, the first
//! time that person's device asks, and adds them to `persons` itself; then
//! `persons` may start empty or not be there at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kuri_link::Person;
use serde::Deserialize;

use crate::kavita::ApiKey;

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
    check_private(path)?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_persons(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads the admin key at `path`, if there is one: `None` when no such
/// file exists. The file must be the running user's and no one else's.
pub fn read_admin(path: &Path) -> Result<Option<ApiKey>, String> {
    if !path.exists() {
        return Ok(None);
    }
    check_private(path)?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut keys = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty());
    match (keys.next(), keys.next()) {
        (Some(key), None) if !key.contains(char::is_whitespace) => Ok(Some(ApiKey::new(key))),
        _ => Err(format!("{}: one key on a line of its own", path.display())),
    }
}

/// Adds `person` with `key` to the persons file at `path`, made if it is
/// not there. The file is written whole beside it and renamed into place,
/// so it is never seen half-written, and is private from its first byte.
/// An error never shows the key.
pub fn add_person(path: &Path, person: &Person, key: &ApiKey) -> Result<(), String> {
    use std::io::Write;
    let original = if path.exists() {
        check_private(path)?;
        std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?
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
    // Changed meanwhile? Then keep that, and fail this one: the caller
    // undoes it, and the next try reads it. This narrows the window, and
    // does not close it: `persons` is changed by hand only while the bridge
    // is stopped.
    let now = std::fs::read_to_string(path).unwrap_or_default();
    let unchanged = written.and_then(|()| {
        if now == original {
            Ok(())
        } else {
            Err(std::io::Error::other(
                "changed while the bridge was adding to it",
            ))
        }
    });
    let renamed = unchanged.and_then(|()| std::fs::rename(&new, path));
    if let Err(e) = renamed {
        let _ = std::fs::remove_file(&new);
        return Err(format!("{}: {e}", path.display()));
    }
    if let Some(dir) = path.parent() {
        // The rename lasts once the directory does.
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Removes what a write of the persons file at `path` left when the bridge
/// stopped in the middle of it: a copy of every key, beside the file.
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
    // Only names `add_person` gives: the prefix, then a number, `-` and a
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
            return Err(format!("line {n}: a person's name and their key"));
        };
        let person =
            Person::new(name).map_err(|e| format!("line {n}: {name:?} is not a name: {e}"))?;
        if persons.insert(person, ApiKey::new(key)).is_some() {
            return Err(format!("line {n}: {name} is listed twice"));
        }
    }
    Ok(persons)
}

/// Refuses a file that someone other than its owner may read or write, or
/// that is not the running user's.
#[cfg(unix)]
pub fn check_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.mode() & 0o077 != 0 {
        return Err(format!(
            "{} holds keys: others may open it (mode {:o}); make it 0600",
            path.display(),
            meta.mode() & 0o777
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
        }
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
