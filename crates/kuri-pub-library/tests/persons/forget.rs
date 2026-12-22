//! Someone who no longer has the library.

use std::sync::Arc;

use kuri_pub::Code;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub_library::config::{self, Persons};
use kuri_pub_library::service::Bridge;
use kuri_pub_library::state::Files;

use crate::kavita::{Setup, User, ask, caller, sees, service};

fn args(person: &str, number: u64) -> ForgetArgs {
    ForgetArgs {
        person: person.into(),
        number,
    }
}

/// `person` is forgotten by the change `number`, as setup asks for it.
async fn forget(bridge: &Arc<Bridge>, person: &str, number: u64) -> Result<(), String> {
    ask(bridge, &service("setup"), FORGET, args(person, number)).await
}

/// Everything the bridge's files say.
fn kept(s: &Setup) -> String {
    let files = s.files();
    [files.persons, files.given]
        .map(|file| std::fs::read_to_string(file).unwrap_or_default())
        .concat()
}

#[tokio::test]
async fn whoever_is_forgotten_is_gone_from_kavita_and_from_the_bridge() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    for who in ["cy", "di"] {
        sees(&bridge, &caller(who)).await.unwrap();
    }
    assert!(kept(&s).contains("cy"));
    forget(&bridge, "cy", 3).await.unwrap();
    assert_eq!(s.users(), ["di", "kim"]);
    assert!(!kept(&s).contains("cy"), "{}", kept(&s).contains("cy"));
    assert_eq!(
        bridge.readers(),
        [kuri_link::Person::new("di").unwrap()],
        "no one else's place is touched"
    );
    assert!(kept(&s).contains("di"));
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap().len(), 1);

    // Given the library back, they are someone new to it.
    let key = |s: &Setup| s.user("cy").key;
    sees(&bridge, &caller("cy")).await.unwrap();
    let made = key(&s);
    // The same change again, or one from before it, drops nothing: not at
    // once, and not after a restart.
    s.seen();
    for bridge in [bridge, Arc::new(s.start())] {
        for number in [3, 2, 0] {
            forget(&bridge, "cy", number).await.unwrap();
        }
        assert!(s.seen().is_empty(), "Kavita was asked");
        assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
        assert_eq!(key(&s), made);
        s.seen();
    }
    // A later one does.
    let bridge = Arc::new(s.start());
    forget(&bridge, "cy", 4).await.unwrap();
    assert_eq!(s.users(), ["di", "kim"]);
    // One of whom there is nothing is forgotten as well.
    forget(&bridge, "el", 5).await.unwrap();
}

/// The user the bridge made is the one with its mark, whatever became of
/// them in Kavita; and no one else is, whatever they are called.
#[tokio::test]
async fn it_is_the_bridges_user_who_goes_whatever_they_are_called() {
    let s = Setup::new().await;
    let mark = "bo@kuri-pub-library.invalid";
    let user = |email: &str, confirmed: bool| User {
        email: email.into(),
        confirmed,
        ..User::default()
    };
    for (name, there) in [
        // Confirmed in Kavita by someone's hand, under a name of theirs.
        ("Robert", user("BO@kuri-pub-library.invalid", true)),
        // Named as the person is, and another's.
        ("bo", user("bo@example.org", true)),
        ("bobby", user("bobby@kuri-pub-library.invalid", true)),
    ] {
        s.fake.lock().unwrap().users.insert(name.into(), there);
    }
    let bridge = Arc::new(s.making(Persons::new()));
    forget(&bridge, "bo", 1).await.unwrap();
    assert_eq!(s.users(), ["bo", "bobby", "kim"]);
    // Invited, and never confirmed.
    let there = user(mark, false);
    s.fake.lock().unwrap().users.insert(mark.into(), there);
    forget(&bridge, "bo", 2).await.unwrap();
    assert_eq!(s.users(), ["bo", "bobby", "kim"]);

    // Kim's user was made by hand: the bridge drops their key, and no more.
    let kim = config::parse_persons("kim KIM-SECRET-KEY-1\n").unwrap();
    let bridge = Arc::new(s.making(kim));
    sees(&bridge, &caller("kim")).await.unwrap();
    forget(&bridge, "kim", 1).await.unwrap();
    assert!(bridge.readers().is_empty());
    assert!(!kept(&s).contains("kim"));
    assert_eq!(s.users(), ["bo", "bobby", "kim"]);
}

/// Stopped between making someone and keeping their key, the bridge has a
/// user there that no one can be answered as. Taking the library from the
/// person and giving it back mends that.
#[tokio::test]
async fn someone_whose_key_was_lost_is_made_anew_once_they_are_forgotten() {
    let s = Setup::new().await;
    s.made_before("cy", &[1, 2], -1);
    let bridge = Arc::new(s.making(Persons::new()));
    assert_eq!(sees(&bridge, &caller("cy")).await, Err(Code::NoPerson));
    forget(&bridge, "cy", 1).await.unwrap();
    assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
    assert_ne!(s.user("cy").key.as_deref(), Some("OLD-SECRET-KEY-1"));
}

