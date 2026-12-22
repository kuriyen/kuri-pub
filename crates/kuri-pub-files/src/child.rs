//! What the process of one service does.
//!
//! It is this same program, started with [`AS_SERVICE`] and nothing else. On
//! its standard input it is told, in one line, which service it is and whom
//! it runs as ([`Told`]), and it takes that user on before anything else. The
//! input stays open for as long as the program that started it is there. Once
//! it closes, the service ends by itself: so it is told to stop without a
//! signal, and it does not outlive a program that was killed and hold the
//! store against the next one.
//!
//! On its standard output it says whether the gateway has it ([`REGISTERED`],
//! [`AWAY`]), a line each time that changes.

use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kuri_link::{Client, NodeBuilder};
use kuri_pub::{Channel, Code, Kind, Name, Version};
use kuri_pub_client::publish::ready;
use kuri_pub_client::{Pub, resident};
use kuri_pub_depot::{Depot, DepotService};
use kuri_pub_drive::service::Drive;
use rustix::process::{Signal, getpid, getuid, kill_process};
use rustix::thread::{set_thread_groups, set_thread_res_gid, set_thread_res_uid};
use rustix::{fs::Gid, fs::Uid};
use serde::{Deserialize, Serialize};

use crate::config::{Settings, User};

/// The one argument a service's process has.
pub const AS_SERVICE: &str = "--as-service";

/// The gateway's address in a service's folder. It is there once the service
/// has paired.
pub const GATEWAY: &str = "gateway";
/// A ticket that waits in a service's folder until it has paired.
pub const TICKET: &str = "gateway.ticket";
/// The key a service is known by.
pub const KEY: &str = "backend.key";

/// What a service says once the gateway has it.
pub const REGISTERED: &str = "registered";
/// What it says when the gateway has it no more.
pub const AWAY: &str = "away";

/// The longest line it reads: what a configuration of the longest says, and
/// more.
const MAX_TOLD: u64 = 4 * crate::config::MAX_CONFIG;

/// What a service's process is told.
#[derive(Clone, Serialize, Deserialize)]
pub struct Told {
    /// Its own folder, where its key and the gateway's address are.
    pub state: PathBuf,
    /// Which service it is.
    pub settings: Settings,
    /// Whom it runs as, if not as the program that started it.
    pub user: Option<User>,
    /// What it is to do.
    pub job: Job,
}

/// What a service's process is started for.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    /// To serve, until it is told to end.
    Serve {
        /// A ticket to pair with first, if it is to pair.
        ticket: Option<String>,
    },
    /// To find out whether it could work in its folders.
    Try,
    /// To put a first version in its store.
    Publish(Release),
}

/// A version that came with a release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    /// What it is a version of.
    pub kind: Kind,
    /// What that is called.
    pub name: Name,
    /// Which one it is.
    pub version: Version,
    /// The source it was built from.
    pub tree: PathBuf,
    /// Its files.
    pub out: PathBuf,
    /// The channel that is to point to it, if it points nowhere yet.
    pub channel: Channel,
}

/// The process of a service, from its start to its end.
pub fn main() -> Result<(), String> {
    let Told {
        state,
        settings,
        job,
        ..
    } = begun(&mut std::io::stdin().lock())?;
    let service = async {
        end_with_the_program();
        match job {
            Job::Serve { ticket } => serve(&state, settings, ticket).await,
            Job::Try => try_folders(&settings),
            Job::Publish(release) => publish(&state, settings, release).await,
        }
    };
    let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    threads.block_on(service)
}

/// What it is told, once it runs as the user it is told to run as.
fn begun(from: &mut impl BufRead) -> Result<Told, String> {
    let told = told(from)?;
    if let Some(user) = &told.user {
        become_user(user)?;
    }
    Ok(told)
}

/// The one line that says which service it is.
fn told(from: &mut impl BufRead) -> Result<Told, String> {
    let mut line = String::new();
    from.take(MAX_TOLD)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    // Not the parser's own words: they may quote the line, and a ticket is
    // in it.
    serde_json::from_str(&line)
        .map_err(|_| format!("{AS_SERVICE} is for this program itself, not for a person"))
}

/// Goes on as `user`, in the groups a login would give it and in no other,
/// with no way back.
///
/// The kernel keeps a user for each thread, and a thread has the one of the
/// thread that starts it. So this is done before there is a second.
fn become_user(user: &User) -> Result<(), String> {
    let mine = getuid();
    if mine.as_raw() == user.uid && !mine.is_root() {
        return Ok(());
    }
    let threads = fs::read_dir("/proc/self/task").map_err(|e| format!("/proc/self/task: {e}"))?;
    if threads.count() != 1 {
        return Err("it has begun before it knew whom it runs as".into());
    }
    let (uid, gid) = (Uid::from_raw(user.uid), Gid::from_raw(user.gid));
    let groups: Vec<Gid> = user.groups.iter().map(|gid| Gid::from_raw(*gid)).collect();
    // The user last: it could not change its groups.
    set_thread_groups(&groups)
        .and_then(|()| set_thread_res_gid(gid, gid, gid))
        .and_then(|()| set_thread_res_uid(uid, uid, uid))
        .map_err(|e| {
            let (mine, uid) = (mine.as_raw(), user.uid);
            format!("it is to run as the user {uid}, which {mine} cannot make it: {e}")
        })?;
    let status = fs::read_to_string("/proc/self/status");
    let status = status.map_err(|e| format!("/proc/self/status: {e}"))?;
    if is_user(&status, user) {
        Ok(())
    } else {
        Err(format!("it does not run as the user {}", user.uid))
    }
}

