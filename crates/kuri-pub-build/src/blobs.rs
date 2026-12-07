//! The blobs a candidate needs, kept on the builder's disk by digest until
//! they are put to the depot.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use kuri_pub::Digest;
use sha2::{Digest as _, Sha256};

/// A directory of blobs, each a file named by its digest's hex.
#[derive(Debug, Clone)]
pub struct Blobs {
    dir: PathBuf,
}

impl Blobs {
    /// The blobs kept in `dir`, which is made if it is missing.
    pub fn new(dir: &Path) -> io::Result<Blobs> {
        fs::create_dir_all(dir)?;
        Ok(Blobs {
            dir: dir.to_owned(),
        })
    }

    /// Where the blob of `digest` is kept.
    pub fn path(&self, digest: &Digest) -> PathBuf {
        self.dir.join(digest.hex())
    }

    /// Keeps `bytes`, and says their digest and size.
    pub fn add(&self, bytes: &[u8]) -> io::Result<(Digest, u64)> {
        self.add_from(&mut &bytes[..])
    }

    /// Keeps what `from` reads to its end, and says its digest and size.
    /// Written beside its place and renamed into it, so a blob kept is
    /// whole.
    pub fn add_from(&self, from: &mut dyn Read) -> io::Result<(Digest, u64)> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            tmp.write_all(&buf[..n])?;
            size += n as u64;
        }
        let digest = Digest::from_sha256(hash.finalize().into());
        tmp.persist(self.path(&digest)).map_err(|e| e.error)?;
        Ok((digest, size))
    }

    /// Opens a kept blob.
    pub fn open(&self, digest: &Digest) -> io::Result<fs::File> {
        fs::File::open(self.path(digest))
    }
}
