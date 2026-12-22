//! The builder's configuration: one TOML file, which names every path.
//! Nothing about a machine is in the code; which machine builds, and what
//! searches for secrets there, is this file (builder.md, "Where it runs").
//!
//! ```toml
//! state = "/var/lib/kuri-pub-build"   # keys, addresses, and trees at work
//! channel = "stable"                   # which version is in use; the default
//! apps = ["app/kuri-pub"]              # which may be changed, KIND/NAME
//!
//! [check]
//! program = "/usr/local/bin/holds-secret"  # see `kuri_pub_build::check`
//! limit_secs = 120                     # one search; the default
//!
//! [check.accounts]                     # whose agent runs in which account
//! ana = "ana"                          # the person, as the household names them
//!
//! [sandbox]
//! script = "tools/build-sandbox.sh"
//! env = "/var/lib/kuri-pub-build/env"  # made by `build-sandbox.sh prepare`
//! limit_secs = 1800                    # a build and its test; the default
//! ```
//!
//! Each app in `apps` is served as its own Kuri Link app,
//! `pub-build:KIND:NAME`, and an agent is paired for the ones it may change.
//! Naming none is refused, and so is naming no `[check]`: a builder that
//! searches for nothing is not one to start without a word. A tree from the
//! agent of someone `[check.accounts]` does not name is not searched, and so
//! not built.
//!
//! A relative path is taken from the file's own directory. A key the file
//! does not know is refused: a misspelled one would otherwise leave its
//! default in place without a word.
//!
//! What the builder keeps under `state`:
//!
//! | Path | What |
//! |---|---|
//! | `backend.key` | the back end's key, which the gateway knows it by |
//! | `client.key` | the client's key, a device of the gateway's |
//! | `gateway`, `gateway.ticket` | the gateway's address as the back end reaches it; a `pair back-end` ticket left there pairs it |
//! | `home`, `home.ticket` | the gateway's address as the client reaches it; a `pair` ticket for the service `builder` left there pairs it |
//! | `jobs/` | a directory for each tree at work; emptied at start |

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kuri_link::Person;
use kuri_pub::build::app_for;
use kuri_pub::{Channel, Kind, Name};
use serde::Deserialize;

use crate::check::Program;
use crate::sandbox::Script;
use crate::service::Settings;

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

/// The configuration, as read.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the builder keeps everything of its own.
    pub state: PathBuf,
    /// The channel that says which version is in use.
    #[serde(default = "stable")]
    pub channel: String,
    /// The apps that may be changed, each `KIND/NAME`.
    #[serde(default)]
    pub apps: Vec<String>,
    /// The search for secrets.
    pub check: CheckConfig,
    /// The build sandbox.
    pub sandbox: SandboxConfig,
}

/// `[check]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckConfig {
    /// What searches a tree, a log and a build's output for the secrets of
    /// the agent that wrote the change.
    pub program: PathBuf,
    /// The account each person's agent runs in, by the person's name.
    pub accounts: BTreeMap<String, String>,
    /// How long one search may take.
    #[serde(default = "check_limit")]
    pub limit_secs: u64,
}

/// `[sandbox]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxConfig {
    /// `tools/build-sandbox.sh`.
    pub script: PathBuf,
    /// The environment `build-sandbox.sh prepare` made.
    pub env: PathBuf,
    /// How long a build and its test may take together.
    #[serde(default = "sandbox_limit")]
    pub limit_secs: u64,
}

fn stable() -> String {
    "stable".into()
}

fn check_limit() -> u64 {
    120
}

fn sandbox_limit() -> u64 {
    1800
}

impl Config {
    /// Reads `path`, resolving its relative paths against its directory.
    pub fn read(path: &Path) -> Result<Config, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let size = std::fs::metadata(path).map_err(|e| at(&e))?.len();
        if size > MAX_CONFIG {
            return Err(at(&format!("over {MAX_CONFIG} bytes")));
        }
        let text = std::fs::read_to_string(path).map_err(|e| at(&e))?;
        let mut config: Config = toml::from_str(&text).map_err(|e| at(&e))?;
        Channel::new(&config.channel).map_err(|e| at(&e))?;
        let served = served(&config.apps).map_err(|e| at(&e))?;
        if served.is_empty() {
            return Err(at(&"apps names none: there is nothing to build"));
        }
        if config.check.accounts.is_empty() {
            return Err(at(&"[check.accounts] names no one: no tree could be built"));
        }
        for (person, account) in &config.check.accounts {
            Person::new(person.as_str())
                .map_err(|_| at(&format!("check.accounts: {person:?} is no person's name")))?;
            if !is_account(account) {
                return Err(at(&format!(
                    "check.accounts: {account:?} is no account's name"
                )));
            }
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        for p in [
            &mut config.state,
            &mut config.check.program,
            &mut config.sandbox.script,
            &mut config.sandbox.env,
        ] {
            if p.is_relative() {
                *p = dir.join(&*p);
            }
        }
        Ok(config)
    }

