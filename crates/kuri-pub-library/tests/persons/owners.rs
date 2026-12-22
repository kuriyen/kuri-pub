//! What the home's owners say of who reads what, and that whoever reads
//! already has it with their next request.

use std::sync::Arc;

use kuri_link::{Caller, Value};
use kuri_pub::library::{
    self, LibraryRule, Paging, RateArgs, Readers, Rules, SeriesPage, SetReaders, SetRulesArgs,
};
use kuri_pub_library::config::Persons;
use kuri_pub_library::rules;
use kuri_pub_library::service::Bridge;

use crate::kavita::{
    Series, Setup, ask, caller, claiming, device, libraries, owner, rules, sees, service,
};

/// What an owner asks for, from the native app.
async fn shown(bridge: &Arc<Bridge>) -> Rules {
    let rules = ask(bridge, &owner("ana", "app"), library::RULES, ()).await;
    rules.unwrap()
}

async fn set(bridge: &Arc<Bridge>, args: SetRulesArgs) -> Result<Rules, String> {
    ask(bridge, &owner("ana", "app"), library::SET_RULES, args).await
}

fn read_by(name: &str, readers: Readers) -> SetRulesArgs {
    SetRulesArgs {
        libraries: vec![SetReaders {
            name: name.into(),
            readers,
        }],
        ..SetRulesArgs::default()
    }
}

fn rule(id: Option<i64>, name: &str, readers: Readers) -> LibraryRule {
    LibraryRule {
        id,
        name: name.into(),
        readers,
    }
}

#[tokio::test]
async fn an_owner_sees_every_library_and_who_reads_it() {
    let s = Setup::new().await;
    s.admin(crate::kavita::ADMIN_KEY);
    let bridge = Arc::new(s.start());
    // Before anyone said anything: no one reads, and the least is a minor's.
    let first = shown(&bridge).await;
    assert_eq!(
        first.libraries,
        [
            rule(Some(2), "Comics", Readers::Nobody),
            rule(Some(1), "Scans", Readers::Nobody),
        ]
    );
    assert_eq!((first.minor_age_rating, first.minor_unrated), (2, false));
    // The ratings a series can be given, from the lowest: not the two that
    // say no one has rated it.
    let ratings: Vec<_> = (first.ratings.iter())
        .map(|r| (r.rating, r.title.as_str()))
        .collect();
    assert_eq!(ratings, [(2, "Early Childhood"), (8, "Teen"), (14, "X18+")]);

    // Only what is said changes.
    let said = set(&bridge, read_by("Scans", Readers::Everyone)).await;
    let mut expected = first;
    expected.libraries[1].readers = Readers::Everyone;
    assert_eq!(said.unwrap(), expected);
    let ages = SetRulesArgs {
        minor_age_rating: Some(8),
        minor_unrated: Some(true),
        ..SetRulesArgs::default()
    };
    (expected.minor_age_rating, expected.minor_unrated) = (8, true);
    assert_eq!(set(&bridge, ages).await.unwrap(), expected);
    assert_eq!(
        set(&bridge, SetRulesArgs::default()).await.unwrap(),
        expected
    );
    // It is kept.
    assert_eq!(shown(&Arc::new(s.start())).await, expected);

    // A library that is gone is shown while someone is to read it.
    s.fake.lock().unwrap().gone = vec![1];
    let gone = shown(&bridge).await.libraries;
    assert_eq!(gone[1], rule(None, "Scans", Readers::Everyone));
    assert_eq!(bridge.missing().await.unwrap(), ["Scans"]);
    let none = set(&bridge, read_by("Scans", Readers::Nobody)).await;
    assert_eq!(none.unwrap().libraries.len(), 1);
    assert!(bridge.missing().await.unwrap().is_empty());
}

#[tokio::test]
async fn rules_that_cannot_be_meant_change_nothing() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let before = shown(&bridge).await;
    let twice = SetRulesArgs {
        libraries: [Readers::Nobody, Readers::Adults]
            .map(|readers| SetReaders {
                name: "Scans".into(),
                readers,
            })
            .into(),
        ..SetRulesArgs::default()
    };
    // Each beside something that could be done.
    let rated = |rating| SetRulesArgs {
        minor_age_rating: Some(rating),
        ..read_by("Scans", Readers::Nobody)
    };
    let mut nowhere = read_by("Scans", Readers::Nobody);
    nowhere
        .libraries
        .extend(read_by("Attic", Readers::Adults).libraries);
    for (args, code) in [
        (twice, "bad_name"),
        (nowhere, "not_found"),
        // No rating, the two that say there is none, and one nobody knows.
        (rated(-1), "bad_range"),
        (rated(0), "bad_range"),
        (rated(1), "bad_range"),
        (rated(3), "bad_range"),
        (rated(15), "bad_range"),
    ] {
        assert_eq!(set(&bridge, args).await.unwrap_err(), code);
    }
    assert_eq!(shown(&bridge).await, before);
    // Nor do any that cannot be written down.
    let dir = s.state();
    std::fs::rename(&dir, s.dir.path().join("moved")).unwrap();
    let e = set(&bridge, read_by("Scans", Readers::Nobody)).await;
    assert_eq!(e.unwrap_err(), "storage");
    assert_eq!(shown(&bridge).await, before);
}

