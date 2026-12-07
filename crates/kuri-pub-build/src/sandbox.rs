//! The build sandbox, `tools/build-sandbox.sh build ENV TREE`, as the
//! builder's [`Sandbox`]. The script reads the recipe, runs its build and
//! then its test offline, and exits as they did.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::proc;
use crate::work::{Built, Sandbox};

/// The most of a build's output kept with its patch record.
pub const MAX_LOG: usize = 1024 * 1024;

/// `build-sandbox.sh` with a prepared environment.
#[derive(Debug, Clone)]
pub struct Script {
    /// The script.
    pub script: PathBuf,
    /// The environment `prepare` made.
    pub env: PathBuf,
    /// How long a build and its test may take together.
    pub limit: Duration,
}

impl Sandbox for Script {
    fn build(&mut self, tree: &Path) -> Result<Built, String> {
        // The script's own refusals exit as a failed build would; what can
        // be checked from here is checked first, so a sandbox that is not
        // ready is not reported as the change's fault.
        if !self.script.is_file() {
            return Err(format!("no build sandbox at {}", self.script.display()));
        }
        if !self.env.join("toolchains").is_file() {
            return Err(format!("{} is not prepared", self.env.display()));
        }
        let mut cmd = Command::new("bash");
        cmd.arg(&self.script).arg("build").arg(&self.env).arg(tree);
        let ran = proc::run(cmd, self.limit, MAX_LOG).map_err(|e| e.to_string())?;
        Ok(Built {
            passed: ran.passed(),
            log: ran.log,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    /// A stand-in script: prints its arguments, and fails if the tree holds
    /// a file named `fail`.
    fn fixture() -> (tempfile::TempDir, Script) {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("sandbox.sh");
        fs::write(
            &script,
            "echo \"$1 $(basename \"$2\") $(basename \"$3\")\"; [ ! -e \"$3/fail\" ]\n",
        )
        .unwrap();
        let env = dir.path().join("env");
        fs::create_dir(&env).unwrap();
        fs::write(env.join("toolchains"), "").unwrap();
        let s = Script {
            script,
            env,
            limit: Duration::from_secs(10),
        };
        (dir, s)
    }

    #[test]
    fn it_runs_build_on_the_tree() {
        let (dir, mut s) = fixture();
        let tree = dir.path().join("tree");
        fs::create_dir(&tree).unwrap();
        let b = s.build(&tree).unwrap();
        assert!(b.passed);
        assert_eq!(b.log, b"build env tree\n");
        fs::write(tree.join("fail"), "").unwrap();
        assert!(!s.build(&tree).unwrap().passed);
    }

    #[test]
    fn a_sandbox_not_ready_is_not_a_failed_build() {
        let (dir, s) = fixture();
        let tree = dir.path().join("tree");
        fs::create_dir(&tree).unwrap();
        let mut unprepared = s.clone();
        fs::remove_file(s.env.join("toolchains")).unwrap();
        assert!(
            unprepared
                .build(&tree)
                .unwrap_err()
                .contains("not prepared")
        );
        let mut missing = Script {
            script: dir.path().join("none.sh"),
            ..s
        };
        assert!(
            missing
                .build(&tree)
                .unwrap_err()
                .contains("no build sandbox")
        );
    }
}
