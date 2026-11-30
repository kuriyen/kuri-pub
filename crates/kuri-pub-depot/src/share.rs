//! The share a depot delivers into: a directory on the depot's own machine
//! that other machines read over the network, such as a NAS's SMB share
//! that a PC's mod manager is pointed at.
//!
//! ```text
//! <share>/<kind>/…            what `deliver` placed; see kuri_pub::methods::Layout
//! <share>/.kuri-pub/tmp/      copies in progress; emptied at start
//! <share>/.kuri-pub/lock      held while a depot has the share open
//! ```
//!
//! A file appears under its name only once it is complete, checked and on
//! disk: it is copied into `.kuri-pub/tmp/` while being hashed, synced, then
//! given its name by a hard link, which fails rather than replace whatever is
//! already there, and the directory it landed in is synced. On a filesystem
//! that makes no hard links (FAT, exFAT), the copy is renamed into place once
//! nothing is seen there; a rename replaces, so something put there between
//! that look and the rename would be lost. There, never replacing is best
//! effort. `tmp/` is inside
//! the share so the link never crosses a filesystem. A kind never starts with
//! a dot, so `.kuri-pub` is never a kind's directory.
//!
//! What the depot creates in the share takes the share's own permissions:
//! a directory the mode of the share's top directory, a file the same
//! without execute. They are set on each one, not left to the depot's umask,
//! which covers its store and index as well and so stays closed.
//!
//! Nothing outside the share is written. A path is checked again by the
//! contract's rule before it is used, so it is relative and has no `..`; and
//! a symbolic link found in the share where a directory or a file is to go is
//! reported as something else being there, never followed. That holds for the
//! share as it was when looked at: a directory swapped for a link between the
//! look and the write would be followed. Whoever can do that can already
//! change every file delivered, so the share's writers are trusted that far.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kuri_pub::names::check_path;
use kuri_pub::{Code, Digest, Fault};
use sha2::{Digest as _, Sha256};

use crate::store::sync_dir;

/// The directory the depot keeps its own files in, at the top of the share.
pub const OWN: &str = ".kuri-pub";

/// The buffer a file is copied and hashed through.
const COPY_BUFFER: usize = 64 * 1024;

/// A share a depot delivers into.
#[derive(Debug)]
pub struct Share {
    root: PathBuf,
    modes: Modes,
    next_tmp: AtomicU64,
    /// Held while the share is open; the lock goes with it.
    _lock: File,
}

/// What the share holds where a file is to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing yet.
    Absent,
    /// The file, with the same content.
    Same,
    /// Something else, and what, for people.
    Other(String),
}

