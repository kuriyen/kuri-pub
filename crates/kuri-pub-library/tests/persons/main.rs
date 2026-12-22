//! The bridge and the Kavita users behind the persons it answers, against a
//! Kavita of the test's own ([`kavita`]): a person the bridge has no key for
//! is made one, with an admin's key, and changed when what the household or
//! the rules say of them does.

mod admin;
mod forget;
mod kavita;
mod owners;
mod setting_up;

use std::sync::Arc;
use std::time::Duration;

use kavita::{Fake, Setup, User, ask, caller, claiming, device, owner, rules, sees, service};
use kuri_link::{Service, Value};
use kuri_pub::access::{self, MethodKind};
use kuri_pub::{Code, library};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Given, Persons};
use kuri_pub_library::kavita::Kavita;
use kuri_pub_library::rules::Rules;
use kuri_pub_library::service::Bridge;
use kuri_pub_library::state::Files;

#[tokio::test]
async fn a_person_with_no_key_is_made_once_kept_and_served() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    // Two first requests at once.
    let (a, b) = tokio::join!(
        {
            let bridge = bridge.clone();
            async move { bridge.libraries(&caller("cy")).await }
        },
        {
            let bridge = bridge.clone();
            async move { bridge.libraries(&caller("cy")).await }
        },
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.len(), 2, "served as cy, who sees what an adult does");
    assert_eq!(a, b);
    let invites = s.invites();
    assert_eq!(invites.len(), 1, "one user made");
    assert_eq!(invites[0]["email"], "cy@kuri-pub-library.invalid");
    assert_eq!(
        s.users(),
        ["cy", "kim"],
        "confirmed under the person's name"
    );
    assert_eq!(invites[0]["roles"], serde_json::json!(["Login"]));
    // By name: Comics, then Scans.
    assert_eq!(invites[0]["libraries"], serde_json::json!([2, 1]));
    assert_eq!(invites[0]["ageRestriction"]["ageRating"], -1);

    // Kept: the file is private, and a bridge started from it serves cy
    // without making anyone.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(s.persons()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let kept = config::read_persons(&s.persons()).unwrap();
    assert_eq!(kept.len(), 1);
    let again = s.bridge(kept);
    assert_eq!(again.libraries(&caller("cy")).await.unwrap().len(), 2);
    assert_eq!(s.invites().len(), 1);

    // A second new person is added beside the first: under age, so made a
    // minor, with the minors' library and age limit.
    bridge.libraries(&caller("di")).await.unwrap();
    assert_eq!(config::read_persons(&s.persons()).unwrap().len(), 2);
    let invites = s.invites();
    assert_eq!(invites[1]["email"], "di@kuri-pub-library.invalid");
    assert_eq!(invites[1]["libraries"], serde_json::json!([1]));
    assert_eq!(invites[1]["ageRestriction"]["ageRating"], 2);
    assert_eq!(invites[1]["ageRestriction"]["includeUnknowns"], true);
}

#[tokio::test]
async fn a_person_whose_age_is_not_said_is_made_a_minor() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    // An older gateway, or one that was told nothing of them.
    let unsaid = claiming(&[
        ("person", Value::Text("cy".into())),
        ("household", Value::Bool(true)),
    ]);
    bridge.libraries(&unsaid).await.unwrap();
    let invites = s.invites();
    assert_eq!(invites[0]["libraries"], serde_json::json!([1]));
    assert_eq!(invites[0]["ageRestriction"]["ageRating"], 2);
}

/// A key in `persons` is no way in by itself: what counts is that the
/// household has the person still.
#[tokio::test]
async fn a_person_not_of_the_household_is_neither_made_nor_served() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    bridge.libraries(&caller("cy")).await.unwrap();
    let asked = s.fake.lock().unwrap().seen.len();
    // Cy was removed; eve never was of it.
    for who in ["cy", "eve"] {
        let e = bridge
            .libraries(&device(who, false, false))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NoPerson, "{who}: {e}");
    }
    // Nor served by a gateway that says nothing of the household.
    let old = claiming(&[("person", Value::Text("cy".into()))]);
    let e = bridge.libraries(&old).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.fake.lock().unwrap().seen.len(), asked, "Kavita not asked");
    assert_eq!(s.users(), ["cy", "kim"]);
    assert_eq!(config::read_persons(&s.persons()).unwrap().len(), 1);
}

