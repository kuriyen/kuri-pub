//! The program's configuration: one TOML file, which the installer writes.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-files"   # keys and addresses, a folder each
//!
//! [depot]
//! store = "/srv/pub/store"            # what pub publishes
//! share = "/srv/pub/mods"             # where versions are delivered to;
//!                                     # without it none is
//! user = "pub-depot"                  # whom it runs as
//! ```
//!
//! A service that has no section here cannot be started. `user` needs the
//! program to run as root; without it the service runs as the program's own
//! user.
//!
//! Every path is absolute, and a key the file does not know is refused.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

/// The accounts of the machine, and its groups.
const PASSWD: &str = "/etc/passwd";
const GROUP: &str = "/etc/group";

/// The folder in the state that is the program's own, and so no service's
/// name.
pub const OWN: &str = "own";

/// A service it can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    /// The depot, which keeps what pub publishes.
    Depot,
}

impl Name {
    /// The name, as setup says it, the configuration and the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Name::Depot => "depot",
        }
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a service is started with, as its process is told it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settings {
    /// The depot's.
    Depot {
        /// Where it keeps blobs and versions.
        store: PathBuf,
        /// Where it delivers versions to.
        share: Option<PathBuf>,
    },
}

impl Settings {
    /// The folders it works in.
    pub fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        let Settings::Depot { store, share } = self;
        [store].into_iter().chain(share)
    }
}

/// An account of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// Its number.
    pub uid: u32,
    /// Its own group's.
    pub gid: u32,
    /// Every group it is in, its own first, as a login gives them. A user
    /// mostly gets at what several of them use by one of these.
    pub groups: Vec<u32>,
}

/// What the machine says of its accounts.
#[derive(Debug, Default)]
pub struct Accounts {
    /// Its `/etc/passwd`.
    pub passwd: String,
    /// Its `/etc/group`.
    pub group: String,
}

/// One service, as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// What it is started with.
    pub settings: Settings,
    /// Whom it runs as, if not as the program does.
    pub user: Option<User>,
}

/// The configuration, as read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Where the program and each service keep their keys.
    pub state: PathBuf,
    /// The services it can run.
    pub services: BTreeMap<Name, Service>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    depot: Option<Depot>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Depot {
    store: PathBuf,
    share: Option<PathBuf>,
    user: Option<String>,
}

impl Config {
    /// Reads and checks the configuration at `path`.
    pub fn read(path: &Path) -> Result<Config, String> {
        let said = |e: String| format!("{}: {e}", path.display());
        let size = std::fs::metadata(path).map_err(|e| said(e.to_string()))?;
        if size.len() > MAX_CONFIG {
            return Err(said(format!("over {MAX_CONFIG} bytes")));
        }
        let text = std::fs::read_to_string(path).map_err(|e| said(e.to_string()))?;
        let accounts = || {
            let all = |path| {
                let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
                Ok::<_, String>(String::from_utf8_lossy(&bytes).into_owned())
            };
            Ok(Accounts {
                passwd: all(PASSWD)?,
                group: all(GROUP)?,
            })
        };
        Config::parse(&text, accounts).map_err(said)
    }

    /// Reads and checks a configuration's text. `accounts` is what the
    /// machine says of its accounts, asked for only if a user is named.
    pub fn parse(
        text: &str,
        accounts: impl Fn() -> Result<Accounts, String>,
    ) -> Result<Config, String> {
        let written: Written = toml::from_str(text).map_err(|e| e.to_string())?;
        // Each folder that is some program's own, and what it is.
        let mut folders = vec![("state".to_owned(), written.state.clone())];
        let mut services = BTreeMap::new();
        if let Some(Depot { store, share, user }) = written.depot {
            folders.push(("depot.store".into(), store.clone()));
            folders.extend(share.iter().map(|s| ("depot.share".into(), s.clone())));
            let service = Service {
                settings: Settings::Depot { store, share },
                user: account("depot", user, &accounts)?,
            };
            services.insert(Name::Depot, service);
        }
        if services.is_empty() {
            return Err("no service: there is nothing this program could run".into());
        }
        apart(&folders)?;
        Ok(Config {
            state: written.state,
            services,
        })
    }
}

/// The account `user` that `service` is to run as.
fn account(
    service: &str,
    user: Option<String>,
    accounts: &impl Fn() -> Result<Accounts, String>,
) -> Result<Option<User>, String> {
    let Some(user) = user else {
        return Ok(None);
    };
    let accounts = accounts()?;
    let found = accounts.passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let is = fields.next() == Some(&user);
        let mut number = || fields.nth(1).and_then(|n| n.parse().ok());
        // The password comes between the name and the user's number; the
        // group's is the next.
        let uid = number().filter(|_| is)?;
        let gid = fields.next()?.parse().ok()?;
        Some(User {
            uid,
            gid,
            groups: vec![gid],
        })
    });
    let mut found = found.ok_or(format!("{service}.user: this machine has no user {user}"))?;
    if found.uid == 0 {
        return Err(format!("{service}.user: {user} is root, and need not be"));
    }
    for line in accounts.group.lines() {
        // Its name, a password, its number, and who else is in it.
        let fields: Vec<&str> = line.split(':').collect();
        if let [_, _, gid, members] = fields[..]
            && members.split(',').any(|member| member == user)
            && let Ok(gid) = gid.parse()
            && !found.groups.contains(&gid)
        {
            found.groups.push(gid);
        }
    }
    Ok(Some(found))
}

