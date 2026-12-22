//! Which folders the drive shares, as the home's owners say it and setup keeps
//! it apart from the library: who may say so, what is refused, and what
//! becomes of what is under way.

mod home;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use home::{
    Setup, Stream, all, answered, call, call_as, caller, change, code, device, di, fresh, open,
    place, remove, same, service, setup, start, who, within,
};
use kuri_link::{Caller, Service, Value};
use kuri_pub::access::{self, MethodKind};
use kuri_pub::drive::{
    self, AddPlaceArgs, BrowseArgs, ChangePlaceArgs, Entry, EntryPage, FolderPage, GetArgs, Group,
    LibraryFoldersArgs, ListArgs, MAX_FOLDER, MAX_LIBRARY_FOLDERS, MAX_PERSONS, MAX_PLACES,
    MeetsPlaceArgs, PathArgs, Place, PlaceKind, PlaceMet, PlaceRule, PutArgs, RemovePlaceArgs,
    Root, Who,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub_drive::config::Config;
use kuri_pub_drive::service::Drive;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// More than a stream holds by itself, so that whoever does not read it holds
/// it up.
const BIG: usize = 4 << 20;

fn setup_service() -> Caller {
    service("setup")
}

async fn tell(s: &Setup, folders: &[&str]) -> Result<(), String> {
    let folders = folders.iter().map(|f| s.path(f)).collect();
    let args = LibraryFoldersArgs { folders };
    call_as(s, setup_service(), drive::LIBRARY_FOLDERS, args).await
}

async fn meets(s: &Setup, folder: &str) -> Result<Vec<String>, String> {
    let args = MeetsPlaceArgs {
        folder: s.path(folder),
    };
    let met: Vec<PlaceMet> = call_as(s, setup_service(), drive::MEETS_PLACE, args).await?;
    Ok(met.into_iter().map(|met| met.name).collect())
}

async fn forget(s: &Setup, person: &str, number: u64) {
    let args = ForgetArgs {
        person: person.into(),
        number,
    };
    call_as::<()>(s, setup_service(), FORGET, args)
        .await
        .unwrap();
}

async fn names(s: &Setup, who: Caller) -> Vec<String> {
    let places: Vec<Place> = call_as(s, who, drive::PLACES, ()).await.unwrap();
    places.into_iter().map(|p| p.name).collect()
}

async fn list(s: &Setup, who: Caller, place: &str) -> Result<Vec<String>, String> {
    let args = ListArgs {
        place: place.into(),
        dir: String::new(),
        after: None,
        limit: None,
    };
    let page: EntryPage = call_as(s, who, drive::LIST, args).await?;
    Ok(page.items.into_iter().map(|e| e.name).collect())
}

async fn browse(s: &Setup, dir: &str) -> Result<FolderPage, String> {
    let args = BrowseArgs {
        root: s.at(),
        dir: dir.into(),
        after: None,
        limit: None,
    };
    call_as(s, di("app"), drive::BROWSE, args).await
}

async fn put(s: &Setup, who: &str, place: &str, at: &str, bytes: &[u8]) -> Result<Entry, String> {
    let args = PutArgs {
        place: place.into(),
        path: at.into(),
        size: bytes.len() as u64,
        replace: None,
    };
    answered(&open(s, Some(who), drive::PUT, args, bytes).await?)
}

/// What is said of a folder that cannot be a place, or that met one.
fn refused<T: std::fmt::Debug>(done: Result<T, String>) -> String {
    let e = done.unwrap_err();
    assert_eq!(code(&e), "not_apart", "{e}");
    e
}

#[tokio::test]
async fn a_fresh_drive_shares_nothing_and_a_new_place_is_its_owners() {
    let mut s = fresh(true);
    for who in [caller(Some("ana")), di("app")] {
        assert_eq!(names(&s, who).await, [""; 0]);
    }
    assert!(all(&s).await.is_empty());
    let roots: Vec<Root> = call_as(&s, di("app"), drive::ROOTS, ()).await.unwrap();
    assert_eq!(roots, [Root { root: s.at() }]);

    let added = s.add(place("Family", "family")).await.unwrap();
    assert_eq!(added.read, Group::Owners.into());
    assert_eq!(added.write, Group::Owners.into());
    assert_eq!((added.kind, added.each), (PlaceKind::Files, false));
    assert_eq!((added.only_read, &added.closed), (false, &None));
    assert_eq!(all(&s).await, [added]);

    // Not an adult's, nor to be known of; an owner's on any device, even
    // one that is for looking.
    assert_eq!(names(&s, caller(Some("ana"))).await, [""; 0]);
    let e = list(&s, caller(Some("ana")), "Family").await.unwrap_err();
    let none = list(&s, caller(Some("ana")), "Nope").await.unwrap_err();
    assert_eq!((code(&e), &e), ("not_found", &none));
    for role in ["app", "setup", "page", "preview"] {
        assert_eq!(names(&s, di(role)).await, ["Family"], "{role}");
    }

    // Opened to the household, for the next request.
    let to_all = ChangePlaceArgs {
        read: Some(Group::Everyone.into()),
        write: Some(Group::Adults.into()),
        ..same(&s, "Family").await
    };
    change(&s, to_all).await.unwrap();
    put(&s, "ana", "Family", "plan.txt", b"plan").await.unwrap();
    assert_eq!(
        list(&s, caller(Some("bo")), "Family").await.unwrap(),
        ["plan.txt"]
    );
    let e = put(&s, "bo", "Family", "his.txt", b"x").await.unwrap_err();
    assert_eq!(code(&e), "read_only");
}

/// The methods of `kind` in the table.
fn of(kind: MethodKind) -> impl Iterator<Item = &'static str> {
    let ones = move |m: &&access::Method| m.kind == kind;
    access::DRIVE.iter().filter(ones).map(|m| m.name)
}

