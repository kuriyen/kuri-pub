//! A chapter's file read from the bridge's own read-only mount of the
//! library (docs/library.md, "Reading from disk").
//!
//! Kavita copies a PDF whole into its cache before it answers any of it,
//! ranges included, so the first page of a scan of hundreds of MB waited
//! for that copy. With the library mounted, the bridge reads the file
//! itself. What a person may read is still Kavita's to say: the path comes
//! from Kavita, asked as that person, for that request only. Here the path
//! is taken as untrusted:
//!
//! - It must start with Kavita's own root, as the config gives it, and
//!   the rest is plain names: no `..`, nothing outside the mount's root.
//! - It is opened from the root's directory handle one name at a time,
//!   following no symbolic link, and only a regular file is taken.
//! - The file's size, times and identity are noted when it is opened and
//!   checked again when the reading is done. A file written to, or
//!   replaced, in between gives no answer, and the caller reads through
//!   Kavita, as before.
//!
//! Nothing read is kept: the bytes stay in memory and are dropped. The file
//! is never mapped into memory, which a file shortened while mapped would
//! turn into a crash.

use std::ffi::OsStr;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{Mode, OFlags};

use crate::range::{Got, Source, Want};

/// The bridge's mount of the library, and where Kavita has it.
#[derive(Debug)]
pub struct Disk {
    root: OwnedFd,
    kavita: PathBuf,
    /// Where the machine that stores the files has it, if that was said.
    share: Option<PathBuf>,
    /// Whether every file must be on a read-only mount: always, but in
    /// tests.
    read_only: bool,
    /// Run before [`Disk::still`] checks a file: in tests, to change it
    /// between the read and the check.
    before_still: Hook,
}

/// A test's hook, or none.
#[derive(Default)]
struct Hook(Option<Box<dyn Fn() + Send + Sync>>);

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Hook(…)"
        } else {
            "Hook(none)"
        })
    }
}

/// Why a file was not read from disk, or a folder not taken. The caller reads
/// a file through Kavita.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// The path is not under Kavita's root, or is not plain names.
    Outside,
    /// No such file, or a name on the way is a symbolic link or not a
    /// directory.
    NotOpened(String),
    /// Not a regular file.
    NotAFile,
    /// On a file system mounted writable, under the read-only mount.
    Writable,
}

impl std::fmt::Display for Skipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Skipped::Outside => f.write_str("the path is not under the library's root"),
            Skipped::NotOpened(e) => write!(f, "opening the file: {e}"),
            Skipped::NotAFile => f.write_str("not a regular file"),
            Skipped::Writable => f.write_str("on a file system mounted writable"),
        }
    }
}

impl Disk {
    /// The mount at `mount`, which Kavita has at `kavita`. Both are the
    /// config's, and absolute. The mount must be read-only, and so must
    /// any file system mounted under it that a file is read from.
    pub fn open(mount: &Path, kavita: &Path) -> Result<Disk, String> {
        let disk = Disk::open_writable(mount, kavita)?;
        if !read_only(&disk.root) {
            return Err(format!(
                "{} is not mounted read-only: the bridge reads the library only from a \
                 read-only mount",
                mount.display()
            ));
        }
        Ok(Disk {
            read_only: true,
            ..disk
        })
    }

    /// As [`Disk::open`], but taking a mount that is not read-only: for
    /// tests, which cannot mount one.
    #[doc(hidden)]
    pub fn open_writable(mount: &Path, kavita: &Path) -> Result<Disk, String> {
        if !mount.is_absolute() || !kavita.is_absolute() {
            return Err("the library's mount and Kavita's root must be absolute paths".into());
        }
        let root = rustix::fs::open(
            mount,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("{}: {e}", mount.display()))?;
        Ok(Disk {
            root,
            kavita: kavita.components().collect(),
            share: None,
            read_only: false,
            before_still: Hook::default(),
        })
    }

    /// Runs `hook` each time before [`Disk::still`] checks a file: for
    /// tests, which change the file between the read and the check.
    #[doc(hidden)]
    pub fn before_still(self, hook: impl Fn() + Send + Sync + 'static) -> Disk {
        Disk {
            before_still: Hook(Some(Box::new(hook))),
            ..self
        }
    }

    /// Says that the machine that stores the files has the same share at
    /// `share`, so that setup can speak of the folders in it.
    pub fn shared_as(self, share: PathBuf) -> Disk {
        Disk {
            share: Some(share.components().collect()),
            ..self
        }
    }

    /// Whether it was said where the machine that stores the files has it.
    pub fn is_shared(&self) -> bool {
        self.share.is_some()
    }

