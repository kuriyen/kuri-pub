//! The drive as a Kuri Link service: who may do what in which place, and
//! the bytes of a file both ways on its streams.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use kuri_link::{AppError, Caller, Duplex, NodeKey, Origin, Service, Value};
use kuri_pub::access::{self, MethodKind};
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, ListArgs, MoveArgs, PathArgs, Place, PlaceKind, PutArgs,
    PutResult, RemoveArgs, Removed, RestoreArgs, TrashArgs, TrashPage,
};
use kuri_pub_drive::config::Config;
use kuri_pub_drive::service::Drive;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A caller of whom the gateway says `claims`.
fn claiming(claims: &[(&str, Value)]) -> Caller {
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: Value::Map(
            claims
                .iter()
                .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                .collect(),
        ),
    }
}

/// `person`'s device, as the gateway says it: whether they are of the
/// household, and whether they are under age.
fn device(person: &str, household: bool, minor: bool) -> Caller {
    claiming(&[
        ("person", Value::Text(person.into())),
        ("role", Value::Text("app".into())),
        ("household", Value::Bool(household)),
        ("minor", Value::Bool(minor)),
        ("owner", Value::Bool(false)),
    ])
}

/// A caller the gateway says is `person`'s, or no one's. In this household
/// ana is the adult; everyone else is under age.
fn caller(person: Option<&str>) -> Caller {
    match person {
        Some(name) => device(name, true, name != "ana"),
        None => claiming(&[("role", Value::Text("preview".into()))]),
    }
}

struct Setup {
    drive: Arc<Drive>,
    root: tempfile::TempDir,
}

/// A drive with each person's own folder, a family folder everyone reads
/// and ana and bo change, and films only adults read.
fn setup() -> Setup {
    let root = tempfile::tempdir().unwrap();
    for dir in ["home", "family", "films", "books", "state"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    std::fs::write(root.path().join("films/film.mkv"), b"0123456789").unwrap();
    Setup {
        drive: Arc::new(Drive::new(config(root.path())).unwrap()),
        root,
    }
}

fn config(root: &std::path::Path) -> Config {
    let r = root.display();
    Config::parse(&format!(
        r#"
        state = "{r}/state"
        library = ["{r}/books"]
        max_file_gib = 1

        [[place]]
        name = "Mine"
        path = "{r}/home/{{person}}"
        write = "self"

        [[place]]
        name = "Family"
        path = "{r}/family"
        read = "everyone"
        write = ["ana", "bo"]

        [[place]]
        name = "Films"
        path = "{r}/films"
        read = "adults"
        kind = "video"
        "#
    ))
    .unwrap()
}

async fn call<T: serde::de::DeserializeOwned>(
    s: &Setup,
    who: Option<&str>,
    method: &str,
    args: impl serde::Serialize,
) -> Result<T, String> {
    call_as(s, caller(who), method, args).await
}

async fn call_as<T: serde::de::DeserializeOwned>(
    s: &Setup,
    who: Caller,
    method: &str,
    args: impl serde::Serialize,
) -> Result<T, String> {
    match s
        .drive
        .clone()
        .call(who, method.into(), kuri_link::to_value(&args).unwrap())
        .await
    {
        Ok(value) => Ok(kuri_link::from_value(value).unwrap()),
        Err(AppError::Failed(detail)) => Err(detail),
        Err(e) => panic!("{e}"),
    }
}

/// Opens a stream, writes `send` and closes our side, and reads all that
/// comes back.
async fn open(
    s: &Setup,
    who: Option<&str>,
    method: &str,
    args: impl serde::Serialize,
    send: &[u8],
) -> Result<Vec<u8>, String> {
    let run = match s
        .drive
        .clone()
        .accept_open(
            caller(who),
            method.into(),
            kuri_link::to_value(&args).unwrap(),
        )
        .await
    {
        Ok(run) => run,
        Err(AppError::Failed(detail)) => return Err(detail),
        Err(e) => panic!("{e}"),
    };
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (ours_recv, ours_send) = tokio::io::split(ours);
    let (mut theirs_recv, mut theirs_send) = tokio::io::split(theirs);
    let server = tokio::spawn(run(Duplex {
        send: Box::new(ours_send),
        recv: Box::new(ours_recv),
    }));
    theirs_send.write_all(send).await.unwrap();
    theirs_send.shutdown().await.unwrap();
    let mut got = Vec::new();
    theirs_recv.read_to_end(&mut got).await.unwrap();
    server.await.unwrap();
    Ok(got)
}

fn code(detail: &str) -> &str {
    detail.split(':').next().unwrap()
}

fn list(place: &str, dir: &str) -> ListArgs {
    ListArgs {
        place: place.into(),
        dir: dir.into(),
        after: None,
        limit: None,
    }
}

fn path(place: &str, path: &str) -> PathArgs {
    PathArgs {
        place: place.into(),
        path: path.into(),
    }
}

/// The methods a person's device uses, and not the owners' and setup's.
fn persons() -> impl Iterator<Item = &'static str> {
    let theirs = |m: &&access::Method| matches!(m.kind, MethodKind::Read | MethodKind::Member);
    access::DRIVE.iter().filter(theirs).map(|m| m.name)
}