    /// The apps in `apps`, with the Kuri Link name each is served under.
    pub fn served(&self) -> Vec<(String, Kind, Name)> {
        served(&self.apps).expect("checked when read")
    }

    /// The path of `name` under `state`.
    pub fn kept(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }

    /// The builder's settings.
    pub fn settings(&self) -> Settings {
        Settings {
            jobs: self.kept("jobs"),
            channel: Channel::new(&self.channel).expect("checked when read"),
            sandbox: Arc::new(Script {
                script: self.sandbox.script.clone(),
                env: self.sandbox.env.clone(),
                limit: Duration::from_secs(self.sandbox.limit_secs),
            }),
            check: Arc::new(Program {
                program: self.check.program.clone(),
                accounts: self.check.accounts.clone(),
                limit: Duration::from_secs(self.check.limit_secs),
            }),
        }
    }
}

/// Whether `name` can stand for an account as a program's argument: a plain
/// name, which is neither a path nor an option.
fn is_account(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `apps` read: each `KIND/NAME` once, with the name it is served under.
fn served(apps: &[String]) -> Result<Vec<(String, Kind, Name)>, String> {
    let mut served: Vec<(String, Kind, Name)> = Vec::new();
    for app in apps {
        let bad = |why: &dyn std::fmt::Display| format!("apps: {app:?} {why}");
        let (kind, name) = app
            .split_once('/')
            .ok_or_else(|| bad(&"is not KIND/NAME"))?;
        let kind = Kind::new(kind).map_err(|e| bad(&e))?;
        let name = Name::new(name).map_err(|e| bad(&e))?;
        let as_app = app_for(&kind, &name).ok_or_else(|| {
            bad(&"cannot be a Kuri Link name: it holds whitespace or is too long")
        })?;
        if served.iter().any(|(a, _, _)| *a == as_app) {
            return Err(bad(&"is named twice"));
        }
        served.push((as_app, kind, name));
    }
    Ok(served)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Config, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("build.toml");
        std::fs::write(&path, text).unwrap();
        Config::read(&path).map(|mut c| {
            // Relative to the file's directory, which the test then drops.
            c.state = c.state.strip_prefix(dir.path()).unwrap_or(&c.state).into();
            c
        })
    }

    const WHOLE: &str = r#"
state = "state"
apps = ["app/kuri-pub"]
[check]
program = "check"
[check.accounts]
ana = "ana-1"
[sandbox]
script = "b.sh"
env = "/env"
"#;

    #[test]
    fn a_whole_file_and_its_defaults() {
        let c = read(WHOLE).unwrap();
        assert_eq!(c.state, Path::new("state"));
        assert_eq!(c.channel, "stable");
        assert_eq!(c.sandbox.env, Path::new("/env"));
        assert!(c.check.program.is_absolute());
        assert_eq!(c.check.accounts["ana"], "ana-1");
        assert_eq!((c.check.limit_secs, c.sandbox.limit_secs), (120, 1800));
        let served: Vec<_> = c.served().into_iter().map(|(app, ..)| app).collect();
        assert_eq!(served, ["pub-build:app:kuri-pub"]);
    }

    #[test]
    fn what_it_refuses() {
        for (text, why) in [
            (WHOLE.replace("env = ", "evn = "), "unknown field"),
            (
                WHOLE.replace(
                    "[check]
program = \"check\"
[check.accounts]
ana = \"ana-1\"
",
                    "",
                ),
                "missing field `check`",
            ),
            (
                WHOLE.replace("[check.accounts]\nana = \"ana-1\"\n", ""),
                "missing field `accounts`",
            ),
            (WHOLE.replace("ana = \"ana-1\"", ""), "names no one"),
            (
                WHOLE.replace("ana = ", "\"two words\" = "),
                "no person's name",
            ),
            (WHOLE.replace("ana-1", ""), "no account's name"),
            (WHOLE.replace("ana-1", "--help"), "no account's name"),
            (WHOLE.replace("ana-1", "../ana"), "no account's name"),
            (
                format!("channel = \"Not A Channel\"\n{WHOLE}"),
                "build.toml",
            ),
            (WHOLE.replace("[sandbox]", "[sandbx]"), "unknown field"),
            (
                WHOLE.replace(r#"apps = ["app/kuri-pub"]"#, ""),
                "nothing to build",
            ),
            (
                WHOLE.replace(r#""app/kuri-pub""#, r#""kuri-pub""#),
                "is not KIND/NAME",
            ),
            (
                WHOLE.replace(r#""app/kuri-pub""#, r#""app/kuri pub""#),
                "cannot be a Kuri Link name",
            ),
            (
                WHOLE.replace(r#""app/kuri-pub""#, r#""app/kuri-pub", "app/kuri-pub""#),
                "named twice",
            ),
            (
                WHOLE.replace(r#""app/kuri-pub""#, r#""App/kuri-pub""#),
                "kind",
            ),
        ] {
            let e = read(&text).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }
}
