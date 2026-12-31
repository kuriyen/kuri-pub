//! The test's own Kavita, a bridge in front of it, and those who ask.
//!
//! It makes, changes and deletes users the way Kavita 0.9.1.4 does: made by
//! invitation, confirmed with the token in the invitation's link, then given
//! a key; and changed whole, each thing said replacing what they had. It has
//! an admin and one user, `kim`, made by hand, or has just been put up
//! ([`Setup::fresh`]) and makes an admin of whoever asks first. Its users are
//! kept by their name, as Kavita's are: an invited user is named by their
//! email until they are confirmed under a name of their own.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{AppError, Caller, NodeKey, Origin, Service, Value};
use kuri_pub::Code;
use kuri_pub::library::{self, Library, Readers};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Persons};
use kuri_pub_library::disk::Disk;
use kuri_pub_library::kavita::{ApiKey, Kavita};
use kuri_pub_library::rules::Rules;
use kuri_pub_library::service::Bridge;
use kuri_pub_library::state::{self, Files};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Notify;

pub const ADMIN_KEY: &str = "ADMIN-SECRET-KEY";
/// Kavita's confirmation tokens hold `+`, `/` and `=`, which its link
/// encodes.
const CONFIRM: &str = "CONF+/=TOKEN";

/// An admin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Admin {
    pub name: String,
    pub email: String,
    pub password: String,
    /// Their keys, by name.
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub confirmed: bool,
    pub key: Option<String>,
    pub roles: Vec<String>,
    /// The ids of the libraries they may read.
    pub libraries: Vec<i64>,
    /// Their age limit, -1 for none, and whether what has no rating is
    /// shown.
    pub age: (i64, bool),
}

/// A library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub id: i64,
    pub name: String,
    pub folders: Vec<String>,
    /// Whether its folders were looked through.
    pub scanned: bool,
}

/// A series.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub id: i64,
    pub name: String,
    pub library: i64,
    pub rating: i64,
    /// Whether the rating stays when the files are read again.
    pub locked: bool,
}

/// Holds the answer to one request back: it was dealt with, and whoever asked
/// does not hear of it yet.
#[derive(Default)]
pub struct Hold {
    /// The request was dealt with.
    reached: Notify,
    /// It may be answered.
    pub go_on: Notify,
}

impl Hold {
    /// Waits for the request, and not without end: it may never be made.
    pub async fn reached(&self) {
        let reached = tokio::time::timeout(Duration::from_secs(60), self.reached.notified());
        reached.await.expect("asked within a minute");
    }
}