/// Asks `method` of `place` as `who`, with arguments that would do for a
/// file `plan.txt` there; the fault it is refused with, if it is.
async fn refusal(s: &Setup, who: Caller, method: &str, place: &str) -> Option<String> {
    refusal_at(s, who, method, place, "plan.txt").await
}

/// The same for the file `at`.
async fn refusal_at(s: &Setup, who: Caller, method: &str, place: &str, at: &str) -> Option<String> {
    let (place, tag) = (place.to_owned(), "a tag".to_owned());
    let at = at.to_owned();
    let args = match method {
        drive::PLACES => kuri_link::to_value(&()),
        drive::LIST if at == "plan.txt" => kuri_link::to_value(&list(&place, "")),
        drive::LIST => kuri_link::to_value(&list(&place, &at)),
        drive::STAT | drive::MKDIR => kuri_link::to_value(&path(&place, &at)),
        drive::GET => kuri_link::to_value(&GetArgs {
            place,
            path: at,
            offset: None,
            tag: None,
        }),
        drive::PUT => kuri_link::to_value(&PutArgs {
            place,
            path: at,
            size: 1,
            replace: None,
        }),
        drive::MOVE => kuri_link::to_value(&MoveArgs {
            place,
            from: at,
            to: "other.txt".into(),
            tag,
        }),
        drive::REMOVE => kuri_link::to_value(&RemoveArgs {
            place,
            path: at,
            tag,
        }),
        drive::TRASH => kuri_link::to_value(&TrashArgs {
            place,
            after: None,
            limit: None,
        }),
        drive::RESTORE => kuri_link::to_value(&RestoreArgs {
            place,
            trashed: if at == "plan.txt" {
                "00000000000000000001-x".into()
            } else {
                at
            },
        }),
        other => panic!("{other} is not a method of the drive"),
    }
    .unwrap();
    let answer = if drive::OPENS.contains(&method) {
        let opened = s.drive.clone().accept_open(who, method.into(), args).await;
        opened.map(drop)
    } else {
        s.drive
            .clone()
            .call(who, method.into(), args)
            .await
            .map(drop)
    };
    match answer {
        Ok(()) => None,
        Err(AppError::Failed(detail)) => Some(detail),
        Err(e) => panic!("{method}: {e}"),
    }
}

async fn put(s: &Setup, who: &str, place: &str, at: &str, bytes: &[u8]) -> Result<Entry, String> {
    let args = PutArgs {
        place: place.into(),
        path: at.into(),
        size: bytes.len() as u64,
        replace: None,
    };
    let got = open(s, Some(who), drive::PUT, args, bytes).await?;
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    result.into_result().map_err(|f| f.to_string())
}

#[tokio::test]
async fn a_device_paired_for_no_one_gets_nothing() {
    let s = setup();
    let e = call::<Vec<Place>>(&s, None, drive::PLACES, ())
        .await
        .unwrap_err();
    assert_eq!(code(&e), "no_person");
    let e = call::<EntryPage>(&s, None, drive::LIST, list("Family", ""))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "no_person");
}

/// Who is an adult is one list, the household's, and the drive reads it anew
/// on each request.
#[tokio::test]
async fn who_is_an_adult_is_what_the_household_says_now() {
    let s = setup();
    let films = |who: Caller| {
        let s = &s;
        async move {
            let places: Vec<Place> = call_as(s, who, drive::PLACES, ()).await.unwrap();
            places.iter().any(|p| p.place == "Films")
        }
    };
    let bo = |minor| device("bo", true, minor);
    assert!(!films(bo(true)).await);
    assert!(films(bo(false)).await, "bo has come of age");
    assert_eq!(refusal(&s, bo(false), drive::LIST, "Films").await, None);
    assert!(!films(bo(true)).await, "the owner said otherwise again");
    let e = refusal(&s, bo(true), drive::LIST, "Films").await.unwrap();
    assert_eq!(code(&e), "not_found");
    // Of the household, and nothing said of their age: under age.
    let unsaid = claiming(&[
        ("person", Value::Text("bo".into())),
        ("role", Value::Text("app".into())),
        ("household", Value::Bool(true)),
    ]);
    assert!(!films(unsaid).await);
}

