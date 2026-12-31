//! Blobs on disk, named by their digest.
//!
//! ```text
//! <store>/blobs/sha256/ab/abcdef…   content, read-only once renamed
//! <store>/tmp/                       uploads in progress; emptied at start
//! ```
//!
//! A blob appears under its name only once it is complete and on disk: it is
//! written to a file in `tmp/`, synced, renamed into place, and the directory
//! it landed in is synced. A crash leaves at most a file in `tmp/`, which the
//! next start removes, never a partial blob under a real name. `tmp/` is inside
//! the store so the rename never crosses a filesystem. A blob is made
//! read-only before it is renamed into place.
//!
//! One depot at a time: opening takes an exclusive lock on `<store>/lock`
//! for as long as the store is open. A second depot on the same directory
//! would empty the first one's `tmp/` and append to the same index log.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use kuri_pub::Digest;
use kuri_pub::digest::Alg;
use kuri_pub::methods::Disk;

/// The blob directory of a store.
#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    next_tmp: AtomicU64,
    /// How many bytes the blobs hold whose digest starts with each byte, once
    /// that was counted. Whoever puts a blob there or takes one off holds its
    /// entry, so that a count neither misses it nor has it twice.
    sizes: [Mutex<Option<u64>>; 256],
    /// Held while the store is open; the lock goes with it.
    _lock: File,
}

