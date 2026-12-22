//! What only shows with real mounts: a folder that is there twice, a disk
//! mounted inside a place, one mounted read-only, one that is full, a union
//! of two and a chroot.
//!
//! Each test runs itself again as root of a mount namespace of its own
//! (`unshare`, of util-linux), where it may mount as it likes and touches
//! nothing of this machine. Where none may be made, as in many a container,
//! it says so and checks nothing.

use std::fs;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::process::Command;

use kuri_pub_drive::config::Config;
use kuri_pub_drive::fs::{Error, Place};
use kuri_pub_drive::service::Drive;

/// Whether this is the run inside, where `test` makes its checks, in an
/// empty folder in which `script` has been run. Outside, starts that run.
fn inside(test: &str, script: &str) -> bool {
    const INSIDE: &str = "KURI_PUB_DRIVE_TEST_INSIDE";
    if std::env::var_os(INSIDE).is_some() {
        return true;
    }
    let unshare = |command: &[&str]| {
        let mut all = Command::new("unshare");
        all.args(["-rm"]).args(command);
        all
    };
    let may = unshare(&["mount", "-t", "tmpfs", "tmpfs", "/mnt"]).output();
    if !may.is_ok_and(|done| done.status.success()) {
        eprintln!("not checked: no mount namespace may be made here");
        return false;
    }
    let root = tempfile::tempdir().unwrap();
    let done = unshare(&["sh", "-ec"])
        .arg(format!("{script}\nexec \"$0\" --exact {test} --nocapture"))
        .arg(std::env::current_exe().unwrap())
        .current_dir(root.path())
        .env(INSIDE, "1")
        .status()
        .unwrap();
    assert!(done.success(), "{test}, inside");
    false
}

/// A drive with the folder `place`, which everyone may read and, if `write`,
/// change; all paths are in the folder this runs in.
fn drive(place: &str, write: bool) -> Result<Drive, String> {
    let here = std::env::current_dir().unwrap();
    let at = |name: &str| here.join(name).display().to_string();
    let who = if write { "write" } else { "read" };
    let config = Config::parse(&format!(
        "state = {:?}\nlibrary = [{:?}]\n\
         [[place]]\nname = \"P\"\npath = {:?}\n{who} = \"everyone\"\n",
        at("state"),
        at("books"),
        at(place),
    ))
    .unwrap();
    Drive::new(config)
}

/// The place whose folder is `path`, ready to be changed.
fn place(path: &str) -> Place {
    let folder = OwnedFd::from(fs::File::open(path).unwrap());
    Place::of(folder).ready().unwrap()
}

fn put(place: &Place, path: &str, bytes: &[u8]) -> Result<(), Error> {
    place
        .put(path, bytes.len() as u64, None, &mut &bytes[..])
        .map(drop)
}

/// What the drive's `tmp` and trash hold in the place at `path`.
fn left(path: &str) -> (usize, usize) {
    let count = |which: &str| {
        fs::read_dir(format!("{path}/.kuri-drive/{which}"))
            .unwrap()
            .count()
    };
    (count("tmp"), count("trash"))
}

/// A container's volumes are folders of the host's disk mounted where the
/// config says, so one folder has paths that say nothing of each other.
#[test]
fn a_volume_of_the_library_is_the_library() {
    if !inside(
        "a_volume_of_the_library_is_the_library",
        "mkdir -p disk/books/kids disk/family disk/films/ours disk/state data books state
         mount --bind disk data
         mount --bind disk/books books
         mount --bind disk/state state
         mount --bind disk/books/kids disk/films/ours",
    ) {
        return;
    }
    for (place, why) in [
        // The disk, which holds the books; they themselves, by their other
        // path; a part of them.
        ("data", "age rating"),
        ("data/books", "age rating"),
        ("data/books/kids", "age rating"),
        // A shelf mounted inside the place.
        ("disk/films", "age rating"),
        ("data/state", "pass for the drive"),
    ] {
        let e = drive(place, false).unwrap_err();
        assert!(e.contains(why), "{place}: {e}");
    }
    // Its other path does not show the shelf mounted there: no book is in it.
    for place in ["data/family", "data/films"] {
        drive(place, true).unwrap();
    }
}

/// In a chroot whose folder is no mount, what is in it is on a mount that is
/// not shown, so a mounted folder may be a part of the library, and is here.
#[test]
fn what_a_chroot_hides_is_refused() {
    if !inside(
        "what_a_chroot_hides_is_refused",
        "mkdir -p root/proc root/books/kids root/state root/shelf root/films
         mount --rbind /proc root/proc
         mount --bind root/books/kids root/shelf",
    ) {
        return;
    }
    std::os::unix::fs::chroot("root").unwrap();
    std::env::set_current_dir("/").unwrap();
    let e = drive("shelf", false).unwrap_err();
    assert!(e.contains("cannot tell") && e.contains("chroot"), "{e}");
    // All on the mount not shown: their paths there are enough.
    drive("films", true).unwrap();
    let e = drive("books/kids", false).unwrap_err();
    assert!(e.contains("age rating"), "{e}");
}

