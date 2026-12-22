//! One place's folder on disk, and everything the drive does in it
//! (docs/drive.md, "Paths" and "The contract").
//!
//! Every path is walked from the place's directory handle one name at a
//! time, each opened with `O_NOFOLLOW`, so no symbolic link is followed and
//! nothing outside the folder is reached however the folder changes while
//! it is walked. A link is listed as what it is, and nothing else: it is
//! not opened, entered, moved or removed.
//!
//! Nothing is replaced unseen. A change names the tag of what it changes,
//! made of the size, the modification and change times to the nanosecond,
//! the device and the inode, and is a [`Error::Conflict`] if that differs
//! now: the file was changed since, by the drive or by anything else that
//! writes the folder (a PC over the network share). A new name never takes
//! the place of anything (`RENAME_NOREPLACE`).
//!
//! The drive makes one change in a place at a time, and looks at nothing in
//! the middle of one, so two devices that change one file meet as if one
//! came after the other. Nothing holds back what else writes the folder, so
//! each change also loses nothing written at any moment of it.
//!
//! The folder [`OWN_FOLDER`] at the top of the place is the drive's own:
//! files on their way in, in `tmp`, and what was removed, in `trash`. It is
//! never listed and no path reaches it.
//!
//! The calls here block: the server runs them off its async threads.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use kuri_pub::drive::{Entry, EntryPage, OWN_FOLDER, TrashPage, Trashed};
use kuri_pub::names::check_segment;
use rustix::fs::{AtFlags, Dir, DirEntry, FileType, Gid, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

/// The most a page of the trash holds: the path of each may be as long as a
/// path can be, and all of them go in one answer, of a megabyte at most.
const TRASH_PAGE: u32 = 500;

/// Why something was not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No such path, or a name on the way is not a folder, or is a link.
    NotFound,
    /// A name breaks the rule for a new name, or the path is not one a
    /// request may give.
    BadName(String),
    /// What the path holds changed since the tag was taken, or a new name
    /// is taken.
    Conflict(String),
    /// A `put` sent other than the bytes it said it would.
    SizeMismatch,
    /// The disk failed or is full, or the place spans file systems.
    Storage(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("no such file or folder"),
            Error::BadName(why) => f.write_str(why),
            Error::Conflict(why) => f.write_str(why),
            Error::SizeMismatch => f.write_str("the bytes sent are not as many as said"),
            Error::Storage(why) => write!(f, "the disk: {why}"),
        }
    }
}

impl std::error::Error for Error {}

fn storage(e: impl std::fmt::Display) -> Error {
    Error::Storage(e.to_string())
}

/// An error from the disk, as the drive reports it.
fn from_errno(e: Errno) -> Error {
    match e {
        // A link opened with O_NOFOLLOW is ELOOP; a file where a folder was
        // asked for, ENOTDIR.
        Errno::NOENT | Errno::NOTDIR | Errno::LOOP => Error::NotFound,
        Errno::EXIST | Errno::NOTEMPTY => taken(),
        Errno::XDEV => Error::Storage("the place spans more than one file system".into()),
        Errno::INVAL => Error::BadName("a folder cannot go inside itself".into()),
        Errno::NAMETOOLONG => Error::BadName("a name is longer than the disk can hold".into()),
        e => Error::Storage(e.to_string()),
    }
}

fn taken() -> Error {
    Error::Conflict("the name is taken".into())
}

fn changed() -> Error {
    Error::Conflict("it changed since it was last seen".into())
}

/// A place's folder.
#[derive(Debug)]
pub struct Place {
    root: OwnedFd,
    /// Whether names are changed by linking, the kernel or the file system
    /// having no `RENAME_NOREPLACE` ([`Place::check_renames`]).
    linking: bool,
    turn: Turn,
    hook: Hook,
}

/// Whose turn it is in a place: one change's, or that of any number of
/// looks. It is given back before the disk is waited for, which on a busy
/// one can take seconds.
#[derive(Debug, Clone, Default)]
struct Turn(Arc<RwLock<()>>);

impl Turn {
    fn look(&self) -> RwLockReadGuard<'_, ()> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self) -> RwLockWriteGuard<'_, ()> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether a name a request gives may be looked for on disk: any name a
/// folder can hold, so that a name a PC made, which breaks the segment
/// rule, can still be found as it was listed.
fn findable(name: &str) -> Result<(), Error> {
    if name.is_empty() || name == "." || name == ".." || name.contains('\0') {
        return Err(Error::BadName(format!("{name:?} is not a name")));
    }
    Ok(())
}

/// Whether a name may be made new: the depot's segment rule.
fn makeable(name: &str) -> Result<(), Error> {
    check_segment(name).map_err(|why| Error::BadName(format!("{name:?} {why}")))
}

/// The names of a path in a place, each one findable, the first not the
/// drive's own folder. The empty path is the top of the place: no names.
fn names(path: &str) -> Result<Vec<&str>, Error> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    if path.len() > kuri_pub::names::MAX_PATH {
        return Err(Error::BadName("the path is too long".into()));
    }
    let names: Vec<&str> = path.split('/').collect();
    // Whatever its case: a folder that ignores case, or a PC over the share,
    // reads `.Kuri-Drive` as the drive's own.
    if is_own(names[0].as_bytes()) {
        return Err(Error::BadName(format!("{OWN_FOLDER} is the drive's own")));
    }
    for name in &names {
        findable(name)?;
    }
    Ok(names)
}

/// A path's folder and last name; the top of a place has none.
fn split(path: &str) -> Result<(Vec<&str>, &str), Error> {
    let mut names = names(path)?;
    let last = names
        .pop()
        .ok_or_else(|| Error::BadName("the top of a place is not a file".into()))?;
    Ok((names, last))
}