/// What is done once.
pub type Once = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct Fake {
    pub admin: Option<Admin>,
    pub libraries: Vec<Shelf>,
    pub series: Vec<Series>,
    /// Who wrote where they are in a book, or that they want it, and which.
    pub written: Vec<(String, i64)>,
    /// Whether it says nothing of what a series is.
    pub no_metadata: bool,
    /// The directories there are where it runs.
    pub folders: Vec<String>,
    /// The body of each library it made.
    pub made_libraries: Vec<serde_json::Value>,
    /// Whether it looks through a new library by itself.
    pub busy_scanning: bool,
    /// Whether it takes an age rating and does not keep it.
    pub drop_rating: bool,
    /// Whether it keeps a rating and does not lock it.
    pub drop_lock: bool,
    /// Whether it sends its makers statistics; `None` for a version whose
    /// settings do not say.
    pub statistics: Option<bool>,
    /// Whether it takes its settings and does not keep them.
    pub drop_settings: bool,
    /// Whether it deletes no one, and says it did.
    pub drop_delete: bool,
    /// The next request at this path is held back.
    pub hold: Option<(&'static str, Arc<Hold>)>,
    /// The `Pagination` header of the answer it is giving.
    pages: Option<String>,
    pub users: BTreeMap<String, User>,
    /// Every request: `who method path`.
    pub seen: Vec<String>,
    /// The body of each invitation.
    pub invites: Vec<serde_json::Value>,
    /// The body of each change to a user.
    pub updates: Vec<serde_json::Value>,
    /// Whether it refuses every change to a user.
    pub refuse_update: bool,
    /// Whether it takes a change to a user and does not keep it.
    pub drop_update: bool,
    /// Whether it keeps a change to a user and then answers 504, as a proxy
    /// in front of it might.
    pub lose_update: bool,
    /// What happens elsewhere as it is asked this path.
    pub meanwhile: Option<(&'static str, Once)>,
    /// Once it has answered this path, it answers nothing but errors.
    pub breaks_after: Option<&'static str>,
    broken: bool,
    /// Whether it leaves the email out of what it tells a user of
    /// themselves, and an admin of all of them.
    pub hide_email: bool,
    /// Libraries it no longer has.
    pub gone: Vec<i64>,
    /// Whether it refuses to make a key.
    pub no_key: bool,
    /// Whether it answers the admin's list of users with an error.
    pub no_list: bool,
    /// Keys made so far, to make each one new.
    pub made: u32,
    /// Whether it answers an invitation with a body cut short.
    pub cut_invite: bool,
    /// A key it makes in place of a good one.
    pub bad_key: Option<String>,
    /// Whether it refuses every invitation.
    pub refuse_invite: bool,
    /// Whether it saves an invitation and then answers 504, as a proxy in
    /// front of it might.
    pub lose_invite: bool,
    /// An email an admin changed between two lists: the second list, of
    /// the confirmed only, already shows it.
    pub moved_email: Option<(String, String)>,
    /// A name an admin changed to upper case between two lists: the
    /// second list, of the confirmed only, already shows it.
    pub renamed_case: Option<String>,
}

impl Fake {
    pub fn named(&self, email: &str) -> Option<String> {
        self.users
            .iter()
            .find(|(_, u)| u.email == email)
            .map(|(n, _)| n.clone())
    }
}

pub type Shared = Arc<Mutex<Fake>>;

async fn kavita(fake: Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(answers(listener, fake));
    format!("http://{addr}")
}

/// Answers whoever comes to `listener` as `fake`.
pub async fn answers(listener: TcpListener, fake: Shared) {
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
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let path = target.split('?').next().unwrap_or("");
            let (status, bytes, pages, hold) = {
                let mut fake = fake.lock().unwrap();
                let auth = headers.get("authorization");
                let (status, bytes) = answer(&mut fake, method, target, auth, &body);
                let hold = fake.hold.take_if(|(at, _)| *at == path);
                (status, bytes, fake.pages.take(), hold)
            };
            if let Some((_, hold)) = hold {
                hold.reached.notify_one();
                hold.go_on.notified().await;
            }
            let pages = pages.map(|p| format!("Pagination: {p}\r\n"));
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{}\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                pages.unwrap_or_default(),
                bytes.len()
            );
            let _ = write.write_all(head.as_bytes()).await;
            let _ = write.write_all(&bytes).await;
            let _ = write.shutdown().await;
        });
    }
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

impl Fake {
    /// Whether it shows `who` this series. A user is shown what is in their
    /// libraries and has a rating up to their limit: "Rating Pending", 1, is
    /// one, and lower than any.
    fn shows(&self, who: &str, series: &Series) -> bool {
        let Some(user) = self.users.get(who) else {
            return who == "admin";
        };
        let (limit, unrated) = user.age;
        let fits = series.rating <= limit && (unrated || series.rating != 0);
        user.libraries.contains(&series.library) && (limit == -1 || fits)
    }
}