    /// Where Kavita has the folder that is at `path` on the machine that
    /// stores the files: one of the share, or the share itself, which is
    /// there, with no symbolic link on the way.
    pub fn folder(&self, path: &str) -> Result<String, Skipped> {
        let share = self.share.as_deref().ok_or(Skipped::Outside)?;
        let names = under(share, path)?;
        self.dir(&names)?;
        joined(&self.kavita, &names).ok_or(Skipped::Outside)
    }

    /// Where the machine that stores the files has the folder Kavita has at
    /// `path`, if it is of the share: [`Disk::folder`] the other way round.
    pub fn on_share(&self, path: &str) -> Option<String> {
        // As someone may have typed it in Kavita.
        let path = match path.trim_end_matches('/') {
            "" => "/",
            path => path,
        };
        joined(self.share.as_deref()?, &under(&self.kavita, path).ok()?)
    }

    /// The names under the mount's root of the file Kavita has at `path`.
    fn names<'p>(&self, path: &'p str) -> Result<Vec<&'p OsStr>, Skipped> {
        let names = under(&self.kavita, path)?;
        if names.is_empty() {
            return Err(Skipped::Outside);
        }
        Ok(names)
    }

    /// The directory that `names` lead to from the mount's root, one name at a
    /// time, following no symbolic link; `None` for the root itself.
    fn dir(&self, names: &[&OsStr]) -> Result<Option<OwnedFd>, Skipped> {
        let mut dir: Option<OwnedFd> = None;
        for name in names {
            let at = dir.as_ref().unwrap_or(&self.root);
            let next = rustix::fs::openat(
                at,
                *name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(not_opened)?;
            dir = Some(next);
        }
        Ok(dir)
    }

    /// Whether the file Kavita has at `path` is still `file`, as it was
    /// when opened: unchanged, and still the one the path leads to, so a
    /// directory on the way swapped for another is seen too.
    pub fn still(&self, path: &str, file: &OnDisk) -> bool {
        if let Some(hook) = &self.before_still.0 {
            hook();
        }
        file.unchanged() && self.file(path).is_ok_and(|now| now.seen == file.seen)
    }

    /// The file Kavita has at `path`, opened for reading.
    pub fn file(&self, path: &str) -> Result<OnDisk, Skipped> {
        let names = self.names(path)?;
        let (last, dirs) = names.split_last().expect("names are not empty");
        let dir = self.dir(dirs)?;
        let at = dir.as_ref().unwrap_or(&self.root);
        // Non-blocking, so that a pipe left where a file was does not hold
        // the open; it is then refused as not a regular file.
        let fd = rustix::fs::openat(
            at,
            *last,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(not_opened)?;
        let file = File::from(fd);
        let meta = file
            .metadata()
            .map_err(|e| Skipped::NotOpened(e.to_string()))?;
        if !meta.file_type().is_file() {
            return Err(Skipped::NotAFile);
        }
        // The mount's root is read-only; a file system mounted writable
        // under it is not read from. The flag is the mount's the file was
        // opened through, so a writable bind of the same file system is
        // seen too.
        if self.read_only && !read_only(&file) {
            return Err(Skipped::Writable);
        }
        Ok(OnDisk {
            seen: Seen::of(&meta),
            file: Arc::new(file),
        })
    }
}

fn not_opened(e: rustix::io::Errno) -> Skipped {
    Skipped::NotOpened(e.to_string())
}

/// Whether `path` is a whole path of plain names: every name between slashes
/// is one, none empty, `.` or `..`.
pub fn is_plain(path: &str) -> bool {
    under(Path::new("/"), path).is_ok()
}

/// The names of `path` under `root`, read from the text as it was given:
/// every name between slashes is a plain one, none empty, `.` or `..`, so
/// nothing is made normal by leaving something out. None for the root itself.
fn under<'p>(root: &Path, path: &'p str) -> Result<Vec<&'p OsStr>, Skipped> {
    let rest = path.strip_prefix('/').ok_or(Skipped::Outside)?;
    let mut parts = rest.split('/').filter(|_| !rest.is_empty()).map(OsStr::new);
    for part in root.components() {
        if let Component::Normal(name) = part
            && parts.next() != Some(name)
        {
            return Err(Skipped::Outside);
        }
    }
    let names: Vec<&OsStr> = parts.collect();
    let plain = |n: &&OsStr| !n.is_empty() && *n != "." && *n != "..";
    if !names.iter().all(plain) {
        return Err(Skipped::Outside);
    }
    Ok(names)
}

