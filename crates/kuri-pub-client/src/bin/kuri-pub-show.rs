//! What one version is: its files, where it came from, and, for a change a
//! builder made, what the person asked and the diff. Read only.
//!
//! ```text
//! kuri-pub-show STATE KIND NAME VERSION
//! ```
//!
//! STATE is as for `kuri-pub-channel`.

use std::path::Path;

use kuri_link::{Node, Relays};
use kuri_pub::{Kind, Name, Origin, PatchRecord, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::home::{Found, find, keep, used};

/// The largest diff printed.
const MAX_DIFF: u64 = 16 << 20;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-show: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [state, kind, name, version] = &args[..] else {
        return Err("usage: kuri-pub-show STATE KIND NAME VERSION".into());
    };
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let version = Version::new(version).map_err(|e| e.to_string())?;

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    let key_file = state.join("client.key");
    let key = kuri_link::load_or_create_key(&key_file)
        .map_err(|e| format!("{}: {e}", key_file.display()))?;
    let home_file = state.join("home");
    let home = find(&home_file, &state.join("home.ticket"))?;
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let home = match home {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = node
                .pair(&ticket)
                .await
                .map_err(|e| format!("pairing: {e}"))?;
            keep(&home_file, &addr)?;
            used(&path)?;
            addr
        }
    };
    let client = Pub(node
        .connect(home, kuri_pub::APP)
        .await
        .map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?);
    let result = show(&client, &kind, &name, &version).await;
    node.shutdown().await;
    result
}

async fn show(client: &Pub, kind: &Kind, name: &Name, version: &Version) -> Result<(), String> {
    let m = client
        .manifest(kind, name, version)
        .await
        .map_err(|f| f.to_string())?;
    println!("{kind}/{name} {version}: {}", m.digest());
    println!("{} files", m.files().len());
    for f in m.files() {
        println!("  {} {} {}", f.path, f.size, f.digest);
    }
    match m.origin() {
        None | Some(Origin::Upload) => println!("origin: upload"),
        Some(Origin::Build { source }) => println!("origin: built from {source}"),
        Some(Origin::Patch {
            base,
            patch,
            source,
        }) => {
            println!("origin: patch of {base}, source {source}");
            let bytes = client
                .fetch_whole(patch, kuri_pub::patch::MAX_PATCH_RECORD as u64)
                .await
                .map_err(|f| f.to_string())?;
            let record = PatchRecord::decode(&bytes).map_err(|f| f.to_string())?;
            println!("agent: {}", record.agent.as_deref().unwrap_or("-"));
            println!("test passed: {}", record.passed);
            for (n, said) in record.intent.iter().enumerate() {
                println!("asked {}: {said}", n + 1);
            }
            let diff = client
                .fetch_whole(&record.diff, MAX_DIFF)
                .await
                .map_err(|f| f.to_string())?;
            println!("--- diff ---");
            print!("{}", String::from_utf8_lossy(&diff));
        }
    }
    Ok(())
}
