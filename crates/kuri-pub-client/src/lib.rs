//! A client of the Kuri Link app `pub` (docs/contract.md), as the programs
//! of this repository that call a depot use it: a builder, which fetches a
//! version's source and publishes candidates, and a follower, which fetches
//! what a channel points at. Every fault the depot sends comes back as the
//! [`Fault`] it is; a depot out of reach is `storage`.
//!
//! [`home`] is how such a program finds the home's gateway at each start:
//! by a ticket left for it once, then by the address it kept. [`build`] is a
//! person's agent's side of a builder, and `resident` is what a program that
//! both serves and calls does from start to stop.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod build;
pub mod home;
pub mod publish;
#[cfg(unix)]
pub mod resident;

use std::collections::BTreeSet;
use std::path::Path;

use kuri_link::{CallError, Client, FaultCode, Value};
use kuri_pub::methods::{
    self, Empty, GetArgs, HasArgs, ManifestArgs, ManifestReply, OfferArgs, PublishArgs,
    PublishReply, PutArgs, PutResult, SetChannelArgs, SetChannelReply, Space, VersionItem,
    VersionsArgs, VersionsPage,
};
use kuri_pub::told::Told;
use kuri_pub::{Channel, Code, Digest, Fault, Kind, Manifest, Name, Version};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How many times a blob is asked for again after its stream ended short
/// without bringing a byte.
const STALLS: usize = 3;

/// Appends what `from` gives to `to` until it ends or breaks; how many
/// bytes came. A break on the way in is the depot's or the network's: what
/// came before it counts, and the caller asks again from there. A failure
/// to write is this side's, a full disk say, and is the caller's error.
async fn append<R, W>(from: &mut R, to: &mut W) -> std::io::Result<u64>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 64 << 10];
    let mut got = 0;
    loop {
        let n = match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        to.write_all(&buf[..n]).await?;
        got += n as u64;
    }
    // A tokio file writes in the background: until this, its length, from
    // which the next ask starts, may not count what was written.
    to.flush().await?;
    Ok(got)
}

/// A client of `pub`.
#[derive(Debug, Clone)]
pub struct Pub(pub Client);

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

/// What `manifest` answered: the manifest, checked, and where it was found.
#[derive(Debug, Clone)]
pub struct Found {
    /// The manifest.
    pub manifest: Manifest,
    /// The channel's position, when asked by channel.
    pub seq: Option<u64>,
}

impl Pub {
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

    async fn manifest_of(&self, args: ManifestArgs) -> Result<Found, Fault> {
        let reply: ManifestReply = self.call(methods::MANIFEST, &args).await?;
        Ok(Found {
            manifest: Manifest::from_value(reply.manifest)?,
            seq: reply.seq,
        })
    }

    /// The manifest of one version, checked.
    pub async fn manifest(
        &self,
        kind: &Kind,
        name: &Name,
        version: &Version,
    ) -> Result<Manifest, Fault> {
        let found = self
            .manifest_of(ManifestArgs {
                kind: kind.clone(),
                name: name.clone(),
                version: Some(version.clone()),
                channel: None,
            })
            .await?;
        Ok(found.manifest)
    }

    /// The manifest a channel points at, checked, with the channel's
    /// position.
    pub async fn on_channel(
        &self,
        kind: &Kind,
        name: &Name,
        channel: &Channel,
    ) -> Result<Found, Fault> {
        self.manifest_of(ManifestArgs {
            kind: kind.clone(),
            name: name.clone(),
            version: None,
            channel: Some(channel.clone()),
        })
        .await
    }

    /// Every version the name has.
    pub async fn versions(&self, kind: &Kind, name: &Name) -> Result<BTreeSet<String>, Fault> {
        Ok(self
            .versions_in_order(kind, name)
            .await?
            .into_iter()
            .collect())
    }

