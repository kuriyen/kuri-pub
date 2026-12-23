//! Folders made for a service, and given to its user.
//!
//! Root does this, in a folder that others may be able to write to: a file
//! server's folders often are everyone's in the home. Whoever can may put
//! something of their own at the name at any moment, a link to another file
//! say. So nothing is given away by its path. What is given is what was just
//! made here, held open while it is looked at.
//!
//! What this program keeps for itself is the other way round: nobody else may
//! have had a hand in it ([`only_ours`]).

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, fchown};
use std::path::Path;

use rustix::fs::{CWD, Dir, Mode, OFlags, fstat, mkdirat, openat};
use rustix::io::Errno;
use rustix::process::geteuid;

use crate::config::User;

/// Makes the folder `at` with `mode` and gives it to `user`, or leaves what
/// has that name as it is. The folder it is to be in has to be there.
pub(crate) fn make(at: &Path, mode: u32, user: Option<&User>) -> io::Result<()> {
    let (Some(within), Some(name)) = (at.parent(), at.file_name()) else {
        return Ok(());
    };
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let dir = openat(CWD, within, flags, Mode::empty())?;
    let name = Path::new(name);
    if user.is_some() && !name_is_there(&dir, name)? {
        leads_there(within)?;
    }
    match mkdirat(&dir, name, Mode::from_raw_mode(mode)) {
        Ok(()) => {}
        Err(Errno::EXIST) => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    if let Some(user) = user {
        let made = just_made(&dir, name, geteuid().as_raw())?;
        fchown(made, Some(user.uid), Some(user.gid))?;
    }
    Ok(())
}

/// Whether `dir` has anything called `name`, a link that leads nowhere too.
fn name_is_there(dir: impl AsFd, name: &Path) -> io::Result<bool> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match openat(dir, name, flags, Mode::empty()) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The folder `name` in `dir`, open, if it can be the one this program just
/// made: a folder of `own`, its user's, with nothing in it. Another such folder
/// may have been put in its place, but only by someone who could have removed
/// that one and made their own there.
fn just_made(dir: impl AsFd, name: &Path, own: u32) -> io::Result<OwnedFd> {
    let other = || io::Error::other("something else was put in its place while it was made");
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let made = openat(dir, name, flags, Mode::empty()).map_err(|e| match e {
        Errno::LOOP | Errno::NOTDIR | Errno::NOENT => other(),
        e => e.into(),
    })?;
    if fstat(&made)?.st_uid != own {
        return Err(other());
    }
    for entry in Dir::read_from(&made)? {
        if !matches!(entry?.file_name().to_bytes(), b"." | b"..") {
            return Err(other());
        }
    }
    Ok(made)
}

/// The bytes of the file `at`, if it is one of at most `most`. Its folder is a
/// service's, whose user may have put anything there: a link is not followed,
/// a pipe is not waited for, and nothing is made.
pub(crate) fn read_theirs(at: &Path, most: u64) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(openat(CWD, at, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(io::Error::other(format!("it is over {most} bytes")));
    }
    Ok(bytes)
}

/// Whether `uid` is this program's user, or root, who may do anything anyway.
/// Whoever has `/` is root, by whatever number a container shows it.
fn trusted() -> io::Result<impl Fn(u32) -> bool> {
    let (own, root) = (geteuid().as_raw(), Path::new("/").metadata()?.uid());
    Ok(move |uid| uid == own || uid == root)
}

/// Refuses the folder `dir` of this program's unless it is its own, and shows
/// others no more than `mode` does.
pub(crate) fn only_ours(dir: &Path, mode: u32) -> io::Result<()> {
    let is = dir.metadata()?;
    let why = if !trusted()?(is.uid()) {
        let whose = is.uid();
        format!("it belongs to another user, {whose}, who could change what is in it")
    } else if is.mode() & 0o077 & !mode != 0 {
        format!("others may look into it: make it {mode:o}")
    } else {
        return Ok(());
    };
    Err(io::Error::other(why))
}

/// Refuses a way to `dir` that others can turn elsewhere: a folder would be
/// made, and given away, in one that nobody meant.
fn leads_there(dir: &Path) -> io::Result<()> {
    let ours = trusted()?;
    // As it is written, and as its links lead.
    for way in [dir.to_owned(), dir.canonicalize()?] {
        for step in way.ancestors() {
            let Some(above) = step.parent() else {
                continue;
            };
            let (is, step) = (above.metadata()?, step.symlink_metadata()?);
            let writable = is.mode() & 0o002 != 0 || is.mode() & 0o020 != 0 && is.gid() != 0;
            // In a folder like /tmp each can move only what is their own.
            let kept = is.mode() & 0o1000 != 0 && ours(step.uid());
            if !ours(is.uid()) || writable && !kept {
                let why = format!(
                    "others can change {}, and so where this leads: make the folder yourself, for the service's user",
                    above.display()
                );
                return Err(io::Error::other(why));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{PermissionsExt, symlink};

    use tempfile::{TempDir, tempdir};

    use super::*;

    /// This test's own user: who else there is only root can give to.
    fn user() -> User {
        let gid = rustix::process::getegid().as_raw();
        let uid = geteuid().as_raw();
        User {
            uid,
            gid,
            groups: vec![gid],
        }
    }

    fn dir(of: &TempDir) -> File {
        File::open(of.path()).unwrap()
    }

    #[test]
    fn what_is_there_is_left() {
        let (home, user) = (tempdir().unwrap(), user());
        let user = Some(&user);
        let at = home.path().join("store");
        make(&at, 0o700, user).unwrap();
        assert_eq!(at.metadata().unwrap().mode() & 0o777, 0o700);
        make(&at, 0o755, user).unwrap();
        assert_eq!(at.metadata().unwrap().mode() & 0o777, 0o700);

        // A link is not followed, and nothing is made where it leads.
        let link = home.path().join("link");
        let elsewhere = home.path().join("elsewhere");
        symlink(&elsewhere, &link).unwrap();
        make(&link, 0o700, user).unwrap();
        assert!(link.is_symlink() && !elsewhere.exists());
    }

    #[test]
    fn a_folder_of_ones_own_is_nobody_elses() {
        let home = tempdir().unwrap();
        let of = |is: u32, may: u32| {
            fs::set_permissions(home.path(), Permissions::from_mode(is)).unwrap();
            only_ours(home.path(), may).map_err(|e| e.to_string())
        };
        assert_eq!(of(0o700, 0o700), Ok(()));
        assert_eq!(of(0o711, 0o711), Ok(()));
        for (is, may) in [(0o711, 0o700), (0o755, 0o711), (0o720, 0o700)] {
            let said = of(is, may).unwrap_err();
            assert!(said.contains(&format!("make it {may:o}")), "{said}");
        }
        // Of whoever has a process that is not this one's.
        let trusted = trusted().unwrap();
        let own = geteuid().as_raw();
        assert!(trusted(own) && !trusted(own + 1));
        if geteuid().is_root() {
            std::os::unix::fs::chown(home.path(), Some(7101), None).unwrap();
            let said = of(0o700, 0o700).unwrap_err();
            assert!(said.contains("another user, 7101"), "{said}");
        }
    }

    #[test]
    fn what_a_service_has_in_its_folder_is_read_as_it_is_there() {
        let home = tempdir().unwrap();
        let at = |name: &str| home.path().join(name);
        fs::write(at("key"), [7; 32]).unwrap();
        assert_eq!(read_theirs(&at("key"), 32).unwrap(), [7; 32]);
        assert!(read_theirs(&at("key"), 31).is_err());

        symlink(at("key"), at("link")).unwrap();
        read_theirs(&at("link"), 32).unwrap_err();
        read_theirs(home.path(), 32).unwrap_err();
        let pipe = rustix::fs::FileType::Fifo;
        rustix::fs::mknodat(CWD, at("pipe"), pipe, Mode::RUSR | Mode::WUSR, 0).unwrap();
        read_theirs(&at("pipe"), 32).unwrap_err();
        read_theirs(&at("none"), 32).unwrap_err();
        assert!(!at("none").exists());
    }

    #[test]
    fn only_what_was_just_made_is_given() {
        let home = tempdir().unwrap();
        let (at, name) = (home.path().join("store"), Path::new("store"));
        let own = geteuid().as_raw();
        let refused = |what: &str| {
            let said = just_made(dir(&home), name, own).unwrap_err().to_string();
            assert!(said.contains("in its place"), "{what}: {said}");
        };
        refused("nothing");
        fs::create_dir(&at).unwrap();
        just_made(dir(&home), name, own).unwrap();
        // As another user's program would see it.
        just_made(dir(&home), name, own + 1).unwrap_err();

        fs::write(at.join("theirs"), "").unwrap();
        refused("a folder with something in it");
        fs::remove_dir_all(&at).unwrap();

        let other = home.path().join("other");
        fs::create_dir(&other).unwrap();
        symlink(&other, &at).unwrap();
        refused("a link to a folder");
        fs::remove_file(&at).unwrap();

        fs::write(&at, "").unwrap();
        refused("a file");
    }

    #[test]
    fn nothing_is_made_where_others_can_turn_the_way() {
        let (home, user) = (tempdir().unwrap(), user());
        let user = Some(&user);
        let (open, closed) = (home.path().join("open"), home.path().join("closed"));
        for (dir, mode) in [(&open, 0o777), (&closed, 0o755)] {
            fs::create_dir_all(dir.join("pub")).unwrap();
            fs::set_permissions(dir, Permissions::from_mode(mode)).unwrap();
        }
        let store = |dir: &Path| dir.join("pub/store");
        // Others may write to the folder it is in, and still not get more.
        make(&open.join("store"), 0o700, user).unwrap();
        make(&store(&closed), 0o700, user).unwrap();

        let said = make(&store(&open), 0o700, user).unwrap_err().to_string();
        let which = format!("others can change {}", open.display());
        assert!(said.starts_with(&which), "{said}");
        assert!(!store(&open).exists());
        // By a link that nobody else can change, into what they can.
        let link = home.path().join("link");
        symlink(open.join("pub"), &link).unwrap();
        let said = make(&link.join("store"), 0o700, user).unwrap_err();
        assert!(said.to_string().starts_with(&which), "{said}");
        // The person made it, or it is no one's in particular.
        make(&open.join("pub"), 0o700, user).unwrap();
        make(&store(&open), 0o700, None).unwrap();
        make(&store(&open), 0o700, user).unwrap();

        // Those of a group that is not root's can turn it as well.
        if geteuid().is_root() {
            std::os::unix::fs::chown(&closed, None, Some(7102)).unwrap();
        }
        fs::set_permissions(&closed, Permissions::from_mode(0o775)).unwrap();
        let said = make(&closed.join("pub/share"), 0o755, user).unwrap_err();
        assert!(said.to_string().starts_with("others can change"), "{said}");

        // In one where each moves only their own, the way cannot be turned.
        fs::set_permissions(&open, Permissions::from_mode(0o1777)).unwrap();
        make(&open.join("pub/share"), 0o755, user).unwrap();
    }
}
