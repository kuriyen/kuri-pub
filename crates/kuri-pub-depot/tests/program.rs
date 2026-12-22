//! The depot program run as a supervisor runs it, with the same command line
//! at every start: behind a gateway, and listening.

use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use kuri_link::{
    CallError, FaultCode, Gateway, Node, NodeKey, PeerAddr, PeerSet, Relays, Ticket, Value,
};

const PATIENCE: Duration = Duration::from_secs(40);
const REGISTERED: &str = "registered with the gateway";

/// A running depot and the lines it writes to stderr and stdout; killed when
/// dropped.
struct Running {
    child: Child,
    lines: Receiver<String>,
    out: Receiver<String>,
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

    /// The ticket the depot prints.
    fn ticket(&self) -> Ticket {
        let line = tokio::task::block_in_place(|| self.out.recv_timeout(PATIENCE))
            .expect("the depot prints a ticket");
        line.parse().expect("what the depot printed is a ticket")
    }
}

/// Every line `from` gives, as it comes.
fn lines_of(from: impl Read + Send + 'static) -> Receiver<String> {
    let (send, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

/// The depot program with `args`, and the store and key in `dir`.
fn run(dir: &Path, args: &[&str]) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-depot"))
        .arg("--store")
        .arg(dir.join("store"))
        .arg("--key")
        .arg(dir.join("key"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the depot starts");
    let lines = lines_of(child.stderr.take().expect("piped"));
    let out = lines_of(child.stdout.take().expect("piped"));
    Running { child, lines, out }
}

/// The depot behind a gateway, with its store, key, gateway address and
/// ticket file all in `dir`.
fn depot(dir: &Path) -> Running {
    let gateway = dir.join("gateway.addr");
    let ticket = dir.join("gateway-ticket");
    run(
        dir,
        &[
            "--gateway",
            gateway.to_str().unwrap(),
            "--gateway-ticket-file",
            ticket.to_str().unwrap(),
        ],
    )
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

/// The depot listening at `at`, keeping the devices it pairs in `dir`, with
/// `more` flags.
fn listening(dir: &Path, at: SocketAddr, more: &[&str]) -> Running {
    let peers = dir.join("peers");
    let at = at.to_string();
    let mut args = vec!["--peers", peers.to_str().unwrap(), "--bind", &at];
    args.extend(more);
    run(dir, &args)
}

/// A port on the loopback that nothing holds now, so that a depot can come
/// back at the address it had.
fn free_loopback() -> SocketAddr {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|socket| socket.local_addr())
        .expect("a free port")
}

async fn device() -> Node {
    Node::builder()
        .secret_key(NodeKey::generate())
        .relays(Relays::None)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .bind()
        .await
        .expect("the device binds")
}

async fn kinds(device: &Node, depot: &PeerAddr) -> Result<Value, CallError> {
    let ask = async {
        let client = device
            .connect(depot.clone(), kuri_pub::APP)
            .await
            .expect("the device connects");
        client
            .call(kuri_pub::methods::KINDS, Value::Map(Vec::new()))
            .await
    };
    tokio::time::timeout(PATIENCE, ask)
        .await
        .expect("an answer in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_depot_that_has_paired_prints_no_ticket_unless_asked() {
    let dir = tempfile::tempdir().unwrap();
    let at = free_loopback();

    let first = listening(dir.path(), at, &[]);
    let ticket = first.ticket();
    let paired = device().await;
    let depot = paired.pair(&ticket).await.expect("the device pairs");
    kinds(&paired, &depot)
        .await
        .expect("the paired device is served");
    drop(first);

    // The same command line again: the depot serves the device it paired,
    // and opens no way in for another.
    let again = listening(dir.path(), at, &[]);
    again.wait_for("serving");
    // A ticket is printed before that line, so it would be here by now.
    let printed = tokio::task::block_in_place(|| again.out.recv_timeout(Duration::from_secs(1)));
    assert!(printed.is_err(), "a ticket nobody asked for: {printed:?}");
    kinds(&paired, &depot)
        .await
        .expect("the paired device is served after a restart");
    let stranger = device().await;
    match kinds(&stranger, &depot).await {
        Err(CallError::Fault(fault)) => assert_eq!(fault.code, FaultCode::Denied, "{fault}"),
        other => panic!("a device that never paired got {other:?}"),
    }
    drop(again);

    // Asked, it prints a ticket, which pairs one more device.
    let asked = listening(dir.path(), at, &["--pair"]);
    let ticket = asked.ticket();
    stranger.pair(&ticket).await.expect("the device pairs");
    kinds(&stranger, &depot)
        .await
        .expect("the device paired on --pair is served");
    kinds(&paired, &depot)
        .await
        .expect("the first device is served still");
    drop(asked);
    paired.shutdown().await;
    stranger.shutdown().await;
}

/// Which ticket paired a peer decides whether the depot takes its word for
/// who asks: an offer said to be the builder's gets as far as its manifest,
/// which is none, or no further than who asks.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_peer_paired_as_the_facade_is_believed() {
    use kuri_pub::methods::{self, OnBehalf};
    let dir = tempfile::tempdir().unwrap();
    let at = free_loopback();
    let text = |s: &str| Value::Text(s.into());
    let offer = Value::serialized(&OnBehalf {
        claims: Value::Map(vec![
            (text("service"), text("builder")),
            (text("role"), text("service")),
        ]),
        method: methods::OFFER.into(),
        args: Value::Map(Vec::new()),
    })
    .unwrap();
    for (flag, code) in [
        ("--pair-facade", kuri_pub::Code::BadManifest),
        ("--pair", kuri_pub::Code::ReadOnly),
    ] {
        let depot = listening(dir.path(), at, &[flag]);
        let ticket = depot.ticket();
        let peer = device().await;
        let addr = peer.pair(&ticket).await.expect("the peer pairs");
        kinds(&peer, &addr).await.expect("the peer is served");
        let client = peer.connect(addr, kuri_pub::APP).await.unwrap();
        let answer = client.call(methods::ON_BEHALF, offer.clone()).await;
        match answer.unwrap_err() {
            CallError::Fault(f) => {
                assert_eq!(kuri_pub::Fault::parse(&f.message).code, code, "{flag}: {f}")
            }
            other => panic!("{flag}: {other}"),
        }
        drop(depot);
        peer.shutdown().await;
    }
}