/// Arguments for `method` that would do in `s`.
async fn fitting(s: &Setup, method: &str) -> Value {
    let family = s.rule("Family").await;
    match method {
        drive::BROWSE => s.by_id(BrowseArgs {
            root: s.at(),
            dir: String::new(),
            after: None,
            limit: None,
        }),
        drive::ADD_PLACE => s.by_id(AddPlaceArgs {
            root: s.at(),
            ..place("New", "new")
        }),
        drive::CHANGE_PLACE => s.by_id(same(s, "Family").await),
        drive::REMOVE_PLACE => s.by_id(RemovePlaceArgs {
            place: family.place,
            tag: family.tag,
        }),
        drive::MEETS_PLACE => s.by_id(MeetsPlaceArgs {
            folder: s.path("family"),
        }),
        drive::LIBRARY_FOLDERS => s.by_id(LibraryFoldersArgs { folders: vec![] }),
        FORGET => s.by_id(ForgetArgs {
            person: "bo".into(),
            number: 1,
        }),
        _ => s.by_id(()),
    }
}

/// The everyday page is code the home's assistant may rewrite, so not even an
/// owner says there what is shared. What is refused is told the same whatever
/// it asked for: neither a place's id nor a folder's name is to be had by
/// trying.
#[tokio::test]
async fn only_an_owner_in_the_app_or_at_setup_says_what_is_shared() {
    let s = setup().await;
    std::fs::create_dir(s.root.path().join("new")).unwrap();
    let kept = || std::fs::read(s.root.path().join("state/places.json")).unwrap();
    let before = kept();
    let ask = |who: Caller, method: &'static str, args: Value| {
        let drive = s.drive.clone();
        async move { drive.call(who, method.into(), args).await }
    };
    let text = |t: &str| Value::Text(t.into());
    let no_owner = |role: &str| {
        home::claiming(&[
            ("person", text("ana")),
            ("role", text(role)),
            ("household", Value::Bool(true)),
            ("minor", Value::Bool(false)),
        ])
    };
    for (who, told) in [
        (di("page"), "read_only"),
        (di("preview"), "read_only"),
        (caller(Some("ana")), "read_only"),
        (no_owner("setup"), "read_only"),
        (caller(Some("bo")), "read_only"),
        (device("di", false, false), "no_person"),
        (caller(None), "no_person"),
        (service("setup"), "no_person"),
        (service("library"), "no_person"),
    ] {
        for method in of(MethodKind::Owner) {
            let mut said = BTreeSet::new();
            for args in [fitting(&s, method).await, Value::Null, text("x")] {
                match ask(who.clone(), method, args).await {
                    Err(kuri_link::AppError::Failed(e)) => said.insert(e),
                    other => panic!("{method} of {:?}: {other:?}", who.claims),
                };
            }
            assert_eq!(said.len(), 1, "{method}: {said:?}");
            let e = said.first().unwrap();
            assert_eq!(code(e), told, "{method} of {:?}: {e}", who.claims);
        }
    }
    assert_eq!(kept(), before, "nothing was changed");
    for role in ["app", "setup"] {
        // The last removes the place, so each role has its own.
        let s = setup().await;
        std::fs::create_dir(s.root.path().join("new")).unwrap();
        for method in of(MethodKind::Owner) {
            let args = fitting(&s, method).await;
            let done = s.drive.clone().call(di(role), method.into(), args).await;
            assert!(done.is_ok(), "{method} as {role}: {done:?}");
        }
    }
}

#[tokio::test]
async fn only_setup_says_which_folders_are_the_librarys() {
    let s = setup().await;
    let methods: Vec<&str> = of(MethodKind::Service).collect();
    assert_eq!(methods.len(), 3, "{methods:?}");
    for method in methods {
        let args = fitting(&s, method).await;
        let ask = |who: Caller, args: Value| s.drive.clone().call(who, method.into(), args);
        for who in [
            di("app"),
            di("setup"),
            caller(Some("ana")),
            caller(None),
            service("library"),
            service("drive"),
        ] {
            for args in [args.clone(), Value::Null] {
                match ask(who.clone(), args).await {
                    Err(kuri_link::AppError::Failed(e)) => assert_eq!(code(&e), "read_only"),
                    other => panic!("{method} of {:?}: {other:?}", who.claims),
                }
            }
        }
        ask(setup_service(), args).await.expect(method);
    }
}

/// Until it is told which folders are the library's, the drive could share
/// one of them.
#[tokio::test]
async fn nothing_is_shared_until_the_librarys_folders_are_known() {
    let mut s = fresh(false);
    let not_ready = |e: String| assert_eq!(code(&e), "not_ready", "{e}");
    not_ready(s.add(place("Family", "family")).await.unwrap_err());
    let ask = |who, method: &'static str, args| {
        let drive = s.drive.clone();
        async move {
            match drive.call(who, method.into(), args).await {
                Err(kuri_link::AppError::Failed(e)) => e,
                other => panic!("{method}: {other:?}"),
            }
        }
    };
    not_ready(ask(caller(Some("ana")), drive::PLACES, s.by_id(())).await);
    not_ready(ask(di("app"), drive::ALL_PLACES, s.by_id(())).await);
    not_ready(ask(di("app"), drive::ROOTS, s.by_id(())).await);
    not_ready(browse(&s, "").await.unwrap_err());
    not_ready(meets(&s, "family").await.unwrap_err());
    not_ready(list(&s, caller(Some("ana")), "x").await.unwrap_err());
    let same = ChangePlaceArgs {
        place: "x".into(),
        tag: "x".into(),
        name: None,
        kind: None,
        read: None,
        write: None,
    };
    not_ready(change(&s, same).await.unwrap_err());
    let gone = RemovePlaceArgs {
        place: "x".into(),
        tag: "x".into(),
    };
    not_ready(ask(di("app"), drive::REMOVE_PLACE, s.by_id(gone)).await);
    // Whoever may not ask is told that, and not this.
    let e = ask(di("page"), drive::ALL_PLACES, s.by_id(())).await;
    assert_eq!(code(&e), "read_only");

    forget(&s, "bo", 1).await;
    not_ready(ask(caller(Some("ana")), drive::PLACES, s.by_id(())).await);
    // That there are none is said as well.
    tell(&s, &[]).await.unwrap();
    assert!(all(&s).await.is_empty());
    tell(&s, &["books"]).await.unwrap();
    s.add(place("Family", "family")).await.unwrap();
    // Told once, it knows from then on.
    let mut s = s.again(false);
    assert_eq!(names(&s, di("app")).await, ["Family"]);
    refused(s.add(place("Books", "books")).await);
}

