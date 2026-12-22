//! What only shows with real mounts: a folder that is there twice, a disk
//! mounted inside a place, one mounted read-only, one that is full, a union
//! of two and a chroot.
//!
//! Each test runs itself again as root of a mount namespace of its own
//! (`unshare`, of util-linux), where it may mount as it likes and touches
//! nothing of this machine. Where none may be made, as in many a container,
//! it says so and checks nothing.

mod home;

use std::fs;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::process::Command;

use home::{Setup, place as new_place};
use kuri_pub::drive::{AddPlaceArgs, FolderPage, Group, PlaceRule};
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

/// A drive whose one root is the folder this runs in, where its state is
/// `state` and the library's folder `books`. It has no place yet.
fn drive() -> Setup {
    let here = std::env::current_dir().unwrap();
    let r = here.display();
    let config = format!("state = \"{r}/state\"\nroots = [\"{r}\"]\nlibrary = [\"{r}/books\"]\n");
    fs::set_permissions("state", std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    Setup {
        drive: std::sync::Arc::new(Drive::new(Config::parse(&config).unwrap()).unwrap()),
        // Of no use here, and where no one is shown it.
        root: tempfile::tempdir_in("state").unwrap(),
        ids: Default::default(),
    }
}

/// Runs what a drive is asked to its end.
fn now<T>(asked: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(asked)
}

/// Makes the folder `dir`, of those this runs in, a place, which everyone may
/// read and, if `write`, change; and stops sharing it again.
fn try_place(s: &mut Setup, dir: &str, write: bool) -> Result<PlaceRule, String> {
    let who = if write {
        Group::Everyone
    } else {
        Group::Nobody
    };
    now(async {
        let added = s
            .add(AddPlaceArgs {
                root: std::env::current_dir().unwrap().display().to_string(),
                read: Some(Group::Everyone.into()),
                write: Some(who.into()),
                ..new_place("P", dir)
            })
            .await?;
        let gone = kuri_pub::drive::RemovePlaceArgs {
            place: added.place.clone(),
            tag: added.tag.clone(),
        };
        let method = kuri_pub::drive::REMOVE_PLACE;
        home::call_as::<()>(s, home::di("app"), method, gone).await?;
        Ok(added)
    })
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
        "mkdir -p disk/media/books/kids disk/family disk/films/ours disk/state data books state
         mount --bind disk data
         mount --bind disk/media/books books
         mount --bind disk/state state
         mount --bind disk/media/books/kids disk/films/ours",
    ) {
        return;
    }
    let mut s = drive();
    for (place, why) in [
        // A folder that holds the books, by their other path; they themselves;
        // a part of them.
        ("data/media", "age rating"),
        ("data/media/books", "age rating"),
        ("data/media/books/kids", "age rating"),
        // A shelf mounted inside the place.
        ("disk/films", "age rating"),
        ("data/state", "pass for the drive"),
        ("data", "pass for the drive"),
    ] {
        let e = try_place(&mut s, place, false).unwrap_err();
        assert!(e.contains(why), "{place}: {e}");
    }
    // Its other path does not show the shelf mounted there: no book is in it.
    for place in ["data/family", "data/films"] {
        try_place(&mut s, place, true).unwrap();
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
    let mut s = drive();
    let e = try_place(&mut s, "shelf", false).unwrap_err();
    assert!(e.contains("cannot tell") && e.contains("chroot"), "{e}");
    // All on the mount not shown: their paths there are enough.
    try_place(&mut s, "films", true).unwrap();
    let e = try_place(&mut s, "books/kids", false).unwrap_err();
    assert!(e.contains("age rating"), "{e}");
}

/// A union shows folders that are on its disks as well and does not say on
/// which, so it is told apart from nothing but itself.
#[test]
fn a_union_of_disks_is_told_apart_only_from_itself() {
    if !inside(
        "a_union_of_disks_is_told_apart_only_from_itself",
        "mkdir -p one/books/kids one/state two/films work books state union
         mount --bind one/books books
         mount -t overlay overlay -o lowerdir=two,upperdir=one,workdir=work union || {
             echo 'not checked: no union may be mounted here'
             exit 0
         }",
    ) {
        return;
    }
    // The second is the library, for all the drive can see.
    let mut s = drive();
    for place in ["union/films", "union/books"] {
        let e = try_place(&mut s, place, false).unwrap_err();
        assert!(e.contains("cannot tell") && e.contains("union"), "{e}");
    }
    drop(s);
    // Once all are on the union, their paths there tell.
    for dir in ["books", "state"] {
        let from = format!("union/{dir}");
        let mounted = Command::new("mount").args(["--bind", &from, dir]).status();
        assert!(mounted.unwrap().success());
    }
    let mut s = drive();
    try_place(&mut s, "union/films", false).unwrap();
    let e = try_place(&mut s, "union/books/kids", false).unwrap_err();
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
    let mut s = drive();
    let films = try_place(&mut s, "films", false).unwrap();
    assert!(films.only_read);
    let e = try_place(&mut s, "films", true).unwrap_err();
    assert!(e.starts_with("read_only") && e.contains("read-only"), "{e}");
    // Not said, it is nobody's, for there is nothing else it can be.
    let here = std::env::current_dir().unwrap().display().to_string();
    let films = AddPlaceArgs {
        root: here.clone(),
        ..new_place("Films", "films")
    };
    let films = now(s.add(films)).unwrap();
    assert_eq!(films.write, Group::Nobody.into());
    // Nor can it be changed to anything else, and it is served as it was.
    let to_all = kuri_pub::drive::ChangePlaceArgs {
        place: films.place.clone(),
        tag: films.tag.clone(),
        name: None,
        kind: None,
        read: None,
        write: Some(Group::Everyone.into()),
    };
    let method = kuri_pub::drive::CHANGE_PLACE;
    let e = now(home::call_as::<PlaceRule>(
        &s,
        home::di("app"),
        method,
        to_all,
    ))
    .unwrap_err();
    assert!(e.starts_with("read_only"), "{e}");
    assert_eq!(now(s.rule("Films")), films);
    let books = AddPlaceArgs {
        root: here,
        ..new_place("Disk", "disk")
    };
    // The same folder, by its other path.
    let e = now(s.add(books)).unwrap_err();
    assert!(e.contains("two rules"), "{e}");
}

/// A folder of the library's that is there by another path as well is shown
/// by neither, and one that holds it cannot be picked.
#[test]
fn browsing_shows_no_folder_of_the_librarys_by_any_path() {
    if !inside(
        "browsing_shows_no_folder_of_the_librarys_by_any_path",
        "mkdir -p disk/books/kids disk/family books shelf state
         mount --bind disk/books books
         mount --bind disk/books/kids shelf",
    ) {
        return;
    }
    let s = drive();
    let browse = |dir: &str| {
        let args = kuri_pub::drive::BrowseArgs {
            root: std::env::current_dir().unwrap().display().to_string(),
            dir: dir.into(),
            after: None,
            limit: None,
        };
        let method = kuri_pub::drive::BROWSE;
        let page: FolderPage = now(home::call_as(&s, home::di("app"), method, args))?;
        let items = page.items.into_iter().map(|f| (f.name, f.free));
        Ok::<Vec<(String, bool)>, String>(items.collect())
    };
    assert_eq!(browse("").unwrap(), [("disk".to_owned(), false)]);
    assert_eq!(browse("disk").unwrap(), [("family".to_owned(), true)]);
    for dir in ["books", "shelf", "disk/books", "disk/books/kids"] {
        assert!(browse(dir).unwrap_err().starts_with("not_found"), "{dir}");
    }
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
