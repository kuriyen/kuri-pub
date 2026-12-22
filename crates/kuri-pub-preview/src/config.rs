//! The previewer's configuration: one TOML file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-preview"  # keys, addresses and files being shown
//! listen = "127.0.0.1:8090"            # where the home's web server finds it
//! url = "https://preview.example"      # where browsers open it
//! relay = "https://relay.example"      # the home's relay
//! apps = ["app/kuri-pub"]              # the pages it shows candidates for
//! ```
//!
//! `url` must be a host of its own: a candidate served beside the page in
//! use, or beside the setup page, could read what those keep in the browser.
//! Browsers keep its session only over `https`, or on the machine itself.
//!
//! A relative `state` is taken from the file's own directory; a key the file
//! does not know is refused. What is under `state` is
//! [`kuri_pub_client::resident`]'s, and `files/`, emptied at start.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use kuri_pub::{Kind, Name};
use serde::Deserialize;

use crate::service::Settings;

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    listen: SocketAddr,
    url: String,
    relay: String,
    apps: Vec<String>,
}

/// The configuration, as read and checked.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the previewer keeps everything of its own.
    pub state: PathBuf,
    /// What it serves, and where.
    pub settings: Settings,
}

/// `text` as an origin, `https://HOST` or `https://HOST:PORT`, in the form a
/// browser writes one. Plain `http` only for this machine.
fn origin(text: &str) -> Result<String, String> {
    let text = text.strip_suffix('/').unwrap_or(text).to_ascii_lowercase();
    let bad = |why: &str| Err(format!("{text:?} {why}"));
    let (scheme, host) = text.split_once("://").unwrap_or(("", &text));
    // A policy is made of this, so nothing that could end a word of one.
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    if host.is_empty() || !host.chars().all(plain) {
        return bad("is not https://HOST");
    }
    let here = ["localhost", "127.0.0.1"]
        .iter()
        .any(|own| host == *own || host.strip_prefix(own).is_some_and(|p| p.starts_with(':')));
    match scheme {
        "https" => Ok(text),
        "http" if here => Ok(text),
        _ => bad("is not https"),
    }
}

impl Config {
    /// Reads `path`.
    pub fn read(path: &Path) -> Result<Config, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let size = std::fs::metadata(path).map_err(|e| at(&e))?.len();
        if size > MAX_CONFIG {
            return Err(at(&format!("over {MAX_CONFIG} bytes")));
        }
        let text = std::fs::read_to_string(path).map_err(|e| at(&e))?;
        let written: Written = toml::from_str(&text).map_err(|e| at(&e))?;
        let mut apps = Vec::new();
        for app in &written.apps {
            let read = app
                .split_once('/')
                .and_then(|(kind, name)| Some((Kind::new(kind).ok()?, Name::new(name).ok()?)));
            apps.push(read.ok_or_else(|| at(&format!("apps: {app:?} is not KIND/NAME")))?);
        }
        if apps.is_empty() {
            return Err(at(&"apps names none: there is nothing to show"));
        }
        Ok(Config {
            state: path.parent().unwrap_or(Path::new(".")).join(written.state),
            settings: Settings {
                listen: written.listen,
                url: origin(&written.url).map_err(|e| at(&format!("url: {e}")))?,
                relay: origin(&written.relay).map_err(|e| at(&format!("relay: {e}")))?,
                apps,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = "state = \"s\"\nlisten = \"127.0.0.1:0\"\nurl = \"https://Preview.example/\"\n\
                         relay = \"https://relay.example:8443\"\napps = [\"app/kuri-pub\"]\n";

    fn read(text: &str) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preview.toml");
        std::fs::write(&path, text).unwrap();
        let read = Config::read(&path);
        if let Ok(config) = &read {
            assert_eq!(config.state, dir.path().join("s"));
        }
        read
    }

    #[test]
    fn a_whole_file_is_read() {
        let settings = read(WHOLE).unwrap().settings;
        assert_eq!(settings.url, "https://preview.example");
        assert_eq!(settings.relay, "https://relay.example:8443");
        assert_eq!(settings.apps[0].1.as_str(), "kuri-pub");
    }

    #[test]
    fn what_would_not_hold_a_candidate_is_refused() {
        for (from, to) in [
            ("https://Preview.example/", "http://preview.example"),
            ("https://Preview.example/", "https://preview.example/page"),
            ("https://Preview.example/", "http://localhost.example"),
            ("https://Preview.example/", "https://"),
            ("https://relay.example:8443", "https://relay.example *"),
            ("https://relay.example:8443", "https://a;script-src"),
            ("[\"app/kuri-pub\"]", "[]"),
            ("[\"app/kuri-pub\"]", "[\"kuri-pub\"]"),
            ("state", "stat"),
        ] {
            assert!(read(&WHOLE.replacen(from, to, 1)).is_err(), "{to}");
        }
        for here in ["http://localhost:8090", "http://127.0.0.1:8090"] {
            assert!(read(&WHOLE.replace("https://Preview.example/", here)).is_ok());
        }
    }
}
