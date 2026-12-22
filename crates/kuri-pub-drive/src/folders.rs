//! The places' folders, opened once and seen to be apart before anything is
//! served (docs/drive.md, "Books stay with the library").
//!
//! No place may be, hold or be inside a folder the library serves, the
//! drive's own state, or another place. Paths alone do not show that: one
//! folder has several through a link, through a mount of a part of a disk
//! (`mount --bind`, which is what a container's volume is), or in another
//! case on a file system that takes `Books` for `books`. So a folder is
//! opened, and known by
//! - where it is on its own file system, as `/proc/self/mountinfo` says,
//!   and where every file system mounted inside it comes from;
//! - which folder it is, by device and inode, and those above it.
//!
//! Where that does not tell whether two folders meet, the drive does not
//! start: a union of disks (mergerfs, overlayfs) and a network share of this
//! same machine show a folder that is somewhere else as well, and say
//! nothing of it. What is opened here is what the drive serves from then on,
//! so a link or a mount changed afterwards leads it nowhere else.

use std::ffi::OsString;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, Mode, OFlags};
use rustix::io::Errno;

use crate::config::{Config, Folder};
use crate::fs;

/// The file systems that hold their files themselves, on a disk of this
/// machine or in its memory: what is on one of them is on no other. Of any
/// other kind that is not known.
#[rustfmt::skip]
const OWN: [&[u8]; 24] = [
    b"bcachefs", b"btrfs", b"exfat", b"ext2", b"ext3", b"ext4", b"f2fs", b"fuseblk",
    b"hfsplus", b"iso9660", b"jfs", b"msdos", b"nilfs2", b"ntfs", b"ntfs3", b"ramfs",
    b"reiserfs", b"squashfs", b"tmpfs", b"ubifs", b"udf", b"vfat", b"xfs", b"zfs",
];

/// The file systems on which the drive makes no change: another machine's,
/// whose files change with this one told late or not at all, and FAT, which
/// keeps no inode, and a file's time to two seconds, so that a change to it
/// may go unseen. Some of them take a rename that replaces nothing, so they
/// are known by name.
#[rustfmt::skip]
const NOT_CHANGED: [&[u8]; 15] = [
    b"9p", b"afs", b"ceph", b"cifs", b"exfat", b"fuse.glusterfs", b"fuse.rclone",
    b"fuse.sshfs", b"msdos", b"nfs", b"nfs4", b"smb3", b"vboxsf", b"vfat", b"virtiofs",
];

/// Opens the folder of each of `config`'s places, in their order (for a
/// place with `{person}`, the one that holds them), or says which two
/// folders meet.
pub(crate) fn open(config: &Config) -> Result<Vec<OwnedFd>, String> {
    let at = "/proc/self/mountinfo";
    let text = std::fs::read(at).map_err(|e| {
        format!("{at}: {e}: the drive needs /proc to see where the folders it serves are")
    })?;
    let mounts = Mounts::parse(&text).map_err(|e| format!("{at}: {e}"))?;
    open_among(config, &mounts)
}