/// Each has books in it, one way or the other.
const WITH_BOOKS: [&str; 3] = ["books", "books/kids", ""];

#[tokio::test]
async fn of_a_place_and_the_librarys_folder_whichever_is_second_is_refused() {
    let mut s = fresh(true);
    // The library first.
    for dir in WITH_BOOKS {
        let e = refused(s.add(place("Books", dir)).await);
        assert!(e.contains("age rating") || dir.is_empty(), "{e}");
    }
    assert!(all(&s).await.is_empty());

    // The place first: the folder itself, one in it, one that holds it, and
    // by a path that says nothing of it.
    std::fs::create_dir_all(s.root.path().join("family/shelf")).unwrap();
    std::fs::create_dir(s.root.path().join("more")).unwrap();
    std::os::unix::fs::symlink(s.path("family/shelf"), s.path("link")).unwrap();
    s.add(place("Family", "family")).await.unwrap();
    tell(&s, &["books"]).await.unwrap();
    let kept = || std::fs::read(s.root.path().join("state/places.json")).unwrap();
    let before = kept();
    for dir in ["family", "family/shelf", "", "link"] {
        assert_eq!(meets(&s, dir).await.unwrap(), ["Family"], "{dir}");
        for folders in [vec![dir], vec!["more", dir]] {
            let e = refused(tell(&s, &folders).await);
            assert!(e.contains("\"Family\""), "{e}");
        }
    }
    assert_eq!(kept(), before, "refused whole");
    assert_eq!(meets(&s, "more").await.unwrap(), [""; 0]);

    // What it was told is all there is to it from then on.
    tell(&s, &["more"]).await.unwrap();
    refused(s.add(place("More", "more")).await);
    // Those the config names are kept out whatever it is told.
    refused(s.add(place("Books", "books")).await);
    tell(&s, &[]).await.unwrap();
    s.add(place("More", "more")).await.unwrap();

    remove(&s, "Family").await.unwrap();
    assert_eq!(meets(&s, "family").await.unwrap(), [""; 0]);
    tell(&s, &["family"]).await.unwrap();
    refused(s.add(place("Family", "family")).await);
}

/// The two come at once, from an owner and from setup, over and over: one of
/// them is always refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_place_and_the_librarys_folder_never_both_get_through() {
    let s = Arc::new(fresh(true));
    let mut first = [0, 0];
    for round in 0..40 {
        let dir = format!("d{round}");
        std::fs::create_dir(s.root.path().join(&dir)).unwrap();
        let add = AddPlaceArgs {
            root: s.at(),
            ..place(&dir, &dir)
        };
        let (a, b) = (s.clone(), s.clone());
        let adding = async move {
            call_as::<PlaceRule>(&a, di("app"), drive::ADD_PLACE, add)
                .await
                .map(drop)
        };
        let telling = async move { tell(&b, &[dir.as_str()]).await };
        // Whichever is asked first is not always the one that is first.
        let (added, told) = if round % 2 == 0 {
            let (a, b) = (tokio::spawn(adding), tokio::spawn(telling));
            (a.await.unwrap(), b.await.unwrap())
        } else {
            let (b, a) = (tokio::spawn(telling), tokio::spawn(adding));
            (a.await.unwrap(), b.await.unwrap())
        };
        assert!(added.is_ok() != told.is_ok(), "{round}: {added:?} {told:?}");
        first[usize::from(told.is_ok())] += 1;
        refused(added.and(told));
    }
    // Both orders were seen, or this showed half of it.
    assert!(first.iter().all(|n| *n > 0), "{first:?}");
}

/// A folder of the library's that is not there could be anywhere.
#[tokio::test]
async fn a_folder_is_told_apart_only_from_what_is_there() {
    let mut s = fresh(true);
    let (books, away) = (s.path("books"), s.path("away"));
    std::fs::rename(&books, &away).unwrap();
    let e = refused(s.add(place("Family", "family")).await);
    assert!(e.contains("until it is there"), "{e}");
    let e = tell(&s, &["nope"]).await.unwrap_err();
    assert_eq!(code(&e), "not_found");
    std::fs::rename(&away, &books).unwrap();
    s.add(place("Family", "family")).await.unwrap();
    // One that is open is known to be apart, and stays so.
    std::fs::rename(&books, &away).unwrap();
    list(&s, di("app"), "Family").await.unwrap();
}

#[tokio::test]
async fn a_folder_no_place_may_be_is_refused() {
    let mut s = fresh(true);
    let r = s.root.path().to_owned();
    std::fs::create_dir_all(r.join("family/ours")).unwrap();
    std::os::unix::fs::symlink(r.join("films"), r.join("link")).unwrap();
    refused(s.add(place("State", "state")).await);
    s.add(place("Family", "family")).await.unwrap();
    // One in another's folder, and the same one again.
    for dir in ["family", "family/ours"] {
        let e = refused(s.add(place("Again", dir)).await);
        assert!(e.contains("two rules"), "{e}");
    }
    for (root, dir, told) in [
        (s.at(), "nope", "not_found"),
        (s.at(), "films/film.mkv", "not_found"),
        // A link is not followed, wherever it leads.
        (s.at(), "link", "not_found"),
        (s.at(), "../x", "bad_name"),
        (s.at(), "/etc", "bad_name"),
        (s.at(), ".kuri-drive", "bad_name"),
        (s.at(), "family/.kuri-drive", "not_found"),
        ("/etc".into(), "", "not_found"),
        (s.path("films"), "", "not_found"),
        (String::from("films"), "", "not_found"),
    ] {
        let args = AddPlaceArgs {
            root,
            ..place("New", dir)
        };
        let what = format!("{args:?}");
        let e = s.add(args).await.unwrap_err();
        assert_eq!(code(&e), told, "{what}: {e}");
    }
    assert_eq!(all(&s).await.len(), 1);
}

