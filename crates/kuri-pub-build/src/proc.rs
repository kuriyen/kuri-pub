//! Running a confined program: its output and its errors through one pipe,
//! in the order written, kept up to a bound from the end, and a time
//! limit after which it is killed.

use std::io::{self, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How a run ended.
#[derive(Debug)]
pub struct Ran {
    /// How it exited; `None` if it was killed at the time limit.
    pub status: Option<ExitStatus>,
    /// What it wrote, at most the bound given, from the end.
    pub log: Vec<u8>,
}

impl Ran {
    /// Whether it exited 0 within the time limit.
    pub fn passed(&self) -> bool {
        self.status.is_some_and(|s| s.success())
    }
}

/// Runs `cmd` with no input, for at most `limit`, keeping the last `keep`
/// bytes of what it writes. A program killed at the limit says so at the
/// end of its log.
pub fn run(mut cmd: Command, limit: Duration, keep: usize) -> io::Result<Ran> {
    let (mut reader, writer) = io::pipe()?;
    cmd.stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    // Its own process group, so what it leaves running can be found and
    // killed with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn()?;
    // The command holds the pipe's writing ends; until they close, the
    // reader would never see the end.
    drop(cmd);
    let collect = thread::spawn(move || -> io::Result<Vec<u8>> {
        let mut log = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                return Ok(log);
            }
            log.extend_from_slice(&buf[..n]);
            if log.len() > keep {
                log.drain(..log.len() - keep);
            }
        }
    });
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            kill_group(child.id());
            child.kill()?;
            child.wait()?;
            break None;
        }
        thread::sleep(Duration::from_millis(50));
    };
    // Whatever it left running would hold the pipe open, and the log would
    // never end: it goes with the program.
    kill_group(child.id());
    let mut log = collect.join().expect("the reader does not panic")?;
    if status.is_none() {
        log.extend_from_slice(format!("\n[killed after {} s]\n", limit.as_secs()).as_bytes());
    }
    Ok(Ran { status, log })
}

/// Kills every process left in the group a program led.
#[cfg(unix)]
fn kill_group(pgid: u32) {
    // No unsafe code here, so `kill(1)` rather than `kill(2)`. The group is
    // gone already if nothing is left, which is not an error.
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pgid}")])
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn kill_group(_: u32) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }

    #[test]
    fn output_and_errors_in_order_and_the_status() {
        let r = run(
            sh("echo one; echo two >&2; echo three; exit 3"),
            Duration::from_secs(10),
            1024,
        )
        .unwrap();
        assert_eq!(r.log, b"one\ntwo\nthree\n");
        assert_eq!(r.status.unwrap().code(), Some(3));
        assert!(!r.passed());
        assert!(
            run(sh("true"), Duration::from_secs(10), 1024)
                .unwrap()
                .passed()
        );
    }

    #[test]
    fn the_log_keeps_its_end() {
        let r = run(sh("seq 1 10000"), Duration::from_secs(10), 100).unwrap();
        assert_eq!(r.log.len(), 100);
        assert!(r.log.ends_with(b"9999\n10000\n"));
    }

    #[test]
    fn a_program_past_its_time_is_killed() {
        let start = Instant::now();
        let r = run(
            sh("echo started; exec sleep 30"),
            Duration::from_millis(500),
            1024,
        )
        .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(r.status.is_none() && !r.passed());
        assert!(r.log.starts_with(b"started\n"));
        assert!(r.log.ends_with(b"[killed after 0 s]\n"));
    }

    #[test]
    fn what_it_leaves_running_does_not_hold_the_log_open() {
        let start = Instant::now();
        let r = run(sh("sleep 30 & echo left"), Duration::from_secs(20), 1024).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        assert!(r.passed());
        assert_eq!(r.log, b"left\n");
    }
}
