//! What the bridge keeps between starts, each in a file of its own in its
//! state (docs/library.md, "Running it").
//!
//! Some of them hold keys, one a password, and the rest say who reads what:
//! so the state is the bridge's own user's and no one else may look into it,
//! and each file besides is made for its owner alone. A file is written whole
//! beside the one it replaces and takes its name in one step, so what is read
//! at the next start is all of what was kept, or all of what was before it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::config;

/// Where each file is.
#[derive(Debug, Clone)]
pub struct Files {
    /// Each person's Kavita key ([`config::read_persons`]).
    pub persons: PathBuf,
    /// The key of the admin of Kavita the bridge acts as.
    pub admin: PathBuf,
    /// The password of that admin, if the bridge made them.
    pub password: PathBuf,
    /// What each user the bridge made was last given.
    pub given: PathBuf,
    /// Who reads what ([`crate::rules::Rules`]).
    pub rules: PathBuf,
    /// By person, the number of the newest change that took the library from
    /// them.
    pub forgotten: PathBuf,
    /// There once Kavita's statistics were turned off, which is done once.
    pub statistics: PathBuf,
}

impl Files {
    /// The files in the state at `state`.
    pub fn of(state: &Path) -> Files {
        Files {
            persons: state.join("persons"),
            admin: state.join("admin"),
            password: state.join("admin-password"),
            given: state.join("given"),
            rules: state.join("rules"),
            forgotten: state.join("forgotten"),
            statistics: state.join("statistics"),
        }
    }

    /// Removes what a write of one of them left beside it when the bridge
    /// stopped in the middle: it may hold a key.
    pub fn clear_unfinished(&self) -> Result<(), String> {
        for file in [
            &self.persons,
            &self.admin,
            &self.password,
            &self.given,
            &self.rules,
            &self.forgotten,
            &self.statistics,
        ] {
            config::clear_unfinished(file)?;
        }
        Ok(())
    }
}

/// Makes the directory at `state` if it is not there, and closes it to
/// everyone but its owner.
pub fn open(state: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let at = |e: std::io::Error| format!("{}: {e}", state.display());
    std::fs::create_dir_all(state).map_err(at)?;
    if config::check_private(state).is_ok() {
        return Ok(());
    }
    std::fs::set_permissions(state, std::fs::Permissions::from_mode(0o700)).map_err(at)
}

/// Removes the file at `path`, if it is there.
pub fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// What the file at `path` holds; `None` if it is not there.
pub fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Keeps `value` in the file at `path`, for good once this returns.
pub fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let mut text =
        serde_json::to_string_pretty(value).map_err(|e| format!("{}: {e}", path.display()))?;
    text.push('\n');
    config::keep(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_state_is_closed_to_everyone_else() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("deep/state");
        open(&state).unwrap();
        assert_eq!(mode(&state), 0o700);
        // One that was made by hand, with what a home has in it already.
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(state.join("persons"), "x").unwrap();
        open(&state).unwrap();
        assert_eq!(mode(&state), 0o700);
        assert!(state.join("persons").exists());
    }

    #[test]
    fn what_was_kept_is_read_again_and_a_broken_file_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("forgotten");
        assert_eq!(read::<Vec<u64>>(&file).unwrap(), None);
        write(&file, &vec![1_u64, 2]).unwrap();
        assert_eq!(mode(&file), 0o600);
        assert_eq!(read(&file).unwrap(), Some(vec![1_u64, 2]));
        std::fs::write(&file, "[1,").unwrap();
        assert!(read::<Vec<u64>>(&file).unwrap_err().contains("forgotten"));
    }
}