/// A name in a place's list is no way in by itself: what counts is that the
/// household has the person still.
#[tokio::test]
async fn a_person_removed_from_the_household_gets_nothing() {
    let s = setup();
    put(&s, "bo", "Family", "plan.txt", b"plan").await.unwrap();
    // Bo is on Family's list, and was given a folder of his own.
    let gone = || device("bo", false, false);
    for method in persons() {
        for place in ["Family", "Mine", "Films"] {
            let e = refusal(&s, gone(), method, place).await;
            assert_eq!(code(&e.expect(method)), "no_person", "{method} {place}");
        }
    }
    // A stranger is not given a folder by asking.
    let e = refusal(&s, device("eve", false, false), drive::LIST, "Mine").await;
    assert_eq!(code(&e.unwrap()), "no_person");
    assert!(!s.root.path().join("home/eve").exists());
    // The files stay.
    assert!(s.root.path().join("family/plan.txt").exists());
}

/// What each role may do is the table every service of pub's follows. The
/// gateway holds a device to it first; this is the drive looking again, for
/// one paired for every method by hand.
#[tokio::test]
async fn a_device_does_only_what_its_role_is_for() {
    let s = setup();
    put(&s, "bo", "Family", "plan.txt", b"plan").await.unwrap();
    let text = |t: &str| Value::Text(t.into());
    // Bo may change Family, and is an owner or not.
    let bo = |roles: &[&str], owner: bool| {
        let mut claims = vec![
            ("person", text("bo")),
            ("household", Value::Bool(true)),
            ("minor", Value::Bool(false)),
            ("owner", Value::Bool(owner)),
        ];
        claims.extend(roles.iter().map(|role| ("role", text(role))));
        claiming(&claims)
    };
    let all = |_: MethodKind| None;
    let look = |kind: MethodKind| (kind != MethodKind::Read).then_some("read_only");
    let nothing = |_: MethodKind| Some("no_person");
    type Expected<'a> = &'a dyn Fn(MethodKind) -> Option<&'static str>;
    let cases: [(&[&str], bool, Expected); 10] = [
        (&["app"], false, &all),
        (&["app"], true, &all),
        (&["page"], false, &all),
        (&["preview"], false, &look),
        (&["preview"], true, &look),
        (&["setup"], true, &look),
        (&["setup"], false, &nothing),
        (&[], true, &nothing),
        (&["service"], true, &nothing),
        (&["app", "app"], true, &nothing),
    ];
    for (roles, owner, expected) in cases {
        let theirs = |m: &&access::Method| matches!(m.kind, MethodKind::Read | MethodKind::Member);
        for method in access::DRIVE.iter().filter(theirs) {
            let what = format!("{roles:?} {owner} {}", method.name);
            let e = refusal(&s, bo(roles, owner), method.name, "Family").await;
            let e = e.as_deref().map(code);
            match expected(method.kind) {
                Some(refused) => assert_eq!(e, Some(refused), "{what}"),
                // Whatever the disk then says of the arguments.
                None => assert!(
                    !matches!(e, Some("read_only" | "no_person")),
                    "{what}: {e:?}"
                ),
            }
        }
    }
    // And the front is told, so that it offers no change.
    for (role, write) in [("app", true), ("preview", false), ("setup", false)] {
        let places: Vec<Place> = call_as(&s, bo(&[role], true), drive::PLACES, ())
            .await
            .unwrap();
        let family = places.iter().find(|p| p.place == "Family").unwrap();
        assert_eq!(family.write, write, "{role}");
    }
}

