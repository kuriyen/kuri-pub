//! A version made of a source tree and what was built from it, and its way
//! into a depot.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kuri_pub::tree::{self, EntryKind};
use kuri_pub::{Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, Version};
use sha2::{Digest as _, Sha256};

use crate::Pub;

/// The packed tree, removed once it is done with, however that ends.
#[derive(Debug)]
struct Packed(PathBuf);

impl Drop for Packed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A version that is read and hashed whole, and not yet in a depot.
#[derive(Debug)]
pub struct Ready {
    manifest: Manifest,
    source: Digest,
    /// How many files it has.
    files: usize,
    /// Where the bytes of each digest are.
    paths: Vec<(Digest, PathBuf)>,
    _packed: Packed,
}

/// Reads the version of `out`'s files whose origin is the source `tree`,
/// packed whole into the folder `scratch` for as long as [`Ready`] is there.
/// It carries no creation time, so the same tree and output are the same
/// version again.
pub fn ready(
    (kind, name, version): (&Kind, &Name, &Version),
    tree: &Path,
    out: &Path,
    scratch: &Path,
) -> Result<Ready, String> {
    // Named for this process, so that two in one folder do not pack into one
    // file.
    let packed = Packed(scratch.join(format!("publish-{}.tar", std::process::id())));
    let source = pack(tree, &packed.0)?;
    let files = outputs(out)?;
    let mut paths: Vec<(Digest, PathBuf)> = vec![(source.clone(), packed.0.clone())];
    let mut m = ManifestBuilder::new(kind, name, version).origin(&Origin::Build {
        source: source.clone(),
    });
    for (path, digest, size) in &files {
        m = m.file(path, digest, *size);
        paths.push((digest.clone(), out.join(path)));
    }
    Ok(Ready {
        manifest: m.build().map_err(|f| format!("the manifest: {f}"))?,
        source,
        files: files.len(),
        paths,
        _packed: packed,
    })
}

impl Ready {
    /// The version's manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Puts what `depot` does not hold of it there, and publishes it. No
    /// channel moves.
    pub async fn publish(&self, depot: &Pub) -> Result<(), Fault> {
        let mut digests: Vec<Digest> = self.paths.iter().map(|(d, _)| d.clone()).collect();
        digests.sort();
        digests.dedup();
        let path_of = |d: &Digest| {
            let mut all = self.paths.iter();
            let found = all.find(|(have, _)| have == d);
            found.map(|(_, p)| p.clone()).unwrap_or_default()
        };
        depot.put_missing(&digests, path_of).await?;
        depot.publish(&self.manifest).await
    }
}

impl std::fmt::Display for Ready {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Ready {
            manifest: m,
            source,
            files,
            ..
        } = self;
        let (kind, name, version, digest) = (m.kind(), m.name(), m.version(), m.digest());
        write!(
            f,
            "{kind}/{name} {version}: {digest} ({files} files, source {source})"
        )
    }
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
