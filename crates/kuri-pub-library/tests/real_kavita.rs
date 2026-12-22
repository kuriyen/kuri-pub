//! The bridge making persons in a real Kavita, not the tests' own, and
//! keeping them in step; and what is asked of it for the home.
//!
//! Runs only when `KURI_PUB_REAL_KAVITA` names a Kavita made for the test
//! and `KURI_PUB_REAL_KAVITA_ADMIN` a file holding one of its admins' keys;
//! otherwise each test passes without asking anything. Never point it at a
//! Kavita people read from: it makes and deletes users there. It needs two
//! libraries there, named `One` and `Two`. With a series in `One`, it also looks that a reader's own lists
//! outlive a change of what they may read, and rates it.
//!
//! `KURI_PUB_REAL_KAVITA_FRESH` names another, that has just been put up and
//! has no admin: the bridge makes itself one there, so it is good for one run.

use std::path::Path;

use kuri_link::{Caller, NodeKey, Origin, Value};
use kuri_pub::Code;
use kuri_pub::library::{
    Needed, Paging, RateArgs, Readers, SeriesArgs, SetReaders, SetRulesArgs, WantArgs, WantedArgs,
};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config;
use kuri_pub_library::kavita::{self, Access, ApiKey, Kavita, Session};
use kuri_pub_library::rules::Rules;
use kuri_pub_library::service::Bridge;
use kuri_pub_library::state::{self, Files};

struct Real {
    at: String,
    admin: String,
}

fn real() -> Option<Real> {
    let at = std::env::var("KURI_PUB_REAL_KAVITA").ok()?;
    let file = std::env::var("KURI_PUB_REAL_KAVITA_ADMIN").ok()?;
    let admin = std::fs::read_to_string(file).ok()?.trim().to_owned();
    Some(Real { at, admin })
}

/// `person`'s device, of the household, an adult's or a minor's.
fn device(person: &str, adult: bool) -> Caller {
    let text = |s: &str| Value::Text(s.into());
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: Value::Map(vec![
            (text("person"), text(person)),
            (text("household"), Value::Bool(true)),
            (text("minor"), Value::Bool(!adult)),
        ]),
    }
}

/// A minor's device.
fn caller(person: &str) -> Caller {
    device(person, false)
}

/// A name no earlier run used.
fn fresh(stem: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!("{stem}{nanos:x}")
}

/// Kavita's users and invitations, as `(username, email)`.
async fn users(r: &Real) -> Vec<(String, String)> {
    let kavita = Kavita::new(&r.at).unwrap();
    let admin = Session::new(ApiKey::new(r.admin.clone()));
    let mut all = Vec::new();
    for pending in ["true", "false"] {
        let list: Vec<serde_json::Value> = kavita
            .get(&admin, "Users", &[("includePending", pending.to_owned())])
            .await
            .unwrap();
        for u in list {
            let pair = (
                u["username"].as_str().unwrap_or_default().to_owned(),
                u["email"].as_str().unwrap_or_default().to_owned(),
            );
            if !all.contains(&pair) {
                all.push(pair);
            }
        }
    }
    all
}

/// Adults read `One` and `Two`; anyone else `One` only, at most Early
/// Childhood, unrated series shown.
fn rules() -> Rules {
    let readers = [("One", Readers::Everyone), ("Two", Readers::Adults)];
    Rules {
        libraries: readers.map(|(name, who)| (name.to_owned(), who)).into(),
        minor_age_rating: 2,
        minor_unrated: true,
    }
}

/// The bridge's files in `dir`, with Kavita's admin and [`rules`] in them.
fn files(r: &Real, dir: &Path) -> Files {
    let state = dir.join("state");
    state::open(&state).unwrap();
    let files = Files::of(&state);
    config::write_admin(&files.admin, &ApiKey::new(r.admin.clone())).unwrap();
    state::write(&files.rules, &rules()).unwrap();
    files
}

/// A bridge started from what is in `files`.
fn start(at: &str, dir: &Path, files: &Files) -> Bridge {
    let cache = Cache::open(&dir.join("cache"), 1 << 20).unwrap();
    Bridge::open(Kavita::new(at).unwrap(), files.clone(), cache, 64).unwrap()
}

/// The user `name`, as Kavita tells an admin of them.
async fn user(r: &Real, name: &str) -> serde_json::Value {
    let kavita = Kavita::new(&r.at).unwrap();
    let admin = Session::new(ApiKey::new(r.admin.clone()));
    let list: Vec<serde_json::Value> = kavita
        .get(&admin, "Users", &[("includePending", "false".to_owned())])
        .await
        .unwrap();
    list.into_iter()
        .find(|u| u["username"] == name)
        .expect("the user is there")
}