/// Makes the folder `name` in `dir` if it is not there, and opens it.
fn make_dir(dir: impl AsFd, name: &str) -> Result<OwnedFd, Error> {
    match rustix::fs::mkdirat(&dir, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(e) => return Err(from_errno(e)),
    }
    open_dir(dir, name)
}

/// Refuses a new name that differs only in case from one `dir` holds: a PC
/// reading the folder over the share could open only one of the two.
/// Lowercasing is Unicode's, as for a manifest's paths
/// ([`kuri_pub::names::check_paths_together`]).
/// `except` is a name that is not counted: what a rename within one folder
/// renames, which may change only its case.
fn case_free(dir: impl AsFd, name: &str, except: Option<&str>) -> Result<(), Error> {
    let folded = name.to_lowercase();
    for item in Dir::read_from(dir).map_err(from_errno)? {
        let item = item.map_err(from_errno)?;
        if let Ok(other) = item.file_name().to_str()
            && other != name
            && Some(other) != except
            && other.to_lowercase() == folded
        {
            return Err(Error::Conflict(format!(
                "{name:?} differs from {other:?}, which is here, only in case"
            )));
        }
    }
    Ok(())
}

/// Renames `from` in `from_dir` to `to` in `to_dir`, never replacing what
/// is there: a conflict if the name is taken.
///
/// By `renameat2`'s `RENAME_NOREPLACE`, or, if `linking` (Linux before
/// 3.15), a file by linking it under its new name, which fails if the name
/// is taken, and unlinking its old one: a crash between the two leaves it
/// under both, never under neither. What is saved under the old name in
/// between is lost, so `from_dir` is then a folder of the drive's own; a file
/// of the place's goes by [`Place::move_by_linking`]. A folder, which cannot
/// be linked, is renamed once its new name is seen to be free; one made there
/// in the instant between is replaced only if it is empty, since a rename
/// refuses to replace a folder that is not, so nothing is lost.
fn rename_noreplace(
    from_dir: &OwnedFd,
    from: &str,
    to_dir: &OwnedFd,
    to: &str,
    linking: bool,
) -> Result<(), Error> {
    if !linking {
        return rustix::fs::renameat_with(from_dir, from, to_dir, to, RenameFlags::NOREPLACE)
            .map_err(from_errno);
    }
    if !is_dir(&stat_at(from_dir, from)?) {
        rustix::fs::linkat(from_dir, from, to_dir, to, AtFlags::empty()).map_err(from_errno)?;
        return rustix::fs::unlinkat(from_dir, from, AtFlags::empty()).map_err(from_errno);
    }
    match stat_at(to_dir, to) {
        Err(Error::NotFound) => {}
        Ok(_) => return Err(taken()),
        Err(e) => return Err(e),
    }
    match rustix::fs::renameat(from_dir, from, to_dir, to) {
        // A file has taken the name since.
        Err(Errno::NOTDIR) => Err(taken()),
        done => done.map_err(from_errno),
    }
}

/// A slot in the trash for one removal: a folder of its own, with the path
/// it comes from written in it. It is made, and on the disk, before anything
/// is moved, so that the last look at what is moved comes just before the
/// move, and no one's turn waits for the disk. It is cleared again if it is
/// dropped with nothing in it.
#[derive(Debug)]
struct Slot<'t> {
    trash: &'t OwnedFd,
    id: String,
    fd: OwnedFd,
    filled: bool,
}

impl<'t> Slot<'t> {
    fn new(trash: &'t OwnedFd, path: &str) -> Result<Slot<'t>, Error> {
        // Newest last in bytewise order: the time first, fixed width.
        let id = format!("{:020}-{}", removal_time(), random_hex()?);
        rustix::fs::mkdirat(trash, id.as_str(), Mode::from_raw_mode(0o700)).map_err(from_errno)?;
        let fd = open_dir(trash, id.as_str())?;
        let slot = Slot {
            trash,
            id,
            fd,
            filled: false,
        };
        let record = rustix::fs::openat(
            &slot.fd,
            "path",
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(from_errno)?;
        let mut record = File::from(record);
        record.write_all(path.as_bytes()).map_err(storage)?;
        record.sync_all().map_err(storage)?;
        Ok(slot)
    }

    /// The slot `id`, which holds something.
    fn open(trash: &'t OwnedFd, id: &str) -> Result<Slot<'t>, Error> {
        Ok(Slot {
            trash,
            id: id.to_owned(),
            fd: open_dir(trash, id)?,
            filled: true,
        })
    }

    /// Moves what `parent` has as `last` now into the slot, and says what it
    /// is. The slot is the drive's own and new, so nothing is there for the
    /// rename to replace.
    fn take(&mut self, parent: &OwnedFd, last: &str, hook: &Hook) -> Result<Stat, Error> {
        rustix::fs::renameat(parent, last, &self.fd, "item").map_err(from_errno)?;
        self.filled = true;
        hook.run(Moment::Taken);
        stat_at(&self.fd, "item")
    }

    /// Takes `last` in `parent` out of the place, if `check` passes on it
    /// just before the move and what was taken is still what was checked once
    /// it is out of the way. Otherwise it goes back, or stays in the trash if
    /// something new has taken its name meanwhile, and is refused: whatever is
    /// written in the instant between the look and the move is never lost.
    fn take_out(
        &mut self,
        parent: &OwnedFd,
        last: &str,
        linking: bool,
        hook: &Hook,
        check: impl FnOnce(&Stat) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let seen = stat_at(parent, last)?;
        check(&seen)?;
        hook.run(Moment::Looked);
        if same_content(&seen, &self.take(parent, last, hook)?) {
            return Ok(());
        }
        let _ = self.give_back(parent, last, linking);
        let _ = self.sync(parent);
        Err(changed())
    }

    /// Puts what it holds in `parent` as `last`, if that is free. Otherwise
    /// it stays in the trash.
    fn give_back(&mut self, parent: &OwnedFd, last: &str, linking: bool) -> Result<(), Error> {
        rename_noreplace(&self.fd, "item", parent, last, linking)?;
        self.filled = false;
        Ok(())
    }

    /// Waits until the disk has the slot and `parent` as they are now.
    fn sync(&self, parent: &OwnedFd) -> Result<(), Error> {
        [&self.fd, self.trash, parent]
            .into_iter()
            .try_for_each(|fd| rustix::fs::fsync(fd).map_err(from_errno))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if !self.filled {
            let _ = rustix::fs::unlinkat(&self.fd, "path", AtFlags::empty());
            let _ = rustix::fs::unlinkat(self.trash, self.id.as_str(), AtFlags::REMOVEDIR);
        }
    }
}

/// A moment in a change at which a test writes to the folder, as a PC over
/// the share might.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// Between the last look a change stands on and the change.
    Looked,
    /// Between a file's link under its new name and the end of its old one.
    Linked,
    /// Once what had a name is out of the way, in the trash, and nothing has
    /// that name.
    Taken,
    /// Between a folder's names being read and each being looked at.
    Listed,
}

/// What a test runs at each [`Moment`]: nothing, but in a test.
#[derive(Clone, Default)]
struct Hook(Option<Arc<dyn Fn(Moment) + Send + Sync>>);

impl Hook {
    fn run(&self, moment: Moment) {
        if let Some(f) = &self.0 {
            f(moment);
        }
    }
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Hook(…)"
        } else {
            "Hook(none)"
        })
    }
}

