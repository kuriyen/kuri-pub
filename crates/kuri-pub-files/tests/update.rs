//! Another version of the program takes its place, or does not and the one
//! before goes on.

#![cfg(target_os = "linux")]

mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use home::*;
use kuri_pub::files::APP;

/// Puts the program where an installer does, in a folder of its own.
fn install(home: &Home) -> PathBuf {
    fs::create_dir(home.at("opt")).unwrap();
    let program = home.at("opt/kuri-pub-files");
    // Not by this process: a program that another test starts meanwhile would
    // hold the file open to write for a moment, and it could not be run.
    let mut copy = Command::new("cp");
    copy.args([Path::new(PROGRAM), &program]);
    assert!(copy.status().unwrap().success());
    program
}

/// Another version: the same program, with a byte more at its end, which a
/// machine does not read.
fn newer(home: &Home) -> PathBuf {
    let at = home.at("newer");
    let mut bytes = fs::read(PROGRAM).unwrap();
    bytes.push(0);
    fs::write(&at, bytes).unwrap();
    fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    at
}

fn script(home: &Home, name: &str, text: &str) -> PathBuf {
    let at = home.at(name);
    fs::write(&at, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    at
}

/// The program as installed, paired, with its depot registered.
async fn running(home: &Home, program: &Path) -> Running {
    home.leave_a_ticket();
    let running = start(program, &home.config());
    running.says("registered with the gateway");
    let (_setup, files) = home.as_(setup(), APP).await;
    assert!(begin(&files, home.ticket()).await.unwrap().up);
    running.says("depot: registered with the gateway");
    running
}

fn update(home: &Home, to: &Path, within: &str) -> (bool, String) {
    let config = home.config();
    let args = ["update", config.to_str().unwrap(), to.to_str().unwrap()];
    let (well, _, said) = command(&[&args[..], &[within]].concat());
    (well, said)
}

fn runs(pid: u32) -> PathBuf {
    fs::read_link(format!("/proc/{pid}/exe")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_one_takes_the_place_of_the_one_that_runs() {
    let home = Home::new().await;
    let program = install(&home);
    let kept = running(&home, &program).await;
    let (first, newer) = (fs::read(&program).unwrap(), newer(&home));
    let before = child_of(&kept).unwrap();

    let (well, said) = update(&home, &newer, "60");
    assert!(
        well && said.contains("it came up and is in place"),
        "{said}"
    );
    let old = home.at("opt/kuri-pub-files.old");
    assert!(said.contains(old.to_str().unwrap()), "{said}");
    assert!(fs::read(&program).unwrap() == fs::read(&newer).unwrap());
    assert!(fs::read(&old).unwrap() == first, "the one before is kept");
    assert_eq!(fs::read_dir(home.at("opt")).unwrap().count(), 2);

    // Whatever started the program still has it: it is the same process.
    assert_eq!(runs(kept.child.id()), program);
    let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
    kinds(&pub_).await;
    let after = child_of(&kept).unwrap();
    assert_ne!(after, before);
    assert_eq!(runs(after), program);

    // Asked again, there is nothing to do, and the one before is not lost.
    let (well, said) = update(&home, &newer, "60");
    assert!(well && said.contains("runs already"), "{said}");
    assert_eq!(child_of(&kept), Some(after));
    assert!(fs::read(&old).unwrap() == first);

    // And back, by the same way.
    let (well, said) = update(&home, &old, "60");
    assert!(well, "{said}");
    assert!(fs::read(&program).unwrap() == first);
    assert!(fs::read(&old).unwrap() == fs::read(&newer).unwrap());
    kinds(&pub_).await;
    assert!(kept.end());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_does_not_come_up_is_not_put_in_place() {
    let home = Home::new().await;
    let program = install(&home);
    let kept = running(&home, &program).await;
    let first = fs::read(&program).unwrap();
    let as_before = || {
        assert!(fs::read(&program).unwrap() == first);
        assert_eq!(names(&home.at("opt")), ["kuri-pub-files"]);
        assert_eq!(runs(kept.child.id()), program);
    };

    // One that cannot run here at all, or cannot read the configuration. The
    // services go on meanwhile.
    let depot = child_of(&kept);
    let text = home.at("a text");
    fs::write(&text, "for another processor").unwrap();
    let other = script(&home, "other", "echo 'depot: unknown' >&2; exit 1");
    for (to, why) in [
        (&text, "it does not run here"),
        (&other, "depot: unknown"),
        (&home.at("none"), "No such file"),
        (&home.at("opt"), "it is not a file"),
    ] {
        let (well, said) = update(&home, to, "5");
        assert!(!well && said.contains(why), "{said}");
        as_before();
        assert_eq!(child_of(&kept), depot);
    }

    // One at a time: what is still being looked at is not looked at twice.
    let slow = script(&home, "slow", "sleep 3; exit 1");
    let (config, new) = (home.config(), home.at("opt/kuri-pub-files.new"));
    let mut first_asked = Command::new(PROGRAM)
        .arg("update")
        .args([&config, &slow])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("the first is looked at", || new.exists());
    let (well, said) = update(&home, &other, "5");
    assert!(!well && said.contains("ask again in a minute"), "{said}");
    assert!(!first_asked.wait().unwrap().success());
    as_before();

    // One that ends, that never answers, one that serves the home less, and
    // one that serves it for a moment.
    let dies = script(
        &home,
        "dies",
        "[ \"$1\" = check ] || { echo 'no such lock' >&2; exit 3; }",
    );
    let hangs = script(&home, "hangs", "[ \"$1\" = check ] || exec sleep 1000");
    let at = home.dir.path().display();
    let less = format!("state = '{at}/state'\n[drive]\nroots = ['{at}/mods']\n");
    fs::write(home.at("etc/less.toml"), less).unwrap();
    let less = format!("[ \"$1\" = check ] || exec '{PROGRAM}' \"$1\" '{at}/etc/less.toml'");
    let less = script(&home, "less", &less);
    let soon = format!(
        "[ \"$1\" = check ] && exit 0\n\
         exec 3<&0\n\
         '{PROGRAM}' \"$1\" \"$2\" <&3 &\n\
         until [ \"$('{PROGRAM}' status \"$2\" | grep -c 'registered with')\" = 2 ]\n\
         do sleep 0.1; done\n\
         sleep 2; kill $!; wait $!; exit 4"
    );
    let soon = script(&home, "soon", &soon);
    for (to, within, whys) in [
        (&soon, "60", ["it ended: exit status: 4", ""]),
        (&dies, "60", ["it ended: exit status: 3", "no such lock"]),
        (
            &hangs,
            "5",
            ["it did not come up in 5 s: the program itself", ""],
        ),
        (&less, "15", ["it did not come up in 15 s: depot", ""]),
    ] {
        let (well, said) = update(&home, to, within);
        assert!(!well && said.contains("the one before goes on"), "{said}");
        assert!(whys.iter().all(|why| said.contains(why)), "{said}");
        as_before();
        let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
        kinds(&pub_).await;
        assert_eq!(runs(child_of(&kept).unwrap()), program);
    }
    assert!(kept.end());
}

fn names(dir: &Path) -> Vec<String> {
    let all = fs::read_dir(dir).unwrap();
    all.map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Has the running program try `newer`, and gives the process that is tried,
/// once it is there.
fn trying(home: &Home, kept: &Running, newer: &Path) -> (std::process::Child, u32) {
    let asked = Command::new(PROGRAM)
        .arg("update")
        .args([&home.config(), newer])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let new = home.at("opt/kuri-pub-files.new");
    let tried = || {
        let all = children_of(kept.child.id()).into_iter();
        all.filter(|pid| fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == new))
            .find(|pid| !children_of(*pid).is_empty())
    };
    until("it is tried", || tried().is_some());
    (asked, tried().unwrap())
}

/// Ends what may be left of a test that fails.
struct Left(Vec<u32>);

impl Drop for Left {
    fn drop(&mut self) {
        for pid in self.0.iter().filter(|pid| is_there(**pid)) {
            signal("-KILL", *pid);
        }
    }
}

/// The machine goes off in the middle, or something kills the program: the
/// one that is started next is the one before, and nothing holds the state.
#[tokio::test(flavor = "multi_thread")]
async fn cut_short_it_leaves_the_one_before() {
    let home = Home::new().await;
    let program = install(&home);
    let mut kept = running(&home, &program).await;
    let (first, newer) = (fs::read(&program).unwrap(), newer(&home));

    let (mut asked, tried) = trying(&home, &kept, &newer);
    // Nothing else is begun with it, nor is it told to end.
    let (well, said) = update(&home, &newer, "5");
    assert!(!well && said.contains("ask again in a minute"), "{said}");
    let config = home.config();
    let (well, _, said) = command(&["end", config.to_str().unwrap()]);
    assert!(!well && said.contains("ask again in a minute"), "{said}");

    let its = children_of(tried);
    let _left = Left([&its[..], &[tried]].concat());
    // What it says is still heard, though who tries it is gone: it is to end
    // because that one is, and not because it cannot speak.
    let hears = fs::File::open(format!("/proc/{tried}/fd/2")).unwrap();
    let heard = std::thread::spawn(|| std::io::read_to_string(hears).unwrap());
    kept.child.kill().unwrap();
    kept.child.wait().unwrap();
    until("the one that was tried is gone", || {
        !is_there(tried) && its.iter().all(|pid| !is_there(*pid))
    });
    let heard = heard.join().unwrap();
    assert!(!heard.contains("panicked"), "{heard}");
    assert!(!asked.wait().unwrap().success());
    assert!(fs::read(&program).unwrap() == first);
    let kept = start(&program, &home.config());

    // Asked just as it starts, before its depot is registered, it still knows
    // what the other has to do.
    let at = home.dir.path().display();
    let less = format!("state = '{at}/state'\n[drive]\nroots = ['{at}/mods']\n");
    fs::write(home.at("etc/less.toml"), less).unwrap();
    let less = format!("[ \"$1\" = check ] || exec '{PROGRAM}' \"$1\" '{at}/etc/less.toml'");
    let less = script(&home, "less", &less);
    until("it runs", || {
        command(&["status", config.to_str().unwrap()]).0
    });
    let (well, said) = update(&home, &less, "5");
    assert!(!well && said.contains("in 5 s: depot"), "{said}");
    kept.says("depot: registered with the gateway");

    // Told to end in the middle, it ends, as when the machine shuts down.
    let (mut asked, tried) = trying(&home, &kept, &newer);
    let since = Instant::now();
    assert!(kept.end());
    assert!(since.elapsed() < Duration::from_secs(20));
    until("the one that was tried is gone", || !is_there(tried));
    assert!(!asked.wait().unwrap().success());
    assert!(fs::read(&program).unwrap() == first);
    assert_eq!(names(&home.at("opt")), ["kuri-pub-files"]);
}

/// Nobody could tell then whether another comes up.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_not_paired_or_does_not_run_gives_its_place_to_none() {
    let home = Home::new().await;
    let (program, newer) = (install(&home), newer(&home));
    let (well, said) = update(&home, &newer, "5");
    assert!(!well && said.contains("it does not run"), "{said}");

    // The gateway its ticket is of does not answer.
    home.leave_a_ticket();
    let nobody = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    fs::write(home.at("state/own/gateway.ticket"), home.ticket_of(&nobody)).unwrap();
    let _kept = start(&program, &home.config());
    let config = home.config();
    until("it runs", || {
        command(&["status", config.to_str().unwrap()]).0
    });
    let (well, said) = update(&home, &newer, "5");
    assert!(!well && said.contains("has not paired"), "{said}");
    assert_eq!(names(&home.at("opt")), ["kuri-pub-files"]);
}