#[tokio::test]
async fn a_place_is_refused_a_name_or_a_list_that_says_nothing() {
    let mut s = setup().await;
    std::fs::create_dir(s.root.path().join("new")).unwrap();
    let long = |n: usize| -> Vec<String> { (0..n).map(|i| format!("p{i}")).collect() };
    let persons = |persons: Vec<String>| Who {
        group: Group::Owners,
        persons,
    };
    let new = || place("New", "new");
    for (args, told) in [
        (place("", "new"), "bad_name"),
        (place(" New", "new"), "bad_name"),
        (place("New\n", "new"), "bad_name"),
        (place("FAMILY", "new"), "bad_name"),
        (
            AddPlaceArgs {
                kind: Some(PlaceKind::Other),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                read: Some(Group::Nobody.into()),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                read: Some(Group::Other.into()),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                write: Some(Group::Other.into()),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                write: Some(who(Group::Owners, &["Not A Person"])),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                write: Some(who(Group::Nobody, &["bo"])),
                ..new()
            },
            "bad_name",
        ),
        (
            AddPlaceArgs {
                read: Some(persons(long(MAX_PERSONS + 1))),
                ..new()
            },
            "too_large",
        ),
    ] {
        let what = format!("{args:?}");
        let e = s.add(args.clone()).await.unwrap_err();
        assert_eq!(code(&e), told, "{what}: {e}");
        // Nor may one that is there be changed to it.
        let before = s.rule("Films").await;
        let to = ChangePlaceArgs {
            name: Some(args.name).filter(|name| name != "New"),
            kind: args.kind,
            read: args.read,
            write: args.write,
            ..same(&s, "Films").await
        };
        let e = change(&s, to).await.unwrap_err();
        assert_eq!(code(&e), told, "{what}: {e}");
        assert_eq!(s.rule("Films").await, before);
    }
    assert_eq!(all(&s).await.len(), 3, "none was added");
    let most = AddPlaceArgs {
        read: Some(persons(long(MAX_PERSONS))),
        ..new()
    };
    s.add(most).await.unwrap();
}

/// A later version's group, or kind, is none here. Taken for one that is, it
/// would let in more people than the owner said, or fewer.
#[tokio::test]
async fn a_group_or_a_kind_of_a_later_version_is_refused() {
    let mut s = setup().await;
    std::fs::create_dir(s.root.path().join("new")).unwrap();
    let text = |t: &str| Value::Text(t.into());
    let guests = || Value::Map(vec![(text("group"), text("guests"))]);
    let before = all(&s).await;
    for (field, value) in [
        ("kind", text("photos")),
        ("read", guests()),
        ("write", guests()),
    ] {
        let new = AddPlaceArgs {
            root: s.at(),
            ..place("New", "new")
        };
        let same = same(&s, "Family").await;
        for (method, args) in [
            (drive::ADD_PLACE, kuri_link::to_value(&new).unwrap()),
            (drive::CHANGE_PLACE, kuri_link::to_value(&same).unwrap()),
        ] {
            let Value::Map(mut args) = args else {
                panic!("arguments are a map");
            };
            args.push((text(field), value.clone()));
            let e = call_as::<PlaceRule>(&s, di("app"), method, Value::Map(args)).await;
            let e = e.unwrap_err();
            assert_eq!(code(&e), "bad_name", "{method} {field}: {e}");
            assert!(e.contains("knows no such"), "{method} {field}: {e}");
        }
    }
    assert_eq!(all(&s).await, before);
    s = s.again(true);
    assert_eq!(all(&s).await, before);
}

/// Of two owners who change one place at once, one is told, and what is not
/// named stays.
#[tokio::test]
async fn a_change_is_of_the_place_as_it_was_seen() {
    let s = setup().await;
    let seen = s.rule("Family").await;
    let renamed = ChangePlaceArgs {
        name: Some("Ours".into()),
        ..same(&s, "Family").await
    };
    let after = change(&s, renamed.clone()).await.unwrap();
    assert_eq!(after.name, "Ours");
    assert_eq!(after.place, seen.place, "its id stays");
    assert_ne!(after.tag, seen.tag);
    let as_before = PlaceRule {
        name: seen.name.clone(),
        tag: seen.tag.clone(),
        ..after.clone()
    };
    assert_eq!(as_before, seen);

    let e = change(&s, renamed).await.unwrap_err();
    assert_eq!(code(&e), "conflict");
    let gone = |tag: &str| RemovePlaceArgs {
        place: seen.place.clone(),
        tag: tag.into(),
    };
    let e = call_as::<()>(&s, di("app"), drive::REMOVE_PLACE, gone(&seen.tag))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "conflict");
    // In another case it is its own name still.
    let louder = ChangePlaceArgs {
        name: Some("OURS".into()),
        ..same(&s, "Ours").await
    };
    let after = change(&s, louder).await.unwrap();
    call_as::<()>(&s, di("app"), drive::REMOVE_PLACE, gone(&after.tag))
        .await
        .unwrap();
    let e = call_as::<()>(&s, di("app"), drive::REMOVE_PLACE, gone(&after.tag))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "not_found");
    assert_eq!(names(&s, di("app")).await, ["Mine", "Films"]);
}

