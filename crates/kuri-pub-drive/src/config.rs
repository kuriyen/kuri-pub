//! What the drive reads at start: its config (docs/drive.md, "Setting it
//! up").
//!
//! ```toml
//! # Where the drive keeps its key, the gateway's address, and the places.
//! state = "/var/lib/kuri-pub-drive"
//! # The folders it may make places in. The home's owners pick from what is in
//! # them, in the app, and nothing outside them is ever shared.
//! roots = ["/srv"]
//! # Folders in the roots that no place may meet and no one is shown: what
//! # other programs on this machine keep to themselves (default none).
//! keep_out = ["/srv/depot"]
//! # The largest file a put takes, in GiB (default 64).
//! max_file_gib = 64
//! # The folders pub's library serves, `[]` if none, for a home that has no
//! # setup to say so.
//! library = ["/srv/books"]
//! ```
//!
//! Which folders are places, and who reads and changes each, is not here: the
//! home's owners say it, and the drive keeps it in its state (`state.rs`).

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use kuri_pub::drive::MAX_FOLDER;
use serde::{Deserialize, Serialize};

/// The default of the largest file a put takes, in GiB.
pub const DEFAULT_MAX_FILE_GIB: u64 = 64;

/// The config as written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    roots: Vec<String>,
    #[serde(default)]
    keep_out: Vec<PathBuf>,
    #[serde(default)]
    library: Option<Vec<PathBuf>>,
    #[serde(default = "default_max")]
    max_file_gib: u64,
}

/// What a config that still lists places, or the adults, is told. It is
/// refused, not passed over: whoever wrote the list would take it to be in
/// force.
const MOVED: [(&str, &str); 2] = [
    (
        "place",
        "[[place]] is no longer read here: a home's owners add its places in the app, below the \
         folders that `roots` lists. Take them out (docs/drive.md, \"Places\")",
    ),
    (
        "adults",
        "adults is no longer read here: who is an adult is said once, for the whole home, to its \
         gateway. Take it out (docs/drive.md, \"Who\")",
    ),
];

fn default_max() -> u64 {
    DEFAULT_MAX_FILE_GIB
}

/// The drive's config, checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Where the drive keeps what it keeps.
    pub state: PathBuf,
    /// The folders it may make places in.
    pub roots: Vec<String>,
    /// The folders no place may meet, besides the drive's own state and the
    /// library's.
    pub keep_out: Vec<PathBuf>,
    /// The folders the library serves, if it is said here. What setup tells
    /// is added to them.
    pub library: Option<Vec<PathBuf>>,
    /// The largest file a put takes, in bytes.
    pub max_file: u64,
}