fn answer(
    fake: &mut Fake,
    method: &str,
    target: &str,
    auth: Option<&String>,
    body: &[u8],
) -> (&'static str, Vec<u8>) {
    let path = target.split('?').next().unwrap_or("");
    let q = query(target);
    let by_key = |fake: &Fake, key: &str| -> Option<String> {
        let admin = fake.admin.as_ref();
        if admin.is_some_and(|a| a.keys.values().any(|k| k == key)) {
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
            .and_then(|k| by_key(fake, k))
            .unwrap_or_else(|| "-".into()),
    };
    fake.seen.push(format!("{who} {method} {path}"));
    if fake.meanwhile.as_ref().is_some_and(|(at, _)| *at == path) {
        fake.meanwhile.take().unwrap().1();
    }
    if fake.broken {
        return ("500 Internal Server Error", b"\"no\"".to_vec());
    }
    fake.broken = fake.breaks_after == Some(path);
    let ok = |v: serde_json::Value| ("200 OK", v.to_string().into_bytes());
    let bad = ("400 Bad Request", b"\"no\"".to_vec());
    let json: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    match (method, path) {
        ("POST", "/api/Plugin/authenticate") => {
            match q.get("apiKey").and_then(|k| by_key(fake, k)) {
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
        ("GET", "/api/Admin/exists") => ok(fake.admin.is_some().into()),
        ("POST", "/api/Account/register") if fake.admin.is_none() => {
            let said = |key: &str| json[key].as_str().unwrap_or("").to_owned();
            fake.admin = Some(Admin {
                name: said("username"),
                email: said("email"),
                password: said("password"),
                ..Admin::default()
            });
            ok(serde_json::json!({ "username": said("username"), "token": "token-admin" }))
        }
        ("POST", "/api/Account/login") => match &fake.admin {
            Some(a) if json["username"] == a.name && json["password"] == a.password => {
                ok(serde_json::json!({ "username": a.name, "token": "token-admin" }))
            }
            _ => ("401 Unauthorized", b"\"no\"".to_vec()),
        },
        (_, _) if who == "-" => ("401 Unauthorized", b"\"no\"".to_vec()),
        ("GET", "/api/Server/server-info-slim") if who == "admin" => {
            ok(serde_json::json!({ "kavitaVersion": "0.9.1.4" }))
        }
        ("GET", "/api/Account/auth-keys") => {
            let keys = match &fake.admin {
                Some(admin) if who == "admin" => admin.keys.clone(),
                _ => BTreeMap::new(),
            };
            let keys = keys.iter().zip(1..);
            let keys = keys
                .map(|((name, key), id)| serde_json::json!({ "id": id, "name": name, "key": key }));
            ok(keys.collect())
        }
        ("POST", "/api/Account/create-auth-key") if who == "admin" => {
            let name = json["name"].as_str().unwrap_or("").to_owned();
            let keys = &mut fake.admin.as_mut().unwrap().keys;
            if fake.no_key || keys.contains_key(&name) {
                return bad;
            }
            fake.made += 1;
            let key = format!("MADE-SECRET-ADMIN-{}", fake.made);
            keys.insert(name.clone(), key.clone());
            ok(serde_json::json!({ "id": fake.made, "name": name, "key": key }))
        }
        ("GET", "/api/Metadata/age-ratings") => ok(serde_json::json!([
            { "value": 0, "title": "Unknown" },
            { "value": 1, "title": "Rating Pending" },
            { "value": 8, "title": "Teen" },
            { "value": 2, "title": "Early Childhood" },
            { "value": 14, "title": "X18+" },
            // Neither is one that this version lists.
            { "value": -1, "title": "Not Applicable" },
            { "value": 15, "title": "Newer" },
        ])),
        ("POST", "/api/Library/create") if who == "admin" => {
            let name = json["name"].as_str().unwrap_or("").to_owned();
            if fake.libraries.iter().any(|l| l.name == name) {
                return bad;
            }
            fake.made_libraries.push(json.clone());
            // Never one that another had.
            let had = fake.libraries.iter().map(|l| l.id);
            let last = had.chain(fake.gone.iter().copied()).max();
            let shelf = Shelf {
                id: last.unwrap_or(0) + 1,
                name,
                folders: strings(&json["folders"]),
                scanned: !fake.busy_scanning,
            };
            fake.libraries.push(shelf.clone());
            ok(shelf_said(&shelf))
        }
        ("POST", "/api/Library/scan") if who == "admin" => {
            let id = q.get("libraryId").and_then(|id| id.parse().ok());
            if !fake.busy_scanning
                && let Some(shelf) = fake.libraries.iter_mut().find(|l| Some(l.id) == id)
            {
                shelf.scanned = true;
            }
            ("200 OK", Vec::new())
        }
        ("GET", "/api/Library/list") if who == "admin" => {
            // Of a directory that is not there it lists what is beside it.
            let mut at = q.get("path").cloned().unwrap_or_default();
            while !fake.folders.contains(&at) && !at.is_empty() {
                at = at
                    .rsplit_once('/')
                    .map(|(up, _)| up.to_owned())
                    .unwrap_or_default();
            }
            let inside = fake.folders.iter().filter_map(|folder| {
                let (up, name) = folder.rsplit_once('/')?;
                (up == at).then(|| serde_json::json!({ "name": name, "fullPath": folder }))
            });
            ok(inside.collect())
        }
        ("GET", "/api/Settings") if who == "admin" => {
            let mut all = serde_json::json!({ "taskScan": "daily", "port": 5000 });
            if let Some(on) = fake.statistics {
                all["allowStatCollection"] = on.into();
            }
            ok(all)
        }
        ("POST", "/api/Settings") if who == "admin" => {
            // It sets everything said here, and refuses what is not whole.
            if json["taskScan"] != "daily" || json["port"] != 5000 {
                return bad;
            }
            if !fake.drop_settings {
                fake.statistics = json["allowStatCollection"].as_bool();
            }
            ok(json)
        }
        ("POST", "/api/Series/all-v2") => {
            // The one filter it knows: their age rating is one of these.
            let wanted: Option<Vec<i64>> = match json["statements"].as_array().unwrap().as_slice() {
                [] => None,
                [statement] => {
                    assert_eq!(
                        (&statement["field"], &statement["comparison"]),
                        (&4.into(), &5.into())
                    );
                    let ratings = statement["value"].as_str().unwrap().split(',');
                    Some(ratings.map(|rating| rating.parse().unwrap()).collect())
                }
                _ => return bad,
            };
            let of = |key: &str| q[key].parse::<usize>().unwrap();
            let (page, size) = (of("PageNumber"), of("PageSize"));
            let found: Vec<_> = (fake.series.iter())
                .filter(|series| fake.shows(&who, series))
                .filter(|series| wanted.as_ref().is_none_or(|w| w.contains(&series.rating)))
                .map(|series| {
                    serde_json::json!({
                        "id": series.id, "name": series.name, "pages": 10, "pagesRead": 0,
                        "libraryId": series.library, "format": 1,
                    })
                })
                .collect();
            let pages = found.len().div_ceil(size);
            fake.pages = Some(
                serde_json::json!({
                    "currentPage": page, "itemsPerPage": size,
                    "totalItems": found.len(), "totalPages": pages,
                })
                .to_string(),
            );
            ok(found
                .into_iter()
                .skip((page - 1) * size)
                .take(size)
                .collect())
        }
        ("GET", "/api/Series/metadata") if who == "admin" && fake.no_metadata => {
            ("204 No Content", Vec::new())
        }
        ("GET", "/api/Series/metadata") if who == "admin" => {
            let id = q.get("seriesId").and_then(|id| id.parse().ok());
            match fake.series.iter().find(|series| Some(series.id) == id) {
                Some(series) => ok(serde_json::json!({
                    "seriesId": series.id, "summary": "of its own", "ageRating": series.rating,
                    "ageRatingLocked": series.locked,
                })),
                None => ("204 No Content", Vec::new()),
            }
        }
        ("POST", "/api/Series/metadata") if who == "admin" => {
            let said = &json["seriesMetadata"];
            // Kavita sets everything said here, and refuses what is not whole.
            if said["summary"] != "of its own" {
                return bad;
            }
            let id = said["seriesId"].as_i64();
            let Some(series) = fake.series.iter_mut().find(|s| Some(s.id) == id) else {
                return bad;
            };
            if !fake.drop_rating {
                series.rating = said["ageRating"].as_i64().unwrap();
                series.locked = said["ageRatingLocked"] == true && !fake.drop_lock;
            }
            ("200 OK", Vec::new())
        }
        // Each series is one book of ten pages: its volume and its chapter
        // have its id. It looks those up for anyone.
        ("GET", "/api/Series/chapter") => ok(serde_json::json!({
            "volumeId": q["chapterId"].parse::<i64>().unwrap(), "pages": 10,
        })),
        ("GET", "/api/Series/volume") => ok(serde_json::json!({
            "seriesId": q["volumeId"].parse::<i64>().unwrap(),
        })),
        ("POST", "/api/Reader/progress") => {
            let chapter = json["chapterId"].as_i64().unwrap();
            fake.written.push((who, chapter));
            ("200 OK", Vec::new())
        }
        ("POST", "/api/want-to-read/add-series") => {
            fake.written
                .push((who, json["seriesIds"][0].as_i64().unwrap()));
            ("200 OK", Vec::new())
        }
        ("GET", path) if path.starts_with("/api/Series/") => {
            let id = path.trim_start_matches("/api/Series/").parse().ok();
            let mut all = fake.series.iter();
            match all.find(|s| Some(s.id) == id && fake.shows(&who, s)) {
                Some(s) => ok(serde_json::json!({
                    "id": s.id, "name": s.name, "libraryId": s.library, "format": 1,
                })),
                None => ("404 Not Found", Vec::new()),
            }
        }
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
                    let libraries: Vec<_> = (fake.libraries.iter())
                        .filter(|shelf| u.libraries.contains(&shelf.id))
                        .map(shelf_said)
                        .collect();
                    let mut said = serde_json::json!({
                        "id": u.id, "username": n, "email": email,
                        "isPending": !u.confirmed, "roles": u.roles,
                        "libraries": libraries, "identityProvider": 0,
                        "ageRestriction": { "ageRating": u.age.0, "includeUnknowns": u.age.1 },
                    });
                    if fake.hide_email {
                        said.as_object_mut().unwrap().remove("email");
                    }
                    said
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
            let user = fake.users.get(&who);
            let shown = |id: &i64| {
                !fake.gone.contains(id)
                    && (who == "admin" || user.is_some_and(|u| u.libraries.contains(id)))
            };
            let list: Vec<_> = (fake.libraries.iter())
                .filter(|shelf| shown(&shelf.id))
                .map(shelf_said)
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
            let named = q.get("username");
            if fake.drop_delete {
                return ("200 OK", Vec::new());
            }
            match named.and_then(|n| fake.users.remove(n)) {
                Some(_) => ("200 OK", Vec::new()),
                None => bad,
            }
        }
        _ => ("404 Not Found", b"{}".to_vec()),
    }
}

/// A library as Kavita says it.
fn shelf_said(shelf: &Shelf) -> serde_json::Value {
    serde_json::json!({
        "id": shelf.id, "name": shelf.name, "folders": shelf.folders,
        "lastScanned": if shelf.scanned { "2026-01-01T00:00:00" } else { "0001-01-01T00:00:00" },
    })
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
pub fn rules() -> Rules {
    Rules {
        libraries: [
            ("Scans".to_owned(), Readers::Everyone),
            ("Comics".to_owned(), Readers::Adults),
        ]
        .into(),
        minor_age_rating: 2,
        minor_unrated: true,
    }
}

/// A caller of whom the gateway says `claims`.
pub fn claiming(claims: &[(&str, Value)]) -> Caller {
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
pub fn device(person: &str, household: bool, minor: bool) -> Caller {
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
pub fn caller(person: &str) -> Caller {
    device(person, true, person != "cy")
}

/// `person`'s device with `role`, whose person is an owner of the household.
pub fn owner(person: &str, role: &str) -> Caller {
    claiming(&[
        ("person", Value::Text(person.into())),
        ("role", Value::Text(role.into())),
        ("household", Value::Bool(true)),
        ("minor", Value::Bool(false)),
        ("owner", Value::Bool(true)),
    ])
}

/// The service of the home called `name`.
pub fn service(name: &str) -> Caller {
    claiming(&[
        ("service", Value::Text(name.into())),
        ("role", Value::Text("service".into())),
    ])
}

pub struct Setup {
    pub fake: Shared,
    pub at: String,
    pub dir: tempfile::TempDir,
}

impl Setup {
    /// A Kavita with an admin, two libraries and kim, a user made by hand.
    pub async fn new() -> Setup {
        let s = Setup::fresh().await;
        let mut fake = s.fake.lock().unwrap();
        fake.admin = Some(Admin {
            name: "admin".into(),
            password: "HAND-SECRET-WORD".into(),
            keys: [("by hand".to_owned(), ADMIN_KEY.to_owned())].into(),
            ..Admin::default()
        });
        for (id, name) in [(1, "Scans"), (2, "Comics")] {
            fake.libraries.push(Shelf {
                id,
                name: name.into(),
                folders: vec![format!("/books/{}", name.to_lowercase())],
                scanned: true,
            });
        }
        fake.users.insert(
            "kim".into(),
            User {
                id: 7,
                email: "kim@example.org".into(),
                confirmed: true,
                key: Some("KIM-SECRET-KEY-1".into()),
                roles: vec!["Login".into()],
                libraries: vec![1, 2],
                age: (-1, true),
            },
        );
        drop(fake);
        s
    }

    /// A Kavita that has just been put up: it has no one and nothing.
    pub async fn fresh() -> Setup {
        let fake = Shared::default();
        let at = kavita(fake.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let s = Setup { fake, at, dir };
        state::open(&s.state()).unwrap();
        std::fs::create_dir(s.dir.path().join("kept")).unwrap();
        s
    }

    pub fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// The bridge's files: the record of what each was given is in a
    /// directory of its own, so that it alone can go.
    pub fn files(&self) -> Files {
        Files {
            given: self.given(),
            ..Files::of(&self.state())
        }
    }

    pub fn persons(&self) -> PathBuf {
        self.files().persons
    }

    pub fn given(&self) -> PathBuf {
        self.dir.path().join("kept/given")
    }

    /// From when it is called on, the record cannot be written.
    pub fn stops_the_record(&self) -> impl FnOnce() + Send + 'static {
        let (kept, away) = (self.dir.path().join("kept"), self.dir.path().join("away"));
        move || std::fs::rename(kept, away).unwrap()
    }

    /// It can again, and is as it was then: what is found after a crash at
    /// that moment.
    pub fn record_is_back(&self) {
        let (kept, away) = (self.dir.path().join("kept"), self.dir.path().join("away"));
        std::fs::rename(away, kept).unwrap();
    }

    /// A bridge started from what an earlier one kept.
    pub fn start(&self) -> Bridge {
        self.started(self.files()).unwrap()
    }

    pub fn started(&self, files: Files) -> Result<Bridge, String> {
        let cache = Cache::open(&self.dir.path().join("cache"), 1 << 20).unwrap();
        Bridge::open(Kavita::new(&self.at).unwrap(), files, cache, 64)
    }

    /// A bridge that knows no admin, of `persons` and [`rules`].
    pub fn bridge(&self, persons: Persons) -> Bridge {
        let files = self.files();
        let _ = std::fs::remove_file(&files.admin);
        self.keep(persons, &rules());
        self.start()
    }

    /// One that knows an admin, of `persons` and [`rules`].
    pub fn making(&self, persons: Persons) -> Bridge {
        self.making_with(persons, rules())
    }

    pub fn making_with(&self, persons: Persons, rules: Rules) -> Bridge {
        self.admin(ADMIN_KEY);
        self.keep(persons, &rules);
        self.start()
    }

    /// Puts an admin's `key` where the bridge finds it, by hand.
    pub fn admin(&self, key: &str) {
        config::write_admin(&self.files().admin, &ApiKey::new(key)).unwrap();
    }

    fn keep(&self, persons: Persons, rules: &Rules) {
        let files = self.files();
        let _ = std::fs::remove_file(&files.persons);
        for (person, key) in &persons {
            config::add_person(&files.persons, person, key).unwrap();
        }
        state::write(&files.rules, rules).unwrap();
    }

    /// The books share, with these folders in it, and where each has it:
    /// Kavita at `/books`, the bridge at a directory of the test's, and the
    /// machine that stores the files at `/volume1/books`.
    pub fn share(&self, folders: &[&str]) -> Disk {
        let mount = self.dir.path().join("books");
        std::fs::create_dir_all(&mount).unwrap();
        let mut fake = self.fake.lock().unwrap();
        fake.folders.push("/books".into());
        for folder in folders {
            std::fs::create_dir_all(mount.join(folder)).unwrap();
            for (end, _) in folder.match_indices('/').chain([(folder.len(), "")]) {
                fake.folders.push(format!("/books/{}", &folder[..end]));
            }
        }
        Disk::open_writable(&mount, "/books".as_ref())
            .unwrap()
            .shared_as("/volume1/books".into())
    }

    /// Holds back the answer to the next request at `path`.
    pub fn hold(&self, path: &'static str) -> Arc<Hold> {
        let hold = Arc::new(Hold::default());
        self.fake.lock().unwrap().hold = Some((path, hold.clone()));
        hold
    }

    pub fn invites(&self) -> Vec<serde_json::Value> {
        self.fake.lock().unwrap().invites.clone()
    }

    /// The names of Kavita's users.
    pub fn users(&self) -> Vec<String> {
        self.fake.lock().unwrap().users.keys().cloned().collect()
    }

    /// The Kavita user called `name`.
    pub fn user(&self, name: &str) -> User {
        self.fake.lock().unwrap().users[name].clone()
    }

    /// Changes the Kavita user called `name`, as an admin might there.
    pub fn by_hand(&self, name: &str, change: impl FnOnce(&mut User)) {
        change(self.fake.lock().unwrap().users.get_mut(name).unwrap());
    }

    /// A user the bridge made before now, for `name`, reading `libraries`
    /// under the limit `age`; and their key.
    pub fn made_before(&self, name: &str, libraries: &[i64], age: i64) -> Persons {
        let user = User {
            id: 50,
            email: format!("{name}@kuri-pub-library.invalid"),
            confirmed: true,
            key: Some("OLD-SECRET-KEY-1".into()),
            roles: vec!["Login".into(), "Pleb".into()],
            libraries: libraries.to_vec(),
            age: (age, true),
        };
        self.fake.lock().unwrap().users.insert(name.into(), user);
        config::parse_persons(&format!("{name} OLD-SECRET-KEY-1\n")).unwrap()
    }

    /// The requests Kavita got since this was last asked.
    pub fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.fake.lock().unwrap().seen)
    }

    pub fn updates(&self) -> Vec<serde_json::Value> {
        self.fake.lock().unwrap().updates.clone()
    }
}

/// The names of the libraries `caller` sees through `bridge`.
pub async fn sees(bridge: &Bridge, caller: &Caller) -> Result<Vec<String>, Code> {
    match bridge.libraries(caller).await {
        Ok(list) => Ok(list.into_iter().map(|l| l.name).collect()),
        Err(e) => {
            assert!(!e.detail.contains("SECRET"), "{e}");
            Err(e.code)
        }
    }
}

/// What `caller` is answered when they ask the bridge for `method`, as the
/// gateway passes it on; or the word of the fault. No fault shows a secret.
pub async fn ask<T: DeserializeOwned>(
    bridge: &Arc<Bridge>,
    caller: &Caller,
    method: &str,
    args: impl Serialize,
) -> Result<T, String> {
    let args = kuri_link::to_value(&args).unwrap();
    let asked = bridge.clone().call(caller.clone(), method.to_owned(), args);
    match asked.await {
        Ok(reply) => Ok(reply.deserialized().unwrap()),
        Err(AppError::Failed(e)) => {
            assert!(!e.contains("SECRET"), "{e}");
            Err(e.split_once(": ").unwrap().0.to_owned())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The names of the libraries `caller` sees, asked as [`ask`] does.
pub async fn libraries(bridge: &Arc<Bridge>, caller: &Caller) -> Result<Vec<String>, String> {
    let list: Vec<Library> = ask(bridge, caller, library::LIBRARIES, ()).await?;
    Ok(list.into_iter().map(|l| l.name).collect())
}
