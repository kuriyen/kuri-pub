//! The place's folder, on a real directory: links, odd names, races with a
//! writer that is not the drive, and what a failed write leaves.

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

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

/// Whether this machine can only link, as the drive finds it at its start.
fn only_links() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        Place::of(opened(dir.path())).ready().unwrap().linking
    })
}

fn place() -> (tempfile::TempDir, Place) {
    let dir = tempfile::tempdir().unwrap();
    let place = Place::of(opened(dir.path()));
    let place = if LINKING.get() || only_links() {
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

/// How many slots the trash has, whole or not.
fn slots(dir: &tempfile::TempDir) -> usize {
    fs::read_dir(dir.path().join(OWN_FOLDER).join("trash"))
        .map(|r| r.count())
        .unwrap_or(0)
}

/// What `n` devices are told who all do `f` at once.
fn at_once<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let start = std::sync::Barrier::new(n);
    std::thread::scope(|s| {
        let all: Vec<_> = (0..n)
            .map(|i| {
                let (start, f) = (&start, &f);
                s.spawn(move || {
                    start.wait();
                    f(i)
                })
            })
            .collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    })
}

/// The one of `told` that did it; each of the others was told `why`.
fn only<T: std::fmt::Debug>(told: Vec<Result<T, Error>>, why: &Error) -> T {
    let (done, not): (Vec<_>, Vec<_>) = told.into_iter().partition(Result::is_ok);
    assert_eq!(done.len(), 1, "one does it: {done:?}, {not:?}");
    for e in not {
        assert_eq!(&e.unwrap_err(), why);
    }
    done.into_iter().next().unwrap().unwrap()
}

/// `place`, slow at every moment something else could get in between.
fn slow(place: Place) -> Place {
    place.hooked(|_| std::thread::sleep(std::time::Duration::from_millis(5)))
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
    let ana = Place::own_of(&all, "ana", true).unwrap().ready().unwrap();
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
    let mut upload = place.begin_put("half.bin", 1, None).unwrap();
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
        place.begin_put("a", 1, Some(&seen.tag)),
        Err(Error::Conflict(_))
    ));
    assert_eq!(tmp_left(&dir), 0);
    // Made stale while the bytes came: refused at the commit.
    let seen = place.stat("a").unwrap();
    let mut upload = place.begin_put("a", 1, Some(&seen.tag)).unwrap();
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
    a_file_a_pc_makes_in_the_middle_of_a_replace_is_kept();
    what_cannot_go_back_stays_in_the_trash();
    of_many_devices_at_one_name_one_changes_it();
    a_file_is_there_all_the_while_it_is_replaced();
    a_folder_swapped_for_a_link_leads_nowhere();
    of_two_who_restore_one_removal_one_does();
    a_disk_that_fills_up_midway_keeps_the_old_and_nothing_of_the_new();
    names_a_windows_pc_cannot_hold_are_not_made_and_can_be_left();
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
    let mut upload = place.begin_put("d/report.pdf", 1, None).unwrap();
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
    let mut upload = place.begin_put("e/x", 1, None).unwrap();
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
    let place = place.hooked(move |moment| {
        if moment == Moment::Looked {
            tick();
            fs::write(&path, b"ONE, as a PC wrote it").unwrap();
        }
    });
    assert!(matches!(
        place.remove("notes.txt", &seen.tag),
        Err(Error::Conflict(_))
    ));
    assert_eq!(read(&place, "notes.txt"), b"ONE, as a PC wrote it");
    assert!(place.trash(None, 10).unwrap().items.is_empty());
    assert_eq!(slots(&dir), 0, "no slot is left behind");
}