/// The check against the library is made on the folders the drive opens, so
/// there is no drive without it, and it is those folders that are served,
/// whatever their paths lead to afterwards.
#[tokio::test]
async fn no_drive_serves_a_folder_it_did_not_check() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    for dir in ["home", "family", "books", "state"] {
        std::fs::create_dir(r.join(dir)).unwrap();
    }
    // Films are the library's, by a link.
    std::os::unix::fs::symlink(r.join("books"), r.join("films")).unwrap();
    let e = Drive::new(config(r)).unwrap_err();
    assert!(e.contains("Films") && e.contains("age rating"), "{e}");

    std::fs::remove_file(r.join("films")).unwrap();
    std::fs::create_dir(r.join("films")).unwrap();
    std::fs::write(r.join("books/book.pdf"), b"a book").unwrap();
    std::fs::create_dir(r.join("books/bo")).unwrap();
    let s = Setup {
        drive: Arc::new(Drive::new(config(r)).unwrap()),
        root,
    };
    let r = s.root.path();
    // The folder for everyone's own, and the family's, now lead there.
    for dir in ["home", "family"] {
        std::fs::rename(r.join(dir), r.join(format!("{dir} before"))).unwrap();
        std::os::unix::fs::symlink(r.join("books"), r.join(dir)).unwrap();
    }
    for place in ["Mine", "Family"] {
        let page: EntryPage = call(&s, Some("bo"), drive::LIST, list(place, ""))
            .await
            .unwrap();
        assert_eq!(page.items, [], "{place}");
        put(&s, "bo", place, "new", b"new").await.unwrap();
    }
    assert!(r.join("home before/bo/new").exists());
    assert!(r.join("family before/new").exists());
    assert_eq!(std::fs::read_dir(r.join("books")).unwrap().count(), 2);
    assert_eq!(std::fs::read_dir(r.join("books/bo")).unwrap().count(), 0);
}

/// Two drives would each clear what the other has on its way in.
#[tokio::test]
async fn a_folder_that_is_changed_is_one_drives_at_a_time() {
    let s = setup();
    put(&s, "ana", "Mine", "a", b"a").await.unwrap();
    let e = Drive::new(config(s.root.path())).unwrap_err();
    assert!(e.contains("Mine") && e.contains("another drive"), "{e}");
    let Setup { drive, root } = s;
    drop(drive);
    Drive::new(config(root.path())).unwrap();
}

/// A place no one may change is a folder the drive needs no right to write:
/// nothing of its own is put there, and it may be mounted read-only.
#[tokio::test]
async fn a_place_no_one_changes_is_only_read() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    for dir in ["films", "scans/bo", "state"] {
        std::fs::create_dir_all(r.join(dir)).unwrap();
    }
    std::fs::write(r.join("films/film.mkv"), b"film").unwrap();
    std::fs::write(r.join("scans/bo/page.pdf"), b"page").unwrap();
    let at = r.display();
    let config = || {
        Config::parse(&format!(
            "state = \"{at}/state\"\nlibrary = []\n\
             [[place]]\nname = \"Films\"\npath = \"{at}/films\"\nread = \"everyone\"\n\
             [[place]]\nname = \"Scans\"\npath = \"{at}/scans/{{person}}\"\nread = \"self\"\n"
        ))
        .unwrap()
    };
    let read_only = |yes: bool| {
        for dir in ["films", "scans/bo", "scans"] {
            let mode = if yes { 0o555 } else { 0o755 };
            std::fs::set_permissions(r.join(dir), std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    read_only(true);
    let s = Setup {
        drive: Arc::new(Drive::new(config()).unwrap()),
        root: tempfile::tempdir().unwrap(),
    };
    for (place, name) in [("Films", "film.mkv"), ("Scans", "page.pdf")] {
        let page: EntryPage = call(&s, Some("bo"), drive::LIST, list(place, ""))
            .await
            .unwrap();
        let names: Vec<&str> = page.items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, [name]);
        let e = refusal(&s, caller(Some("bo")), drive::PUT, place).await;
        assert_eq!(code(&e.unwrap()), "read_only");
    }
    // No scans of ana's yet: no folder is made for her.
    let e = refusal(&s, caller(Some("ana")), drive::LIST, "Scans").await;
    assert_eq!(code(&e.unwrap()), "not_found");
    // Another drive may read them as well.
    Drive::new(config()).unwrap();
    read_only(false);
    let held = |dir: &str| std::fs::read_dir(r.join(dir)).unwrap().count();
    assert_eq!((held("films"), held("scans"), held("scans/bo")), (1, 1, 1));
}

#[tokio::test]
async fn each_person_sees_the_places_they_may_read() {
    let s = setup();
    let ana: Vec<Place> = call(&s, Some("ana"), drive::PLACES, ()).await.unwrap();
    let seen: Vec<(&str, bool, PlaceKind)> = ana
        .iter()
        .map(|p| (p.place.as_str(), p.write, p.kind))
        .collect();
    assert_eq!(
        seen,
        [
            ("Mine", true, PlaceKind::Files),
            ("Family", true, PlaceKind::Files),
            ("Films", false, PlaceKind::Video),
        ]
    );
    let cy: Vec<Place> = call(&s, Some("cy"), drive::PLACES, ()).await.unwrap();
    let seen: Vec<(&str, bool)> = cy.iter().map(|p| (p.place.as_str(), p.write)).collect();
    assert_eq!(seen, [("Mine", true), ("Family", false)]);

    // A place one may not read is not there, as one that does not exist.
    for place in ["Films", "Nowhere"] {
        let e = call::<EntryPage>(&s, Some("cy"), drive::LIST, list(place, ""))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "not_found", "{place}");
    }
    let e = open(
        &s,
        Some("cy"),
        drive::GET,
        GetArgs {
            place: "Films".into(),
            path: "film.mkv".into(),
            offset: None,
            tag: None,
        },
        b"",
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "not_found");
}

