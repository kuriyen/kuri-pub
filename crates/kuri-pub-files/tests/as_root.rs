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

use home::*;
use kuri_pub::files::APP;

/// What the machine says of its accounts, with the users of this test in it.
fn accounts() {
    for (file, line) in [
        ("/etc/passwd", "test-depot:x:7101:7101::/:/bin/false\n"),
        ("/etc/group", "test-depot:x:7101:\n"),
        ("/etc/group", "test-family:x:7103:ana,test-depot\n"),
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
    let home = Home::with("user = 'test-depot'\n").await;
    fs::set_permissions(home.dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    // The share is the family's, which the depot's user is of, and root's.
    chown(home.at("mods"), Some(0), Some(7103)).unwrap();
    fs::set_permissions(home.at("mods"), fs::Permissions::from_mode(0o2770)).unwrap();
    let (well, _, said) = command(&["prepare", home.config().to_str().unwrap()]);
    assert!(well, "{said}");
    for (dir, uid, mode) in [
        ("state", 0, 0o711),
        ("state/own", 0, 0o700),
        ("state/depot", 7101, 0o700),
        ("store", 7101, 0o700),
    ] {
        let is = home.at(dir).metadata().unwrap();
        assert_eq!((is.uid(), is.mode() & 0o777), (uid, mode), "{dir}");
    }

    fs::write(home.at("state/own/gateway.ticket"), home.ticket()).unwrap();
    let program = home.run();
    program.says("registered with the gateway");
    let (_setup, files) = home.as_(setup(), APP).await;
    assert!(begin(&files, home.ticket()).await.unwrap().up);
    let pid = child_of(&program).unwrap();
    assert_eq!(status(pid, "Uid:"), [7101; 4]);
    assert_eq!(status(pid, "Gid:"), [7101; 4]);
    assert_eq!(status(pid, "Groups:"), [7101, 7103]);
    let may = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(may.contains("CapEff:\t0000000000000000\n"), "{may}");
}
