//! The bridge making persons in a real Kavita, not the tests' own.
//!
//! Runs only when `KURI_PUB_REAL_KAVITA` names a Kavita made for the test
//! and `KURI_PUB_REAL_KAVITA_ADMIN` a file holding one of its admins' keys;
//! otherwise each test passes without asking anything. Never point it at a
//! Kavita people read from: it makes and deletes users there.

use kuri_link::{Caller, NodeKey, Origin, Value};
use kuri_pub::Code;
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Persons};
use kuri_pub_library::kavita::{self, ApiKey, Kavita, Session};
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

fn caller(person: &str) -> Caller {
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: Value::Map(vec![(
            Value::Text("person".into()),
            Value::Text(person.into()),
        )]),
    }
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

fn bridge(r: &Real, dir: &std::path::Path, persons_at: std::path::PathBuf) -> Bridge {
    let cache = Cache::open(&dir.join("cache"), 1 << 20).unwrap();
    Bridge::new(Kavita::new(&r.at).unwrap(), Persons::new(), cache, 64)
        .making_persons(ApiKey::new(r.admin.clone()), persons_at)
}

/// One test, its parts in turn: users made by one part would show in another's
/// view of Kavita if they ran at once.
#[tokio::test]
async fn a_real_kavita() {
    let Some(r) = real() else { return };
    a_new_person_is_made_kept_and_served(&r).await;
    a_key_that_cannot_be_kept_takes_the_user_away(&r).await;
    a_name_kavita_has_is_refused(&r).await;
}

async fn a_new_person_is_made_kept_and_served(r: &Real) {
    let dir = tempfile::tempdir().unwrap();
    let persons = dir.path().join("persons");
    let name = fresh("cy");
    let made = bridge(r, dir.path(), persons.clone());
    let seen = made.libraries(&caller(&name)).await.unwrap();
    assert!(!seen.is_empty(), "the new user reads the admin's libraries");
    let kept = config::read_persons(&persons).unwrap();
    assert_eq!(kept.len(), 1);
    assert!(
        users(r)
            .await
            .contains(&(name.clone(), kavita::marker(&name))),
        "a user named {name}, marked as the bridge's"
    );
    // A bridge started from the file serves the person with their own key.
    let cache = Cache::open(&dir.path().join("cache2"), 1 << 20).unwrap();
    let again = Bridge::new(Kavita::new(&r.at).unwrap(), kept, cache, 64);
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