#[test]
fn a_write_between_the_last_look_and_a_replace_keeps_the_file() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let path = dir.path().join("notes.txt");
    let place = place.hooked(move |moment| {
        if moment == Moment::Looked {
            tick();
            fs::write(&path, b"ONE").unwrap();
        }
    });
    let mut upload = place.begin_put("notes.txt", 1, Some(&seen.tag)).unwrap();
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
    let mut upload = place.begin_put("notes.txt", 1, Some(&seen.tag)).unwrap();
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
        place.begin_put("photo.jpg", 1, None),
        Err(Error::Conflict(_))
    ));
    assert_eq!(tmp_left(&dir), 0);
    // A name taken in another case while the bytes came: refused at the end.
    let mut upload = place.begin_put("notes.txt", 1, None).unwrap();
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

/// Without `RENAME_NOREPLACE` a file has both its names for an instant. A PC
/// that saves in it, by renaming a new file over the old name, loses nothing.
#[test]
fn a_file_a_pc_saves_in_the_middle_of_a_move_is_kept() {
    let (dir, place) = place();
    let seen = put(&place, "plan.txt", b"one").unwrap();
    let path = dir.path().join("plan.txt");
    let place = place.linking().hooked(move |moment| {
        if moment == Moment::Linked {
            let new = path.with_extension("new");
            fs::write(&new, b"as a PC saved it").unwrap();
            fs::rename(&new, &path).unwrap();
        }
    });
    place.rename("plan.txt", "old plan.txt", &seen.tag).unwrap();
    assert_eq!(read(&place, "old plan.txt"), b"one");
    assert_eq!(read(&place, "plan.txt"), b"as a PC saved it");
    assert_eq!(slots(&dir), 0);

    // Or removes it: the move is done all the same.
    let seen = place.stat("old plan.txt").unwrap();
    let path = dir.path().join("old plan.txt");
    let place = place.hooked(move |moment| {
        if moment == Moment::Linked {
            fs::remove_file(&path).unwrap();
        }
    });
    place.rename("old plan.txt", "kept.txt", &seen.tag).unwrap();
    assert_eq!(read(&place, "kept.txt"), b"one");
    assert_eq!(slots(&dir), 0);
}

#[test]
fn a_file_a_pc_makes_in_the_middle_of_a_replace_is_kept() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let path = dir.path().join("notes.txt");
    let place = place.hooked(move |moment| {
        if moment == Moment::Taken {
            fs::write(&path, b"a PC's").unwrap();
        }
    });
    assert_eq!(
        place.put("notes.txt", 3, Some(&seen.tag), &mut &b"two"[..]),
        Err(taken())
    );
    assert_eq!(read(&place, "notes.txt"), b"a PC's");
    // The one before it has no name to go back to, and is not lost either.
    let trash = place.trash(None, 10).unwrap();
    assert_eq!((trash.items.len(), trash.items[0].size), (1, 3));
    assert_eq!(tmp_left(&dir), 0);
}

#[test]
fn what_cannot_go_back_stays_in_the_trash() {
    let (dir, place) = place();
    let seen = put(&place, "notes.txt", b"one").unwrap();
    let path = dir.path().join("notes.txt");
    // Written between the look and the move, and its name taken again
    // before it can go back.
    let place = place.hooked(move |moment| match moment {
        Moment::Looked => {
            tick();
            fs::write(&path, b"written").unwrap();
        }
        Moment::Taken => fs::write(&path, b"new").unwrap(),
        _ => {}
    });
    assert_eq!(place.remove("notes.txt", &seen.tag), Err(changed()));
    assert_eq!(read(&place, "notes.txt"), b"new");
    let trash = place.trash(None, 10).unwrap();
    assert_eq!((trash.items.len(), trash.items[0].size), (1, 7));
}