    /// Every version the name has, in the order they were published.
    pub async fn versions_in_order(&self, kind: &Kind, name: &Name) -> Result<Vec<String>, Fault> {
        let items = self.version_items(kind, name).await?;
        Ok(items.into_iter().map(|i| i.version).collect())
    }

    /// Every version the name has, in the order they were published, as the
    /// depot lists them.
    pub async fn version_items(&self, kind: &Kind, name: &Name) -> Result<Vec<VersionItem>, Fault> {
        let mut all = Vec::new();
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
            all.extend(page.items);
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(all),
            }
        }
    }

    /// Fetches a blob into `to`, appending from wherever `to` already
    /// ends, until it holds `size` bytes, then checks their digest. A
    /// stream through a relay and a facade that breaks arrives as an early
    /// end; the blob is then asked for again from where it stopped
    /// (contract.md §3), and given up after a few asks that bring nothing.
    pub async fn fetch(&self, digest: &Digest, size: u64, to: &Path) -> Result<(), Fault> {
        let io_err = |e: std::io::Error| storage(format!("{}: {e}", to.display()));
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(to)
            .await
            .map_err(io_err)?;
        let mut have = file.metadata().await.map_err(io_err)?.len();
        let mut stalls = 0;
        while have < size {
            let args = Value::serialized(&GetArgs {
                digest: digest.clone(),
                offset: Some(have),
            })
            .map_err(|e| storage(e.to_string()))?;
            let mut io = self.0.open(methods::GET, args).await.map_err(fault)?;
            let _ = io.send.shutdown().await;
            // Never more than the manifest says: a depot that sends more
            // than `size` has sent something else.
            let mut stream = (&mut io.recv).take(size - have);
            let got = append(&mut stream, &mut file).await.map_err(io_err)?;
            have = file.metadata().await.map_err(io_err)?.len();
            if got == 0 {
                stalls += 1;
                if stalls >= STALLS {
                    return Err(storage(format!(
                        "fetching {digest}: {have} of {size} bytes, and no more came"
                    )));
                }
            } else {
                stalls = 0;
            }
        }
        file.flush().await.map_err(io_err)?;
        file.sync_all().await.map_err(io_err)?;
        drop(file);
        let (len, hashed) = hash_file(to).await.map_err(io_err)?;
        if len != size || hashed != *digest {
            return Err(Fault::new(
                Code::DigestMismatch,
                format!("{} does not hold {digest}", to.display()),
            ));
        }
        Ok(())
    }

    /// Fetches a blob whose size is not known, such as a version's source,
    /// whole into memory, refusing one over `max` bytes. One that comes
    /// short is asked for again, whole, a few times.
    pub async fn fetch_whole(&self, digest: &Digest, max: u64) -> Result<Vec<u8>, Fault> {
        let mut last = String::new();
        for _ in 0..STALLS {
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
            return Ok(bytes);
        }
        Err(storage(format!("fetching {digest}: {last}")))
    }

    /// How much room the depot has, and what it holds; `None` from a home
    /// that cannot say yet, having a depot from before it could be asked or a
    /// gateway that does not let this program ask.
    pub async fn space(&self) -> Result<Option<Space>, Fault> {
        let args = Value::serialized(&Empty {}).map_err(|e| storage(e.to_string()))?;
        match self.0.call(methods::SPACE, args).await {
            Ok(reply) => reply
                .deserialized()
                .map(Some)
                .map_err(|e| storage(format!("the depot's reply to {}: {e}", methods::SPACE))),
            Err(CallError::Fault(f))
                if matches!(f.code, FaultCode::NoSuchMethod | FaultCode::Denied) =>
            {
                Ok(None)
            }
            Err(e) => Err(fault(e)),
        }
    }

    /// Puts each of `digests` the depot does not hold, reading each from
    /// the file `path_of` names. If the depot says that all of them together
    /// do not fit, it is `storage`, and none is put. The room is not kept: the
    /// disk may still fill up on the way.
    pub async fn put_missing(
        &self,
        digests: &[Digest],
        path_of: impl Fn(&Digest) -> std::path::PathBuf,
    ) -> Result<(), Fault> {
        let mut missing = BTreeSet::new();
        for chunk in digests.chunks(methods::MAX_HAS) {
            let held: Vec<bool> = self
                .call(
                    methods::HAS,
                    &HasArgs {
                        digests: chunk.to_vec(),
                    },
                )
                .await?;
            missing.extend(chunk.iter().zip(held).filter(|(_, h)| !h).map(|(d, _)| d));
        }
        if missing.is_empty() {
            return Ok(());
        }
        let mut size = 0u64;
        for digest in &missing {
            let path = path_of(digest);
            size += std::fs::metadata(&path)
                .map_err(|e| storage(format!("{}: {e}", path.display())))?
                .len();
        }
        if let Some(disk) = self.space().await?.and_then(|s| s.disk)
            && size > disk.free
        {
            return Err(storage(format!(
                "no room for the {size} bytes to upload, only for {}; nothing was uploaded",
                disk.free
            )));
        }
        for digest in missing {
            self.put(digest, &path_of(digest)).await?;
        }
        Ok(())
    }

    /// Puts the file at `path`, which must hash to `digest`.
    pub async fn put(&self, digest: &Digest, path: &Path) -> Result<(), Fault> {
        let size = std::fs::metadata(path)
            .map_err(|e| storage(e.to_string()))?
            .len();
        let args = Value::serialized(&PutArgs {
            digest: digest.clone(),
            size,
        })
        .map_err(|e| storage(e.to_string()))?;
        let mut io = self.0.open(methods::PUT, args).await.map_err(fault)?;
        let mut file = tokio::fs::File::open(path)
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
        self.publish_reply(manifest).await.map(|_| ())
    }

    /// Publishes `manifest`, with the depot's answer: whether it is new.
    pub async fn publish_reply(&self, manifest: &Manifest) -> Result<PublishReply, Fault> {
        self.call(
            methods::PUBLISH,
            &PublishArgs {
                manifest: manifest.value().clone(),
            },
        )
        .await
    }

    /// Offers `manifest` as a candidate for `person`, who is not known to
    /// have said anything for it.
    pub async fn offer(&self, manifest: &Manifest, person: &str) -> Result<PublishReply, Fault> {
        self.offer_told(manifest, person, None).await
    }

    /// Offers `manifest` as a candidate for `person`, beside what they had
    /// `told` their assistant.
    pub async fn offer_told(
        &self,
        manifest: &Manifest,
        person: &str,
        told: Option<Told>,
    ) -> Result<PublishReply, Fault> {
        self.call(
            methods::OFFER,
            &OfferArgs {
                manifest: manifest.value().clone(),
                person: person.to_owned(),
                told,
            },
        )
        .await
    }

    /// Moves `channel` of the version's name to it. With `expect`, only
    /// if the channel is still at that position (`channel_moved` if not).
    pub async fn set_channel(
        &self,
        manifest: &Manifest,
        channel: &Channel,
        expect: Option<u64>,
    ) -> Result<SetChannelReply, Fault> {
        self.call(
            methods::SET_CHANNEL,
            &SetChannelArgs {
                kind: manifest.kind().clone(),
                name: manifest.name().clone(),
                channel: channel.clone(),
                version: manifest.version().clone(),
                expect,
            },
        )
        .await
    }
}

/// The length and SHA-256 of the file at `path`, read in pieces.
async fn hash_file(path: &Path) -> std::io::Result<(u64, Digest)> {
    use sha2::{Digest as _, Sha256};
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            return Ok((len, Digest::from_sha256(hasher.finalize().into())));
        }
        hasher.update(&buf[..n]);
        len += n as u64;
    }
}

#[cfg(test)]
mod tests;
