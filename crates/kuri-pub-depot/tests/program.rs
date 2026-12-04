//! The depot program behind a gateway, run as a supervisor runs it: with the
//! same command line at every start.

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use kuri_link::{Gateway, Node, PeerSet, Relays};

const PATIENCE: Duration = Duration::from_secs(40);
const REGISTERED: &str = "registered with the gateway";

/// A running depot and the lines it writes to stderr; killed when dropped.
struct Running {
    child: Child,
    lines: Receiver<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    /// Waits for a line containing `needle`, and fails the test with what
    /// the depot said if none comes.
    fn wait_for(&self, needle: &str) {
        let deadline = Instant::now() + PATIENCE;
        let mut said = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = tokio::task::block_in_place(|| self.lines.recv_timeout(left));
            match line {
                Ok(line) if line.contains(needle) => return,
                Ok(line) => said.push(line),
                Err(RecvTimeoutError::Timeout) => {
                    panic!("no {needle:?} within {PATIENCE:?}; the depot said {said:#?}")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("the depot ended without {needle:?}; it said {said:#?}")
                }
            }
        }
    }
}

/// The depot behind a gateway, with its store, key, gateway address and
/// ticket file all in `dir`.
fn depot(dir: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-depot"))
        .arg("--store")
        .arg(dir.join("store"))
        .arg("--key")
        .arg(dir.join("key"))
        .arg("--gateway")
        .arg(dir.join("gateway.addr"))
        .arg("--gateway-ticket-file")
        .arg(dir.join("gateway-ticket"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the depot starts");
    let stderr = child.stderr.take().expect("piped");
    let (send, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    Running { child, lines }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_file_pairs_the_depot_once_and_every_start_serves() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = Gateway::new(PeerSet::default());
    let node = Node::builder()
        .relays(Relays::None)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .gateway(gateway.clone())
        .bind()
        .await
        .expect("the gateway binds");
    let ticket_file = dir.path().join("gateway-ticket");

    // Neither a ticket nor a gateway's address: nothing to serve through.
    depot(dir.path()).wait_for("pair with the gateway first");

    let ticket = gateway
        .pairing()
        .issue(node.bound_addr(), Duration::from_secs(60));
    std::fs::write(&ticket_file, format!("{ticket}\n")).unwrap();
    let first = depot(dir.path());
    first.wait_for(REGISTERED);
    assert!(!ticket_file.exists(), "the used ticket is removed");
    assert!(dir.path().join("gateway.addr").exists());
    drop(first);

    // The same command line again, without the ticket: the depot serves
    // through the gateway whose address it kept.
    let again = depot(dir.path());
    again.wait_for(REGISTERED);
    let apps = gateway.apps();
    assert!(
        apps.iter()
            .any(|app| app.name == kuri_pub::APP && app.online),
        "{apps:?}"
    );
    node.shutdown().await;
}