#[tokio::test]
async fn what_a_removed_place_held_is_there_still() {
    let mut s = setup().await;
    let plan = put(&s, "ana", "Family", "plan.txt", b"plan").await.unwrap();
    put(&s, "ana", "Family", "old.txt", b"old").await.unwrap();
    let old: Entry = call(
        &s,
        Some("ana"),
        drive::STAT,
        PathArgs {
            place: "Family".into(),
            path: "old.txt".into(),
        },
    )
    .await
    .unwrap();
    let trash = drive::RemoveArgs {
        place: "Family".into(),
        path: "old.txt".into(),
        tag: old.tag,
    };
    call::<drive::Removed>(&s, Some("ana"), drive::REMOVE, trash)
        .await
        .unwrap();
    let id = s.rule("Family").await.place;
    remove(&s, "Family").await.unwrap();
    let e = list(&s, di("app"), "Family").await.unwrap_err();
    assert_eq!(code(&e), "not_found");
    assert!(s.root.path().join("family/plan.txt").exists());

    // Made a place again, it is another, with all that was in it; and its
    // folder was let go, so it can be at once.
    let again = s.add(place("Family", "family")).await.unwrap();
    assert_ne!(again.place, id);
    assert_eq!(list(&s, di("app"), "Family").await.unwrap(), [plan.name]);
    let args = drive::TrashArgs {
        place: "Family".into(),
        after: None,
        limit: None,
    };
    let trash: drive::TrashPage = call_as(&s, di("app"), drive::TRASH, args).await.unwrap();
    assert_eq!(trash.items.len(), 1);
}

#[tokio::test]
async fn the_places_are_there_when_the_drive_starts_again() {
    let s = setup().await;
    put(&s, "bo", "Mine", "his.txt", b"his").await.unwrap();
    let before = all(&s).await;
    let s = s.again(true);
    assert_eq!(all(&s).await, before);
    assert_eq!(
        list(&s, caller(Some("bo")), "Mine").await.unwrap(),
        ["his.txt"]
    );
}

#[tokio::test]
async fn a_folder_that_is_gone_closes_its_place_and_no_other() {
    let s = setup().await;
    let (family, away) = (s.path("family"), s.path("away"));
    std::fs::rename(&family, &away).unwrap();
    let s = s.again(true);
    let closed = s.rule("Family").await.closed.unwrap();
    assert_eq!(closed.code, "not_found");
    assert!(s.rule("Films").await.closed.is_none());
    // It is still theirs, and why it is closed is the owners' to know.
    assert!(
        names(&s, caller(Some("bo")))
            .await
            .contains(&"Family".into())
    );
    let e = list(&s, caller(Some("bo")), "Family").await.unwrap_err();
    assert_eq!(code(&e), "storage");
    assert!(!e.contains(&s.at()), "{e}");
    list(&s, caller(Some("ana")), "Films").await.unwrap();
    // It may be renamed and removed all the same, and what is not said to be
    // changed is not lost.
    let named = ChangePlaceArgs {
        name: Some("Ours".into()),
        ..same(&s, "Family").await
    };
    change(&s, named).await.unwrap();

    std::fs::rename(&away, &family).unwrap();
    let id = s.rule("Ours").await;
    assert_eq!(id.closed, None, "looked at again");
    // Or by the first request that needs it.
    std::fs::rename(&family, &away).unwrap();
    let s = s.again(true);
    std::fs::rename(&away, &family).unwrap();
    assert_eq!(
        list(&s, caller(Some("bo")), &id.place).await.unwrap(),
        [""; 0]
    );
}

/// Removed on the disk and made again while the drive runs, it is another
/// folder: what is put in it is not lost in the one that is gone.
#[tokio::test]
async fn a_folder_that_is_made_again_is_served_again() {
    let s = setup().await;
    let family = s.root.path().join("family");
    std::fs::remove_dir_all(&family).unwrap();
    let e = list(&s, caller(Some("ana")), "Family").await.unwrap_err();
    assert_eq!(code(&e), "storage");
    std::fs::create_dir(&family).unwrap();
    put(&s, "ana", "Family", "plan.txt", b"plan").await.unwrap();
    assert!(family.join("plan.txt").exists());
}

/// A root may be a link, which leads somewhere else when the drive starts
/// again: of two places that meet then, one is closed.
#[tokio::test]
async fn places_that_meet_when_the_drive_starts_are_not_both_served() {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path();
    for at in ["one/family", "two/family/ours"] {
        std::fs::create_dir_all(r.join(at)).unwrap();
    }
    let link = r.join("link");
    std::os::unix::fs::symlink(r.join("two"), &link).unwrap();
    let at = |at: &str| r.join(at).display().to_string();
    let config = format!(
        "state = {:?}\nroots = [{:?}, {:?}]\nlibrary = []\n",
        at("state"),
        at("one"),
        at("link")
    );
    let drive = || Arc::new(Drive::new(Config::parse(&config).unwrap()).unwrap());
    let mut s = Setup {
        drive: drive(),
        root: tempfile::tempdir().unwrap(),
        ids: Default::default(),
    };
    for (root, dir) in [("one", "family"), ("link", "family/ours")] {
        let args = AddPlaceArgs {
            root: at(root),
            ..place(root, dir)
        };
        s.add(args).await.unwrap();
    }
    let Setup { drive: old, .. } = s;
    drop(old);
    std::fs::create_dir(r.join("one/family/ours")).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(r.join("one"), &link).unwrap();
    let s = Setup {
        drive: drive(),
        root: tempfile::tempdir().unwrap(),
        ids: Default::default(),
    };
    assert_eq!(s.rule("one").await.closed, None);
    let closed = s.rule("link").await.closed.unwrap();
    assert_eq!(closed.code, "not_apart");
    assert!(closed.detail.contains("two rules"), "{}", closed.detail);
}

