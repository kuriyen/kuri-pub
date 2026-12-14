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

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kuri_link::{Node, Relays};
use kuri_pub::tree::{self, EntryKind};
use kuri_pub::{Digest, Kind, ManifestBuilder, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::home::{Found, find, keep, used};
use sha2::{Digest as _, Sha256};

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-publish: {e}");
        std::process::exit(1);
    }
}

/// The packed tree in STATE, removed however the run ends. It is named
/// for this process, so two runs on one STATE do not pack into one file.
struct Packed(PathBuf);

impl Drop for Packed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [state, kind, name, version, tree_dir, out] = &args[..] else {
        return Err("usage: kuri-pub-publish STATE KIND NAME VERSION TREE OUT".into());
    };
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let version = Version::new(version).map_err(|e| e.to_string())?;
    let (tree_dir, out) = (Path::new(tree_dir), Path::new(out));

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;

    // Everything is read and hashed before the depot is reached, so a tree
    // that cannot be packed publishes nothing.
    let packed = Packed(state.join(format!("publish-{}.tar", std::process::id())));
    let source = pack(tree_dir, &packed.0)?;
    let files = outputs(out)?;
    let mut paths: Vec<(Digest, PathBuf)> = vec![(source.clone(), packed.0.clone())];
    let mut m = ManifestBuilder::new(&kind, &name, &version).origin(&Origin::Build {
        source: source.clone(),
    });
    for (path, digest, size) in &files {
        m = m.file(path, digest, *size);
        paths.push((digest.clone(), out.join(path)));
    }
    let manifest = m.build().map_err(|f| format!("the manifest: {f}"))?;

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
    let result = async {
        let client = Pub(node
            .connect(home, kuri_pub::APP)
            .await
            .map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?);
        let mut digests: Vec<Digest> = paths.iter().map(|(d, _)| d.clone()).collect();
        digests.sort();
        digests.dedup();
        client
            .put_missing(&digests, |d| {
                paths
                    .iter()
                    .find(|(have, _)| have == d)
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default()
            })
            .await
            .map_err(|f| f.to_string())?;
        client.publish(&manifest).await.map_err(|f| f.to_string())
    }
    .await;
    node.shutdown().await;
    drop(packed);
    result?;
    println!(
        "{kind}/{name} {version}: {} ({} files, source {source})",
        manifest.digest(),
        files.len()
    );
    Ok(())
}

/// Packs `dir` whole into `to`, as a builder unpacks a base's source, and
/// returns the packed tree's digest.
fn pack(dir: &Path, to: &Path) -> Result<Digest, String> {
    let file = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut out = Hashing {
        inner: std::io::BufWriter::new(file),
        hash: Sha256::new(),
    };
    tree::write(dir, &|_, _| false, &mut out).map_err(|e| format!("{}: {e}", dir.display()))?;
    out.inner
        .flush()
        .map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(Digest::from_sha256(out.hash.finalize().into()))
}

/// Every file under `out`, with its digest and size.
fn outputs(out: &Path) -> Result<Vec<(String, Digest, u64)>, String> {
    let listed =
        tree::entries(out, &|_, _| false).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut files = Vec::new();
    for entry in listed {
        if let EntryKind::File(_) = entry.kind {
            let path = out.join(&entry.path);
            let (digest, size) =
                hash_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            files.push((entry.path, digest, size));
        }
    }
    if files.is_empty() {
        return Err(format!("{}: no files to publish", out.display()));
    }
    Ok(files)
}

fn hash_file(path: &Path) -> std::io::Result<(Digest, u64)> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((Digest::from_sha256(hash.finalize().into()), size));
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
}

/// A writer that hashes what passes through it.
struct Hashing<W> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
