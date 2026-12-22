//! The place's folder, on a real directory: links, odd names, races with a
//! writer that is not the drive, and what a failed write leaves.

use std::fs;
use std::os::unix::fs::symlink;

use super::*;

thread_local! {
    /// Whether [`place`] changes names by linking, as on a kernel without
    /// `RENAME_NOREPLACE`.
    static LINKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The folder at `path`, as the drive opens it at its start.
fn opened(path: &std::path::Path) -> OwnedFd {
    let how = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    rustix::fs::open(path, how, Mode::empty()).unwrap()
}

fn place() -> (tempfile::TempDir, Place) {
    let dir = tempfile::tempdir().unwrap();
    let place = Place::of(opened(dir.path()));
    let place = if LINKING.get() {
        place.linking()
    } else {
        place
    };
    (dir, place)
}

/// Waits past a tick of the file system's clock, so that a write in place
/// right after another is seen as one: some kernels keep times to a few
/// milliseconds.
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(25));
}

fn names_of(page: &EntryPage) -> Vec<&str> {
    page.items.iter().map(|e| e.name.as_str()).collect()
}

fn put(place: &Place, path: &str, bytes: &[u8]) -> Result<Entry, Error> {
    place.put(path, bytes.len() as u64, None, &mut &bytes[..])
}

