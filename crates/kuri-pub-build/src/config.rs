//! The builder's configuration: one TOML file, which names every path and
//! the one host its agent may reach. Nothing about a machine is in the
//! code; which machine builds, with which agent, is this file
//! (builder.md, "Where it runs").
//!
//! ```toml
//! state = "/var/lib/kuri-pub-build"   # keys, addresses, conversations, blobs
//! channel = "preview"                  # moved to each candidate; the default
//!
//! [agent]
//! script = "tools/agent-sandbox.sh"
//! program = "/opt/claude/claude"
//! credentials = "/etc/kuri-pub-build/credentials.json"
//! allow = ["api.anthropic.com:443"]    # what its proxy lets through
//! limit_secs = 600                     # one change; the default
//!
//! [sandbox]
//! script = "tools/build-sandbox.sh"
//! env = "/var/lib/kuri-pub-build/env"  # made by `build-sandbox.sh prepare`
//! limit_secs = 1800                    # a build and its test; the default
//! ```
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
//! | `home`, `home.ticket` | the gateway's address as the client reaches it; a `pair` ticket for a device left there pairs it |
//! | `blobs/`, `conversations/` | sources, candidates, and each conversation's trees |
//! | `proxy.sock`, `io/` | the agent's way out, and its prompt and answer |

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kuri_pub::Channel;
use serde::Deserialize;

use crate::agent::ClaudeCode;
use crate::proxy::Proxy;
use crate::sandbox::Script;
use crate::service::{Settings, Tools};
use crate::work::{Agent, Sandbox};

/// The largest configuration file read.
pub const MAX_CONFIG: u64 = 64 * 1024;

/// The configuration, as read.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the builder keeps everything of its own.
    pub state: PathBuf,
    /// The channel moved to each candidate.
    #[serde(default = "preview")]
    pub channel: String,
    /// The agent.
    pub agent: AgentConfig,
    /// The build sandbox.
    pub sandbox: SandboxConfig,
}

/// `[agent]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// `tools/agent-sandbox.sh`.
    pub script: PathBuf,
    /// The agent's program.
    pub program: PathBuf,
    /// Its model's credentials.
    pub credentials: PathBuf,
    /// `host:port` its proxy lets through; nothing else is reachable.
    pub allow: Vec<String>,
    /// How long one change may take.
    #[serde(default = "agent_limit")]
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

fn preview() -> String {
    "preview".into()
}

fn agent_limit() -> u64 {
    600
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
        if config.agent.allow.is_empty() {
            return Err(at(
                &"[agent] allow names nothing: the agent could reach no model",
            ));
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        for p in [
            &mut config.state,
            &mut config.agent.script,
            &mut config.agent.program,
            &mut config.agent.credentials,
            &mut config.sandbox.script,
            &mut config.sandbox.env,
        ] {
            if p.is_relative() {
                *p = dir.join(&*p);
            }
        }
        Ok(config)
    }

    /// The path of `name` under `state`.
    pub fn kept(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }

    /// The agent's proxy, started.
    pub fn proxy(&self) -> std::io::Result<Proxy> {
        Proxy::start(&self.kept("proxy.sock"), self.agent.allow.clone())
    }

    /// The builder's settings, with `proxy` as its agent's way out.
    pub fn settings(&self, proxy: Proxy) -> Settings {
        Settings {
            state: self.state.clone(),
            channel: Channel::new(&self.channel).expect("checked when read"),
            tools: Arc::new(Installed {
                agent: ClaudeCode {
                    script: self.agent.script.clone(),
                    program: self.agent.program.clone(),
                    credentials: self.agent.credentials.clone(),
                    proxy,
                    io: self.kept("io"),
                    limit: Duration::from_secs(self.agent.limit_secs),
                },
                sandbox: Script {
                    script: self.sandbox.script.clone(),
                    env: self.sandbox.env.clone(),
                    limit: Duration::from_secs(self.sandbox.limit_secs),
                },
            }),
        }
    }
}

/// The agent and the sandbox the configuration names.
struct Installed {
    agent: ClaudeCode,
    sandbox: Script,
}

impl Tools for Installed {
    fn agent(&self) -> Box<dyn Agent + Send> {
        Box::new(self.agent.clone())
    }
    fn sandbox(&self) -> Box<dyn Sandbox + Send> {
        Box::new(self.sandbox.clone())
    }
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
[agent]
script = "a.sh"
program = "/opt/agent"
credentials = "c.json"
allow = ["model.example:443"]
[sandbox]
script = "b.sh"
env = "/env"
"#;

    #[test]
    fn a_whole_file_and_its_defaults() {
        let c = read(WHOLE).unwrap();
        assert_eq!(c.state, Path::new("state"));
        assert_eq!(c.channel, "preview");
        assert_eq!(c.agent.program, Path::new("/opt/agent"));
        assert!(c.agent.credentials.is_absolute());
        assert_eq!((c.agent.limit_secs, c.sandbox.limit_secs), (600, 1800));
    }

    #[test]
    fn what_it_refuses() {
        for (text, why) in [
            (WHOLE.replace("env = ", "evn = "), "unknown field"),
            (
                WHOLE.replace(r#"["model.example:443"]"#, "[]"),
                "names nothing",
            ),
            (
                format!("channel = \"Not A Channel\"\n{WHOLE}"),
                "build.toml",
            ),
            (WHOLE.replace("[sandbox]", "[sandbx]"), "unknown field"),
        ] {
            let e = read(&text).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }
}
