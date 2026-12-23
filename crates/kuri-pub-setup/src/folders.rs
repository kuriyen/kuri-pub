//! The library's folders, which the drive keeps out of its places.
//!
//! Only the library keeps a book from a minor. So no place of the drive may
//! meet a folder of the library's, whoever reads the place, and the drive is
//! where the two are compared. It answers no one until it was told the
//! library's folders once ([`drive::LIBRARY_FOLDERS`]), and only setup tells
//! it: it asks the library which they are ([`library::FOLDERS`]), and tells
//! the drive all of them.
//!
//! **Before anyone is let in.** While the home runs the drive, no device may
//! use it before it was told since it was added ([`Account::holds_back`]). It
//! keeps what it was told, and one that comes back after months would go by
//! that otherwise. Nor may a device use a library that was added since the
//! drive was last told: what is in it may be shared by a place meanwhile. Each
//! change that added one of the two is owed until then.
//!
//! **And again.** Setup tells the drive at each start of its own and of the
//! drive's, and every minute, since either may be started again by hand, and
//! a library may be deleted in Kavita. The drive does nothing about folders it
//! was told already.
//!
//! **A new library** ([`library::ADD_LIBRARY`]) is asked for by an owner. The
//! drive is asked whether a place is in the way ([`drive::MEETS_PLACE`]), then
//! told of the folder. Then what is to be made is kept on disk, and only then
//! is the library asked to make it. Until it has answered, that folder is
//! among what the drive is told: a request that setup gave up waiting for may
//! still arrive.
//!
//! See `docs/setup.md`, "The library" and "The drive".
//!
//! [`drive::LIBRARY_FOLDERS`]: kuri_pub::drive::LIBRARY_FOLDERS
//! [`drive::MEETS_PLACE`]: kuri_pub::drive::MEETS_PLACE
//! [`library::FOLDERS`]: kuri_pub::library::FOLDERS
//! [`library::ADD_LIBRARY`]: kuri_pub::library::ADD_LIBRARY

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use kuri_pub::drive::PlaceMet;
use kuri_pub::library::{AddLibraryArgs, Checked, LibraryFolders};
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};

use crate::catalog::{DRIVE, LIBRARY};
use crate::files::Missed;
use crate::household::{Change, Home};

/// The library and the drive, as setup asks them about folders, and the library
/// how it stands.
pub trait Folders: Send + Sync + 'static {
    /// Whether the library is set up, and what it needs. This changes nothing.
    fn check(&self) -> impl Future<Output = Result<Checked, Missed>> + Send;
    /// The libraries there are.
    fn libraries(&self) -> impl Future<Output = Result<Vec<LibraryFolders>, Missed>> + Send;
    /// Has the library make one of a folder.
    fn add_library(
        &self,
        new: &AddLibraryArgs,
    ) -> impl Future<Output = Result<LibraryFolders, Missed>> + Send;
    /// The places of the drive that `folder` meets.
    fn meets(&self, folder: &str) -> impl Future<Output = Result<Vec<PlaceMet>, Missed>> + Send;
    /// Tells the drive all of the library's folders.
    fn tell(&self, folders: &BTreeSet<String>) -> impl Future<Output = Result<(), Missed>> + Send;
}

/// What setup knows of the library's folders, and what the drive has yet to be
/// told. Kept on disk with the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// The drive and the library, each with the change that added it, if the
    /// drive was not told since. None in a home without the drive.
    untold: BTreeMap<String, u64>,
    /// The library's folders, as it said last since it was added.
    said: Option<BTreeSet<String>>,
    /// The libraries it is asked to make and has not answered for. The drive,
    /// if there is one, was told of their folders before.
    making: Vec<AddLibraryArgs>,
}

impl Account {
    /// Takes in change `number`, after which the household is `home`.
    pub fn take(&mut self, number: u64, change: &Change, home: &Home) {
        match change {
            Change::AddService { service } if [DRIVE, LIBRARY].contains(&service.as_str()) => {
                self.untold.insert(service.clone(), number);
            }
            Change::RemoveService { service } if service == LIBRARY => {
                self.said = None;
                self.making.clear();
            }
            _ => {}
        }
        self.untold
            .retain(|service, _| home.services.contains(DRIVE) && home.services.contains(service));
    }

    /// Whether no device may use `service` yet.
    pub fn holds_back(&self, service: &str) -> bool {
        self.untold.contains_key(service)
    }

    /// The services no device may use yet, each with the change that added it.
    pub fn held_back(&self) -> impl Iterator<Item = (&str, u64)> {
        let untold = self.untold.iter();
        untold.map(|(service, number)| (service.as_str(), *number))
    }

    /// The first change that is not done; every one before it may be.
    pub fn first(&self) -> Option<u64> {
        self.untold.values().copied().min()
    }

    /// Whether there is anything to do in `home`: a drive to tell, or a
    /// library to make.
    pub fn asks(&self, home: &Home) -> bool {
        home.services.contains(DRIVE) || !self.making.is_empty()
    }

    /// The library is about to be asked for `new`. Whether it was not yet.
    pub fn wants(&mut self, new: &AddLibraryArgs) -> bool {
        let first = !self.making.contains(new);
        if first {
            self.making.push(new.clone());
        }
        first
    }

    /// What the library is to be asked for.
    pub fn making(&self) -> &[AddLibraryArgs] {
        &self.making
    }