#[tokio::test]
async fn a_minor_is_kept_from_series_with_no_rating_when_the_rules_say() {
    let s = Setup::new().await;
    let narrow = Rules {
        minor_age_rating: 8,
        minor_unrated: false,
        ..rules()
    };
    let bridge = s.making_with(Persons::new(), narrow);
    bridge.libraries(&caller("di")).await.unwrap();
    // An adult's limit is none, whatever the minors' says.
    bridge.libraries(&caller("cy")).await.unwrap();
    let invites = s.invites();
    assert_eq!(invites[0]["ageRestriction"]["ageRating"], 8);
    assert_eq!(invites[0]["ageRestriction"]["includeUnknowns"], false);
    assert_eq!(invites[1]["ageRestriction"]["ageRating"], -1);
    assert_eq!(invites[1]["ageRestriction"]["includeUnknowns"], true);
}

#[tokio::test]
async fn no_one_is_made_with_less_than_the_rules_give_them() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    // Comics, which only adults read, has gone from Kavita.
    s.fake.lock().unwrap().gone = vec![2];
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert!(e.detail.contains("Comics"), "{e}");
    assert!(s.invites().is_empty());
    assert_eq!(s.users(), ["kim"]);
    assert!(!s.persons().exists());
    // A minor, whose libraries are all there, is made.
    bridge.libraries(&caller("di")).await.unwrap();
    assert_eq!(s.invites().len(), 1);
}

#[tokio::test]
async fn a_name_kavita_has_is_never_taken_over() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("kim")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert!(e.detail.contains("by hand"), "{e}");
    assert!(s.invites().is_empty());
    assert!(!s.persons().exists());
    // Nor one invited by hand and not yet confirmed, nor one whose email is
    // the name.
    for (name, email) in [("lee@example.org", "lee"), ("mo", "mo@example.org")] {
        let user = User {
            email: email.into(),
            ..User::default()
        };
        s.fake.lock().unwrap().users.insert(name.into(), user);
    }
    for who in ["lee", "mo"] {
        let e = bridge.libraries(&caller(who)).await.unwrap_err();
        assert_eq!(e.code, Code::NoPerson, "{who}: {e}");
    }
    assert!(s.invites().is_empty());
    assert_eq!(s.users().len(), 3, "no one deleted");
}

#[tokio::test]
async fn a_step_that_fails_takes_the_half_made_user_away_and_a_retry_starts_clean() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    // Someone an admin invited by hand, not yet confirmed: not the bridge's.
    let hand = User {
        email: "lee@example.org".into(),
        ..User::default()
    };
    s.fake
        .lock()
        .unwrap()
        .users
        .insert("lee@example.org".into(), hand);
    s.fake.lock().unwrap().no_key = true;
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert_eq!(
        s.users(),
        ["kim", "lee@example.org"],
        "deleted again, and only it"
    );
    assert!(!s.persons().exists(), "nothing written without a key");

    s.fake.lock().unwrap().no_key = false;
    bridge.libraries(&caller("cy")).await.unwrap();
    assert_eq!(s.invites().len(), 2);
    assert_eq!(config::read_persons(&s.persons()).unwrap().len(), 1);
    assert_eq!(s.users(), ["cy", "kim", "lee@example.org"]);
}

#[tokio::test]
async fn a_key_that_cannot_be_written_down_takes_the_user_away() {
    let s = Setup::new().await;
    drop(s.making(Persons::new()));
    // A persons file in a folder that is not there cannot be written.
    let gone = Files {
        persons: s.dir.path().join("gone/persons"),
        ..s.files()
    };
    let bridge = s.started(gone).unwrap();
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(!e.detail.contains("SECRET"), "{e}");
    assert_eq!(s.users(), ["kim"], "deleted again");
    // And the person is not served from memory either.
    let again = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(again.code, Code::Storage);
}

#[tokio::test]
async fn without_an_admin_key_a_person_with_no_key_is_refused_and_kavita_is_not_asked() {
    let s = Setup::new().await;
    let bridge = s.bridge(Persons::new());
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert!(s.fake.lock().unwrap().seen.is_empty());
}