impl Share {
    /// Opens the share at `root`, which must exist: a share that is not
    /// mounted must not turn into a directory on the depot's own disk. Takes
    /// the share's lock and removes what an earlier run left in its `tmp/`.
    pub fn open(root: &Path) -> io::Result<Share> {
        let root = fs::canonicalize(root)?;
        let meta = fs::metadata(&root)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("{} is not a directory", root.display()),
            ));
        }
        let modes = Modes::of(&meta);
        let own = root.join(OWN);
        match fs::symlink_metadata(&own) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} is not a directory", own.display()),
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&own)?,
            Err(e) => return Err(e),
        }
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(own.join("lock"))?;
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
        // Only now, holding the lock: nobody else is copying into tmp/.
        let tmp = own.join("tmp");
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?;
        }
        fs::create_dir(&tmp)?;
        sync_dir(&own)?;
        Ok(Share {
            root,
            modes,
            next_tmp: AtomicU64::new(0),
            _lock: lock,
        })
    }

    /// The share's directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The segments of `rel`, once it passes the contract's path rule.
    fn segments<'a>(&self, rel: &'a str) -> Result<Vec<&'a str>, Fault> {
        check_path(rel)
            .map_err(|why| Fault::new(Code::BadName, format!("not a place in the share: {why}")))?;
        Ok(rel.split('/').collect())
    }

    /// What the share holds at `rel`, compared with a file of `size` bytes
    /// hashing to `digest`. A file of the same size is hashed to tell.
    pub fn look(&self, rel: &str, digest: &Digest, size: u64) -> Result<Found, Fault> {
        let segments = self.segments(rel)?;
        let mut at = self.root.clone();
        for (i, segment) in segments.iter().enumerate() {
            at.push(segment);
            let shown = segments[..=i].join("/");
            let meta = match fs::symlink_metadata(&at) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let parent = at.parent().expect("a segment has its directory");
                    let twin = case_twin(parent, segment).map_err(|e| storage(&shown, e))?;
                    return Ok(match twin {
                        None => Found::Absent,
                        Some(twin) => {
                            let mut held = segments[..i].to_vec();
                            held.push(&twin);
                            Found::Other(format!(
                                "{shown} would be {} on Windows, which the share holds",
                                held.join("/")
                            ))
                        }
                    });
                }
                Err(e) => return Err(storage(&shown, e)),
            };
            if meta.file_type().is_symlink() {
                return Ok(Found::Other(format!("{shown} is a symbolic link")));
            }
            if i + 1 < segments.len() {
                if !meta.is_dir() {
                    return Ok(Found::Other(format!("{shown} is not a directory")));
                }
                continue;
            }
            if !meta.is_file() {
                return Ok(Found::Other(format!("{shown} is not a file")));
            }
            if meta.len() != size {
                return Ok(Found::Other(format!(
                    "{shown} holds other content ({} bytes, not {size})",
                    meta.len()
                )));
            }
            let file = File::open(&at).map_err(|e| storage(&shown, e))?;
            let (actual, _) = hash(file, None).map_err(|e| storage(&shown, e))?;
            return Ok(if actual == *digest {
                Found::Same
            } else {
                Found::Other(format!("{shown} holds other content"))
            });
        }
        unreachable!("a checked path has a segment")
    }

    /// Copies `blob`, which must be `size` bytes hashing to `digest`, to
    /// `rel`, creating the directories on the way. `Ok(true)` when it was
    /// written now, `Ok(false)` when the same file was already there. Anything
    /// else there is `conflict`, and is left as it is.
    pub fn place(&self, rel: &str, blob: File, digest: &Digest, size: u64) -> Result<bool, Fault> {
        let segments = self.segments(rel)?;
        let (file_name, dirs) = segments.split_last().expect("a checked path has a segment");
        let mut dir = self.root.clone();
        for (i, segment) in dirs.iter().enumerate() {
            let parent = dir.clone();
            dir.push(segment);
            let shown = dirs[..=i].join("/");
            match fs::create_dir(&dir) {
                Ok(()) => self
                    .modes
                    .dir(&dir)
                    .and_then(|()| sync_dir(&parent))
                    .map_err(|e| storage(&shown, e))?,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(storage(&shown, e)),
            }
            // Whoever made it, it must be a directory and not a link to one:
            // `symlink_metadata` does not follow a link, so a link is never a
            // directory here.
            let meta = fs::symlink_metadata(&dir).map_err(|e| storage(&shown, e))?;
            if !meta.is_dir() {
                return Err(Fault::new(
                    Code::Conflict,
                    format!("{shown} is not a directory"),
                ));
            }
        }
        let dest = dir.join(file_name);

        let n = self.next_tmp.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join(OWN)
            .join("tmp")
            .join(format!("{}-{n}", std::process::id()));
        let _guard = TmpGuard(tmp.clone());
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| storage(rel, e))?;
        let (actual, len) = hash(blob, Some(&mut out)).map_err(|e| storage(rel, e))?;
        if len != size || actual != *digest {
            return Err(Fault::new(
                Code::DigestMismatch,
                format!(
                    "the store's blob {digest} for {rel} is {len} bytes hashing to {actual}, \
                     not {size} bytes"
                ),
            ));
        }
        self.modes.file(&out).map_err(|e| storage(rel, e))?;
        out.sync_all().map_err(|e| storage(rel, e))?;
        drop(out);

        // A hard link fails if the name is taken, so whatever appeared there
        // since `look` is never replaced.
        match fs::hard_link(&tmp, &dest) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return match self.look(rel, digest, size)? {
                    Found::Same => Ok(false),
                    Found::Other(why) => Err(Fault::new(Code::Conflict, why)),
                    Found::Absent => Err(storage(rel, e)),
                };
            }
            // A filesystem without hard links: rename, which replaces, so
            // only once nothing is there. Any other failure is reported.
            Err(e) if no_hard_links(&e) => match fs::symlink_metadata(&dest) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::rename(&tmp, &dest).map_err(|e| storage(rel, e))?
                }
                _ => {
                    return match self.look(rel, digest, size)? {
                        Found::Same => Ok(false),
                        Found::Other(why) => Err(Fault::new(Code::Conflict, why)),
                        Found::Absent => Err(Fault::new(
                            Code::Storage,
                            format!("{rel} could not be placed"),
                        )),
                    };
                }
            },
            Err(e) => return Err(storage(rel, e)),
        }
        sync_dir(&dir).map_err(|e| storage(rel, e))?;
        Ok(true)
    }
}

