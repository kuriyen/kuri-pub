//! The files of the candidates being shown, fetched from the depot when a
//! browser first asks for one and kept by digest while a session needs them.
//! No request names a path here: a file is found in a manifest first.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kuri_pub::{Code, Digest, Fault};
use kuri_pub_client::Pub;

/// Files kept by digest in a directory of the previewer's own.
#[derive(Debug, Clone)]
pub struct Files {
    dir: PathBuf,
    /// One lock for each file being fetched, so it is fetched once.
    fetching: Arc<Mutex<HashMap<Digest, Arc<tokio::sync::Mutex<()>>>>>,
}

fn storage(at: &Path, e: &io::Error) -> Fault {
    Fault::new(Code::Storage, format!("{}: {e}", at.display()))
}

impl Files {
    /// An empty store at `dir`: what an earlier run left there is removed.
    pub fn new(dir: &Path) -> io::Result<Files> {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => std::fs::create_dir_all(dir)?,
        }
        Ok(Files {
            dir: dir.to_owned(),
            fetching: Arc::default(),
        })
    }

    /// The file with this digest, open, fetched first if it is not here.
    /// Fetching goes on if the asker leaves, so no half of one is written
    /// by two.
    pub async fn open(
        &self,
        depot: Option<Pub>,
        digest: &Digest,
        size: u64,
    ) -> Result<tokio::fs::File, Fault> {
        let at = self.dir.join(digest.hex());
        if let Ok(file) = tokio::fs::File::open(&at).await {
            return Ok(file);
        }
        let depot = depot.ok_or_else(|| Fault::new(Code::Storage, "pub is out of reach"))?;
        let (files, digest) = (self.clone(), digest.clone());
        let fetch = async move { files.fetch(&depot, &digest, size).await };
        tokio::spawn(fetch)
            .await
            .map_err(|e| Fault::new(Code::Storage, format!("fetching: {e}")))??;
        tokio::fs::File::open(&at)
            .await
            .map_err(|e| storage(&at, &e))
    }

    async fn fetch(&self, depot: &Pub, digest: &Digest, size: u64) -> Result<(), Fault> {
        let turn = {
            let mut fetching = self.fetching.lock().expect("not poisoned");
            fetching.entry(digest.clone()).or_default().clone()
        };
        let got = {
            let _turn = turn.lock().await;
            self.fetch_alone(depot, digest, size).await
        };
        // The last to need the lock takes it away: gone sooner, one that
        // comes now would fetch beside one that waited.
        let mut fetching = self.fetching.lock().expect("not poisoned");
        if Arc::strong_count(&turn) == 2 {
            fetching.remove(digest);
        }
        got
    }

    async fn fetch_alone(&self, depot: &Pub, digest: &Digest, size: u64) -> Result<(), Fault> {
        let at = self.dir.join(digest.hex());
        if tokio::fs::try_exists(&at).await.unwrap_or(false) {
            return Ok(());
        }
        let part = self.dir.join(format!("{}.part", digest.hex()));
        if let Err(fault) = depot.fetch(digest, size, &part).await {
            // What came may be wrong, and is not worth carrying on from.
            let _ = tokio::fs::remove_file(&part).await;
            return Err(fault);
        }
        tokio::fs::rename(&part, &at)
            .await
            .map_err(|e| storage(&at, &e))
    }

    /// Removes every file but these, and not one being fetched.
    pub fn keep_only(&self, keep: &BTreeSet<Digest>) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let keep: BTreeSet<&str> = keep.iter().map(Digest::hex).collect();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".part") && !keep.contains(&*name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}