#[tokio::test]
async fn an_admin_key_kavita_refuses_is_said_and_no_fault_shows_a_key() {
    let s = Setup::new().await;
    drop(s.making(Persons::new()));
    s.admin("WRONG-SECRET-KEY");
    let bridge = s.start();
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert!(e.detail.contains("admin key"), "{e}");
    assert!(!e.detail.contains("SECRET"), "{e}");
    assert!(s.invites().is_empty());

    // A server that breaks while looking makes no one either.
    let bridge = s.making(Persons::new());
    s.fake.lock().unwrap().no_list = true;
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert!(!e.detail.contains("SECRET"), "{e}");
    assert!(s.invites().is_empty());
}

#[tokio::test]
async fn an_invitation_answered_badly_is_undone() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    s.fake.lock().unwrap().cut_invite = true;
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert_eq!(s.users(), ["kim"], "deleted again");
}

#[tokio::test]
async fn a_user_the_bridge_left_invited_is_made_again_and_a_confirmed_one_is_not_touched() {
    let s = Setup::new().await;
    // Left by a bridge stopped halfway: cy invited and never confirmed;
    // di confirmed, with a key that is perhaps another bridge's.
    for (name, email, confirmed) in [
        (
            "cy@kuri-pub-library.invalid",
            "cy@kuri-pub-library.invalid",
            false,
        ),
        ("di", "di@kuri-pub-library.invalid", true),
    ] {
        let user = User {
            email: email.into(),
            confirmed,
            key: confirmed.then(|| "OLD-SECRET-KEY-1".into()),
            ..User::default()
        };
        s.fake.lock().unwrap().users.insert(name.into(), user);
    }
    let bridge = s.making(Persons::new());
    bridge.libraries(&caller("cy")).await.unwrap();
    let e = bridge.libraries(&caller("di")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    // What can be done about it, by who can.
    assert!(e.detail.contains("gives it back"), "{e}");
    assert_eq!(s.users(), ["cy", "di", "kim"]);
    assert_eq!(s.invites().len(), 1);
    assert_eq!(config::read_persons(&s.persons()).unwrap().len(), 1);
    let fake = s.fake.lock().unwrap();
    assert_eq!(fake.users["di"].key.as_deref(), Some("OLD-SECRET-KEY-1"));
}

#[tokio::test]
async fn a_left_over_invitation_is_cleared_even_when_a_library_has_gone() {
    let s = Setup::new().await;
    s.fake.lock().unwrap().users.insert(
        "di@kuri-pub-library.invalid".into(),
        User {
            email: "di@kuri-pub-library.invalid".into(),
            confirmed: false,
            key: None,
            ..User::default()
        },
    );
    s.fake.lock().unwrap().gone = vec![1];
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("di")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(
        s.users(),
        ["kim"],
        "the invitation, and its token, are gone"
    );
    assert!(s.invites().is_empty(), "and no new one is sent");
}

#[tokio::test]
async fn a_key_that_would_break_the_persons_file_is_not_kept() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    for bad in [
        "MADE-SECRET-KEY-1\nmallory  MADE-SECRET-KEY-2",
        "MADE-SECRET#KEY-12345",
        "SHORT",
    ] {
        s.fake.lock().unwrap().bad_key = Some(bad.into());
        let e = bridge.libraries(&caller("cy")).await.unwrap_err();
        assert_eq!(e.code, Code::Storage, "{e}");
        assert!(!e.detail.contains("SECRET"), "{e}");
        assert!(!s.persons().exists());
        assert_eq!(s.users(), ["kim"], "deleted again");
    }
}

#[tokio::test]
async fn a_caller_that_gives_up_does_not_leave_a_person_half_made() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    // The invitation takes 50 ms: give up well before.
    let gave_up = tokio::time::timeout(
        std::time::Duration::from_millis(10),
        bridge.libraries(&caller("cy")),
    )
    .await;
    assert!(gave_up.is_err());
    // Made to the end all the same, which is when their key is kept: waited
    // for, since a busy machine takes its time.
    let kept = || s.persons().exists() && config::read_persons(&s.persons()).unwrap().len() == 1;
    for _ in 0..3000 {
        if kept() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(kept(), "not made to the end in 30 seconds");
    assert_eq!(s.users(), ["cy", "kim"]);
    bridge.libraries(&caller("cy")).await.unwrap();
    assert_eq!(s.invites().len(), 1);
}