/// A user's libraries, by name, and their age limit, as Kavita keeps them.
async fn access(r: &Real, name: &str) -> (Vec<String>, i64, bool) {
    let u = user(r, name).await;
    let mut libraries: Vec<String> = u["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_owned())
        .collect();
    libraries.sort();
    let age = &u["ageRestriction"];
    (
        libraries,
        age["ageRating"].as_i64().unwrap(),
        age["includeUnknowns"].as_bool().unwrap(),
    )
}

/// One test, its parts in turn: users made by one part would show in another's
/// view of Kavita if they ran at once.
#[tokio::test]
async fn a_real_kavita() {
    let Some(r) = real() else { return };
    a_new_person_is_made_kept_and_served(&r).await;
    a_key_that_cannot_be_kept_takes_the_user_away(&r).await;
    a_name_kavita_has_is_refused(&r).await;
    an_adult_and_a_minor_are_given_what_the_rules_say(&r).await;
    a_reader_follows_the_household_and_the_rules(&r).await;
    a_series_is_rated_for_good(&r).await;
}

async fn an_adult_and_a_minor_are_given_what_the_rules_say(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let adult = fresh("ad");
    let minor = fresh("mi");
    let b = start(&r.at, dir.path(), &files(r, dir.path()));
    let adult_sees = b.libraries(&device(&adult, true)).await.unwrap();
    let minor_sees = b.libraries(&caller(&minor)).await.unwrap();
    assert_eq!(adult_sees.len(), 2, "{adult_sees:?}");
    assert_eq!(minor_sees.len(), 1, "{minor_sees:?}");
    assert_eq!(minor_sees[0].name, "One");
    assert_eq!(
        access(r, &adult).await,
        (vec!["One".to_owned(), "Two".to_owned()], -1, true)
    );
    assert_eq!(access(r, &minor).await, (vec!["One".to_owned()], 2, true));
}

/// Changes who reads `name`.
async fn read_by(b: &Bridge, name: &str, readers: Readers) {
    let name = name.to_owned();
    let args = SetRulesArgs {
        libraries: vec![SetReaders { name, readers }],
        ..SetRulesArgs::default()
    };
    b.set_rules(args).await.unwrap();
}

async fn a_reader_follows_the_household_and_the_rules(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let files = files(r, dir.path());
    let names = |of: &[&str]| -> Vec<String> { of.iter().map(|n| (*n).to_owned()).collect() };
    let name = fresh("eli");
    let (adult, minor) = (device(&name, true), caller(&name));

    let b = start(&r.at, dir.path(), &files);
    let seen = b.libraries(&adult).await.unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    let one = seen.iter().find(|l| l.name == "One").unwrap().id;
    let args = SeriesArgs {
        library: Some(one),
        collection: None,
        page: None,
        per_page: None,
    };
    let series = b.series(&adult, args).await.unwrap().items;
    let series = series.first().map(|s| s.id);
    if let Some(series) = series {
        let want = WantArgs { series, want: true };
        b.want(&adult, want).await.unwrap();
    }
    let before = user(r, &name).await;

    // Under age from their next request on, and grown again from another.
    let sees = b.libraries(&minor).await.unwrap();
    assert_eq!((sees.len(), sees[0].id), (1, one));
    assert_eq!(access(r, &name).await, (names(&["One"]), 2, true));
    assert_eq!(b.libraries(&adult).await.unwrap().len(), 2);
    assert_eq!(access(r, &name).await, (names(&["One", "Two"]), -1, true));
    // The user is the same one: who they are, their roles, their own lists.
    let after = user(r, &name).await;
    for same in ["id", "username", "email", "roles", "identityProvider"] {
        assert!(!before[same].is_null(), "{same}: {before}");
        assert_eq!(before[same], after[same], "{same}");
    }
    if let Some(series) = series {
        assert!(b.wanted(&adult, WantedArgs { series }).await.unwrap());
    }

    // What an admin gives by hand stands, also over a restart...
    b.libraries(&minor).await.unwrap();
    let admin = Session::new(ApiKey::new(r.admin.clone()));
    let by_hand = Access {
        libraries: names(&["One", "Two"]),
        age_rating: Some(5),
        include_unknowns: false,
    };
    let kavita = Kavita::new(&r.at).unwrap();
    assert!(kavita.give(&admin, &name, &by_hand).await.unwrap());
    let b = start(&r.at, dir.path(), &files);
    assert_eq!(b.libraries(&minor).await.unwrap().len(), 2);
    assert_eq!(access(r, &name).await, (names(&["One", "Two"]), 5, false));
    // ...until the rules say something else than they did.
    read_by(&b, "One", Readers::Adults).await;
    read_by(&b, "Two", Readers::Everyone).await;
    let sees = b.libraries(&minor).await.unwrap();
    assert_eq!((sees.len(), sees[0].name.as_str()), (1, "Two"));
    assert_eq!(access(r, &name).await, (names(&["Two"]), 2, true));
    // Down to nothing at all.
    read_by(&b, "Two", Readers::Nobody).await;
    assert!(b.libraries(&minor).await.unwrap().is_empty());
    assert_eq!(access(r, &name).await, (Vec::new(), 2, true));
    // And one is made with nothing.
    let none = fresh("no");
    assert!(b.libraries(&caller(&none)).await.unwrap().is_empty());
}

async fn a_new_person_is_made_kept_and_served(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let files = files(r, dir.path());
    let name = fresh("cy");
    let b = start(&r.at, dir.path(), &files);
    let seen = b.libraries(&caller(&name)).await.unwrap();
    assert_eq!(seen.len(), 1, "a minor, made with the minors' one library");
    assert_eq!(config::read_persons(&files.persons).unwrap().len(), 1);
    assert!(
        users(r)
            .await
            .contains(&(name.clone(), kavita::marker(&name))),
        "a user named {name}, marked as the bridge's"
    );
    // A bridge started from the files serves the person with their own key,
    // and needs no admin's to know their user is a minor's.
    std::fs::remove_file(&files.admin).unwrap();
    let again = start(&r.at, dir.path(), &files);
    assert_eq!(
        again.libraries(&caller(&name)).await.unwrap().len(),
        seen.len()
    );
}

async fn a_name_kavita_has_is_refused(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let files = files(r, dir.path());
    let before = users(r).await;
    // Someone's whose name could be a person's.
    let taken = (before.iter())
        .find(|(name, _)| kuri_link::Person::new(name.as_str()).is_ok())
        .unwrap();
    let fault = start(&r.at, dir.path(), &files)
        .libraries(&caller(&taken.0))
        .await
        .unwrap_err();
    assert_eq!(fault.code, Code::NoPerson, "{fault:?}");
    assert!(!files.persons.exists(), "nothing written");
    assert_eq!(users(r).await, before, "nothing made or taken away");
}

async fn a_key_that_cannot_be_kept_takes_the_user_away(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let name = fresh("dee");
    let files = Files {
        persons: dir.path().join("gone/persons"),
        ..files(r, dir.path())
    };
    let fault = start(&r.at, dir.path(), &files)
        .libraries(&caller(&name))
        .await
        .unwrap_err();
    assert_eq!(fault.code, Code::Storage, "{fault:?}");
    assert!(
        !users(r)
            .await
            .iter()
            .any(|(u, e)| *u == name || *e == kavita::marker(&name)),
        "{name} confirmed, then deleted"
    );
}

async fn a_series_is_rated_for_good(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let b = start(&r.at, dir.path(), &files(r, dir.path()));
    let (name, all) = (fresh("gil"), Paging::default());
    let unrated = async || b.unrated(Paging::default()).await.unwrap().items;
    let rules = b.rules().await.unwrap();
    assert_eq!(rules.ratings.first().map(|r| r.rating), Some(2));
    let highest = rules.ratings.last().unwrap().rating;
    let one = rules.libraries.iter().find(|l| l.name == "One");
    let one = one.unwrap().id.unwrap();
    let Some(series) = b
        .series(&device(&name, true), in_library(one))
        .await
        .unwrap()
        .items
        .pop()
    else {
        assert_eq!(b.unrated(all).await.unwrap().items, []);
        return;
    };
    let sees = async || {
        let page = b.series(&caller(&name), in_library(one)).await.unwrap();
        page.items.iter().any(|s| s.id == series.id)
    };
    let rate = async |rating| {
        let series = series.id;
        b.rate(RateArgs { series, rating }).await
    };
    rate(highest).await.unwrap();
    assert!(!unrated().await.iter().any(|s| s.id == series.id));
    assert!(!sees().await, "rated for grown-ups");
    rate(2).await.unwrap();
    assert!(sees().await, "rated for children");
    let gone = RateArgs {
        series: i64::from(i32::MAX),
        rating: 2,
    };
    assert_eq!(b.rate(gone).await.unwrap_err().code, Code::NotFound);
}

fn in_library(id: i64) -> SeriesArgs {
    SeriesArgs {
        library: Some(id),
        collection: None,
        page: None,
        per_page: None,
    }
}

/// The bridge makes itself an admin, and goes on with the same one wherever
/// it stopped.
#[tokio::test]
async fn a_real_kavita_that_has_no_admin() {
    let Ok(at) = std::env::var("KURI_PUB_REAL_KAVITA_FRESH") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    state::open(&state).unwrap();
    let files = Files::of(&state);
    let key = || config::read_admin(&files.admin).unwrap().unwrap();
    for stopped in [false, true] {
        let before = stopped.then(key);
        if stopped {
            std::fs::remove_file(&files.admin).unwrap();
        }
        let checked = start(&at, dir.path(), &files).check().await.unwrap();
        assert_eq!(checked.server.as_deref(), Some(kavita::TESTED_VERSION));
        assert_eq!(checked.needs.unwrap().what, Needed::Library);
        assert!(before.is_none_or(|before| before == key()), "the same key");
    }
    // Another bridge does not know them.
    let other = dir.path().join("other");
    state::open(&other).unwrap();
    let other = start(&at, dir.path(), &Files::of(&other));
    let checked = other.check().await.unwrap();
    assert_eq!(checked.needs.unwrap().what, Needed::Admin);
}