/// A change that is in force is not answered as one that failed: Kavita may
/// break as soon as it has said what there is.
#[tokio::test]
async fn a_change_that_was_made_is_answered_as_made() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let mut expected = shown(&bridge).await;
    s.fake.lock().unwrap().breaks_after = Some("/api/Metadata/age-ratings");
    let said = set(&bridge, read_by("Scans", Readers::Adults)).await;
    expected.libraries[1].readers = Readers::Adults;
    assert_eq!(said.unwrap(), expected);
}

/// Only an owner, and only from where an owner decides.
#[tokio::test]
async fn no_one_but_an_owner_is_answered() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let claims = |owner: Value, household: bool| {
        claiming(&[
            ("person", Value::Text("ana".into())),
            ("role", Value::Text("app".into())),
            ("household", Value::Bool(household)),
            ("owner", owner),
        ])
    };
    let others: [(&str, Caller); 7] = [
        ("an adult", device("cy", true, false)),
        ("an owner's everyday page", owner("ana", "web")),
        ("an owner who left", claims(Value::Bool(true), false)),
        ("a word for yes", claims(Value::Text("true".into()), true)),
        ("setup, as itself", service("setup")),
        ("another service", service("tools")),
        ("no one", claiming(&[])),
    ];
    let args = SetRulesArgs::default();
    let rate = RateArgs {
        series: 1,
        rating: 8,
    };
    s.seen();
    for (who, caller) in &others {
        for (method, args) in [
            (library::RULES, kuri_link::to_value(&()).unwrap()),
            (library::SET_RULES, kuri_link::to_value(&args).unwrap()),
            (library::UNRATED, kuri_link::to_value(&()).unwrap()),
            (library::RATE, kuri_link::to_value(&rate).unwrap()),
        ] {
            let e = ask::<Value>(&bridge, caller, method, args).await;
            assert_eq!(e.unwrap_err(), "read_only", "{who}: {method}");
        }
    }
    assert!(s.seen().is_empty(), "Kavita was asked");
    // The setup page is the owner's place too.
    let page = owner("ana", "setup");
    let rules: Result<Rules, _> = ask(&bridge, &page, library::RULES, ()).await;
    assert!(rules.is_ok());
}

/// Who reads already has a new rule with their next request.
#[tokio::test]
async fn a_rule_reaches_those_who_read_already() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let (cy, di) = (caller("cy"), caller("di"));
    assert_eq!(sees(&bridge, &cy).await.unwrap(), ["Scans", "Comics"]);
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Scans"]);

    set(&bridge, read_by("Scans", Readers::Adults))
        .await
        .unwrap();
    // It is not in force for one who has not asked, but at the next request
    // it is, before that is answered.
    assert!(sees(&bridge, &di).await.unwrap().is_empty());
    assert_eq!(s.user("di").libraries, [0; 0]);
    assert_eq!(sees(&bridge, &cy).await.unwrap(), ["Scans", "Comics"]);
    assert_eq!(s.updates().len(), 1, "cy is given the same: not changed");

    let looser = SetRulesArgs {
        minor_age_rating: Some(8),
        minor_unrated: Some(false),
        ..read_by("Comics", Readers::Everyone)
    };
    set(&bridge, looser).await.unwrap();
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Comics"]);
    assert_eq!(s.user("di").age, (8, false));
    // After a restart too, with the rules and what each was given as kept.
    let bridge = Arc::new(s.start());
    s.seen();
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Comics"]);
    let seen = s.seen();
    assert!(!seen.iter().any(|r| r.starts_with("admin")), "{seen:?}");
}

/// A request that was asked under the old rules and not answered yet is
/// answered by the new ones.
#[tokio::test]
async fn no_answer_is_given_by_rules_that_have_changed() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let di = caller("di");
    assert_eq!(sees(&bridge, &di).await.unwrap(), ["Scans"]);
    // Kavita has answered with what a minor could read, and di has not heard
    // of it.
    let hold = s.hold("/api/Library/libraries");
    let asking = {
        let (bridge, di) = (bridge.clone(), di.clone());
        tokio::spawn(async move { libraries(&bridge, &di).await })
    };
    hold.reached().await;
    set(&bridge, read_by("Scans", Readers::Adults))
        .await
        .unwrap();
    hold.go_on.notify_one();
    assert_eq!(asking.await.unwrap(), Ok(Vec::new()));
}