/// The permissions of what the depot creates in a share, taken from the
/// share's top directory: its permission bits and set-group-ID bit for a
/// directory, the permission bits without execute for a file.
#[derive(Debug, Clone, Copy)]
struct Modes {
    #[cfg(unix)]
    dir: u32,
}

impl Modes {
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn of(root: &fs::Metadata) -> Modes {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            Modes {
                dir: root.permissions().mode() & 0o2777,
            }
        }
        #[cfg(not(unix))]
        Modes {}
    }

    /// Sets a directory the depot has just created.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn dir(&self, dir: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(self.dir))?;
        }
        Ok(())
    }

    /// Sets a file the depot has just written.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn file(&self, file: &File) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(self.dir & 0o666))?;
        }
        Ok(())
    }
}

/// The name in `dir` that differs from `name` only in case, if there is one.
/// Windows would show the two as one, and a PC reads the share from Windows.
/// Case is folded as the contract folds it (see `check_paths_together`).
fn case_twin(dir: &Path, name: &str) -> io::Result<Option<String>> {
    let folded = name.to_lowercase();
    for entry in fs::read_dir(dir)? {
        let held = entry?.file_name();
        let held = held.to_string_lossy();
        if held != name && held.to_lowercase() == folded {
            return Ok(Some(held.into_owned()));
        }
    }
    Ok(None)
}

/// Whether `e`, from `hard_link`, says that the filesystem makes no hard
/// links at all (FAT and exFAT, some network and FUSE mounts), the one case
/// in which the copy is renamed into place instead. A refused permission, a
/// full disk or an I/O error is not that case. Linux says it with `EPERM`,
/// which Rust gives the same kind as `EACCES`, so the number decides.
fn no_hard_links(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        // EOPNOTSUPP and ENOTSUP are one number on Linux, two on macOS.
        e.raw_os_error().is_some_and(|n| {
            [libc::EPERM, libc::EOPNOTSUPP, libc::ENOTSUP, libc::ENOSYS].contains(&n)
        })
    }
    #[cfg(windows)]
    {
        // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED.
        matches!(e.raw_os_error(), Some(1 | 50))
    }
    #[cfg(not(any(unix, windows)))]
    {
        e.kind() == io::ErrorKind::Unsupported
    }
}

/// Hashes what `from` holds to its end, writing it to `to` as well if given.
/// Returns the digest and the length.
fn hash(mut from: File, mut to: Option<&mut File>) -> io::Result<(Digest, u64)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_BUFFER];
    let mut len = 0u64;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        if let Some(to) = to.as_deref_mut() {
            to.write_all(&buf[..n])?;
        }
        len += n as u64;
    }
    Ok((Digest::from_sha256(hasher.finalize().into()), len))
}

/// A storage fault naming the place in the share, never the share's own path
/// on the depot's machine.
fn storage(rel: &str, e: io::Error) -> Fault {
    Fault::new(Code::Storage, format!("{rel} in the share: {e}"))
}

/// Removes a copy's temporary file however the copy ends: once its content
/// is linked into place the temporary name is not needed either.
struct TmpGuard(PathBuf);

