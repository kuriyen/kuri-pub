//! What the process of one service does.
//!
//! It is this same program, started with [`AS_SERVICE`] and nothing else, as
//! the user the service runs as. On its standard input it is told, in one
//! line, which service it is ([`Told`]). That stays open for as long as the
//! program that started it is there. Once it closes, the service ends by
//! itself: so it is told to stop without a signal, which another user's
//! process could not be sent, and it does not outlive a program that was
//! killed and hold the store against the next one.

use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kuri_link::Client;
use kuri_pub::{Channel, Code, Kind, Name, Version};
use kuri_pub_client::publish::ready;
use kuri_pub_client::{Pub, resident};
use kuri_pub_depot::{Depot, DepotService};
use rustix::process::{Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};

use crate::config::Settings;

/// The one argument a service's process has.
pub const AS_SERVICE: &str = "--as-service";

/// The gateway's address in a service's folder. It is there once the service
/// has paired.
pub const GATEWAY: &str = "gateway";
/// A ticket that waits in a service's folder until it has paired.
pub const TICKET: &str = "gateway.ticket";
/// The key a service is known by.
pub const KEY: &str = "backend.key";

/// The longest line it reads.
const MAX_TOLD: u64 = 64 * 1024;

/// What a service's process is told.
#[derive(Clone, Serialize, Deserialize)]
pub struct Told {
    /// Its own folder, where its key and the gateway's address are.
    pub state: PathBuf,
    /// Which service it is.
    pub settings: Settings,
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
    let told = told(&mut std::io::stdin().lock())?;
    let service = async {
        end_with_the_program();
        let Told {
            state,
            settings,
            job,
        } = told;
        match job {
            Job::Serve { ticket } => serve(&state, settings, ticket).await,
            Job::Try => try_folders(&settings),
            Job::Publish(release) => publish(&state, settings, release).await,
        }
    };
    let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    threads.block_on(service)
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

/// Ends this process as SIGTERM does, once nobody holds its standard input.
fn end_with_the_program() {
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
    match settings {
        Settings::Depot { store, share } => {
            let depot = DepotService(Arc::new(depot(&store, share)?));
            let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::APP, depot);
            resident::run_alone(state, serve).await
        }
    }
}

/// Puts `release` in the store, which no running depot may have open, and
/// points its channel to it unless that points somewhere already.
async fn publish(state: &Path, settings: Settings, release: Release) -> Result<(), String> {
    let Settings::Depot { store, share } = settings;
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

/// Does in each of its folders what the service will, and says every folder
/// where that fails, not only the first.
fn try_folders(settings: &Settings) -> Result<(), String> {
    let mut wrong = Vec::new();
    for at in settings.folders() {
        if let Err(e) = try_in(at) {
            wrong.push(format!("{}: {e}", at.display()));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

fn try_in(dir: &Path) -> io::Result<()> {
    let on = rustix::fs::statfs(dir)?.f_type;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    if let Some(share) = of_another_machine(on as u32) {
        let why = format!("it is on another machine, over {share}: run this program there");
        return Err(io::Error::other(why));
    }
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
        assert!(try_in(tempfile::tempdir().unwrap().path()).is_ok());
    }
}
