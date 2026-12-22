//! A person the bridge has no key for, made a Kavita user by the bridge
//! with an admin's key, and changed when what the household or the config
//! says of them does, against a Kavita of the test's own that makes and
//! changes users the way Kavita 0.9.1.4 does: made by invitation, confirmed
//! with the token in the invitation's link, then given a key; and changed
//! whole, each thing said replacing what they had.
//!
//! The test's Kavita has an admin and one user, `kim`, made by hand. Its
//! users are kept by their name, as Kavita's are: an invited user is named
//! by their email until they are confirmed under a name of their own.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kuri_link::{Caller, NodeKey, Origin, Value};
use kuri_pub::Code;
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Given, Persons, Readers};
use kuri_pub_library::kavita::{ApiKey, Kavita};
use kuri_pub_library::service::Bridge;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const ADMIN_KEY: &str = "ADMIN-SECRET-KEY";
/// Kavita's confirmation tokens hold `+`, `/` and `=`, which its link
/// encodes.
const CONFIRM: &str = "CONF+/=TOKEN";

#[derive(Clone, Debug, Default, PartialEq)]
struct User {
    id: i64,
    email: String,
    confirmed: bool,
    key: Option<String>,
    roles: Vec<String>,
    /// The ids of the libraries they may read.
    libraries: Vec<i64>,
    /// Their age limit, -1 for none, and whether what has no rating is
    /// shown.
    age: (i64, bool),
}

/// The test Kavita's libraries.
const LIBRARIES: [(i64, &str); 2] = [(1, "Scans"), (2, "Comics")];

/// What is done once.
type Once = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Fake {
    users: BTreeMap<String, User>,
    /// Every request: `who method path`.
    seen: Vec<String>,
    /// The body of each invitation.
    invites: Vec<serde_json::Value>,
    /// The body of each change to a user.
    updates: Vec<serde_json::Value>,
    /// Whether it refuses every change to a user.
    refuse_update: bool,
    /// Whether it takes a change to a user and does not keep it.
    drop_update: bool,
    /// Whether it keeps a change to a user and then answers 504, as a proxy
    /// in front of it might.
    lose_update: bool,
    /// What happens elsewhere as it is asked this path.
    meanwhile: Option<(&'static str, Once)>,
    /// Whether it leaves the email out of what it tells a user of
    /// themselves.
    hide_email: bool,
    /// Libraries it no longer has.
    gone: Vec<i64>,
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
    if fake.meanwhile.as_ref().is_some_and(|(at, _)| *at == path) {
        fake.meanwhile.take().unwrap().1();
    }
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
                    let libraries: Vec<_> = LIBRARIES
                        .iter()
                        .filter(|(id, _)| u.libraries.contains(id))
                        .map(|(id, name)| serde_json::json!({ "id": id, "name": name }))
                        .collect();
                    serde_json::json!({
                        "id": u.id, "username": n, "email": email,
                        "isPending": !u.confirmed, "roles": u.roles,
                        "libraries": libraries, "identityProvider": 0,
                        "ageRestriction": { "ageRating": u.age.0, "includeUnknowns": u.age.1 },
                    })
                })
                .collect();
            ok(serde_json::Value::Array(list))
        }
        ("GET", "/api/Account") => match fake.users.get(&who) {
            // It tells them their keys too, which are not the bridge's
            // business.
            Some(u) if fake.hide_email => ok(serde_json::json!({ "apiKey": u.key })),
            Some(u) => ok(serde_json::json!({
                "username": who, "apiKey": u.key,
                "email": if u.email.is_empty() { None } else { Some(&u.email) },
            })),
            None => bad,
        },
        ("GET", "/api/Library/libraries") => {
            let shown = |id: &i64| {
                !fake.gone.contains(id)
                    && (who == "admin"
                        || fake
                            .users
                            .get(&who)
                            .is_some_and(|u| u.libraries.contains(id)))
            };
            let list: Vec<_> = LIBRARIES
                .iter()
                .filter(|(id, _)| shown(id))
                .map(|(id, name)| serde_json::json!({ "id": id, "name": name }))
                .collect();
            ok(serde_json::Value::Array(list))
        }
        ("POST", "/api/Account/update") if who == "admin" => {
            fake.updates.push(json.clone());
            if fake.refuse_update {
                return bad;
            }
            let id = json["userId"].as_i64();
            let Some(name) = fake
                .users
                .iter()
                .find(|(_, u)| Some(u.id) == id)
                .map(|(n, _)| n.clone())
            else {
                return bad;
            };
            if fake.drop_update {
                return ok(serde_json::Value::Null);
            }
            let said = access_of(&json);
            let mut user = fake.users.remove(&name).unwrap();
            user.email = json["email"].as_str().unwrap_or("").to_owned();
            user.roles = strings(&json["roles"]);
            if user.roles.iter().any(|r| r == "Admin") {
                (user.libraries, user.age) = (vec![1, 2], (-1, true));
            } else {
                (user.libraries, user.age) = said;
            }
            let name = json["username"].as_str().unwrap_or("").to_owned();
            fake.users.insert(name, user);
            if fake.lose_update {
                return ("504 Gateway Timeout", b"\"late\"".to_vec());
            }
            ("200 OK", Vec::new())
        }
        ("POST", "/api/Account/invite") if who == "admin" => {
            let email = json["email"].as_str().unwrap_or("").to_owned();
            if fake.refuse_invite {
                // Another bridge made the same person a moment before.
                let user = User {
                    email: email.clone(),
                    confirmed: true,
                    key: Some("OTHER-SECRET-KEY".into()),
                    ..User::default()
                };
                let name = email.split('@').next().unwrap_or("").to_owned();
                fake.users.insert(name, user);
                return bad;
            }
            if fake.named(&email).is_some() || fake.users.contains_key(&email) {
                return bad;
            }
            fake.invites.push(json.clone());
            let (libraries, age) = access_of(&json);
            let user = User {
                id: fake.invites.len() as i64 + 100,
                email: email.clone(),
                roles: [strings(&json["roles"]), vec!["Pleb".into()]].concat(),
                libraries,
                age,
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

fn strings(json: &serde_json::Value) -> Vec<String> {
    json.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// The libraries and the age limit an invitation or a change says.
fn access_of(json: &serde_json::Value) -> (Vec<i64>, (i64, bool)) {
    let libraries = json["libraries"].as_array().into_iter().flatten();
    let age = &json["ageRestriction"];
    (
        libraries.filter_map(serde_json::Value::as_i64).collect(),
        (
            age["ageRating"].as_i64().unwrap_or(-1),
            age["includeUnknowns"].as_bool().unwrap_or(false),
        ),
    )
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
                id: 7,
                email: "kim@example.org".into(),
                confirmed: true,
                key: Some("KIM-SECRET-KEY".into()),
                roles: vec!["Login".into()],
                libraries: vec![1, 2],
                age: (-1, true),
            },
        );
        let fake = Arc::new(Mutex::new(fake));
        let at = kavita(fake.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("kept")).unwrap();
        Setup { fake, at, dir }
    }

    fn persons(&self) -> std::path::PathBuf {
        self.dir.path().join("persons")
    }

    /// The record of what each was given, in a directory of its own.
    fn given(&self) -> std::path::PathBuf {
        self.dir.path().join("kept/given")
    }

    /// From when it is called on, the record cannot be written.
    fn stops_the_record(&self) -> impl FnOnce() + Send + 'static {
        let (kept, away) = (self.dir.path().join("kept"), self.dir.path().join("away"));
        move || std::fs::rename(kept, away).unwrap()
    }

    /// It can again, and is as it was then: what is found after a crash at
    /// that moment.
    fn record_is_back(&self) {
        let (kept, away) = (self.dir.path().join("kept"), self.dir.path().join("away"));
        std::fs::rename(away, kept).unwrap();
    }

    /// A bridge started from what an earlier one kept.
    fn bridge(&self, persons: Persons) -> Bridge {
        let cache = Cache::open(&self.dir.path().join("cache"), 1 << 20).unwrap();
        Bridge::new(Kavita::new(&self.at).unwrap(), persons, cache, 64)
            .remembering(self.given(), config::read_given(&self.given()).unwrap())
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

    /// The Kavita user called `name`.
    fn user(&self, name: &str) -> User {
        self.fake.lock().unwrap().users[name].clone()
    }

    /// Changes the Kavita user called `name`, as an admin might there.
    fn by_hand(&self, name: &str, change: impl FnOnce(&mut User)) {
        change(self.fake.lock().unwrap().users.get_mut(name).unwrap());
    }

    /// A user the bridge made before now, for `name`, reading `libraries`
    /// under the limit `age`; and their key.
    fn made_before(&self, name: &str, libraries: &[i64], age: i64) -> Persons {
        let user = User {
            id: 50,
            email: format!("{name}@kuri-pub-library.invalid"),
            confirmed: true,
            key: Some("OLD-SECRET-KEY".into()),
            roles: vec!["Login".into(), "Pleb".into()],
            libraries: libraries.to_vec(),
            age: (age, true),
        };
        self.fake.lock().unwrap().users.insert(name.into(), user);
        config::parse_persons(&format!("{name} OLD-SECRET-KEY\n")).unwrap()
    }

    /// The requests Kavita got since this was last asked.
    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.fake.lock().unwrap().seen)
    }

    fn updates(&self) -> Vec<serde_json::Value> {
        self.fake.lock().unwrap().updates.clone()
    }
}