/// Whether a process whose `/proc/PID/status` is `status` is `user`'s in
/// every way, and in no group that is not `user`'s.
fn is_user(status: &str, user: &User) -> bool {
    let all = |what: &str| -> Option<Vec<u32>> {
        let line = status.lines().find_map(|line| line.strip_prefix(what))?;
        line.split_whitespace().map(|n| n.parse().ok()).collect()
    };
    let mut groups = user.groups.clone();
    groups.sort_unstable();
    // The real one, the effective one, the saved one and the one for files.
    all("Uid:") == Some(vec![user.uid; 4])
        && all("Gid:") == Some(vec![user.gid; 4])
        && all("Groups:").is_some_and(|mut all| {
            all.sort_unstable();
            all == groups
        })
}

/// Ends this process as SIGTERM does, once nobody holds its standard input.
pub fn end_with_the_program() {
    // Not a task: a read of the standard input cannot be given up, and the
    // runtime would wait for it at the end.
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        let _ = kill_process(getpid(), Signal::TERM);
    });
}

fn depot(store: &Path, share: Option<PathBuf>) -> Result<Depot, String> {
    let settings = kuri_pub_depot::Settings {
        share,
        ..Default::default()
    };
    Depot::open(store, settings).map_err(|e| format!("{}: {e}", store.display()))
}

async fn serve(state: &Path, settings: Settings, ticket: Option<String>) -> Result<(), String> {
    if let Some(ticket) = ticket {
        let at = state.join(TICKET);
        write_own(&at, &ticket).map_err(|e| format!("{}: {e}", at.display()))?;
    }
    let said = |registered: bool| {
        let word = if registered { REGISTERED } else { AWAY };
        // Whoever listened may be gone, and then so is this in a moment.
        let _ = writeln!(io::stdout(), "{word}");
    };
    match settings {
        Settings::Depot { store, share } => {
            let depot = DepotService(Arc::new(depot(&store, share)?));
            let serve = |node: NodeBuilder| node.serve(kuri_pub::APP, depot);
            resident::run_alone_telling(state, serve, said).await
        }
        Settings::Drive(config) => {
            let drive = Drive::new(config)?;
            for line in drive.says() {
                eprintln!("{line}");
            }
            let serve = |node: NodeBuilder| node.serve(kuri_pub::drive::APP, drive);
            resident::run_alone_telling(state, serve, said).await
        }
    }
}

/// Puts `release` in the store, which no running depot may have open, and
/// points its channel to it unless that points somewhere already.
async fn publish(state: &Path, settings: Settings, release: Release) -> Result<(), String> {
    let Settings::Depot { store, share } = settings else {
        return Err("only a depot has a store".into());
    };
    let Release {
        kind,
        name,
        version,
        tree,
        out,
        channel,
    } = release;
    let ready = ready((&kind, &name, &version), &tree, &out, state)?;
    // As if it were asked over the network, only that nobody else can ask.
    let depot = DepotService(Arc::new(depot(&store, share)?));
    kuri_link::register_local(kuri_pub::APP, depot);
    let depot = Pub(Client::local(kuri_pub::APP).expect("registered"));
    ready.publish(&depot).await.map_err(|f| f.to_string())?;
    eprintln!("{ready}");
    match depot.on_channel(&kind, &name, &channel).await {
        Ok(found) => {
            let at = found.manifest.version();
            eprintln!("{channel} points to {at}, and is left there");
        }
        Err(f) if f.code == Code::NotFound => {
            let moved = depot.set_channel(ready.manifest(), &channel, None).await;
            moved.map_err(|f| f.to_string())?;
            eprintln!("{channel} points to {version} now");
        }
        Err(f) => return Err(f.to_string()),
    }
    Ok(())
}

