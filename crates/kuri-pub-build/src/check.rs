//! The search for secrets before a candidate is offered, and again before
//! anything of it is kept.
//!
//! The agent that wrote the tree has secrets of its person's to hand: a
//! login, a token. One `cp`, asked for by text the agent read somewhere or
//! done by mistake, would put one into the source, the log or the files of a
//! candidate, which a web server then gives to browsers. The builder does not
//! know those secrets and must not: whoever runs the agent does. So the
//! search is a program of theirs, which the configuration names.
//!
//! It finds a secret copied as it is, in the forms the program knows. It does
//! not find one that was meant to be hidden. What else stands in the way is
//! that the build has no network, and that a candidate is shown to no one but
//! its person and the owners.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::proc;

/// The most of what the program writes that is read.
const MAX_SAID: usize = 4 * 1024;

/// Searches for a person's secrets.
pub trait Check: Send + Sync + 'static {
    /// What the files at `paths`, and under those that are directories,
    /// hold of the secrets within reach of `person`'s agent: the names of
    /// what was found and where, never a value. Empty when there is nothing.
    /// An error is a search that was not made.
    fn holds(&self, person: &str, paths: &[&Path]) -> Result<Vec<String>, String>;
}

/// A program that does it: `PROGRAM ACCOUNT PATH...`. It exits 0 when there
/// is nothing, 1 when it found something, naming each find on a line of its
/// own, and any other way when it could not look. It has the builder's own
/// environment, which is where it is told what else it must know, such as
/// where the agent keeps its keys.
#[derive(Debug, Clone)]
pub struct Program {
    /// The program.
    pub program: PathBuf,
    /// The account each person's agent runs in, by the person's name in the
    /// home. The two need not be one name, and nothing is searched for a
    /// person who is not here: in another's account their secrets would not
    /// be found.
    pub accounts: BTreeMap<String, String>,
    /// How long one search may take.
    pub limit: Duration,
}

impl Check for Program {
    fn holds(&self, person: &str, paths: &[&Path]) -> Result<Vec<String>, String> {
        let at = |why: String| format!("the search for secrets: {why}");
        let account = self.accounts.get(person).ok_or_else(|| {
            at(format!(
                "the configuration names no account for {person}'s agent"
            ))
        })?;
        let mut cmd = Command::new(&self.program);
        cmd.arg(account).args(paths);
        let ran = proc::run(cmd, self.limit, MAX_SAID).map_err(|e| at(e.to_string()))?;
        let code = ran.status.and_then(|s| s.code());
        match code {
            Some(0) => Ok(Vec::new()),
            Some(1) => {
                let said = String::from_utf8_lossy(&ran.log);
                let mut found: Vec<String> = said
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect();
                if found.is_empty() {
                    found.push("a secret, which the search did not name".into());
                }
                Ok(found)
            }
            // What it said may hold what it was looking at, so it is not
            // passed on.
            Some(code) => Err(at(format!("it exited with {code}"))),
            None => Err(at("it did not end by itself".into())),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn accounts() -> BTreeMap<String, String> {
        [("bo".to_owned(), "bobs".to_owned())].into()
    }

    fn program(dir: &Path, script: &str) -> Program {
        let program = dir.join("check.sh");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Program {
            program,
            accounts: accounts(),
            limit: Duration::from_secs(10),
        }
    }

    #[test]
    fn its_exit_says_what_it_found() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("page");
        std::fs::write(&file, "x").unwrap();
        let holds = |script: &str| program(dir.path(), script).holds("bo", &[&file]);
        assert_eq!(holds("exit 0"), Ok(Vec::new()));
        // It is told whose secrets, by the account, and where to look.
        assert_eq!(
            holds(r#"echo "$1 $#"; echo; basename "$2"; exit 1"#),
            Ok(vec!["bobs 2".to_owned(), "page".to_owned()])
        );
        assert_eq!(holds("exit 1").unwrap().len(), 1);
        // Whoever starts the builder tells the program the rest.
        assert_eq!(
            holds(r#"echo "$CARGO_MANIFEST_DIR"; exit 1"#),
            Ok(vec![env!("CARGO_MANIFEST_DIR").to_owned()])
        );
        for broken in ["echo sk-secret; exit 2", "kill -9 $$"] {
            let e = holds(broken).unwrap_err();
            assert!(!e.contains("sk-secret"), "{e}");
        }
        // For someone with no account here it is not asked at all.
        let clean = program(dir.path(), "exit 0");
        let e = clean.holds("cy", &[&file]).unwrap_err();
        assert!(e.contains("no account for cy"), "{e}");
        let none = Program {
            program: dir.path().join("none"),
            accounts: accounts(),
            limit: Duration::from_secs(1),
        };
        assert!(none.holds("bo", &[&file]).is_err());
    }
}
