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
//! made of the size, the modification time to the nanosecond and the
//! inode, and is a [`Error::Conflict`] if that differs now: the file was
//! changed since, by the drive or by anything else that writes the folder
//! (a PC over the network share). A new name never takes the place of
//! anything (`RENAME_NOREPLACE`).
//!
//! The folder [`OWN_FOLDER`] at the top of the place is the drive's own:
//! files on their way in, in `tmp`, and what was removed, in `trash`. It is
//! never listed and no path reaches it.
//!
//! The calls here block: the server runs them off its async threads.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};

use kuri_pub::drive::{Entry, EntryPage, OWN_FOLDER, TrashPage, Trashed};
use kuri_pub::names::check_segment;
use rustix::fs::{AtFlags, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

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
    /// The disk failed, or the place spans file systems.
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
        Errno::EXIST | Errno::NOTEMPTY => Error::Conflict("the name is taken".into()),
        Errno::XDEV => Error::Storage("the place spans more than one file system".into()),
        Errno::INVAL => Error::BadName("a folder cannot go inside itself".into()),
        e => Error::Storage(e.to_string()),
    }
}

/// A place's folder.
#[derive(Debug)]
pub struct Place {
    root: OwnedFd,
    /// Whether names are changed by linking, the kernel or the file system
    /// having no `RENAME_NOREPLACE` ([`Place::check_renames`]).
    linking: bool,
    before_move: Hook,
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
    if names[0].eq_ignore_ascii_case(OWN_FOLDER) {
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
    for item in rustix::fs::Dir::read_from(dir).map_err(from_errno)? {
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
/// With `renameat2`'s `RENAME_NOREPLACE` where the kernel and the file
/// system have it (Linux 3.15 and later, on a local file system). Without
/// it, or with `linking`, a file is linked under its new name, which fails
/// if the name is taken, and unlinked from its old one: a crash between the
/// two leaves it under both, never under neither. A folder, which cannot be
/// linked, is renamed once its new name is seen to be free; a folder made
/// there in the instant between is replaced only if it is empty, since a
/// rename refuses to replace a folder that is not, so nothing is lost.
fn rename_noreplace(
    from_dir: &OwnedFd,
    from: &str,
    to_dir: &OwnedFd,
    to: &str,
    linking: bool,
) -> Result<(), Error> {
    if !linking {
        match rustix::fs::renameat_with(from_dir, from, to_dir, to, RenameFlags::NOREPLACE) {
            // Not here: Linux before 3.15, or a network file system. (EINVAL
            // is also a folder moved into itself, which the rename below
            // refuses again.)
            Err(Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => {}
            done => return done.map_err(from_errno),
        }
    }
    let st = stat_at(from_dir, from)?;
    if FileType::from_raw_mode(st.st_mode) == FileType::Directory {
        match stat_at(to_dir, to) {
            Err(Error::NotFound) => {}
            Ok(_) => return Err(Error::Conflict("the name is taken".into())),
            Err(e) => return Err(e),
        }
        rustix::fs::renameat(from_dir, from, to_dir, to).map_err(from_errno)
    } else {
        rustix::fs::linkat(from_dir, from, to_dir, to, AtFlags::empty()).map_err(from_errno)?;
        rustix::fs::unlinkat(from_dir, from, AtFlags::empty()).map_err(from_errno)
    }
}

/// A slot in the trash for one removal, with the path it comes from written
/// in it. It is made before anything is moved, so that the last look at
/// what is moved comes just before the move, and it is cleared again if it
/// is dropped before anything is in it.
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
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if !self.filled {
            let _ = rustix::fs::unlinkat(&self.fd, "path", AtFlags::empty());
            let _ = rustix::fs::unlinkat(self.trash, self.id.as_str(), AtFlags::REMOVEDIR);
        }
    }
}

/// Takes `last` in `parent` into the trash, recording `path` as where it
/// was, if `check` passes on it just before the move and what was taken is
/// still what was checked once it is out of the way. Otherwise it goes back,
/// or stays in the trash if something new has taken its name meanwhile, and
/// is refused: whatever is written in the instant between the look and the
/// move is never lost. The trash name.
fn take_into_trash(
    trash: &OwnedFd,
    parent: &OwnedFd,
    last: &str,
    path: &str,
    linking: bool,
    before_move: &Hook,
    check: impl FnOnce(&Stat) -> Result<(), Error>,
) -> Result<String, Error> {
    let mut slot = Slot::new(trash, path)?;
    let seen = stat_at(parent, last)?;
    check(&seen)?;
    before_move.run();
    rename_noreplace(parent, last, &slot.fd, "item", linking)?;
    let taken = stat_at(&slot.fd, "item")?;
    if !same_content(&seen, &taken) {
        if rename_noreplace(&slot.fd, "item", parent, last, linking).is_err() {
            slot.filled = true;
        }
        let _ = rustix::fs::fsync(parent);
        return Err(Error::Conflict("it changed since it was last seen".into()));
    }
    slot.filled = true;
    rustix::fs::fsync(&slot.fd).map_err(from_errno)?;
    rustix::fs::fsync(trash).map_err(from_errno)?;
    rustix::fs::fsync(parent).map_err(from_errno)?;
    Ok(slot.id.clone())
}

/// Puts what the trash holds under `id` back as `last` in `parent`, if that
/// is free, and clears its slot.
fn out_of_trash(
    trash: &OwnedFd,
    id: &str,
    parent: &OwnedFd,
    last: &str,
    linking: bool,
) -> Result<(), Error> {
    let slot = open_dir(trash, id)?;
    rename_noreplace(&slot, "item", parent, last, linking)?;
    rustix::fs::fsync(parent).map_err(from_errno)?;
    let _ = rustix::fs::unlinkat(&slot, "path", AtFlags::empty());
    let _ = rustix::fs::unlinkat(trash, id, AtFlags::REMOVEDIR);
    let _ = rustix::fs::fsync(trash);
    Ok(())
}

/// Something a test runs at a chosen moment: here, between the last look
/// at what is moved into the trash and the move, to write to it then.
#[derive(Clone, Default)]
pub struct Hook(Option<std::sync::Arc<dyn Fn() + Send + Sync>>);

impl Hook {
    fn run(&self) {
        if let Some(f) = &self.0 {
            f();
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
    for item in rustix::fs::Dir::read_from(dir).map_err(from_errno)? {
        let item = item.map_err(from_errno)?;
        let name = item.file_name();
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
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

/// An entry named `name` that `st` describes.
fn entry(name: &str, st: &Stat) -> Entry {
    let kind = FileType::from_raw_mode(st.st_mode);
    let dir = kind == FileType::Directory;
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
        link: kind == FileType::Symlink,
        bad: check_segment(name).is_err(),
    }
}

/// Refuses `st` unless it has `expected` as its tag.
fn same(st: &Stat, expected: &str) -> Result<(), Error> {
    if tag(st) == expected {
        Ok(())
    } else {
        Err(Error::Conflict("it changed since it was last seen".into()))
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

fn random_hex() -> Result<String, Error> {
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
            before_move: Hook::default(),
        }
    }

    /// The same place, running `hook` between the last look at what is
    /// moved into the trash and the move: for tests, which write to it then.
    #[doc(hidden)]
    pub fn before_move(self, hook: impl Fn() + Send + Sync + 'static) -> Place {
        Place {
            before_move: Hook(Some(std::sync::Arc::new(hook))),
            ..self
        }
    }

    /// The same place, changing names by linking as if the kernel had no
    /// `RENAME_NOREPLACE`: for tests, on a kernel that has it.
    #[doc(hidden)]
    pub fn linking(self) -> Place {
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
    pub fn clear_unfinished(&self) -> Result<(), Error> {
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
    pub fn check_renames(&mut self) -> Result<(), Error> {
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
        let top = names.is_empty();
        let fd = self.walk(&names)?;
        let mut found: Vec<(String, CString)> = Vec::new();
        for raw in names_in(&fd)? {
            if top && raw.as_bytes().eq_ignore_ascii_case(OWN_FOLDER.as_bytes()) {
                continue;
            }
            found.push((String::from_utf8_lossy(raw.as_bytes()).into_owned(), raw));
        }
        found.sort();
        let limit = limit.max(1) as usize;
        let mut items = Vec::new();
        let mut rest = found
            .into_iter()
            .filter(|(shown, _)| after.is_none_or(|a| shown.as_str() > a))
            .peekable();
        while let Some((shown, raw)) = rest.next() {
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
            if items.len() >= limit && rest.peek().is_none_or(|(next, _)| *next != shown) {
                break;
            }
        }
        let next = if rest.peek().is_some() {
            items.last().map(|e| e.name.clone())
        } else {
            None
        };
        Ok(EntryPage { items, next })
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
        let fd = self.walk(&dir)?;
        Ok(entry(last, &stat_at(&fd, last)?))
    }

    /// The file at `path`, opened to read, and its entry as opened. Given
    /// `expected`, a file whose tag is not that is a conflict.
    pub fn open_file(&self, path: &str, expected: Option<&str>) -> Result<(File, Entry), Error> {
        let (dir, last) = split(path)?;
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

    /// Starts writing the file at `path`: a new file, or, given
    /// `replace`, the file there whose tag that is. The bytes go to the
    /// drive's `tmp`, in [`Upload::file`], and are renamed into place by
    /// [`Upload::commit`] only once all of them are on disk. An upload
    /// dropped uncommitted leaves nothing, in the place or in `tmp`.
    pub fn begin_put(&self, path: &str, replace: Option<&str>) -> Result<Upload, Error> {
        let (dir, last) = split(path)?;
        if replace.is_none() {
            makeable(last)?;
        }
        let parent = self.walk(&dir)?;
        // Refused now, before any byte moves, if it could never be kept.
        let trash = match replace {
            Some(expected) => {
                replaceable(&stat_at(&parent, last)?, expected)?;
                Some(self.own("trash")?)
            }
            None => {
                match stat_at(&parent, last) {
                    Err(Error::NotFound) => {}
                    Ok(_) => return Err(Error::Conflict("the name is taken".into())),
                    Err(e) => return Err(e),
                }
                case_free(&parent, last, None)?;
                None
            }
        };
        let tmp = self.own("tmp")?;
        let name = random_hex()?;
        let fd = rustix::fs::openat(
            &tmp,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o640),
        )
        .map_err(from_errno)?;
        Ok(Upload {
            file: Some(File::from(fd)),
            tmp,
            name,
            root: rustix::io::dup(&self.root).map_err(from_errno)?,
            dir: dir.iter().map(|d| (*d).to_owned()).collect(),
            path: path.to_owned(),
            last: last.to_owned(),
            replace: replace.map(str::to_owned).zip(trash),
            linking: self.linking,
            before_move: self.before_move.clone(),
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
        let mut upload = self.begin_put(path, replace)?;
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
        let parent = self.walk(&dir)?;
        case_free(&parent, last, None)?;
        rustix::fs::mkdirat(&parent, last, Mode::from_raw_mode(0o750)).map_err(from_errno)?;
        rustix::fs::fsync(&parent).map_err(from_errno)?;
        Ok(entry(last, &stat_at(&parent, last)?))
    }

    /// Moves what is at `from`, whose tag is `expected`, to `to`, which
    /// must be free.
    pub fn rename(&self, from: &str, to: &str, expected: &str) -> Result<Entry, Error> {
        let (from_dir, from_last) = split(from)?;
        let (to_dir, to_last) = split(to)?;
        makeable(to_last)?;
        let from_parent = self.walk(&from_dir)?;
        let to_parent = self.walk(&to_dir)?;
        let st = stat_at(&from_parent, from_last)?;
        not_a_link(&st)?;
        same(&st, expected)?;
        // Within one folder, a rename may change only the case of a name.
        let within = identity(&from_parent)? == identity(&to_parent)?;
        case_free(&to_parent, to_last, within.then_some(from_last))?;
        rename_noreplace(&from_parent, from_last, &to_parent, to_last, self.linking)?;
        rustix::fs::fsync(&to_parent).map_err(from_errno)?;
        rustix::fs::fsync(&from_parent).map_err(from_errno)?;
        Ok(entry(to_last, &stat_at(&to_parent, to_last)?))
    }

    /// Moves what is at `path`, whose tag is `expected`, into the trash;
    /// its name there.
    pub fn remove(&self, path: &str, expected: &str) -> Result<String, Error> {
        let (dir, last) = split(path)?;
        let parent = self.walk(&dir)?;
        let trash = self.own("trash")?;
        take_into_trash(
            &trash,
            &parent,
            last,
            path,
            self.linking,
            &self.before_move,
            |st| {
                not_a_link(st)?;
                same(st, expected)
            },
        )
    }

    /// One page of the trash, newest first, those older than `after`.
    pub fn trash(&self, after: Option<&str>, limit: u32) -> Result<TrashPage, Error> {
        let trash = self.own("trash")?;
        let mut ids: Vec<String> = Vec::new();
        for item in rustix::fs::Dir::read_from(&trash).map_err(from_errno)? {
            let item = item.map_err(from_errno)?;
            if let Ok(name) = item.file_name().to_str()
                && name != "."
                && name != ".."
            {
                ids.push(name.to_owned());
            }
        }
        ids.sort_by(|a, b| b.cmp(a));
        let mut items = Vec::new();
        let mut rest = ids
            .into_iter()
            .filter(|id| after.is_none_or(|a| id.as_str() < a));
        for id in rest.by_ref() {
            let Some(t) = self.trashed(&trash, &id)? else {
                continue;
            };
            items.push(t);
            if items.len() == limit.max(1) as usize {
                break;
            }
        }
        let next = if rest.next().is_some() {
            items.last().map(|t| t.trashed.clone())
        } else {
            None
        };
        Ok(TrashPage { items, next })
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
        let dir = FileType::from_raw_mode(st.st_mode) == FileType::Directory;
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
        let trash = self.own("trash")?;
        let slot = open_dir(&trash, id)?;
        let path = read_record(&slot)?;
        let (dir, last) = split(&path)?;
        let parent = self.walk(&dir)?;
        case_free(&parent, last, None)?;
        out_of_trash(&trash, id, &parent, last, self.linking)?;
        Ok(entry(last, &stat_at(&parent, last)?))
    }
}

/// A file on its way into a place: in the drive's `tmp` until it is
/// committed, and removed from there if it never is.
#[derive(Debug)]
pub struct Upload {
    file: Option<File>,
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
    before_move: Hook,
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
        self.file
            .as_mut()
            .expect("an upload's file is there until it is committed")
    }

    /// Syncs the bytes written and moves them into place: under a name that
    /// is still free, or in place of the file whose tag was named, if it
    /// still has it.
    ///
    /// A file replaced goes to the trash, never over: it is moved there
    /// first, checked once it is out of the way, and put back if it changed
    /// since its tag was taken. So no write is lost, not even one made in
    /// the instant between the last look and the move.
    pub fn commit(mut self) -> Result<Entry, Error> {
        let file = self.file.take().expect("committed once");
        file.sync_all().map_err(storage)?;
        drop(file);
        // Its folder is walked again by its path: one moved or removed
        // while the bytes came, into the trash or out of the place, is not
        // followed there.
        let dir: Vec<&str> = self.dir.iter().map(String::as_str).collect();
        let parent = walk_from(&self.root, &dir)
            .map_err(|_| Error::Conflict("its folder was moved or removed meanwhile".into()))?;
        match &self.replace {
            Some((expected, trash)) => {
                let id = take_into_trash(
                    trash,
                    &parent,
                    &self.last,
                    &self.path,
                    self.linking,
                    &self.before_move,
                    |st| replaceable(st, expected),
                )?;
                if let Err(e) =
                    rename_noreplace(&self.tmp, &self.name, &parent, &self.last, self.linking)
                {
                    // Not replaced after all: the old file goes back.
                    let _ = out_of_trash(trash, &id, &parent, &self.last, self.linking);
                    return Err(e);
                }
            }
            None => {
                case_free(&parent, &self.last, None)?;
                rename_noreplace(&self.tmp, &self.name, &parent, &self.last, self.linking)?;
            }
        }
        // In place: nothing for the drop to remove.
        self.name.clear();
        rustix::fs::fsync(&parent).map_err(from_errno)?;
        Ok(entry(&self.last, &stat_at(&parent, self.last.as_str())?))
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
    names(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests;
