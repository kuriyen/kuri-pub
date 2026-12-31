//! Kavita's REST API, called as one person.
//!
//! Each person is a Kavita user, and the bridge calls Kavita with that
//! user's API key: through a token from `Plugin/authenticate` for most
//! calls, and in the query for the two that take only the key
//! (`Reader/pdf`, `Reader/image`). A URL may therefore carry a key, so no
//! error from here ever holds a URL, a key or a token: [`Error`] keeps
//! only what is safe to log and to tell the caller.
//!
//! Kavita answers 404 for a chapter the person may not read as it does for
//! one that does not exist; so does every caller of this module.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::config::MAX_AGE_RATING;
use crate::rules::LOWEST;

/// The Kavita version the bridge is tested with. Kavita's API is not
/// promised stable between its releases.
pub const TESTED_VERSION: &str = "0.9.1.4";

/// How the bridge names itself to `Plugin/authenticate`.
const PLUGIN: &str = "pub-library";

/// The longest a call to Kavita may take. Others may wait for the end of it:
/// one person is made or changed at a time, and so are the rules.
const CALL: Duration = Duration::from_secs(60);

/// The longest a file may take, or a part of one, for which no one else waits.
const FILE: Duration = Duration::from_secs(600);

/// A person's Kavita API key. It is never shown: not by `Debug`, and it has
/// no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// A key as Kavita gave it.
    pub fn new(key: impl Into<String>) -> ApiKey {
        ApiKey(key.into())
    }

    /// The key itself, for the one place that writes it down.
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }

    /// Whether the key can be written into `persons` as a word of its own:
    /// nothing in it could end it, or start another line or a comment.
    pub fn fits(&self) -> bool {
        self.0.len() >= 16 && self.0.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(…)")
    }
}

/// A password the bridge made for a Kavita user. As a key, it is never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// A new one, of 192 random bits.
    pub fn new() -> Result<Password, Error> {
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes)
            .map_err(|e| Error::Unexpected(format!("no randomness for a password: {e}")))?;
        Ok(Password(bytes.iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// One [`Password::new`] made, as it was written down.
    pub(crate) fn read(text: &str) -> Option<Password> {
        let whole = text.len() == 48 && text.bytes().all(|b| b.is_ascii_hexdigit());
        whole.then(|| Password(text.to_owned()))
    }

    /// The password itself, for where it is written down or signs in.
    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(…)")
    }
}

/// What went wrong with a call to Kavita. Nothing here holds a URL, a key
/// or a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No such thing, or not the person's to read.
    NotFound,
    /// Kavita does not take the person's key.
    Refused,
    /// Kavita could not be reached, or broke off.
    Unreachable(String),
    /// Kavita answered something the bridge does not understand.
    Unexpected(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound => f.write_str("not found"),
            Error::Refused => f.write_str("the library's server does not take this person's key"),
            Error::Unreachable(e) => write!(f, "the library's server cannot be reached: {e}"),
            Error::Unexpected(e) => write!(f, "the library's server answered unexpectedly: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// What the user the bridge made for a person may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// The libraries, by their names in Kavita.
    pub libraries: Vec<String>,
    /// The highest age rating, as Kavita numbers it, or `None` for no limit.
    pub age_rating: Option<i32>,
    /// Whether series with no age rating are shown, under a limit.
    pub include_unknowns: bool,
}

impl Access {
    /// Whether it is an adult's: under no age limit.
    pub fn adult(&self) -> bool {
        self.age_rating.is_none()
    }

    /// The age limit, as Kavita is told it.
    fn limit(&self) -> AgeRestriction {
        AgeRestriction {
            // Kavita's -1 is no limit.
            age_rating: self.age_rating.unwrap_or(-1),
            include_unknowns: self.adult() || self.include_unknowns,
        }
    }
}

/// An age limit, as Kavita writes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgeRestriction {
    age_rating: i32,
    include_unknowns: bool,
}

/// Why a person's Kavita user was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MakeError {
    /// Kavita already has a user by that name, or one invited under it. The
    /// bridge never takes over a user it did not make: it may be someone
    /// else's, or an admin.
    Taken,
    /// Kavita has the user the bridge made for this person before, confirmed,
    /// and the bridge has no key of theirs: it stopped just then, or its state
    /// was lost. They may have been read as since, by another bridge, so they
    /// are not taken over either.
    Left,
    /// A library the person is to be given is not in Kavita by that name.
    /// Nothing was made: a person is never given less than they are meant
    /// to without anyone being told.
    NoLibrary(String),
    /// A step failed; anything made before it was taken away again, as far
    /// as Kavita let it be.
    Failed(Error),
}

