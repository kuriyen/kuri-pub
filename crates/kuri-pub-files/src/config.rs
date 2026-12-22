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
//!
//! [drive]
//! roots = ["/srv"]                    # what the owners may share from
//! user = "pub-drive"
//! max_file_gib = 64                   # the largest file it takes
//! ```
//!
//! A service that has no section here cannot be started. `user` needs the
//! program to run as root; without it the service runs as the program's own
//! user.
//!
//! Every path is absolute, and a key the file does not know is refused.
//!
//! What the drive keeps out is not written here, since whoever writes the file
//! would have to know it: it is every folder that is this program's or the
//! depot's ([`Config::parse`]).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

/// The accounts of the machine, and its groups.
const PASSWD: &str = "/etc/passwd";
const GROUP: &str = "/etc/group";

/// The longest path of a state. The name of a socket in it has to fit in the
/// 107 bytes the kernel has for one.
const MAX_STATE: usize = 90;

/// The folder in the state that is the program's own, and so no service's
/// name.
pub const OWN: &str = "own";

/// A service it can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    /// The depot, which keeps what pub publishes.
    Depot,
    /// The drive, which serves the home's own files.
    Drive,
}

impl Name {
    /// The name, as setup says it, the configuration and the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Name::Depot => "depot",
            Name::Drive => "drive",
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
    /// The drive's.
    Drive(kuri_pub_drive::config::Config),
}

