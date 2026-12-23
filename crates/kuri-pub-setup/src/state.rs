//! What setup keeps on disk: what it knows of the household, which services
//! have yet to forget whom, where the gateway stands, and what is owed of
//! services beside.
//!
//! It is one file, `household.json`, written whole each time, so none of it
//! disagrees with the rest. A new one is written beside the old, brought to
//! the disk, and only then takes the old one's name; that the name was taken
//! is brought to the disk as well. A crash at any point leaves the old file or
//! the new one, and [`Store::write`] returns only once it is the new one.
//!
//! All of it follows from the household's log, the gateway and what services
//! answer again when they are asked again, so a file that is lost costs time
//! and nothing else: setup reads the log from its start. Only a library that
//! was being made then has to be asked for again. Keeping the file is what
//! lets setup say after a restart that a change is done, without asking
//! everyone again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::apart::Apart;
use crate::catalog::Catalog;
use crate::files;
use crate::folders;
use crate::forgets::{Forget, Forgets, OutOfOrder};
use crate::gateway::{AtGateway, Control, ControlError};
use crate::grants::{self, Services};
use crate::household::{Change, Home, Unfit};

/// The file's name.
pub const FILE: &str = "household.json";
/// The next file's name, until it takes the other's.
pub const NEXT: &str = "household.json.next";
/// What an unreadable file is renamed to ([`Store::set_aside`]).
pub const ASIDE: &str = "household.json.unreadable";

/// How the file is laid out. Raised when it changes; setup reads no other.
const FORMAT: u32 = 5;

/// What setup knows, and what it still owes: all taken in up to one change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    /// The household after that change.
    pub home: Home,
    /// Which services have yet to forget whom.
    pub forgets: Forgets,
    /// How far the gateway has been brought.
    pub gateway: AtGateway,
    /// What is owed of the services that run where the files are.
    pub files: files::Account,
    /// What the drive is to be told of the library's folders.
    pub folders: folders::Account,
}

/// Why a change of the log could not be taken in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotTaken {
    /// It is not the next one.
    OutOfOrder(OutOfOrder),
    /// It does not follow from the household as it is.
    Unfit(u64, Unfit),
}

impl std::fmt::Display for NotTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotTaken::OutOfOrder(e) => e.fmt(f),
            NotTaken::Unfit(number, e) => write!(f, "change {number}: {e}"),
        }
    }
}

impl std::error::Error for NotTaken {}

impl Kept {
    /// The last change taken in; `0` before the first.
    pub fn number(&self) -> u64 {
        self.forgets.through()
    }

    /// Takes in `change`, the one with `number`. One that cannot be is
    /// refused, and none of it kept.
    pub fn take(&mut self, number: u64, change: &Change) -> Result<(), NotTaken> {
        let mut next = self.clone();
        next.home
            .take(change)
            .map_err(|e| NotTaken::Unfit(number, e))?;
        next.forgets
            .take(number, &next.home.holders(), &next.home.services)
            .map_err(NotTaken::OutOfOrder)?;
        next.gateway.take(&next.home);
        next.folders.take(number, change, &next.home);
        *self = next;
        Ok(())
    }

    /// What services are to be asked to forget now.
    pub fn due(&self) -> Vec<Forget> {
        self.forgets.due(self.gateway.number())
    }

    /// A service has answered `forget`. Whether that was still owed. Someone
    /// given the service back meanwhile was kept from it until now, as they
    /// were from what was asked with it, so the gateway is to be told again
    /// what their devices may use.
    pub fn answered(&mut self, forget: &Forget) -> bool {
        if !self.forgets.answered(forget) {
            return false;
        }
        let service = forget.service.as_str();
        let kept_from =
            |other: &str| other == service || Catalog::asked_with(other) == Some(service);
        let mut runs = self.home.services.iter().filter(|other| kept_from(other));
        let holder = self.home.holder(&forget.person, &self.forgets);
        if holder.is_some_and(|holder| runs.any(|other| holder.has(other))) {
            self.gateway.say_again(forget.number);
        }
        true
    }

    /// By device, the apps it may use of `services`. One that may not ask
    /// which is not there.
    pub fn apps(&self, services: &Services) -> BTreeMap<String, BTreeSet<String>> {
        let devices = self.home.devices.iter().filter_map(|(key, device)| {
            let holder = self.home.holder(&device.person, &self.forgets);
            let apps = grants::apps(device.role, holder.as_ref(), services)?;
            Some((key.clone(), apps))
        });
        devices.collect()
    }

    /// Whether the gateway stands where this says the household is.
    pub fn stands(&self) -> bool {
        self.gateway.stands_at(self.number())
    }