impl Store {
    /// Opens the store at `root`, creating its directories, and removes what
    /// an earlier run left in `tmp/`.
    pub fn open(root: &Path) -> io::Result<Store> {
        fs::create_dir_all(root.join("blobs"))?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    format!("{} is in use by another depot", root.display()),
                ));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        // Only now, holding the lock: nobody else is writing into tmp/.
        let tmp = root.join("tmp");
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?;
        }
        fs::create_dir_all(&tmp)?;
        sync_dir(root)?;
        Ok(Store {
            root: root.to_owned(),
            next_tmp: AtomicU64::new(0),
            sizes: std::array::from_fn(|_| Mutex::new(None)),
            _lock: lock,
        })
    }

    /// Where blob `digest` lives.
    pub fn path(&self, digest: &Digest) -> PathBuf {
        let hex = digest.hex();
        self.root
            .join("blobs")
            .join(digest.alg().as_str())
            .join(&hex[..2])
            .join(hex)
    }

    /// The blob's size, or `None` if the store does not hold it.
    pub fn size(&self, digest: &Digest) -> io::Result<Option<u64>> {
        match fs::metadata(self.path(digest)) {
            Ok(m) => Ok(Some(m.len())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn sizes(&self, byte: u8) -> MutexGuard<'_, Option<u64>> {
        self.sizes[usize::from(byte)]
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// How many bytes all the blobs hold. The first time it reads every
    /// directory of the store, one at a time: only what is to go into the one
    /// being read waits for it.
    pub fn held(&self) -> io::Result<u64> {
        let mut all = 0;
        for byte in 0..=u8::MAX {
            let mut sizes = self.sizes(byte);
            all += match *sizes {
                Some(known) => known,
                None => *sizes.insert(self.count(byte)?),
            };
        }
        Ok(all)
    }

    /// Adds up the blobs whose digest starts with `byte`, on the disk. What
    /// else lies there, as a file manager leaves files in the directories it
    /// shows, is no blob, and no reason not to say.
    fn count(&self, byte: u8) -> io::Result<u64> {
        let mut bytes = 0;
        for alg in fs::read_dir(self.root.join("blobs"))? {
            let alg = alg?;
            let name = alg.file_name();
            let Some(name) = name.to_str().filter(|name| Alg::parse(name).is_ok()) else {
                continue;
            };
            let blobs = match fs::read_dir(alg.path().join(format!("{byte:02x}"))) {
                Ok(blobs) => blobs,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for blob in blobs {
                let blob = blob?;
                let hex = blob.file_name();
                if hex
                    .to_str()
                    .is_some_and(|hex| Digest::new(name, hex).is_ok())
                {
                    bytes += blob.metadata()?.len();
                }
            }
        }
        Ok(bytes)
    }

    /// The disk the store is on, or `None` if it does not say how large it is.
    #[cfg(unix)]
    pub fn disk(&self) -> io::Result<Option<Disk>> {
        let disk = rustix::fs::statvfs(&self.root)?;
        Ok((disk.f_blocks != 0).then(|| Disk {
            total: disk.f_blocks.saturating_mul(disk.f_frsize),
            // What is kept back for root is not the depot's to write.
            free: disk.f_bavail.saturating_mul(disk.f_frsize),
        }))
    }

    /// The disk the store is on: not asked on this system.
    #[cfg(not(unix))]
    pub fn disk(&self) -> io::Result<Option<Disk>> {
        Ok(None)
    }

    /// A new, empty file in `tmp/` and its path. Each call names a new one.
    pub fn temporary(&self) -> io::Result<(PathBuf, File)> {
        let n = self.next_tmp.fetch_add(1, Ordering::Relaxed);
        let path = self
            .root
            .join("tmp")
            .join(format!("{}-{n}", std::process::id()));
        let file = File::options().write(true).create_new(true).open(&path)?;
        Ok((path, file))
    }

    /// Makes the complete file at `tmp` the blob `digest`: syncs it, renames
    /// it into place, and syncs the directory it landed in. The caller has
    /// checked that its content hashes to `digest`.
    pub fn commit(&self, tmp: &Path, file: File, digest: &Digest) -> io::Result<()> {
        let mut read_only = file.metadata()?.permissions();
        read_only.set_readonly(true);
        file.set_permissions(read_only)?;
        file.sync_all()?;
        let size = file.metadata()?.len();
        drop(file);
        let dest = self.path(digest);
        let dir = dest.parent().expect("a blob path has a directory");
        if !dir.exists() {
            fs::create_dir_all(dir)?;
            // The new directories must survive a crash too, or the rename
            // into them could be lost with them.
            sync_dir(dir.parent().expect("under blobs/<alg>"))?;
            sync_dir(&self.root.join("blobs"))?;
        }
        {
            let mut sizes = self.sizes(first_byte(digest));
            // Two uploads of one blob both come here, and leave one.
            let before = self.size(digest)?.unwrap_or(0);
            fs::rename(tmp, &dest)?;
            if let Some(known) = sizes.as_mut() {
                *known = known.saturating_sub(before) + size;
            }
        }
        sync_dir(dir)
    }

    /// Stores `bytes` as blob `digest`, unless it is already there.
    pub fn put_bytes(&self, digest: &Digest, bytes: &[u8]) -> io::Result<()> {
        if self.size(digest)?.is_some() {
            return Ok(());
        }
        let (path, mut file) = self.temporary()?;
        let result = file
            .write_all(bytes)
            .and_then(|()| self.commit(&path, file, digest));
        if result.is_err() {
            let _ = fs::remove_file(&path);
        }
        result
    }

    /// Takes the blob `digest` off the disk, if it is there, for good: the
    /// directory it was in is synced. Whoever reads it now reads on.
    pub fn remove(&self, digest: &Digest) -> io::Result<()> {
        let path = self.path(digest);
        {
            let mut sizes = self.sizes(first_byte(digest));
            let Some(size) = self.size(digest)? else {
                return Ok(());
            };
            fs::remove_file(&path)?;
            if let Some(known) = sizes.as_mut() {
                *known = known.saturating_sub(size);
            }
        }
        sync_dir(path.parent().expect("a blob path has a directory"))
    }

    /// The blob's content, whole. For manifests, which are small.
    pub fn read(&self, digest: &Digest) -> io::Result<Vec<u8>> {
        fs::read(self.path(digest))
    }
}

/// The byte that names the directory `digest`'s blob is in.
fn first_byte(digest: &Digest) -> u8 {
    u8::from_str_radix(&digest.hex()[..2], 16).expect("a digest is hex")
}

/// Syncs a directory, so the names created or renamed in it are on disk.
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_is_held_is_counted_once_and_kept_up() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.held().unwrap(), 0);
        let blobs: Vec<Vec<u8>> = (1..=300).map(|n| vec![7; n]).collect();
        let all: u64 = (1..=300).sum();
        for blob in &blobs {
            store.put_bytes(&Digest::sha256(blob), blob).unwrap();
        }
        assert_eq!(store.held().unwrap(), all);
        // The same blob a second time, as two uploads at once end.
        let twice = Digest::sha256(&blobs[9]);
        let (tmp, mut file) = store.temporary().unwrap();
        file.write_all(&blobs[9]).unwrap();
        store.commit(&tmp, file, &twice).unwrap();
        assert_eq!(store.held().unwrap(), all);
        store.remove(&twice).unwrap();
        store.remove(&twice).unwrap();
        assert_eq!(store.held().unwrap(), all - 10);
        // Opened anew, it counts what is there.
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.held().unwrap(), all - 10);
    }

    #[test]
    fn what_a_file_manager_leaves_does_not_stop_the_count() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let digest = Digest::sha256(b"hello");
        store.put_bytes(&digest, b"hello").unwrap();
        let blobs = dir.path().join("blobs");
        fs::write(blobs.join(".DS_Store"), b"left").unwrap();
        fs::create_dir(blobs.join("@eaDir")).unwrap();
        let beside = store.path(&digest);
        fs::create_dir(beside.with_file_name("@eaDir")).unwrap();
        fs::write(beside.with_file_name(".DS_Store"), b"left").unwrap();
        assert_eq!(store.held().unwrap(), 5);
    }

    #[test]
    #[cfg(unix)]
    fn the_disk_says_what_is_free_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let disk = store.disk().unwrap().expect("a disk that says");
        assert!(disk.total > 0 && disk.free <= disk.total, "{disk:?}");
    }

    use super::*;

    #[test]
    fn a_blob_lands_under_its_digest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let d = Digest::sha256(b"hello");
        assert_eq!(store.size(&d).unwrap(), None);
        store.put_bytes(&d, b"hello").unwrap();
        assert_eq!(store.size(&d).unwrap(), Some(5));
        let hex = d.hex();
        assert_eq!(
            store.path(&d),
            dir.path().join("blobs/sha256").join(&hex[..2]).join(hex)
        );
        assert_eq!(store.read(&d).unwrap(), b"hello");
    }

    #[test]
    fn a_blob_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let d = Digest::sha256(b"x");
        store.put_bytes(&d, b"x").unwrap();
        assert!(
            fs::metadata(store.path(&d))
                .unwrap()
                .permissions()
                .readonly()
        );
    }

    #[test]
    fn one_depot_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = Store::open(dir.path()).unwrap();
        let (path, _file) = first.temporary().unwrap();
        let e = Store::open(dir.path()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ResourceBusy);
        // The second open gave up before touching the first one's uploads.
        assert!(path.exists());
        drop(first);
        Store::open(dir.path()).unwrap();
    }

    #[test]
    fn opening_empties_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let (path, _file) = store.temporary().unwrap();
        assert!(path.exists());
        drop(store);
        Store::open(dir.path()).unwrap();
        assert!(!path.exists());
        assert!(dir.path().join("tmp").is_dir());
    }

    #[test]
    fn temporary_files_have_distinct_names() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let (a, _) = store.temporary().unwrap();
        let (b, _) = store.temporary().unwrap();
        assert_ne!(a, b);
    }
}