/// What did not get to its end is not taken for done, now or after a
/// restart; and the person is not served meanwhile.
#[tokio::test]
async fn a_change_that_failed_is_not_taken_for_made() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    sees(&bridge, &caller("cy")).await.unwrap();
    s.fake.lock().unwrap().no_list = true;
    assert_eq!(forget(&bridge, "cy", 1).await.unwrap_err(), "storage");
    s.fake.lock().unwrap().no_list = false;
    // Kavita says it deleted them, and has them still.
    s.fake.lock().unwrap().drop_delete = true;
    assert_eq!(forget(&bridge, "cy", 1).await.unwrap_err(), "storage");
    s.fake.lock().unwrap().drop_delete = false;
    // Or does not say whose email is whose, which is not that theirs is gone.
    s.fake.lock().unwrap().hide_email = true;
    assert_eq!(forget(&bridge, "cy", 1).await.unwrap_err(), "storage");
    s.fake.lock().unwrap().hide_email = false;
    assert_eq!(s.users(), ["cy", "kim"]);
    assert!(!kept(&s).contains("cy"), "their key went first");
    assert_eq!(sees(&bridge, &caller("cy")).await, Err(Code::NoPerson));

    let bridge = Arc::new(s.start());
    forget(&bridge, "cy", 1).await.unwrap();
    assert_eq!(s.users(), ["kim"]);
}

/// A number is answered only once it is written down: else a restart would
/// drop who was given the library back since.
#[tokio::test]
async fn a_number_that_cannot_be_kept_is_not_answered() {
    let s = Setup::new().await;
    drop(s.making(Persons::new()));
    let files = Files {
        forgotten: s.dir.path().join("gone/forgotten"),
        ..s.files()
    };
    let bridge = Arc::new(s.started(files).unwrap());
    sees(&bridge, &caller("cy")).await.unwrap();
    for _ in 0..2 {
        assert_eq!(forget(&bridge, "cy", 1).await.unwrap_err(), "storage");
    }
    // What says who was forgotten is read, or the bridge does not start: a
    // file no one can read would forget them all over again.
    std::fs::write(s.files().forgotten, "{\"cy\": ").unwrap();
    assert!(s.started(s.files()).is_err());
}

/// A request that came before the person was forgotten makes no one after,
/// wherever it is when that happens.
#[tokio::test]
async fn a_request_under_way_brings_nothing_back() {
    for at in [
        // Kavita is making the user.
        "/api/Account/invite",
        "/api/Account/confirm-email",
        "/api/Account/create-auth-key",
        // They are made, and asked for something.
        "/api/Library/libraries",
    ] {
        let s = Setup::new().await;
        let bridge = Arc::new(s.making(Persons::new()));
        if at.ends_with("libraries") {
            sees(&bridge, &caller("cy")).await.unwrap();
        }
        let hold = s.hold(at);
        let ask = |who: &'static str| {
            let bridge = bridge.clone();
            tokio::spawn(async move { sees(&bridge, &caller(who)).await })
        };
        let first = ask("cy");
        hold.reached().await;
        // Another of theirs waits behind it.
        let second = ask("cy");
        tokio::task::yield_now().await;
        let forgetting = {
            let bridge = bridge.clone();
            tokio::spawn(async move { forget(&bridge, "cy", 1).await })
        };
        // Told to wait, or done: either way it was asked before they go on.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        hold.go_on.notify_one();
        forgetting.await.unwrap().unwrap();
        assert_eq!(first.await.unwrap(), Err(Code::NoPerson), "{at}");
        let second = second.await.unwrap();
        if at.ends_with("libraries") {
            // It may have been answered before.
            assert!(matches!(second, Ok(_) | Err(Code::NoPerson)), "{at}");
        } else {
            assert_eq!(second, Err(Code::NoPerson), "{at}");
        }
        assert_eq!(s.users(), ["kim"], "{at}");
        assert!(!kept(&s).contains("cy"), "{at}");
        // One made after it is another's word.
        assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
    }
}

/// With no admin's key the bridge cannot delete a user it made, and says so
/// before it drops anything.
#[tokio::test]
async fn with_no_admin_key_a_user_the_bridge_made_is_not_said_to_be_gone() {
    let s = Setup::new().await;
    let made = s.making(Persons::new());
    sees(&made, &caller("cy")).await.unwrap();
    let persons = config::read_persons(&s.persons()).unwrap();
    for remembered in [true, false] {
        if !remembered {
            std::fs::remove_file(s.given()).unwrap();
        }
        let bridge = Arc::new(s.bridge(persons.clone()));
        assert_eq!(forget(&bridge, "cy", 1).await.unwrap_err(), "not_ready");
        assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
    }
    // Nor one whose key Kavita does not take: it says nothing of whose it is.
    std::fs::remove_file(s.persons()).unwrap();
    let old = config::parse_persons("bo OLD-SECRET-KEY-1\n").unwrap();
    let bridge = Arc::new(s.bridge(old));
    assert_eq!(forget(&bridge, "bo", 1).await.unwrap_err(), "not_ready");
    // One made by hand it need not delete.
    let kim = config::parse_persons("kim KIM-SECRET-KEY-1\n").unwrap();
    let bridge = Arc::new(s.bridge(kim));
    forget(&bridge, "kim", 1).await.unwrap();
    assert!(bridge.readers().is_empty());
}

#[tokio::test]
async fn a_name_no_person_has_is_refused() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    for name in ["", "Cy", "pub.library", "cy@kuri-pub-library.invalid"] {
        let e = forget(&bridge, name, 1).await.unwrap_err();
        assert_eq!(e, "bad_name", "{name}");
    }
}

/// Asked twice at once, as by a caller that gave up and asks again: done once.
#[tokio::test]
async fn one_change_asked_twice_at_once_is_done_once() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    sees(&bridge, &caller("cy")).await.unwrap();
    s.seen();
    let hold = s.hold("/api/Users/delete-user");
    let ask = || {
        let bridge = bridge.clone();
        tokio::spawn(async move { forget(&bridge, "cy", 1).await })
    };
    let first = ask();
    hold.reached().await;
    let second = ask();
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    hold.go_on.notify_one();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    let seen = s.seen();
    let lists = seen.iter().filter(|r| r.ends_with("GET /api/Users"));
    assert_eq!(lists.count(), 2, "before and after: {seen:?}");
}