impl fmt::Display for MakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MakeError::Taken => f.write_str("the library's server already has a user by this name"),
            MakeError::Left => {
                f.write_str("the library's server has the user made for this person before")
            }
            MakeError::NoLibrary(name) => {
                write!(f, "the library's server has no library named {name:?}")
            }
            MakeError::Failed(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MakeError {}

/// Why a user the bridge made was not given what they are to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GiveError {
    /// They are an admin of Kavita, who reads everything whatever they are
    /// given, and are to be given only some of it.
    Admin,
    /// A library they are to be given is not in Kavita by that name.
    NoLibrary(String),
    /// A step failed, and what they may read now is not known.
    Failed(Error),
}

/// The role of a Kavita admin.
const ADMIN_ROLE: &str = "Admin";

/// Kavita's kind of library for books.
const BOOKS: i32 = 2;
/// Who would say more of the books in one, if the library allowed it to be
/// asked: one Kavita takes with that kind.
const BOOKS_PROVIDER: i32 = 2;

/// What Kavita gives a series that no one has rated.
pub const UNKNOWN: i32 = 0;
/// "Rating Pending", which a file may say of itself. It says that no one has
/// rated it, and Kavita counts it as the lowest rating there is, so a minor is
/// shown it whatever their limit.
pub const PENDING: i32 = 1;
/// The two that say no one has rated a series.
pub const UNRATED: [i32; 2] = [UNKNOWN, PENDING];

/// A user as the admin's list shows them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    username: Option<String>,
    // By it the bridge knows its own, so a list that leaves it out is an error,
    // and not one of users who are all someone else's.
    #[serde(deserialize_with = "Option::deserialize")]
    email: Option<String>,
    // The rest is needed only to change a user.
    id: Option<i64>,
    roles: Option<Vec<String>>,
    libraries: Option<Vec<LibraryId>>,
    age_restriction: Option<AgeRestriction>,
    identity_provider: Option<i32>,
}

/// What Kavita answers who signs in, of which the bridge needs the token.
#[derive(Deserialize)]
struct SignedIn {
    token: String,
}

/// A library as an admin sees it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shelf {
    /// Its id.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// The folders it is made of, where Kavita runs.
    #[serde(default)]
    pub folders: Vec<String>,
    /// When Kavita last looked through them; the year 1 if it never did.
    #[serde(default)]
    last_scanned: String,
}

impl Shelf {
    /// Whether Kavita has looked through its folders yet.
    pub fn scanned(&self) -> bool {
        !self.last_scanned.is_empty() && !self.last_scanned.starts_with("0001-")
    }
}

/// What came of having Kavita send no statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Statistics {
    /// It sent them until now.
    TurnedOff,
    /// It sent none before.
    WereOff,
    /// It may go on sending them, and will not for being asked again: why.
    Stay(&'static str),
}

/// An age rating Kavita knows.
#[derive(Debug, Clone, Deserialize)]
pub struct Rating {
    /// Its number.
    pub value: i32,
    /// What Kavita calls it.
    pub title: String,
}

/// A library, of which only the id matters.
#[derive(Deserialize)]
struct LibraryId {
    id: i64,
}

/// The email the bridge gives a user it makes for `name`: in a domain that
/// is no one's (RFC 2606), so it is never a person's own, and marks the
/// user as the bridge's.
pub fn marker(name: &str) -> String {
    format!("{name}@kuri-pub-library.invalid")
}

/// The name of the key the bridge makes for a person.
pub const KEY_NAME: &str = "kuri-pub-library";

/// The confirmation token in an invite's link, as Kavita encoded it there.
fn invite_token(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link)
        .or_else(|_| reqwest::Url::parse("http://kavita/")?.join(link))
        .ok()?;
    url.query_pairs()
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.into_owned())
        .filter(|t| !t.is_empty())
}