/// The path of `names` under `root`, as text.
fn joined(root: &Path, names: &[&OsStr]) -> Option<String> {
    let mut path = root.to_path_buf();
    path.extend(names);
    path.into_os_string().into_string().ok()
}

/// Whether `fd` is on a mount that is read-only.
fn read_only(fd: impl std::os::fd::AsFd) -> bool {
    rustix::fs::fstatvfs(fd).is_ok_and(|v| v.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY))
}

/// What is noted of a file when it is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    inode: u64,
    device: u64,
}

impl Seen {
    fn of(meta: &std::fs::Metadata) -> Seen {
        Seen {
            size: meta.size(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            // The change time moves with every write, and no one can set
            // it back, as one can the modification time.
            changed: (meta.ctime(), meta.ctime_nsec()),
            inode: meta.ino(),
            device: meta.dev(),
        }
    }
}

/// A chapter's file, open on the library's mount.
#[derive(Debug, Clone)]
pub struct OnDisk {
    file: Arc<File>,
    seen: Seen,
}

impl OnDisk {
    /// The file's size when it was opened.
    pub fn size(&self) -> u64 {
        self.seen.size
    }

    /// Whether the file is still as it was when opened.
    pub fn unchanged(&self) -> bool {
        self.file
            .metadata()
            .is_ok_and(|meta| Seen::of(&meta) == self.seen)
    }