/// While the drive is stopped, a folder may have been put where it meets
/// another: neither the library's nor the drive's own is served for that.
#[tokio::test]
async fn a_place_no_longer_apart_when_the_drive_starts_is_closed() {
    let s = setup().await;
    let r = s.root.path().to_owned();
    std::fs::rename(r.join("family"), r.join("away")).unwrap();
    std::fs::rename(r.join("books"), r.join("family")).unwrap();
    std::os::unix::fs::symlink(r.join("family"), r.join("books")).unwrap();
    let s = s.again(true);
    let closed = s.rule("Family").await.closed.unwrap();
    assert_eq!(closed.code, "not_apart", "{closed:?}");
    let e = list(&s, caller(Some("bo")), "Family").await.unwrap_err();
    assert_eq!(code(&e), "storage");
}

#[tokio::test]
async fn browsing_shows_the_folders_that_may_be_picked_and_no_other() {
    let mut s = fresh(true);
    let r = s.root.path().to_owned();
    for dir in [
        "family/ours",
        "family/.kuri-drive",
        "films/old",
        "photos/2026",
        "far",
    ] {
        std::fs::create_dir_all(r.join(dir)).unwrap();
    }
    std::fs::write(r.join("a file"), b"x").unwrap();
    std::os::unix::fs::symlink(r.join("photos"), r.join("a link")).unwrap();
    std::fs::rename(r.join("books"), r.join("far/books")).unwrap();
    std::os::unix::fs::symlink(r.join("far/books"), r.join("books")).unwrap();
    s.add(place("Films", "films")).await.unwrap();
    let films = s.ids["Films"].clone();

    // Far holds the library's, so it cannot be picked, and may be looked into.
    let seen = |page: &FolderPage| -> Vec<(String, bool, bool)> {
        let items = page.items.iter();
        items
            .map(|f| (f.name.clone(), f.free, f.place.is_some()))
            .collect()
    };
    let is = |name: &str, free, place| (name.to_owned(), free, place);
    let top = browse(&s, "").await.unwrap();
    assert_eq!(
        seen(&top),
        [
            is("family", true, false),
            is("far", false, false),
            is("films", false, true),
            is("home", true, false),
            is("photos", true, false),
        ]
    );
    assert_eq!((top.free, &top.place, &top.next), (false, &None, &None));
    assert_eq!(top.items[2].place.as_deref(), Some(&*films));

    let photos = browse(&s, "photos").await.unwrap();
    assert_eq!(seen(&photos), [is("2026", true, false)]);
    assert!(photos.free);
    assert!(browse(&s, "far").await.unwrap().items.is_empty());
    // The drive's own folder in one that was a place before.
    let family = browse(&s, "family").await.unwrap();
    assert_eq!(seen(&family), [is("ours", true, false)]);
    // Nothing is said of what is in a place, its owner's folder or not.
    let inside = browse(&s, "films").await.unwrap();
    assert_eq!((inside.place, inside.free), (Some(films), false));
    assert!(inside.items.is_empty());

    // What is left out is not there, as is what is not there.
    let missing = browse(&s, "nope").await.unwrap_err();
    for dir in ["state", "far/books", "far/books/kids"] {
        let e = browse(&s, dir).await.unwrap_err();
        assert_eq!(e, missing.replace("nope", dir), "{dir}");
    }
    for (dir, told) in [
        ("..", "bad_name"),
        ("photos/../state", "bad_name"),
        ("family/.kuri-drive", "not_found"),
        ("a link", "not_found"),
        ("books", "not_found"),
        ("a file", "not_found"),
    ] {
        let e = browse(&s, dir).await.unwrap_err();
        assert_eq!(code(&e), told, "{dir}: {e}");
    }
    let elsewhere = BrowseArgs {
        root: "/".into(),
        dir: "etc".into(),
        after: None,
        limit: None,
    };
    let e = call_as::<FolderPage>(&s, di("app"), drive::BROWSE, elsewhere)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "not_found");
}

/// What the programs beside the drive keep to themselves, under a root too.
#[tokio::test]
async fn what_the_config_keeps_out_is_no_place_and_is_shown_to_no_one() {
    let Setup { drive, root, ids } = fresh(true);
    drop(drive);
    std::fs::create_dir_all(root.path().join("depot/store")).unwrap();
    let mut config = home::config(root.path(), "state", true);
    config.keep_out = vec![root.path().join("depot")];
    let drive = Arc::new(Drive::new(config).unwrap());
    let mut s = Setup { drive, root, ids };
    let shown: Vec<String> = { browse(&s, "").await.unwrap().items.into_iter() }
        .map(|f| f.name)
        .collect();
    assert_eq!(shown, ["family", "films", "home"]);
    for dir in ["depot", "depot/store"] {
        let e = s.add(place("New", dir)).await.unwrap_err();
        assert_eq!(code(&e), "not_apart", "{dir}: {e}");
        assert!(e.contains("keeps it out"), "{dir}: {e}");
        let e = browse(&s, dir).await.unwrap_err();
        assert_eq!(code(&e), "not_found", "{dir}: {e}");
    }
    // Nor the root, which holds it.
    let e = s.add(place("All", "")).await.unwrap_err();
    assert_eq!(code(&e), "not_apart", "{e}");
    s.add(place("Films", "films")).await.unwrap();
}

