//! What the drive could do in the folders of a config, seen as the user it is
//! to run as, before there is a home to serve them to. The program that
//! installs a drive asks this (docs/files.md), so that what only a hand on
//! this machine can put right is found while there is one.

use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{Access, AtFlags, accessat};

use crate::config::Config;
use crate::folders::{self, Around, Found, Mounts, Why};
use crate::fs;

/// How many folders of a kind are named, and not only counted.
const NAMED: usize = 20;

/// What was seen, a line each.
#[derive(Debug, Default)]
pub struct Seen {
    /// What would keep the drive from serving.
    pub wrong: Vec<String>,
    /// What it could do in each root.
    pub roots: Vec<String>,
}

/// Looks at the folders of `config`, and changes nothing in them.
pub fn look(config: &Config) -> Seen {
    match Mounts::now() {
        Ok(mounts) => look_among(config, mounts),
        Err(why) => Seen {
            wrong: vec![why],
            roots: Vec::new(),
        },
    }
}

fn look_among(config: &Config, mounts: Mounts) -> Seen {
    let mut seen = Seen::default();
    let mut around = Around::new(mounts);
    let kept = config.keep_out.iter().map(|path| (path, Why::KeptOut));
    for (path, why) in [(&config.state, Why::State)].into_iter().chain(kept) {
        if let Err(why) = around.keep(path, why) {
            seen.wrong.push(why);
        }
    }
    for root in &config.roots {
        match in_root(root, &around) {
            Ok(can) => seen.roots.push(format!("the root {root}: {can}")),
            Err(why) => seen.wrong.push(format!("the root {root}: {why}")),
        }
    }
    seen
}

