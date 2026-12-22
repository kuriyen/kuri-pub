//! The follower's configuration: one TOML file. Nothing about a machine is
//! in the code; which app, which channels and where they are served is
//! this file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-follow"  # its key, and the gateway's address
//! kind = "app"
//! name = "pub-page"
//! every_secs = 5                       # how often it looks; the default
//!
//! [[follow]]
//! channel = "stable"
//! root = "/srv/pub/stable"             # a link the web server serves
//! changes = true                       # versions this home changed, too
//!
//! [[follow]]
//! channel = "beta"
//! root = "/srv/pub-beta/beta"
//! ```
//!
//! Without `changes = true` a root is never moved to a version the home's
//! builder made: the address of a page that speaks for an owner, such as
//! setup's or the assistant's, must not say it. The file is no part of any
//! app's source, so no change to an app can.
//!
//! A relative path is taken from the file's own directory; a key the file
//! does not know is refused. Under `state` the follower keeps `client.key`,
//! and `home`, the gateway's address, paired the first time from a device
//! ticket left as `home.ticket` (the pairing ought to be read-only).

use std::path::{Path, PathBuf};
use std::time::Duration;

use kuri_pub::{Channel, Kind, Name};
use serde::Deserialize;

use crate::follow::Follow;

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

/// The configuration, as read and checked.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the follower keeps its key and the gateway's address.
    pub state: PathBuf,
    /// How often it looks at each channel.
    pub every: Duration,
    /// What it follows.
    pub follows: Vec<Follow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    state: PathBuf,
    kind: String,
    name: String,
    #[serde(default = "five")]
    every_secs: u64,
    follow: Vec<FollowFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowFile {
    channel: String,
    root: PathBuf,
    #[serde(default)]
    changes: bool,
}

fn five() -> u64 {
    5
}

impl Config {
    /// Reads `path`.
    pub fn read(path: &Path) -> Result<Config, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let size = std::fs::metadata(path).map_err(|e| at(&e))?.len();
        if size > MAX_CONFIG {
            return Err(at(&format!("over {MAX_CONFIG} bytes")));
        }
        let text = std::fs::read_to_string(path).map_err(|e| at(&e))?;
        let file: File = toml::from_str(&text).map_err(|e| at(&e))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let resolve = |p: PathBuf| if p.is_relative() { dir.join(p) } else { p };
        let kind = Kind::new(&file.kind).map_err(|e| at(&e))?;
        let name = Name::new(&file.name).map_err(|e| at(&e))?;
        if file.follow.is_empty() {
            return Err(at(&"no [[follow]]: nothing to follow"));
        }
        if file.every_secs == 0 {
            return Err(at(&"every_secs is 0"));
        }
        let mut follows: Vec<Follow> = Vec::new();
        for f in file.follow {
            // As its components: `www/stable/` and `www/stable/.` are
            // `www/stable`, which the link is renamed onto; with the slash
            // a rename onto it fails, and a look at it follows the link.
            let root: PathBuf = resolve(f.root).components().collect();
            if root.file_name().is_none() {
                return Err(at(&format!("{} names no link", root.display())));
            }
            if follows.iter().any(|o| o.root == root) {
                return Err(at(&format!("{} is followed twice", root.display())));
            }
            follows.push(Follow {
                kind: kind.clone(),
                name: name.clone(),
                channel: Channel::new(&f.channel).map_err(|e| at(&e))?,
                root,
                changes: f.changes,
            });
        }
        Ok(Config {
            state: resolve(file.state),
            every: Duration::from_secs(file.every_secs),
            follows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("follow.toml");
        std::fs::write(&path, text).unwrap();
        Config::read(&path)
    }

    const WHOLE: &str = r#"
state = "state"
kind = "app"
name = "pub-page"
[[follow]]
channel = "stable"
root = "www/stable"
[[follow]]
channel = "preview"
root = "/srv/preview"
changes = true
"#;

    #[test]
    fn a_whole_file_and_its_defaults() {
        let c = read(WHOLE).unwrap();
        assert!(c.state.is_absolute() && c.state.ends_with("state"));
        assert_eq!(c.every, Duration::from_secs(5));
        assert_eq!(c.follows.len(), 2);
        assert!(c.follows[0].root.is_absolute());
        assert_eq!(c.follows[1].root, Path::new("/srv/preview"));
        assert_eq!(c.follows[1].channel.as_str(), "preview");
        assert!(!c.follows[0].changes, "only where it is said");
        assert!(c.follows[1].changes);
        let c = read(&WHOLE.replace("/srv/preview", "/srv/preview/.")).unwrap();
        assert_eq!(c.follows[1].root.as_os_str(), "/srv/preview");
    }

    #[test]
    fn what_it_refuses() {
        for (text, why) in [
            (
                WHOLE.replace("root = \"/srv/preview\"", "root = \"www/stable\""),
                "twice",
            ),
            (
                WHOLE.replace("root = \"/srv/preview\"", "root = \"www/stable/\""),
                "twice",
            ),
            (
                WHOLE
                    .replace("chanel", "x")
                    .replace("channel = \"stable\"", "chanel = \"stable\""),
                "unknown field",
            ),
            (
                WHOLE.replace("name = \"pub-page\"", "name = \"\""),
                "follow.toml",
            ),
            (format!("every_secs = 0\n{WHOLE}"), "every_secs is 0"),
            (
                WHOLE.split("[[follow]]").next().unwrap().to_owned(),
                "follow",
            ),
        ] {
            let e = read(&text).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
    }
}
