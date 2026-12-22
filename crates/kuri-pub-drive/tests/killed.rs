//! The drive killed in the middle of a change.
//!
//! This starts a program over and over, so it is a test program of its own: a
//! child holds all its parent has open for the instant before it is another
//! program, and with it the folders of any drive a test beside it had just
//! closed.

mod home;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use home::{Setup, all, call_as, change, di, fresh, place, remove, same};
use kuri_pub::drive::{self, AddPlaceArgs, ChangePlaceArgs, PlaceRule};
use kuri_pub_drive::service::Drive;

/// The program that is killed: it adds, changes and removes places as fast as
/// it can, and says which list there is before each change begins.
const KILLED: &str = "KURI_PUB_DRIVE_TEST_KILLED";

#[tokio::test]
async fn killed_at_any_moment_it_comes_back_with_the_old_list_or_the_new() {
    use std::io::{BufRead, BufReader};
    if let Some(root) = std::env::var_os(KILLED) {
        change_on_and_on(Path::new(&root)).await;
        return;
    }
    let s = fresh(true);
    for dir in ["a", "b", "c", "d"] {
        std::fs::create_dir(s.root.path().join(dir)).unwrap();
    }
    let Setup { drive, root, .. } = s;
    drop(drive);
    let mut between = 0;
    for round in 0..25u64 {
        let test = "killed_at_any_moment_it_comes_back_with_the_old_list_or_the_new";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(KILLED, root.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
        // Past its start, which the harness's own lines come before.
        let begun = said.find(|line| line.as_ref().unwrap().starts_with("list "));
        assert!(begun.is_some(), "it never began");
        std::thread::sleep(Duration::from_micros(round * 731));
        // SIGKILL: it does nothing more, not even for itself.
        child.kill().unwrap();
        child.wait().unwrap();
        let mut last: Vec<String> = begun.into_iter().chain(said).map(|l| l.unwrap()).collect();
        last.retain(|line| line.starts_with("list ") && line.ends_with('.'));
        let before = last.pop().unwrap();

        let drive = Drive::new(home::config(root.path(), "state", true)).unwrap();
        let s = Setup {
            drive: Arc::new(drive),
            root: tempfile::tempdir().unwrap(),
            ids: Default::default(),
        };
        let now = listed(&all(&s).await);
        let next = next(&before);
        assert!(now == before || now == next, "{before:?} then {now:?}");
        between += u32::from(now == next);
    }
    eprintln!("{between} of 25 came back with the change that was not answered");
}

/// A list of places as the program that is killed says it.
fn listed(places: &[PlaceRule]) -> String {
    let each: Vec<String> = (places.iter())
        .map(|p| format!("{}={}", p.dir, p.name))
        .collect();
    format!("list {}.", each.join(","))
}

/// The list its next change makes: a place is added until there are four, each
/// is renamed, and then the first is removed.
fn next(list: &str) -> String {
    let list = list.trim_start_matches("list ").trim_end_matches('.');
    let mut places: Vec<(String, String)> = (list.split(',').filter(|p| !p.is_empty()))
        .map(|p| p.split_once('=').unwrap())
        .map(|(dir, name)| (dir.to_owned(), name.to_owned()))
        .collect();
    if let Some(p) = places.iter_mut().find(|(dir, name)| dir == name) {
        p.1 = format!("{} again", p.0);
    } else if places.len() == 4 {
        places.remove(0);
    } else {
        let free = ["a", "b", "c", "d"].into_iter();
        let dir = { free }
            .find(|dir| places.iter().all(|p| p.0 != *dir))
            .unwrap();
        places.push((dir.to_owned(), dir.to_owned()));
    }
    let each: Vec<String> = places.iter().map(|(d, n)| format!("{d}={n}")).collect();
    format!("list {}.", each.join(","))
}

async fn change_on_and_on(root: &Path) {
    use std::io::Write;
    let drive = Drive::new(home::config(root, "state", true)).unwrap();
    let s = Setup {
        drive: Arc::new(drive),
        root: tempfile::tempdir().unwrap(),
        ids: Default::default(),
    };
    loop {
        let places = all(&s).await;
        let now = listed(&places);
        // In one piece, so that no half of a line is read.
        let line = format!("\n{now}\n");
        std::io::stdout().write_all(line.as_bytes()).unwrap();
        std::io::stdout().flush().unwrap();
        if let Some(p) = places.iter().find(|p| p.dir == p.name) {
            let renamed = ChangePlaceArgs {
                name: Some(format!("{} again", p.dir)),
                ..same(&s, &p.name).await
            };
            change(&s, renamed).await.unwrap();
        } else if places.len() == 4 {
            remove(&s, &places[0].name).await.unwrap();
        } else {
            let free = ["a", "b", "c", "d"].into_iter();
            let dir = { free }
                .find(|dir| places.iter().all(|p| p.dir != *dir))
                .unwrap();
            let args = AddPlaceArgs {
                root: root.display().to_string(),
                ..place(dir, dir)
            };
            call_as::<PlaceRule>(&s, di("app"), drive::ADD_PLACE, args)
                .await
                .unwrap();
        }
    }
}
