//! Publishes a directory as a version, or a list of versions, as it is:
//! the way a person or a program puts files into a depot.
//!
//! ```text
//! kuri-pub-upload STATE KIND NAME VERSION [DIR]
//!     [--dep KIND NAME VERSION]... [--meta KEY VALUE]... [--channel CHANNEL]
//! ```
//!
//! STATE is as for `kuri-pub-channel`. Every file under DIR becomes a file
//! of the version, its path relative to DIR, uploaded only when the depot
//! lacks it; DIR is read by the rules a source tree is (`kuri_pub::tree`):
//! no links, no special files, no two paths that differ only in case.
//! Without DIR and with some `--dep`, the version is a list, which `deliver`
//! expands to the versions it names. `--meta` adds a fact for the kind's
//! readers; `--channel` moves that channel to the version once published.
//! The origin is `upload`, and there is no creation time, so the same
//! files publish the same version again without a conflict.
//!
//! What was done is printed as one line of JSON:
//!
//! ```text
//! {"kind":"mod.bg3","name":"Better Camera","version":"1.0",
//!  "manifest":"sha256:…","created":true,"files":2,"bytes":81234,
//!  "channel":{"name":"stable","previous":"0.9","seq":4}}
//! ```
//!
//! `created` is false when this exact version was published already;
//! `channel` is there only with `--channel`. A failure is a message on
//! stderr and exit status 1; one the depot reports starts with its code
//! (`conflict: …`), as `kuri-pub-channel` reports.

use std::io::Read;
use std::path::{Path, PathBuf};

use kuri_link::{Node, Relays};
use kuri_pub::tree::{self, EntryKind};
use kuri_pub::{Channel, Dep, Digest, Kind, ManifestBuilder, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::home::{Found, find, keep, used};
use sha2::{Digest as _, Sha256};

const USAGE: &str = "usage: kuri-pub-upload STATE KIND NAME VERSION [DIR] \
    [--dep KIND NAME VERSION]... [--meta KEY VALUE]... [--channel CHANNEL]";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-upload: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let mut args = std::env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|a| format!("{} is not UTF-8", a.to_string_lossy()))
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter();
    let (mut deps, mut meta, mut channel, mut rest) = (Vec::new(), Vec::new(), None, Vec::new());
    while let Some(a) = args.next() {
        let mut next = |what: &str| args.next().ok_or(format!("{a} needs {what}"));
        match a.as_str() {
            "--dep" => {
                let kind = Kind::new(&next("KIND NAME VERSION")?).map_err(|e| e.to_string())?;
                let name = Name::new(&next("KIND NAME VERSION")?).map_err(|e| e.to_string())?;
                let req = next("KIND NAME VERSION")?;
                deps.push(Dep { kind, name, req });
            }
            "--meta" => meta.push((next("KEY VALUE")?, next("KEY VALUE")?)),
            "--channel" => {
                channel = Some(Channel::new(&next("CHANNEL")?).map_err(|e| e.to_string())?)
            }
            _ if a.starts_with("--") => return Err(format!("{a}? {USAGE}")),
            _ => rest.push(a),
        }
    }
    let (state, kind, name, version, dir) = match &rest[..] {
        [s, k, n, v] => (s, k, n, v, None),
        [s, k, n, v, d] => (s, k, n, v, Some(Path::new(d))),
        _ => return Err(USAGE.into()),
    };
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let version = Version::new(version).map_err(|e| e.to_string())?;
    if dir.is_none() && deps.is_empty() {
        return Err(format!(
            "nothing to publish: give DIR, or --dep for a list. {USAGE}"
        ));
    }

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    // STATE holds this program's key: uploaded with DIR, it would be
    // anyone's who could fetch the version.
    if let Some(dir) = dir {
        let real = |p: &Path| {
            p.canonicalize()
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        if real(state)?.starts_with(real(dir)?) {
            return Err(format!(
                "STATE {} is inside DIR {}, and would be uploaded with it, key and all",
                state.display(),
                dir.display()
            ));
        }
    }

    // Everything is read and hashed before the depot is reached, so a
    // directory that cannot be read publishes nothing.
    let files = match dir {
        Some(dir) => files(dir)?,
        None => Vec::new(),
    };
    let mut m = ManifestBuilder::new(&kind, &name, &version).origin(&Origin::Upload);
    for (path, digest, size, _) in &files {
        m = m.file(path, digest, *size);
    }
    if !deps.is_empty() {
        m = m.deps(&deps);
    }
    if !meta.is_empty() {
        m = m.meta(meta.iter().map(|(k, v)| (k.as_str(), v.as_str())));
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
        let mut digests: Vec<Digest> = files.iter().map(|(_, d, _, _)| d.clone()).collect();
        digests.sort();
        digests.dedup();
        client
            .put_missing(&digests, |d| {
                files
                    .iter()
                    .find(|(_, have, _, _)| have == d)
                    .map(|(_, _, _, p)| p.clone())
                    .unwrap_or_default()
            })
            .await
            .map_err(|f| f.to_string())?;
        let reply = client
            .publish_reply(&manifest)
            .await
            .map_err(|f| f.to_string())?;
        let moved = match &channel {
            Some(c) => Some(
                client
                    .set_channel(&manifest, c, None)
                    .await
                    .map_err(|f| format!("published, but {c} did not move: {f}"))?,
            ),
            None => None,
        };
        Ok::<_, String>((reply.created, moved))
    }
    .await;
    node.shutdown().await;
    let (created, moved) = result?;

    let mut said = serde_json::json!({
        "kind": kind.as_str(),
        "name": name.as_str(),
        "version": version.as_str(),
        "manifest": manifest.digest().to_string(),
        "created": created,
        "files": files.len(),
        "bytes": files.iter().map(|(_, _, s, _)| s).sum::<u64>(),
    });
    if let (Some(c), Some(moved)) = (&channel, moved) {
        said["channel"] = serde_json::json!({
            "name": c.as_str(),
            "previous": moved.previous,
            "seq": moved.seq,
        });
    }
    println!("{said}");
    Ok(())
}

