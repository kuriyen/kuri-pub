//! `pub-drive`, the home's files (docs/drive.md).

use ciborium::Value;
use kuri_link::AppError;
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, ListArgs, MAX_LIMIT, MoveArgs, PathArgs, Place, PlaceKind,
    PutArgs, PutResult, RemoveArgs, Removed, RestoreArgs, TrashArgs, TrashPage, Trashed,
    check_path,
};
use kuri_pub::methods::Empty;
use kuri_pub::names::{MAX_PATH, check_segment};
use kuri_pub::{Code, Fault, access};

use crate::folder::{self, App, Folder};
use crate::{LARGE, WHEN, longest_path};

pub const APP: App = App {
    name: drive::APP,
    methods: access::DRIVE,
    no_reply: &[],
    module: include_str!("../../src/drive.rs"),
    not_methods: &["APP", "OWN_FOLDER"],
    document: include_str!("../../../../docs/drive.md"),
    served_by: &["kuri-pub-drive"],
    make,
};

const PLACE: &str = "Family";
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
    f.faults(
        &[
            (Code::BadName, "\"a/..\" is not a name"),
            (Code::BadRange, "offset 12 is past the end, 7"),
            (Code::NotFound, "no place \"Films\" here"),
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
        ],
        // What it says of arguments of another shape.
        Some(AppError::BadArgs(folder::unknown_field::<PathArgs>())),
    );
}

fn browsing(f: &mut Folder) {
    let place = |name: &str, kind, write| Place {
        place: name.into(),
        name: name.into(),
        kind,
        write,
    };
    let places = vec![
        place("我的", PlaceKind::Files, true),
        place(PLACE, PlaceKind::Files, true),
        place("Scans", PlaceKind::Books, false),
        place("Films", PlaceKind::Video, false),
        place("Music", PlaceKind::Music, false),
        place("Games", PlaceKind::Games, true),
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
