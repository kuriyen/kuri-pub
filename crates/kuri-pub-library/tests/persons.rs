//! A person the bridge has no key for, made a Kavita user by the bridge
//! with an admin's key, against a Kavita of the test's own that makes
//! users the way Kavita 0.9.1.4 does: by invitation, confirmed with the
//! token in the invitation's link, then given a key.
//!
//! The test's Kavita has an admin and one user, `kim`, made by hand. Its
//! users are kept by their name, as Kavita's are: an invited user is named
//! by their email until they are confirmed under a name of their own.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kuri_link::{Caller, NodeKey, Origin, Value};
use kuri_pub::Code;
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Persons, Readers};
use kuri_pub_library::kavita::{ApiKey, Kavita};
use kuri_pub_library::service::Bridge;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const ADMIN_KEY: &str = "ADMIN-SECRET-KEY";
/// Kavita's confirmation tokens hold `+`, `/` and `=`, which its link
/// encodes.
const CONFIRM: &str = "CONF+/=TOKEN";

#[derive(Default)]
struct User {
    email: String,
    confirmed: bool,
    key: Option<String>,
}

#[derive(Default)]
struct Fake {
    users: BTreeMap<String, User>,
    /// Every request: `who method path`.
    seen: Vec<String>,
    /// The body of each invitation.
    invites: Vec<serde_json::Value>,
    /// Whether it refuses to make a key.
    no_key: bool,
    /// Whether it answers the admin's list of users with an error.
    no_list: bool,
    /// Keys made so far, to make each one new.
    made: u32,
    /// Whether it answers an invitation with a body cut short.
    cut_invite: bool,
    /// A key it makes in place of a good one.
    bad_key: Option<String>,
    /// Whether it refuses every invitation.
    refuse_invite: bool,
    /// Whether it saves an invitation and then answers 504, as a proxy in
    /// front of it might.
    lose_invite: bool,
    /// An email an admin changed between two lists: the second list, of
    /// the confirmed only, already shows it.
    moved_email: Option<(String, String)>,
    /// A name an admin changed to upper case between two lists: the
    /// second list, of the confirmed only, already shows it.
    renamed_case: Option<String>,
}

impl Fake {
    fn named(&self, email: &str) -> Option<String> {
        self.users
            .iter()
            .find(|(_, u)| u.email == email)
            .map(|(n, _)| n.clone())
    }
}

type Shared = Arc<Mutex<Fake>>;

async fn kavita(fake: Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let fake = fake.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut read = BufReader::new(read);
                let mut line = String::new();
                if read.read_line(&mut line).await.is_err() {
                    return;
                }
                let mut headers = BTreeMap::new();
                loop {
                    let mut h = String::new();
                    if read.read_line(&mut h).await.unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(": ") {
                        headers.insert(k.to_ascii_lowercase(), v.to_owned());
                    }
                }
                let length: usize = headers
                    .get("content-length")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = read.read_exact(&mut body).await;
                let mut words = line.split_whitespace();
                let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                // Two first requests at once must still meet one at a time
                // at the invitation: give them the time to collide.
                if target.starts_with("/api/Account/invite") {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                let (status, bytes) =
                    answer(&fake, method, target, headers.get("authorization"), &body);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = write.write_all(head.as_bytes()).await;
                let _ = write.write_all(&bytes).await;
                let _ = write.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

fn query(target: &str) -> BTreeMap<String, String> {
    target
        .split_once('?')
        .map(|(_, q)| q)
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_owned(), unescape(v)))
        .collect()
}