    /// The last change that may be shown to the owner as done, as may all
    /// before it; `0` for none.
    pub fn done(&self) -> u64 {
        let forgotten = self.forgets.done(self.gateway.number());
        let done = forgotten.min(self.gateway.settled());
        let owed = [self.files.first(), self.folders.first()];
        let first = owed.into_iter().flatten().min();
        first.map_or(done, |first| done.min(first.saturating_sub(1)))
    }

    /// Brings the gateway to the household as it is here, and says which of
    /// its devices the gateway does not hold; or only takes from everyone what
    /// it does not let them have, if kuri-dot may have it otherwise
    /// ([`AtGateway::bring`]).
    pub async fn bring(
        &mut self,
        gateway: &impl Control,
        services: &Services,
        apart: Option<&Apart>,
    ) -> Result<BTreeSet<String>, ControlError> {
        let number = self.number();
        self.gateway
            .bring(gateway, number, &self.home, services, &self.forgets, apart)
            .await
    }
}

/// What keeping a file asks of a disk. A test stops it between any two
/// steps, and loses what was not brought to the disk.
pub trait Disk {
    /// The file `name`, if there is one.
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>>;
    /// Makes the file `name` of `bytes`, in place of any there was. They may
    /// still be lost.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Brings what was written to `name` to the disk.
    fn sync(&self, name: &str) -> io::Result<()>;
    /// Gives the file `from` the name `to`, in place of any file that had
    /// it. That may still be lost.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// Brings the renames to the disk.
    fn sync_names(&self) -> io::Result<()>;
}

/// A directory of this machine, which only setup reads and writes.
#[derive(Clone, Debug)]
pub struct Directory {
    path: PathBuf,
    /// The lock that says a setup has it, held until the last clone is
    /// gone: a write that was begun ends on a thread of its own, after the
    /// setup that began it, and no other setup is to be there yet.
    _lock: Option<Arc<File>>,
}

/// The file that is locked while a setup runs.
const LOCK: &str = "lock";

impl Directory {
    /// The directory at `path`, which is there and in no other setup's use.
    pub fn at(path: impl Into<PathBuf>) -> Directory {
        Directory {
            path: path.into(),
            _lock: None,
        }
    }

    /// Setup's own directory at `path`, made if it is not there. It holds
    /// setup's keys, so no other user may open it, and one setup at a time
    /// has it.
    pub fn own(path: &Path) -> io::Result<Directory> {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(io::Error::other(format!(
                "other users can open it (mode {:o}), and it holds setup's keys",
                mode & 0o777
            )));
        }
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false).mode(0o600);
        let lock = options.open(path.join(LOCK))?;
        match lock.try_lock() {
            Ok(()) => Ok(Directory {
                path: path.to_owned(),
                _lock: Some(Arc::new(lock)),
            }),
            Err(TryLockError::WouldBlock) => Err(io::Error::other("another setup runs with it")),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}

impl Disk for Directory {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.path.join(name)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut options = OpenOptions::new();
        // Who lives in the home and which devices they have is no one else's
        // to read.
        options.write(true).create(true).truncate(true).mode(0o600);
        options.open(self.path.join(name))?.write_all(bytes)
    }

    fn sync(&self, name: &str) -> io::Result<()> {
        File::open(self.path.join(name))?.sync_all()
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(self.path.join(from), self.path.join(to))
    }

    fn sync_names(&self) -> io::Result<()> {
        File::open(&self.path)?.sync_all()
    }
}

/// Where [`Kept`] is kept.
#[derive(Debug)]
pub struct Store<D> {
    disk: Arc<D>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    format: u32,
    kept: Kept,
}

/// Only the format, whatever else a file of another one holds.
#[derive(Deserialize)]
struct Format {
    format: u32,
}