#[tokio::test]
async fn a_user_the_bridge_made_and_an_admin_renamed_is_not_touched() {
    let s = Setup::new().await;
    let user = User {
        email: "cy@kuri-pub-library.invalid".into(),
        confirmed: true,
        key: Some("OLD-SECRET-KEY-1".into()),
        ..User::default()
    };
    s.fake.lock().unwrap().users.insert("cyrus".into(), user);
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.users(), ["cyrus", "kim"]);
    assert!(s.invites().is_empty());
}

#[tokio::test]
async fn an_invitation_kavita_refuses_takes_nothing_away() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    s.fake.lock().unwrap().refuse_invite = true;
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert_eq!(s.users(), ["cy", "kim"], "the other bridge's cy is kept");
    let fake = s.fake.lock().unwrap();
    assert!(
        !fake.seen.iter().any(|r| r.contains("DELETE")),
        "{:?}",
        fake.seen
    );
}

#[tokio::test]
async fn an_invitation_saved_before_a_server_error_is_undone() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    s.fake.lock().unwrap().lose_invite = true;
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::Storage, "{e}");
    assert_eq!(s.users(), ["kim"], "deleted again");
}

#[tokio::test]
async fn a_reader_whose_email_moves_while_the_bridge_looks_is_not_taken_for_half_made() {
    let s = Setup::new().await;
    let user = User {
        email: "cy@kuri-pub-library.invalid".into(),
        confirmed: true,
        key: Some("CY-SECRET-KEY".into()),
        ..User::default()
    };
    s.fake.lock().unwrap().users.insert("cy".into(), user);
    s.fake.lock().unwrap().moved_email = Some(("cy".into(), "cy@example.org".into()));
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.users(), ["cy", "kim"]);
}

#[tokio::test]
async fn a_reader_renamed_in_case_while_the_bridge_looks_is_not_taken_for_half_made() {
    let s = Setup::new().await;
    let user = User {
        email: "cy@kuri-pub-library.invalid".into(),
        confirmed: true,
        key: Some("CY-SECRET-KEY".into()),
        ..User::default()
    };
    s.fake.lock().unwrap().users.insert("cy".into(), user);
    s.fake.lock().unwrap().renamed_case = Some("cy".into());
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.users(), ["cy", "kim"]);
}

/// What the household says of a person holds from their next request: their
/// user is changed before the answer, and only when there is a change.
#[tokio::test]
async fn a_reader_follows_what_the_household_says() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    let (all, few) = (
        vec!["Scans".to_string(), "Comics".into()],
        vec!["Scans".to_string()],
    );
    assert_eq!(sees(&bridge, &grown).await, Ok(all.clone()));
    assert_eq!(sees(&bridge, &grown).await, Ok(all.clone()));
    let before = s.user("cy");
    assert!(s.updates().is_empty(), "made with it, so not changed");

    assert_eq!(sees(&bridge, &young).await, Ok(few.clone()));
    assert_eq!(sees(&bridge, &young).await, Ok(few));
    let after = s.user("cy");
    assert_eq!((&after.libraries, after.age), (&vec![1], (2, true)));
    // Nothing else of theirs changed: not their name, their email, their
    // roles or their key.
    let rest = |u: User| (u.id, u.email, u.confirmed, u.key, u.roles);
    assert_eq!(rest(after), rest(before));
    assert_eq!(s.updates().len(), 1, "changed once: {:?}", s.updates());
    assert_eq!(s.updates()[0]["identityProvider"], 0);

    assert_eq!(sees(&bridge, &grown).await, Ok(all));
    assert_eq!(s.user("cy").age, (-1, true));
    // A gateway that stops saying their age is not one that says adult.
    let unsaid = claiming(&[
        ("person", Value::Text("cy".into())),
        ("household", Value::Bool(true)),
    ]);
    assert_eq!(sees(&bridge, &unsaid).await, Ok(vec!["Scans".to_string()]));
    assert_eq!(s.updates().len(), 3);
    assert_eq!(s.invites().len(), 1);
}

