//! A mark in a folder, by which another machine tells whether a share it
//! reads is that folder (docs/setup.md, "The machines").
//!
//! The person who installs says which folder a share is, and may be wrong.
//! So this machine leaves a file nobody could guess there, the other reads it
//! back through the share, and it is removed.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// How a mark's name starts. With the dot, no program takes it for a book.
const START: &str = ".kuri-pub-mark-";

/// A mark that was left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The file's name. Each mark has another, so that what the other machine
    /// remembers of the folder is never taken for an answer.
    pub name: String,
    /// What is in it.
    pub text: String,
}

fn random<const N: usize>() -> io::Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `name` is one a mark may have.
fn is_mark(name: &str) -> bool {
    let of = name.strip_prefix(START);
    of.is_some_and(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Leaves a mark in the folder `dir`, and removes those of an earlier time
/// that nobody came back for.
pub fn leave(dir: &Path) -> io::Result<Mark> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(name) = name.to_str().filter(|n| is_mark(n)) {
            remove(dir, name)?;
        }
    }
    let mark = Mark {
        name: format!("{START}{}", random::<8>()?),
        text: random::<32>()?,
    };
    let options = File::options().write(true).create_new(true).to_owned();
    let mut file = options.open(dir.join(&mark.name))?;
    file.write_all(mark.text.as_bytes())?;
    // Whatever this program's umask: who reads the share is another user.
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.sync_all()?;
    Ok(mark)
}

/// Removes the mark `name` from the folder `dir`. One that is gone is fine.
pub fn remove(dir: &Path, name: &str) -> io::Result<()> {
    if !is_mark(name) {
        let why = format!("{name:?} is no mark's name");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    let at = dir.join(name);
    match fs::symlink_metadata(&at) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(found) if found.is_file() => fs::remove_file(at),
        Ok(_) => Err(io::Error::other(format!("{name} is not a file"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let all = fs::read_dir(dir).unwrap();
        let mut all: Vec<String> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn a_mark_is_read_by_anyone_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join(".kuri-pub-mark-notes"), "a person's").unwrap();
        fs::write(dir.join("book.epub"), "a book").unwrap();
        let first = leave(dir).unwrap();
        let at = dir.join(&first.name);
        assert_eq!(fs::read_to_string(&at).unwrap(), first.text);
        assert_eq!(at.metadata().unwrap().permissions().mode() & 0o777, 0o644);

        // The next takes the last one away, and nothing else.
        let next = leave(dir).unwrap();
        assert!(first.name != next.name && first.text != next.text);
        assert_eq!(names(dir).len(), 3);
        remove(dir, &next.name).unwrap();
        remove(dir, &next.name).unwrap();
        assert_eq!(names(dir), [".kuri-pub-mark-notes", "book.epub"]);
    }

    #[test]
    fn only_a_mark_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("book.epub"), "a book").unwrap();
        let folder = dir.path().join("sub");
        fs::create_dir(&folder).unwrap();
        let up = format!("../{START}0011223344556677");
        fs::write(folder.join(&up), "another's").unwrap();
        for name in ["../book.epub", "", &up, ".kuri-pub-mark-notes"] {
            assert!(remove(&folder, name).is_err(), "{name}");
        }
        assert_eq!(names(dir.path()).len(), 3);
        let held = format!("{START}0011223344556677");
        fs::create_dir(folder.join(&held)).unwrap();
        assert!(remove(&folder, &held).is_err());
    }
}
