//! The script that starts the program on a machine without systemd, run as
//! that machine runs it.

#![cfg(target_os = "linux")]

mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use home::*;

/// What this machine runs of the program at `at`, but for its services.
fn running(at: &Path) -> Vec<u32> {
    let all = fs::read_dir("/proc").unwrap().flatten();
    let all = all.filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
    all.filter(|pid| {
        let of = |what: &str| format!("/proc/{pid}/{what}");
        fs::read_link(of("exe")).is_ok_and(|exe| exe == at)
            && fs::read(of("cmdline")).is_ok_and(|line| !line.ends_with(b"--as-service\0"))
            && is_there(*pid)
    })
    .collect()
}

/// Ends what is left, however the test ends.
struct Left(PathBuf, PathBuf);

impl Drop for Left {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.1);
        for pid in running(&self.0) {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_script_keeps_the_program_running_until_it_is_told_to_stop() {
    let home = Home::new().await;
    let opt = home.at("my files");
    fs::create_dir(&opt).unwrap();
    let program = opt.join("kuri-pub-files");
    fs::copy(PROGRAM, &program).unwrap();
    let left = Left(program.clone(), home.at("state/own/turn"));
    let config = home.config();
    let made = Command::new(&program).arg("script").arg(&config).output();
    let made = made.unwrap();
    assert!(made.status.success(), "{made:?}");
    let script = opt.join("start.sh");
    fs::write(&script, made.stdout).unwrap();
    // As over SSH: it has to let go of what it was started with, or whoever
    // started it would wait for ever.
    let script = |word: &str| {
        let mut sh = Command::new("sh");
        sh.arg(&script).arg(word).stdin(Stdio::null());
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(sh.output().unwrap()));
        let done = tokio::task::block_in_place(|| done.recv_timeout(PATIENCE));
        let done = done.expect("it lets go");
        let said = [done.stdout, done.stderr].concat();
        (done.status.success(), String::from_utf8(said).unwrap())
    };

    let (well, said) = script("start");
    assert!(!well && said.contains("prepare"), "{said}");
    assert!(!script("status").0);
    assert!(script("stop").0, "nothing runs, and that is well");
    home.leave_a_ticket();
    assert!(script("start").0);
    until("it is registered", || {
        script("status").1.contains("registered with")
    });
    let first = running(&program);
    assert_eq!(first.len(), 1);
    let (well, said) = script("start");
    assert!(well && said.contains("it runs already"), "{said}");

    // One that dies is started again, and only once.
    signal("-KILL", first[0]);
    until("it is started again", || script("status").0);
    let second = running(&program);
    assert!(second.len() == 1 && second != first, "{second:?}");
    let log = fs::read_to_string(home.at("state/own/log")).unwrap();
    assert!(log.contains("registered with the gateway"), "{log}");

    assert!(script("restart").0);
    until("it is started again", || script("status").0);
    let third = running(&program);
    assert!(third.len() == 1 && third != second, "{third:?}");
    // Longer than the script waits before it starts the program again: what
    // kept the one before does not keep a second one.
    std::thread::sleep(std::time::Duration::from_secs(7));
    assert_eq!(running(&program), third);
    let log = fs::read_to_string(home.at("state/own/log")).unwrap();
    assert!(!log.contains("runs already"), "{log}");

    // While a newer one is tried in its place it is not stopped, and that is
    // said. When that one does not come up it goes on, and is still kept.
    let hangs = home.at("hangs");
    let text = "#!/bin/sh\n[ \"$1\" = check ] || exec sleep 1000\n";
    fs::write(&hangs, text).unwrap();
    fs::set_permissions(&hangs, fs::Permissions::from_mode(0o755)).unwrap();
    let mut update = Command::new(&program)
        .arg("update")
        .args([&config, &hangs])
        .arg("15")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let tried = opt.join("kuri-pub-files.new");
    until("another is tried", || tried.exists() && !script("status").0);
    let (well, said) = script("stop");
    assert!(!well && said.contains("ask again in a minute"), "{said}");
    assert!(!update.wait().unwrap().success());
    assert_eq!(running(&program), third);
    signal("-KILL", third[0]);
    until("it is started again", || script("status").0);
    assert!(script("stop").0);
    assert_eq!(running(&program), [0; 0]);
    std::thread::sleep(std::time::Duration::from_secs(7));
    assert_eq!(running(&program), [0; 0], "it stays away");
    assert!(!script("again").0);
    drop(left);
}