fn in_root(root: &str, around: &Around) -> Result<String, String> {
    let top = folders::open(Path::new(root), true).map_err(|e| e.to_string())?;
    let here = Found::of(&top, &around.mounts).map_err(|e| e.to_string())?;
    // The folders in it that its user may change, may read, and may not open,
    // and those that could be no place, since nothing says what they are.
    let mut may: [Vec<String>; 4] = Default::default();
    let mut untold = around.untold(&here);
    let mut after = None;
    loop {
        let page = fs::folders_in(&top, after.as_deref(), 1000).map_err(|e| e.to_string())?;
        for (name, st) in page.items {
            // One whose name is not UTF-8 can be no place, nor what is kept out.
            let Some(st) = st else { continue };
            let found = here.child(&name, &st, &around.mounts);
            if around.hides(&found) {
                continue;
            }
            let mut is = which(&top, &name);
            if let Some(why) = around.untold(&found).filter(|_| is != SHUT) {
                untold = Some(why);
                is = UNTOLD;
            }
            may[is].push(name);
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    if may[CHANGED].is_empty() && may[READ].is_empty() {
        if let Some(why) = untold {
            return Err(format!("nothing in it could be shared: {why}"));
        }
        if !may[SHUT].is_empty() {
            return Err("its user may open none of the folders in it".into());
        }
    }
    if let Some(why) = folders::takes_no_change(&top, &here).map_err(|e| e.to_string())? {
        return Ok(format!("it can only read what is in it: {why}"));
    }
    let can = ["read and change", "only read", "not open", "not share"];
    let can: Vec<String> = (can.iter().zip(&may))
        .filter(|(_, names)| !names.is_empty())
        .map(|(can, names)| format!("{can} {}", named(names)))
        .collect();
    if can.is_empty() {
        return Ok("there is no folder in it yet".into());
    }
    let why = untold.filter(|_| !may[UNTOLD].is_empty());
    let why = why.map(|why| format!(": {why}")).unwrap_or_default();
    Ok(format!("it can {}{why}", can.join("; ")))
}

const CHANGED: usize = 0;
const READ: usize = 1;
const SHUT: usize = 2;
const UNTOLD: usize = 3;

/// Which of [`in_root`]'s first three the folder `name` in `top` is of.
fn which(top: &OwnedFd, name: &str) -> usize {
    let may = |how| accessat(top, name, how | Access::EXEC_OK, AtFlags::empty()).is_ok();
    if !may(Access::READ_OK) {
        SHUT
    } else if !may(Access::WRITE_OK) {
        READ
    } else {
        CHANGED
    }
}

/// The first of `names`, on one line whatever is in them: anyone at home may
/// have named a folder.
fn named(names: &[String]) -> String {
    let plain = |name: &String| match name.contains(char::is_control) {
        true => format!("{name:?}"),
        false => name.clone(),
    };
    let first: Vec<String> = names.iter().take(NAMED).map(plain).collect();
    let first = first.join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => first,
        more => format!("{first} and {more} more"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{Permissions, create_dir, set_permissions, write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::*;

    fn folders(names: &[(&str, u32)]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        for (name, mode) in names {
            create_dir(dir.path().join(name)).unwrap();
            let mode = Permissions::from_mode(*mode);
            set_permissions(dir.path().join(name), mode).unwrap();
        }
        let root = dir.path().to_str().unwrap().to_owned();
        (dir, root)
    }

    fn of(root: &str, keep_out: &[&str]) -> Seen {
        let keep_out = keep_out.iter().map(|name| Path::new(root).join(name));
        let state = Path::new(root).join("state");
        let config = Config::new(state, vec![root.into()], keep_out.collect(), None);
        look(&config.unwrap())
    }

    #[test]
    fn it_says_what_its_user_could_do_in_each_folder_of_a_root() {
        // Whose this process is.
        if std::fs::metadata("/proc/self").unwrap().uid() == 0 {
            return eprintln!("not checked: root may open every folder");
        }
        let (dir, root) = folders(&[
            ("state", 0o700),
            ("store", 0o700),
            ("family", 0o750),
            ("films", 0o700),
            ("photos", 0o500),
            // Listed, and nothing in it reached.
            ("half", 0o600),
            ("lost+found", 0),
        ]);
        write(dir.path().join("a file"), "").unwrap();
        let seen = of(&root, &["store"]);
        assert_eq!(seen.wrong, [""; 0]);
        let can = "it can read and change family, films; only read photos; \
                   not open half, lost+found";
        assert_eq!(seen.roots, [format!("the root {root}: {can}")]);
        let left = std::fs::read_dir(dir.path().join("family")).unwrap();
        assert_eq!(left.count(), 0);

        let (_dir, root) = folders(&[("state", 0o700), ("a", 0), ("b", 0)]);
        let seen = of(&root, &[]);
        assert!(seen.roots.is_empty());
        let why = format!("the root {root}: its user may open none of the folders in it");
        assert_eq!(seen.wrong, [why]);
    }

    /// What an owner would be refused later, when nobody is at the machine.
    #[test]
    fn a_folder_that_could_be_no_place_is_said() {
        let (_dir, root) = folders(&[("in", 0o700)]);
        for name in ["family", "photos"] {
            create_dir(format!("{root}/in/{name}")).unwrap();
        }
        create_dir(format!("{root}/state")).unwrap();
        let config = Config::new(
            Path::new(&root).join("state"),
            vec![format!("{root}/in")],
            Vec::new(),
            None,
        );
        let config = config.unwrap();
        let with = |mount: &str| {
            let all = format!("1 1 8:1 / / rw - ext4 x rw\n2 1 0:40 / {root}/{mount} x rw\n");
            look_among(&config, Mounts::parse(all.as_bytes()).unwrap())
        };
        let why = format!(
            "the drive cannot tell whether it is, holds or is inside the drive's own state {root}/state: "
        );
        let seen = with("in/photos rw - nfs4");
        assert_eq!(seen.wrong, [""; 0]);
        let can = format!("it can read and change family; not share photos: {why}");
        assert!(seen.roots[0].contains(&can), "{:?}", seen.roots);

        // All of the root, as where a union of disks has it, and the drive's
        // state is on one of them.
        let seen = with("in rw - overlay");
        assert!(seen.roots.is_empty());
        let nothing = format!("the root {root}/in: nothing in it could be shared: {why}");
        assert!(seen.wrong[0].starts_with(&nothing), "{:?}", seen.wrong);
        assert_eq!(with("in rw - xfs").wrong, [""; 0]);
    }

    #[test]
    fn everything_that_is_wrong_is_said() {
        let (_dir, root) = folders(&[("in", 0o700)]);
        let seen = of(&format!("{root}/in"), &["store", "share"]);
        assert_eq!(seen.wrong.len(), 3, "{:?}", seen.wrong);
        for (n, what) in ["state", "store", "share"].iter().enumerate() {
            assert!(seen.wrong[n].contains(what), "{:?}", seen.wrong);
        }
        assert_eq!(
            seen.roots,
            [format!("the root {root}/in: there is no folder in it yet")]
        );
        let none = format!("{root}/none");
        let seen = of(&none, &[]);
        assert!(
            seen.wrong
                .iter()
                .any(|l| l.starts_with(&format!("the root {none}:")))
        );
    }

    #[test]
    fn many_folders_are_counted() {
        let names: Vec<String> = (0..23).map(|n| format!("f{n:02}")).collect();
        let said = named(&names);
        assert!(said.ends_with("f18, f19 and 3 more"), "{said}");
        assert_eq!(named(&names[..2]), "f00, f01");
        let odd = ["it's".to_owned(), "a\nb\u{1b}[2J".to_owned()];
        assert_eq!(named(&odd), r#"it's, "a\nb\u{1b}[2J""#);
    }
}
