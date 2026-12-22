//! The bridge making persons in a real Kavita, not the tests' own, and
//! keeping them in step.
//!
//! Runs only when `KURI_PUB_REAL_KAVITA` names a Kavita made for the test
//! and `KURI_PUB_REAL_KAVITA_ADMIN` a file holding one of its admins' keys;
//! otherwise each test passes without asking anything. Never point it at a
//! Kavita people read from: it makes and deletes users there. It needs two
//! libraries there, named `One` and `Two`. With a series in `One`, it also
//! looks that a reader's own lists outlive a change of what they may read.

use kuri_link::{Caller, NodeKey, Origin, Value};
use kuri_pub::Code;
use kuri_pub::library::{SeriesArgs, WantArgs, WantedArgs};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Given, Persons, Readers};
use kuri_pub_library::kavita::{self, Access, ApiKey, Kavita, Session};
use kuri_pub_library::service::Bridge;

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
fn readers() -> Readers {
    Readers {
        adult_libraries: vec!["One".into(), "Two".into()],
        minor_libraries: vec!["One".into()],
        minor_age_rating: 2,
        minor_include_unknowns: true,
    }
}

fn bridge(r: &Real, dir: &std::path::Path, persons_at: std::path::PathBuf) -> Bridge {
    bridge_with(r, dir, persons_at, readers())
}

fn bridge_with(
    r: &Real,
    dir: &std::path::Path,
    persons_at: std::path::PathBuf,
    readers: Readers,
) -> Bridge {
    bridge_from(r, dir, Persons::new(), persons_at, readers)
}

/// A bridge that knows the persons `kept` already.
fn bridge_from(
    r: &Real,
    dir: &std::path::Path,
    kept: Persons,
    persons_at: std::path::PathBuf,
    readers: Readers,
) -> Bridge {
    let cache = Cache::open(&dir.join("cache"), 1 << 20).unwrap();
    Bridge::new(Kavita::new(&r.at).unwrap(), kept, cache, 64).making_persons(
        ApiKey::new(r.admin.clone()),
        persons_at,
        readers,
    )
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
    an_adult_and_a_minor_are_given_what_the_config_says(&r).await;
    a_reader_follows_the_household_and_the_lists(&r).await;
    a_library_kavita_has_not_is_found_at_the_start(&r).await;
}

async fn an_adult_and_a_minor_are_given_what_the_config_says(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let persons = dir.path().join("persons");
    let adult = fresh("ad");
    let minor = fresh("mi");
    let made = bridge(r, dir.path(), persons);
    let adult_sees = made.libraries(&device(&adult, true)).await.unwrap();
    let minor_sees = made.libraries(&caller(&minor)).await.unwrap();
    assert_eq!(adult_sees.len(), 2, "{adult_sees:?}");
    assert_eq!(minor_sees.len(), 1, "{minor_sees:?}");
    assert_eq!(minor_sees[0].name, "One");
    assert_eq!(
        access(r, &adult).await,
        (vec!["One".to_owned(), "Two".to_owned()], -1, true)
    );
    assert_eq!(access(r, &minor).await, (vec!["One".to_owned()], 2, true));
}

async fn a_reader_follows_the_household_and_the_lists(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let (persons, given) = (dir.path().join("persons"), dir.path().join("given"));
    // Each start reads what the one before it kept.
    let start = |readers: Readers| {
        let kept = if persons.exists() {
            config::read_persons(&persons).unwrap()
        } else {
            Persons::new()
        };
        bridge_from(r, dir.path(), kept, persons.clone(), readers)
            .remembering(given.clone(), config::read_given(&given).unwrap())
    };
    let names = |of: &[&str]| -> Vec<String> { of.iter().map(|n| (*n).to_owned()).collect() };
    let name = fresh("eli");
    let (adult, minor) = (device(&name, true), caller(&name));

    let b = start(readers());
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
    let b = start(readers());
    assert_eq!(b.libraries(&minor).await.unwrap().len(), 2);
    assert_eq!(access(r, &name).await, (names(&["One", "Two"]), 5, false));
    // ...until the lists say something else than they did.
    let mut narrower = readers();
    narrower.minor_libraries = names(&["Two"]);
    narrower.minor_age_rating = 3;
    let b = start(narrower);
    let sees = b.libraries(&minor).await.unwrap();
    assert_eq!((sees.len(), sees[0].name.as_str()), (1, "Two"));
    assert_eq!(access(r, &name).await, (names(&["Two"]), 3, true));
}

async fn a_library_kavita_has_not_is_found_at_the_start(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = readers();
    wrong.minor_libraries.push("Nowhere".into());
    let b = bridge_with(r, dir.path(), dir.path().join("persons"), wrong);
    assert_eq!(b.check_readers().await.unwrap(), Err("Nowhere".to_owned()));
    let b = bridge(r, dir.path(), dir.path().join("persons"));
    assert_eq!(b.check_readers().await.unwrap(), Ok(()));
}

async fn a_new_person_is_made_kept_and_served(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let persons = dir.path().join("persons");
    let given = dir.path().join("given");
    let name = fresh("cy");
    let made = bridge(r, dir.path(), persons.clone()).remembering(given.clone(), Given::new());
    let seen = made.libraries(&caller(&name)).await.unwrap();
    assert_eq!(seen.len(), 1, "a minor, made with the minors' one library");
    let kept = config::read_persons(&persons).unwrap();
    assert_eq!(kept.len(), 1);
    assert!(
        users(r)
            .await
            .contains(&(name.clone(), kavita::marker(&name))),
        "a user named {name}, marked as the bridge's"
    );
    // A bridge started from the files serves the person with their own key,
    // and needs no admin's to know their user is a minor's.
    let cache = Cache::open(&dir.path().join("cache2"), 1 << 20).unwrap();
    let again = Bridge::new(Kavita::new(&r.at).unwrap(), kept, cache, 64)
        .remembering(given.clone(), config::read_given(&given).unwrap());
    assert_eq!(
        again.libraries(&caller(&name)).await.unwrap().len(),
        seen.len()
    );
}

async fn a_name_kavita_has_is_refused(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let persons = dir.path().join("persons");
    let taken = users(r).await[0].0.clone();
    let before = users(r).await;
    let fault = bridge(r, dir.path(), persons.clone())
        .libraries(&caller(&taken))
        .await
        .unwrap_err();
    assert_eq!(fault.code, Code::NoPerson, "{fault:?}");
    assert!(!persons.exists(), "nothing written");
    assert_eq!(users(r).await, before, "nothing made or taken away");
}

async fn a_key_that_cannot_be_kept_takes_the_user_away(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let name = fresh("dee");
    let fault = bridge(r, dir.path(), dir.path().join("gone/persons"))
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