/// Why the file did not say what setup knows.
#[derive(Debug)]
pub enum ReadError {
    /// The disk failed.
    Disk(io::Error),
    /// There is a file, and it does not read.
    Unreadable(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Disk(e) => write!(f, "{FILE}: {e}"),
            ReadError::Unreadable(why) => write!(f, "{FILE} does not read: {why}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl<D: Disk + Send + Sync + 'static> Store<D> {
    /// What is kept on `disk`.
    pub fn new(disk: D) -> Store<D> {
        Store {
            disk: Arc::new(disk),
        }
    }

    /// What was kept last; nothing before the first time. No crash after
    /// this loses it.
    pub fn read(&self) -> Result<Option<Kept>, ReadError> {
        // A setup that was stopped just after it had given the file its name
        // leaves one that is there, and not on the disk.
        self.disk.sync_names().map_err(ReadError::Disk)?;
        let Some(bytes) = self.disk.read(FILE).map_err(ReadError::Disk)? else {
            return Ok(None);
        };
        let unreadable = |e: serde_json::Error| ReadError::Unreadable(e.to_string());
        let Format { format } = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if format != FORMAT {
            return Err(ReadError::Unreadable(format!(
                "its format is {format}, and this setup knows {FORMAT}"
            )));
        }
        let written: Written = serde_json::from_slice(&bytes).map_err(unreadable)?;
        Ok(Some(written.kept))
    }

    /// Moves a file that does not read out of the way, for whoever wants to
    /// look at it.
    pub fn set_aside(&self) -> io::Result<()> {
        self.disk.rename(FILE, ASIDE)?;
        self.disk.sync_names()
    }

    /// Keeps `kept`. Once this returns, no crash loses it. If it fails, what
    /// was kept before may still be what is read next.
    pub async fn write(&self, kept: &Kept) -> io::Result<()> {
        let bytes = serde_json::to_vec(&Written {
            format: FORMAT,
            kept: kept.clone(),
        })?;
        let disk = self.disk.clone();
        // A disk that is waking up takes seconds, which nothing else that
        // setup does is to wait for.
        tokio::task::spawn_blocking(move || {
            disk.write(NEXT, &bytes)?;
            disk.sync(NEXT)?;
            disk.rename(NEXT, FILE)?;
            disk.sync_names()
        })
        .await
        .map_err(io::Error::other)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The household after two changes: ana, an owner, and bo.
    fn kept() -> Kept {
        let mut kept = Kept::default();
        for (number, (person, owner)) in (1..).zip([("ana", true), ("bo", false)]) {
            let change = Change::AddPerson {
                person: person.into(),
                minor: !owner,
                owner,
            };
            kept.take(number, &change).unwrap();
        }
        kept
    }

    #[tokio::test]
    async fn what_was_kept_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(Directory::at(dir.path()));
        assert!(store.read().unwrap().is_none(), "nothing was kept yet");
        store.write(&Kept::default()).await.unwrap();
        store.write(&kept()).await.unwrap();
        let read = Store::new(Directory::at(dir.path())).read().unwrap();
        assert_eq!(read, Some(kept()));
        let mode = |name| fs::metadata(dir.path().join(name)).unwrap().permissions();
        assert_eq!(mode(FILE).mode() & 0o777, 0o600);
        assert!(!dir.path().join(NEXT).exists());
    }

    /// A file of another version, or one something else wrote, is not
    /// guessed at.
    #[tokio::test]
    async fn a_file_that_does_not_read_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(Directory::at(dir.path()));
        store.write(&kept()).await.unwrap();
        let path = dir.path().join(FILE);
        let whole = fs::read_to_string(&path).unwrap();
        for bad in [
            String::new(),
            whole[..whole.len() - 1].to_owned(),
            whole.replace("\"format\":5", "\"format\":6"),
            whole.replace("\"format\":5", "\"format\":5,\"more\":0"),
        ] {
            fs::write(&path, &bad).unwrap();
            let e = store.read().unwrap_err();
            assert!(matches!(e, ReadError::Unreadable(_)), "{bad}");
            store.set_aside().unwrap();
            assert!(store.read().unwrap().is_none());
            assert_eq!(fs::read_to_string(dir.path().join(ASIDE)).unwrap(), bad);
        }
    }

    #[test]
    fn a_change_that_cannot_be_taken_leaves_everything_as_it_was() {
        let mut kept = kept();
        let grant = Change::Grant {
            person: "bo".into(),
            service: "drive".into(),
        };
        let e = kept.take(3, &grant).unwrap_err();
        assert!(matches!(e, NotTaken::Unfit(3, _)), "{e}");
        let service = Change::AddService {
            service: "drive".into(),
        };
        for number in [2, 4] {
            let e = kept.take(number, &service).unwrap_err();
            assert!(matches!(e, NotTaken::OutOfOrder(_)), "{e}");
        }
        assert_eq!(kept, self::kept());
    }

    #[test]
    fn a_directory_is_one_setups_and_no_other_users() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("state");
        let own = Directory::own(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let writing = own.clone();
        drop(own);
        assert!(Directory::own(&path).is_err(), "while one still writes");
        drop(writing);
        drop(Directory::own(&path).unwrap());
        for mode in [0o750, 0o705] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert!(Directory::own(&path).is_err(), "{mode:o}");
        }
    }
}
