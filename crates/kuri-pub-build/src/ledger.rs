//! The builder's own last move of each channel, kept so that `undo` takes
//! back that move and no other (builder.md, "Undo"). It is kept on disk:
//! a page undoes after it has reloaded into the change, and the builder
//! may have restarted in between.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kuri_pub::{Channel, Kind, Name, Version};
use serde::{Deserialize, Serialize};

/// One move the builder made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    /// The version it moved the channel to.
    pub to: Version,
    /// The version that move replaced.
    pub replaced: Version,
    /// The channel's position after it.
    pub seq: u64,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    kind: Kind,
    name: Name,
    channel: Channel,
    moved: Moved,
}

/// The file of last moves, one per channel of an app.
pub struct Ledger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Ledger {
    /// The ledger kept in `state`.
    pub fn new(state: &Path) -> Ledger {
        Ledger {
            path: state.join("moved.json"),
            lock: Mutex::new(()),
        }
    }

    /// The builder's last move of `channel`, if it is one it can undo.
    pub fn last(&self, kind: &Kind, name: &Name, channel: &Channel) -> io::Result<Option<Moved>> {
        let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self
            .read()?
            .into_iter()
            .find(|e| (&e.kind, &e.name, &e.channel) == (kind, name, channel))
            .map(|e| e.moved))
    }

    /// Keeps `moved` as the last move of `channel`; `None` keeps none, for
    /// a move that replaced nothing.
    pub fn record(
        &self,
        kind: &Kind,
        name: &Name,
        channel: &Channel,
        moved: Option<Moved>,
    ) -> io::Result<()> {
        let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.change(kind, name, channel, |_| moved)
    }

    /// Forgets the last move of `channel` if it is still `moved`: once
    /// undone, it cannot be undone again.
    pub fn forget(
        &self,
        kind: &Kind,
        name: &Name,
        channel: &Channel,
        moved: &Moved,
    ) -> io::Result<()> {
        let _held = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.change(kind, name, channel, |last| {
            last.filter(|last| last != moved)
        })
    }

    fn change(
        &self,
        kind: &Kind,
        name: &Name,
        channel: &Channel,
        f: impl FnOnce(Option<Moved>) -> Option<Moved>,
    ) -> io::Result<()> {
        let mut entries = self.read()?;
        let at = entries
            .iter()
            .position(|e| (&e.kind, &e.name, &e.channel) == (kind, name, channel));
        let last = at.map(|i| entries.remove(i).moved);
        if let Some(moved) = f(last) {
            entries.push(Entry {
                kind: kind.clone(),
                name: name.clone(),
                channel: channel.clone(),
                moved,
            });
        }
        self.write(&entries)
    }

    fn read(&self) -> io::Result<Vec<Entry>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// Writes beside the file and renames over it, so a crash leaves the
    /// old ledger or the new one, never half of one.
    fn write(&self, entries: &[Entry]) -> io::Result<()> {
        let dir = self.path.parent().expect("a file in the state directory");
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, entries).map_err(io::Error::other)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(to: &str, replaced: &str, seq: u64) -> Moved {
        Moved {
            to: Version::new(to).unwrap(),
            replaced: Version::new(replaced).unwrap(),
            seq,
        }
    }

    #[test]
    fn one_last_move_per_channel_and_forgotten_only_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let (kind, name) = (Kind::new("app").unwrap(), Name::new("a").unwrap());
        let (stable, preview) = (
            Channel::new("stable").unwrap(),
            Channel::new("preview").unwrap(),
        );
        let ledger = Ledger::new(dir.path());
        assert_eq!(ledger.last(&kind, &name, &stable).unwrap(), None);
        ledger
            .record(&kind, &name, &stable, Some(moved("1+p1", "1", 2)))
            .unwrap();
        ledger
            .record(&kind, &name, &stable, Some(moved("1+p2", "1+p1", 3)))
            .unwrap();
        ledger
            .record(&kind, &name, &preview, Some(moved("1+p3", "1", 9)))
            .unwrap();
        // Kept across a restart: a new ledger on the same state reads it.
        let ledger = Ledger::new(dir.path());
        assert_eq!(
            ledger.last(&kind, &name, &stable).unwrap(),
            Some(moved("1+p2", "1+p1", 3))
        );
        // A move other than the last one forgets nothing.
        ledger
            .forget(&kind, &name, &stable, &moved("1+p1", "1", 2))
            .unwrap();
        assert!(ledger.last(&kind, &name, &stable).unwrap().is_some());
        ledger
            .forget(&kind, &name, &stable, &moved("1+p2", "1+p1", 3))
            .unwrap();
        assert_eq!(ledger.last(&kind, &name, &stable).unwrap(), None);
        assert!(ledger.last(&kind, &name, &preview).unwrap().is_some());
        ledger.record(&kind, &name, &preview, None).unwrap();
        assert_eq!(ledger.last(&kind, &name, &preview).unwrap(), None);
    }
}