impl Config {
    /// Reads and checks the config at `path`. Its folders are looked at when
    /// the drive needs them.
    pub fn read(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Reads and checks a config's text.
    pub fn parse(text: &str) -> Result<Config, String> {
        // Before anything else that an old config has not or says otherwise.
        if let Ok(all) = toml::from_str::<toml::Table>(text) {
            for (key, instead) in MOVED {
                if all.contains_key(key) {
                    return Err(instead.into());
                }
            }
        }
        toml::from_str::<Written>(text)
            .map_err(|e| e.to_string())?
            .checked()
    }

    /// The config that says these, for a program that starts the drive with
    /// none written for it alone. The library's folders are setup's to say.
    pub fn new(
        state: PathBuf,
        roots: Vec<String>,
        keep_out: Vec<PathBuf>,
        max_file_gib: Option<u64>,
    ) -> Result<Config, String> {
        let written = Written {
            state,
            roots,
            keep_out,
            library: None,
            max_file_gib: max_file_gib.unwrap_or(DEFAULT_MAX_FILE_GIB),
        };
        written.checked()
    }

    /// A file in the state.
    pub fn kept(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }
}

impl Written {
    fn checked(self) -> Result<Config, String> {
        let written = self;
        if written.max_file_gib == 0 {
            return Err("max_file_gib must be at least 1".into());
        }
        if written.roots.is_empty() {
            return Err("roots is empty: the drive could never have a place".into());
        }
        let mut seen = BTreeSet::new();
        for root in &written.roots {
            absolute(Path::new(root), "roots")?;
            if root.len() > MAX_FOLDER {
                return Err(format!("roots: {root} is over {MAX_FOLDER} bytes"));
            }
            if !seen.insert(root) {
                return Err(format!("roots: {root} is there twice"));
            }
        }
        for (folders, what) in [
            (&written.keep_out, "keep_out"),
            (written.library.as_ref().unwrap_or(&Vec::new()), "library"),
        ] {
            folders.iter().try_for_each(|at| absolute(at, what))?;
        }
        Ok(Config {
            state: written.state,
            roots: written.roots,
            keep_out: written.keep_out,
            library: written.library,
            max_file: written.max_file_gib.saturating_mul(1 << 30),
        })
    }
}

/// Refuses `path` unless it says where it is by itself.
pub(crate) fn absolute(path: &Path, what: &str) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(format!(
            "{what}: {} must be an absolute path, without ..",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_says_where_and_never_who() {
        let c = Config::parse(
            r#"
            state = "/var/lib/d"
            roots = ["/srv", "/mnt/usb"]
            keep_out = ["/srv/depot"]
            library = ["/srv/books"]
            max_file_gib = 2
            "#,
        )
        .unwrap();
        assert_eq!(c.roots, ["/srv", "/mnt/usb"]);
        assert_eq!(c.keep_out, [Path::new("/srv/depot")]);
        assert_eq!(c.library, Some(vec!["/srv/books".into()]));
        assert_eq!(c.max_file, 2 << 30);

        let least = Config::parse("state = \"/s\"\nroots = [\"/srv\"]\n").unwrap();
        assert_eq!(least.max_file, DEFAULT_MAX_FILE_GIB << 30);
        // Not said, which is not the same as none.
        assert_eq!(least.library, None);
        let none = Config::parse("state = \"/s\"\nroots = [\"/srv\"]\nlibrary = []\n").unwrap();
        assert_eq!(none.library, Some(vec![]));
    }

    /// A list from before says nothing now, so a config that has one is not
    /// taken: its writer is told where to say it.
    #[test]
    fn a_config_with_lists_that_are_elsewhere_now_is_refused() {
        for (list, instead) in [
            ("[[place]]\nname = \"A\"\npath = \"/a\"\n", "in the app"),
            ("adults = [\"ana\"]\n", "its gateway"),
            ("adults = []\n", "its gateway"),
        ] {
            // Whether or not it says the roots, which none did before.
            for roots in ["", "roots = [\"/srv\"]\n"] {
                let e = Config::parse(&format!("state = \"/s\"\n{roots}{list}")).unwrap_err();
                assert!(e.contains(instead), "{list}: {e}");
            }
        }
    }

    #[test]
    fn a_config_that_says_less_than_it_seems_is_refused() {
        for (more, why) in [
            ("", "roots"),
            ("roots = []", "never have a place"),
            ("roots = [\"srv\"]", "absolute"),
            ("roots = [\"/srv/../etc\"]", "absolute"),
            ("roots = [\"/srv\", \"/srv\"]", "twice"),
            ("roots = [\"/srv\"]\nkeep_out = [\"depot\"]", "keep_out"),
            ("roots = [\"/srv\"]\nlibrary = [\"books\"]", "library"),
            ("roots = [\"/srv\"]\nmax_file_gib = 0", "at least 1"),
            ("roots = [\"/srv\"]\nlibary = []", "unknown field"),
        ] {
            let e = Config::parse(&format!("state = \"/s\"\n{more}\n")).unwrap_err();
            assert!(e.contains(why), "{more:?}: {e}");
        }
        let long = format!(
            "state = \"/s\"\nroots = [\"/{}\"]\n",
            "r".repeat(MAX_FOLDER)
        );
        assert!(Config::parse(&long).unwrap_err().contains("is over"));
    }
}