impl Drop for TmpGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(dir: &Path, bytes: &[u8]) -> File {
        let path = dir.join(format!("blob-{}", Digest::sha256(bytes).hex()));
        fs::write(&path, bytes).unwrap();
        File::open(path).unwrap()
    }

    fn tmp_is_empty(share: &Share) -> bool {
        fs::read_dir(share.root().join(OWN).join("tmp"))
            .unwrap()
            .next()
            .is_none()
    }

    #[test]
    fn the_share_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("not-mounted");
        Share::open(&absent).unwrap_err();
        assert!(!absent.exists());
        let file = dir.path().join("file");
        fs::write(&file, b"").unwrap();
        Share::open(&file).unwrap_err();
    }

    #[test]
    fn one_depot_per_share_and_tmp_emptied_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        let left = dir.path().join(OWN).join("tmp").join("left");
        fs::write(&left, b"x").unwrap();
        let e = Share::open(dir.path()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ResourceBusy);
        assert!(left.exists());
        drop(share);
        Share::open(dir.path()).unwrap();
        assert!(!left.exists());
    }

    #[test]
    fn place_then_look() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        let d = Digest::sha256(b"hello");
        assert_eq!(share.look("a/b/c.txt", &d, 5).unwrap(), Found::Absent);
        assert!(
            share
                .place("a/b/c.txt", blob(blobs.path(), b"hello"), &d, 5)
                .unwrap()
        );
        assert_eq!(fs::read(dir.path().join("a/b/c.txt")).unwrap(), b"hello");
        assert_eq!(share.look("a/b/c.txt", &d, 5).unwrap(), Found::Same);
        // Placing it again finds it there and writes nothing.
        assert!(
            !share
                .place("a/b/c.txt", blob(blobs.path(), b"hello"), &d, 5)
                .unwrap()
        );
        assert!(tmp_is_empty(&share));
    }

    #[test]
    fn other_content_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        fs::write(dir.path().join("x"), b"other").unwrap();
        let d = Digest::sha256(b"mine!");
        // Same size, other bytes: only hashing tells.
        assert!(matches!(share.look("x", &d, 5).unwrap(), Found::Other(_)));
        let f = share
            .place("x", blob(blobs.path(), b"mine!"), &d, 5)
            .unwrap_err();
        assert_eq!(f.code, Code::Conflict);
        assert_eq!(fs::read(dir.path().join("x")).unwrap(), b"other");
        // A file where a directory is to go.
        let f = share
            .place("x/y", blob(blobs.path(), b"mine!"), &d, 5)
            .unwrap_err();
        assert_eq!(f.code, Code::Conflict);
        assert!(matches!(share.look("x/y", &d, 5).unwrap(), Found::Other(_)));
        // A directory where a file is to go.
        fs::create_dir(dir.path().join("d")).unwrap();
        assert!(matches!(share.look("d", &d, 5).unwrap(), Found::Other(_)));
        assert!(tmp_is_empty(&share));
    }

    #[test]
    fn a_blob_that_does_not_match_is_not_placed() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        let d = Digest::sha256(b"right");
        let f = share
            .place("f", blob(blobs.path(), b"wrong"), &d, 5)
            .unwrap_err();
        assert_eq!(f.code, Code::DigestMismatch);
        let f = share
            .place("f", blob(blobs.path(), b"righ"), &d, 5)
            .unwrap_err();
        assert_eq!(f.code, Code::DigestMismatch);
        assert!(!dir.path().join("f").exists());
        assert!(tmp_is_empty(&share));
    }

    #[test]
    fn a_path_that_could_leave_the_share_is_refused() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("share");
        fs::create_dir(&root).unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(&root).unwrap();
        let d = Digest::sha256(b"x");
        for rel in [
            "../escape",
            "a/../../escape",
            "/tmp/escape",
            "./escape",
            "a//b",
            r"..\escape",
            "C:escape",
            "",
        ] {
            let f = share
                .place(rel, blob(blobs.path(), b"x"), &d, 1)
                .unwrap_err();
            assert_eq!(f.code, Code::BadName, "{rel:?}");
            assert_eq!(share.look(rel, &d, 1).unwrap_err().code, Code::BadName);
        }
        let names: Vec<_> = fs::read_dir(outer.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["share"]);
    }

    #[cfg(unix)]
    #[test]
    fn what_is_delivered_takes_the_share_s_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let blobs = tempfile::tempdir().unwrap();
        // Wider and narrower than the umask tests run with (022).
        for (top, dir, file) in [(0o777, 0o777, 0o666), (0o2750, 0o2750, 0o640)] {
            let root = tempfile::tempdir().unwrap();
            fs::set_permissions(root.path(), fs::Permissions::from_mode(top)).unwrap();
            fs::create_dir(root.path().join("held")).unwrap();
            let before = mode(&root.path().join("held"));
            let share = Share::open(root.path()).unwrap();
            let d = Digest::sha256(b"x");
            share
                .place("a/b/x", blob(blobs.path(), b"x"), &d, 1)
                .unwrap();
            share
                .place("held/x", blob(blobs.path(), b"x"), &d, 1)
                .unwrap();
            assert_eq!(mode(&root.path().join("a")), dir, "{top:o}");
            assert_eq!(mode(&root.path().join("a/b")), dir, "{top:o}");
            assert_eq!(mode(&root.path().join("a/b/x")), file, "{top:o}");
            assert_eq!(mode(&root.path().join("held/x")), file, "{top:o}");
            // A directory the depot did not make is left as it was.
            assert_eq!(mode(&root.path().join("held")), before, "{top:o}");
        }
    }

    #[test]
    fn a_name_the_share_holds_in_another_case_is_another_thing() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        fs::create_dir_all(dir.path().join("mod/Textures")).unwrap();
        fs::write(dir.path().join("mod/Textures/a.dds"), b"a").unwrap();
        let d = Digest::sha256(b"b");
        // A directory segment.
        match share.look("mod/textures/b.dds", &d, 1).unwrap() {
            Found::Other(why) => assert!(why.contains("mod/Textures"), "{why}"),
            other => panic!("{other:?}"),
        }
        // A file name.
        match share.look("mod/Textures/A.dds", &d, 1).unwrap() {
            Found::Other(why) => assert!(why.contains("mod/Textures/a.dds"), "{why}"),
            other => panic!("{other:?}"),
        }
        // The same case is where it was, and a name of its own is free.
        assert!(matches!(
            share.look("mod/Textures/a.dds", &d, 1).unwrap(),
            Found::Other(_)
        ));
        assert_eq!(
            share.look("mod/Textures/b.dds", &d, 1).unwrap(),
            Found::Absent
        );
        assert_eq!(
            share.look("mod/Meshes/b.nif", &d, 1).unwrap(),
            Found::Absent
        );
        assert!(
            share
                .place("mod/Textures/b.dds", blob(blobs.path(), b"b"), &d, 1)
                .unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_a_filesystem_without_hard_links_is_renamed_into() {
        for code in [libc::EPERM, libc::EOPNOTSUPP, libc::ENOSYS] {
            assert!(no_hard_links(&io::Error::from_raw_os_error(code)), "{code}");
        }
        for code in [
            libc::EACCES,
            libc::ENOSPC,
            libc::EIO,
            libc::EROFS,
            libc::EDQUOT,
            libc::EXDEV,
        ] {
            assert!(
                !no_hard_links(&io::Error::from_raw_os_error(code)),
                "{code}"
            );
        }
        assert!(!no_hard_links(&io::Error::other("no number")));
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_in_the_share_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let blobs = tempfile::tempdir().unwrap();
        let share = Share::open(dir.path()).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("mod")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("f"), dir.path().join("f")).unwrap();
        let d = Digest::sha256(b"x");
        for rel in ["mod/x", "mod/a/x", "f"] {
            let f = share
                .place(rel, blob(blobs.path(), b"x"), &d, 1)
                .unwrap_err();
            assert_eq!(f.code, Code::Conflict, "{rel}");
            assert!(f.detail.contains("not a directory") || f.detail.contains("link"));
            assert!(matches!(share.look(rel, &d, 1).unwrap(), Found::Other(_)));
        }
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }
}
