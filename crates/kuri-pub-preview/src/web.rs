//! What a browser gets: the page that opens a link, and then the files of
//! the one candidate its session shows.
//!
//! A candidate is an untrusted page, so every answer carries the policy that
//! keeps it in: it may run its own files and connect to the home's relay,
//! and nowhere else. The policy is a header, since a `<meta>` is in the part
//! the agent writes. It may also register no service worker, which would
//! stay in the browser and answer for the candidates after it.
//!
//! The server stands behind the home's web server, which holds the
//! certificate: it speaks HTTP/1.1 and no TLS.

use std::convert::Infallible;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use kuri_pub::Manifest;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use crate::service::{INDEX, Previewer};
use crate::session::SESSION;

/// Where a link is opened. Every path under `/.kuri/` is the previewer's
/// own, whatever files a candidate has there.
pub const OPEN: &str = "/.kuri/open";

/// The session's cookie. A browser takes a name that starts so only from
/// this host itself, over TLS, for every path.
pub const COOKIE: &str = "__Host-kuri-preview";

/// The most connections at once.
const CONNECTIONS: usize = 256;

/// How long a request's head may take to come.
const HEAD: Duration = Duration::from_secs(10);

/// How often what is over is forgotten.
const SWEEP: Duration = Duration::from_secs(60);

const CHUNK: usize = 64 * 1024;

type Body = BoxBody<Bytes, io::Error>;

/// Answers browsers on `listener` for as long as it is polled.
pub async fn serve(previewer: Previewer, listener: TcpListener) {
    let room = Arc::new(Semaphore::new(CONNECTIONS));
    let mut sweep = tokio::time::interval(SWEEP);
    loop {
        let (stream, permit) = tokio::select! {
            _ = sweep.tick() => {
                previewer.sweep();
                continue;
            }
            taken = async {
                let permit = room.clone().acquire_owned().await.expect("never closed");
                (listener.accept().await, permit)
            } => match taken {
                (Ok((stream, _)), permit) => (stream, permit),
                (Err(_), _) => {
                    // Out of file descriptors, say: not a reason to stop.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let previewer = previewer.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let answer = service_fn(move |request| {
                let previewer = previewer.clone();
                async move { Ok::<_, Infallible>(previewer.answer(request).await) }
            });
            // An error is a browser that left or did not speak HTTP.
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEAD)
                .serve_connection(TokioIo::new(stream), answer)
                .await;
        });
    }
}

fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed()
}

fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    of_type(status, "text/plain; charset=utf-8", text)
}

fn of_type(status: StatusCode, kind: &'static str, text: &'static str) -> Response<Body> {
    let mut response = Response::new(full(text));
    *response.status_mut() = status;
    let kind = HeaderValue::from_static(kind);
    response.headers_mut().insert(header::CONTENT_TYPE, kind);
    response
}

