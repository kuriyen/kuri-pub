//! Removing what an agent or a build may have written. Either can take
//! its own permissions away (`chmod 000` on a directory it made), which
//! stops a plain [`fs::remove_dir_all`]; the files are still the builder's
//! user's, so it gives the permissions back first. Links are never
//! followed.

use std::fs;
use std::io;
use std::path::Path;

/// Removes `dir` and everything under it.
pub fn remove(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(()) => Ok(()),
        Err(_) => {
            reopen(dir)?;
            fs::remove_dir_all(dir)
        }
    }
}

/// Gives the owner every permission on each directory under `dir`.
fn reopen(dir: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            reopen(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_directory_closed_to_its_owner_goes_too() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        let shut = root.join("a/b");
        fs::create_dir_all(&shut).unwrap();
        fs::write(shut.join("f"), "x").unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("kept"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        for d in [&shut, &root.join("a")] {
            fs::set_permissions(d, fs::Permissions::from_mode(0o000)).unwrap();
        }
        remove(&root).unwrap();
        assert!(!root.exists());
        assert!(outside.join("kept").exists(), "a link is not followed");
        remove(&root).unwrap();
    }
}