/// Devices at one name at once: as if one came after another. One does what
/// it asked, and each of the others is told why not, never that the file it
/// sees is not there.
#[test]
fn of_many_devices_at_one_name_one_changes_it() {
    let (dir, place) = place();
    let place = slow(place);
    let new = |i: usize| format!("from {i}").into_bytes();
    let made = only(
        at_once(6, |i| put(&place, "plan.txt", &new(i)).map(|_| i)),
        &taken(),
    );
    assert_eq!(read(&place, "plan.txt"), new(made));

    let seen = place.stat("plan.txt").unwrap();
    let kept = only(
        at_once(6, |i| {
            place
                .put("plan.txt", 6, Some(&seen.tag), &mut &new(i)[..])
                .map(|_| i)
        }),
        &changed(),
    );
    assert_eq!(read(&place, "plan.txt"), new(kept));
    assert_eq!(
        place.trash(None, 10).unwrap().items.len(),
        1,
        "one replaced"
    );
    assert_eq!(tmp_left(&dir), 0);

    // One name in many cases is one name on a PC.
    let one = |made: Vec<Result<Entry, Error>>| {
        assert_eq!(made.iter().filter(|r| r.is_ok()).count(), 1, "{made:?}");
        made.into_iter().find_map(Result::ok).unwrap()
    };
    let cases = ["report", "Report", "REPORT", "rEport", "reporT", "repOrt"];
    one(at_once(6, |i| put(&place, cases[i], b"r")));
    only(at_once(6, |_| place.mkdir("photos")), &taken());
    let cases = ["films", "Films", "FILMS", "fIlms", "filmS", "fiLms"];
    let films = one(at_once(6, |i| place.mkdir(cases[i])));
    let away = |i: usize| format!("{}/{i}", films.name);
    let seen: Vec<_> = (0..6).map(|i| put(&place, &away(i), b"f")).collect();
    let cases = ["list", "List", "LIST", "lIst", "lisT", "liSt"];
    one(at_once(6, |i| {
        place.rename(&away(i), cases[i], &seen[i].as_ref().unwrap().tag)
    }));

    // Removed, moved and replaced by different devices: only one of them.
    let seen = place.stat("plan.txt").unwrap();
    let done = at_once(6, |i| match i % 3 {
        0 => place.remove("plan.txt", &seen.tag).is_ok(),
        1 => place.rename("plan.txt", "moved.txt", &seen.tag).is_ok(),
        _ => place
            .put("plan.txt", 3, Some(&seen.tag), &mut &b"new"[..])
            .is_ok(),
    });
    assert_eq!(done.iter().filter(|done| **done).count(), 1, "{done:?}");
}

/// Between a replaced file's move into the trash and the new one's into its
/// place, no file has the name: no device is told so, whatever it asks just
/// then.
#[test]
fn a_file_is_there_all_the_while_it_is_replaced() {
    type Look = fn(&Place) -> bool;
    let looks: [(&str, Look); 4] = [
        ("stat", |place| place.stat("a").is_ok()),
        ("open", |place| place.open_file("a", None).is_ok()),
        ("list", |place| {
            names_of(&place.list("", None, 10).unwrap()) == ["a"]
        }),
        // Told that it is there, and never that the name is free.
        ("put", |place| {
            place.begin_put("a", 1, None).err() == Some(taken())
        }),
    ];
    for (what, look) in looks {
        let (_dir, place) = place();
        let seen = put(&place, "a", b"0").unwrap();
        let (middle, in_the_middle) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let answered = Mutex::new(answered);
        // Until the look is answered, which it is not before the change is
        // over: only so long, then.
        let place = place.hooked(move |moment| {
            if moment == Moment::Taken {
                let _ = middle.send(());
                let answered = answered.lock().unwrap();
                let _ = answered.recv_timeout(Duration::from_millis(300));
            }
        });
        std::thread::scope(|s| {
            let replaced = s.spawn(|| place.put("a", 1, Some(&seen.tag), &mut &b"1"[..]));
            in_the_middle.recv().unwrap();
            let there = look(&place);
            let _ = answer.send(());
            replaced.join().unwrap().unwrap();
            assert!(there, "{what}");
        });
    }
}