/// The folder at `names`, walked from `root` one name at a time.
fn walk_from(root: &OwnedFd, names: &[&str]) -> Result<OwnedFd, Error> {
    let mut dir = rustix::io::dup(root).map_err(from_errno)?;
    for name in names {
        dir = open_dir(&dir, *name)?;
    }
    Ok(dir)
}

/// The folder at `names`, walked from `root`, for a change to be made in
/// it: one on the same file system as `root`, since nothing is renamed from
/// one to another.
fn walk_to_change(root: &OwnedFd, names: &[&str]) -> Result<OwnedFd, Error> {
    let dir = walk_from(root, names)?;
    if identity(&dir)?.0 != identity(root)?.0 {
        return Err(Error::Storage(
            "this folder is on another file system than its place, so it is only read here".into(),
        ));
    }
    Ok(dir)
}

/// The folder `dir` below `root`, a folder places are made in, walked one
/// name at a time and following no link. The drive's own folder in a place is
/// not there, nor is anything in it, though the place was removed since.
pub(crate) fn below(root: &OwnedFd, dir: &str) -> Result<OwnedFd, Error> {
    let names = names(dir)?;
    if names.iter().any(|name| is_own(name.as_bytes())) {
        return Err(Error::NotFound);
    }
    walk_from(root, &names)
}

/// Whether `name` is that of the drive's own folder in a place, in any case.
fn is_own(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(OWN_FOLDER.as_bytes())
}

/// Whether the open folder `fd` was removed from the disk.
pub(crate) fn is_gone(fd: &OwnedFd) -> bool {
    rustix::fs::fstat(fd).is_ok_and(|st| st.st_nlink == 0)
}

/// One page of the folders in a folder.
pub(crate) struct Folders {
    /// Each by its name as listed, and what it is; nothing is said of one
    /// whose name is not UTF-8.
    pub(crate) items: Vec<(String, Option<Stat>)>,
    /// The name to go on after, if there may be more.
    pub(crate) next: Option<String>,
}

/// One page of the folders in `dir`, in bytewise order of their names, those
/// after `after`. Files are left out, and links, and the drive's own folder.
pub(crate) fn folders_in(dir: &OwnedFd, after: Option<&str>, limit: u32) -> Result<Folders, Error> {
    let skip = |item: &DirEntry| {
        let is_folder = match item.file_type() {
            FileType::Directory => true,
            // Some file systems do not say here.
            FileType::Unknown => stat_at(dir, item.file_name()).is_ok_and(|st| is_dir(&st)),
            _ => false,
        };
        !is_folder || is_own(item.file_name().to_bytes())
    };
    let (first, more) = first_names(dir, after, limit.max(1) as usize, skip)?;
    let last = first.keys().next_back().cloned();
    let mut items = Vec::new();
    for (shown, raws) in first {
        for raw in raws {
            match raw.to_str() {
                Err(_) => items.push((shown.clone(), None)),
                // Gone, or something else by now: no folder.
                Ok(_) => match stat_at(dir, raw.as_c_str()) {
                    Ok(st) if is_dir(&st) => items.push((shown.clone(), Some(st))),
                    _ => {}
                },
            }
        }
    }
    Ok(Folders {
        items,
        next: if more { last } else { None },
    })
}

/// Which folder or file an open handle is: its device and inode.
fn identity(fd: &OwnedFd) -> Result<(u64, u64), Error> {
    Ok(id_of(&rustix::fs::fstat(fd).map_err(from_errno)?))
}

/// Which folder or file `st` is of: its device and inode.
pub(crate) fn id_of(st: &Stat) -> (u64, u64) {
    (widen(st.st_dev), widen(st.st_ino))
}

