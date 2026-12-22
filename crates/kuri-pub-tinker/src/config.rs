//! The bridge's configuration: one TOML file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-tinker"      # keys, addresses and links
//!
//! [linking]
//! app = "pub"                             # what the assistant knows this app as
//! at = "/run/user/1000/tinker/pub/id"     # where its program's sockets are
//! answered_in = "home"                    # what the app is called in which
//!                                         # a person agrees
//! answered_at = "https://home.example"    # and its site, if it is on the web
//! agent = "tinker"                        # what the assistant is paired as,
//!                                         # to hand changes in
//! ```
//!
//! With `linking` each owner links their own assistant, and the file names
//! no one. A program that was started for one account has no links to give;
//! its conversation is written down instead:
//!
//! ```toml
//! [[conversation]]
//! person = "ana"                          # as the household names them
//! account = "ana"                         # whose assistant it is
//! app = "pub"
//! at = "/run/user/1000/tinker/pub.sock"   # where its program answers
//! agent = "tinker"
//! ```
//!
//! Without an `agent`, no change is said to be made for what a person said.
//!
//! A conversation is one person's, and a socket is one conversation's: two
//! people who shared one would read and answer each other's questions. What
//! the program at the socket says it is must be the `account` and the `app`
//! written here, so a wrong path shows no one someone else's conversation.
//!
//! A file has the one or the other: with both, an account could be two
//! people's.
//!
//! Relative paths are taken from the file's own directory; a key the file
//! does not know is refused.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kuri_link::Person;
use serde::Deserialize;

use crate::host::{Host, Whose};
use crate::links::{Asking, is_site};

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    linking: Option<Asking>,
    #[serde(default)]
    conversation: Vec<Conversation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Conversation {
    person: String,
    account: String,
    app: String,
    at: PathBuf,
    agent: Option<String>,
}

/// The configuration, as read and checked.
#[derive(Debug)]
pub struct Config {
    /// Where the bridge keeps its key and the gateway's address.
    pub state: PathBuf,
    /// Whose conversations there are.
    pub conversations: Conversations,
}

/// Whose conversations there are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conversations {
    /// Each owner's who links their assistant.
    Linked(Asking),
    /// These people's.
    Written(BTreeMap<String, Host>),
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
        let state = dir.join(written.state);
        let named = |agent: &Option<String>| match agent {
            Some(name) if Person::new(name.as_str()).is_err() => {
                Err(at(&format!("{name:?} is no agent's name")))
            }
            _ => Ok(()),
        };
        match (written.linking, written.conversation.is_empty()) {
            (Some(mut asking), true) => {
                named(&asking.agent)?;
                if let Some(site) = asking.answered_at.as_ref().filter(|s| !is_site(s)) {
                    let why = format!("answered_at is https:// and a name, not {site:?}");
                    return Err(at(&why));
                }
                asking.at = dir.join(asking.at);
                return Ok(Config {
                    state,
                    conversations: Conversations::Linked(asking),
                });
            }
            (None, false) => {}
            (Some(_), false) => {
                return Err(at(&"it has linking and a conversation: one or the other"));
            }
            (None, true) => return Err(at(&"it has neither linking nor a conversation")),
        }
        let mut hosts: BTreeMap<String, Host> = BTreeMap::new();
        for c in written.conversation {
            let person = Person::new(c.person.as_str())
                .map_err(|_| at(&format!("{:?} is no person's name", c.person)))?;
            named(&c.agent)?;
            let host = Host {
                at: dir.join(c.at),
                app: c.app,
                whose: Whose::Named(c.account),
                agent: c.agent,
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
            state,
            conversations: Conversations::Written(hosts),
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
        let Conversations::Written(hosts) = read(&two).unwrap().conversations else {
            panic!("they are written");
        };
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
            [
                conversation("ana", "/run/a"),
                "agent = \"No Name\"\n".into(),
            ],
        ] {
            assert!(read(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn it_is_links_or_what_is_written_and_not_both() {
        let linking = "[linking]\napp = \"pub\"\nat = \"id\"\nanswered_in = \"home\"\n";
        let Conversations::Linked(asking) = read(&[linking.into()]).unwrap().conversations else {
            panic!("they are linked");
        };
        assert_eq!(
            (asking.app.as_str(), asking.answered_in.as_str()),
            ("pub", "home")
        );
        assert!(asking.at.is_absolute() && asking.at.ends_with("id"));

        assert_eq!((asking.answered_at, asking.agent), (None, None));
        let more = |line: &str| vec![format!("{linking}{line}\n")];
        let whole = more("answered_at = \"https://home.example\"\nagent = \"tinker\"");
        assert!(read(&whole).is_ok());

        for bad in [
            vec![],
            vec![linking.into(), conversation("ana", "/run/a")],
            more("person = \"ana\""),
            more("answered_at = \"https://home.example/at\""),
            more("agent = \"No Name\""),
        ] {
            assert!(read(&bad).is_err(), "{bad:?}");
        }
    }
}