    /// Bytes `start..end`, all of them, or an error.
    pub fn read(&self, start: u64, end: u64) -> std::io::Result<Vec<u8>> {
        let len = usize::try_from(end.saturating_sub(start))
            .map_err(|_| std::io::Error::other("a range too large"))?;
        let mut bytes = vec![0; len];
        self.file.read_exact_at(&mut bytes, start)?;
        Ok(bytes)
    }
}

impl Source for OnDisk {
    async fn read(&self, want: Want) -> Option<Got> {
        let total = self.seen.size;
        let (start, end) = match want {
            Want::Bytes(start, end) if start < end && end <= total => (start, end),
            Want::Last(n) if n > 0 => (total.saturating_sub(n), total),
            _ => return None,
        };
        let file = self.clone();
        let bytes = tokio::task::spawn_blocking(move || OnDisk::read(&file, start, end))
            .await
            .ok()?
            .ok()?;
        Some(Got { bytes, total })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk() -> (tempfile::TempDir, Disk) {
        let dir = tempfile::tempdir().unwrap();
        let books = dir.path().join("mount/Books");
        std::fs::create_dir_all(&books).unwrap();
        std::fs::write(books.join("a.pdf"), b"0123456789").unwrap();
        let disk = Disk::open_writable(&dir.path().join("mount"), Path::new("/media")).unwrap();
        (dir, disk)
    }

    #[test]
    fn a_file_under_the_root_is_read() {
        let (_dir, disk) = disk();
        let file = disk.file("/media/Books/a.pdf").unwrap();
        assert_eq!(file.size(), 10);
        assert_eq!(file.read(2, 5).unwrap(), b"234");
        assert!(file.unchanged());
    }

    #[test]
    fn a_path_outside_the_root_or_not_plain_names_is_refused() {
        let (dir, disk) = disk();
        std::fs::write(dir.path().join("secret"), b"x").unwrap();
        for path in [
            "/other/Books/a.pdf",
            "/mediaX/Books/a.pdf",
            "/media",
            "/media/",
            "/media/../secret",
            "/media/Books/../../secret",
            "media/Books/a.pdf",
            "Books/a.pdf",
            "/media/./Books/a.pdf",
            "/media//Books/a.pdf",
            "/media/Books/a.pdf/",
            "/media/Books/a.pdf/.",
            "//media/Books/a.pdf",
        ] {
            assert_eq!(disk.file(path).unwrap_err(), Skipped::Outside, "{path}");
        }
    }

    #[test]
    fn a_symbolic_link_anywhere_on_the_way_is_not_followed() {
        let (dir, disk) = disk();
        let mount = dir.path().join("mount");
        std::fs::write(dir.path().join("secret.pdf"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path(), mount.join("out")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.pdf"), mount.join("Books/b.pdf"))
            .unwrap();
        std::os::unix::fs::symlink(mount.join("Books/a.pdf"), mount.join("Books/c.pdf")).unwrap();
        for path in [
            "/media/out/secret.pdf",
            "/media/Books/b.pdf",
            // Even one that stays inside.
            "/media/Books/c.pdf",
        ] {
            assert!(
                matches!(disk.file(path), Err(Skipped::NotOpened(_))),
                "{path}"
            );
        }
    }

    #[test]
    fn only_a_regular_file_is_taken() {
        let (dir, disk) = disk();
        let mount = dir.path().join("mount");
        std::fs::create_dir(mount.join("Books/dir.pdf")).unwrap();
        rustix::fs::mknodat(
            rustix::fs::CWD,
            mount.join("Books/pipe.pdf"),
            rustix::fs::FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        assert_eq!(
            disk.file("/media/Books/dir.pdf").unwrap_err(),
            Skipped::NotAFile
        );
        assert_eq!(
            disk.file("/media/Books/pipe.pdf").unwrap_err(),
            Skipped::NotAFile
        );
        assert!(matches!(
            disk.file("/media/Books/none.pdf"),
            Err(Skipped::NotOpened(_))
        ));
    }

    #[test]
    fn a_file_written_to_or_replaced_since_it_was_opened_is_seen_changed() {
        let (dir, disk) = disk();
        let at = dir.path().join("mount/Books/a.pdf");
        let file = disk.file("/media/Books/a.pdf").unwrap();
        // The same size, and the modification time set back: the change
        // time still moves.
        let before = std::fs::metadata(&at).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let open = std::fs::OpenOptions::new().write(true).open(&at).unwrap();
        open.write_all_at(b"x", 0).unwrap();
        open.set_modified(before).unwrap();
        assert!(!file.unchanged());
        // Replaced by another under the same name: the one open loses its
        // name, which moves its change time, so it is seen changed too;
        // the next open is the new one.
        let file = disk.file("/media/Books/a.pdf").unwrap();
        assert!(file.unchanged());
        std::fs::write(dir.path().join("new"), b"abc").unwrap();
        std::fs::rename(dir.path().join("new"), &at).unwrap();
        assert!(!file.unchanged());
        assert_eq!(disk.file("/media/Books/a.pdf").unwrap().size(), 3);
    }

    #[test]
    fn a_directory_on_the_way_swapped_for_another_is_seen() {
        let (dir, disk) = disk();
        let mount = dir.path().join("mount");
        let file = disk.file("/media/Books/a.pdf").unwrap();
        assert!(disk.still("/media/Books/a.pdf", &file));
        // The open file is untouched; the path now leads elsewhere.
        std::fs::rename(mount.join("Books"), mount.join("Old")).unwrap();
        std::fs::create_dir(mount.join("Books")).unwrap();
        std::fs::write(mount.join("Books/a.pdf"), b"0123456789").unwrap();
        assert!(file.unchanged());
        assert!(!disk.still("/media/Books/a.pdf", &file));
    }

    #[test]
    fn a_mount_that_is_not_read_only_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let e = Disk::open(dir.path(), Path::new("/media")).unwrap_err();
        assert!(e.contains("not mounted read-only"), "{e}");
        let disk = Disk::open_writable(dir.path(), Path::new("/media")).unwrap();
        assert!(!read_only(&disk.root));
        // Were the root read-only, a file on a writable mount under it is
        // not taken.
        std::fs::write(dir.path().join("a.pdf"), b"x").unwrap();
        let strict = Disk {
            read_only: true,
            ..disk
        };
        assert_eq!(strict.file("/media/a.pdf").unwrap_err(), Skipped::Writable);
    }

    /// On real mounts, which a test cannot make: run in a container with
    /// `/ro` mounted read-only, holding `a.pdf`, and `/ro/rw` mounted
    /// writable under it, holding `b.pdf`.
    #[test]
    #[ignore]
    fn on_a_real_read_only_mount_a_writable_one_under_it_is_not_read() {
        let disk = Disk::open(Path::new("/ro"), Path::new("/media")).unwrap();
        assert_eq!(disk.file("/media/a.pdf").unwrap().size(), 10);
        assert_eq!(disk.file("/media/rw/b.pdf").unwrap_err(), Skipped::Writable);
        assert!(Disk::open(Path::new("/ro/rw"), Path::new("/media")).is_err());
    }

    #[tokio::test]
    async fn read_by_range_as_a_source() {
        let (_dir, disk) = disk();
        let file = disk.file("/media/Books/a.pdf").unwrap();
        let got = Source::read(&file, Want::Last(4)).await.unwrap();
        assert_eq!((got.bytes, got.total), (b"6789".to_vec(), 10));
        let got = Source::read(&file, Want::Bytes(0, 3)).await.unwrap();
        assert_eq!(got.bytes, b"012");
        assert!(Source::read(&file, Want::Bytes(5, 11)).await.is_none());
        assert!(Source::read(&file, Want::Bytes(5, 5)).await.is_none());
    }
}
