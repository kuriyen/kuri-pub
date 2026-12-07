//! The builder as a client of `pub` (builder.md, "Where it runs"): the base
//! version and its source come from the depot, and the candidate goes back
//! to it. Every request goes through the home's gateway, from a node that is
//! not behind it.

use std::collections::BTreeSet;

use kuri_link::{CallError, Client, FaultCode, Value};
use kuri_pub::methods::{
    self, GetArgs, HasArgs, ManifestArgs, ManifestReply, PublishArgs, PublishReply, PutArgs,
    PutResult, SetChannelArgs, VersionsArgs, VersionsPage,
};
use kuri_pub::{Channel, Code, Digest, Fault, Kind, Manifest, Name, Version};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::blobs::Blobs;

/// The largest source tree fetched: a page's source is a few megabytes.
pub const MAX_SOURCE: u64 = 512 << 20;

/// How many times a blob cut short on the way is asked for again.
const FETCH_TRIES: usize = 3;

/// A client of `pub`.
#[derive(Debug, Clone)]
pub struct Depot(pub Client);

fn storage(detail: impl Into<String>) -> Fault {
    Fault::new(Code::Storage, detail)
}

/// A depot's fault as it sent it; anything else is the depot out of reach.
fn fault(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message),
        other => storage(format!("the depot: {other}")),
    }
}

impl Depot {
    async fn call<A: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        args: &A,
    ) -> Result<R, Fault> {
        let args = Value::serialized(args).map_err(|e| storage(e.to_string()))?;
        let reply = self.0.call(method, args).await.map_err(fault)?;
        reply
            .deserialized()
            .map_err(|e| storage(format!("the depot's reply to {method}: {e}")))
    }

    /// The manifest of one version, checked.
    pub async fn manifest(
        &self,
        kind: &Kind,
        name: &Name,
        version: &Version,
    ) -> Result<Manifest, Fault> {
        let reply: ManifestReply = self
            .call(
                methods::MANIFEST,
                &ManifestArgs {
                    kind: kind.clone(),
                    name: name.clone(),
                    version: Some(version.clone()),
                    channel: None,
                },
            )
            .await?;
        Manifest::from_value(reply.manifest)
    }

    /// Every version the name has.
    pub async fn versions(&self, kind: &Kind, name: &Name) -> Result<BTreeSet<String>, Fault> {
        let mut all = BTreeSet::new();
        let mut after = None;
        loop {
            let page: VersionsPage = self
                .call(
                    methods::VERSIONS,
                    &VersionsArgs {
                        kind: kind.clone(),
                        name: name.clone(),
                        after: after.clone(),
                        limit: Some(methods::MAX_LIMIT),
                    },
                )
                .await?;
            all.extend(page.items.into_iter().map(|i| i.version));
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(all),
            }
        }
    }

    /// Fetches a blob of at most `max` bytes into `blobs`, checking its
    /// digest. A stream through a relay and a facade that breaks arrives
    /// as an early end, so a blob that does not hash right is asked for
    /// again, whole, a few times.
    pub async fn fetch(&self, digest: &Digest, max: u64, blobs: &Blobs) -> Result<(), Fault> {
        let mut last = String::new();
        for _ in 0..FETCH_TRIES {
            let args = Value::serialized(&GetArgs {
                digest: digest.clone(),
                offset: None,
            })
            .map_err(|e| storage(e.to_string()))?;
            let mut io = self.0.open(methods::GET, args).await.map_err(fault)?;
            let _ = io.send.shutdown().await;
            let mut bytes = Vec::new();
            let read = (&mut io.recv).take(max + 1).read_to_end(&mut bytes).await;
            if let Err(e) = read {
                last = e.to_string();
                continue;
            }
            if bytes.len() as u64 > max {
                return Err(Fault::new(
                    Code::TooLarge,
                    format!("{digest} is over {max} bytes"),
                ));
            }
            if Digest::sha256(&bytes) != *digest {
                last = format!("{} bytes that do not hash to {digest}", bytes.len());
                continue;
            }
            blobs.add(&bytes).map_err(|e| storage(e.to_string()))?;
            return Ok(());
        }
        Err(storage(format!("fetching {digest}: {last}")))
    }

    /// Puts each of `digests` the depot does not hold, from `blobs`.
    pub async fn put_missing(&self, blobs: &Blobs, digests: &[Digest]) -> Result<(), Fault> {
        for chunk in digests.chunks(methods::MAX_HAS) {
            let held: Vec<bool> = self
                .call(
                    methods::HAS,
                    &HasArgs {
                        digests: chunk.to_vec(),
                    },
                )
                .await?;
            for (digest, held) in chunk.iter().zip(held) {
                if !held {
                    self.put(blobs, digest).await?;
                }
            }
        }
        Ok(())
    }

    async fn put(&self, blobs: &Blobs, digest: &Digest) -> Result<(), Fault> {
        let path = blobs.path(digest);
        let size = std::fs::metadata(&path)
            .map_err(|e| storage(e.to_string()))?
            .len();
        let args = Value::serialized(&PutArgs {
            digest: digest.clone(),
            size,
        })
        .map_err(|e| storage(e.to_string()))?;
        let mut io = self.0.open(methods::PUT, args).await.map_err(fault)?;
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| storage(e.to_string()))?;
        // A depot that holds the blob answers before reading it all and stops
        // reading; its answer, not the write's failure, is the outcome.
        let _ = tokio::io::copy(&mut file, &mut io.send).await;
        let _ = io.send.shutdown().await;
        let mut reply = Vec::new();
        io.recv
            .read_to_end(&mut reply)
            .await
            .map_err(|e| storage(e.to_string()))?;
        ciborium::from_reader::<PutResult, _>(reply.as_slice())
            .map_err(|e| storage(format!("the depot's answer to put: {e}")))?
            .into_result()
            .map(|_| ())
    }

    /// Publishes `manifest`; one already published the same is fine.
    pub async fn publish(&self, manifest: &Manifest) -> Result<(), Fault> {
        let _: PublishReply = self
            .call(
                methods::PUBLISH,
                &PublishArgs {
                    manifest: manifest.value().clone(),
                },
            )
            .await?;
        Ok(())
    }

    /// Moves `channel` of the version's name to it, wherever it was.
    pub async fn move_channel(&self, manifest: &Manifest, channel: &Channel) -> Result<(), Fault> {
        let _: methods::SetChannelReply = self
            .call(
                methods::SET_CHANNEL,
                &SetChannelArgs {
                    kind: manifest.kind().clone(),
                    name: manifest.name().clone(),
                    channel: channel.clone(),
                    version: manifest.version().clone(),
                    expect: None,
                },
            )
            .await?;
        Ok(())
    }
}