/// Refuses folders that say where they are by something else, and two of
/// which one is, holds or is inside the other. The share is read by the whole
/// home, so a state in it would give the keys away, and a store the
/// candidates of everyone.
fn apart(folders: &[(String, PathBuf)]) -> Result<(), String> {
    for (what, path) in folders {
        let plain = |c: Component| matches!(c, Component::RootDir | Component::Normal(_));
        if !path.is_absolute() || !path.components().all(plain) {
            let path = path.display();
            return Err(format!("{what}: {path} is not a whole path from /"));
        }
    }
    // Where each is on the disk, as far as it is there yet.
    let real: Vec<PathBuf> = folders.iter().map(|(_, path)| resolved(path)).collect();
    for (n, (what, path)) in folders.iter().enumerate() {
        for (m, (other, at)) in folders.iter().enumerate().skip(n + 1) {
            if real[n].starts_with(&real[m]) || real[m].starts_with(&real[n]) {
                return Err(format!(
                    "{what} and {other} are to be apart, and {} and {} are not",
                    path.display(),
                    at.display()
                ));
            }
        }
    }
    Ok(())
}

/// `path` with the links in it followed, as far down as it is there.
fn resolved(path: &Path) -> PathBuf {
    for there in path.ancestors() {
        if let Ok(real) = there.canonicalize() {
            let rest = path.strip_prefix(there).expect("an ancestor");
            return real.join(rest);
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNTS: &str = "root:x:0:0:root:/root:/bin/sh\n\
                            broken\n\
                            pub-depot-2:x:7:8::/:/bin/false\n\
                            pub-depot:x:201:202:pub:/:/bin/false\n";
    const GROUPS: &str = "root:x:0:\n\
                          broken\n\
                          pub:x:202:pub-depot\n\
                          family:x:300:ana,pub-depot\n\
                          others:x:301:pub-depot-2,not-pub-depot\n\
                          films:x:302:pub-depot,ana\n";

    fn accounts() -> Result<Accounts, String> {
        Ok(Accounts {
            passwd: ACCOUNTS.into(),
            group: GROUPS.into(),
        })
    }

    fn parse(text: &str) -> Result<Config, String> {
        Config::parse(text, accounts)
    }

    #[test]
    fn it_says_which_folders_a_service_has_and_whom_it_runs_as() {
        let all = "state = '/var/pub'\n[depot]\nstore = '/srv/pub/store'\n\
                   share = '/srv/pub/mods'\nuser = 'pub-depot'";
        let config = parse(all).unwrap();
        assert_eq!(config.state, Path::new("/var/pub"));
        let depot = Service {
            settings: Settings::Depot {
                store: "/srv/pub/store".into(),
                share: Some("/srv/pub/mods".into()),
            },
            // In the groups a login would put it in, and in no other.
            user: Some(User {
                uid: 201,
                gid: 202,
                groups: vec![202, 300, 302],
            }),
        };
        assert_eq!(config.services, [(Name::Depot, depot)].into());

        // With no user named the accounts are not even read.
        let least = "state = '/var/pub'\n[depot]\nstore = '/srv/store'";
        let config = Config::parse(least, || panic!("read")).unwrap();
        assert_eq!(config.services[&Name::Depot].user, None);
    }

    #[test]
    fn what_it_cannot_do_as_written_is_refused() {
        for (text, why) in [
            ("state = '/var/pub'", "no service"),
            (
                "state = 'pub'\n[depot]\nstore = '/s'",
                "state: pub is not a whole",
            ),
            (
                "state = '/var/pub'\n[depot]\nstore = '/srv/../var/pub'",
                "depot.store: /srv/../var/pub is not",
            ),
            (
                "state = '/var/pub'\n[depot]\nstore = '/s'\nuser = 'pub'",
                "no user pub",
            ),
            (
                "state = '/var/pub'\n[depot]\nstore = '/s'\nuser = 'root'",
                "root is root",
            ),
            (
                "state = '/var/pub'\n[depot]\nstore = '/s'\nroot = '/'",
                "unknown field",
            ),
            (
                "state = '/var/pub'\n[drive]\nroots = ['/']",
                "unknown field",
            ),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
    }

    #[test]
    fn a_folder_of_one_is_not_in_a_folder_of_another() {
        let of = |state: &str, store: &str, share: &str| {
            parse(&format!(
                "state = '{state}'\n[depot]\nstore = '{store}'\nshare = '{share}'"
            ))
        };
        assert!(of("/srv/a", "/srv/b", "/srv/ab").is_ok());
        for (state, store, share, named) in [
            (
                "/srv/mods/state",
                "/srv/b",
                "/srv/mods",
                "state and depot.share",
            ),
            (
                "/srv/a",
                "/srv/mods/store",
                "/srv/mods",
                "depot.store and depot.share",
            ),
            (
                "/srv/a",
                "/srv/b",
                "/srv/b/mods",
                "depot.store and depot.share",
            ),
            ("/srv/a", "/srv/a", "/srv/c", "state and depot.store"),
        ] {
            let e = of(state, store, share).unwrap_err();
            assert!(e.contains(named), "{e}");
        }
        // Nor by a link, even to where nothing is yet.
        let dir = tempfile::tempdir().unwrap();
        let (mods, link) = (dir.path().join("mods"), dir.path().join("link"));
        std::fs::create_dir(&mods).unwrap();
        std::os::unix::fs::symlink(&mods, &link).unwrap();
        let state = link.join("state");
        let e = of(state.to_str().unwrap(), "/srv/b", mods.to_str().unwrap());
        assert!(e.unwrap_err().contains("state and depot.share"));
    }
}
