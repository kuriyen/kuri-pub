//! The bridge's configuration: one TOML file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-tinker"            # keys and addresses
//!
//! [[conversation]]
//! person = "ana"                                # as the household names them
//! account = "ana"                               # whose assistant it is
//! app = "pub"                                   # what the assistant knows this app as
//! at = "/run/user/1000/tinker/pub.sock"   # where its program answers
//! ```
//!
//! A conversation is one person's, and a socket is one conversation's: two
//! people who shared one would read and answer each other's questions. What
//! the program at the socket says it is must be the `account` and the `app`
//! written here, so a wrong path shows no one someone else's conversation.
//!
//! Relative paths are taken from the file's own directory; a key the file
//! does not know is refused.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kuri_link::Person;
use serde::Deserialize;

use crate::host::Host;

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    conversation: Vec<Conversation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Conversation {
    person: String,
    account: String,
    app: String,
    at: PathBuf,
}

/// The configuration, as read and checked.
#[derive(Debug)]
pub struct Config {
    /// Where the bridge keeps its key and the gateway's address.
    pub state: PathBuf,
    /// Each person's conversation.
    pub hosts: BTreeMap<String, Host>,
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
        let written: Written = toml::from_str(&text).map_err(|e| at(&e))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let mut hosts: BTreeMap<String, Host> = BTreeMap::new();
        for c in written.conversation {
            let person = Person::new(c.person.as_str())
                .map_err(|_| at(&format!("{:?} is no person's name", c.person)))?;
            let host = Host {
                at: dir.join(c.at),
                app: c.app,
                account: c.account,
            };
            if hosts.values().any(|h| h.at == host.at) {
                let why = format!("{} is two people's", host.at.display());
                return Err(at(&why));
            }
            if hosts.insert(person.as_str().to_owned(), host).is_some() {
                return Err(at(&format!("{person} has two conversations")));
            }
        }
        Ok(Config {
            state: dir.join(written.state),
            hosts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(person: &str, at: &str) -> String {
        format!(
            "[[conversation]]\nperson = \"{person}\"\naccount = \"a\"\napp = \"pub\"\nat = \"{at}\"\n"
        )
    }

    fn read(conversations: &[String]) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tinker.toml");
        let text = format!("state = \"s\"\n{}", conversations.concat());
        std::fs::write(&path, text).unwrap();
        let read = Config::read(&path);
        if let Ok(config) = &read {
            assert_eq!(config.state, dir.path().join("s"));
        }
        read
    }

    #[test]
    fn each_person_has_a_conversation_of_their_own() {
        let two = [conversation("ana", "/run/a"), conversation("bo", "/run/b")];
        let hosts = read(&two).unwrap().hosts;
        assert_eq!(hosts["ana"].at, Path::new("/run/a"));
        assert_eq!(hosts["bo"].at, Path::new("/run/b"));

        for bad in [
            [conversation("ana", "/run/a"), conversation("bo", "/run/a")],
            [conversation("ana", "/run/a"), conversation("ana", "/run/b")],
            [conversation("Ana", "/run/a"), conversation("bo", "/run/b")],
            [
                conversation("ana", "/run/a"),
                "adress = \"/run/b\"\n".into(),
            ],
        ] {
            assert!(read(&bad).is_err(), "{bad:?}");
        }
    }
}
