//! The drive as a Kuri Link service: who may do what in which place, and
//! the bytes of a file both ways on its streams.

use std::sync::Arc;

use kuri_link::{AppError, Caller, Duplex, NodeKey, Origin, Service, Value};
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, ListArgs, MoveArgs, PathArgs, Place, PlaceKind, PutArgs,
    PutResult, RemoveArgs, Removed, RestoreArgs, TrashArgs, TrashPage,
};
use kuri_pub_drive::config::Config;
use kuri_pub_drive::service::Drive;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A caller the gateway says is `person`'s, or no one's.
fn caller(person: Option<&str>) -> Caller {
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: match person {
            Some(name) => Value::Map(vec![(
                Value::Text("person".into()),
                Value::Text(name.into()),
            )]),
            None => Value::Null,
        },
    }
}

struct Setup {
    drive: Arc<Drive>,
    root: tempfile::TempDir,
}

/// A drive with each person's own folder, a family folder everyone reads
/// and ana and bo change, and films only adults read. Ana is the adult.
fn setup() -> Setup {
    let root = tempfile::tempdir().unwrap();
    for dir in ["home", "family", "films", "books"] {
        std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    std::fs::write(root.path().join("films/film.mkv"), b"0123456789").unwrap();
    let r = root.path().display();
    let config = Config::parse(&format!(
        r#"
        state = "{r}/state"
        adults = ["ana"]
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
    .unwrap();
    config.check_disk().unwrap();
    Setup {
        drive: Arc::new(Drive::new(config).unwrap()),
        root,
    }
}

async fn call<T: serde::de::DeserializeOwned>(
    s: &Setup,
    who: Option<&str>,
    method: &str,
    args: impl serde::Serialize,
) -> Result<T, String> {
    match s
        .drive
        .clone()
        .call(
            caller(who),
            method.into(),
            kuri_link::to_value(&args).unwrap(),
        )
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
    for method in drive::CALLS.into_iter().chain(drive::OPENS) {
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