#[tokio::test]
async fn a_reader_who_cannot_be_changed_is_refused_until_they_are() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    sees(&bridge, &grown).await.unwrap();
    let asked = "cy GET /api/Library/libraries".to_string();
    assert!(s.seen().contains(&asked));

    // Kavita refuses the change, or says it made one and did not; a
    // library to give has gone; the admin's list cannot be read.
    type Break = fn(&mut Fake, bool);
    let broken: [(Break, Code); 4] = [
        (|f, on| f.refuse_update = on, Code::Storage),
        (|f, on| f.drop_update = on, Code::Storage),
        (|f, on| f.no_list = on, Code::Storage),
        (
            |f, on| f.gone = if on { vec![1] } else { vec![] },
            Code::NoPerson,
        ),
    ];
    for (break_it, code) in broken {
        break_it(&mut s.fake.lock().unwrap(), true);
        assert_eq!(sees(&bridge, &young).await, Err(code));
        assert!(!s.seen().contains(&asked), "nothing asked as them");
        break_it(&mut s.fake.lock().unwrap(), false);
    }
    // What they had is still what an adult has, and is still served as such.
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
    assert_eq!(sees(&bridge, &young).await, Ok(vec!["Scans".to_string()]));
}

#[tokio::test]
async fn what_was_given_is_kept_and_an_admins_change_stands_until_ours() {
    let s = Setup::new().await;
    sees(&s.making(Persons::new()), &caller("di"))
        .await
        .unwrap();
    let persons = || config::read_persons(&s.persons()).unwrap();
    assert_eq!(config::read_given(&s.given()).unwrap().len(), 1);

    // An admin gives di one library more, in Kavita.
    s.by_hand("di", |u| u.libraries = vec![1, 2]);
    s.seen();
    let again = s.making(persons());
    assert_eq!(sees(&again, &caller("di")).await.unwrap().len(), 2);
    let seen = s.seen();
    assert!(!seen.iter().any(|r| r.starts_with("admin")), "{seen:?}");

    // The rules change: di has what they say, and only that.
    let looser = Rules {
        minor_age_rating: 8,
        ..rules()
    };
    let changed = s.making_with(persons(), looser.clone());
    assert_eq!(sees(&changed, &caller("di")).await.unwrap().len(), 1);
    assert_eq!(s.user("di").age, (8, true));

    // Without the record, Kavita is asked, and told only if need be.
    std::fs::remove_file(s.given()).unwrap();
    let told = s.updates().len();
    let forgot = s.making_with(persons(), looser);
    sees(&forgot, &caller("di")).await.unwrap();
    assert_eq!(s.updates().len(), told);
    assert_eq!(config::read_given(&s.given()).unwrap().len(), 1);
}

/// An installation from before kept no record of what it gave, and may have
/// given an adult's to someone the household says is under age.
#[tokio::test]
async fn a_reader_made_before_there_was_a_record_is_brought_in_step() {
    let s = Setup::new().await;
    let persons = s.made_before("bo", &[1, 2], -1);
    let bridge = s.making(persons);
    assert_eq!(
        sees(&bridge, &caller("bo")).await,
        Ok(vec!["Scans".to_string()])
    );
    let bo = s.user("bo");
    assert_eq!((bo.libraries, bo.age), (vec![1], (2, true)));
    assert_eq!(bo.key.as_deref(), Some("OLD-SECRET-KEY-1"));

    // Renamed by an admin since, they are the bridge's still.
    let s = Setup::new().await;
    let persons = s.made_before("bo", &[1, 2], -1);
    let user = s.fake.lock().unwrap().users.remove("bo").unwrap();
    s.fake.lock().unwrap().users.insert("Robert".into(), user);
    assert_eq!(
        sees(&s.making(persons), &caller("bo")).await.unwrap().len(),
        1
    );
    assert_eq!(s.user("Robert").libraries, [1]);
}

#[tokio::test]
async fn a_user_made_by_hand_is_an_admins_to_keep() {
    let s = Setup::new().await;
    let kim = config::parse_persons("kim KIM-SECRET-KEY-1\n").unwrap();
    let before = s.user("kim");
    let bridge = s.making(kim.clone());
    for minor in [true, false, true] {
        let seen = sees(&bridge, &device("kim", true, minor)).await;
        assert_eq!(seen.unwrap().len(), 2);
    }
    assert_eq!(s.user("kim"), before);
    let seen = s.seen();
    assert!(!seen.iter().any(|r| r.starts_with("admin")), "{seen:?}");
    let looks = seen.iter().filter(|r| r.ends_with("/api/Account")).count();
    assert_eq!(looks, 1, "looked at once: {seen:?}");

    // Nor has every user an email.
    s.by_hand("kim", |u| u.email.clear());
    let seen = sees(&s.making(kim.clone()), &caller("kim")).await;
    assert_eq!(seen.unwrap().len(), 2);

    // But a Kavita that does not say is not one that says by hand.
    s.fake.lock().unwrap().hide_email = true;
    let seen = sees(&s.making(kim), &caller("kim")).await;
    assert_eq!(seen, Err(Code::Storage));
}