/// A query value as the server reads it: `%XX` decoded.
fn unescape(v: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = v.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex: String = bytes.by_ref().take(2).map(char::from).collect();
            out.push(u8::from_str_radix(&hex, 16).unwrap_or(b'?'));
        } else {
            out.push(b);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn answer(
    fake: &Shared,
    method: &str,
    target: &str,
    auth: Option<&String>,
    body: &[u8],
) -> (&'static str, Vec<u8>) {
    let path = target.split('?').next().unwrap_or("");
    let q = query(target);
    let mut fake = fake.lock().unwrap();
    let by_key = |fake: &Fake, key: &str| -> Option<String> {
        if key == ADMIN_KEY {
            return Some("admin".into());
        }
        fake.users
            .iter()
            .find(|(_, u)| u.key.as_deref() == Some(key))
            .map(|(name, _)| name.clone())
    };
    let who = match auth.map(|a| a.trim_start_matches("Bearer ")) {
        Some(t) => t.strip_prefix("token-").unwrap_or("-").to_owned(),
        None => q
            .get("apiKey")
            .and_then(|k| by_key(&fake, k))
            .unwrap_or_else(|| "-".into()),
    };
    fake.seen.push(format!("{who} {method} {path}"));
    let ok = |v: serde_json::Value| ("200 OK", v.to_string().into_bytes());
    let bad = ("400 Bad Request", b"\"no\"".to_vec());
    let json: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    match (method, path) {
        ("POST", "/api/Plugin/authenticate") => {
            match q.get("apiKey").and_then(|k| by_key(&fake, k)) {
                Some(name) => ok(serde_json::json!({ "token": format!("token-{name}") })),
                None => ("401 Unauthorized", b"\"no\"".to_vec()),
            }
        }
        ("POST", "/api/Account/confirm-email") => {
            let email = json["email"].as_str().unwrap_or("");
            let name = json["username"].as_str().unwrap_or("").to_owned();
            let fits = json["token"] == CONFIRM
                && json["password"].as_str().is_some_and(|p| p.len() >= 6)
                && !fake.users.contains_key(&name);
            match fake.named(email) {
                Some(was) if fits && !fake.users[&was].confirmed => {
                    let mut user = fake.users.remove(&was).unwrap();
                    user.confirmed = true;
                    fake.users.insert(name.clone(), user);
                    ok(serde_json::json!({ "username": name, "token": format!("token-{name}") }))
                }
                _ => bad,
            }
        }
        (_, _) if who == "-" => ("401 Unauthorized", b"\"no\"".to_vec()),
        ("GET", "/api/Users") if who == "admin" => {
            if fake.no_list {
                return ("500 Internal Server Error", b"\"no\"".to_vec());
            }
            let pending = q.get("includePending").is_some_and(|p| p == "true");
            let list: Vec<_> = fake
                .users
                .iter()
                .filter(|(_, u)| pending || u.confirmed)
                .map(|(n, u)| {
                    let email = match &fake.moved_email {
                        Some((who, to)) if !pending && who == n => to.clone(),
                        _ => u.email.clone(),
                    };
                    let n = match &fake.renamed_case {
                        Some(who) if !pending && who == n => n.to_uppercase(),
                        _ => n.clone(),
                    };
                    serde_json::json!({ "id": 1, "username": n, "email": email })
                })
                .collect();
            ok(serde_json::Value::Array(list))
        }
        ("GET", "/api/Library/libraries") => ok(if who == "admin" {
            serde_json::json!([{ "id": 1, "name": "Scans" }, { "id": 2, "name": "Comics" }])
        } else {
            serde_json::json!([{ "id": 1, "name": "Scans" }])
        }),
        ("POST", "/api/Account/invite") if who == "admin" => {
            let email = json["email"].as_str().unwrap_or("").to_owned();
            if fake.refuse_invite {
                // Another bridge made the same person a moment before.
                let user = User {
                    email: email.clone(),
                    confirmed: true,
                    key: Some("OTHER-SECRET-KEY".into()),
                };
                let name = email.split('@').next().unwrap_or("").to_owned();
                fake.users.insert(name, user);
                return bad;
            }
            if fake.named(&email).is_some() || fake.users.contains_key(&email) {
                return bad;
            }
            fake.invites.push(json.clone());
            let user = User {
                email: email.clone(),
                ..User::default()
            };
            fake.users.insert(email.clone(), user);
            if fake.lose_invite {
                return ("504 Gateway Timeout", b"\"late\"".to_vec());
            }
            if fake.cut_invite {
                return ("200 OK", b"{\"emailLi".to_vec());
            }
            ok(serde_json::json!({
                "emailLink": format!(
                    "http://kavita.example/registration/confirm-email?token=CONF%2b%2f%3dTOKEN&email={email}"
                ),
                "emailSent": false,
                "invalidEmail": true,
            }))
        }
        ("POST", "/api/Account/create-auth-key") => {
            if fake.no_key {
                return bad;
            }
            assert_eq!(json["name"], "kuri-pub-library");
            fake.made += 1;
            let key = fake
                .bad_key
                .clone()
                .unwrap_or_else(|| format!("MADE-SECRET-{who}-{}", fake.made));
            match fake.users.get_mut(&who) {
                Some(user) if user.confirmed => {
                    user.key = Some(key.clone());
                    ok(
                        serde_json::json!({ "id": fake.made, "name": "kuri-pub-library", "key": key }),
                    )
                }
                _ => bad,
            }
        }
        ("DELETE", "/api/Users/delete-user") if who == "admin" => {
            match q.get("username").and_then(|n| fake.users.remove(n)) {
                Some(_) => ("200 OK", Vec::new()),
                None => bad,
            }
        }
        _ => ("404 Not Found", b"{}".to_vec()),
    }
}

/// An adult is given both of the test Kavita's libraries; anyone else
/// `Scans` only and Kavita's Early Childhood limit.
fn readers() -> Readers {
    Readers {
        adult_libraries: vec!["Scans".into(), "Comics".into()],
        minor_libraries: vec!["Scans".into()],
        minor_age_rating: 2,
        minor_include_unknowns: true,
    }
}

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

/// `person`'s device, in a household where cy is the adult and everyone
/// else is under age.
fn caller(person: &str) -> Caller {
    device(person, true, person != "cy")
}

struct Setup {
    fake: Shared,
    at: String,
    dir: tempfile::TempDir,
}

impl Setup {
    async fn new() -> Setup {
        let mut fake = Fake::default();
        fake.users.insert(
            "kim".into(),
            User {
                email: "kim@example.org".into(),
                confirmed: true,
                key: Some("KIM-SECRET-KEY".into()),
            },
        );
        let fake = Arc::new(Mutex::new(fake));
        let at = kavita(fake.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        Setup { fake, at, dir }
    }

    fn persons(&self) -> std::path::PathBuf {
        self.dir.path().join("persons")
    }

    fn bridge(&self, persons: Persons) -> Bridge {
        let cache = Cache::open(&self.dir.path().join("cache"), 1 << 20).unwrap();
        Bridge::new(Kavita::new(&self.at).unwrap(), persons, cache, 64)
    }

    fn making(&self, persons: Persons) -> Bridge {
        self.making_with(persons, readers())
    }

    fn making_with(&self, persons: Persons, readers: Readers) -> Bridge {
        self.bridge(persons)
            .making_persons(ApiKey::new(ADMIN_KEY), self.persons(), readers)
    }

    fn invites(&self) -> Vec<serde_json::Value> {
        self.fake.lock().unwrap().invites.clone()
    }

    /// The names of Kavita's users.
    fn users(&self) -> Vec<String> {
        self.fake.lock().unwrap().users.keys().cloned().collect()
    }
}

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
    assert_eq!(a.len(), 1, "served as cy, who sees one library");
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
    assert_eq!(invites[0]["libraries"], serde_json::json!([1, 2]));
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
    assert_eq!(again.libraries(&caller("cy")).await.unwrap().len(), 1);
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
async fn a_minor_is_kept_from_series_with_no_rating_when_the_config_says() {
    let s = Setup::new().await;
    let narrow = Readers {
        minor_age_rating: 8,
        minor_include_unknowns: false,
        ..readers()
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
async fn a_library_kavita_has_not_is_said_at_the_start_and_makes_no_one() {
    let s = Setup::new().await;
    let wrong = Readers {
        minor_libraries: vec!["Scans".into(), "Picture books".into()],
        ..readers()
    };
    let bridge = s.making_with(Persons::new(), wrong);
    assert_eq!(
        bridge.check_readers().await.unwrap(),
        Err("Picture books".to_string())
    );
    // A minor is not made with less than they are to be given.
    let e = bridge.libraries(&caller("di")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert!(e.detail.contains("Picture books"), "{e}");
    assert!(s.invites().is_empty());
    assert_eq!(s.users(), ["kim"]);
    assert!(!s.persons().exists());
    // An adult, whose libraries are all there, is made.
    bridge.libraries(&caller("cy")).await.unwrap();
    assert_eq!(s.invites().len(), 1);

    // Every name there: nothing to say. And a bridge that makes no one
    // asks Kavita nothing.
    assert_eq!(
        s.making(Persons::new()).check_readers().await.unwrap(),
        Ok(())
    );
    let quiet = Setup::new().await;
    assert_eq!(
        quiet.bridge(Persons::new()).check_readers().await.unwrap(),
        Ok(())
    );
    assert!(quiet.fake.lock().unwrap().seen.is_empty());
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
    // A persons file in a folder that is not there cannot be written.
    let cache = Cache::open(&s.dir.path().join("cache"), 1 << 20).unwrap();
    let bridge = Bridge::new(Kavita::new(&s.at).unwrap(), Persons::new(), cache, 64)
        .making_persons(
            ApiKey::new(ADMIN_KEY),
            s.dir.path().join("gone/persons"),
            readers(),
        );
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
    let cache = Cache::open(&s.dir.path().join("cache"), 1 << 20).unwrap();
    let bridge = Bridge::new(Kavita::new(&s.at).unwrap(), Persons::new(), cache, 64)
        .making_persons(ApiKey::new("WRONG-SECRET-KEY"), s.persons(), readers());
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
            key: confirmed.then(|| "OLD-SECRET-KEY".into()),
        };
        s.fake.lock().unwrap().users.insert(name.into(), user);
    }
    let bridge = s.making(Persons::new());
    bridge.libraries(&caller("cy")).await.unwrap();
    let e = bridge.libraries(&caller("di")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.users(), ["cy", "di", "kim"]);
    assert_eq!(s.invites().len(), 1);
    assert_eq!(config::read_persons(&s.persons()).unwrap().len(), 1);
    let fake = s.fake.lock().unwrap();
    assert_eq!(fake.users["di"].key.as_deref(), Some("OLD-SECRET-KEY"));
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
        },
    );
    let mut gone = readers();
    gone.minor_libraries = vec!["Picture books".into()];
    let bridge = s.making_with(Persons::new(), gone);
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
        key: Some("OLD-SECRET-KEY".into()),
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
    };
    s.fake.lock().unwrap().users.insert("cy".into(), user);
    s.fake.lock().unwrap().renamed_case = Some("cy".into());
    let bridge = s.making(Persons::new());
    let e = bridge.libraries(&caller("cy")).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson, "{e}");
    assert_eq!(s.users(), ["cy", "kim"]);
}