/// A union shows folders that are on its disks as well and does not say on
/// which, so it is told apart from nothing but itself.
#[test]
fn a_union_of_disks_is_told_apart_only_from_itself() {
    if !inside(
        "a_union_of_disks_is_told_apart_only_from_itself",
        "mkdir -p one/books/kids one/state two/films books state union
         mount --bind one/books books
         mount -t overlay overlay -o lowerdir=one:two union || {
             echo 'not checked: no union may be mounted here'
             exit 0
         }",
    ) {
        return;
    }
    // The second is the library, for all the drive can see.
    for place in ["union/films", "union/books"] {
        let e = drive(place, false).unwrap_err();
        assert!(e.contains("cannot tell") && e.contains("union"), "{e}");
    }
    // Once all are on the union, their paths there tell.
    for dir in ["books", "state"] {
        let from = format!("union/{dir}");
        let mounted = Command::new("mount").args(["--bind", &from, dir]).status();
        assert!(mounted.unwrap().success());
    }
    drive("union/films", false).unwrap();
    let e = drive("union/books/kids", false).unwrap_err();
    assert!(e.contains("age rating"), "{e}");
}

/// A place no one may change needs no right to write, so its disk may be
/// mounted read-only; one somebody may change is refused there.
#[test]
fn a_disk_mounted_read_only_is_for_reading() {
    if !inside(
        "a_disk_mounted_read_only_is_for_reading",
        "mkdir disk films books state
         echo film > disk/film
         mount --bind disk films
         mount -o remount,ro,bind films",
    ) {
        return;
    }
    drive("films", false).unwrap();
    let e = drive("films", true).unwrap_err();
    assert!(e.contains("Read-only"), "{e}");
}

/// Nothing is renamed from one file system to another, which every change
/// stands on, so a disk mounted inside a place is only read.
#[test]
fn a_disk_mounted_inside_a_place_is_only_read() {
    if !inside(
        "a_disk_mounted_inside_a_place_is_only_read",
        "mkdir -p family/usb
         mount -t tmpfs tmpfs family/usb
         mkdir family/usb/d
         echo film > family/usb/film",
    ) {
        return;
    }
    let family = place("family");
    let film = family.stat("usb/film").unwrap();
    assert_eq!(family.list("usb", None, 10).unwrap().items.len(), 2);
    family.open_file("usb/film", Some(&film.tag)).unwrap();
    put(&family, "a", b"a").unwrap();
    let a = family.stat("a").unwrap();
    for (what, e) in [
        ("put", family.begin_put("usb/new", 1, None).err()),
        (
            "replace",
            family.begin_put("usb/film", 1, Some(&film.tag)).err(),
        ),
        ("mkdir", family.mkdir("usb/new").err()),
        (
            "move out",
            family.rename("usb/film", "film", &film.tag).err(),
        ),
        ("move in", family.rename("a", "usb/a", &a.tag).err()),
        ("remove", family.remove("usb/film", &film.tag).err()),
    ] {
        let e = e.expect(what).to_string();
        assert!(e.contains("another file system"), "{what}: {e}");
    }
    assert_eq!(left("family"), (0, 0));
    assert_eq!(fs::read_dir("family/usb").unwrap().count(), 2);
}

#[test]
fn a_full_disk_keeps_what_is_there_and_nothing_by_half() {
    if !inside(
        "a_full_disk_keeps_what_is_there_and_nothing_by_half",
        "mkdir family
         mount -t tmpfs -o size=4m tmpfs family",
    ) {
        return;
    }
    let family = place("family");
    let big = vec![7u8; 3 << 20];
    // There is room for either of two at the start of both, and not for
    // both.
    let mut one = family.begin_put("one", 3 << 20, None).unwrap();
    let mut two = family.begin_put("two", 3 << 20, None).unwrap();
    one.file().write_all(&big).unwrap();
    let e = two.file().write_all(&big).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::StorageFull);
    drop(two);
    one.commit().unwrap();
    assert_eq!(fs::read("family/one").unwrap(), big);
    assert_eq!(left("family"), (0, 0));

    // No room for another, which is said before any byte; one removed is
    // still on the disk, in the trash, until that is emptied by hand.
    let no_room = |path: &str, tag: Option<&str>| {
        let e = family.begin_put(path, 3 << 20, tag).unwrap_err();
        assert!(e.to_string().contains("no room"), "{e}");
    };
    no_room("two", None);
    let seen = family.stat("one").unwrap();
    no_room("one", Some(&seen.tag));
    family.remove("one", &seen.tag).unwrap();
    no_room("two", None);
    for slot in fs::read_dir("family/.kuri-drive/trash").unwrap() {
        fs::remove_dir_all(slot.unwrap().path()).unwrap();
    }
    put(&family, "two", &big).unwrap();

    // Not a byte left: nothing is changed, and nothing lost.
    let seen = family.stat("two").unwrap();
    let mut rest = fs::File::create("family/rest").unwrap();
    while rest.write(&[0; 4096]).is_ok_and(|n| n > 0) {}
    assert!(matches!(
        family.remove("two", &seen.tag),
        Err(Error::Storage(_))
    ));
    assert_eq!(family.stat("two").unwrap(), seen);
    assert_eq!(left("family"), (0, 0));
}
