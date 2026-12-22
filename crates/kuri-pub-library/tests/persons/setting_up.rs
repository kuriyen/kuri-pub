//! What the home's setup asks of the library: whether it is set up, and
//! libraries of folders in the books share.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kuri_link::Value;
use kuri_pub::library::{
    self, AddLibraryArgs, Checked, LibraryFolders, Need, Needed, Readers, SetReaders, SetRulesArgs,
};
use kuri_pub_library::config::Persons;
use kuri_pub_library::service::Bridge;

use crate::kavita::{ADMIN_KEY, Setup, Shelf, ask, caller, libraries, owner, sees, service};

async fn check(bridge: &Arc<Bridge>) -> Checked {
    let checked = ask(bridge, &service("setup"), library::CHECK, ()).await;
    checked.unwrap()
}

async fn folders(bridge: &Arc<Bridge>) -> Vec<LibraryFolders> {
    let folders = ask(bridge, &service("setup"), library::FOLDERS, ()).await;
    folders.unwrap()
}

async fn add(bridge: &Arc<Bridge>, name: &str, folder: &str) -> Result<LibraryFolders, String> {
    let args = AddLibraryArgs {
        name: name.into(),
        folder: folder.into(),
    };
    ask(bridge, &service("setup"), library::ADD_LIBRARY, args).await
}

/// Waits for `done`.
async fn until(done: &dyn Fn() -> bool) {
    for _ in 0..3000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("not in 30 seconds");
}

/// From a Kavita that has just been put up to a person who reads, with
/// nothing written by hand on the way.
#[tokio::test]
async fn a_library_is_set_up_without_writing_a_file() {
    let s = Setup::fresh().await;
    let share = s.share(&["tales"]);
    let bridge = Arc::new(s.start().reading_disk(share));
    // Until it is, a reader is told so whatever they ask, and nothing else.
    let cy = caller("cy");
    let (none, not_ready) = (Value::Null, Err("not_ready".to_owned()));
    for method in [
        library::LIBRARIES,
        library::SERIES,
        library::SET_PROGRESS,
        library::WANT,
    ] {
        let told = ask::<Value>(&bridge, &cy, method, none.clone()).await;
        assert_eq!(told, not_ready, "{method}");
    }
    let checked = check(&bridge).await;
    assert!(!checked.ready);
    assert_eq!(checked.needs.unwrap().what, Needed::Library);
    assert_eq!(libraries(&bridge, &cy).await, Err("not_ready".to_owned()));
    assert!(folders(&bridge).await.is_empty());

    let made = add(&bridge, "Tales", "/volume1/books/tales").await.unwrap();
    let expected = LibraryFolders {
        id: 1,
        name: "Tales".into(),
        folders: vec!["/volume1/books/tales".into()],
        elsewhere: Vec::new(),
    };
    assert_eq!(made, expected);
    assert_eq!(folders(&bridge).await, [expected]);
    let set_up = Checked {
        ready: true,
        server: Some("0.9.1.4".into()),
        needs: None,
    };
    assert_eq!(check(&bridge).await, set_up);
    // It is adults' until an owner says otherwise.
    assert_eq!(libraries(&bridge, &cy).await.unwrap(), ["Tales"]);
    assert!(sees(&bridge, &caller("di")).await.unwrap().is_empty());
    assert_eq!(check(&Arc::new(s.start())).await, set_up);

    // As Kavita was asked for it: what the files say of themselves is read,
    // or no series would have an age rating.
    let asked = s.fake.lock().unwrap().made_libraries[0].clone();
    assert_eq!(asked["folders"], serde_json::json!(["/books/tales"]));
    assert_eq!(asked["enableMetadata"], true);
    for outside in ["allowScrobbling", "allowMetadataMatching"] {
        assert_eq!(asked[outside], false, "{outside}");
    }
}

/// A home from before, whose persons are read from a file: they are answered
/// while the rest is still to be set up, and setup is told what it is.
#[tokio::test]
async fn whoever_reads_already_goes_on_reading() {
    let s = Setup::new().await;
    let kim = kuri_pub_library::config::parse_persons("kim KIM-SECRET-KEY-1\n").unwrap();
    let bridge = Arc::new(s.bridge(kim));
    let checked = check(&bridge).await;
    assert!(checked.ready);
    let Some(Need { what, .. }) = checked.needs else {
        panic!("nothing needed");
    };
    assert_eq!(what, Needed::Admin);
    assert_eq!(libraries(&bridge, &caller("kim")).await.unwrap().len(), 2);
}

/// These are setup's as itself: not an owner's device, not another service.
#[tokio::test]
async fn no_one_but_setup_is_answered() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    s.seen();
    for (who, caller) in [
        ("an owner", owner("ana", "app")),
        ("the setup page", owner("ana", "setup")),
        ("another service", service("tools")),
        ("no one", crate::kavita::claiming(&[])),
    ] {
        for method in [
            library::CHECK,
            library::FOLDERS,
            library::ADD_LIBRARY,
            kuri_pub::forget::FORGET,
        ] {
            let e = ask::<Value>(&bridge, &caller, method, Value::Null).await;
            assert_eq!(e.unwrap_err(), "read_only", "{who}: {method}");
        }
    }
    assert!(s.seen().is_empty(), "Kavita was asked");
}

