//! `pub-drive`, the home's files (docs/drive.md).

use ciborium::Value;
use kuri_link::AppError;
use kuri_pub::drive::{
    self, AddPlaceArgs, BrowseArgs, ChangePlaceArgs, Entry, EntryPage, FolderPage, GetArgs, Group,
    LibraryFoldersArgs, ListArgs, MAX_FOLDER, MAX_LIMIT, MeetsPlaceArgs, MoveArgs, PathArgs, Place,
    PlaceKind, PlaceMet, PlaceRule, PutArgs, PutResult, RemoveArgs, RemovePlaceArgs, Removed,
    RestoreArgs, Root, TrashArgs, TrashPage, Trashed, Who, check_path, check_place_name,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::{Empty, FaultBody};
use kuri_pub::names::{MAX_NAME, MAX_PATH, check_segment};
use kuri_pub::{Code, Fault, access};

use crate::folder::{self, App, Folder};
use crate::{LARGE, WHEN, longest, longest_path};

pub const APP: App = App {
    name: drive::APP,
    methods: access::DRIVE,
    no_reply: &[drive::REMOVE_PLACE, drive::LIBRARY_FOLDERS, FORGET],
    module: include_str!("../../src/drive.rs"),
    not_methods: &["APP", "OWN_FOLDER"],
    document: include_str!("../../../../docs/drive.md"),
    served_by: &["kuri-pub-drive"],
    make,
};

/// The id of the place `Family`.
const PLACE: &str = "5f0c9a1be2d34478";
/// One of the folders the drive was given.
const ROOT: &str = "/srv";
/// Text nobody reads: a server's own way to say which content it is.
const TAG: &str = "140000000.695632c0.0.695632c0.1c9c380.801.2a";
const FILE: &[u8] = "海邊\n".as_bytes();
/// When the first thing in the trash was removed, in nanoseconds.
const REMOVED: &str = "01767254400000000000-00c0ffee00c0ffee";

fn file(name: &str, size: u64) -> Entry {
    Entry {
        name: name.into(),
        dir: false,
        size,
        modified: WHEN,
        tag: TAG.into(),
        link: false,
        bad: false,
    }
}

fn dir(name: &str) -> Entry {
    Entry {
        dir: true,
        ..file(name, 0)
    }
}

/// A path a request may name.
fn path(path: &str) -> String {
    check_path(path, true).unwrap();
    path.into()
}

fn make(f: &mut Folder) {
    browsing(f);
    bytes(f);
    changes(f);
    trash(f);
    owners(f);
    folders(f);
    setups(f);
    f.faults(
        &[
            (Code::BadName, "\"a/..\" is not a name"),
            (Code::BadRange, "offset 12 is past the end, 7"),
            (Code::NotFound, "no such place here"),
            (Code::Conflict, "it changed since"),
            (Code::SizeMismatch, "6 bytes, 7 announced"),
            (
                Code::TooLarge,
                "68719476737 bytes; this drive takes files of at most 68719476736",
            ),
            (Code::Storage, "No space left on device (os error 28)"),
            (
                Code::NoPerson,
                "this device is no one's: pair it for a person to use the drive",
            ),
            (Code::ReadOnly, "bo may read \"Films\" and not change it"),
            (
                Code::NotApart,
                "it is, holds or is inside the place \"Family\": a file would be under two rules",
            ),
            (
                Code::NotReady,
                "the drive has yet to be told which folders are the library's",
            ),
        ],
        // What it says of arguments of another shape.
        Some(AppError::BadArgs(folder::unknown_field::<PathArgs>())),
    );
}

fn browsing(f: &mut Folder) {
    let place = |id: &str, name: &str, kind, write| Place {
        place: id.into(),
        name: name.into(),
        kind,
        write,
        own: false,
    };
    let places = vec![
        Place {
            own: true,
            ..place("0d1f63b7c2a84e95", "我的", PlaceKind::Files, true)
        },
        place(PLACE, "Family", PlaceKind::Files, true),
        place("a41c07be95d2f386", "Scans", PlaceKind::Books, false),
        place("e8730b5d1f6c4a29", "Films", PlaceKind::Video, false),
        place("37d9c2f0a86b1e54", "Music", PlaceKind::Music, false),
        place("9b52e6a4d70f318c", "Games", PlaceKind::Games, true),
    ];
    f.args(drive::PLACES, "", &Empty {});
    f.reply(drive::PLACES, "", &places);
    f.reply(drive::PLACES, "empty", &Vec::<Place>::new());
    // A kind of place a later version has and this one does not.
    let read = f.later("places.reply.kind", &places, |v| {
        *folder::at(v, "kind") = Value::Text("photos".into());
    });
    assert_eq!(read[0].kind, PlaceKind::Other);

    let top = ListArgs {
        place: PLACE.into(),
        dir: path(""),
        after: None,
        limit: None,
    };
    f.args(drive::LIST, "", &top);
    let page = ListArgs {
        dir: path("照片/2026"),
        after: Some("海.jpg".into()),
        limit: Some(MAX_LIMIT),
        ..top.clone()
    };
    f.args(drive::LIST, "page", &page);
    let deepest = ListArgs {
        dir: path(&longest_path(MAX_PATH)),
        ..top
    };
    f.args(drive::LIST, "longest", &deepest);

    // A name a PC made that no new one may be like, and one that is not
    // UTF-8: listed with what can be shown of it, and no tag to act on it by.
    let bad = "notes: old.txt";
    check_segment(bad).unwrap_err();
    let entries = vec![
        file("Film.mkv", LARGE),
        Entry {
            tag: String::new(),
            bad: true,
            ..file("caf\u{fffd}.txt", 12)
        },
        Entry {
            link: true,
            ..file("latest", 9)
        },
        Entry {
            bad: true,
            ..file(bad, 340)
        },
        dir("照片"),
    ];
    assert!(entries.is_sorted_by_key(|e| e.name.clone()), "bytewise");
    let last = EntryPage {
        items: entries,
        next: None,
    };
    f.reply(drive::LIST, "", &last);
    let next = EntryPage {
        items: vec![file("Film.mkv", LARGE)],
        next: Some("Film.mkv".into()),
    };
    f.reply(drive::LIST, "next", &next);
    let none = EntryPage {
        items: vec![],
        next: None,
    };
    f.reply(drive::LIST, "empty", &none);

    let at = |path: &str| PathArgs {
        place: PLACE.into(),
        path: self::path(path),
    };
    f.args(drive::STAT, "", &at("Film.mkv"));
    f.reply(drive::STAT, "", &file("Film.mkv", LARGE));
    f.args(drive::STAT, "longest", &at(&longest_path(MAX_PATH)));
    // The top of a place, whose name is empty as its path is.
    f.args(drive::STAT, "top", &at(""));
    f.reply(drive::STAT, "top", &dir(""));
    f.args(drive::MKDIR, "", &at("照片/2026"));
    f.reply(drive::MKDIR, "", &dir("2026"));
}

fn bytes(f: &mut Folder) {
    let get = GetArgs {
        place: PLACE.into(),
        path: path("照片/海.txt"),
        offset: None,
        tag: None,
    };
    f.args(drive::GET, "", &get);
    let resumed = GetArgs {
        path: path("Film.mkv"),
        offset: Some(LARGE - 1),
        tag: Some(TAG.into()),
        ..get
    };
    f.args(drive::GET, "resumed", &resumed);
    f.stream(drive::GET, FILE);

    let put = PutArgs {
        place: PLACE.into(),
        path: path("照片/海.txt"),
        size: FILE.len() as u64,
        replace: None,
    };
    f.args(drive::PUT, "", &put);
    let replace = PutArgs {
        path: path("Film.mkv"),
        size: LARGE,
        replace: Some(TAG.into()),
        ..put
    };
    f.args(drive::PUT, "replace", &replace);
    f.stream(drive::PUT, FILE);
    let kept = PutResult::Kept {
        entry: file("海.txt", FILE.len() as u64),
    };
    f.result(drive::PUT, "", &kept);
    let refused = Fault::new(Code::SizeMismatch, "6 bytes, 7 announced");
    f.result(drive::PUT, "error", &PutResult::from(refused));
}

fn changes(f: &mut Folder) {
    let from_to = MoveArgs {
        place: PLACE.into(),
        from: path("Film.mkv"),
        to: path("片/海.mkv"),
        tag: TAG.into(),
    };
    f.args(drive::MOVE, "", &from_to);
    f.reply(drive::MOVE, "", &file("海.mkv", LARGE));
    let away = RemoveArgs {
        place: PLACE.into(),
        path: path("片/海.mkv"),
        tag: TAG.into(),
    };
    f.args(drive::REMOVE, "", &away);
    let trashed = Removed {
        trashed: REMOVED.into(),
    };
    f.reply(drive::REMOVE, "", &trashed);
    let back = RestoreArgs {
        place: PLACE.into(),
        trashed: REMOVED.into(),
    };
    f.args(drive::RESTORE, "", &back);
    f.reply(drive::RESTORE, "", &file("海.mkv", LARGE));
}

fn trash(f: &mut Folder) {
    let args = TrashArgs {
        place: PLACE.into(),
        after: None,
        limit: None,
    };
    f.args(drive::TRASH, "", &args);
    let page = TrashArgs {
        after: Some(REMOVED.into()),
        limit: Some(1),
        ..args
    };
    f.args(drive::TRASH, "page", &page);
    let film = Trashed {
        trashed: REMOVED.into(),
        path: path("片/海.mkv"),
        removed: WHEN,
        dir: false,
        size: LARGE,
    };
    let folder = Trashed {
        trashed: "01767254399000000000-0123456789abcdef".into(),
        path: path("舊照片"),
        removed: WHEN - 1000,
        dir: true,
        size: 0,
    };
    let page = |items, next| TrashPage { items, next };
    f.reply(drive::TRASH, "", &page(vec![film.clone(), folder], None));
    f.reply(
        drive::TRASH,
        "next",
        &page(vec![film], Some(REMOVED.into())),
    );
    f.reply(drive::TRASH, "empty", &page(vec![], None));
}

fn who(group: Group, persons: &[&str]) -> Who {
    Who {
        group,
        persons: persons.iter().map(|p| (*p).to_owned()).collect(),
    }
}

/// `name`, which a place may have.
fn called(name: &str) -> String {
    check_place_name(name).unwrap();
    name.into()
}

/// What an owner is told and asks of the places.
fn owners(f: &mut Folder) {
    let family = PlaceRule {
        place: PLACE.into(),
        name: called("Family"),
        kind: PlaceKind::Files,
        root: ROOT.into(),
        dir: path("家/family"),
        each: false,
        read: Group::Everyone.into(),
        write: who(Group::Adults, &["bo"]),
        only_read: false,
        closed: None,
        tag: "4".into(),
    };
    let mine = PlaceRule {
        place: "0d1f63b7c2a84e95".into(),
        name: called("我的"),
        dir: path("home"),
        each: true,
        write: Group::Everyone.into(),
        tag: "1".into(),
        ..family.clone()
    };
    let films = PlaceRule {
        place: "e8730b5d1f6c4a29".into(),
        name: called("Films"),
        kind: PlaceKind::Video,
        root: "/media/films".into(),
        dir: path(""),
        read: Group::Adults.into(),
        write: Group::Nobody.into(),
        only_read: true,
        tag: "2".into(),
        ..family.clone()
    };
    let gone = PlaceRule {
        place: "9b52e6a4d70f318c".into(),
        name: called("Games"),
        kind: PlaceKind::Games,
        dir: path("games"),
        read: Group::Owners.into(),
        write: Group::Owners.into(),
        closed: Some(FaultBody {
            code: Code::NotFound.as_str().into(),
            detail: "the folder \"games\" in /srv is not there".into(),
        }),
        tag: "3".into(),
        ..family.clone()
    };
    f.args(drive::ALL_PLACES, "", &Empty {});
    let all = vec![mine.clone(), films, gone, family.clone()];
    f.reply(drive::ALL_PLACES, "", &all);
    f.reply(drive::ALL_PLACES, "empty", &Vec::<PlaceRule>::new());
    // A group a later version has and this one does not.
    let read = f.later("all_places.reply.group", &all, |v| {
        let read = folder::at(v, "read");
        *folder::at(read, "group") = Value::Text("guests".into());
    });
    assert_eq!(read[0].read.group, Group::Other);

    // As little as can be said: it is the owners' until they say more.
    let least = AddPlaceArgs {
        root: ROOT.into(),
        dir: path("家/family"),
        name: called("Family"),
        kind: None,
        each: false,
        read: None,
        write: None,
    };
    f.args(drive::ADD_PLACE, "", &least);
    let new = PlaceRule {
        read: Group::Owners.into(),
        write: Group::Owners.into(),
        tag: "3".into(),
        ..family.clone()
    };
    f.reply(drive::ADD_PLACE, "", &new);
    let each = AddPlaceArgs {
        dir: path("home"),
        name: called("我的"),
        kind: Some(PlaceKind::Files),
        each: true,
        read: Some(Group::Everyone.into()),
        write: Some(Group::Everyone.into()),
        ..least.clone()
    };
    f.args(drive::ADD_PLACE, "each", &each);
    f.reply(drive::ADD_PLACE, "each", &mine);
    let longest = AddPlaceArgs {
        root: format!("/{}", longest_path(MAX_FOLDER - 1)),
        dir: path(&longest_path(MAX_PATH)),
        name: called(&longest(MAX_NAME)),
        ..least
    };
    f.args(drive::ADD_PLACE, "longest", &longest);

    let open = ChangePlaceArgs {
        place: PLACE.into(),
        tag: new.tag.clone(),
        name: None,
        kind: None,
        read: Some(Group::Everyone.into()),
        write: Some(who(Group::Adults, &["bo"])),
    };
    f.args(drive::CHANGE_PLACE, "", &open);
    f.reply(drive::CHANGE_PLACE, "", &family);
    let renamed = ChangePlaceArgs {
        tag: family.tag.clone(),
        name: Some(called("Ana & Bo")),
        kind: Some(PlaceKind::Music),
        read: None,
        write: None,
        ..open
    };
    f.args(drive::CHANGE_PLACE, "name", &renamed);
    let away = RemovePlaceArgs {
        place: PLACE.into(),
        tag: family.tag,
    };
    f.args(drive::REMOVE_PLACE, "", &away);
}

/// How an owner finds a folder to make a place of.
fn folders(f: &mut Folder) {
    f.args(drive::ROOTS, "", &Empty {});
    let root = |root: &str| Root { root: root.into() };
    f.reply(drive::ROOTS, "", &vec![root(ROOT), root("/media/films")]);

    let top = BrowseArgs {
        root: ROOT.into(),
        dir: path(""),
        after: None,
        limit: None,
    };
    f.args(drive::BROWSE, "", &top);
    let page = BrowseArgs {
        dir: path("照片/2026"),
        after: Some("海".into()),
        limit: Some(MAX_LIMIT),
        ..top
    };
    f.args(drive::BROWSE, "page", &page);
    let folder = |name: &str, free, place: Option<&str>| drive::Folder {
        name: name.into(),
        free,
        place: place.map(str::to_owned),
        bad: false,
    };
    // One that is a place, one that holds a place, one whose name is not
    // UTF-8, and one to pick.
    let items = vec![
        drive::Folder {
            bad: true,
            ..folder("caf\u{fffd}", false, None)
        },
        folder("home", false, Some("0d1f63b7c2a84e95")),
        folder("家", false, None),
        folder("照片", true, None),
    ];
    assert!(items.is_sorted_by_key(|i| i.name.clone()), "bytewise");
    let of = |free, place: Option<&str>, items, next: Option<&str>| FolderPage {
        free,
        place: place.map(str::to_owned),
        items,
        next: next.map(str::to_owned),
    };
    f.reply(drive::BROWSE, "", &of(false, None, items, None));
    let first = vec![folder("一月", true, None)];
    f.reply(drive::BROWSE, "next", &of(true, None, first, Some("一月")));
    f.reply(drive::BROWSE, "empty", &of(true, None, vec![], None));
    let inside = of(false, Some(PLACE), vec![], None);
    f.reply(drive::BROWSE, "place", &inside);
}

/// What the home's setup asks.
fn setups(f: &mut Folder) {
    let books = MeetsPlaceArgs {
        folder: "/srv/books".into(),
    };
    f.args(drive::MEETS_PLACE, "", &books);
    let met = PlaceMet {
        place: PLACE.into(),
        name: called("Family"),
    };
    f.reply(drive::MEETS_PLACE, "", &vec![met]);
    f.reply(drive::MEETS_PLACE, "none", &Vec::<PlaceMet>::new());
    let told = LibraryFoldersArgs {
        folders: vec!["/srv/books".into(), "/srv/漫畫".into()],
    };
    f.args(drive::LIBRARY_FOLDERS, "", &told);
    let none = LibraryFoldersArgs { folders: vec![] };
    f.args(drive::LIBRARY_FOLDERS, "none", &none);
    let gone = ForgetArgs {
        person: "ana".into(),
        number: 7,
    };
    f.args(FORGET, "", &gone);
}

/// What is put is what its arguments say, and what comes back is its entry.
#[test]
fn a_put_sends_as_many_bytes_as_it_says() {
    let folder = Folder::of(&APP);
    let of = |name: &str| folder.files()[name].as_slice();
    let args: PutArgs = folder::read("args", of("put.args.cbor"));
    assert_eq!(args.size, of("put.stream.bin").len() as u64);
    let result: PutResult = folder::read("reply", of("put.reply.cbor"));
    assert_eq!(result.into_result().unwrap().size, args.size);
}
