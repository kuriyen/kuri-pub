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

/// The Kavita version the bridge is tested with. Kavita's API is not
/// promised stable between its releases.
pub const TESTED_VERSION: &str = "0.9.1.4";

/// How the bridge names itself to `Plugin/authenticate`.
const PLUGIN: &str = "pub-library";

/// The longest a call to Kavita may take, a whole file included.
const TIMEOUT: Duration = Duration::from_secs(600);

/// A person's Kavita API key. It is never shown: not by `Debug`, and it has
/// no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// A key as Kavita gave it.
    pub fn new(key: impl Into<String>) -> ApiKey {
        ApiKey(key.into())
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(…)")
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
        // Kavita has no reason to send the bridge elsewhere, and a request
        // for a file carries a person's key in its address: follow nothing.
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(clean)?;
        Ok(Kavita { base, http })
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
            .send()
            .await
            .map_err(unreachable)?;
        checked(reply)
    }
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