fn read(place: &Place, path: &str) -> Vec<u8> {
    let (mut file, _) = place.open_file(path, None).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

/// What the drive's `tmp` holds: nothing, once a put is over.
fn tmp_left(dir: &tempfile::TempDir) -> usize {
    fs::read_dir(dir.path().join(OWN_FOLDER).join("tmp"))
        .map(|r| r.count())
        .unwrap_or(0)
}

#[test]
fn a_folder_lists_in_bytewise_order_a_page_at_a_time_without_the_drives_own() {
    let (dir, place) = place();
    for name in ["b", "a", "C", "書"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    fs::create_dir(dir.path().join("d")).unwrap();
    fs::create_dir_all(dir.path().join(OWN_FOLDER).join("tmp")).unwrap();
    // Only the top's own folder is the drive's: deeper, it is a name.
    fs::create_dir(dir.path().join("d").join(OWN_FOLDER)).unwrap();

    let first = place.list("", None, 2).unwrap();
    assert_eq!(names_of(&first), ["C", "a"]);
    assert_eq!(first.next.as_deref(), Some("a"));
    let second = place.list("", first.next.as_deref(), 10).unwrap();
    assert_eq!(names_of(&second), ["b", "d", "書"]);
    assert_eq!(second.next, None);
    let d = &second.items[1];
    assert!(d.dir && d.size == 0 && !d.link && !d.bad);
    assert_eq!(second.items[0].size, 1);

    assert_eq!(names_of(&place.list("d", None, 10).unwrap()), [OWN_FOLDER]);
    assert_eq!(place.list("nope", None, 10), Err(Error::NotFound));
    assert!(matches!(
        place.list(OWN_FOLDER, None, 10),
        Err(Error::BadName(_))
    ));
}

#[test]
fn a_link_is_listed_and_never_followed() {
    let (dir, place) = place();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "no").unwrap();
    symlink(outside.path(), dir.path().join("out")).unwrap();
    symlink(outside.path().join("secret"), dir.path().join("s")).unwrap();

    let page = place.list("", None, 10).unwrap();
    assert_eq!(names_of(&page), ["out", "s"]);
    assert!(page.items.iter().all(|e| e.link && !e.dir));

    assert_eq!(place.list("out", None, 10), Err(Error::NotFound));
    assert_eq!(place.stat("out/secret"), Err(Error::NotFound));
    assert!(matches!(place.open_file("s", None), Err(Error::NotFound)));
    assert!(matches!(
        place.open_file("out/secret", None),
        Err(Error::NotFound)
    ));
    assert_eq!(put(&place, "out/new", b"x"), Err(Error::NotFound));
    assert!(!outside.path().join("new").exists());

    let tag = place.stat("s").unwrap().tag;
    assert!(matches!(
        place.rename("s", "t", &tag),
        Err(Error::BadName(_))
    ));
    assert!(matches!(place.remove("s", &tag), Err(Error::BadName(_))));
    assert!(dir.path().join("s").symlink_metadata().is_ok());
}

#[test]
fn a_pipe_is_not_opened() {
    let (dir, place) = place();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        dir.path().join("fifo"),
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    // Opened, it would wait for a writer for ever.
    assert!(matches!(
        place.open_file("fifo", None),
        Err(Error::NotFound)
    ));
}

#[test]
fn a_put_makes_a_new_file_and_never_takes_a_name_unasked() {
    let (dir, place) = place();
    fs::create_dir(dir.path().join("photos")).unwrap();
    let made = put(&place, "photos/海.jpg", b"jpeg").unwrap();
    assert_eq!((made.name.as_str(), made.size), ("海.jpg", 4));
    assert_eq!(read(&place, "photos/海.jpg"), b"jpeg");

    assert!(matches!(
        put(&place, "photos/海.jpg", b"other"),
        Err(Error::Conflict(_))
    ));
    assert_eq!(read(&place, "photos/海.jpg"), b"jpeg");
    assert_eq!(tmp_left(&dir), 0);

    // Its folder must be there; names keep the rule.
    assert_eq!(put(&place, "nope/a", b"x"), Err(Error::NotFound));
    for bad in ["con", "a.", "a:b", "", "/a", "a//b", ".kuri-drive/tmp/x"] {
        assert!(
            matches!(put(&place, bad, b"x"), Err(Error::BadName(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn a_put_replaces_only_what_it_saw() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let next = place
        .put("notes.txt", 3, Some(&seen.tag), &mut &b"two"[..])
        .unwrap();
    assert_ne!(next.tag, seen.tag);
    assert_eq!(read(&place, "notes.txt"), b"two");

    // The old tag is stale now.
    assert!(matches!(
        place.put("notes.txt", 5, Some(&seen.tag), &mut &b"three"[..]),
        Err(Error::Conflict(_))
    ));
    // A PC writes it over the share: same size, but it is not what was seen.
    tick();
    fs::write(dir.path().join("notes.txt"), b"TWO").unwrap();
    assert!(matches!(
        place.put("notes.txt", 4, Some(&next.tag), &mut &b"four"[..]),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read(dir.path().join("notes.txt")).unwrap(), b"TWO");
    assert_eq!(tmp_left(&dir), 0);

    // Only a file is replaced.
    let d = place.mkdir("d").unwrap();
    assert!(matches!(
        place.put("d", 1, Some(&d.tag), &mut &b"x"[..]),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_put_of_other_than_its_size_leaves_nothing() {
    let (dir, place) = place();
    assert_eq!(
        place.put("short", 10, None, &mut &b"abc"[..]),
        Err(Error::SizeMismatch)
    );
    assert_eq!(
        place.put("long", 2, None, &mut &b"abc"[..]),
        Err(Error::SizeMismatch)
    );
    assert!(!dir.path().join("short").exists());
    assert!(!dir.path().join("long").exists());
    assert_eq!(tmp_left(&dir), 0);
    assert_eq!(place.put("empty", 0, None, &mut &b""[..]).unwrap().size, 0);
}

#[test]
fn a_move_names_what_it_moves_and_takes_no_name() {
    let (dir, place) = place();
    let a = put(&place, "a.txt", b"a").unwrap();
    put(&place, "b.txt", b"b").unwrap();
    let d = place.mkdir("d").unwrap();
    assert!(d.dir);

    assert!(matches!(
        place.rename("a.txt", "b.txt", &a.tag),
        Err(Error::Conflict(_))
    ));
    assert_eq!(read(&place, "b.txt"), b"b");

    let moved = place.rename("a.txt", "d/a.txt", &a.tag).unwrap();
    assert_eq!(moved.name, "a.txt");
    assert_eq!(read(&place, "d/a.txt"), b"a");
    assert!(!dir.path().join("a.txt").exists());

    // Changed since it was seen.
    let b = place.stat("b.txt").unwrap();
    fs::write(dir.path().join("b.txt"), b"bb").unwrap();
    assert!(matches!(
        place.rename("b.txt", "c.txt", &b.tag),
        Err(Error::Conflict(_))
    ));

    let d = place.stat("d").unwrap();
    assert!(place.rename("d", "d/inner", &d.tag).is_err());
    assert!(matches!(
        place.rename("d", ".kuri-drive/d", &d.tag),
        Err(Error::BadName(_))
    ));
    assert!(matches!(
        place.rename("d", "nul", &d.tag),
        Err(Error::BadName(_))
    ));
    assert!(matches!(place.mkdir("d"), Err(Error::Conflict(_))));
}

#[test]
fn a_removal_goes_to_the_trash_and_comes_back() {
    let (dir, place) = place();
    fs::create_dir(dir.path().join("d")).unwrap();
    let a = put(&place, "d/a.txt", b"aaa").unwrap();
    let first = place.remove("d/a.txt", &a.tag).unwrap();
    assert!(!dir.path().join("d/a.txt").exists());

    let d = place.stat("d").unwrap();
    let second = place.remove("d", &d.tag).unwrap();
    let trash = place.trash(None, 10).unwrap();
    let ids: Vec<&str> = trash.items.iter().map(|t| t.trashed.as_str()).collect();
    assert_eq!(ids, [second.as_str(), first.as_str()], "newest first");
    assert_eq!(trash.items[1].path, "d/a.txt");
    assert_eq!((trash.items[1].size, trash.items[1].dir), (3, false));
    assert!(trash.items[0].dir);
    assert_eq!(
        place.trash(Some(&second), 10).unwrap().items[0].trashed,
        first
    );

    // Its folder is gone: it cannot go back yet.
    assert_eq!(place.restore(&first), Err(Error::NotFound));
    place.restore(&second).unwrap();
    // Something new took its name: it stays in the trash.
    put(&place, "d/a.txt", b"new").unwrap();
    assert!(matches!(place.restore(&first), Err(Error::Conflict(_))));
    assert_eq!(place.trash(None, 10).unwrap().items.len(), 1);

    let new = place.stat("d/a.txt").unwrap();
    place.remove("d/a.txt", &new.tag).unwrap();
    assert_eq!(place.restore(&first).unwrap().size, 3);
    assert_eq!(read(&place, "d/a.txt"), b"aaa");

    // The trash is never reached as a path, nor a trash name as a path.
    assert!(place.restore("../d").is_err());
    assert!(place.restore("..").is_err());
    assert_eq!(place.restore("0-0"), Err(Error::NotFound));
    assert!(!names_of(&place.list("", None, 10).unwrap()).contains(&OWN_FOLDER));
}

#[test]
fn a_name_a_pc_made_is_listed_bad_and_can_be_fetched_and_renamed() {
    let (dir, place) = place();
    fs::write(dir.path().join("report."), b"r").unwrap();
    let page = place.list("", None, 10).unwrap();
    assert!(page.items[0].bad);
    assert_eq!(read(&place, "report."), b"r");
    let tag = page.items[0].tag.clone();
    // It can be moved to a good name, never to another bad one.
    assert!(matches!(
        place.rename("report.", "report ", &tag),
        Err(Error::BadName(_))
    ));
    let moved = place.rename("report.", "report", &tag).unwrap();
    assert!(!moved.bad);
    // A file is not made under a bad name, even one already there.
    fs::write(dir.path().join("x."), b"x").unwrap();
    assert!(matches!(put(&place, "x.", b"y"), Err(Error::BadName(_))));
}

#[test]
fn a_name_that_is_not_utf8_is_listed_and_not_found() {
    use std::os::unix::ffi::OsStrExt;
    let (dir, place) = place();
    let raw = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
    fs::write(dir.path().join(raw), b"latin-1").unwrap();
    let page = place.list("", None, 10).unwrap();
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    assert!(item.bad && item.tag.is_empty());
    assert_eq!(item.size, 7);
    assert!(place.open_file(&item.name, None).is_err());
}

#[test]
fn a_persons_folder_is_made_the_first_time() {
    let homes = tempfile::tempdir().unwrap();
    let all = opened(homes.path());
    // Only where the person may change it.
    assert_eq!(
        Place::own_of(&all, "ana", false).err(),
        Some(Error::NotFound)
    );
    let ana = Place::own_of(&all, "ana", true).unwrap();
    put(&ana, "a", b"a").unwrap();
    for make in [true, false] {
        let again = Place::own_of(&all, "ana", make).unwrap();
        assert_eq!(read(&again, "a"), b"a");
    }
    symlink("/", homes.path().join("bo")).unwrap();
    for bad in ["..", "a/b", "bo"] {
        assert!(Place::own_of(&all, bad, true).is_err(), "{bad}");
    }
}

#[test]
fn a_fetch_names_the_content_it_resumes() {
    let (dir, place) = place();
    let seen = put(&place, "film.mkv", b"0123456789").unwrap();
    let (_, entry) = place.open_file("film.mkv", Some(&seen.tag)).unwrap();
    assert_eq!(entry.tag, seen.tag);
    tick();
    fs::write(dir.path().join("film.mkv"), b"9876543210").unwrap();
    assert!(matches!(
        place.open_file("film.mkv", Some(&seen.tag)),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn an_upload_dropped_uncommitted_leaves_nothing() {
    let (dir, place) = place();
    let mut upload = place.begin_put("half.bin", None).unwrap();
    upload.file().write_all(b"half").unwrap();
    assert_eq!(tmp_left(&dir), 1);
    drop(upload);
    assert_eq!(tmp_left(&dir), 0);
    assert!(!dir.path().join("half.bin").exists());
}

#[test]
fn a_replace_already_stale_is_refused_before_any_byte() {
    let (dir, place) = place();
    let seen = put(&place, "a", b"a").unwrap();
    tick();
    fs::write(dir.path().join("a"), b"b").unwrap();
    assert!(matches!(
        place.begin_put("a", Some(&seen.tag)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(tmp_left(&dir), 0);
    // Made stale while the bytes came: refused at the commit.
    let seen = place.stat("a").unwrap();
    let mut upload = place.begin_put("a", Some(&seen.tag)).unwrap();
    upload.file().write_all(b"c").unwrap();
    fs::write(dir.path().join("a"), b"dd").unwrap();
    assert!(matches!(upload.commit(), Err(Error::Conflict(_))));
    assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"dd");
    assert_eq!(tmp_left(&dir), 0);
}

#[test]
fn a_file_replaced_goes_to_the_trash() {
    let (_dir, place) = place();
    let one = put(&place, "notes.txt", b"one").unwrap();
    place
        .put("notes.txt", 3, Some(&one.tag), &mut &b"two"[..])
        .unwrap();
    let trash = place.trash(None, 10).unwrap();
    assert_eq!(trash.items.len(), 1);
    assert_eq!(trash.items[0].path, "notes.txt");
    // The old one comes back once the new one is out of its way.
    let two = place.stat("notes.txt").unwrap();
    place.remove("notes.txt", &two.tag).unwrap();
    place.restore(&trash.items[0].trashed).unwrap();
    assert_eq!(read(&place, "notes.txt"), b"one");
}

#[test]
fn no_new_name_differs_from_another_only_in_case() {
    let (dir, place) = place();
    fs::write(dir.path().join("Notes.txt"), b"n").unwrap();
    fs::create_dir(dir.path().join("Photos")).unwrap();
    assert!(matches!(
        put(&place, "notes.txt", b"x"),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(place.mkdir("photos"), Err(Error::Conflict(_))));
    let a = put(&place, "a", b"a").unwrap();
    assert!(matches!(
        place.rename("a", "NOTES.TXT", &a.tag),
        Err(Error::Conflict(_))
    ));
    // Its own name, in another case, is a rename of it.
    let gone = place.remove("a", &a.tag).unwrap();
    put(&place, "A", b"b").unwrap();
    assert!(matches!(place.restore(&gone), Err(Error::Conflict(_))));
    assert_eq!(
        names_of(&place.list("", None, 10).unwrap()),
        ["A", "Notes.txt", "Photos"]
    );
}

#[test]
fn the_drives_own_folder_is_its_own_in_any_case() {
    let (dir, place) = place();
    fs::create_dir(dir.path().join(".KURI-DRIVE")).unwrap();
    assert!(names_of(&place.list("", None, 10).unwrap()).is_empty());
    for path in [".Kuri-Drive", ".KURI-DRIVE/x", ".kuri-DRIVE/tmp"] {
        assert!(matches!(place.stat(path), Err(Error::BadName(_))), "{path}");
        assert!(
            matches!(place.mkdir(path), Err(Error::BadName(_))),
            "{path}"
        );
    }
}

#[test]
fn a_write_in_place_that_keeps_the_modification_time_is_still_seen() {
    let (dir, place) = place();
    let seen = put(&place, "a", b"aaaa").unwrap();
    let path = dir.path().join("a");
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    tick();
    fs::write(&path, b"bbbb").unwrap();
    // As `cp -p` or a PC's client would leave it: same size, same time.
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    assert!(matches!(
        place.put("a", 1, Some(&seen.tag), &mut &b"c"[..]),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_local_folder_renames_without_replacing_and_the_check_leaves_nothing() {
    let (dir, mut place) = place();
    place.check_renames().unwrap();
    assert_eq!(tmp_left(&dir), 0);
}

/// Every change, as on a kernel with no `RENAME_NOREPLACE` (Linux before
/// 3.15), which some storage machines still run.
#[test]
fn every_change_holds_by_linking_too() {
    LINKING.set(true);
    a_put_makes_a_new_file_and_never_takes_a_name_unasked();
    a_put_replaces_only_what_it_saw();
    a_put_of_other_than_its_size_leaves_nothing();
    a_move_names_what_it_moves_and_takes_no_name();
    a_removal_goes_to_the_trash_and_comes_back();
    a_name_a_pc_made_is_listed_bad_and_can_be_fetched_and_renamed();
    a_replace_already_stale_is_refused_before_any_byte();
    a_file_replaced_goes_to_the_trash();
    no_new_name_differs_from_another_only_in_case();
    a_link_is_listed_and_never_followed();
    a_write_between_the_last_look_and_a_removal_keeps_the_file();
    a_write_between_the_last_look_and_a_replace_keeps_the_file();
    a_replace_that_fails_at_the_last_step_puts_the_old_file_back();
    a_rename_may_change_only_the_case_of_a_name();
    LINKING.set(false);
}

#[test]
fn a_folder_is_moved_by_linking_only_to_a_free_name() {
    LINKING.set(true);
    let (dir, place) = place();
    let a = place.mkdir("a").unwrap();
    place.mkdir("b").unwrap();
    put(&place, "a/x", b"x").unwrap();
    assert!(matches!(
        place.rename("a", "b", &a.tag),
        Err(Error::Conflict(_))
    ));
    let a = place.stat("a").unwrap();
    place.rename("a", "c", &a.tag).unwrap();
    assert_eq!(fs::read(dir.path().join("c/x")).unwrap(), b"x");
    let c = place.stat("c").unwrap();
    assert!(matches!(
        place.rename("c", "c/inner", &c.tag),
        Err(Error::BadName(_))
    ));
    LINKING.set(false);
}

#[test]
fn what_an_earlier_run_left_half_done_is_cleared() {
    let (dir, place) = place();
    let kept = put(&place, "kept.txt", b"k").unwrap();
    let gone = place.remove("kept.txt", &kept.tag).unwrap();
    // A put and a removal cut short by a crash.
    let own = dir.path().join(OWN_FOLDER);
    fs::write(own.join("tmp/0123456789abcdef"), b"half").unwrap();
    fs::create_dir(own.join("trash/00000000000000000001-cut")).unwrap();
    fs::write(own.join("trash/00000000000000000001-cut/path"), b"x").unwrap();
    place.clear_unfinished().unwrap();
    assert_eq!(tmp_left(&dir), 0);
    let trash = place.trash(None, 10).unwrap();
    assert_eq!(trash.items.len(), 1, "the whole removal stays");
    assert_eq!(trash.items[0].trashed, gone);
    assert!(!own.join("trash/00000000000000000001-cut").exists());
}

#[test]
fn an_upload_whose_folder_goes_meanwhile_is_not_kept_there() {
    let (dir, place) = place();
    let d = place.mkdir("d").unwrap();
    let mut upload = place.begin_put("d/report.pdf", None).unwrap();
    upload.file().write_all(b"pdf").unwrap();
    // Another device removes the folder while the bytes come.
    place.remove("d", &d.tag).unwrap();
    assert!(matches!(upload.commit(), Err(Error::Conflict(_))));
    let trash = place.trash(None, 10).unwrap();
    let slot = dir
        .path()
        .join(OWN_FOLDER)
        .join("trash")
        .join(&trash.items[0].trashed)
        .join("item");
    assert_eq!(
        fs::read_dir(slot).unwrap().count(),
        0,
        "nothing in the trash's d"
    );
    assert_eq!(tmp_left(&dir), 0);
    // Nor out of the place, if a PC moves it away on the share.
    let e = place.mkdir("e").unwrap();
    let mut upload = place.begin_put("e/x", None).unwrap();
    upload.file().write_all(b"x").unwrap();
    let outside = tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap();
    fs::rename(dir.path().join("e"), outside.path().join("e")).unwrap();
    let _ = e;
    assert!(matches!(upload.commit(), Err(Error::Conflict(_))));
    assert!(!outside.path().join("e/x").exists());
}

#[test]
fn a_page_of_a_folder_with_names_that_are_not_utf8_skips_none_and_ends() {
    use std::os::unix::ffi::OsStrExt;
    let (dir, place) = place();
    for raw in [&b"a\x80"[..], b"a\xfc", "aé".as_bytes(), b"b"] {
        fs::write(dir.path().join(std::ffi::OsStr::from_bytes(raw)), raw).unwrap();
    }
    let mut seen = Vec::new();
    let mut after = None;
    for _ in 0..10 {
        let page = place.list("", after.as_deref(), 1).unwrap();
        seen.extend(page.items.iter().map(|e| e.size));
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert!(after.is_none(), "the pages end");
    seen.sort();
    // a\x80 and a\xfc are listed alike, and come on one page.
    assert_eq!(seen, [1, 2, 2, 3]);
}

#[test]
fn a_write_between_the_last_look_and_a_removal_keeps_the_file() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let path = dir.path().join("notes.txt");
    let place = place.before_move(move || {
        tick();
        fs::write(&path, b"ONE, as a PC wrote it").unwrap();
    });
    assert!(matches!(
        place.remove("notes.txt", &seen.tag),
        Err(Error::Conflict(_))
    ));
    assert_eq!(read(&place, "notes.txt"), b"ONE, as a PC wrote it");
    assert!(place.trash(None, 10).unwrap().items.is_empty());
    let left = fs::read_dir(dir.path().join(OWN_FOLDER).join("trash"))
        .unwrap()
        .count();
    assert_eq!(left, 0, "no slot is left behind");
}

#[test]
fn a_write_between_the_last_look_and_a_replace_keeps_the_file() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let path = dir.path().join("notes.txt");
    let place = place.before_move(move || {
        tick();
        fs::write(&path, b"ONE").unwrap();
    });
    let mut upload = place.begin_put("notes.txt", Some(&seen.tag)).unwrap();
    upload.file().write_all(b"two").unwrap();
    assert!(matches!(upload.commit(), Err(Error::Conflict(_))));
    assert_eq!(fs::read(dir.path().join("notes.txt")).unwrap(), b"ONE");
    assert!(place.trash(None, 10).unwrap().items.is_empty());
    assert_eq!(tmp_left(&dir), 0);
}

#[test]
fn a_replace_that_fails_at_the_last_step_puts_the_old_file_back() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let mut upload = place.begin_put("notes.txt", Some(&seen.tag)).unwrap();
    upload.file().write_all(b"two").unwrap();
    // The new bytes are gone from tmp: the rename into place fails.
    for f in fs::read_dir(dir.path().join(OWN_FOLDER).join("tmp")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    assert!(upload.commit().is_err());
    assert_eq!(read(&place, "notes.txt"), b"one");
    assert!(place.trash(None, 10).unwrap().items.is_empty());
}

#[test]
fn a_put_to_a_name_taken_is_refused_before_any_byte() {
    let (dir, place) = place();
    put(&place, "photo.jpg", b"jpeg").unwrap();
    assert!(matches!(
        place.begin_put("photo.jpg", None),
        Err(Error::Conflict(_))
    ));
    assert_eq!(tmp_left(&dir), 0);
    // A name taken in another case while the bytes came: refused at the end.
    let mut upload = place.begin_put("notes.txt", None).unwrap();
    upload.file().write_all(b"n").unwrap();
    fs::write(dir.path().join("Notes.txt"), b"N").unwrap();
    assert!(matches!(upload.commit(), Err(Error::Conflict(_))));
    assert!(!dir.path().join("notes.txt").exists());
}

#[test]
fn a_rename_may_change_only_the_case_of_a_name() {
    let (dir, place) = place();
    let n = put(&place, "notes.txt", b"n").unwrap();
    let moved = place.rename("notes.txt", "Notes.txt", &n.tag).unwrap();
    assert_eq!(moved.name, "Notes.txt");
    assert!(!dir.path().join("notes.txt").exists());
    // Into another folder, a name differing only in case is still refused.
    place.mkdir("d").unwrap();
    put(&place, "d/notes.txt", b"m").unwrap();
    assert!(matches!(
        place.rename("Notes.txt", "d/NOTES.txt", &moved.tag),
        Err(Error::Conflict(_))
    ));
}