#[tokio::test]
async fn a_folder_that_is_no_folder_of_the_share_is_refused() {
    let s = Setup::new().await;
    let share = s.share(&["tales", "papers/old"]);
    // One the bridge would leave the share by, and one that is no folder.
    let mount = s.dir.path().join("books");
    std::os::unix::fs::symlink(s.dir.path(), mount.join("out")).unwrap();
    std::fs::write(mount.join("tale.epub"), "x").unwrap();
    s.admin(ADMIN_KEY);
    let bridge = Arc::new(s.start().reading_disk(share));
    s.seen();
    for (folder, code) in [
        ("/volume1/photos", "not_found"),
        ("/volume1/booksellers", "not_found"),
        ("/volume1", "not_found"),
        ("/", "not_found"),
        // Where Kavita has it is not where the files are stored.
        ("/books/tales", "not_found"),
        ("/volume1/books/gone", "not_found"),
        ("/volume1/books/out", "not_found"),
        ("/volume1/books/out/kept", "not_found"),
        ("/volume1/books/tale.epub", "not_found"),
        ("/volume1/books/tales/../../photos", "bad_name"),
        ("/volume1/books/./tales", "bad_name"),
        ("/volume1/books//tales", "bad_name"),
        ("/volume1/books/tales/", "bad_name"),
        ("volume1/books/tales", "bad_name"),
        ("", "bad_name"),
    ] {
        let e = add(&bridge, "New", folder).await.unwrap_err();
        assert_eq!(e, code, "{folder:?}");
    }
    let long = format!("/volume1/books/{}", "x/".repeat(512) + "x");
    assert_eq!(add(&bridge, "New", &long).await.unwrap_err(), "bad_name");
    let hundred = "é".repeat(100);
    for name in ["", " ", " New", "New ", "Ne\nw", &format!("{hundred}é")] {
        let e = add(&bridge, name, "/volume1/books/tales").await;
        assert_eq!(e.unwrap_err(), "bad_name", "{name:?}");
    }
    assert!(s.seen().is_empty(), "Kavita was asked");
    // One the share has and Kavita does not: it is not given the same share.
    s.fake
        .lock()
        .unwrap()
        .folders
        .retain(|f| f != "/books/tales");
    let e = add(&bridge, "New", "/volume1/books/tales").await;
    assert_eq!(e.unwrap_err(), "storage");
    assert!(s.fake.lock().unwrap().made_libraries.is_empty());
    add(&bridge, &hundred, "/volume1/books/papers")
        .await
        .unwrap();

    // Not told where the files are stored, it can say of none where it is.
    let bridge = Arc::new(s.start());
    let e = add(&bridge, "New", "/volume1/books/papers").await;
    assert_eq!(e.unwrap_err(), "not_ready");
}

/// Kavita takes a second library of the same files without a word, and then
/// whoever may read one of the two reads them: a minor what is an adult's.
#[tokio::test]
async fn no_two_libraries_have_the_same_files() {
    let s = Setup::new().await;
    let share = s.share(&["tales/old", "talesmen"]);
    s.admin(ADMIN_KEY);
    let bridge = Arc::new(s.start().reading_disk(share));
    let tales = "/volume1/books/tales";
    let made = add(&bridge, "Tales", tales).await.unwrap();
    let everyone = SetRulesArgs {
        libraries: vec![SetReaders {
            name: "Tales".into(),
            readers: Readers::Everyone,
        }],
        ..SetRulesArgs::default()
    };
    bridge.set_rules(everyone).await.unwrap();
    // Asked again by who did not hear the answer: the same one, and who
    // reads it stays as an owner said.
    assert_eq!(add(&bridge, "Tales", tales).await.unwrap(), made);
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap(), ["Tales"]);
    for (name, folder, code) in [
        ("Tales", "/volume1/books/talesmen", "conflict"),
        ("Tales again", tales, "not_apart"),
        ("Old tales", "/volume1/books/tales/old", "not_apart"),
        ("All", "/volume1/books", "not_apart"),
    ] {
        let e = add(&bridge, name, folder).await.unwrap_err();
        assert_eq!(e, code, "{name}: {folder}");
    }
    assert_eq!(s.fake.lock().unwrap().made_libraries.len(), 1);
    add(&bridge, "Talesmen", "/volume1/books/talesmen")
        .await
        .unwrap();
}

/// What was said of a library that is gone is not said of one that has its
/// name now.
#[tokio::test]
async fn a_new_library_is_adults_whatever_one_of_its_name_was() {
    let s = Setup::new().await;
    let share = s.share(&["tales"]);
    s.making(Persons::new());
    // Scans, which minors could read, is gone.
    s.fake.lock().unwrap().libraries.remove(0);
    let bridge = Arc::new(s.start().reading_disk(share));
    add(&bridge, "Scans", "/volume1/books/tales").await.unwrap();
    assert!(sees(&bridge, &caller("di")).await.unwrap().is_empty());
    assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
}