/// The names a folder holds, but `.` and `..`.
fn names_in(dir: &OwnedFd) -> Result<Vec<CString>, Error> {
    let mut names = Vec::new();
    for item in Dir::read_from(dir).map_err(from_errno)? {
        let item = item.map_err(from_errno)?;
        let name = item.file_name();
        if !is_dots(name) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn is_dots(name: &CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

/// The first `limit` names of `dir` after `after`, by how they are listed,
/// but those `skip` says, and whether there are more. Names listed alike
/// (not UTF-8, so listed lossily) stay together, though they be more than
/// `limit`. However many the folder holds, no more are kept in memory.
fn first_names(
    dir: &OwnedFd,
    after: Option<&str>,
    limit: usize,
    skip: impl Fn(&DirEntry) -> bool,
) -> Result<(BTreeMap<String, Vec<CString>>, bool), Error> {
    let mut first: BTreeMap<String, Vec<CString>> = BTreeMap::new();
    let (mut count, mut more) = (0, false);
    for item in Dir::read_from(dir).map_err(from_errno)? {
        let item = item.map_err(from_errno)?;
        let raw = item.file_name();
        let shown = String::from_utf8_lossy(raw.to_bytes());
        if is_dots(raw) || after.is_some_and(|after| *shown <= *after) || skip(&item) {
            continue;
        }
        let raws = first.entry(shown.into_owned()).or_default();
        raws.push(raw.to_owned());
        count += 1;
        // The last are over, if there are enough without them.
        while let Some(last) = first.last_entry()
            && count - last.get().len() >= limit
        {
            count -= last.remove().len();
            more = true;
        }
    }
    Ok((first, more))
}

/// Opens the folder `name` in `dir`, following no link.
fn open_dir<P: rustix::path::Arg>(dir: impl AsFd, name: P) -> Result<OwnedFd, Error> {
    rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(from_errno)
}

/// What `name` in `dir` is, not following it if it is a link.
fn stat_at<P: rustix::path::Arg>(dir: impl AsFd, name: P) -> Result<Stat, Error> {
    rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(from_errno)
}

/// The tag of what a stat describes: its size, its modification time and
/// its change time to the nanosecond, its device and its inode. The change
/// time is the kernel's own, which no writer can set back as it can the
/// modification time (`cp -p`, `rsync -a`, a PC's client over the share),
/// so a write in place keeps no tag it had.
fn tag(st: &Stat) -> String {
    format!(
        "{:x}.{:x}.{:x}.{:x}.{:x}.{:x}.{:x}",
        st.st_size,
        st.st_mtime,
        st.st_mtime_nsec,
        st.st_ctime,
        st.st_ctime_nsec,
        st.st_dev,
        st.st_ino
    )
}

/// The tag of an open file, as it is now.
pub fn tag_of(file: &File) -> Result<String, Error> {
    Ok(tag(&rustix::fs::fstat(file).map_err(from_errno)?))
}

/// Whether `a` and `b` are the same content, by what a rename keeps: a
/// rename gives a file a new change time, and nothing else.
fn same_content(a: &Stat, b: &Stat) -> bool {
    (a.st_dev, a.st_ino, a.st_size, a.st_mtime, a.st_mtime_nsec)
        == (b.st_dev, b.st_ino, b.st_size, b.st_mtime, b.st_mtime_nsec)
}

fn millis(st: &Stat) -> u64 {
    let secs = u64::try_from(st.st_mtime).unwrap_or(0);
    // A `u32` on some targets (armv7), a `u64` on others.
    let nanos = widen(st.st_mtime_nsec);
    secs.saturating_mul(1000).saturating_add(nanos / 1_000_000)
}

fn widen(n: impl Into<u64>) -> u64 {
    n.into()
}

fn is_dir(st: &Stat) -> bool {
    FileType::from_raw_mode(st.st_mode) == FileType::Directory
}

/// Refuses a file of `size` bytes if the file system of `dir` has not the
/// room now. It is not kept free for it: the disk may still fill up before
/// all of it has come.
fn room_for(dir: &OwnedFd, size: u64) -> Result<(), Error> {
    let disk = rustix::fs::fstatvfs(dir).map_err(from_errno)?;
    let free = disk.f_bavail.saturating_mul(disk.f_frsize);
    // No blocks at all: a file system that does not say.
    if disk.f_blocks != 0 && size > free {
        return Err(Error::Storage(format!(
            "no room for {size} bytes, only for {free}"
        )));
    }
    Ok(())
}

/// Gives `made`, a file or folder the drive has just made for itself alone,
/// the permissions `mode` and the group `group`, those of the folder it is
/// in or of the file it replaces: so who else may read and change it, over
/// the home's share, is decided once, there, and not by the drive's umask.
/// One that shows other permissions than it was made with has them from an
/// access list (ACL) of the folder's, which is left to decide.
fn permit(made: impl AsFd, mode: u32, group: Option<u32>) -> Result<(), Error> {
    let st = rustix::fs::fstat(&made).map_err(from_errno)?;
    let own = if is_dir(&st) { 0o700 } else { 0o600 };
    if st.st_mode & 0o777 != own {
        return Ok(());
    }
    if let Some(group) = group
        && group != st.st_gid
    {
        // Only to a group the drive's user is in; otherwise it keeps its own.
        let _ = rustix::fs::fchown(&made, None, Some(Gid::from_raw(group)));
    }
    // The drive's user can always read and change what it made.
    rustix::fs::fchmod(&made, Mode::from_raw_mode(mode | own)).map_err(from_errno)
}

/// The permissions a new file or folder takes from `parent`, the folder it
/// goes into, and the group, if `parent` hands on its own (setgid).
fn permissions_in(parent: &OwnedFd, dir: bool) -> Result<(u32, Option<u32>), Error> {
    let st = rustix::fs::fstat(parent).map_err(from_errno)?;
    let mode = st.st_mode & if dir { 0o2777 } else { 0o666 };
    Ok((mode, (st.st_mode & 0o2000 != 0).then_some(st.st_gid)))
}

/// An entry named `name` that `st` describes.
fn entry(name: &str, st: &Stat) -> Entry {
    let dir = is_dir(st);
    Entry {
        name: name.to_owned(),
        dir,
        size: if dir {
            0
        } else {
            u64::try_from(st.st_size).unwrap_or(0)
        },
        modified: millis(st),
        tag: tag(st),
        link: FileType::from_raw_mode(st.st_mode) == FileType::Symlink,
        bad: check_segment(name).is_err(),
    }
}

/// Refuses `st` unless it has `expected` as its tag.
fn same(st: &Stat, expected: &str) -> Result<(), Error> {
    if tag(st) == expected {
        Ok(())
    } else {
        Err(changed())
    }
}

/// Refuses a link: never moved or removed through the drive.
fn not_a_link(st: &Stat) -> Result<(), Error> {
    if FileType::from_raw_mode(st.st_mode) == FileType::Symlink {
        Err(Error::BadName(
            "a symbolic link is not changed through the drive".into(),
        ))
    } else {
        Ok(())
    }
}

/// The time of a removal, in nanoseconds since the Unix epoch, and later
/// than any this process gave before: two removals in one tick of the
/// clock are still told apart, in order.
fn removal_time() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last + 1);
        match LAST.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(seen) => last = seen,
        }
    }
}