fn open_among(config: &Config, mounts: &Mounts) -> Result<Vec<OwnedFd>, String> {
    // Only looked at, which takes no right to read what is in them.
    let look = |path: &Path, what: &str| {
        let what = format!("{what} {}", path.display());
        Found::open(path, &what, OFlags::PATH, mounts).map(|found| (what, found))
    };
    let library = (config.library.iter())
        .map(|path| look(path, "the library's"))
        .collect::<Result<Vec<_>, _>>()?;
    let state = [look(&config.state, "the drive's own state")?];
    let mut places: Vec<(String, Found)> = Vec::new();
    for place in &config.places {
        let (Folder::Shared(path) | Folder::PerPerson(path)) = &place.folder;
        let what = format!("place {:?}", place.name);
        let found = Found::open(path, &what, OFlags::RDONLY, mounts)?;
        if !place.is_only_read() && NOT_CHANGED.contains(&&found.kind[..]) {
            return Err(format!(
                "{what}: {} is on {}, where no change can be made safely: the drive runs on \
                 the machine that stores the files, on a file system of its own disks",
                path.display(),
                String::from_utf8_lossy(&found.kind)
            ));
        }
        let apart = |others: &[(String, Found)], why: &str| {
            others
                .iter()
                .try_for_each(|(other, there)| match there.meets(&found) {
                    Some(false) => Ok(()),
                    Some(true) => Err(format!(
                        "{what}: its folder is, holds or is inside {other}: {why}"
                    )),
                    None => Err(format!(
                        "{what}: the drive cannot tell whether its folder is, holds or is \
                         inside {other}: one of the two is on a mount that does not say \
                         where its files are (a network share, a union of disks, the root \
                         of a chroot). docs/drive.md, \"How folders are told apart\", says \
                         what to do"
                    )),
                })
        };
        apart(&places, "a file would be under two rules")?;
        apart(
            &library,
            "books are read through the library, which alone keeps a book from a minor by \
             its age rating",
        )?;
        apart(&state, "whoever reads its key can pass for the drive")?;
        places.push((what, found));
    }
    Ok(places.into_iter().map(|(_, found)| found.fd).collect())
}

/// Keeps the folder `fd` for this drive alone, for as long as it is open:
/// another drive would take what this one has on its way in for left over,
/// and clear it. `busy` is what is said if one has it.
pub(crate) fn hold(fd: impl AsFd, busy: &str) -> Result<(), String> {
    match rustix::fs::flock(fd, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(Errno::WOULDBLOCK) => Err(busy.into()),
        Err(e) => Err(format!("its folder cannot be locked: {e}")),
    }
}

/// A folder, opened, and where it is.
struct Found {
    fd: OwnedFd,
    /// The device and inode of it and of every folder above it, its own
    /// first.
    up: Vec<(u64, u64)>,
    /// Where it is on its file system, first, then where whatever is mounted
    /// inside it comes from.
    holds: Vec<At>,
    /// The kind of file system it is on, empty if that is not shown.
    kind: Vec<u8>,
}

impl Found {
    fn open(path: &Path, what: &str, how: OFlags, mounts: &Mounts) -> Result<Found, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{what}: {}: {e}", path.display());
        let how = how | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let fd = rustix::fs::open(path, how, Mode::empty()).map_err(|e| match e {
            Errno::NOTDIR => failed(&"not a folder"),
            e => failed(&e),
        })?;
        let real = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
            .map_err(|e| failed(&e))?;
        let own = rustix::fs::fstat(&fd).map_err(|e| failed(&e))?;
        let mut up = vec![fs::id_of(&own)];
        for above in real.ancestors().skip(1) {
            up.push(fs::id_of(&rustix::fs::stat(above).map_err(|e| failed(&e))?));
        }
        let on = mounts.of(&real);
        let here = on.and_then(|on| on.below(&real)).unwrap_or(At {
            device: (rustix::fs::major(own.st_dev), rustix::fs::minor(own.st_dev)),
            path: None,
            own: true,
        });
        Ok(Found {
            fd,
            up,
            holds: std::iter::once(here).chain(mounts.inside(&real)).collect(),
            kind: on.map(|on| on.kind.clone()).unwrap_or_default(),
        })
    }

    /// Whether one of the two is, holds or is inside the other; `None` if
    /// that cannot be told.
    fn meets(&self, other: &Found) -> Option<bool> {
        if self.up.contains(&other.up[0]) || other.up.contains(&self.up[0]) {
            return Some(true);
        }
        let mut told = Some(false);
        for a in &self.holds {
            for b in &other.holds {
                match a.meets(b) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => told = None,
                }
            }
        }
        told
    }
}

/// A folder on a file system.
#[derive(Debug, Clone, PartialEq, Eq)]
struct At {
    /// Which file system, by its device's two numbers.
    device: (u32, u32),
    /// The folder's path there; `None` on a mount this process is not shown,
    /// as it is not the one under its root when that is a chroot's.
    path: Option<PathBuf>,
    /// Whether it is one of [`OWN`].
    own: bool,
}