/// Whoever was given the library that is gone is given the new one too: it is
/// another library to Kavita, though it has the name of the old.
#[tokio::test]
async fn a_library_made_again_is_given_to_those_who_had_the_one_before() {
    let s = Setup::new().await;
    let share = s.share(&["tales"]);
    let bridge = Arc::new(s.making(Persons::new()).reading_disk(share));
    let (cy, di) = (caller("cy"), caller("di"));
    assert_eq!(sees(&bridge, &cy).await.unwrap(), ["Scans", "Comics"]);
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Scans"]);
    // Comics, which adults read, is deleted in Kavita and made again.
    let gone = s.fake.lock().unwrap().libraries.pop().unwrap().id;
    s.fake.lock().unwrap().gone.push(gone);
    let made = add(&bridge, "Comics", "/volume1/books/tales").await;
    assert_ne!(made.unwrap().id, gone);
    assert_eq!(sees(&bridge, &cy).await.unwrap(), ["Scans", "Comics"]);
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Scans"]);
    assert_eq!(s.updates().len(), 1, "di never had it: not changed");
}

/// Nor is it made while the record still says of someone that they have it.
#[tokio::test]
async fn no_library_is_made_again_while_the_record_says_who_had_it() {
    let s = Setup::new().await;
    let share = s.share(&["tales"]);
    let bridge = Arc::new(s.making(Persons::new()).reading_disk(share));
    sees(&bridge, &caller("cy")).await.unwrap();
    s.fake.lock().unwrap().libraries.pop();
    s.stops_the_record()();
    let e = add(&bridge, "Comics", "/volume1/books/tales").await;
    assert_eq!(e.unwrap_err(), "storage");
    assert!(s.fake.lock().unwrap().made_libraries.is_empty());
    s.record_is_back();
    // Stopped here, it goes on after the next start.
    let share = s.share(&["tales"]);
    let bridge = Arc::new(s.start().reading_disk(share));
    add(&bridge, "Comics", "/volume1/books/tales")
        .await
        .unwrap();
    assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
}

/// Stopped after Kavita made the library and before the bridge gave it to
/// anyone, or saw that Kavita looked through it: asked again, it does both.
#[tokio::test]
async fn a_library_no_rule_names_is_given_to_adults_when_asked_again() {
    let s = Setup::new().await;
    let share = s.share(&["scans"]);
    s.fake.lock().unwrap().libraries[0].scanned = false;
    s.admin(ADMIN_KEY);
    let bridge = s.start().reading_disk(share);
    let bridge = Arc::new(bridge.looking_after(Duration::from_millis(5)));
    assert!(!check(&bridge).await.ready);
    add(&bridge, "Scans", "/volume1/books/scans").await.unwrap();
    assert!(check(&bridge).await.ready);
    assert_eq!(sees(&bridge, &caller("cy")).await.unwrap(), ["Scans"]);
    until(&|| s.fake.lock().unwrap().libraries[0].scanned).await;
}

#[tokio::test]
async fn a_folder_outside_the_share_is_shown_where_kavita_has_it() {
    let s = Setup::new().await;
    let share = s.share(&["scans"]);
    s.fake.lock().unwrap().libraries.push(Shelf {
        id: 3,
        name: "Mixed".into(),
        folders: vec!["/books/".into(), "/bookshop".into(), "/books/a/../b".into()],
        scanned: true,
    });
    s.admin(ADMIN_KEY);
    let bridge = Arc::new(s.start().reading_disk(share));
    let mixed = folders(&bridge).await.pop().unwrap();
    assert_eq!(mixed.folders, ["/volume1/books"]);
    assert_eq!(mixed.elsewhere, ["/bookshop", "/books/a/../b"]);
    // Without a share, all of them are.
    let all = folders(&Arc::new(s.start())).await;
    assert!(all.iter().all(|library| library.folders.is_empty()));
    assert_eq!(all[0].elsewhere, ["/books/scans"]);
}

/// Kavita puts a new library off by three hours while it looks through
/// another, and says nothing: it is asked again until it has looked.
#[tokio::test]
async fn a_new_library_is_looked_through_though_kavita_was_busy() {
    let s = Setup::new().await;
    let share = s.share(&["tales"]);
    s.admin(ADMIN_KEY);
    let bridge = s.start().reading_disk(share);
    let bridge = Arc::new(bridge.looking_after(Duration::from_millis(50)));
    s.fake.lock().unwrap().busy_scanning = true;
    let before = Instant::now();
    // Asked for more than once, it is not asked to look any more often: after
    // 50 ms, 150 ms and 350 ms.
    for _ in 0..5 {
        add(&bridge, "Tales", "/volume1/books/tales").await.unwrap();
    }
    let scans = |s: &Setup| {
        let seen = &s.fake.lock().unwrap().seen;
        seen.iter().filter(|r| r.ends_with("Library/scan")).count()
    };
    until(&|| scans(&s) >= 3).await;
    assert!(before.elapsed() >= Duration::from_millis(350));
    s.fake.lock().unwrap().busy_scanning = false;
    until(&|| s.fake.lock().unwrap().libraries[2].scanned).await;
}