/// The same for what the household says: an adult found to be under age while
/// a request of theirs is out is not answered it as an adult.
#[tokio::test]
async fn no_answer_is_given_by_an_age_that_has_changed() {
    let s = Setup::new().await;
    let bridge = Arc::new(s.making(Persons::new()));
    let (grown, young) = (device("cy", true, false), device("cy", true, true));
    assert_eq!(sees(&bridge, &grown).await.unwrap().len(), 2);
    for (before, after, reads) in [(&grown, &young, 1), (&young, &grown, 2)] {
        let hold = s.hold("/api/Library/libraries");
        let asking = {
            let (bridge, caller) = (bridge.clone(), before.clone());
            tokio::spawn(async move { libraries(&bridge, &caller).await })
        };
        hold.reached().await;
        assert_eq!(sees(&bridge, after).await.unwrap().len(), reads);
        hold.go_on.notify_one();
        assert_eq!(asking.await.unwrap().unwrap().len(), reads);
        // Changed once, not back and forth.
        assert_eq!(s.updates().len(), 1);
        s.fake.lock().unwrap().updates.clear();
    }
}

#[tokio::test]
async fn series_no_one_has_rated_are_listed_and_rated() {
    let s = Setup::new().await;
    for (id, name, rating) in [
        (1, "A Tale", 0),
        (2, "Rated", 8),
        // What a file may say of itself, and Kavita shows to every minor.
        (3, "Pending", 1),
        (4, "Another", 0),
    ] {
        s.fake.lock().unwrap().series.push(Series {
            id,
            name: name.into(),
            library: 1,
            rating,
            locked: false,
        });
    }
    let bridge = Arc::new(s.making(Persons::new()));
    let ana = owner("ana", "app");
    let page = async |page, per_page| -> (Vec<i64>, bool) {
        let paging = Paging { page, per_page };
        let page = ask(&bridge, &ana, library::UNRATED, paging).await;
        let page: SeriesPage = page.unwrap();
        (page.items.iter().map(|s| s.id).collect(), page.more)
    };
    let rate = async |series, rating| -> Result<(), String> {
        let args = RateArgs { series, rating };
        ask(&bridge, &ana, library::RATE, args).await
    };
    assert_eq!(page(None, None).await, (vec![1, 3, 4], false));
    assert_eq!(page(Some(1), Some(2)).await, (vec![1, 3], true));
    assert_eq!(page(Some(2), Some(2)).await, (vec![4], false));

    rate(3, 8).await.unwrap();
    assert_eq!(page(None, None).await, (vec![1, 4], false));
    let rated = s.fake.lock().unwrap().series[2].clone();
    assert_eq!((rated.rating, rated.locked), (8, true), "for good");
    // One a file rated is given another, or the same for good.
    rate(2, 8).await.unwrap();
    assert!(s.fake.lock().unwrap().series[1].locked);

    for (series, rating, code) in [
        (9, 8, "not_found"),
        // No rating to give.
        (1, 0, "bad_range"),
        (1, 1, "bad_range"),
        (1, -1, "bad_range"),
        (1, 7, "bad_range"),
    ] {
        assert_eq!(rate(series, rating).await.unwrap_err(), code);
    }
    // Kavita takes it, and does not keep it.
    s.fake.lock().unwrap().drop_rating = true;
    assert_eq!(rate(1, 8).await.unwrap_err(), "storage");
    assert_eq!(page(None, None).await, (vec![1, 4], false));
}

/// A home that runs today says who reads what in its config, and goes on
/// running: what is there is read once.
#[tokio::test]
async fn the_lists_of_a_config_from_before_are_an_owners_first_rules() {
    let s = Setup::new().await;
    s.admin(crate::kavita::ADMIN_KEY);
    let names = |of: &[&str]| of.iter().map(|n| (*n).to_owned()).collect();
    let lists = kuri_pub_library::config::Readers {
        adult_libraries: names(&["Scans", "Comics"]),
        minor_libraries: names(&["Scans"]),
        minor_age_rating: 2,
        minor_include_unknowns: true,
        adults: true,
    };
    assert!(rules::move_in(&s.files().rules, &lists).unwrap());
    let bridge = Arc::new(s.start());
    assert_eq!(sees(&bridge, &caller("cy")).await.unwrap().len(), 2);
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap(), ["Scans"]);
    assert_eq!(s.user("di").age, (2, true));
    let moved = shown(&bridge).await;
    assert_eq!(moved.libraries.len(), rules().libraries.len());
    // What an owner says since is not undone by the next start.
    set(&bridge, read_by("Scans", Readers::Adults))
        .await
        .unwrap();
    assert!(!rules::move_in(&s.files().rules, &lists).unwrap());
    let bridge = Arc::new(s.start());
    assert!(sees(&bridge, &caller("di")).await.unwrap().is_empty());
}