impl At {
    /// Whether one of the two is, holds or is inside the other; `None` if
    /// that cannot be told.
    fn meets(&self, other: &At) -> Option<bool> {
        match (&self.path, &other.path) {
            (Some(a), Some(b)) if self.device == other.device => {
                Some(a.starts_with(b) || b.starts_with(a))
            }
            (Some(_), Some(_)) => (self.own && other.own).then_some(false),
            // Both on the one mount not shown: their inodes, and those above
            // them, say it.
            (None, None) => Some(false),
            // Two disks are two file systems. A device that is no disk's
            // (0:n) may be a part of one: a subvolume of btrfs has its own.
            _ => {
                let disks = self.device.0 != 0 && other.device.0 != 0;
                (disks && self.device != other.device).then_some(false)
            }
        }
    }
}

/// One line of `/proc/self/mountinfo` (proc(5)): a folder of a file system,
/// and where it is mounted.
#[derive(Debug)]
struct Mount {
    id: u32,
    /// The mount `at` is on.
    parent: u32,
    device: (u32, u32),
    /// The folder, by its path on the file system.
    folder: PathBuf,
    at: PathBuf,
    /// The kind of file system.
    kind: Vec<u8>,
}

impl Mount {
    fn parse(line: &[u8]) -> Option<Mount> {
        fn number(word: &[u8]) -> Option<u32> {
            std::str::from_utf8(word).ok()?.parse().ok()
        }
        let mut words = line.split(|b| *b == b' ').filter(|word| !word.is_empty());
        let id = number(words.next()?)?;
        let parent = number(words.next()?)?;
        let device = words.next()?;
        let colon = device.iter().position(|b| *b == b':')?;
        let folder = unescaped(words.next()?);
        let at = Some(unescaped(words.next()?)).filter(|at| at.is_absolute())?;
        // Its options, and any number of other words up to a lone `-`.
        words.find(|word| *word == b"-")?;
        Some(Mount {
            id,
            parent,
            device: (number(&device[..colon])?, number(&device[colon + 1..])?),
            folder,
            at,
            kind: words.next()?.to_vec(),
        })
    }

    /// Where on the file system the folder at `path` is, if that is below the
    /// mount.
    fn below(&self, path: &Path) -> Option<At> {
        Some(At {
            device: self.device,
            path: Some(self.folder.join(path.strip_prefix(&self.at).ok()?)),
            own: OWN.contains(&&self.kind[..]),
        })
    }
}

/// What is mounted where, as this process sees it.
#[derive(Debug)]
struct Mounts(Vec<Mount>);

impl Mounts {
    /// Reads `/proc/self/mountinfo`'s text.
    fn parse(text: &[u8]) -> Result<Mounts, String> {
        text.split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                Mount::parse(line).ok_or_else(|| {
                    format!("a line not understood: {}", String::from_utf8_lossy(line))
                })
            })
            .collect::<Result<_, _>>()
            .map(Mounts)
    }

    /// Where whatever is mounted inside the folder at `path` comes from.
    fn inside(&self, path: &Path) -> impl Iterator<Item = At> {
        self.0
            .iter()
            .filter(move |m| m.at != path && m.at.starts_with(path))
            .filter_map(|m| m.below(&m.at))
    }

    /// The mount the folder at `path` is on: found by going down from the
    /// root, into each mount met on the way, the one on top where one covers
    /// another. `None` if it is on none of them.
    fn of(&self, path: &Path) -> Option<&Mount> {
        let mut on: Option<&Mount> = None;
        let mut way: Vec<&Path> = path.ancestors().collect();
        way.reverse();
        for at in way {
            while let Some(next) = self.0.iter().find(|m| m.at == at && self.is_next(m, on)) {
                on = Some(next);
            }
        }
        on
    }

    /// Whether `mount` is on the mount `on`; on none, whether it is the
    /// first of all: on one not shown, or, as Linux 3.10 shows the first,
    /// on itself.
    fn is_next(&self, mount: &Mount, on: Option<&Mount>) -> bool {
        match on {
            Some(on) => mount.parent == on.id && mount.id != on.id,
            None => mount.parent == mount.id || self.0.iter().all(|m| m.id != mount.parent),
        }
    }
}