/// A reqwest error as text, without the URL it was for.
fn clean(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

fn unreachable(e: reqwest::Error) -> Error {
    Error::Unreachable(clean(e))
}

/// One person, as Kavita knows them: their key, and the token it gave.
#[derive(Debug)]
pub struct Session {
    key: ApiKey,
    token: Mutex<Option<String>>,
}

impl Session {
    /// A session for the user whose key this is.
    pub fn new(key: ApiKey) -> Session {
        Session {
            key,
            token: Mutex::new(None),
        }
    }
}

/// A Kavita server.
#[derive(Debug, Clone)]
pub struct Kavita {
    base: String,
    http: reqwest::Client,
}

impl Kavita {
    /// The Kavita at `base`, e.g. `http://127.0.0.1:5000`.
    pub fn new(base: &str) -> Result<Kavita, String> {
        let base = base.trim_end_matches('/').to_owned();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(format!("{base:?} is not an http or https address"));
        }
        // reqwest is built with rustls and no crypto provider; one must be
        // installed before a client is made, though Kavita is plain HTTP.
        // Installing fails only if one already is, which is as good. ring
        // is already in the tree; rustls 0.23.48 deprecates it for lacking
        // post-quantum key exchange, which plain HTTP on the home network
        // does not use.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = client(CALL)?;
        Ok(Kavita { base, http })
    }

    /// As [`Kavita::new`] has it, but a call may take `call`: for tests, which
    /// have less time.
    #[doc(hidden)]
    pub fn waiting(mut self, call: Duration) -> Result<Kavita, String> {
        self.http = client(call)?;
        Ok(self)
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/{path}", self.base)
    }

    /// A token for `session`, from its cache or from Kavita.
    async fn token(&self, session: &Session) -> Result<String, Error> {
        let mut token = session.token.lock().await;
        if let Some(token) = token.as_ref() {
            return Ok(token.clone());
        }
        let reply = self
            .http
            .post(self.url("Plugin/authenticate"))
            .query(&[("apiKey", session.key.0.as_str()), ("pluginName", PLUGIN)])
            .send()
            .await
            .map_err(unreachable)?;
        let status = reply.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(Error::Refused);
        }
        if !status.is_success() {
            return Err(Error::Unexpected(format!("{status} to authenticating")));
        }
        #[derive(Deserialize)]
        struct Authenticated {
            token: String,
        }
        let got: Authenticated = reply
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        *token = Some(got.token.clone());
        Ok(got.token)
    }

    /// Sends what `build` makes with `session`'s token, once more with a new
    /// token if Kavita no longer takes the old one.
    async fn send(
        &self,
        session: &Session,
        build: impl Fn(&str) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Error> {
        for attempt in 0..2 {
            let token = self.token(session).await?;
            let reply = build(&token).send().await.map_err(unreachable)?;
            if reply.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                *session.token.lock().await = None;
                continue;
            }
            return checked(reply);
        }
        Err(Error::Refused)
    }

    /// `GET path?query` as `session`, read as JSON.
    pub async fn get<T: DeserializeOwned>(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, Error> {
        let url = self.url(path);
        let reply = self
            .send(session, |token| {
                self.http.get(&url).query(query).bearer_auth(token)
            })
            .await?;
        reply.json().await.map_err(|e| Error::Unexpected(clean(e)))
    }

    /// `GET path?query` as `session`; the body as it came, which may be empty.
    pub async fn get_body(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<u8>, Error> {
        let url = self.url(path);
        let reply = self
            .send(session, |token| {
                self.http.get(&url).query(query).bearer_auth(token)
            })
            .await?;
        let body = reply
            .bytes()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        Ok(body.to_vec())
    }

    /// `POST path?query` with a JSON body as `session`; the reply and its
    /// headers.
    pub async fn post<B: Serialize>(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
        body: &B,
    ) -> Result<reqwest::Response, Error> {
        let url = self.url(path);
        self.send(session, |token| {
            self.http
                .post(&url)
                .query(query)
                .json(body)
                .bearer_auth(token)
        })
        .await
    }

    /// Whether Kavita has an admin. One that has none makes one of whoever
    /// asks ([`Kavita::register`]).
    pub async fn has_admin(&self) -> Result<bool, Error> {
        let reply = self.http.get(self.url("Admin/exists")).send();
        checked(reply.await.map_err(unreachable)?)?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))
    }

    /// Makes `name` the first admin of a Kavita that has none; their token.
    /// Kavita refuses it once there is one.
    pub async fn register(
        &self,
        name: &str,
        email: &str,
        password: &Password,
    ) -> Result<String, Error> {
        let reply = self
            .http
            .post(self.url("Account/register"))
            .json(&serde_json::json!({
                "username": name,
                "email": email,
                "password": password.secret(),
            }))
            .send()
            .await
            .map_err(unreachable)?;
        let user: SignedIn = checked(reply)?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        Ok(user.token)
    }

    /// The token of the user `name`, or `None` if `password` is not theirs.
    pub async fn sign_in(&self, name: &str, password: &Password) -> Result<Option<String>, Error> {
        let reply = self
            .http
            .post(self.url("Account/login"))
            .json(&serde_json::json!({ "username": name, "password": password.secret() }))
            .send()
            .await
            .map_err(unreachable)?;
        let user: SignedIn = match checked(reply) {
            Ok(reply) => reply
                .json()
                .await
                .map_err(|e| Error::Unexpected(clean(e)))?,
            Err(Error::Refused) => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(Some(user.token))
    }

    /// The key named [`KEY_NAME`] of the user whose token `user` is, made if
    /// they have none: a user has one key by a name, and Kavita tells it to
    /// them again.
    pub async fn key_of(&self, user: &str) -> Result<ApiKey, Error> {
        #[derive(Deserialize)]
        struct Key {
            name: String,
            key: String,
        }
        let reply = self.http.get(self.url("Account/auth-keys"));
        let reply = reply.bearer_auth(user).send().await.map_err(unreachable)?;
        let keys: Vec<Key> = checked(reply)?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        match keys.into_iter().find(|key| key.name == KEY_NAME) {
            Some(key) => Ok(ApiKey::new(key.key)),
            None => self.new_key(user).await,
        }
    }

    /// Every library, as `admin` (an admin's session) sees them.
    pub async fn shelves(&self, admin: &Session) -> Result<Vec<Shelf>, Error> {
        self.get(admin, "Library/libraries", &[]).await
    }

    /// Makes a library of `folder`, a directory where Kavita runs; its id.
    ///
    /// Kavita 0.9.1.4 takes any path and looks for nothing at it, and a
    /// second library of the same folder: what is not to be is for the
    /// caller to see first. It is one of books, the kind that names a file by
    /// its own name where that says no volume or chapter; comics are read in
    /// it all the same. What the files say of themselves is read
    /// (`enableMetadata`), an age rating among it; matching them with what is
    /// known outside the home is left off.
    pub async fn make_shelf(
        &self,
        admin: &Session,
        name: &str,
        folder: &str,
    ) -> Result<i64, Error> {
        let library = serde_json::json!({
            "name": name,
            "type": BOOKS,
            "folders": [folder],
            // Archives, EPUBs, PDFs and images.
            "fileGroupTypes": [1, 2, 3, 4],
            "excludePatterns": [],
            "enableMetadata": true,
            "metadataProvider": BOOKS_PROVIDER,
            "allowMetadataMatching": false,
            "allowScrobbling": false,
            "folderWatching": true,
            "includeInDashboard": true,
            "includeInSearch": true,
            "manageCollections": true,
            "manageReadingLists": true,
        });
        let made: LibraryId = self
            .post(admin, "Library/create", &[], &library)
            .await?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        Ok(made.id)
    }

    /// Whether Kavita, where it runs, has a directory at `folder`.
    pub async fn has_folder(&self, admin: &Session, folder: &str) -> Result<bool, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Folder {
            full_path: String,
        }
        // Of a path that is not there it lists what is beside it, so it is
        // asked for what is in the directory above.
        let above = match folder.rsplit_once('/') {
            Some((_, "")) | None => return Ok(folder == "/"),
            Some(("", _)) => "/",
            Some((above, _)) => above,
        };
        let beside: Vec<Folder> = self
            .get(admin, "Library/list", &[("path", above.to_owned())])
            .await?;
        Ok(beside.iter().any(|f| f.full_path == folder))
    }

    /// Asks Kavita to look through the folders of library `id`. While it
    /// looks through another's, it puts this off by three hours.
    pub async fn scan(&self, admin: &Session, id: i64) -> Result<(), Error> {
        let query = [("libraryId", id.to_string()), ("force", "false".into())];
        let nothing = serde_json::json!({});
        self.post(admin, "Library/scan", &query, &nothing)
            .await
            .map(drop)
    }

    /// The age ratings a series can be given, from the lowest: not the two
    /// Kavita has for one that no one has rated ([`UNRATED`]), nor any other
    /// it may list. As a limit, -1 means none to Kavita, and the rules do not
    /// open again with one they do not know.
    pub async fn ratings(&self, admin: &Session) -> Result<Vec<Rating>, Error> {
        let mut ratings: Vec<Rating> = self.get(admin, "Metadata/age-ratings", &[]).await?;
        ratings.retain(|r| (LOWEST..=MAX_AGE_RATING).contains(&r.value));
        ratings.sort_by_key(|r| r.value);
        Ok(ratings)
    }

    /// Gives `series` the age rating `rating`, and locks it, so that it stays
    /// when Kavita reads the files again.
    ///
    /// Kavita sets all it knows of a series at once, so what is not to change
    /// is sent back as it came. It is asked again after that, as in
    /// [`Kavita::give`].
    pub async fn rate(&self, admin: &Session, series: i64, rating: i32) -> Result<(), Error> {
        self.set_rating(admin, series, rating, |_| false).await
    }

    /// Makes `series`, which is [`PENDING`], one that no one has rated, for
    /// good. If someone has rated it by now, it keeps that.
    pub async fn unrate(&self, admin: &Session, series: i64) -> Result<(), Error> {
        let rated = |now: i64| now != i64::from(UNKNOWN) && now != i64::from(PENDING);
        self.set_rating(admin, series, UNKNOWN, rated).await
    }

    /// As [`Kavita::rate`], but not if the rating it has is one to `keep`.
    async fn set_rating(
        &self,
        admin: &Session,
        series: i64,
        rating: i32,
        keep: impl Fn(i64) -> bool,
    ) -> Result<(), Error> {
        for told in [false, true] {
            let query = [("seriesId", series.to_string())];
            let body = self.get_body(admin, "Series/metadata", &query).await?;
            // Nothing at all, for a series there is none of.
            if body.iter().all(u8::is_ascii_whitespace) {
                return Err(Error::NotFound);
            }
            let mut known: serde_json::Map<String, serde_json::Value> =
                serde_json::from_slice(&body)
                    .map_err(|e| Error::Unexpected(format!("what a series is: {e}")))?;
            let set = [
                ("ageRating", rating.into()),
                ("ageRatingLocked", true.into()),
            ];
            if set
                .iter()
                .all(|(key, value)| known.get(*key) == Some(value))
            {
                return Ok(());
            }
            let now = known.get("ageRating").and_then(serde_json::Value::as_i64);
            if now.is_some_and(&keep) {
                return Ok(());
            }
            if told {
                break;
            }
            known.extend(set.map(|(key, value)| (key.to_owned(), value)));
            let whole = serde_json::json!({ "seriesMetadata": known });
            self.post(admin, "Series/metadata", &[], &whole).await?;
        }
        Err(Error::Unexpected("it did not keep an age rating".into()))
    }

    /// Has Kavita send its makers no statistics.
    ///
    /// Kavita 0.9.1.4 tells them that it stops, each time any of its settings
    /// is changed while this is off: so nothing is sent back that is off
    /// already. All its settings are set at once, as a series' are.
    pub async fn stop_statistics(&self, admin: &Session) -> Result<Statistics, Error> {
        const KEY: &str = "allowStatCollection";
        type Settings = serde_json::Map<String, serde_json::Value>;
        let mut now: Settings = self.get(admin, "Settings", &[]).await?;
        match now.get(KEY).and_then(serde_json::Value::as_bool) {
            Some(false) => return Ok(Statistics::WereOff),
            Some(true) => {}
            None => return Ok(Statistics::Stay("its settings do not say whether it does")),
        }
        now.insert(KEY.into(), false.into());
        self.post(admin, "Settings", &[], &now).await?;
        let kept: Settings = self.get(admin, "Settings", &[]).await?;
        if kept.get(KEY) != Some(&false.into()) {
            return Ok(Statistics::Stay("it did not keep that they are off"));
        }
        Ok(Statistics::TurnedOff)
    }

    /// Deletes the user the bridge made for `name`, confirmed or not and
    /// whatever they are called now, with all Kavita keeps of them. Whether
    /// there was one.
    pub async fn remove_user(&self, admin: &Session, name: &str) -> Result<bool, Error> {
        let mark = marker(name);
        let mut failed = None;
        for told in [false, true] {
            let mut users: Vec<Member> = self
                .get(admin, "Users", &[("includePending", "true".into())])
                .await?;
            users.retain(|u| {
                let email = u.email.as_deref();
                email.is_some_and(|e| e.eq_ignore_ascii_case(&mark))
            });
            if users.is_empty() {
                return Ok(told);
            }
            if told {
                break;
            }
            for user in users {
                if let Err(e) = self.delete_member(admin, user).await {
                    failed = Some(e);
                }
            }
        }
        Err(failed.unwrap_or_else(|| Error::Unexpected("it did not delete a user".into())))
    }

    /// The ids of the libraries named, as `admin` (an admin's session)
    /// sees them, in the order named; or the first name Kavita has no
    /// library by.
    pub async fn library_ids(
        &self,
        admin: &Session,
        names: &[String],
    ) -> Result<Result<Vec<i64>, String>, Error> {
        let all = self.shelves(admin).await?;
        let mut ids = Vec::new();
        for name in names {
            match all.iter().find(|l| &l.name == name) {
                Some(l) => ids.push(l.id),
                None => return Ok(Err(name.clone())),
            }
        }
        Ok(Ok(ids))
    }

    /// Makes `name` a Kavita user who may read the libraries `access`
    /// names, under its age limit, with the role `Login` and a key named
    /// [`KEY_NAME`], as `admin` (an admin's session). Kavita is asked for
    /// the libraries' ids before the invitation; a name it has no library
    /// by makes nothing, though a left-over invitation is still cleared. `keep` is given the key before this returns, to
    /// write it down; if it fails, or any step after Kavita took the
    /// invitation does, the user is deleted again, so a later try starts
    /// clean.
    ///
    /// Kavita 0.9.1.4 makes a user by invitation, and answers the link,
    /// whose token confirms the user with a name and password of the
    /// bridge's choosing. The bridge invites the user at
    /// [`marker`]`(name)`, and the email stays that: it is how the bridge
    /// knows a user as one it made. It deletes no other user, and of its
    /// own only one still invited and never confirmed, or the one this
    /// call confirmed. One it made and confirmed before may hold a person's
    /// progress, or be read through another bridge, so it stays, and is
    /// [`MakeError::Left`]; any other user is [`MakeError::Taken`].
    pub async fn make_user(
        &self,
        admin: &Session,
        name: &str,
        access: &Access,
        keep: impl FnOnce(&ApiKey) -> Result<(), String>,
    ) -> Result<ApiKey, MakeError> {
        let mark = marker(name);
        let is =
            |n: &Option<String>, v: &str| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(v));
        for (member, pending) in self.members(admin).await.map_err(MakeError::Failed)? {
            if is(&member.email, &mark) && pending {
                // Invited by a bridge that stopped before confirming it.
                self.delete_member(admin, member)
                    .await
                    .map_err(MakeError::Failed)?;
            } else if is(&member.email, &mark) {
                return Err(MakeError::Left);
            } else if is(&member.username, name) || is(&member.email, name) {
                return Err(MakeError::Taken);
            }
        }
        // Asked after a left-over invitation is cleared, so a library gone
        // since does not keep that invitation, and its token, alive.
        let libraries = self
            .library_ids(admin, &access.libraries)
            .await
            .map_err(MakeError::Failed)?
            .map_err(MakeError::NoLibrary)?;
        let invite = serde_json::json!({
            "email": mark,
            "roles": ["Login"],
            "libraries": libraries,
            "ageRestriction": access.limit(),
        });
        let reply = match self.post(admin, "Account/invite", &[], &invite).await {
            Ok(reply) => reply,
            // Lost on the way: Kavita may or may not have taken it.
            Err(e @ Error::Unreachable(_)) => {
                return Err(self.undo(admin, name, &mark, false, e).await);
            }
            // A server's error: Kavita may have saved it before failing,
            // or something between may have failed after it did.
            Err(Error::Unexpected(status)) if status.starts_with('5') => {
                return Err(self
                    .undo(admin, name, &mark, false, Error::Unexpected(status))
                    .await);
            }
            // Refused: nothing of this call's was made, and the user
            // Kavita has at that address, if any, is not this call's.
            Err(e) => return Err(MakeError::Failed(e)),
        };
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Invited {
            email_link: String,
        }
        let token = match reply.json::<Invited>().await {
            Ok(invited) => invite_token(&invited.email_link)
                .ok_or_else(|| Error::Unexpected("an invitation with no token".into())),
            Err(e) => Err(Error::Unexpected(clean(e))),
        };
        let token = match token {
            Ok(token) => token,
            Err(e) => return Err(self.undo(admin, name, &mark, false, e).await),
        };
        // Once confirmation is asked, the user under `name` is this call's,
        // whatever comes back: only this call holds the token.
        let made = async {
            let user = self.confirm(name, &mark, &token).await?;
            let key = self.new_key(&user).await?;
            keep(&key).map_err(Error::Unexpected)?;
            Ok(key)
        }
        .await;
        match made {
            Ok(key) => Ok(key),
            Err(e) => Err(self.undo(admin, name, &mark, true, e).await),
        }
    }

    /// The email of the user `session` is for: [`marker`]`(name)` for the one
    /// the bridge made for `name`, and empty for a user who has none. An
    /// answer that does not say is an error, not a user with none.
    pub async fn email(&self, session: &Session) -> Result<String, Error> {
        #[derive(Deserialize)]
        struct Me {
            // Named here, so that leaving it out is not taken for `null`.
            #[serde(deserialize_with = "Option::deserialize")]
            email: Option<String>,
        }
        let me: Me = self.get(session, "Account", &[]).await?;
        Ok(me.email.unwrap_or_default())
    }

    /// Brings the user the bridge made for `name` in step with `access`, as
    /// `admin` (an admin's session): their libraries and their age limit,
    /// and nothing else of them. Whether it had to change them.
    ///
    /// Kavita is asked again once it was told, so this succeeds only when
    /// Kavita itself shows the user to have what `access` says. An admin of
    /// Kavita reads everything whatever they are given: one is left alone
    /// where `access` is an adult's, and is an error where it is not.
    pub async fn give(
        &self,
        admin: &Session,
        name: &str,
        access: &Access,
    ) -> Result<bool, GiveError> {
        let odd = |what: &str| GiveError::Failed(Error::Unexpected(what.into()));
        let mark = marker(name);
        let mut libraries = self
            .library_ids(admin, &access.libraries)
            .await
            .map_err(GiveError::Failed)?
            .map_err(GiveError::NoLibrary)?;
        libraries.sort_unstable();
        for told in [false, true] {
            let users: Vec<Member> = self
                .get(admin, "Users", &[("includePending", "false".into())])
                .await
                .map_err(GiveError::Failed)?;
            let user = users
                .into_iter()
                .find(|u| {
                    u.email
                        .as_deref()
                        .is_some_and(|e| e.eq_ignore_ascii_case(&mark))
                })
                .ok_or_else(|| odd("the user the bridge made is not in its list"))?;
            let (Some(id), Some(roles), Some(held), Some(limit), Some(provider)) = (
                user.id,
                user.roles,
                user.libraries,
                user.age_restriction,
                user.identity_provider,
            ) else {
                return Err(odd("a user without what they may read"));
            };
            if roles.iter().any(|role| role == ADMIN_ROLE) {
                return if access.adult() {
                    Ok(false)
                } else {
                    Err(GiveError::Admin)
                };
            }
            let mut held: Vec<i64> = held.into_iter().map(|library| library.id).collect();
            held.sort_unstable();
            if held == libraries && limit == access.limit() {
                return Ok(told);
            }
            if told {
                break;
            }
            // Kavita sets everything said here, so what is not to change is
            // said as it is.
            let update = serde_json::json!({
                "userId": id,
                "username": user.username,
                "email": user.email,
                "roles": roles,
                "identityProvider": provider,
                "libraries": libraries,
                "ageRestriction": access.limit(),
            });
            self.post(admin, "Account/update", &[], &update)
                .await
                .map_err(GiveError::Failed)?;
        }
        Err(odd("it did not keep a change to what a user may read"))
    }

    /// Takes away what a failed call made: the user invited at `mark` and
    /// never confirmed, and the one confirmed under `name` at `mark` if
    /// this call `confirmed` it. Says `failed` as the reason.
    async fn undo(
        &self,
        admin: &Session,
        name: &str,
        mark: &str,
        confirmed: bool,
        failed: Error,
    ) -> MakeError {
        let is =
            |n: &Option<String>, v: &str| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(v));
        let undone: Result<(), Error> = async {
            for (member, pending) in self.members(admin).await? {
                let ours = is(&member.email, mark)
                    && (pending || (confirmed && is(&member.username, name)));
                if ours {
                    self.delete_member(admin, member).await?;
                }
            }
            Ok(())
        }
        .await;
        if let Err(undo) = undone {
            eprintln!(
                "kuri-pub-library: making {name} failed ({failed}), and so did deleting \
                 the half-made user ({undo})"
            );
        }
        MakeError::Failed(failed)
    }

    /// Every user, pending ones too, as `admin` sees them, each with
    /// whether they are still only invited. The pending ones are read
    /// first: one confirmed between the two reads is then seen confirmed.
    async fn members(&self, admin: &Session) -> Result<Vec<(Member, bool)>, Error> {
        let all: Vec<Member> = self
            .get(admin, "Users", &[("includePending", "true".into())])
            .await?;
        let confirmed: Vec<Member> = self
            .get(admin, "Users", &[("includePending", "false".into())])
            .await?;
        Ok(all
            .into_iter()
            .map(|m| {
                // By name alone: a confirmed user's email may change
                // between the reads, and their name is then still theirs.
                let pending = !confirmed.iter().any(|c| match (&c.username, &m.username) {
                    // As Kavita knows a name: in any case.
                    (Some(c), Some(m)) => c.eq_ignore_ascii_case(m),
                    _ => false,
                });
                (m, pending)
            })
            .collect())
    }

    /// Deletes `member`, as `admin`.
    async fn delete_member(&self, admin: &Session, member: Member) -> Result<(), Error> {
        let username = member
            .username
            .ok_or_else(|| Error::Unexpected("a user with no name".into()))?;
        self.delete_user(admin, &username).await
    }

    /// Confirms the user invited at `mark` under `name`; their token. Their
    /// password no one is told: the person never signs in to Kavita
    /// themselves, and an admin who wants them to resets it there.
    async fn confirm(&self, name: &str, mark: &str, token: &str) -> Result<String, Error> {
        let reply = self
            .http
            .post(self.url("Account/confirm-email"))
            .json(&serde_json::json!({
                "email": mark,
                "username": name,
                "token": token,
                "password": Password::new()?.secret(),
            }))
            .send()
            .await
            .map_err(unreachable)?;
        let user: SignedIn = checked(reply)?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        Ok(user.token)
    }

    /// A new key named [`KEY_NAME`] for the user whose token `user` is.
    async fn new_key(&self, user: &str) -> Result<ApiKey, Error> {
        #[derive(Deserialize)]
        struct Made {
            key: String,
        }
        let reply = self
            .http
            .post(self.url("Account/create-auth-key"))
            .bearer_auth(user)
            .json(&serde_json::json!({ "name": KEY_NAME, "keyLength": 32 }))
            .send()
            .await
            .map_err(unreachable)?;
        let made: Made = checked(reply)?
            .json()
            .await
            .map_err(|e| Error::Unexpected(clean(e)))?;
        // Whether it can be written down is for `keep` to say.
        Ok(ApiKey::new(made.key))
    }

    /// Deletes the user `name`, as `admin`.
    async fn delete_user(&self, admin: &Session, name: &str) -> Result<(), Error> {
        let url = self.url("Users/delete-user");
        self.send(admin, |token| {
            self.http
                .delete(&url)
                .query(&[("username", name)])
                .bearer_auth(token)
        })
        .await
        .map(drop)
    }

    /// The version of Kavita, as `session` is told it.
    pub async fn version(&self, session: &Session) -> Result<String, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Info {
            kavita_version: String,
        }
        let info: Info = self.get(session, "Server/server-info-slim", &[]).await?;
        Ok(info.kavita_version)
    }

    /// `GET path?query&apiKey=…`, for the calls that take only the key,
    /// streamed into `to`. At most `limit` bytes; the size written.
    pub async fn download(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
        to: &Path,
        limit: u64,
    ) -> Result<u64, Error> {
        let reply = self.keyed(session, path, query).await?;
        // Made at once, not on the blocking pool: a request given up after
        // this line finds the file there to remove, and none appears later.
        let mut file = std::fs::File::create(to)
            .map(tokio::fs::File::from_std)
            .map_err(|e| Error::Unexpected(format!("keeping the download: {e}")))?;
        let mut written = 0u64;
        let mut body = reply.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(unreachable)?;
            written += chunk.len() as u64;
            if written > limit {
                return Err(Error::Unexpected(format!("a file over {limit} bytes")));
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| Error::Unexpected(format!("keeping the download: {e}")))?;
        }
        file.flush()
            .await
            .map_err(|e| Error::Unexpected(format!("keeping the download: {e}")))?;
        Ok(written)
    }

    /// `GET path?query&apiKey=…`, for the calls that take only the key, read
    /// whole: at most `limit` bytes.
    pub async fn bytes(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
        limit: u64,
    ) -> Result<Vec<u8>, Error> {
        let reply = self.keyed(session, path, query).await?;
        let mut out = Vec::new();
        let mut body = reply.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(unreachable)?;
            if (out.len() + chunk.len()) as u64 > limit {
                return Err(Error::Unexpected(format!("an image over {limit} bytes")));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// `GET path?query&apiKey=…` by range, for the calls that take only the
    /// key: the bytes and the whole file's size. Only an answer of exactly
    /// the range asked for is taken; any other, a whole file included, is
    /// an error, so that a server that does not answer by range is never
    /// read whole here.
    pub async fn range(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
        want: crate::range::Want,
    ) -> Result<crate::range::Got, Error> {
        use crate::range::{Got, Want};
        let header = match want {
            Want::Bytes(start, end) if end > start => format!("bytes={start}-{}", end - 1),
            Want::Last(n) if n > 0 => format!("bytes=-{n}"),
            _ => return Err(Error::Unexpected("an empty range".into())),
        };
        let reply = self
            .http
            .get(self.url(path))
            .query(query)
            .query(&[("apiKey", session.key.0.as_str())])
            .timeout(FILE)
            .header(reqwest::header::RANGE, header)
            .send()
            .await
            .map_err(unreachable)?;
        let reply = checked(reply)?;
        if reply.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(Error::Unexpected(format!("{} to a range", reply.status())));
        }
        let (first, last, total) = reply
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(content_range)
            .ok_or_else(|| Error::Unexpected("no usable Content-Range".into()))?;
        let fits = match want {
            Want::Bytes(start, end) => first == start && last + 1 == end,
            Want::Last(n) => last + 1 == total && last + 1 - first == n.min(total),
        };
        if !fits {
            return Err(Error::Unexpected("another range than asked for".into()));
        }
        let expected = last + 1 - first;
        let mut bytes = Vec::new();
        let mut body = reply.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(unreachable)?;
            if (bytes.len() + chunk.len()) as u64 > expected {
                return Err(Error::Unexpected("more bytes than the range".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() as u64 != expected {
            return Err(Error::Unexpected("fewer bytes than the range".into()));
        }
        Ok(Got { bytes, total })
    }

    async fn keyed(
        &self,
        session: &Session,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<reqwest::Response, Error> {
        let reply = self
            .http
            .get(self.url(path))
            .query(query)
            .query(&[("apiKey", session.key.0.as_str())])
            .timeout(FILE)
            .send()
            .await
            .map_err(unreachable)?;
        checked(reply)
    }
}

/// What asks Kavita, and gives up on what takes longer than `call`.
fn client(call: Duration) -> Result<reqwest::Client, String> {
    // Kavita has no reason to send the bridge elsewhere, and a request for a
    // file carries a person's key in its address: follow nothing.
    reqwest::Client::builder()
        .timeout(call)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(clean)
}

/// A reply whose status says it succeeded; the others as [`Error`]s.
fn checked(reply: reqwest::Response) -> Result<reqwest::Response, Error> {
    let status = reply.status();
    match status {
        s if s.is_success() => Ok(reply),
        reqwest::StatusCode::NOT_FOUND => Err(Error::NotFound),
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => Err(Error::Refused),
        s => Err(Error::Unexpected(s.to_string())),
    }
}

/// `bytes FIRST-LAST/TOTAL`, as numbers, in order.
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (span, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let (first, last, total) = (
        first.trim().parse::<u64>().ok()?,
        last.trim().parse::<u64>().ok()?,
        total.trim().parse::<u64>().ok()?,
    );
    (first <= last && last < total).then_some((first, last, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_content_range_is_read_only_in_order_and_within_its_file() {
        assert_eq!(content_range("bytes 0-98/99"), Some((0, 98, 99)));
        assert_eq!(content_range("bytes 5-5/99"), Some((5, 5, 99)));
        assert_eq!(content_range("bytes 0-99/99"), None, "past the end");
        assert_eq!(content_range("bytes 5-3/99"), None, "backwards");
        assert_eq!(content_range("bytes */99"), None);
        assert_eq!(content_range("bytes 0-9/*"), None);
    }
}
