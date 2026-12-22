//! Publishes a version built from a source tree: the way a person puts in
//! a base that a builder can patch. A builder's candidates carry their
//! base's source; the first base has to get into the depot some other way,
//! and this is it.
//!
//! ```text
//! kuri-pub-publish STATE KIND NAME VERSION TREE OUT
//! ```
//!
//! STATE is as for `kuri-pub-channel`: the program's key, `client.key`,
//! and the gateway's address, `home`, paired the first time from a device
//! ticket left there as `home.ticket`. TREE is the source, packed whole, so
//! it should be a clean export (no `.git`, no build output). OUT is what
//! TREE's recipe built, and becomes the version's files. The version's
//! origin names the packed tree as its source, so a builder can unpack it,
//! change it and build it again. No channel moves; `kuri-pub-channel` does
//! that. The version carries no creation time, so the same tree and
//! output publish the same version again without a conflict.
//!
//! Run it only on a tree a person has read: a builder's sandbox prepares
//! its caches from a base, with the network on (builder.md, "The agent's
//! confinement").

use std::path::Path;

use kuri_pub::{Kind, Name, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::home::reach;
use kuri_pub_client::publish::ready;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-publish: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [state, kind, name, version, tree, out] = &args[..] else {
        return Err("usage: kuri-pub-publish STATE KIND NAME VERSION TREE OUT".into());
    };
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let version = Version::new(version).map_err(|e| e.to_string())?;

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;

    // Everything is read and hashed before the depot is reached, so a tree
    // that cannot be packed publishes nothing.
    let of = (&kind, &name, &version);
    let ready = ready(of, Path::new(tree), Path::new(out), state)?;

    let (node, home) = reach(state).await?;
    let result = async {
        let depot = node.connect(home, kuri_pub::APP).await;
        let depot = depot.map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?;
        ready.publish(&Pub(depot)).await.map_err(|f| f.to_string())
    }
    .await;
    node.shutdown().await;
    result?;
    println!("{ready}");
    Ok(())
}
