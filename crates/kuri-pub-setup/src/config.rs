//! Setup's configuration: one TOML file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-setup"       # its keys, and what it knows
//! gateway = "/var/lib/kuri-link-gateway"  # where the home's gateway keeps its state
//! apps = ["app/kuri-pub"]                 # what the builder may change; none without one
//!
//! [pages]                                 # where browsers open each page
//! setup = ["https://setup.example"]
//! page = ["https://pub.example"]
//! preview = ["https://preview.example"]
//! ```
//!
//! Setup runs on the gateway's machine and as its user: `gateway` holds the
//! socket it brings the gateway up to date through, and pairs itself with.
//! Each page is its own list of addresses, the first the one a ticket's link
//! opens; a role whose list is empty pairs nothing. No two pages share an
//! address, or a ticket for one would open the other.
//!
//! Who lives in the home and what each may use is not here. The owner says
//! that, and it is in the household's log.
//!
//! A relative path is taken from the file's own directory; a key the file
//! does not know is refused.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kuri_link::WebOrigin;
use kuri_pub::build::app_for;
use kuri_pub::{Kind, Name};
use serde::Deserialize;

use crate::contract::Pages;

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    state: PathBuf,
    gateway: PathBuf,
    #[serde(default)]
    apps: Vec<String>,
    #[serde(default)]
    pages: Pages,
}

/// The configuration, as read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Where setup keeps everything of its own.
    pub state: PathBuf,
    /// Where the home's gateway keeps its state.
    pub gateway: PathBuf,
    /// The builder's Kuri Link apps, one for each app it may change.
    pub apps: Vec<String>,
    /// Where each page is opened.
    pub pages: Pages,
}

/// `text` as an origin in the form a browser writes one: `https`, or plain
/// `http` for this machine alone, since a link carries a ticket.
fn origin(text: &str) -> Result<String, String> {
    let origin = WebOrigin::new(text).map_err(|e| e.to_string())?;
    let origin = origin.as_str();
    let here = ["http://localhost", "http://127.0.0.1"].iter().any(|own| {
        let rest = origin.strip_prefix(own);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    });
    if here || origin.starts_with("https://") {
        Ok(origin.to_owned())
    } else {
        Err(format!("{origin} is not https"))
    }
}

/// An app the builder may change, `KIND/NAME`, by the Kuri Link app it is
/// changed through.
fn app(text: &str) -> Result<String, String> {
    let read = text
        .split_once('/')
        .and_then(|(kind, name)| Some((Kind::new(kind).ok()?, Name::new(name).ok()?)));
    let (kind, name) = read.ok_or_else(|| format!("{text:?} is not KIND/NAME"))?;
    app_for(&kind, &name).ok_or_else(|| format!("{text:?} is too long to be changed"))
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
        let apps: Result<Vec<String>, String> = written.apps.iter().map(|a| app(a)).collect();
        let mut pages = written.pages;
        let mut seen = BTreeSet::new();
        for page in [&mut pages.setup, &mut pages.page, &mut pages.preview] {
            for address in page {
                *address = origin(address).map_err(|e| at(&format!("pages: {e}")))?;
                if !seen.insert(address.clone()) {
                    return Err(at(&format!("pages: {address} is there twice")));
                }
            }
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        Ok(Config {
            state: dir.join(written.state),
            gateway: dir.join(written.gateway),
            apps: apps.map_err(|e| at(&format!("apps: {e}")))?,
            pages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = r#"
        state = "s"
        gateway = "/run/gateway"
        apps = ["app/kuri-pub"]
        [pages]
        setup = ["https://Setup.example:443/", "http://localhost:8093"]
        page = ["https://pub.example"]
    "#;

    fn read(text: &str) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.toml");
        std::fs::write(&path, text).unwrap();
        let read = Config::read(&path);
        if let Ok(config) = &read {
            assert_eq!(config.state, dir.path().join("s"));
        }
        read
    }

    #[test]
    fn a_whole_file_is_read() {
        let config = read(WHOLE).unwrap();
        assert_eq!(config.gateway, Path::new("/run/gateway"));
        assert_eq!(config.apps, ["pub-build:app:kuri-pub"]);
        let setup = ["https://setup.example", "http://localhost:8093"];
        assert_eq!(config.pages.setup, setup);
        assert_eq!(config.pages.page, ["https://pub.example"]);
        assert!(config.pages.preview.is_empty());
        let least = read("state = \"s\"\ngateway = \"g\"\n").unwrap();
        assert!(least.apps.is_empty() && least.pages == Pages::default());
    }

    #[test]
    fn what_would_pair_the_wrong_page_is_refused() {
        for (from, to) in [
            ("https://pub.example", "http://pub.example"),
            ("https://pub.example", "https://pub.example/page"),
            ("https://pub.example", "https://pub.example --all-apps"),
            // The setup page's own address.
            ("https://pub.example", "https://setup.example"),
            ("page =", "pages ="),
            ("\"app/kuri-pub\"", "\"kuri-pub\""),
            ("state", "stat"),
        ] {
            assert!(read(&WHOLE.replacen(from, to, 1)).is_err(), "{to}");
        }
    }
}