/// Whoever holds the admin key holds all of Kavita, so a home may take it
/// away once everyone is made. The users it made can then not be changed.
#[tokio::test]
async fn with_no_admin_key_a_minor_is_not_given_what_an_adult_was() {
    let s = Setup::new().await;
    let made = s.making(Persons::new());
    sees(&made, &caller("cy")).await.unwrap();
    sees(&made, &caller("di")).await.unwrap();
    let persons = config::read_persons(&s.persons()).unwrap();

    for remembered in [true, false] {
        if !remembered {
            std::fs::remove_file(s.given()).unwrap();
        }
        let bridge = s.bridge(persons.clone());
        // An adult reads what they were given, be it a minor's.
        assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
        let grown = device("di", true, false);
        assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 1);
        // Cy, now under age, was given an adult's.
        let young = device("cy", true, true);
        assert_eq!(sees(&bridge, &young).await, Err(Code::NoPerson));
        // Di is still what she was made as, if the bridge knows it.
        let di = sees(&bridge, &caller("di")).await;
        if remembered {
            assert_eq!(di.unwrap().len(), 1);
        } else {
            assert_eq!(di, Err(Code::NoPerson));
        }
    }
    assert!(s.updates().is_empty());
}

#[tokio::test]
async fn an_admin_of_kavita_is_left_alone_and_is_no_minors_user() {
    let s = Setup::new().await;
    let persons = s.made_before("bo", &[1, 2], -1);
    s.by_hand("bo", |u| u.roles = vec!["Admin".into()]);
    let bridge = s.making(persons);
    let grown = device("bo", true, false);
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
    assert_eq!(sees(&bridge, &caller("bo")).await, Err(Code::NoPerson));
    assert!(s.updates().is_empty(), "no role is taken from anyone");
    s.by_hand("bo", |u| u.roles = vec!["Login".into()]);
    assert_eq!(sees(&bridge, &caller("bo")).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_change_asked_twice_at_once_is_made_once_and_to_the_end() {
    let s = Setup::new().await;
    let persons = s.made_before("bo", &[1, 2], -1);
    let bridge = Arc::new(s.making(persons));
    let one = |bridge: Arc<Bridge>| async move { sees(&bridge, &caller("bo")).await };
    let (a, b) = tokio::join!(one(bridge.clone()), one(bridge.clone()));
    assert_eq!((a.unwrap().len(), b.unwrap().len()), (1, 1));
    assert_eq!(s.updates().len(), 1);
}

/// The record never says someone was given what they may no longer have, so
/// they are changed only once it says nothing of them.
#[tokio::test]
async fn no_reader_is_changed_while_the_record_says_what_they_had() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    assert_eq!(sees(&bridge, &young).await.unwrap().len(), 1);

    s.stops_the_record()();
    for _ in 0..2 {
        assert_eq!(sees(&bridge, &grown).await, Err(Code::Storage));
        assert!(s.updates().is_empty(), "Kavita was asked to change them");
    }
    assert_eq!(
        sees(&bridge, &young).await.unwrap().len(),
        1,
        "as they were"
    );
    s.record_is_back();
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
}

/// A reader is made an adult's, and the bridge is killed before it has written
/// that down. By the time it starts again the household says they are under
/// age, which is what they were when it last wrote.
#[tokio::test]
async fn a_change_that_was_not_written_down_is_not_taken_for_one_not_made() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    sees(&bridge, &young).await.unwrap();

    s.fake.lock().unwrap().meanwhile =
        Some(("/api/Account/update", Box::new(s.stops_the_record())));
    // A record that cannot be written now stops no one.
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
    s.record_is_back();
    drop(bridge);
    let again = s.making(config::read_persons(&s.persons()).unwrap());
    assert_eq!(sees(&again, &young).await, Ok(vec!["Scans".to_string()]));
    assert_eq!(s.user("cy").libraries, [1]);
}