#[tokio::test]
async fn browsing_goes_by_pages_of_what_is_shown() {
    use std::os::unix::ffi::OsStrExt;
    let s = fresh(true);
    let dir = s.root.path().join("photos");
    for n in 0..5 {
        std::fs::create_dir_all(dir.join(format!("p{n}"))).unwrap();
        std::fs::write(dir.join(format!("p{n}.jpg")), b"x").unwrap();
    }
    std::fs::create_dir(dir.join(std::ffi::OsStr::from_bytes(b"p\xff"))).unwrap();
    // Between them, folders of the library's that no page is made of.
    let hidden: Vec<String> = (0..3).map(|n| format!("photos/p1-{n}")).collect();
    for folder in &hidden {
        std::fs::create_dir(s.root.path().join(folder)).unwrap();
    }
    let hidden: Vec<&str> = hidden.iter().map(String::as_str).collect();
    tell(&s, &hidden).await.unwrap();
    let page = |after: Option<String>| BrowseArgs {
        root: s.at(),
        dir: "photos".into(),
        after,
        limit: Some(2),
    };
    let (mut seen, mut after, mut pages) = (Vec::new(), None, 0);
    loop {
        let page: FolderPage = call_as(&s, di("app"), drive::BROWSE, page(after))
            .await
            .unwrap();
        assert!(page.items.len() <= 2);
        assert!(!page.items.is_empty() || page.next.is_none(), "{page:?}");
        seen.extend(page.items.into_iter().map(|f| (f.name, f.free, f.bad)));
        pages += 1;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    let is = |name: &str, free, bad| (name.to_owned(), free, bad);
    assert_eq!(
        seen,
        [
            is("p0", true, false),
            is("p1", true, false),
            is("p2", true, false),
            is("p3", true, false),
            is("p4", true, false),
            is("p\u{fffd}", false, true),
        ]
    );
    assert!((3..=5).contains(&pages), "{pages}");
}

/// One place with a folder for each, which not even an owner of the home looks
/// into.
#[tokio::test]
async fn each_persons_own_is_theirs_alone_and_stays_when_they_go() {
    let mut s = fresh(true);
    let added = s
        .add(AddPlaceArgs {
            each: true,
            read: Some(Group::Owners.into()),
            write: Some(who(Group::Owners, &["bo", "cy"])),
            ..place("Mine", "home")
        })
        .await
        .unwrap();
    assert!(added.each);
    let theirs: Vec<Place> = call(&s, Some("bo"), drive::PLACES, ()).await.unwrap();
    assert!(theirs[0].own && theirs[0].write);
    put(&s, "bo", "Mine", "diary.txt", b"bo's").await.unwrap();
    assert_eq!(list(&s, di("app"), "Mine").await.unwrap(), [""; 0]);
    let inside = browse(&s, "home/bo").await.unwrap();
    assert!(inside.items.is_empty() && inside.place.is_some());

    forget(&s, "bo", 4).await;
    assert_eq!(names(&s, caller(Some("bo"))).await, [""; 0]);
    assert_eq!(s.rule("Mine").await.write, who(Group::Owners, &["cy"]));
    assert_eq!(
        std::fs::read(s.root.path().join("home/bo/diary.txt")).unwrap(),
        b"bo's"
    );
    // Given the drive again and let in again, bo has what was his; and the
    // number that took it from him takes nothing any more, in this run or
    // the next.
    let back = ChangePlaceArgs {
        write: Some(who(Group::Owners, &["bo", "cy"])),
        ..same(&s, "Mine").await
    };
    change(&s, back).await.unwrap();
    let s = s.again(true);
    for number in [4, 3] {
        forget(&s, "bo", number).await;
        assert_eq!(
            list(&s, caller(Some("bo")), "Mine").await.unwrap(),
            ["diary.txt"]
        );
    }
    forget(&s, "bo", 5).await;
    assert_eq!(names(&s, caller(Some("bo"))).await, [""; 0]);
}

/// A download that has begun and waits for whoever reads it.
async fn getting(s: &Setup, who: Caller, place: &str, path: &str) -> Stream {
    let args = GetArgs {
        place: place.into(),
        path: path.into(),
        offset: None,
        tag: None,
    };
    let mut stream = start(s, who, drive::GET, args).await.unwrap();
    let mut some = [0; 1024];
    within(stream.from.read_exact(&mut some)).await.unwrap();
    stream
}

/// How much more of it comes.
async fn rest(stream: Stream) -> usize {
    stream.rest().await.len() + 1024
}

/// An upload that has begun and has half of its bytes.
async fn putting(s: &Setup, who: Caller, place: &str, path: &str) -> Stream {
    let args = PutArgs {
        place: place.into(),
        path: path.into(),
        size: BIG as u64,
        replace: None,
    };
    let mut stream = start(s, who, drive::PUT, args).await.unwrap();
    within(stream.to.write_all(&vec![7; BIG / 2]))
        .await
        .unwrap();
    stream
}

/// What it is answered, once the other half is sent if it still can be.
async fn done(mut stream: Stream) -> Result<Entry, String> {
    let _ = within(stream.to.write_all(&vec![7; BIG / 2])).await;
    let _ = within(stream.to.shutdown()).await;
    answered(&stream.rest().await)
}

fn on_its_way_in(s: &Setup, dir: &str) -> usize {
    let tmp = s.root.path().join(dir).join(".kuri-drive/tmp");
    std::fs::read_dir(tmp).unwrap().count()
}

/// How long a change may take that waits for nothing it should not.
const SOON: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_under_way_ends_only_for_whom_the_change_takes_it_from() {
    let mut s = setup().await;
    std::fs::write(s.root.path().join("family/long.mkv"), vec![1; BIG]).unwrap();
    let ana = || caller(Some("ana"));
    let cy = || caller(Some("cy"));
    let bo = || caller(Some("bo"));

    let (anas, cys) = (
        getting(&s, ana(), "Family", "long.mkv").await,
        getting(&s, cy(), "Family", "long.mkv").await,
    );
    let (bos_file, anas_file) = (
        putting(&s, bo(), "Family", "bo.bin").await,
        putting(&s, ana(), "Family", "ana.bin").await,
    );
    let bos_film = getting(&s, bo(), "Family", "long.mkv").await;
    // Cy may read it no more, and bo only read it.
    let begun = Instant::now();
    let narrower = ChangePlaceArgs {
        read: Some(who(Group::Adults, &["bo"])),
        write: Some(who(Group::Owners, &["ana"])),
        ..same(&s, "Family").await
    };
    change(&s, narrower).await.unwrap();
    assert!(begun.elapsed() < SOON, "it waited for those that go on");

    assert!(rest(cys).await < BIG, "cut short, so it is not taken whole");
    let e = done(bos_file).await.unwrap_err();
    assert_eq!(code(&e), "read_only", "{e}");
    assert_eq!(rest(anas).await, BIG);
    assert_eq!(rest(bos_film).await, BIG, "he may read it still");
    assert_eq!(done(anas_file).await.unwrap().size, BIG as u64);
    let there = list(&s, ana(), "Family").await.unwrap();
    assert_eq!(there, ["ana.bin", "long.mkv"]);
    assert_eq!(on_its_way_in(&s, "family"), 0);

    // Once the place is removed, for everyone. What is under way is over by
    // the time that is answered, so the folder can be a place again.
    let (anas, anas_file) = (
        getting(&s, ana(), "Family", "long.mkv").await,
        putting(&s, ana(), "Family", "two.bin").await,
    );
    let begun = Instant::now();
    remove(&s, "Family").await.unwrap();
    assert!(begun.elapsed() < SOON);
    assert_eq!(on_its_way_in(&s, "family"), 0);
    let again = AddPlaceArgs {
        read: Some(Group::Everyone.into()),
        write: Some(Group::Everyone.into()),
        ..place("Family", "family")
    };
    s.add(again).await.unwrap();
    assert!(rest(anas).await < BIG);
    let e = done(anas_file).await.unwrap_err();
    assert_eq!(code(&e), "not_found", "{e}");
    let there = list(&s, ana(), "Family").await.unwrap();
    assert_eq!(there, ["ana.bin", "long.mkv"]);

    // Nor does one go on for a person who is forgotten.
    let only = ChangePlaceArgs {
        read: Some(who(Group::Owners, &["bo"])),
        write: Some(who(Group::Owners, &["bo"])),
        ..same(&s, "Family").await
    };
    change(&s, only).await.unwrap();
    let bos = getting(&s, bo(), "Family", "long.mkv").await;
    forget(&s, "bo", 1).await;
    assert!(rest(bos).await < BIG);
}

/// Whether a file that has all come is kept is settled before the change is
/// answered: after that, nothing the change took away is still done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_put_in_a_place_after_its_removal_is_answered() {
    /// The rounds before the middle one send the file late, those after it
    /// remove the place late.
    const MIDDLE: u32 = 30;
    let mut s = fresh(true);
    let (mut to_put, mut to_remove) = (Duration::ZERO, Duration::ZERO);
    for round in 0..=2 * MIDDLE {
        let args = AddPlaceArgs {
            write: Some(Group::Everyone.into()),
            ..place("Family", "family")
        };
        s.add(args.clone()).await.unwrap();
        if round == 0 {
            // How long each takes that nothing meets.
            let begun = Instant::now();
            put(&s, "bo", "Family", "first", b"four").await.unwrap();
            to_put = begun.elapsed();
            let begun = Instant::now();
            remove(&s, "Family").await.unwrap();
            to_remove = begun.elapsed();
            s.add(args).await.unwrap();
        }
        let name = format!("f{round}");
        let args = PutArgs {
            place: "Family".into(),
            path: name.clone(),
            size: 4,
            replace: None,
        };
        let mut stream = start(&s, caller(Some("bo")), drive::PUT, args)
            .await
            .unwrap();
        let (go, told) = tokio::sync::oneshot::channel::<Duration>();
        let sender = tokio::spawn(async move {
            // Finer than the runtime's own clock, which counts milliseconds.
            std::thread::sleep(told.await.unwrap());
            let _ = within(stream.to.write_all(b"four")).await;
            let _ = within(stream.to.shutdown()).await;
            answered(&stream.rest().await)
        });
        let file = s.root.path().join("family").join(&name);
        // The first comes when the place is gone and the last before it goes,
        // whatever the machine does. Between them is every order there is.
        let (there, answer) = if round == 0 {
            remove(&s, "Family").await.unwrap();
            go.send(Duration::ZERO).unwrap();
            (file.exists(), sender.await.unwrap())
        } else if round == 2 * MIDDLE {
            go.send(Duration::ZERO).unwrap();
            let answer = sender.await.unwrap();
            remove(&s, "Family").await.unwrap();
            (file.exists(), answer)
        } else {
            go.send(to_remove * 2 * MIDDLE.saturating_sub(round) / MIDDLE)
                .unwrap();
            std::thread::sleep(to_put * 2 * round.saturating_sub(MIDDLE) / MIDDLE);
            remove(&s, "Family").await.unwrap();
            (file.exists(), sender.await.unwrap())
        };
        assert_eq!(there, answer.is_ok(), "{round}: {answer:?}");
        assert_eq!(file.exists(), there, "{round}: it came or went after");
        match round {
            0 => assert!(!there, "put in a place that was gone"),
            r if r == 2 * MIDDLE => assert!(there, "{answer:?}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_drive_has_so_many_places_and_no_more() {
    let mut s = fresh(true);
    for n in 0..=MAX_PLACES {
        std::fs::create_dir(s.root.path().join(format!("d{n}"))).unwrap();
        let done = s.add(place(&format!("P{n}"), &format!("d{n}"))).await;
        assert_eq!(done.is_ok(), n < MAX_PLACES, "{n}: {done:?}");
        if let Err(e) = done {
            assert_eq!(code(&e), "too_large");
        }
    }
    // All of them fit an answer.
    assert_eq!(all(&s).await.len(), MAX_PLACES);

    let tell = |folders: Vec<String>| {
        let args = LibraryFoldersArgs { folders };
        call_as::<()>(&s, setup_service(), drive::LIBRARY_FOLDERS, args)
    };
    let many = vec![s.path("books"); MAX_LIBRARY_FOLDERS + 1];
    let e = tell(many).await.unwrap_err();
    assert_eq!(code(&e), "too_large");
    for path in [
        format!("/{}", "d".repeat(MAX_FOLDER)),
        "books".to_owned(),
        format!("{}/../books", s.path("books")),
    ] {
        let e = tell(vec![path]).await.unwrap_err();
        assert_eq!(code(&e), "bad_name", "{e}");
    }
}