/// A guard the drive has never heard of is not dropped without a word, by any
/// method.
#[tokio::test]
async fn a_field_the_drive_does_not_know_is_refused() {
    let s = setup();
    let ana = || caller(Some("ana"));
    for method in persons() {
        let more = Value::Map(vec![("only_if_older".into(), 7.into())]);
        let drive = s.drive.clone();
        let refused = if drive::OPENS.contains(&method) {
            drive.accept_open(ana(), method.into(), more).await.err()
        } else {
            drive.call(ana(), method.into(), more).await.err()
        };
        let e = refused.unwrap_or_else(|| panic!("{method} took it"));
        assert!(matches!(e, AppError::BadArgs(_)), "{method}: {e}");
        assert!(e.to_string().contains("only_if_older"), "{method}: {e}");
    }
    // Having none to give is no fault: an empty map, or null.
    for none in [Value::Map(Vec::new()), Value::Null] {
        let places = s.drive.clone().call(ana(), drive::PLACES.into(), none);
        places.await.unwrap();
    }
}

#[tokio::test]
async fn a_place_one_reads_and_may_not_change_refuses_every_change() {
    let s = setup();
    put(&s, "ana", "Family", "plan.txt", b"plan").await.unwrap();
    let plan: Entry = call(&s, Some("cy"), drive::STAT, path("Family", "plan.txt"))
        .await
        .unwrap();
    let refusals = [
        call::<Entry>(&s, Some("cy"), drive::MKDIR, path("Family", "d"))
            .await
            .unwrap_err(),
        call::<Entry>(
            &s,
            Some("cy"),
            drive::REMOVE,
            RemoveArgs {
                place: "Family".into(),
                path: "plan.txt".into(),
                tag: plan.tag.clone(),
            },
        )
        .await
        .unwrap_err(),
        call::<Entry>(
            &s,
            Some("cy"),
            drive::TRASH,
            TrashArgs {
                place: "Family".into(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap_err(),
        call::<Entry>(
            &s,
            Some("cy"),
            drive::MOVE,
            MoveArgs {
                place: "Family".into(),
                from: "plan.txt".into(),
                to: "mine.txt".into(),
                tag: plan.tag.clone(),
            },
        )
        .await
        .unwrap_err(),
        call::<Entry>(
            &s,
            Some("cy"),
            drive::RESTORE,
            RestoreArgs {
                place: "Family".into(),
                trashed: "00000000000000000001-x".into(),
            },
        )
        .await
        .unwrap_err(),
        put(&s, "cy", "Family", "mine.txt", b"x").await.unwrap_err(),
    ];
    for e in refusals {
        assert_eq!(code(&e), "read_only", "{e}");
    }
    assert!(!s.root.path().join("family/mine.txt").exists());
}

#[tokio::test]
async fn each_persons_own_folder_is_theirs_alone() {
    let s = setup();
    put(&s, "ana", "Mine", "diary.txt", b"ana's").await.unwrap();
    put(&s, "bo", "Mine", "diary.txt", b"bo's").await.unwrap();
    assert_eq!(
        std::fs::read(s.root.path().join("home/ana/diary.txt")).unwrap(),
        b"ana's"
    );
    assert_eq!(
        std::fs::read(s.root.path().join("home/bo/diary.txt")).unwrap(),
        b"bo's"
    );
    let bo: EntryPage = call(&s, Some("bo"), drive::LIST, list("Mine", ""))
        .await
        .unwrap();
    assert_eq!(bo.items.len(), 1);
    assert_eq!(bo.items[0].size, 4);
    // A name in the arguments is never who is asking.
    let e = call::<EntryPage>(&s, Some("bo"), drive::LIST, list("Mine", "../ana"))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "bad_name");
}

#[tokio::test]
async fn a_file_comes_whole_or_from_where_a_fetch_stopped() {
    let s = setup();
    let get = |offset: Option<u64>, tag: Option<String>| GetArgs {
        place: "Films".into(),
        path: "film.mkv".into(),
        offset,
        tag,
    };
    let film: Entry = call(&s, Some("ana"), drive::STAT, path("Films", "film.mkv"))
        .await
        .unwrap();
    assert_eq!(
        open(&s, Some("ana"), drive::GET, get(None, None), b"")
            .await
            .unwrap(),
        b"0123456789"
    );
    assert_eq!(
        open(
            &s,
            Some("ana"),
            drive::GET,
            get(Some(6), Some(film.tag.clone())),
            b""
        )
        .await
        .unwrap(),
        b"6789"
    );
    assert_eq!(
        open(&s, Some("ana"), drive::GET, get(Some(10), None), b"")
            .await
            .unwrap(),
        b""
    );
    let e = open(&s, Some("ana"), drive::GET, get(Some(11), None), b"")
        .await
        .unwrap_err();
    assert_eq!(code(&e), "bad_range");
    std::thread::sleep(std::time::Duration::from_millis(25));
    std::fs::write(s.root.path().join("films/film.mkv"), b"new film!!").unwrap();
    let e = open(
        &s,
        Some("ana"),
        drive::GET,
        get(Some(6), Some(film.tag)),
        b"",
    )
    .await
    .unwrap_err();
    assert_eq!(
        code(&e),
        "conflict",
        "a resumed fetch never joins two contents"
    );
}

/// Opens a stream and runs it to its end, doing `meanwhile` between the
/// open and the run; what came, and whether the server ended it cleanly.
async fn open_then(
    s: &Setup,
    who: &str,
    method: &str,
    args: impl serde::Serialize,
    meanwhile: impl FnOnce(),
) -> Vec<u8> {
    let run = s
        .drive
        .clone()
        .accept_open(
            caller(Some(who)),
            method.into(),
            kuri_link::to_value(&args).unwrap(),
        )
        .await
        .unwrap();
    meanwhile();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (ours_recv, ours_send) = tokio::io::split(ours);
    let (mut theirs_recv, theirs_send) = tokio::io::split(theirs);
    drop(theirs_send);
    run(Duplex {
        send: Box::new(ours_send),
        recv: Box::new(ours_recv),
    })
    .await;
    let mut got = Vec::new();
    theirs_recv.read_to_end(&mut got).await.unwrap();
    got
}

#[tokio::test]
async fn a_file_that_changes_while_it_is_sent_never_comes_whole() {
    let s = setup();
    let args = GetArgs {
        place: "Films".into(),
        path: "film.mkv".into(),
        offset: None,
        tag: None,
    };
    let path = s.root.path().join("films/film.mkv");
    let got = open_then(&s, "ana", drive::GET, args, || {
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&path, b"another, longer film").unwrap();
    })
    .await;
    // Even where a broken stream ends as if it were whole, the client
    // counting against the size it was told sees it is not.
    assert!(got.len() < 10, "{} bytes of a 10-byte file", got.len());
}

#[tokio::test]
async fn a_put_keeps_its_bytes_only_whole() {
    let s = setup();
    let kept = put(&s, "bo", "Family", "photo.jpg", b"jpeg").await.unwrap();
    assert_eq!(kept.size, 4);
    let e = put(&s, "bo", "Family", "photo.jpg", b"again")
        .await
        .unwrap_err();
    assert_eq!(code(&e), "conflict");

    let short = PutArgs {
        place: "Family".into(),
        path: "short.bin".into(),
        size: 10,
        replace: None,
    };
    let got = open(&s, Some("bo"), drive::PUT, short, b"abc")
        .await
        .unwrap();
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    assert_eq!(
        result.into_result().unwrap_err().code,
        kuri_pub::Code::SizeMismatch
    );
    assert!(!s.root.path().join("family/short.bin").exists());
    let tmp = std::fs::read_dir(s.root.path().join("family/.kuri-drive/tmp"))
        .unwrap()
        .count();
    assert_eq!(tmp, 0, "nothing is left on the way in");

    let huge = PutArgs {
        place: "Family".into(),
        path: "huge.iso".into(),
        size: (1 << 30) + 1,
        replace: None,
    };
    let e = open(&s, Some("bo"), drive::PUT, huge, b"")
        .await
        .unwrap_err();
    assert_eq!(code(&e), "too_large", "refused before any byte");
}

#[tokio::test]
async fn a_put_to_a_name_taken_is_refused_at_the_open() {
    let s = setup();
    put(&s, "bo", "Family", "photo.jpg", b"jpeg").await.unwrap();
    let args = PutArgs {
        place: "Family".into(),
        path: "photo.jpg".into(),
        size: 1 << 20,
        replace: None,
    };
    let e = open(&s, Some("bo"), drive::PUT, args, b"")
        .await
        .unwrap_err();
    assert_eq!(code(&e), "conflict", "a fault on the open, before any byte");
}

#[tokio::test]
async fn a_put_of_more_than_it_said_keeps_nothing() {
    let s = setup();
    let args = PutArgs {
        place: "Family".into(),
        path: "long.bin".into(),
        size: 2,
        replace: None,
    };
    let got = open(&s, Some("bo"), drive::PUT, args, b"abc")
        .await
        .unwrap();
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    assert_eq!(
        result.into_result().unwrap_err().code,
        kuri_pub::Code::SizeMismatch
    );
    assert!(!s.root.path().join("family/long.bin").exists());
}

/// One who goes on sending past what they said is refused there and then, and
/// not once the disk is full.
#[tokio::test]
async fn a_put_that_does_not_end_is_refused_at_the_size_it_said() {
    let s = setup();
    let args = PutArgs {
        place: "Family".into(),
        path: "endless.bin".into(),
        size: 2,
        replace: None,
    };
    let run = s
        .drive
        .clone()
        .accept_open(
            caller(Some("bo")),
            drive::PUT.into(),
            kuri_link::to_value(&args).unwrap(),
        )
        .await
        .unwrap();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (recv, send) = tokio::io::split(ours);
    let (mut from, mut to) = tokio::io::split(theirs);
    let server = tokio::spawn(run(Duplex {
        send: Box::new(send),
        recv: Box::new(recv),
    }));
    to.write_all(b"abc").await.unwrap();
    // Answered, though the bytes have not ended.
    let mut got = Vec::new();
    let answer = from.read_to_end(&mut got);
    tokio::time::timeout(std::time::Duration::from_secs(20), answer)
        .await
        .expect("an answer before the end of the bytes")
        .unwrap();
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    assert_eq!(
        result.into_result().unwrap_err().code,
        kuri_pub::Code::SizeMismatch
    );
    server.await.unwrap();
    assert!(!s.root.path().join("family/endless.bin").exists());
}

#[tokio::test]
async fn a_put_dropped_midway_leaves_nothing() {
    let s = setup();
    let args = PutArgs {
        place: "Family".into(),
        path: "half.bin".into(),
        size: 1 << 20,
        replace: None,
    };
    let run = s
        .drive
        .clone()
        .accept_open(
            caller(Some("bo")),
            drive::PUT.into(),
            kuri_link::to_value(&args).unwrap(),
        )
        .await
        .unwrap();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (ours_recv, ours_send) = tokio::io::split(ours);
    let (_theirs_recv, mut theirs_send) = tokio::io::split(theirs);
    let server = tokio::spawn(run(Duplex {
        send: Box::new(ours_send),
        recv: Box::new(ours_recv),
    }));
    theirs_send.write_all(&[7u8; 4096]).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    // The connection goes: the stream's task is dropped.
    server.abort();
    let _ = server.await;
    let tmp = s.root.path().join("family/.kuri-drive/tmp");
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
    assert!(!s.root.path().join("family/half.bin").exists());
}

/// An upload cut short is not kept by half, so it can be begun again, from
/// its start: a new file under the name it had, and one that replaces under
/// the tag it had, since the file there is as it was.
#[tokio::test]
async fn an_upload_broken_partway_is_begun_again() {
    let s = setup();
    let whole = vec![7u8; 300 << 10];
    let args = |path: &str, replace: Option<String>| PutArgs {
        place: "Family".into(),
        path: path.into(),
        size: whole.len() as u64,
        replace,
    };
    let old = put(&s, "bo", "Family", "old.bin", b"old").await.unwrap();
    for (path, replace) in [("new.bin", None), ("old.bin", Some(old.tag))] {
        for part in [0, 1, 200 << 10] {
            let args = args(path, replace.clone());
            let got = open(&s, Some("bo"), drive::PUT, args, &whole[..part])
                .await
                .unwrap();
            let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
            let fault = result.into_result().unwrap_err();
            assert_eq!(fault.code, kuri_pub::Code::SizeMismatch);
        }
        assert_eq!(
            std::fs::read(s.root.path().join("family").join(path)).ok(),
            replace.as_ref().map(|_| b"old".to_vec()),
            "{path} is as it was"
        );
        let args = args(path, replace);
        let got = open(&s, Some("bo"), drive::PUT, args, &whole)
            .await
            .unwrap();
        let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
        assert_eq!(result.into_result().unwrap().size, whole.len() as u64);
        assert_eq!(
            std::fs::read(s.root.path().join("family").join(path)).unwrap(),
            whole
        );
    }
}

/// A film longer than 32 bits count, from late in it.
#[tokio::test]
async fn a_very_large_file_is_fetched_from_where_a_fetch_stopped() {
    use std::io::{Seek, Write};
    let s = setup();
    let size = 5u64 << 30;
    let mut film = std::fs::File::create(s.root.path().join("films/long.mkv")).unwrap();
    film.seek(std::io::SeekFrom::Start(size - 7)).unwrap();
    film.write_all(b"the end").unwrap();
    let film: Entry = call(&s, Some("ana"), drive::STAT, path("Films", "long.mkv"))
        .await
        .unwrap();
    assert_eq!(film.size, size);
    let get = |offset| GetArgs {
        place: "Films".into(),
        path: "long.mkv".into(),
        offset: Some(offset),
        tag: Some(film.tag.clone()),
    };
    let got = open(&s, Some("ana"), drive::GET, get(size - 7), b"").await;
    assert_eq!(got.unwrap(), b"the end");
    let e = open(&s, Some("ana"), drive::GET, get(size + 1), b"").await;
    assert_eq!(code(&e.unwrap_err()), "bad_range");
}

/// What is not a path in a place is told so, by every method that takes one.
#[tokio::test]
async fn every_method_refuses_a_path_out_of_its_place() {
    let s = setup();
    put(&s, "ana", "Family", "plan.txt", b"plan").await.unwrap();
    for method in persons() {
        if [drive::PLACES, drive::TRASH].contains(&method) {
            continue;
        }
        for at in [
            "../films/film.mkv",
            "..",
            "/etc/passwd",
            "a//b",
            ".kuri-drive/tmp",
        ] {
            let e = refusal_at(&s, caller(Some("ana")), method, "Family", at).await;
            assert_eq!(code(&e.expect(method)), "bad_name", "{method} {at}");
        }
    }
    let e = refusal_at(&s, caller(Some("ana")), drive::PUT, "Family", "a:b").await;
    assert_eq!(code(&e.unwrap()), "bad_name");
}

#[tokio::test]
async fn a_file_is_replaced_moved_removed_and_restored_through_the_drive() {
    let s = setup();
    let one = put(&s, "ana", "Family", "plan.txt", b"one").await.unwrap();
    let args = PutArgs {
        place: "Family".into(),
        path: "plan.txt".into(),
        size: 3,
        replace: Some(one.tag.clone()),
    };
    let got = open(&s, Some("ana"), drive::PUT, args.clone(), b"two")
        .await
        .unwrap();
    let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
    let two = result.into_result().unwrap();
    // The tag is stale now: a second replace under it is refused.
    let e = open(&s, Some("ana"), drive::PUT, args, b"333")
        .await
        .unwrap_err();
    assert_eq!(code(&e), "conflict");

    let moved: Entry = call(
        &s,
        Some("ana"),
        drive::MOVE,
        MoveArgs {
            place: "Family".into(),
            from: "plan.txt".into(),
            to: "Plan.txt".into(),
            tag: two.tag.clone(),
        },
    )
    .await
    .unwrap();
    let removed: Removed = call(
        &s,
        Some("ana"),
        drive::REMOVE,
        RemoveArgs {
            place: "Family".into(),
            path: "Plan.txt".into(),
            tag: moved.tag,
        },
    )
    .await
    .unwrap();
    let trash: TrashPage = call(
        &s,
        Some("ana"),
        drive::TRASH,
        TrashArgs {
            place: "Family".into(),
            after: None,
            limit: None,
        },
    )
    .await
    .unwrap();
    // The version replaced, and the one removed.
    let paths: Vec<&str> = trash.items.iter().map(|t| t.path.as_str()).collect();
    assert_eq!(paths, ["Plan.txt", "plan.txt"]);
    let back: Entry = call(
        &s,
        Some("ana"),
        drive::RESTORE,
        RestoreArgs {
            place: "Family".into(),
            trashed: removed.trashed,
        },
    )
    .await
    .unwrap();
    assert_eq!(back.name, "Plan.txt");
    assert_eq!(
        std::fs::read(s.root.path().join("family/Plan.txt")).unwrap(),
        b"two"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_first_requests_at_once_all_keep_their_files() {
    let s = Arc::new(setup());
    let mut set = tokio::task::JoinSet::new();
    for n in 0..16 {
        let s = s.clone();
        set.spawn(async move {
            put(
                &s,
                "dee",
                "Mine",
                &format!("f{n}.bin"),
                &[n as u8; 64 << 10],
            )
            .await
        });
    }
    while let Some(done) = set.join_next().await {
        done.unwrap().expect("every first put is kept");
    }
    let names = std::fs::read_dir(s.root.path().join("home/dee"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name() != ".kuri-drive")
        .count();
    assert_eq!(names, 16);
}