#[test]
fn a_folder_swapped_for_a_link_leads_nowhere() {
    let (dir, place) = place();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("file"), b"theirs").unwrap();
    fs::write(outside.path().join("only theirs"), b"theirs").unwrap();
    let at = |name: &str| dir.path().join(name);
    fs::create_dir(at("d")).unwrap();
    fs::write(at("d/file"), b"ours").unwrap();
    symlink(outside.path(), at("link")).unwrap();
    std::thread::scope(|s| {
        let place = &place;
        let asked = s.spawn(move || {
            let (mut ours, mut i) = (0, 0);
            // Until it was the folder at least once, however the two take
            // turns.
            while i < 150 || (ours == 0 && i < 100_000) {
                if let Ok((mut file, _)) = place.open_file("d/file", None) {
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes).unwrap();
                    assert_eq!(bytes, b"ours");
                    ours += 1;
                }
                assert!(place.stat("d/only theirs").is_err());
                if let Ok(page) = place.list("d", None, 10) {
                    assert!(!names_of(&page).contains(&"only theirs"), "{page:?}");
                }
                if i < 150 {
                    let _ = place.mkdir(&format!("d/made {i}"));
                    let _ = put(place, &format!("d/put {i}"), b"x");
                }
                for (from, to) in [("d/file", "d/moved"), ("d/moved", "d/file")] {
                    if let Ok(seen) = place.stat(from) {
                        let _ = place.rename(from, to, &seen.tag);
                    }
                }
                i += 1;
            }
            ours
        });
        // `d` is the folder, then nothing, then the link, then nothing.
        while !asked.is_finished() {
            fs::rename(at("d"), at("away")).unwrap();
            fs::rename(at("link"), at("d")).unwrap();
            fs::rename(at("d"), at("link")).unwrap();
            fs::rename(at("away"), at("d")).unwrap();
        }
        assert!(asked.join().unwrap() > 0, "it was the folder at times");
    });
    let mut left: Vec<_> = fs::read_dir(outside.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["file", "only theirs"], "nothing made or taken there");
    assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"theirs");
}

#[test]
fn the_drives_own_folder_is_never_a_link() {
    for link in [OWN_FOLDER, ".kuri-drive/tmp", ".kuri-drive/trash"] {
        let (dir, place) = place();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("theirs"), b"theirs").unwrap();
        if link != OWN_FOLDER {
            fs::create_dir(dir.path().join(OWN_FOLDER)).unwrap();
        }
        symlink(outside.path(), dir.path().join(link)).unwrap();
        // What an earlier run left is cleared at the start: not there.
        assert!(place.ready().is_err(), "{link}");
        assert!(outside.path().join("theirs").exists(), "{link}");
    }
}

/// No path climbs out of its place, whichever method is given it.
#[test]
fn no_path_leaves_its_place() {
    let (dir, place) = place();
    let d = place.mkdir("d").unwrap();
    let a = put(&place, "d/a", b"a").unwrap();
    let top = dir.path().file_name().unwrap().to_str().unwrap();
    for path in [
        "..",
        "../x",
        "d/..",
        "d/../..",
        "d/../../x",
        ".",
        "./d",
        "d/.",
        "d/./a",
        "/",
        "/etc/passwd",
        "d/",
        "d//a",
        "d/a\0",
        &format!("../{top}/d/a"),
    ] {
        let bad = |what: &str, e: Option<Error>| {
            assert!(
                matches!(e, Some(Error::BadName(_))),
                "{what} {path:?}: {e:?}"
            );
        };
        bad("list", place.list(path, None, 10).err());
        bad("stat", place.stat(path).err());
        bad("get", place.open_file(path, None).err());
        bad("put", place.begin_put(path, 1, None).err());
        bad("replace", place.begin_put(path, 1, Some(&a.tag)).err());
        bad("mkdir", place.mkdir(path).err());
        bad("move", place.rename(path, "x", &a.tag).err());
        bad("move to", place.rename("d/a", path, &a.tag).err());
        bad("remove", place.remove(path, &d.tag).err());
        bad("restore", place.restore(path).err());
    }
    // The top is a folder to list, and nothing to change.
    assert!(place.list("", None, 10).is_ok() && place.stat("").is_ok());
    assert!(place.begin_put("", 1, None).is_err());
    assert!(place.mkdir("").is_err() && place.remove("", &d.tag).is_err());
    assert_eq!(read(&place, "d/a"), b"a");
    assert_eq!((slots(&dir), tmp_left(&dir)), (0, 0));
}

