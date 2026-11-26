//! Publishes a directory as a version, or a list of versions, to a depot
//! reached through the home's gateway.
//!
//! ```text
//! cargo run --example publish -- --key FILE (--ticket TICKET | --home FILE)
//!     KIND NAME VERSION [DIR] [--dep KIND NAME VERSION]...
//! ```
//!
//! `--key FILE` is this publisher's key, made if missing. The first time, pass
//! `--ticket` with a ticket from `kuri-link-gateway pair phone`: it pairs and
//! keeps the home's address in `FILE.home`, which later runs read with
//! `--home`. Every file under DIR is uploaded (only what the depot lacks) and
//! the version published with the paths relative to DIR. With `--dep` and no
//! DIR it publishes a list, which `deliver` expands to the versions it names.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use kuri_link::{Client, Node, NodeKey, PeerAddr, Relays, Ticket, Value};
use kuri_pub::methods::{self, HasArgs, PublishArgs, PublishReply, PutArgs, PutResult};
use kuri_pub::{Dep, Digest, Kind, ManifestBuilder, Name, Version};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Error = Box<dyn std::error::Error>;

fn files(root: &Path, at: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), Error> {
    for entry in std::fs::read_dir(at)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            files(root, &path, out)?;
        } else {
            let rel = path.strip_prefix(root)?;
            let rel: Vec<_> = rel
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            out.push((rel.join("/"), path));
        }
    }
    Ok(())
}

async fn put(client: &Client, digest: &Digest, path: &Path) -> Result<(), Error> {
    let size = std::fs::metadata(path)?.len();
    let args = PutArgs {
        digest: digest.clone(),
        size,
    };
    let mut io = client.open(methods::PUT, Value::serialized(&args)?).await?;
    let mut file = tokio::fs::File::open(path).await?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        io.send.write_all(&buf[..n]).await?;
    }
    io.send.shutdown().await?;
    let mut reply = Vec::new();
    io.recv.read_to_end(&mut reply).await?;
    ciborium::from_reader::<PutResult, _>(reply.as_slice())?
        .into_result()
        .map_err(|f| format!("put {}: {f}", path.display()))?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let (mut key_file, mut ticket, mut home, mut deps, mut rest) =
        (None, None, None, Vec::new(), Vec::new());
    while let Some(a) = args.next() {
        match a.as_str() {
            "--key" => key_file = args.next().map(PathBuf::from),
            "--ticket" => ticket = args.next(),
            "--home" => home = args.next().map(PathBuf::from),
            "--dep" => {
                let mut next = || args.next().ok_or("--dep needs KIND NAME VERSION");
                deps.push(Dep {
                    kind: Kind::new(next()?)?,
                    name: Name::new(next()?)?,
                    req: next()?,
                });
            }
            _ => rest.push(a),
        }
    }
    let key_file = key_file.ok_or("--key FILE is required")?;
    let [kind, name, version, dir @ ..] = rest.as_slice() else {
        return Err("KIND NAME VERSION [DIR] are required".into());
    };
    let key = match std::fs::read(&key_file) {
        Ok(bytes) => NodeKey::from_bytes(bytes.as_slice().try_into()?),
        Err(_) => {
            let key = NodeKey::generate();
            std::fs::write(&key_file, key.to_bytes())?;
            key
        }
    };
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind()
        .await?;
    let home_file = key_file.with_extension("home");
    let addr = match (ticket, home) {
        (Some(ticket), _) => {
            let addr = node.pair(&Ticket::from_str(&ticket)?).await?;
            std::fs::write(&home_file, addr.to_string())?;
            addr
        }
        (None, Some(home)) => PeerAddr::from_str(std::fs::read_to_string(home)?.trim())?,
        (None, None) => return Err("--ticket or --home is required".into()),
    };
    let client = node.connect(addr, kuri_pub::APP).await?;

    let mut b = ManifestBuilder::new(
        &Kind::new(kind)?,
        &Name::new(name)?,
        &Version::new(version)?,
    );
    if let [dir] = dir {
        let mut found = Vec::new();
        files(Path::new(dir), Path::new(dir), &mut found)?;
        found.sort();
        let digests: Vec<Digest> = found
            .iter()
            .map(|(_, p)| std::fs::read(p).map(|bytes| Digest::sha256(&bytes)))
            .collect::<Result<_, _>>()?;
        let has: Vec<bool> = client
            .call(
                methods::HAS,
                Value::serialized(&HasArgs {
                    digests: digests.clone(),
                })?,
            )
            .await?
            .deserialized()?;
        for (((rel, path), digest), there) in found.iter().zip(&digests).zip(has) {
            if !there {
                put(&client, digest, path).await?;
            }
            b = b.file(rel, digest, std::fs::metadata(path)?.len());
        }
    }
    if !deps.is_empty() {
        b = b.deps(&deps);
    }
    let manifest = b.build()?;
    let reply: PublishReply = client
        .call(
            methods::PUBLISH,
            Value::serialized(&PublishArgs {
                manifest: manifest.value().clone(),
            })?,
        )
        .await?
        .deserialized()?;
    println!(
        "{kind} {name} {version}: {}:{} ({})",
        reply.digest.alg,
        reply.digest.hex,
        if reply.created {
            "published"
        } else {
            "already published"
        }
    );
    drop(client);
    node.shutdown().await;
    Ok(())
}
