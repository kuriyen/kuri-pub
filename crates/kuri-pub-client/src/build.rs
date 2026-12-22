//! A person's agent's side of a builder (docs/builder.md): fetching the
//! source of a version into a directory, and handing the directory in once it
//! is changed.
//!
//! Which version a directory came from is kept beside it, in `DIR.base`, and
//! not in it, where it would be part of the change.

use std::io;
use std::path::{Path, PathBuf};

use kuri_link::{Client, Value};
use kuri_pub::build::{self, BaseArgs, BaseReply, Event, Items, MakeArgs};
use kuri_pub::{Code, Digest, Fault, Version, tree};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{STALLS, fault, storage};

/// A client of the app a builder serves for one app
/// ([`kuri_pub::build::app_for`]).
#[derive(Debug, Clone)]
pub struct Builder(pub Client);

/// The builder's own event where the tree could not be made into anything, or
/// the stream's end without one.
fn broke(why: impl std::fmt::Display) -> Fault {
    storage(format!(
        "the builder's answer broke off ({why}); a candidate may still come of it, so look at \
         the versions before handing the tree in again"
    ))
}

/// A tree that cannot be packed or unpacked, as a fault.
fn unfit(dir: &Path, e: impl std::fmt::Display) -> Fault {
    Fault::new(Code::BadManifest, format!("{}: {e}", dir.display()))
}

/// Where the version `dir` came from is kept.
fn base_file(dir: &Path) -> Result<PathBuf, Fault> {
    let name = dir
        .file_name()
        .ok_or_else(|| unfit(dir, "a directory with a name is needed"))?;
    let mut name = name.to_owned();
    name.push(".base");
    Ok(dir.with_file_name(name))
}

/// Git's own directory is no part of a source: an agent may keep its steps in
/// one while it works.
fn skip(path: &str, is_dir: bool) -> bool {
    is_dir && path == ".git"
}

impl Builder {
    async fn call<T: DeserializeOwned>(&self, method: &str, args: Value) -> Result<T, Fault> {
        let reply = self.0.call(method, args).await.map_err(fault)?;
        reply
            .deserialized()
            .map_err(|e| storage(format!("{method}: {e}")))
    }

    /// What `version`, or the one in use, was built from.
    pub async fn base(&self, version: Option<Version>) -> Result<BaseReply, Fault> {
        let args = Value::serialized(&BaseArgs { version }).map_err(|e| storage(e.to_string()))?;
        self.call(build::BASE, args).await
    }

    /// Unpacks the source of `version`, or of the one in use, into `dir`,
    /// which is made, or is empty; and notes which it was. The version.
    pub async fn fetch(&self, version: Option<Version>, dir: &Path) -> Result<Version, Fault> {
        let note = base_file(dir)?;
        let base = self.base(version).await?;
        let version = Version::new(&base.version)?;
        let args = BaseArgs {
            version: Some(version.clone()),
        };
        let args = Value::serialized(&args).map_err(|e| storage(e.to_string()))?;
        let mut last = String::new();
        for _ in 0..STALLS {
            let mut io = self
                .0
                .open(build::SOURCE, args.clone())
                .await
                .map_err(fault)?;
            let _ = io.send.shutdown().await;
            let mut packed = Vec::new();
            let read = (&mut io.recv).take(build::MAX_TREE + 1);
            if let Err(e) = { read }.read_to_end(&mut packed).await {
                last = e.to_string();
                continue;
            }
            if base.source != Digest::sha256(&packed).into() {
                last = format!("{} bytes that are not the source", packed.len());
                continue;
            }
            std::fs::create_dir_all(dir).map_err(|e| unfit(dir, e))?;
            tree::read(&mut packed.as_slice(), dir).map_err(|e| unfit(dir, e))?;
            std::fs::write(&note, format!("{version}\n")).map_err(|e| unfit(&note, e))?;
            return Ok(version);
        }
        Err(storage(format!("fetching the source: {last}")))
    }

    /// Hands `dir`, fetched with [`Builder::fetch`] and changed since, in as
    /// what `asked` asks for, everything the change holds in order. Each
    /// event is told to `heard`; the last one is returned.
    pub async fn make(
        &self,
        dir: &Path,
        asked: Vec<String>,
        agent: Option<String>,
        heard: &mut (dyn FnMut(&Event) + Send),
    ) -> Result<Event, Fault> {
        let note = base_file(dir)?;
        let base = std::fs::read_to_string(&note)
            .map_err(|e| unfit(&note, format!("{e}; fetch a source before handing one in")))?;
        let base = Version::new(base.trim())?;
        let mut packed = Vec::new();
        tree::write(dir, &skip, &mut packed).map_err(|e| unfit(dir, e))?;
        let args = MakeArgs {
            base,
            asked,
            agent,
            tree: Digest::sha256(&packed),
            size: packed.len() as u64,
        };
        let args = Value::serialized(&args).map_err(|e| storage(e.to_string()))?;
        let mut io = self.0.open(build::MAKE, args).await.map_err(fault)?;
        // A builder that stops reading says why in an event.
        let _ = io.send.write_all(&packed).await;
        let _ = io.send.shutdown().await;
        let mut items = Items::new();
        let mut buf = vec![0u8; 16 << 10];
        loop {
            let n = match io.recv.read(&mut buf).await {
                Ok(0) => return Err(broke(io::ErrorKind::UnexpectedEof)),
                Ok(n) => n,
                Err(e) => return Err(broke(e)),
            };
            items.push(&buf[..n]);
            while let Some(item) = items.take_item().map_err(broke)? {
                let Some(event) = Event::read(&item).map_err(broke)? else {
                    continue;
                };
                heard(&event);
                if event.is_last() {
                    return Ok(event);
                }
            }
        }
    }
}