/// The type a browser is told a file has, by its name. A page's scripts and
/// WebAssembly run only when it is the right one.
fn type_of(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map_or("", |(_, ext)| ext);
    match ext.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

/// The path of a URL as a manifest writes it; `None` for one that no
/// manifest could hold.
fn path_of(url: &str) -> Option<String> {
    let mut bytes = url.strip_prefix('/')?.bytes();
    let mut path = Vec::new();
    while let Some(b) = bytes.next() {
        path.push(match b {
            b'%' => {
                let mut digit = || (bytes.next()? as char).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            b => b,
        });
    }
    let path = String::from_utf8(path).ok()?;
    Some(match path.as_str() {
        "" => INDEX.to_owned(),
        _ => path,
    })
}

/// The one value of the header `name`; `None` for none, several, or one
/// that is not text.
fn one(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    }
}

/// The session a request's cookie names.
fn session_of(headers: &HeaderMap) -> Option<&str> {
    let cookies = headers.get_all(header::COOKIE).iter();
    cookies
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

impl Previewer {
    async fn answer(&self, request: Request<Incoming>) -> Response<Body> {
        let head = request.method() == Method::HEAD;
        let mut response = self.route(request).await;
        if head {
            *response.body_mut() = full("");
        }
        self.guard(response.headers_mut());
        response
    }

    /// The headers every answer has.
    fn guard(&self, headers: &mut HeaderMap) {
        let relay = &self.inner.settings.relay;
        // Kuri Link's relay is spoken to over HTTP and WebSocket.
        let socket = relay.replacen("http", "ws", 1);
        // Inline styles are Flutter's; an agent could write the same ones in
        // a file. `webrtc` is for the browsers that know it.
        let policy = format!(
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
             style-src 'self' 'unsafe-inline'; img-src 'self'; font-src 'self'; \
             connect-src 'self' {relay} {socket}; worker-src 'none'; base-uri 'self'; \
             form-action 'none'; frame-ancestors 'none'; webrtc 'block'"
        );
        let policy = HeaderValue::from_str(&policy).expect("the configuration checked the relay");
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        for (name, value) in [
            // Nothing of a candidate outlives its session in a browser.
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-resource-policy", "same-origin"),
            ("x-robots-tag", "noindex"),
            (
                "permissions-policy",
                "camera=(), microphone=(), geolocation=(), display-capture=()",
            ),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
    }

    async fn route(&self, request: Request<Incoming>) -> Response<Body> {
        let (method, path) = (request.method().clone(), request.uri().path().to_owned());
        let url = &self.inner.settings.url;
        let host = one(request.headers(), header::HOST);
        // Another name for this address, one an attacker's DNS points here
        // say, is another site to a browser.
        if !host.is_some_and(|h| url.split_once("://").is_some_and(|(_, own)| own == h)) {
            return plain(StatusCode::MISDIRECTED_REQUEST, "not this site\n");
        }
        if method == Method::POST && path == OPEN {
            return self.open(request).await;
        }
        if method != Method::GET && method != Method::HEAD {
            return plain(StatusCode::METHOD_NOT_ALLOWED, "not here\n");
        }
        if request.headers().contains_key("service-worker") {
            return plain(StatusCode::FORBIDDEN, "no service workers here\n");
        }
        let ok = StatusCode::OK;
        match path.as_str() {
            OPEN => {
                let page = include_str!("page/open.html");
                return of_type(ok, type_of("open.html"), page);
            }
            "/.kuri/open.js" => return of_type(ok, type_of(&path), include_str!("page/open.js")),
            "/.kuri/open.css" => return of_type(ok, type_of(&path), include_str!("page/open.css")),
            // What app this is, and what is served, are for a page in use
            // (the Kuri app's app/README.md): without them a page offers no changes.
            _ if path.starts_with("/.kuri/") => {
                return plain(StatusCode::NOT_FOUND, "nothing here\n");
            }
            _ => {}
        }
        let shows = session_of(request.headers())
            .and_then(|session| self.inner.sessions().shows(session, Instant::now()));
        let Some(shows) = shows else {
            return plain(
                StatusCode::FORBIDDEN,
                "Nothing to show here. Ask pub for a link to the version you want to see.\n",
            );
        };
        self.file(&shows, &path).await
    }

    /// Opens a link: the secret is the body, and comes back as a session's
    /// cookie.
    async fn open(&self, request: Request<Incoming>) -> Response<Body> {
        let origin = one(request.headers(), header::ORIGIN);
        if origin != Some(self.inner.settings.url.as_str()) {
            return plain(StatusCode::BAD_REQUEST, "from another site\n");
        }
        let body = Limited::new(request.into_body(), 256).collect().await;
        let link = body
            .ok()
            .and_then(|b| String::from_utf8(b.to_bytes().into()).ok());
        let Some(link) = link else {
            return plain(StatusCode::BAD_REQUEST, "not a link\n");
        };
        let opened = self.inner.sessions().open(&link, Instant::now());
        match opened {
            Ok(Some(session)) => {
                let cookie = format!(
                    "{COOKIE}={session}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={}",
                    SESSION.as_secs()
                );
                let mut response = plain(StatusCode::OK, "opened\n");
                let cookie = HeaderValue::from_str(&cookie).expect("hex and constants");
                response.headers_mut().insert(header::SET_COOKIE, cookie);
                response
            }
            Ok(None) => plain(StatusCode::FORBIDDEN, "used, or too old\n"),
            Err(_) => plain(StatusCode::INTERNAL_SERVER_ERROR, "not now\n"),
        }
    }

    async fn file(&self, shows: &Manifest, url: &str) -> Response<Body> {
        let path = path_of(url);
        let found = path.and_then(|path| shows.files().iter().find(|f| f.path == path));
        let Some(found) = found else {
            return plain(StatusCode::NOT_FOUND, "no such file\n");
        };
        let (files, depot) = (&self.inner.files, self.inner.depot());
        let file = match files.open(depot, &found.digest, found.size).await {
            Ok(file) => file,
            Err(fault) => {
                eprintln!("{} of {}: {fault}", found.path, shows.version());
                return plain(StatusCode::BAD_GATEWAY, "pub did not give this file\n");
            }
        };
        let chunks = stream::try_unfold(file, |mut file| async move {
            let mut chunk = Vec::with_capacity(CHUNK);
            let got = (&mut file)
                .take(CHUNK as u64)
                .read_to_end(&mut chunk)
                .await?;
            Ok((got > 0).then(|| (Frame::data(Bytes::from(chunk)), file)))
        });
        let mut response = Response::new(BodyExt::boxed(StreamBody::new(chunks)));
        let kind = HeaderValue::from_static(type_of(&found.path));
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, kind);
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(found.size));
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_urls_path_is_a_manifests() {
        assert_eq!(path_of("/").as_deref(), Some("index.html"));
        assert_eq!(path_of("/a/b%20c.js").as_deref(), Some("a/b c.js"));
        assert_eq!(path_of("/%E6%9C%AC").as_deref(), Some("本"));
        for bad in ["", "a", "/%", "/%4", "/%zz", "/%ff"] {
            assert_eq!(path_of(bad), None, "{bad}");
        }
    }
}