/// An account of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// Its number.
    pub uid: u32,
    /// Its own group's.
    pub gid: u32,
    /// Every group it is in, its own first, as a login gives them. A drive's
    /// user mostly gets at the files of a home by one of them.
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
    drive: Option<Drive>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Depot {
    store: PathBuf,
    share: Option<PathBuf>,
    user: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Drive {
    roots: Vec<String>,
    max_file_gib: Option<u64>,
    user: Option<String>,
}

/// A folder that is some program's own, and what it is.
type Own = (String, PathBuf);

impl Config {
    /// Reads and checks the configuration at `path`, for the program that
    /// asks.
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
        let program = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
        let mut around = Vec::new();
        for (what, file) in [("this file", path), ("this program", &program)] {
            let file = file.canonicalize().map_err(|e| said(e.to_string()))?;
            let folder = file.parent().expect("a file is in a folder");
            around.push((format!("the folder {what} is in"), folder.to_owned()));
        }
        Config::parse(&text, &around, accounts).map_err(said)
    }

    /// Reads and checks a configuration's text. `accounts` is what the
    /// machine says of its accounts, asked for only if a user is named.
    ///
    /// The drive is told to keep out of the state, of the depot's folders and
    /// of those `around`, which are where this file and the program are:
    /// whoever may change a file there is, or passes for, a service.
    pub fn parse(
        text: &str,
        around: &[Own],
        accounts: impl Fn() -> Result<Accounts, String>,
    ) -> Result<Config, String> {
        let written: Written = toml::from_str(text).map_err(|e| e.to_string())?;
        if written.state.as_os_str().len() > MAX_STATE {
            return Err(format!("state: its path is over {MAX_STATE} bytes"));
        }
        let mut folders: Vec<Own> = vec![("state".into(), written.state.clone())];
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
        apart(&folders)?;
        if let Some(drive) = written.drive {
            folders.extend(around.iter().cloned());
            let user = account("drive", drive.user, &accounts)?;
            let state = written.state.join(Name::Drive.as_str());
            let keep_out = folders.iter().map(|(_, path)| path.clone()).collect();
            let settings = kuri_pub_drive::config::Config::new(
                state,
                drive.roots,
                keep_out,
                drive.max_file_gib,
            );
            let settings = settings.map_err(|e| format!("drive: {e}"))?;
            of_use(&settings.roots, &folders)?;
            let settings = Settings::Drive(settings);
            services.insert(Name::Drive, Service { settings, user });
        }
        if services.is_empty() {
            return Err("no service: there is nothing this program could run".into());
        }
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

/// Refuses a root that is, or is inside, a folder the drive keeps out: no
/// place could ever be made in it, and nobody would see why.
fn of_use(roots: &[String], keep_out: &[Own]) -> Result<(), String> {
    for root in roots {
        let real = resolved(Path::new(root));
        for (what, path) in keep_out {
            if real.starts_with(resolved(path)) {
                return Err(format!(
                    "drive.roots: {root} is, or is inside, {} ({what}): nothing in there is ever \
                     shared",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Refuses folders that say where they are by something else, and two of
/// which one is, holds or is inside the other. The share is read by the whole
/// home, so a state in it would give the keys away, and a store the
/// candidates of everyone.
fn apart(folders: &[Own]) -> Result<(), String> {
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
        Config::parse(text, &[], accounts)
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
        let config = Config::parse(least, &[], || panic!("read")).unwrap();
        assert_eq!(config.services[&Name::Depot].user, None);
    }

    #[test]
    fn the_drive_is_kept_out_of_what_is_the_programs() {
        let around = [
            ("the folder this file is in".into(), "/etc/pub".into()),
            ("the folder this program is in".into(), "/opt/pub".into()),
        ];
        let of = |text: &str| Config::parse(text, &around, accounts);
        let drive = |config: Config| match &config.services[&Name::Drive].settings {
            Settings::Drive(drive) => drive.clone(),
            other => panic!("{other:?}"),
        };
        let all = of("state = '/srv/state'\n\
                      [depot]\nstore = '/srv/store'\nshare = '/srv/mods'\n\
                      [drive]\nroots = ['/srv', '/mnt/usb']\nmax_file_gib = 2");
        let all = drive(all.unwrap());
        assert_eq!(all.state, Path::new("/srv/state/drive"));
        assert_eq!(all.roots, ["/srv", "/mnt/usb"]);
        let kept = [
            "/srv/state",
            "/srv/store",
            "/srv/mods",
            "/etc/pub",
            "/opt/pub",
        ];
        assert_eq!(all.keep_out, kept.map(PathBuf::from));
        assert_eq!(all.max_file, 2 << 30);
        // Setup says it, and until then the drive answers no one else.
        assert_eq!(all.library, None);

        // There need be no depot.
        let least = "state = '/var/pub'\n[drive]\nroots = ['/srv']\nuser = 'pub-depot'";
        let config = of(least).unwrap();
        assert_eq!(
            config.services[&Name::Drive].user.as_ref().unwrap().uid,
            201
        );
        let kept = ["/var/pub", "/etc/pub", "/opt/pub"];
        assert_eq!(drive(config).keep_out, kept.map(PathBuf::from));

        for (root, what) in [
            ("/srv/state", "(state)"),
            ("/srv/store/blobs", "(depot.store)"),
            ("/srv/mods", "(depot.share)"),
            ("/etc/pub", "(the folder this file is in)"),
            ("/opt/pub/films", "(the folder this program is in)"),
        ] {
            let e = of(&format!(
                "state = '/srv/state'\n[depot]\nstore = '/srv/store'\nshare = '/srv/mods'\n\
                 [drive]\nroots = ['/srv/films', '{root}']"
            ));
            let e = e.unwrap_err();
            assert!(e.contains(root) && e.contains(what), "{e}");
        }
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
                "state = '/var/pub'\n[drive]\nroots = ['/srv']\nkeep_out = []",
                "unknown field",
            ),
            (
                "state = '/var/pub'\n[drive]\nroots = []",
                "drive: roots is empty",
            ),
            (
                "state = '/var/pub'\n[drive]\nroots = ['/srv']\nuser = 'pub'",
                "drive.user: this machine has no user pub",
            ),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(why), "{text}: {e}");
        }
        let long = format!("/{}", "s".repeat(MAX_STATE - 1));
        let of = |state: &str| parse(&format!("state = '{state}'\n[depot]\nstore = '/s'"));
        assert!(of(&long).is_ok());
        assert!(
            of(&format!("{long}s"))
                .unwrap_err()
                .contains("over 90 bytes")
        );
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