    /// `new` is `made`, or will not be.
    pub fn over(&mut self, new: &AddLibraryArgs, made: Option<&LibraryFolders>) {
        self.making.retain(|making| making != new);
        if let (Some(said), Some(made)) = (&mut self.said, made) {
            said.extend(made.folders.iter().cloned());
        }
    }

    /// The library's folders are `folders`, and those of what it is to make.
    pub fn heard(&mut self, folders: BTreeSet<String>) {
        self.said = Some(folders);
    }

    /// The drive was told the folders of all that the home runs. The first
    /// change that waited for it, if one did.
    pub fn told(&mut self) -> Option<u64> {
        let first = self.first();
        self.untold.clear();
        first
    }

    /// What the drive is to be told now that the household is `home`.
    pub fn tells(&self, home: &Home) -> Tells {
        Tells {
            drive: home.services.contains(DRIVE),
            library: home.services.contains(LIBRARY),
            said: self.said.clone(),
            making: self.making.clone(),
        }
    }
}

/// What the drive is to be told, by what is known before the library is asked.
#[derive(Clone, Debug)]
pub struct Tells {
    /// Whether the home runs each.
    drive: bool,
    library: bool,
    said: Option<BTreeSet<String>>,
    making: Vec<AddLibraryArgs>,
}

/// What came of telling the drive.
#[derive(Debug, Default)]
pub struct Told {
    /// The library's folders, if it said.
    pub said: Option<BTreeSet<String>>,
    /// Whether the drive was told all of them; if not, why, for people.
    /// Nothing in a home without the drive.
    pub told: Option<Result<(), String>>,
    /// Whether the library may be asked for the one an owner has just asked
    /// for, if one has.
    pub room: Option<Result<(), Fault>>,
}

impl Tells {
    /// Tells the drive the library's folders. Then it is to keep out that of
    /// `new` as well, which an owner has just asked for.
    pub async fn tell(self, services: &impl Folders, new: Option<&AddLibraryArgs>) -> Told {
        let mut told = Told::default();
        let folders = match self.drive {
            true => Some(self.all(services, &mut told.said).await),
            false => None,
        };
        if let Some(new) = new {
            told.room = Some(match &folders {
                Some(Ok(folders)) => make_room(services, folders, &new.folder).await,
                Some(Err(why)) => {
                    let why = format!("{why}; this changed nothing");
                    Err(Fault::new(Code::NotReady, why))
                }
                None => Ok(()),
            });
        }
        told.told = folders.map(|folders| folders.map(drop));
        told
    }

    /// Tells the drive the folders of the libraries there are, and of those
    /// that may be made yet; which those are.
    async fn all(
        &self,
        services: &impl Folders,
        says: &mut Option<BTreeSet<String>>,
    ) -> Result<BTreeSet<String>, String> {
        let mut folders = match self.library {
            true => match (services.libraries().await, &self.said) {
                (Ok(libraries), _) => {
                    let folders = libraries.into_iter().flat_map(|l| l.folders);
                    says.insert(folders.collect()).clone()
                }
                // Only setup has it make one, so it has those it had.
                (Err(_), Some(said)) => said.clone(),
                // It answers no reader until it is set up, and has none.
                (Err(Missed::Refused(fault)), None) if fault.code == Code::NotReady => {
                    BTreeSet::new()
                }
                (Err(missed), None) => return Err(format!("the library: {missed}")),
            },
            false => BTreeSet::new(),
        };
        folders.extend(self.making.iter().map(|making| making.folder.clone()));
        let told = services.tell(&folders).await;
        told.map_err(|missed| format!("the drive: {missed}"))?;
        Ok(folders)
    }
}

/// What came of a library that was asked for. If the library has not answered,
/// that is [`Code::Unanswered`], and it is to be asked again.
pub type Made = (AddLibraryArgs, Result<LibraryFolders, Fault>);

/// Has the library make each of `making`, whose folders the drive keeps out.
pub async fn make(services: &impl Folders, making: Vec<AddLibraryArgs>) -> Vec<Made> {
    let mut all = Vec::new();
    for new in making {
        let made = services.add_library(&new).await;
        let made = made.map_err(|missed| match missed {
            Missed::Unanswered(_) => Fault::new(
                Code::Unanswered,
                format!("the library: {missed}; it is asked again until it answers"),
            ),
            refused => said_by("the library", refused),
        });
        all.push((new, made));
    }
    all
}

/// Has the drive keep `folder` out from now on, beside `folders`, unless a
/// place is in the way.
async fn make_room(
    services: &impl Folders,
    folders: &BTreeSet<String>,
    folder: &str,
) -> Result<(), Fault> {
    let refused = |missed| said_by("the drive", missed);
    let met = services.meets(folder).await.map_err(refused)?;
    if !met.is_empty() {
        let names: Vec<String> = met
            .iter()
            .map(|place| format!("{:?}", place.name))
            .collect();
        return Err(Fault::new(
            Code::NotApart,
            format!(
                "{folder} is, holds or is inside a folder the drive shares, as {}: it can be the \
                 library's once that is no longer shared",
                names.join(" and ")
            ),
        ));
    }
    let mut folders = folders.clone();
    folders.insert(folder.to_owned());
    services.tell(&folders).await.map_err(refused)
}

/// What an owner is told of `missed`, by which nothing was changed. What the
/// service refused with is passed on.
fn said_by(service: &str, missed: Missed) -> Fault {
    match missed {
        Missed::Refused(fault) if !matches!(fault.code, Code::Unknown(_)) => fault,
        missed => Fault::new(
            Code::NotReady,
            format!("{service}: {missed}; this changed nothing"),
        ),
    }
}