/// The same for one who is made: their key was taken out of `persons` by
/// hand, and the record was left as it was.
#[tokio::test]
async fn a_reader_made_again_is_not_taken_for_who_they_were() {
    let s = Setup::new().await;
    let minors = rules().access(false);
    let cy = kuri_link::Person::new("cy").unwrap();
    config::write_given(&s.given(), &Given::from([(cy, minors)])).unwrap();
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));

    s.fake.lock().unwrap().meanwhile = Some((
        "/api/Account/create-auth-key",
        Box::new(s.stops_the_record()),
    ));
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
    s.record_is_back();
    drop(bridge);
    let again = s.making(config::read_persons(&s.persons()).unwrap());
    assert_eq!(sees(&again, &young).await, Ok(vec!["Scans".to_string()]));
}

/// Kavita made a change and could not say so: what the bridge knew before is
/// no longer to be gone by, in this run either.
#[tokio::test]
async fn a_change_of_which_nothing_is_heard_is_not_taken_for_one_not_made() {
    let s = Setup::new().await;
    let bridge = s.making(Persons::new());
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    sees(&bridge, &young).await.unwrap();
    s.fake.lock().unwrap().lose_update = true;
    assert_eq!(sees(&bridge, &grown).await, Err(Code::Storage));
    s.fake.lock().unwrap().lose_update = false;
    assert_eq!(s.user("cy").libraries, [1, 2]);
    assert_eq!(sees(&bridge, &young).await, Ok(vec!["Scans".to_string()]));
    assert_eq!(s.user("cy").libraries, [1]);
}

/// Kavita takes a change of one reader and never says that it did: whoever
/// comes after them waits for as long as a call may take, and is served.
#[tokio::test]
async fn a_kavita_that_never_answers_for_one_is_not_waited_for_by_all() {
    let s = Setup::new().await;
    drop(s.making(Persons::new()));
    let cache = Cache::open(&s.dir.path().join("cache"), 1 << 20).unwrap();
    let kavita = Kavita::new(&s.at).unwrap();
    let kavita = kavita.waiting(Duration::from_secs(4)).unwrap();
    let bridge = Arc::new(Bridge::open(kavita, s.files(), cache, 64).unwrap());
    sees(&bridge, &device("cy", true, true)).await.unwrap();
    let hold = s.hold("/api/Account/update");
    let slow = tokio::spawn({
        let bridge = bridge.clone();
        async move { sees(&bridge, &device("cy", true, false)).await }
    });
    hold.reached().await;
    let next = caller("di");
    let next = tokio::time::timeout(Duration::from_secs(60), sees(&bridge, &next));
    assert_eq!(next.await.expect("kept waiting"), Ok(vec!["Scans".into()]));
    assert_eq!(slow.await.unwrap(), Err(Code::Storage));
}

/// A record that was never there, and cannot be written, costs asking Kavita
/// again.
#[tokio::test]
async fn a_record_that_cannot_be_written_does_not_stop_a_reader() {
    let s = Setup::new().await;
    drop(s.making(Persons::new()));
    let gone = Files {
        given: s.dir.path().join("gone/given"),
        ..s.files()
    };
    let bridge = s.started(gone).unwrap();
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap().len(), 1);
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap().len(), 1);
}

/// Every method the contract has is answered, by whoever it is for, and
/// refuses a field it does not know.
#[tokio::test]
async fn every_method_of_the_contract_is_answered() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let answered = bridge.method_names();
    for method in access::LIBRARY {
        assert!(answered.iter().any(|name| name == method.name));
        let caller = match method.kind {
            MethodKind::Owner => owner("ana", "app"),
            MethodKind::Service => service("setup"),
            _ => caller("cy"),
        };
        let more = Value::Map(vec![("unread".into(), true.into())]);
        let e = if library::OPENS.contains(&method.name) {
            let bridge = bridge.clone();
            let opened = bridge.accept_open(caller, method.name.into(), more).await;
            opened.err().unwrap().to_string()
        } else {
            ask::<Value>(&bridge, &caller, method.name, more)
                .await
                .unwrap_err()
        };
        assert!(e.starts_with("bad arguments: "), "{}: {e}", method.name);
        assert!(e.contains("unread"), "{}: {e}", method.name);
    }
    assert_eq!(answered.len(), access::LIBRARY.len());
    let none = ask::<Value>(&bridge, &owner("ana", "app"), "burn", true).await;
    assert_eq!(none.unwrap_err(), "no such method: burn");
}