pub(crate) fn random_hex() -> Result<String, Error> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(storage)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Place {
    /// The place whose folder `root` is, opened to read.
    pub fn of(root: OwnedFd) -> Place {
        Place {
            root,
            linking: false,
            turn: Turn::default(),
            hook: Hook::default(),
        }
    }

    /// The same place, running `hook` at each [`Moment`].
    #[cfg(test)]
    fn hooked(self, hook: impl Fn(Moment) + Send + Sync + 'static) -> Place {
        Place {
            hook: Hook(Some(Arc::new(hook))),
            ..self
        }
    }

    /// The same place, changing names by linking as if the kernel had no
    /// `RENAME_NOREPLACE`, on one that has it.
    #[cfg(test)]
    fn linking(self) -> Place {
        Place {
            linking: true,
            ..self
        }
    }

    /// The place whose folder is `name` in `parent`, a person's own: if
    /// `make`, made when it is not there.
    pub fn own_of(parent: &OwnedFd, name: &str, make: bool) -> Result<Place, Error> {
        makeable(name)?;
        if make {
            match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o750)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(e) => return Err(from_errno(e)),
            }
        }
        open_dir(parent, name).map(Place::of)
    }

    /// Makes the place ready to be changed: finds how its file system
    /// changes a name ([`Place::check_renames`]), and clears what an earlier
    /// run left half done. Called once, before any request.
    pub fn ready(mut self) -> Result<Place, Error> {
        self.check_renames()?;
        self.clear_unfinished()?;
        Ok(self)
    }

    /// Clears what an earlier run left half done: files on their way in,
    /// and removals cut short before their item was in the trash. Nothing
    /// is on its way in yet.
    fn clear_unfinished(&self) -> Result<(), Error> {
        let tmp = self.own("tmp")?;
        for name in names_in(&tmp)? {
            let _ = rustix::fs::unlinkat(&tmp, name.as_c_str(), AtFlags::empty());
        }
        let trash = self.own("trash")?;
        for id in names_in(&trash)? {
            let Ok(slot) = open_dir(&trash, id.as_c_str()) else {
                continue;
            };
            if matches!(stat_at(&slot, "item"), Err(Error::NotFound)) {
                let _ = rustix::fs::unlinkat(&slot, "path", AtFlags::empty());
                let _ = rustix::fs::unlinkat(&trash, id.as_c_str(), AtFlags::REMOVEDIR);
            }
        }
        Ok(())
    }

    /// Finds how the place's file system changes a name without replacing
    /// what is there: by `RENAME_NOREPLACE`, or else by linking, and
    /// refuses one that does neither (a FAT disk, an SMB mount), on which
    /// no change could be made safely.
    fn check_renames(&mut self) -> Result<(), Error> {
        let tmp = self.own("tmp")?;
        let (a, b) = (random_hex()?, random_hex()?);
        let made = || {
            rustix::fs::openat(
                &tmp,
                a.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map(drop)
            .map_err(from_errno)
        };
        let clean = || {
            let _ = rustix::fs::unlinkat(&tmp, a.as_str(), AtFlags::empty());
            let _ = rustix::fs::unlinkat(&tmp, b.as_str(), AtFlags::empty());
        };
        made()?;
        let renamed =
            rustix::fs::renameat_with(&tmp, a.as_str(), &tmp, b.as_str(), RenameFlags::NOREPLACE);
        clean();
        match renamed {
            Ok(()) => return Ok(()),
            Err(Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => {}
            Err(e) => return Err(from_errno(e)),
        }
        made()?;
        let linked = rustix::fs::linkat(&tmp, a.as_str(), &tmp, b.as_str(), AtFlags::empty());
        clean();
        match linked {
            Ok(()) => {
                self.linking = true;
                Ok(())
            }
            Err(e) => Err(Error::Storage(format!(
                "its file system can neither rename without replacing nor link ({e}), \
                 so no change could be made safely: the drive runs beside the folders \
                 it serves, on a file system of their own machine"
            ))),
        }
    }

    /// The folder at `names`, walked from the top.
    fn walk(&self, names: &[&str]) -> Result<OwnedFd, Error> {
        walk_from(&self.root, names)
    }

    /// The drive's own folder `which` (`tmp` or `trash`), made if need be.
    fn own(&self, which: &str) -> Result<OwnedFd, Error> {
        let own = make_dir(&self.root, OWN_FOLDER)?;
        make_dir(&own, which)
    }

    /// One page of the folder `dir`'s entries, by name as listed in bytewise
    /// order, those after `after`. A name that is not UTF-8 is listed
    /// lossily and `bad`: it cannot be found by that name, so it has no tag.
    /// Two names may be listed alike so; a page never ends between them, so
    /// that `after` skips neither.
    pub fn list(&self, dir: &str, after: Option<&str>, limit: u32) -> Result<EntryPage, Error> {
        let names = names(dir)?;
        let _turn = self.turn.look();
        let fd = self.walk(&names)?;
        let own = |item: &DirEntry| names.is_empty() && is_own(item.file_name().to_bytes());
        let limit = limit.max(1) as usize;
        let mut after = after.map(str::to_owned);
        loop {
            let (first, more) = first_names(&fd, after.as_deref(), limit, own)?;
            self.hook.run(Moment::Listed);
            let last = first.keys().next_back().cloned();
            let mut items = Vec::new();
            for (shown, mut raws) in first {
                raws.sort();
                for raw in raws {
                    let st = match stat_at(&fd, raw.as_c_str()) {
                        Ok(st) => st,
                        // Gone since the folder was read: not there any more.
                        Err(Error::NotFound) => continue,
                        Err(e) => return Err(e),
                    };
                    items.push(match raw.to_str() {
                        Ok(name) => entry(name, &st),
                        Err(_) => Entry {
                            bad: true,
                            tag: String::new(),
                            ..entry(&shown, &st)
                        },
                    });
                }
            }
            let next = if more { last } else { None };
            if items.is_empty() && next.is_some() {
                // All of them gone meanwhile: the page is of what follows.
                after = next;
                continue;
            }
            return Ok(EntryPage { items, next });
        }
    }

    /// The entry at `path`; the top of the place as `""`.
    pub fn stat(&self, path: &str) -> Result<Entry, Error> {
        if path.is_empty() {
            let top = rustix::fs::fstat(&self.root).map_err(from_errno)?;
            return Ok(Entry {
                bad: false,
                ..entry("", &top)
            });
        }
        let (dir, last) = split(path)?;
        let _turn = self.turn.look();
        let fd = self.walk(&dir)?;
        Ok(entry(last, &stat_at(&fd, last)?))
    }

    /// The file at `path`, opened to read, and its entry as opened. Given
    /// `expected`, a file whose tag is not that is a conflict.
    pub fn open_file(&self, path: &str, expected: Option<&str>) -> Result<(File, Entry), Error> {
        let (dir, last) = split(path)?;
        let _turn = self.turn.look();
        let fd = self.walk(&dir)?;
        // Only a regular file is opened: a device or a pipe is never
        // opened at all, which for some is already an act.
        let before = stat_at(&fd, last)?;
        if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
            return Err(Error::NotFound);
        }
        let file = rustix::fs::openat(
            &fd,
            last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(from_errno)?;
        let st = rustix::fs::fstat(&file).map_err(from_errno)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile
            || (st.st_dev, st.st_ino) != (before.st_dev, before.st_ino)
        {
            // Swapped for something else between the two looks.
            return Err(Error::Conflict("it changed while it was opened".into()));
        }
        if let Some(expected) = expected {
            same(&st, expected)?;
        }
        Ok((File::from(file), entry(last, &st)))
    }

    /// Starts writing the file at `path`, of `size` bytes: a new file, or,
    /// given `replace`, the file there whose tag that is. The bytes go to the
    /// drive's `tmp`, in [`Upload::file`], and are renamed into place by
    /// [`Upload::commit`] only once all of them are on disk. An upload
    /// dropped uncommitted leaves nothing, in the place or in `tmp`.
    pub fn begin_put(&self, path: &str, size: u64, replace: Option<&str>) -> Result<Upload, Error> {
        let (dir, last) = split(path)?;
        if replace.is_none() {
            makeable(last)?;
        }
        // Refused now, before any byte moves, if it could never be kept.
        let trash = {
            let _turn = self.turn.look();
            let parent = walk_to_change(&self.root, &dir)?;
            match (stat_at(&parent, last), replace) {
                (Ok(st), Some(expected)) => {
                    replaceable(&st, expected)?;
                    Some(self.own("trash")?)
                }
                (Ok(_), None) => return Err(taken()),
                (Err(Error::NotFound), None) => {
                    case_free(&parent, last, None)?;
                    None
                }
                (Err(e), _) => return Err(e),
            }
        };
        let tmp = self.own("tmp")?;
        room_for(&tmp, size)?;
        let name = random_hex()?;
        let fd = rustix::fs::openat(
            &tmp,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(from_errno)?;
        Ok(Upload {
            file: File::from(fd),
            tmp,
            name,
            root: rustix::io::dup(&self.root).map_err(from_errno)?,
            dir: dir.iter().map(|d| (*d).to_owned()).collect(),
            path: path.to_owned(),
            last: last.to_owned(),
            replace: replace.map(str::to_owned).zip(trash),
            linking: self.linking,
            turn: self.turn.clone(),
            hook: self.hook.clone(),
        })
    }

    /// Writes `size` bytes from `bytes` as the file at `path`, as
    /// [`Place::begin_put`] and [`Upload::commit`] together.
    pub fn put(
        &self,
        path: &str,
        size: u64,
        replace: Option<&str>,
        bytes: &mut dyn Read,
    ) -> Result<Entry, Error> {
        let mut upload = self.begin_put(path, size, replace)?;
        let file = upload.file();
        let copied = io::copy(&mut bytes.take(size), file).map_err(storage)?;
        let mut more = [0u8; 1];
        if copied != size || bytes.read(&mut more).map_err(storage)? != 0 {
            return Err(Error::SizeMismatch);
        }
        upload.commit()
    }

    /// Makes the folder `path`, whose parent is there.
    pub fn mkdir(&self, path: &str) -> Result<Entry, Error> {
        let (dir, last) = split(path)?;
        makeable(last)?;
        let turn = self.turn.change();
        let parent = walk_to_change(&self.root, &dir)?;
        case_free(&parent, last, None)?;
        self.hook.run(Moment::Looked);
        rustix::fs::mkdirat(&parent, last, Mode::from_raw_mode(0o700)).map_err(from_errno)?;
        let made = open_dir(&parent, last).and_then(|made| {
            let (mode, group) = permissions_in(&parent, true)?;
            permit(&made, mode, group)?;
            rustix::fs::fstat(&made).map_err(from_errno)
        });
        if made.is_err() {
            // Refused, so not there, unless something is in it already.
            let _ = rustix::fs::unlinkat(&parent, last, AtFlags::REMOVEDIR);
        }
        drop(turn);
        rustix::fs::fsync(&parent).map_err(from_errno)?;
        Ok(entry(last, &made?))
    }

    /// Moves what is at `from`, whose tag is `expected`, to `to`, which
    /// must be free.
    pub fn rename(&self, from: &str, to: &str, expected: &str) -> Result<Entry, Error> {
        let (from_dir, from_last) = split(from)?;
        let (to_dir, to_last) = split(to)?;
        makeable(to_last)?;
        let trash = self.own("trash")?;
        let slot = if self.linking {
            Some(Slot::new(&trash, from)?)
        } else {
            None
        };
        let turn = self.turn.change();
        let from_parent = walk_to_change(&self.root, &from_dir)?;
        let to_parent = walk_to_change(&self.root, &to_dir)?;
        let st = stat_at(&from_parent, from_last)?;
        not_a_link(&st)?;
        same(&st, expected)?;
        // Within one folder, a rename may change only the case of a name.
        let within = identity(&from_parent)? == identity(&to_parent)?;
        case_free(&to_parent, to_last, within.then_some(from_last))?;
        self.hook.run(Moment::Looked);
        match slot {
            Some(slot) if !is_dir(&st) => {
                self.move_by_linking(slot, (&from_parent, from_last), (&to_parent, to_last))?;
            }
            _ => rename_noreplace(&from_parent, from_last, &to_parent, to_last, self.linking)?,
        }
        let moved = stat_at(&to_parent, to_last)?;
        drop(turn);
        rustix::fs::fsync(&to_parent).map_err(from_errno)?;
        rustix::fs::fsync(&from_parent).map_err(from_errno)?;
        Ok(entry(to_last, &moved))
    }

    /// Moves a file, `from.1` in the folder `from.0`, to `to` by linking it
    /// there, which fails if the name is taken, then ending its old name. A
    /// PC may have saved a new file under that by then, which an unlink would
    /// lose. So what has the name now goes into `slot`, and only there, once
    /// seen to be the file that was linked, is it unlinked. Anything else goes
    /// back to the name, or stays in the trash if that is taken once more.
    fn move_by_linking(
        &self,
        mut slot: Slot<'_>,
        from: (&OwnedFd, &str),
        to: (&OwnedFd, &str),
    ) -> Result<(), Error> {
        rustix::fs::linkat(from.0, from.1, to.0, to.1, AtFlags::empty()).map_err(from_errno)?;
        let linked = stat_at(to.0, to.1)?;
        self.hook.run(Moment::Linked);
        match slot.take(from.0, from.1, &self.hook) {
            Ok(st) if id_of(&st) == id_of(&linked) => {
                rustix::fs::unlinkat(&slot.fd, "item", AtFlags::empty()).map_err(from_errno)?;
                slot.filled = false;
            }
            Ok(_) => {
                let _ = slot.give_back(from.0, from.1, self.linking);
                let _ = slot.sync(from.0);
            }
            // Its old name is ended already.
            Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Moves what is at `path`, whose tag is `expected`, into the trash;
    /// its name there.
    pub fn remove(&self, path: &str, expected: &str) -> Result<String, Error> {
        let (dir, last) = split(path)?;
        let trash = self.own("trash")?;
        let mut slot = Slot::new(&trash, path)?;
        let turn = self.turn.change();
        let parent = walk_to_change(&self.root, &dir)?;
        slot.take_out(&parent, last, self.linking, &self.hook, |st| {
            not_a_link(st)?;
            same(st, expected)
        })?;
        drop(turn);
        slot.sync(&parent)?;
        Ok(slot.id.clone())
    }

    /// One page of the trash, newest first, those older than `after`.
    pub fn trash(&self, after: Option<&str>, limit: u32) -> Result<TrashPage, Error> {
        let limit = limit.clamp(1, TRASH_PAGE) as usize;
        let _turn = self.turn.look();
        let trash = self.own("trash")?;
        let mut after = after.map(str::to_owned);
        loop {
            // The newest of them, and no more kept in memory than those.
            let (mut ids, mut more) = (BTreeSet::new(), false);
            for item in Dir::read_from(&trash).map_err(from_errno)? {
                let item = item.map_err(from_errno)?;
                if let Ok(id) = item.file_name().to_str()
                    && !is_dots(item.file_name())
                    && after.as_deref().is_none_or(|after| id < after)
                {
                    ids.insert(id.to_owned());
                    if ids.len() > limit {
                        ids.pop_first();
                        more = true;
                    }
                }
            }
            let mut items = Vec::new();
            for id in ids.iter().rev() {
                items.extend(self.trashed(&trash, id)?);
            }
            let next = if more { ids.pop_first() } else { None };
            if items.is_empty() && next.is_some() {
                // None of them a whole removal: the page is of what follows.
                after = next;
                continue;
            }
            return Ok(TrashPage { items, next });
        }
    }

    /// What the trash holds under `id`, if it holds a whole removal.
    fn trashed(&self, trash: &OwnedFd, id: &str) -> Result<Option<Trashed>, Error> {
        let Ok(slot) = open_dir(trash, id) else {
            return Ok(None);
        };
        let Ok(path) = read_record(&slot) else {
            return Ok(None);
        };
        let Ok(st) = stat_at(&slot, "item") else {
            return Ok(None);
        };
        let removed = id
            .split('-')
            .next()
            .and_then(|t| t.parse::<u64>().ok())
            .map_or(0, |nanos| nanos / 1_000_000);
        let dir = is_dir(&st);
        Ok(Some(Trashed {
            trashed: id.to_owned(),
            path,
            removed,
            dir,
            size: if dir {
                0
            } else {
                u64::try_from(st.st_size).unwrap_or(0)
            },
        }))
    }

    /// Puts back what the trash holds under `id`, where it was, if that is
    /// free and its folder is there.
    pub fn restore(&self, id: &str) -> Result<Entry, Error> {
        findable(id)?;
        if id.contains('/') {
            return Err(Error::BadName(format!("{id:?} is not a trash name")));
        }
        let turn = self.turn.change();
        let trash = self.own("trash")?;
        let mut slot = Slot::open(&trash, id)?;
        let path = read_record(&slot.fd)?;
        let (dir, last) = split(&path)?;
        let parent = walk_to_change(&self.root, &dir)?;
        case_free(&parent, last, None)?;
        self.hook.run(Moment::Looked);
        slot.give_back(&parent, last, self.linking)?;
        let back = stat_at(&parent, last)?;
        drop(turn);
        rustix::fs::fsync(&parent).map_err(from_errno)?;
        // Cleared only now that its item is seen to be out of it.
        drop(slot);
        let _ = rustix::fs::fsync(&trash);
        Ok(entry(last, &back))
    }
}

/// A file on its way into a place: in the drive's `tmp` until it is
/// committed, and removed from there if it never is.
#[derive(Debug)]
pub struct Upload {
    file: File,
    tmp: OwnedFd,
    name: String,
    /// The place's folder, and the names of the one the file goes into,
    /// walked again at the commit.
    root: OwnedFd,
    dir: Vec<String>,
    path: String,
    last: String,
    /// The tag of the file it replaces, and the trash that file goes to.
    replace: Option<(String, OwnedFd)>,
    /// As its place's.
    linking: bool,
    turn: Turn,
    hook: Hook,
}

/// Refuses to replace what `st` describes unless it is a file with the tag
/// `expected`.
fn replaceable(st: &Stat, expected: &str) -> Result<(), Error> {
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(Error::Conflict("only a file is replaced".into()));
    }
    same(st, expected)
}

impl Upload {
    /// Where its bytes go.
    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    /// Syncs the bytes written and moves them into place: under a name that
    /// is still free, or in place of the file whose tag was named, if it
    /// still has it.
    ///
    /// A file replaced goes to the trash, never over: it is moved there
    /// first, checked once it is out of the way, and put back if it changed
    /// since its tag was taken. So no write is lost, not even one made in
    /// the instant between the last look and the move. No file has the name
    /// between the two moves, so nothing waits for the disk there.
    pub fn commit(mut self) -> Result<Entry, Error> {
        self.file.sync_all().map_err(storage)?;
        let mut old = match &self.replace {
            Some((_, trash)) => Some(Slot::new(trash, &self.path)?),
            None => None,
        };
        let turn = self.turn.change();
        // Its folder is walked again by its path: one moved or removed
        // while the bytes came, into the trash or out of the place, is not
        // followed there.
        let dir: Vec<&str> = self.dir.iter().map(String::as_str).collect();
        let parent = walk_to_change(&self.root, &dir).map_err(|e| match e {
            Error::NotFound => Error::Conflict("its folder was moved or removed meanwhile".into()),
            e => e,
        })?;
        if let (Some((expected, _)), Some(old)) = (&self.replace, &mut old) {
            old.take_out(&parent, &self.last, self.linking, &self.hook, |st| {
                replaceable(st, expected)?;
                permit(&self.file, st.st_mode & 0o777, Some(st.st_gid))
            })?;
        } else {
            case_free(&parent, &self.last, None)?;
            let (mode, group) = permissions_in(&parent, false)?;
            permit(&self.file, mode, group)?;
            self.hook.run(Moment::Looked);
        }
        if let Err(e) = rename_noreplace(&self.tmp, &self.name, &parent, &self.last, self.linking) {
            // Not replaced after all: the old file goes back.
            if let Some(mut old) = old {
                let _ = old.give_back(&parent, &self.last, self.linking);
                let _ = old.sync(&parent);
            }
            return Err(e);
        }
        // In place: nothing for the drop to remove.
        self.name.clear();
        let kept = rustix::fs::fstat(&self.file).map_err(from_errno);
        drop(turn);
        match old {
            Some(old) => old.sync(&parent)?,
            None => rustix::fs::fsync(&parent).map_err(from_errno)?,
        }
        Ok(entry(&self.last, &kept?))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            let _ = rustix::fs::unlinkat(&self.tmp, self.name.as_str(), AtFlags::empty());
        }
    }
}

/// The path a trash slot records, as written by [`Place::remove`].
fn read_record(slot: &OwnedFd) -> Result<String, Error> {
    let fd = rustix::fs::openat(
        slot,
        "path",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(from_errno)?;
    let mut text = String::new();
    File::from(fd)
        .take(kuri_pub::names::MAX_PATH as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| Error::NotFound)?;
    split(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests;
