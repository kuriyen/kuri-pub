//! How much room the disk of the depot's store has, and what its blobs take.
//! Read only.
//!
//! ```text
//! kuri-pub-space STATE
//! ```
//!
//! STATE is as for `kuri-pub-channel`. Prints one line of JSON, in bytes:
//! `{"blobs":…,"disk":{"free":…,"total":…}}`. `disk` is null where the disk
//! does not say. The first time, the depot counts what it holds, which can
//! take a while.

use std::path::Path;

use kuri_pub_client::Pub;
use kuri_pub_client::home::reach;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-space: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [state] = &args[..] else {
        return Err("usage: kuri-pub-space STATE".into());
    };
    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    let (node, home) = reach(state).await?;
    let space = async {
        Pub(node
            .connect(home, kuri_pub::APP)
            .await
            .map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?)
        .space()
        .await
        .map_err(|f| f.to_string())
    }
    .await;
    node.shutdown().await;
    let space = space?
        .ok_or("this home does not say: its depot is older, or does not let this program ask")?;
    let disk = space
        .disk
        .map(|d| serde_json::json!({ "total": d.total, "free": d.free }));
    println!(
        "{}",
        serde_json::json!({ "blobs": space.blobs, "disk": disk })
    );
    Ok(())
}