/// Finds out whether the service could work in its folders, and says every
/// one where it could not, not only the first.
fn try_folders(settings: &Settings) -> Result<(), String> {
    let mut wrong = Vec::new();
    let mut fails = |at: &Path, tried: io::Result<()>| {
        if let Err(e) = tried {
            wrong.push(format!("{}: {e}", at.display()));
        }
    };
    match settings {
        // All of them are its own, so it does there what it will do later.
        Settings::Depot { store, share } => {
            [store].into_iter().chain(share).for_each(|at| {
                fails(at, on_this_machine(at).and_then(|()| try_in(at)));
            });
        }
        // These are the home's. Nothing is written before an owner shares one.
        Settings::Drive(config) => {
            for root in config.roots.iter().map(Path::new) {
                // One that is not there is among what the drive says.
                fails(root, on_this_machine(root).or_else(not_there));
            }
            let seen = kuri_pub_drive::look::look(config);
            for line in seen.roots {
                eprintln!("{line}");
            }
            wrong.extend(seen.wrong);
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

fn not_there(e: io::Error) -> io::Result<()> {
    match e.kind() {
        io::ErrorKind::NotFound => Ok(()),
        _ => Err(e),
    }
}

/// Refuses a folder whose files come from another machine.
fn on_this_machine(dir: &Path) -> io::Result<()> {
    let on = rustix::fs::statfs(dir)?.f_type;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    match of_another_machine(on as u32) {
        None => Ok(()),
        Some(share) => {
            let why = format!("it is on another machine, over {share}: run this program there");
            Err(io::Error::other(why))
        }
    }
}

fn try_in(dir: &Path) -> io::Result<()> {
    let name = |n: u8| dir.join(format!(".kuri-pub-try-{}-{n}", std::process::id()));
    let (first, then) = (name(1), name(2));
    let tried = (|| {
        let mut file = File::options().write(true).create_new(true).open(&first)?;
        file.write_all(b"tried")?;
        file.sync_all()?;
        file.try_lock()?;
        fs::rename(&first, &then)?;
        File::open(dir)?.sync_all()
    })();
    for name in [first, then] {
        let _ = fs::remove_file(name);
    }
    tried
}

/// By what a folder's files come from another machine, if they do. A change
/// made that way cannot be made safely (docs/setup.md, "The machines").
fn of_another_machine(magic: u32) -> Option<&'static str> {
    match magic {
        0x6969 => Some("NFS"),
        0x517B | 0xFE53_4D42 | 0xFF53_4D42 => Some("SMB"),
        _ => None,
    }
}

/// Writes a file that no other user reads.
fn write_own(at: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(at)?;
    writeln!(file, "{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_is_told_is_not_repeated_in_an_error() {
        for line in [
            r#"{"state":"/s","job":{"serve":{"ticket":"a way in"}},"settings":{"de"#,
            // The parser's own words have this one in them.
            r#"{"state":"/s","job":"a way in"}"#,
        ] {
            let e = told(&mut line.as_bytes()).err().unwrap();
            assert!(!e.contains("way in"), "{e}");
        }
        assert!(told(&mut &b""[..]).is_err());
    }

    /// The numbers are in statfs(2).
    #[test]
    fn a_share_of_another_machines_is_known() {
        for (magic, is) in [
            (0x6969, Some("NFS")),
            (0xFF53_4D42, Some("SMB")),
            (0xFE53_4D42, Some("SMB")),
            // ext4, btrfs, tmpfs
            (0xEF53, None),
            (0x9123_683E, None),
            (0x0102_1994, None),
        ] {
            assert_eq!(of_another_machine(magic), is, "{magic:x}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(on_this_machine(dir.path()).is_ok());
        assert!(try_in(dir.path()).is_ok());
    }

    #[test]
    fn a_process_that_is_not_all_a_users_is_not_that_users() {
        let user = User {
            uid: 201,
            gid: 202,
            groups: vec![202, 300],
        };
        let status = |uid: &str, gid: &str, groups: &str| {
            format!("Name:\tx\nUid:\t{uid}\nGid:\t{gid}\nFDSize:\t64\nGroups:\t{groups} \n")
        };
        let (uid, gid) = ("201\t201\t201\t201", "202\t202\t202\t202");
        assert!(is_user(&status(uid, gid, "300 202"), &user));
        for (uid, gid, groups) in [
            ("201\t201\t0\t201", gid, "202 300"),
            (uid, "202\t202\t202\t0", "202 300"),
            (uid, gid, "0 202 300"),
            (uid, gid, "202"),
            (uid, gid, ""),
        ] {
            assert!(!is_user(&status(uid, gid, groups), &user), "{groups}");
        }
        assert!(!is_user("", &user));
    }

    /// The tests have two threads at least, so none of them can change whom
    /// it runs as, root's neither.
    #[test]
    fn it_does_not_begin_as_another_user_than_it_is_told() {
        let mine = getuid().as_raw();
        let as_ = |uid: Option<u32>| {
            let told = Told {
                state: "/state".into(),
                settings: Settings::Depot {
                    store: "/store".into(),
                    share: None,
                },
                user: uid.map(|uid| User {
                    uid,
                    gid: 1,
                    groups: vec![1],
                }),
                job: Job::Try,
            };
            begun(&mut serde_json::to_vec(&told).unwrap().as_slice())
        };
        assert!(as_(None).is_ok());
        let e = as_(Some(mine + 1)).err().unwrap();
        assert!(e.contains("before it knew"), "{e}");
        // Without root it is who it was from the start, or no service.
        assert_eq!(as_(Some(mine)).is_ok(), mine != 0);
    }
}
