//! The agent installed on the build machine, Claude Code, run headless in
//! `tools/agent-sandbox.sh`: the work tree, its model's credentials, and a
//! way out to its model's API through the builder's [`Proxy`], and nothing
//! else.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use crate::proc;
use crate::proxy::Proxy;
use crate::work::Agent;

/// The most of the agent's own output kept to say why it failed.
const MAX_LOG: usize = 64 * 1024;

/// The largest answer read. Claude Code's is its last message and a few
/// counts; the agent can write anything at `/run/io`, so it is bounded.
pub const MAX_ANSWER: u64 = 1024 * 1024;

/// What the agent may do inside its confinement. The confinement is the
/// limit that matters; this keeps it to the work a change needs.
pub const TOOLS: &str = "Read,Edit,Write,Glob,Grep,Bash";

/// Claude Code, confined.
#[derive(Debug, Clone)]
pub struct ClaudeCode {
    /// `tools/agent-sandbox.sh`.
    pub script: PathBuf,
    /// The agent's program.
    pub program: PathBuf,
    /// Its model's credentials, and nothing else.
    pub credentials: PathBuf,
    /// The way out, which lets through the model's API only.
    pub proxy: Proxy,
    /// Where each run's prompt and answer are passed, outside any tree:
    /// a directory of its own for each run, made under this one.
    pub io: PathBuf,
    /// How long one change may take.
    pub limit: Duration,
}

/// The prompt for one attempt: every request of the conversation, the
/// newest last, and what the agent is for.
pub fn prompt(intent: &[String]) -> String {
    let mut p = String::from(
        "You are changing the source tree in the current directory, the \
         source of an app, at a person's request. Make the change they \
         asked for last; the earlier requests are already made in this \
         tree. Change only files in this directory. Do not build or test: \
         the builder does that after you, with the recipe in \
         kuri-pub.build, offline. You have no network but your model's. \
         Finish with a short answer to the person, in their language: what \
         you changed, or why you did not.\n\nTheir requests, oldest first:\n",
    );
    for (i, said) in intent.iter().enumerate() {
        p.push_str(&format!("\n--- request {} ---\n{said}\n", i + 1));
    }
    p
}

/// The last line Claude Code writes with `--output-format json`.
#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: String,
}

impl Agent for ClaudeCode {
    fn name(&self) -> String {
        "claude-code".into()
    }

    fn secrets(&self) -> Result<crate::secrets::Secrets, String> {
        crate::secrets::Secrets::read(&self.credentials)
            .map_err(|e| format!("{}: {e}", self.credentials.display()))
    }

    fn change(
        &mut self,
        tree: &Path,
        intent: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        // A run of its own: whatever the last one left at /run/io, which
        // the agent may write, cannot stop this one.
        fs::create_dir_all(&self.io).map_err(|e| e.to_string())?;
        let io = tempfile::Builder::new()
            .prefix("run-")
            .tempdir_in(&self.io)
            .map_err(|e| e.to_string())?;
        let result = self.run(tree, io.path(), intent, say);
        let _ = crate::tidy::remove(&io.keep());
        result
    }
}

impl ClaudeCode {
    fn run(
        &self,
        tree: &Path,
        io: &Path,
        intent: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        fs::write(io.join("prompt"), prompt(intent)).map_err(|e| e.to_string())?;
        let mut cmd = Command::new("bash");
        cmd.arg(&self.script)
            .arg(tree)
            .arg(io)
            .arg(self.proxy.path())
            .arg(&self.program)
            .arg(&self.credentials)
            .arg("--")
            .args(["bash", "-c"])
            .arg(format!(
                "exec agent -p --output-format json --allowedTools {TOOLS} \
                 < /run/io/prompt > /run/io/answer.json"
            ));
        let ran = proc::run(cmd, self.limit, MAX_LOG).map_err(|e| e.to_string())?;
        let answer = read_answer(&io.join("answer.json"));
        let answer: Option<Answer> = answer.and_then(|a| serde_json::from_str(a.trim()).ok());
        match answer {
            Some(a) if ran.passed() && !a.is_error => {
                if !a.result.is_empty() {
                    say(&a.result);
                }
                Ok(())
            }
            Some(a) if !a.result.is_empty() => Err(a.result),
            _ => Err(format!(
                "it ended without an answer:\n{}",
                String::from_utf8_lossy(&ran.log)
            )),
        }
    }
}

/// The answer at `path`, if it is a regular file of at most [`MAX_ANSWER`]
/// bytes. The confinement has ended (its processes die with it), so
/// nothing changes the file between this look and the read.
fn read_answer(path: &Path) -> Option<String> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() || m.len() > MAX_ANSWER {
        return None;
    }
    fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests;
