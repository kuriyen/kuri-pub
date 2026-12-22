//! What only root can have done: each service runs as its own user, with that
//! user's groups and nothing of root's.
//!
//! It needs a machine to itself, since it makes users: a container, say.
//!
//! ```text
//! cargo test -p kuri-pub-files --test as_root -- --ignored
//! ```

#![cfg(target_os = "linux")]

mod home;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::os::unix::process::CommandExt;
use std::process::Command;

use home::*;
use kuri_link::Value;
use kuri_pub::drive::{
    self, AddPlaceArgs, Entry, LibraryFoldersArgs, PathArgs, PlaceKind, PlaceRule,
};
use kuri_pub::files::{APP, SERVICES, Standing};

/// What the machine says of its accounts, with the users of this test in it.
fn accounts() {
    for (file, line) in [
        ("/etc/passwd", "test-depot:x:7101:7101::/:/bin/false\n"),
        ("/etc/passwd", "test-drive:x:7102:7102::/:/bin/false\n"),
        ("/etc/group", "test-depot:x:7101:\n"),
        ("/etc/group", "test-drive:x:7102:\n"),
        ("/etc/group", "test-family:x:7103:ana,test-drive\n"),
    ] {
        let had = fs::read_to_string(file).unwrap();
        if !had.contains(line) {
            fs::write(file, had + line).unwrap();
        }
    }
}

/// The line `what` of a process's status, its numbers in order.
fn status(pid: u32, what: &str) -> Vec<u32> {
    let all = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = all.lines().find_map(|line| line.strip_prefix(what));
    let mut all: Vec<u32> = (line.unwrap().split_whitespace())
        .map(|n| n.parse().unwrap())
        .collect();
    all.sort_unstable();
    all
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root, and a machine to itself"]
async fn each_service_runs_as_its_user_and_in_that_users_groups() {
    accounts();
    let home =
        Home::with("user = 'test-depot'\n[drive]\nroots = ['{at}/home']\nuser = 'test-drive'\n")
            .await;
    fs::set_permissions(home.dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    // The family's, which the drive's user is of, and root's.
    for (dir, group, mode) in [
        ("home", 0, 0o755),
        ("home/family", 7103, 0o2770),
        ("home/roots", 0, 0o700),
        ("mods", 7101, 0o775),
    ] {
        let at = home.at(dir);
        if !at.exists() {
            fs::create_dir(&at).unwrap();
        }
        chown(&at, Some(0), Some(group)).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(mode)).unwrap();
    }
    let config = home.config();
    let config = config.to_str().unwrap();
    let (well, _, said) = command(&["prepare", config]);
    let can = "it can read and change family; not open roots";
    assert!(well && said.contains(can), "{said}");
    for (dir, uid, mode) in [
        ("state", 0, 0o711),
        ("state/own", 0, 0o700),
        ("state/depot", 7101, 0o700),
        ("state/drive", 7102, 0o700),
        ("store", 7101, 0o700),
    ] {
        let is = home.at(dir).metadata().unwrap();
        assert_eq!((is.uid(), is.mode() & 0o777), (uid, mode), "{dir}");
    }

    fs::write(home.at("state/own/gateway.ticket"), home.ticket()).unwrap();
    let program = home.run();
    program.says("registered with the gateway");
    let (_setup, files) = home.as_(setup(), APP).await;
    let mut seen = Vec::new();
    for (service, uid, groups) in [
        ("depot", 7101, vec![7101]),
        ("drive", 7102, vec![7102, 7103]),
    ] {
        let begun = begin_the(service, &files, home.ticket()).await.unwrap();
        assert!(begun.up, "{begun:?}");
        let pid = children_of(program.child.id()).into_iter();
        let pid = pid.filter(|pid| !seen.contains(pid)).max().unwrap();
        seen.push(pid);
        assert_eq!(status(pid, "Uid:"), [uid; 4], "{service}");
        assert_eq!(status(pid, "Gid:"), [uid; 4], "{service}");
        assert_eq!(status(pid, "Groups:"), groups, "{service}");
        let may = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        assert!(may.contains("CapEff:\t0000000000000000\n"), "{service}");
    }

    // A place in the family's folder, which only the group lets it into.
    let (_s, setups) = home.as_(setup(), drive::APP).await;
    let none = LibraryFoldersArgs { folders: vec![] };
    ask::<()>(&setups, drive::LIBRARY_FOLDERS, &none)
        .await
        .unwrap();
    let (_a, drive) = home.as_(ana(), drive::APP).await;
    let family = AddPlaceArgs {
        name: "Family".into(),
        kind: Some(PlaceKind::Files),
        root: home.at("home").to_str().unwrap().into(),
        dir: "family".into(),
        each: false,
        read: None,
        write: None,
    };
    let family: PlaceRule = ask(&drive, drive::ADD_PLACE, &family).await.unwrap();
    let new = PathArgs {
        place: family.place,
        path: "letters".into(),
    };
    ask::<Entry>(&drive, drive::MKDIR, &new).await.unwrap();
    let made = home.at("home/family/letters").metadata().unwrap();
    assert_eq!((made.uid(), made.gid()), (7102, 7103));

    // The same after an update, which the services are started again by.
    let newer = home.at("newer");
    fs::write(&newer, [fs::read(PROGRAM).unwrap(), vec![0]].concat()).unwrap();
    fs::set_permissions(&newer, fs::Permissions::from_mode(0o755)).unwrap();
    drop(program);
    fs::create_dir(home.at("opt")).unwrap();
    let installed = home.at("opt/kuri-pub-files");
    fs::copy(PROGRAM, &installed).unwrap();
    let program = start(&installed, &home.config());
    program.says("drive: registered with the gateway");
    // Nobody else on this machine is let in to ask it anything, and least of
    // all to run something in its place. The users of its services are not.
    let update = ["update", config, newer.to_str().unwrap()];
    for asks in [&["status", config][..], &["end", config], &update] {
        let asked = Command::new(PROGRAM)
            .args(asks)
            .uid(7102)
            .gid(7102)
            .output();
        let asked = asked.unwrap();
        let said = String::from_utf8_lossy(&asked.stderr);
        let refused = !asked.status.success() && said.contains("Permission denied");
        assert!(refused, "{asks:?}: {said}");
    }
    let done = Command::new(PROGRAM)
        .args(["update", config, newer.to_str().unwrap(), "60"])
        .output();
    let done = done.unwrap();
    assert!(done.status.success(), "{done:?}");
    // It answers here before the gateway has it again.
    until("all of it is back", || {
        let (_, now, _) = command(&["status", config]);
        now.matches("registered with the gateway").count() == 3
    });
    let mut users: Vec<u32> = (children_of(program.child.id()).into_iter())
        .map(|pid| status(pid, "Uid:")[0])
        .collect();
    users.sort_unstable();
    assert_eq!(users, [7101, 7102]);
    let all: Vec<Standing> = {
        let (_setup, files) = home.as_(setup(), APP).await;
        ask(&files, SERVICES, &Value::Null).await.unwrap()
    };
    assert!(all.iter().all(|s| s.paired && s.up), "{all:?}");
}