/// A path as mountinfo writes it, a space, a tab, a line end and a backslash
/// each as `\` and three octal digits.
fn unescaped(word: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(word.len());
    let mut rest = word;
    while let [first, tail @ ..] = rest {
        let octal = |d: &u8| (b'0'..=b'7').contains(d).then(|| u32::from(d - b'0'));
        if let (b'\\', [a, b, c, after @ ..]) = (first, tail)
            && let (Some(a), Some(b), Some(c)) = (octal(a), octal(b), octal(c))
            && let Ok(byte) = u8::try_from(a * 64 + b * 8 + c)
        {
            out.push(byte);
            rest = after;
        } else {
            out.push(*first);
            rest = tail;
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A tree on disk: the library, the drive's state, and folders to make
    /// places of.
    fn disk() -> (tempfile::TempDir, String) {
        let root = tempfile::tempdir().unwrap();
        for dir in ["books/kids", "home", "family", "films", "state"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        let r = root.path().canonicalize().unwrap().display().to_string();
        (root, r)
    }

    fn config(r: &str, places: &str) -> Config {
        Config::parse(&format!(
            "state = \"{r}/state\"\nlibrary = [\"{r}/books\"]\n{places}"
        ))
        .unwrap()
    }

    fn on_disk(r: &str, places: &str) -> Result<(), String> {
        open(&config(r, places)).map(drop)
    }

    fn place(r: &str, path: &str, read: &str) -> String {
        format!("[[place]]\nname = \"B\"\npath = \"{r}{path}\"\nread = {read}\n")
    }

    #[test]
    fn no_place_meets_the_library_whoever_reads_it() {
        let (_root, r) = disk();
        for (path, read) in [
            // Even for adults alone: books are read through the library.
            ("/books", "\"adults\""),
            ("/books", "[\"ana\"]"),
            ("/books", "\"everyone\""),
            ("/books/kids", "\"everyone\""),
            // A place that holds the library holds its books too.
            ("", "\"adults\""),
        ] {
            let e = on_disk(&r, &place(&r, path, read)).unwrap_err();
            assert!(e.contains("age rating"), "{path} {read}: {e}");
        }
        let e = on_disk(
            &r,
            &format!(
                "[[place]]\nname = \"M\"\npath = \"{r}/books/{{person}}\"\nwrite = \"self\"\n"
            ),
        )
        .unwrap_err();
        assert!(e.contains("age rating"), "{e}");
        assert_eq!(on_disk(&r, &place(&r, "/films", "\"adults\"")), Ok(()));
    }

    #[test]
    fn a_link_to_the_library_is_the_library() {
        let (root, r) = disk();
        symlink(root.path().join("books"), root.path().join("shelf")).unwrap();
        let e = on_disk(&r, &place(&r, "/shelf", "\"everyone\"")).unwrap_err();
        assert!(e.contains("age rating"), "{e}");
    }

    /// What a container's volumes are: the same folder under two paths that
    /// have nothing to do with each other. Said here, not mounted, since
    /// that takes rights a test has not.
    #[test]
    fn a_mount_of_the_library_is_the_library() {
        let (_root, r) = disk();
        let family = config(&r, &place(&r, "/family", "\"everyone\""));
        let mounted = |mount: &str| {
            let all = format!("1 1 8:1 / / rw - ext4 /dev/root rw\n2 1 {mount} rw - ext4 x rw\n");
            open_among(&family, &Mounts::parse(all.as_bytes()).unwrap()).map(drop)
        };
        // Another disk, and another folder of the same one.
        assert_eq!(mounted(&format!("8:2 {r}/books {r}/family")), Ok(()));
        assert_eq!(mounted(&format!("8:1 {r}/films {r}/family")), Ok(()));
        for met in [
            format!("8:1 {r}/books {r}/family"),
            format!("8:1 {r}/books/kids {r}/family"),
            format!("8:1 {r} {r}/family"),
            // Deep inside the place, on a disk mounted there.
            format!("8:1 {r}/books/kids {r}/family/of/ours"),
        ] {
            let e = mounted(&met).unwrap_err();
            assert!(e.contains("age rating"), "{met}: {e}");
        }
    }

    /// By device and inode, for a file system that takes one name for
    /// another: here nothing is said of the mounts.
    #[test]
    fn a_folder_is_known_whatever_its_path_says() {
        let (_root, r) = disk();
        let none = Mounts(Vec::new());
        let open =
            |path: &str| open_among(&config(&r, &place(&r, path, "\"everyone\"")), &none).map(drop);
        assert_eq!(open("/family"), Ok(()));
        for path in ["/books", "/books/kids", ""] {
            let e = open(path).unwrap_err();
            assert!(e.contains("age rating"), "{path}: {e}");
        }
    }

    /// In a chroot, what its root is on is not among the mounts: a folder
    /// there and one that is mounted may be one another, and nothing says so.
    #[test]
    fn what_cannot_be_told_is_refused() {
        let (_root, r) = disk();
        let family = config(&r, &place(&r, "/family", "\"everyone\""));
        let with = |mounts: &str| {
            open_among(&family, &Mounts::parse(mounts.as_bytes()).unwrap()).map(drop)
        };
        assert_eq!(with(""), Ok(()), "all on the one mount");
        let e = with(&format!("2 1 0:99 /home {r}/family rw - btrfs x rw")).unwrap_err();
        assert!(
            e.contains("cannot tell") && e.contains("the library's"),
            "{e}"
        );
        // Something mounted inside it, too.
        let e = with(&format!("2 1 0:99 /home {r}/family/x rw - btrfs x rw")).unwrap_err();
        assert!(e.contains("cannot tell"), "{e}");

        let not_shown = |device| At {
            device,
            path: None,
            own: true,
        };
        for (a, b, meets) in [
            (is((8, 1), "/a"), not_shown((8, 1)), None),
            (is((8, 1), "/a"), not_shown((8, 2)), Some(false)),
            // Subvolumes of one file system, for all these say.
            (is((0, 30), "/a"), not_shown((0, 31)), None),
            (is((8, 1), "/a"), not_shown((0, 31)), None),
            (not_shown((8, 1)), not_shown((8, 1)), Some(false)),
        ] {
            assert_eq!(a.meets(&b), meets, "{a:?} {b:?}");
            assert_eq!(b.meets(&a), meets, "{b:?} {a:?}");
        }
    }

    /// A share of this same machine mounted back, or a union of its disks,
    /// may show the library by a path that says nothing of it.
    #[test]
    fn what_shows_another_folder_is_refused_beside_the_library() {
        let (_root, r) = disk();
        let family = config(&r, &place(&r, "/family", "\"everyone\""));
        let on = |kind: &str| {
            let all = format!(
                "1 1 8:1 / / rw shared:1 - ext4 /dev/root rw\n\
                 2 1 0:40 / {r}/family rw shared:2 master:1 - {kind} x rw\n"
            );
            open_among(&family, &Mounts::parse(all.as_bytes()).unwrap()).map(drop)
        };
        for kind in ["ext4", "xfs", "tmpfs"] {
            assert_eq!(on(kind), Ok(()), "{kind}");
        }
        for kind in ["nfs4", "cifs", "overlay", "fuse.mergerfs", "a new one"] {
            let e = on(kind).unwrap_err();
            assert!(e.contains("cannot tell"), "{kind}: {e}");
        }
    }

    /// Where another machine writes the files, or a time is kept to two
    /// seconds, a change may go unseen: such a place is only read.
    #[test]
    fn no_change_is_made_over_the_network_nor_on_fat() {
        let (_root, r) = disk();
        let on = |kind: &str, may: &str| {
            let family = place(&r, "/family", "\"everyone\"").replace("read =", may);
            let all = format!("1 1 0:40 / / rw - {kind} x rw\n");
            let mounts = Mounts::parse(all.as_bytes()).unwrap();
            open_among(&config(&r, &family), &mounts).map(drop)
        };
        for kind in ["nfs4", "cifs", "smb3", "vfat", "exfat"] {
            let e = on(kind, "write =").unwrap_err();
            assert!(e.contains(kind) && e.contains("safely"), "{e}");
            assert_eq!(on(kind, "read ="), Ok(()), "{kind}");
        }
        assert_eq!(on("ext4", "write ="), Ok(()));
        assert_eq!(on("overlay", "write ="), Ok(()));
    }

    #[test]
    fn each_file_is_under_one_rule() {
        let (_root, r) = disk();
        let two = |a: &str, b: &str| {
            format!(
                "[[place]]\nname = \"A\"\npath = \"{r}{a}\"\nread = \"adults\"\n\
                 [[place]]\nname = \"B\"\npath = \"{r}{b}\"\nread = \"adults\"\n"
            )
        };
        assert_eq!(on_disk(&r, &two("/family", "/films")), Ok(()));
        for (a, b) in [
            ("/family", "/family"),
            ("/home", "/home/{person}"),
            // The second holds the first (and the library: the overlap is
            // found first).
            ("/films", ""),
        ] {
            let places = two(a, b).replace(
                &format!("\"{r}/home/{{person}}\"\nread = \"adults\""),
                &format!("\"{r}/home/{{person}}\"\nread = \"self\""),
            );
            let e = on_disk(&r, &places).unwrap_err();
            assert!(e.contains("two rules"), "{a} {b}: {e}");
        }
    }

    #[test]
    fn no_place_shows_the_drives_own_key() {
        let (root, r) = disk();
        std::fs::create_dir(root.path().join("state/deep")).unwrap();
        for path in ["/state", "/state/deep"] {
            let e = on_disk(&r, &place(&r, path, "\"adults\"")).unwrap_err();
            assert!(e.contains("pass for the drive"), "{path}: {e}");
        }
        let above = Config::parse(&format!(
            "state = \"{r}/state\"\nlibrary = []\n{}",
            place(&r, "", "\"adults\"")
        ))
        .unwrap();
        let e = open(&above).map(drop).unwrap_err();
        assert!(e.contains("pass for the drive"), "{e}");
    }

    #[test]
    fn a_folder_that_is_not_there_is_refused() {
        let (root, r) = disk();
        std::fs::write(root.path().join("file"), "").unwrap();
        for (path, why) in [("/nope", "nope"), ("/file", "not a folder")] {
            let e = on_disk(&r, &place(&r, path, "\"adults\"")).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        for gone in ["books", "state"] {
            let _ = std::fs::remove_dir_all(root.path().join(gone));
            let e = on_disk(&r, &place(&r, "/films", "\"adults\"")).unwrap_err();
            assert!(e.contains(gone), "{gone}: {e}");
            std::fs::create_dir(root.path().join(gone)).unwrap();
        }
    }

    #[test]
    fn a_folder_is_one_drives_at_a_time() {
        let (_root, r) = disk();
        let family = config(&r, &place(&r, "/family", "\"everyone\""));
        let first = open(&family).unwrap();
        hold(&first[0], "another drive").unwrap();
        let second = open(&family).unwrap();
        let e = hold(&second[0], "another drive").unwrap_err();
        assert!(e.contains("another drive"), "{e}");
        drop(first);
        hold(&second[0], "another drive").unwrap();
    }

    fn at(mounts: &str, path: &str) -> At {
        let mounts = Mounts::parse(mounts.as_bytes()).unwrap();
        let path = Path::new(path);
        mounts.of(path).unwrap().below(path).unwrap()
    }

    fn is(device: (u32, u32), path: &str) -> At {
        At {
            device,
            path: Some(path.into()),
            own: device != (0, 50),
        }
    }

    fn meet(mounts: &str, a: &str, b: &str) -> bool {
        let mounts = Mounts::parse(mounts.as_bytes()).unwrap();
        let held = |path: &str| -> Vec<At> {
            let path = Path::new(path);
            let here = mounts.of(path).unwrap().below(path);
            here.into_iter().chain(mounts.inside(path)).collect()
        };
        let (a, b) = (held(a), held(b));
        a.iter().any(|a| b.iter().any(|b| a.meets(b).unwrap()))
    }

    /// A container with its volumes from one disk of the host's.
    const CONTAINER: &str = "\
        700 600 0:50 / / rw,relatime - overlay overlay rw,lowerdir=/x\n\
        701 700 0:53 / /proc rw - proc proc rw\n\
        710 700 8:1 /volume1/family /family rw - ext4 /dev/sda1 rw\n\
        711 700 8:1 /volume1/books /books ro - ext4 /dev/sda1 rw\n\
        712 700 8:1 /volume1 /all rw - ext4 /dev/sda1 rw\n\
        713 700 8:17 / /films rw - ext4 /dev/sdb1 rw\n\
        714 713 8:1 /volume1/books/kids /films/for\\040kids rw - ext4 /dev/sda1 rw\n\
        715 700 8:33 / /books2 rw - ext4 /dev/sdc1 rw\n";

    #[test]
    fn a_folder_is_where_its_own_disk_has_it() {
        assert_eq!(at(CONTAINER, "/family"), is((8, 1), "/volume1/family"));
        assert_eq!(
            at(CONTAINER, "/family/a/b"),
            is((8, 1), "/volume1/family/a/b")
        );
        assert_eq!(at(CONTAINER, "/films/x"), is((8, 17), "/x"));
        assert_eq!(
            at(CONTAINER, "/films/for kids/x"),
            is((8, 1), "/volume1/books/kids/x")
        );
        assert_eq!(at(CONTAINER, "/srv"), is((0, 50), "/srv"));
        // Not the mount of a name that only starts alike.
        assert_eq!(at(CONTAINER, "/books2/x"), is((8, 33), "/x"));
        assert_eq!(at(CONTAINER, "/books3"), is((0, 50), "/books3"));
    }

    #[test]
    fn two_mounts_of_one_folder_meet_whatever_their_paths() {
        assert!(!meet(CONTAINER, "/family", "/books"));
        assert!(!meet(CONTAINER, "/books2", "/books"));
        // The whole disk holds the books.
        assert!(meet(CONTAINER, "/all", "/books"));
        assert!(meet(CONTAINER, "/books", "/all"));
        assert!(meet(CONTAINER, "/all/books/kids", "/books"));
        // Something of the library's is mounted inside.
        assert!(meet(CONTAINER, "/films", "/books"));
        assert!(!meet(CONTAINER, "/films/for grown", "/books"));
    }

    #[test]
    fn what_covers_another_mount_is_what_is_there() {
        let covered = "\
            1 1 0:1 / / rw - rootfs rootfs rw\n\
            20 1 8:1 / / rw - ext4 /dev/root rw\n\
            30 20 8:2 / /data rw - ext4 /dev/sda2 rw\n\
            31 30 8:3 / /data rw - ext4 /dev/sda3 rw\n\
            32 30 8:4 / /data/under rw - ext4 /dev/sda4 rw\n";
        // Linux 3.10 shows the first mount, which is on itself.
        assert_eq!(at(covered, "/srv"), is((8, 1), "/srv"));
        assert_eq!(at(covered, "/data/x"), is((8, 3), "/x"));
        // Mounted on what is covered now.
        assert_eq!(at(covered, "/data/under"), is((8, 3), "/under"));
    }

    #[test]
    fn a_path_is_read_as_it_is_written_there() {
        for (written, is) in [
            ("/a\\040b", "/a b"),
            ("/a\\134040b", "/a\\040b"),
            ("/a\\011\\012", "/a\t\n"),
            ("/a\\9", "/a\\9"),
            ("/a\\04", "/a\\04"),
        ] {
            assert_eq!(unescaped(written.as_bytes()), Path::new(is), "{written}");
        }
        for bad in [
            "x 1 8:1 / / rw - ext4 x rw",
            "1 2 81 / / rw - ext4 x rw",
            "1 2 8:1 / a rw - ext4 x rw",
            "1 2 8:1 /",
            "1 2 8:1 / / rw shared:1",
            "1 2 8:1 / / rw -",
        ] {
            assert!(Mounts::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