/// A disk mounted inside a place: here `/proc`, which every root has, and
/// where no folder can be made whatever the drive tries.
#[test]
fn a_folder_on_another_file_system_is_only_read() {
    let place = Place::of(opened(std::path::Path::new("/")));
    assert!(place.stat("proc/version").is_ok());
    let e = place.mkdir("proc/kuri").unwrap_err().to_string();
    assert!(e.contains("another file system"), "{e}");
}

#[test]
fn a_very_large_folder_is_listed_a_page_at_a_time_while_it_changes() {
    let (dir, place) = place();
    let at = |name: &str| dir.path().join(name);
    for i in 0..3000 {
        fs::write(at(&format!("{i:04}")), b"").unwrap();
    }
    for limit in [1000, 299] {
        let (mut seen, mut after, mut pages) = (Vec::new(), None, 0);
        loop {
            let page = place.list("", after.as_deref(), limit).unwrap();
            assert!(page.items.len() <= limit as usize);
            seen.extend(page.items.into_iter().map(|e| e.name));
            pages += 1;
            // Names come before where the listing is, and after it, and go.
            fs::write(at(&format!("0000 {limit} {pages}")), b"").unwrap();
            fs::write(at(&format!("9 {limit} {pages}")), b"").unwrap();
            fs::remove_file(at(&format!("9 {limit} {pages}"))).unwrap();
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert!(seen.is_sorted(), "in order, and none twice");
        seen.dedup();
        let stayed = seen.iter().filter(|name| name.len() == 4).count();
        assert_eq!(stayed, 3000, "each that was there all the while");
        assert_eq!(pages, seen.len().div_ceil(limit as usize));
    }
    // A whole page gone between its names being read and being looked at.
    let gone = std::sync::atomic::AtomicBool::new(false);
    let path = dir.path().to_owned();
    let place = place.hooked(move |moment| {
        if moment == Moment::Listed && !gone.swap(true, std::sync::atomic::Ordering::SeqCst) {
            for i in 100..110 {
                fs::remove_file(path.join(format!("{i:04}"))).unwrap();
            }
        }
    });
    let page = place.list("", Some("0099"), 10).unwrap();
    assert_eq!(names_of(&page)[0], "0110", "what follows it");
}

#[test]
fn the_trash_is_shown_a_page_at_a_time_and_only_whole() {
    let (dir, place) = place();
    let mut ids = Vec::new();
    for i in 0..7 {
        let name = format!("{i}.txt");
        let seen = put(&place, &name, b"x").unwrap();
        ids.push(place.remove(&name, &seen.tag).unwrap());
    }
    ids.reverse();
    let (mut seen, mut after) = (Vec::new(), None);
    for _ in 0..10 {
        let page = place.trash(after.as_deref(), 3).unwrap();
        assert!(!page.items.is_empty() && page.items.len() <= 3);
        seen.extend(page.items.into_iter().map(|t| t.trashed));
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, ids, "each once, newest first");

    // Records that are not what the drive writes: whoever changed them on
    // the host, nothing is put anywhere by them.
    let trash = dir.path().join(OWN_FOLDER).join("trash");
    let long = vec![b'x'; 5000];
    let odd: [&[u8]; 9] = [
        b"",
        b"..",
        b"../out",
        b"d/../../out",
        b"/tmp/out",
        b".kuri-drive/tmp/out",
        b"nul\0",
        b"caf\xe9",
        &long,
    ];
    for (i, record) in odd.iter().enumerate() {
        let slot = trash.join(format!("9000000000000000000{i}-odd"));
        fs::create_dir(&slot).unwrap();
        fs::write(slot.join("path"), record).unwrap();
        fs::write(slot.join("item"), b"kept").unwrap();
    }
    // One whose record is a link, one with no record, one with no item.
    for (i, what) in ["link", "none", "empty"].iter().enumerate() {
        let slot = trash.join(format!("9100000000000000000{i}-{what}"));
        fs::create_dir(&slot).unwrap();
        match *what {
            "link" => {
                fs::write(slot.join("item"), b"kept").unwrap();
                fs::write(slot.join("real"), b"linked.txt").unwrap();
                symlink("real", slot.join("path")).unwrap();
            }
            "none" => fs::write(slot.join("item"), b"kept").unwrap(),
            _ => fs::write(slot.join("path"), b"empty.txt").unwrap(),
        }
    }
    // They are the newest, and more than a page: it is of what follows.
    let page = place.trash(None, 3).unwrap();
    let shown: Vec<&str> = page.items.iter().map(|t| t.trashed.as_str()).collect();
    assert_eq!(shown, ids[..3]);
    for slot in fs::read_dir(&trash).unwrap() {
        let id = slot.unwrap().file_name().into_string().unwrap();
        if id.starts_with('9') {
            assert!(place.restore(&id).is_err(), "{id}");
            assert!(!id.ends_with("odd") || trash.join(&id).join("item").exists());
        }
    }
    assert!(names_of(&place.list("", None, 10).unwrap()).is_empty());
    assert!(!dir.path().parent().unwrap().join("out").exists());
}

/// A page of the trash fits one answer, however long the paths in it.
#[test]
fn a_page_of_the_trash_is_never_more_than_an_answer_holds() {
    let (dir, place) = place();
    let trash = dir.path().join(OWN_FOLDER).join("trash");
    let path = ["x".repeat(200).as_str(); 5].join("/");
    for i in 0..501 {
        let slot = trash.join(format!("{i:020}-{:016x}", 0));
        fs::create_dir_all(&slot).unwrap();
        fs::write(slot.join("path"), &path).unwrap();
        fs::write(slot.join("item"), b"").unwrap();
    }
    let first = place.trash(None, kuri_pub::drive::MAX_LIMIT).unwrap();
    let mut bytes = Vec::new();
    ciborium::into_writer(&first, &mut bytes).unwrap();
    assert!(bytes.len() < 1 << 20, "{} bytes", bytes.len());
    let rest = place.trash(first.next.as_deref(), 1000).unwrap();
    assert_eq!(first.items.len() + rest.items.len(), 501);
    assert_eq!(rest.next, None);
}

#[test]
fn of_two_who_restore_one_removal_one_does() {
    let (dir, place) = place();
    let place = slow(place);
    let seen = put(&place, "a", b"a").unwrap();
    let id = place.remove("a", &seen.tag).unwrap();
    let done = at_once(4, |_| place.restore(&id));
    assert_eq!(done.iter().filter(|r| r.is_ok()).count(), 1, "{done:?}");
    assert_eq!(read(&place, "a"), b"a");
    assert_eq!(slots(&dir), 0);
}

#[test]
fn a_file_there_is_no_room_for_is_refused_before_any_byte() {
    let (dir, place) = place();
    let e = place.begin_put("film.mkv", u64::MAX, None).unwrap_err();
    assert!(e.to_string().contains("no room"), "{e}");
    let seen = put(&place, "a", b"a").unwrap();
    assert!(matches!(
        place.begin_put("a", u64::MAX, Some(&seen.tag)),
        Err(Error::Storage(_))
    ));
    assert_eq!(tmp_left(&dir), 0);
}

/// A disk may fill up with the bytes on their way, or only say so once they
/// are written out.
#[test]
fn a_disk_that_fills_up_midway_keeps_the_old_and_nothing_of_the_new() {
    let (dir, place) = place();
    let seen = put(&place, "a", b"the old").unwrap();
    let full = || fs::File::options().write(true).open("/dev/full").unwrap();

    let mut upload = place.begin_put("a", 3, Some(&seen.tag)).unwrap();
    upload.file = full();
    let e = upload.file().write_all(b"new").unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    drop(upload);

    for (name, replace) in [("a", Some(seen.tag.as_str())), ("b", None)] {
        let mut upload = place.begin_put(name, 3, replace).unwrap();
        // It takes no `fsync`.
        upload.file = full();
        assert!(matches!(upload.commit(), Err(Error::Storage(_))), "{name}");
    }
    assert_eq!(names_of(&place.list("", None, 10).unwrap()), ["a"]);
    assert_eq!(place.stat("a").unwrap(), seen, "as it was");
    assert_eq!((tmp_left(&dir), slots(&dir)), (0, 0));
}

#[test]
fn a_name_longer_than_the_disk_can_hold_is_a_bad_name() {
    let (dir, place) = place();
    let a = put(&place, "a", b"a").unwrap();
    // 256 bytes, of fewer characters.
    let long = "書".repeat(85) + "x";
    for e in [
        put(&place, &long, b"x"),
        place.mkdir(&long),
        place.rename("a", &long, &a.tag),
        place.stat(&long),
    ] {
        assert!(matches!(e, Err(Error::BadName(_))), "{e:?}");
    }
    assert_eq!((tmp_left(&dir), slots(&dir)), (0, 0));
    let fits = "書".repeat(85);
    put(&place, &fits, b"x").unwrap();
    assert_eq!(read(&place, &fits), b"x");
}

/// Names no Windows PC could open over the share: none is made, by any
/// method, and one that is there already can be read and be taken away.
#[test]
fn names_a_windows_pc_cannot_hold_are_not_made_and_can_be_left() {
    let (dir, place) = place();
    put(&place, "good", b"g").unwrap();
    for bad in [
        "a:b",
        "a?",
        "a*",
        "a\"b",
        "a<b",
        "a>b",
        "a|b",
        "a\\b",
        "con",
        "NUL.txt",
        "com1",
        "Aux.tar.gz",
        "ends in.",
        "ends in ",
        "bell\u{7}",
        "e\u{301}", // é, as a Mac writes it
    ] {
        let is_bad =
            |r: Result<Entry, Error>| assert!(matches!(r, Err(Error::BadName(_))), "{bad:?}");
        is_bad(put(&place, bad, b"x"));
        is_bad(place.mkdir(bad));
        let good = place.stat("good").unwrap();
        is_bad(place.rename("good", bad, &good.tag));

        fs::write(dir.path().join(bad), b"there").unwrap();
        let page = place.list("", None, 10).unwrap();
        let there = page.items.iter().find(|e| e.name == bad).unwrap();
        assert!(there.bad, "{bad:?}");
        assert_eq!(read(&place, bad), b"there");
        // Changed under the name it has, taken out and put back.
        let there = place
            .put(bad, 3, Some(&there.tag), &mut &b"new"[..])
            .unwrap();
        let id = place.remove(bad, &there.tag).unwrap();
        let back = place.restore(&id).unwrap();
        place.rename(bad, "was bad", &back.tag).unwrap();
        assert_eq!(read(&place, "was bad"), b"new");
        fs::remove_file(dir.path().join("was bad")).unwrap();
    }
}

fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Who else may read and change what the drive makes is said by the folder
/// it is in, whatever umask the drive runs with.
#[test]
fn what_is_made_has_the_permissions_of_its_folder() {
    // Wider and narrower than the umask tests run with (022).
    for (folder, dir_mode, file_mode) in [
        (0o755, 0o755, 0o644),
        (0o2770, 0o2770, 0o660),
        (0o1777, 0o777, 0o666),
        (0o700, 0o700, 0o600),
    ] {
        let (dir, place) = place();
        set_mode(dir.path(), folder);
        place.mkdir("d").unwrap();
        put(&place, "a", b"a").unwrap();
        put(&place, "d/b", b"b").unwrap();
        let made = |name: &str| mode(&dir.path().join(name));
        assert_eq!(made("d"), dir_mode, "in {folder:o}");
        assert_eq!(
            (made("a"), made("d/b")),
            (file_mode, file_mode),
            "in {folder:o}"
        );

        // A file replaced keeps who it was for.
        for kept in [0o600, 0o751] {
            set_mode(&dir.path().join("a"), kept);
            let seen = place.stat("a").unwrap();
            place.put("a", 1, Some(&seen.tag), &mut &b"c"[..]).unwrap();
            assert_eq!(made("a"), kept);
        }
    }
    // Permissions an access list has given it stay.
    let (dir, _) = place();
    let given = dir.path().join("given");
    fs::write(&given, b"").unwrap();
    set_mode(&given, 0o640);
    permit(fs::File::open(&given).unwrap(), 0o666, None).unwrap();
    assert_eq!(mode(&given), 0o640);
}

/// Whom the access list of the place's folder names may open what is made
/// in it, though it is made for the drive alone first.
#[test]
fn an_access_list_a_folder_hands_on_is_in_force() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    // As acl(5) has them: its owner, the user 4321, its group, the most any
    // but the owner may do, and everyone else.
    let list = |owner: u16, mask: u16| {
        let mut bytes = 2u32.to_le_bytes().to_vec();
        for (tag, may, who) in [
            (0x01u16, owner, u32::MAX),
            (0x02, 7, 4321),
            (0x04, 5, u32::MAX),
            (0x10, mask, u32::MAX),
            (0x20, 0, u32::MAX),
        ] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(may.to_le_bytes());
            bytes.extend(who.to_le_bytes());
        }
        bytes
    };
    let (dir, place) = place();
    set_mode(dir.path(), 0o770);
    let handed_on = "system.posix_acl_default";
    if let Err(e) = setxattr(dir.path(), handed_on, &list(7, 7), XattrFlags::empty()) {
        eprintln!("not checked: this file system keeps no access lists ({e})");
        return;
    }
    let of = |name: &str| {
        let mut bytes = [0u8; 256];
        let path = dir.path().join(name);
        let n = getxattr(path, "system.posix_acl_access", &mut bytes[..]).unwrap();
        bytes[..n].to_vec()
    };
    put(&place, "a", b"a").unwrap();
    place.mkdir("d").unwrap();
    put(&place, "d/b", b"b").unwrap();
    assert_eq!((of("a"), of("d/b")), (list(6, 6), list(6, 6)));
    assert_eq!(of("d"), list(7, 7));
    // What waits in the drive's own folder is still for it alone.
    assert_eq!(of(OWN_FOLDER), list(7, 0));
}