/// Every file under `dir`: its path, digest, size and where it is.
fn files(dir: &Path) -> Result<Vec<(String, Digest, u64, PathBuf)>, String> {
    let listed =
        tree::entries(dir, &|_, _| false).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for entry in listed {
        if let EntryKind::File(_) = entry.kind {
            let path = dir.join(&entry.path);
            let (digest, size) =
                hash_file(dir, &entry.path).map_err(|e| format!("{}: {e}", path.display()))?;
            out.push((entry.path, digest, size, path));
        }
    }
    Ok(out)
}

/// Hashes the file at `rel` under `dir`, refusing a link anywhere on the
/// way: the tree was read without one, and one put in since, in place of
/// the file or of a directory above it, would reach outside it. (The
/// depot checks each upload against its digest, so what is uploaded later
/// is what was hashed here, or nothing.)
/// Opens `rel` (`/` between segments) under `dir` one segment at a time,
/// each without following a link.
#[cfg(unix)]
fn open_within(dir: &Path, rel: &str) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, openat};

    let mut at: std::os::fd::OwnedFd = std::fs::File::open(dir)?.into();
    let segments: Vec<&str> = rel.split('/').collect();
    for (i, segment) in segments.iter().enumerate() {
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        if i + 1 < segments.len() {
            flags |= OFlags::DIRECTORY;
        }
        at = openat(&at, *segment, flags, Mode::empty())?;
    }
    Ok(at.into())
}

/// Opens `rel` under `dir`, refusing a link in place of the file itself;
/// a directory above it replaced since is not caught here.
#[cfg(not(unix))]
fn open_within(dir: &Path, rel: &str) -> std::io::Result<std::fs::File> {
    let path = dir.join(rel);
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, not its target.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut open, 0x0020_0000);
    }
    let file = open.open(&path)?;
    if file.metadata()?.file_type().is_symlink() {
        return Err(std::io::Error::other(
            "a link, put in since the directory was read",
        ));
    }
    Ok(file)
}

fn hash_file(dir: &Path, rel: &str) -> std::io::Result<(Digest, u64)> {
    let mut file = open_within(dir, rel)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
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
