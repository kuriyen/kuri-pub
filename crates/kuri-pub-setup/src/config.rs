//! Setup's configuration: one TOML file.
//!
//! ```toml
//! state = "/var/lib/kuri-pub-setup"       # its keys, and what it knows
//! gateway = "/var/lib/kuri-link-gateway"  # where the home's gateway keeps its state
//! apps = ["app/kuri-pub"]                 # what the builder may change; none without one
//! files = ["pub"]                         # what `kuri-pub-files` runs where the files are; none without it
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
//! opens; a role whose list is empty pairs nothing.
//!
//! Each page has a host name of its own: setup does not start with two at
//! one. The browser and the gateway tell pages apart by their addresses, but
//! a browser sends the cookies of a host name to each of its ports, so
//! another port is not enough. To try the pages on one machine, each can
//! have a name under `localhost`, such as `http://setup.localhost:8093`.
//!
//! `files` names the services that setup has the program where the files are
//! start and stop (`docs/files.md`): `pub`, whose program there is the depot.
//! Every other service, and `pub` where it is not named, is started by hand.
//! That includes a home without that program, which names none.
//!
//! Who lives in the home and what each may use is not here. The owner says
//! that, and it is in the household's log.
//!
//! A relative path is taken from the file's own directory; a key the file
//! does not know is refused.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kuri_link::WebOrigin;
use kuri_pub::build::app_for;
use kuri_pub::setup::Pages;
use kuri_pub::{Kind, Name};
use serde::Deserialize;

use crate::catalog::Catalog;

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
    files: Vec<String>,
    #[serde(default)]
    pages: Addresses,
}

/// [`Pages`], as the file has them.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Addresses {
    setup: Vec<String>,
    page: Vec<String>,
    preview: Vec<String>,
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
    /// The services that run where the files are, started by setup.
    pub files: Vec<String>,
    /// Where each page is opened.
    pub pages: Pages,
}

impl Config {
    /// The services this home can run.
    pub fn catalog(&self) -> Result<Catalog, String> {
        let catalog = Catalog::new(self.apps.iter().cloned());
        catalog.running_there(self.files.iter().cloned())
    }
}

/// `text` as an origin in the form a browser writes one: `https`, or plain
/// `http` for this machine alone, since a link carries a ticket.
fn origin(text: &str) -> Result<String, String> {
    let origin = WebOrigin::new(text).map_err(|e| e.to_string())?;
    let origin = origin.as_str();
    let host = host(origin);
    let here = host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1";
    if here || origin.starts_with("https://") {
        Ok(origin.to_owned())
    } else {
        Err(format!("{origin} is not https"))
    }
}

/// The host of `origin`, whatever its scheme and port. A final dot makes no
/// other host of it.
fn host(origin: &str) -> &str {
    let (_, rest) = origin.split_once("://").unwrap_or(("", origin));
    // An IPv6 address has colons of its own, in brackets.
    let end = match rest.find(']') {
        Some(bracket) => bracket + 1,
        None => rest.find(':').unwrap_or(rest.len()),
    };
    rest[..end].trim_end_matches('.')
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
        let Addresses {
            setup,
            page,
            preview,
        } = written.pages;
        let mut pages = Pages {
            setup,
            page,
            preview,
        };
        let mut hosts = BTreeMap::new();
        for (page, addresses) in [
            ("setup", &mut pages.setup),
            ("page", &mut pages.page),
            ("preview", &mut pages.preview),
        ] {
            for address in addresses {
                *address = origin(address).map_err(|e| at(&format!("pages: {e}")))?;
                let host = host(address).to_owned();
                let other = *hosts.entry(host.clone()).or_insert(page);
                if other != page {
                    return Err(at(&format!(
                        "pages: {other} and {page} are both at {host}, and each needs a host name of its own"
                    )));
                }
            }
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        let config = Config {
            state: dir.join(written.state),
            gateway: dir.join(written.gateway),
            apps: apps.map_err(|e| at(&format!("apps: {e}")))?,
            files: written.files,
            pages,
        };
        config.catalog().map_err(|e| at(&format!("files: {e}")))?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = r#"
        state = "s"
        gateway = "/run/gateway"
        apps = ["app/kuri-pub"]
        files = ["pub"]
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
        assert!(config.catalog().unwrap().is_there("pub"));
        let setup = ["https://setup.example", "http://localhost:8093"];
        assert_eq!(config.pages.setup, setup);
        assert_eq!(config.pages.page, ["https://pub.example"]);
        assert!(config.pages.preview.is_empty());
        let least = read("state = \"s\"\ngateway = \"g\"\n").unwrap();
        assert!(least.apps.is_empty() && least.pages == Pages::default());
        assert_eq!(least.catalog().unwrap().there().count(), 0);
    }

    #[test]
    fn a_file_that_is_no_configuration_is_not_read_whole() {
        let long = |bytes: u64| {
            let rest = usize::try_from(bytes).unwrap() - WHOLE.len() - 2;
            format!("{WHOLE}#{}\n", "x".repeat(rest))
        };
        assert!(read(&long(MAX_CONFIG)).is_ok());
        assert!(
            read(&long(MAX_CONFIG + 1))
                .unwrap_err()
                .contains("over 65536 bytes")
        );
    }

    /// Another port of a name is the same host to a browser's cookies.
    #[test]
    fn each_page_has_a_host_name_of_its_own() {
        let page = "https://pub.example";
        for same in [
            "https://setup.example:8443",
            "https://setup.example.",
            "http://localhost:8094",
        ] {
            let why = read(&WHOLE.replacen(page, same, 1)).unwrap_err();
            assert!(why.contains("setup and page are both at "), "{why}");
        }
        let preview = format!("{WHOLE}\npreview = [\"https://pub.example:8443\"]");
        let why = read(&preview).unwrap_err();
        assert!(why.contains("page and preview are both at pub.example"));
        for own in ["http://pub.localhost:8093", "https://[::1]:8093"] {
            let config = read(&WHOLE.replacen(page, own, 1)).unwrap();
            assert_eq!(config.pages.page, [own]);
        }
        // One page may be at more than one port of its name.
        let twice = "https://pub.example\", \"https://pub.example:8443";
        assert!(read(&WHOLE.replacen(page, twice, 1)).is_ok());
        assert_eq!(host("https://[fe80::1]:8443"), "[fe80::1]");
    }

    #[test]
    fn what_would_pair_the_wrong_page_is_refused() {
        for (from, to) in [
            ("https://pub.example", "http://pub.example"),
            ("https://pub.example", "http://localhost.example"),
            ("https://pub.example", "https://pub.example/page"),
            ("https://pub.example", "https://pub.example --all-apps"),
            // The setup page's own address.
            ("https://pub.example", "https://setup.example"),
            ("page =", "pages ="),
            ("\"app/kuri-pub\"", "\"kuri-pub\""),
            ("state", "stat"),
            // Nothing that can run there.
            ("\"pub\"", "\"library\""),
            ("\"pub\"", "\"depot\""),
            // A key it does not know, such as one of a newer setup's.
            ("state", "relay = \"r\"\n        state"),
        ] {
            assert!(read(&WHOLE.replacen(from, to, 1)).is_err(), "{to}");
        }
    }
}