/// A folder that hands on its group (setgid) does so to files that come
/// through the drive's own folder, too.
#[test]
fn a_file_has_the_group_its_folder_hands_on() {
    use std::os::unix::fs::{MetadataExt, chown};
    let (dir, place) = place();
    let d = dir.path().join("d");
    fs::create_dir(&d).unwrap();
    let group = |path: &std::path::Path| fs::metadata(path).unwrap().gid();
    set_mode(&d, 0o770);
    assert_eq!(permissions_in(&opened(&d), false).unwrap(), (0o660, None));
    set_mode(&d, 0o2770);
    let handed_on = Some(group(&d));
    assert_eq!(
        permissions_in(&opened(&d), false).unwrap(),
        (0o660, handed_on)
    );

    // Another group than what is made has by itself, if there is one that
    // who runs this test may give.
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let groups = status.lines().find_map(|l| l.strip_prefix("Groups:"));
    let other = groups
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|g| g.parse().ok())
        .find(|g| Some(*g) != handed_on && chown(&d, None, Some(*g)).is_ok());
    let Some(other) = other else {
        eprintln!("not checked on a file: who runs this test has one group to give");
        return;
    };
    set_mode(&d, 0o2770);
    put(&place, "d/a", b"a").unwrap();
    place.mkdir("d/e").unwrap();
    assert_eq!((group(&d.join("a")), group(&d.join("e"))), (other, other));
}