/// The names of the libraries `caller` sees through `bridge`.
async fn sees(bridge: &Bridge, caller: &Caller) -> Result<Vec<String>, Code> {
    match bridge.libraries(caller).await {
        Ok(list) => Ok(list.into_iter().map(|l| l.name).collect()),
        Err(e) => {
            assert!(!e.detail.contains("SECRET"), "{e}");
            Err(e.code)
        }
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
            ..User::default()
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
            ..User::default()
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

    // The config's lists change: di has what they say, and only that.
    let stricter = Readers {
        minor_age_rating: 1,
        ..readers()
    };
    let changed = s.making_with(persons(), stricter);
    assert_eq!(sees(&changed, &caller("di")).await.unwrap().len(), 1);
    assert_eq!(s.user("di").age, (1, true));

    // Without the record, Kavita is asked, and told only if need be.
    std::fs::remove_file(s.given()).unwrap();
    let told = s.updates().len();
    let stricter = Readers {
        minor_age_rating: 1,
        ..readers()
    };
    let forgot = s.making_with(persons(), stricter);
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
    assert_eq!(bo.key.as_deref(), Some("OLD-SECRET-KEY"));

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
    let kim = config::parse_persons("kim KIM-SECRET-KEY\n").unwrap();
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
    let minors = readers().access(false);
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

/// A record that was never there, and cannot be written, costs asking Kavita
/// again.
#[tokio::test]
async fn a_record_that_cannot_be_written_does_not_stop_a_reader() {
    let s = Setup::new().await;
    let cache = Cache::open(&s.dir.path().join("cache"), 1 << 20).unwrap();
    let bridge = Bridge::new(Kavita::new(&s.at).unwrap(), Persons::new(), cache, 64)
        .making_persons(ApiKey::new(ADMIN_KEY), s.persons(), readers())
        .remembering(s.dir.path().join("gone/given"), Given::new());
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap().len(), 1);
    assert_eq!(sees(&bridge, &caller("di")).await.unwrap().len(), 1);
}
