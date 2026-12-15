//! The bridge's cache: the PDFs it fetched from Kavita and the pages it drew
//! from them, in one directory under one size limit; the least recently read
//! goes first (docs/library.md).
//!
//! It is shared by every person: a file is fetched once whoever reads it.
//! **So the cache never decides who may read.** The bridge asks Kavita, as
//! the person, before it answers any page, from the cache or not; see
//! [`crate::service`].
//!
//! A file is written whole under a temporary name and renamed into place,
//! and never written again, so a reader never sees half of one and a mapped
//! file does not change under its reader. Removing a file being read is
//! safe: the reader keeps what it opened. Which was read last survives a
//! restart as the files' modification times.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// A name a cached file never has: one being written.
const PART: &str = ".part";

#[derive(Debug)]
struct Entry {
    size: u64,
    read: u64,
}

#[derive(Debug, Default)]
struct Index {
    entries: HashMap<String, Entry>,
    total: u64,
    clock: u64,
}

/// The cache.
#[derive(Debug)]
pub struct Cache {
    dir: PathBuf,
    limit: u64,
    index: Mutex<Index>,
    parts: AtomicU64,
}

impl Cache {
    /// The cache in `dir`, holding at most `limit` bytes. Files left half
    /// written by an earlier run are removed.
    pub fn open(dir: &Path, limit: u64) -> Result<Cache, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = entry
                .metadata()
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
            if !meta.is_file() {
                continue;
            }
            if name.ends_with(PART) {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let when = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((when, name, meta.len()));
        }
        found.sort();
        let mut index = Index::default();
        for (_, name, size) in found {
            index.clock += 1;
            index.total += size;
            index.entries.insert(
                name,
                Entry {
                    size,
                    read: index.clock,
                },
            );
        }
        let cache = Cache {
            dir: dir.to_owned(),
            limit,
            index: Mutex::new(index),
            parts: AtomicU64::new(0),
        };
        cache.evict(None);
        Ok(cache)
    }

    /// The cached file `name`, marked as just read; `None` if not cached.
    pub fn get(&self, name: &str) -> Option<PathBuf> {
        let mut index = self.index.lock().expect("cache index");
        index.clock += 1;
        let clock = index.clock;
        let entry = index.entries.get_mut(name)?;
        entry.read = clock;
        let path = self.dir.join(name);
        // Best effort: only the order after a restart depends on it.
        if let Ok(file) = std::fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(path)
    }

    /// A fresh path to write a file at before [`Cache::put`] takes it.
    pub fn part(&self) -> PathBuf {
        let n = self.parts.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("{}-{n}{PART}", std::process::id()))
    }

    /// Takes the file at `part` (from [`Cache::part`]) in as `name`, then
    /// removes the least recently read files until the cache is under its
    /// limit again, never `name` itself. The path it is now at.
    pub fn put(&self, name: &str, part: &Path) -> Result<PathBuf, String> {
        let size = std::fs::metadata(part)
            .map_err(|e| format!("{}: {e}", part.display()))?
            .len();
        let path = self.dir.join(name);
        std::fs::rename(part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        {
            let mut index = self.index.lock().expect("cache index");
            index.clock += 1;
            let read = index.clock;
            if let Some(old) = index.entries.insert(name.to_owned(), Entry { size, read }) {
                index.total -= old.size;
            }
            index.total += size;
        }
        self.evict(Some(name));
        Ok(path)
    }

    /// Writes `bytes` in as `name`, as [`Cache::put`] does.
    pub fn put_bytes(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let part = self.part();
        std::fs::write(&part, bytes).map_err(|e| format!("{}: {e}", part.display()))?;
        self.put(name, &part).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
    }

    /// The bytes the cache holds now.
    pub fn total(&self) -> u64 {
        self.index.lock().expect("cache index").total
    }

    fn evict(&self, keep: Option<&str>) {
        let mut index = self.index.lock().expect("cache index");
        while index.total > self.limit {
            let oldest = index
                .entries
                .iter()
                .filter(|(name, _)| Some(name.as_str()) != keep)
                .min_by_key(|(_, entry)| entry.read)
                .map(|(name, _)| name.clone());
            let Some(name) = oldest else { break };
            let entry = index.entries.remove(&name).expect("listed");
            index.total -= entry.size;
            let _ = std::fs::remove_file(self.dir.join(&name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_recently_read_goes_first_and_the_newest_stays() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path(), 10).unwrap();
        cache.put_bytes("a", b"aaaa").unwrap();
        cache.put_bytes("b", b"bbbb").unwrap();
        assert!(cache.get("a").is_some(), "a is read: b is now the oldest");
        cache.put_bytes("c", b"cccc").unwrap();
        assert!(cache.get("b").is_none() && !dir.path().join("b").exists());
        assert!(cache.get("a").is_some() && cache.get("c").is_some());
        assert_eq!(cache.total(), 8);
        // One file over the limit is kept until the next comes.
        cache.put_bytes("big", &[0; 20]).unwrap();
        assert!(cache.get("big").is_some());
        assert_eq!(cache.total(), 20);
    }

    #[test]
    fn a_restart_keeps_what_was_cached_and_drops_what_was_half_written() {
        let dir = tempfile::tempdir().unwrap();
        {
            let cache = Cache::open(dir.path(), 100).unwrap();
            cache.put_bytes("a", b"aaaa").unwrap();
            std::fs::write(cache.part(), b"half").unwrap();
        }
        let cache = Cache::open(dir.path(), 100).unwrap();
        assert!(cache.get("a").is_some());
        assert_eq!(cache.total(), 4);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "the half-written file is gone");
        // A smaller limit at the next start is kept at once.
        drop(cache);
        let cache = Cache::open(dir.path(), 2).unwrap();
        assert_eq!(cache.total(), 0);
    }
}
