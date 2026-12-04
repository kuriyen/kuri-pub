//! The facade program as a supervisor runs it, with the same command line at
//! every start, between a home's gateway and a depot on loopback: it pairs
//! with each from a ticket file once, and a phone paired with the gateway
//! reaches the depot through it.

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use kuri_link::{Client, Gateway, Node, NodeKey, Pairing, PeerSet, Relays, Value};
use kuri_pub::Digest;
use kuri_pub::methods::{self, GetArgs, HasArgs, PutArgs, PutResult};
use kuri_pub_depot::{Depot, DepotService, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PATIENCE: Duration = Duration::from_secs(40);
const MINUTE: Duration = Duration::from_secs(60);
const REGISTERED: &str = "registered with the gateway";
const REACHED: &str = "reached the depot";

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// A running facade and the lines it writes to stderr; killed when dropped.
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
    /// Waits for a line containing each of `needles`, in any order, and fails
    /// the test with what the facade said if one does not come.
    fn wait_for(&self, needles: &[&str]) {
        let deadline = Instant::now() + PATIENCE;
        let mut left: Vec<&str> = needles.to_vec();
        let mut said = Vec::new();
        while !left.is_empty() {
            let wait = deadline.saturating_duration_since(Instant::now());
            match tokio::task::block_in_place(|| self.lines.recv_timeout(wait)) {
                Ok(line) => {
                    left.retain(|needle| !line.contains(needle));
                    said.push(line);
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!("no {left:?} within {PATIENCE:?}; the facade said {said:#?}")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("the facade ended without {left:?}; it said {said:#?}")
                }
            }
        }
    }
}

/// The facade with its key, both addresses and both ticket files in `dir`.
fn facade(dir: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-facade"))
        .arg("--depot")
        .arg(dir.join("depot.addr"))
        .arg("--depot-ticket-file")
        .arg(dir.join("depot-ticket"))
        .arg("--gateway")
        .arg(dir.join("gateway.addr"))
        .arg("--gateway-ticket-file")
        .arg(dir.join("gateway-ticket"))
        .arg("--key")
        .arg(dir.join("key"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the facade starts");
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

/// A home on loopback: a gateway that pairs phones, and a depot that pairs
/// the devices that redeem its tickets.
struct Home {
    gateway: Gateway,
    phones: Pairing,
    gateway_node: Node,
    store: tempfile::TempDir,
    depot_pairing: Pairing,
    depot_key: NodeKey,
    depot_node: Option<Node>,
}

impl Home {
    async fn new() -> Home {
        let gateway = Gateway::new(PeerSet::default());
        let phones = Pairing::new(PeerSet::default());
        let gateway_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .pairing(phones.clone())
            .gateway(gateway.clone())
            .bind()
            .await
            .expect("the gateway binds");
        let mut home = Home {
            gateway,
            phones,
            gateway_node,
            store: tempfile::tempdir().unwrap(),
            depot_pairing: Pairing::new(PeerSet::default()),
            depot_key: NodeKey::generate(),
            depot_node: None,
        };
        home.start_depot(loopback()).await;
        home
    }

    /// Starts the depot at `at`, with the same key, store and paired devices
    /// as before.
    async fn start_depot(&mut self, at: SocketAddr) {
        let depot = Depot::open(self.store.path(), Settings::default()).expect("the depot opens");
        let node = Node::builder()
            .secret_key(self.depot_key.clone())
            .relays(Relays::None)
            .bind_addr(at)
            .pairing(self.depot_pairing.clone())
            .serve(kuri_pub::APP, DepotService(Arc::new(depot)))
            .bind()
            .await
            .expect("the depot binds");
        self.depot_node = Some(node);
    }

    /// Stops the depot, and returns where it was, to start it there again.
    async fn stop_depot(&mut self) -> SocketAddr {
        let node = self.depot_node.take().expect("the depot runs");
        let at = *node.bound_addr().addrs.first().expect("bound");
        node.shutdown().await;
        at
    }

    fn depot(&self) -> &Node {
        self.depot_node.as_ref().expect("the depot runs")
    }

    /// Puts both tickets where the facade in `dir` looks for them.
    fn tickets(&self, dir: &Path) {
        let gateway = self
            .gateway
            .pairing()
            .issue(self.gateway_node.bound_addr(), MINUTE);
        std::fs::write(dir.join("gateway-ticket"), format!("{gateway}\n")).unwrap();
        let depot = self.depot_pairing.issue(self.depot().bound_addr(), MINUTE);
        std::fs::write(dir.join("depot-ticket"), format!("{depot}\n")).unwrap();
    }

    /// A phone paired with the gateway, and its client of `pub` there.
    async fn phone(&self) -> (Node, Client) {
        let phone = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .bind()
            .await
            .expect("the phone binds");
        let at = self.gateway_node.bound_addr();
        phone
            .pair(&self.phones.issue(at.clone(), MINUTE))
            .await
            .expect("the phone pairs");
        let client = phone
            .connect(at, kuri_pub::APP)
            .await
            .expect("the phone connects");
        (phone, client)
    }
}

async fn put(client: &Client, bytes: &[u8]) -> Digest {
    let digest = Digest::sha256(bytes);
    let args = PutArgs {
        digest: digest.clone(),
        size: bytes.len() as u64,
    };
    let mut io = client
        .open(methods::PUT, Value::serialized(&args).unwrap())
        .await
        .expect("put is accepted");
    io.send.write_all(bytes).await.unwrap();
    io.send.shutdown().await.unwrap();
    let mut answer = Vec::new();
    io.recv.read_to_end(&mut answer).await.unwrap();
    let result: PutResult = ciborium::from_reader(answer.as_slice()).unwrap();
    assert!(result.into_result().expect("the blob is stored"));
    digest
}

async fn get(client: &Client, digest: &Digest) -> Vec<u8> {
    let args = GetArgs {
        digest: digest.clone(),
        offset: None,
    };
    let mut io = client
        .open(methods::GET, Value::serialized(&args).unwrap())
        .await
        .expect("get is accepted");
    io.send.shutdown().await.unwrap();
    let mut out = Vec::new();
    io.recv.read_to_end(&mut out).await.unwrap();
    out
}

async fn has(client: &Client, digest: &Digest) -> bool {
    let args = HasArgs {
        digests: vec![digest.clone()],
    };
    let answer: Vec<bool> = client
        .call_typed(methods::HAS, &args)
        .await
        .expect("has is answered");
    answer[0]
}

#[tokio::test(flavor = "multi_thread")]
async fn tickets_pair_the_facade_once_and_every_start_serves_the_depot() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new().await;

    // Neither peer known: nothing is paired, and the facade says which first.
    facade(dir.path()).wait_for(&["pair with the gateway first"]);
    let gateway_ticket = home
        .gateway
        .pairing()
        .issue(home.gateway_node.bound_addr(), MINUTE);
    std::fs::write(
        dir.path().join("gateway-ticket"),
        format!("{gateway_ticket}\n"),
    )
    .unwrap();
    facade(dir.path()).wait_for(&["pair with the depot first"]);
    assert!(
        dir.path().join("gateway-ticket").exists(),
        "a facade that cannot start uses no ticket"
    );

    home.tickets(dir.path());
    let first = facade(dir.path());
    first.wait_for(&[REGISTERED, REACHED]);
    for used in ["gateway-ticket", "depot-ticket"] {
        assert!(!dir.path().join(used).exists(), "{used} is removed");
    }
    for kept in ["gateway.addr", "depot.addr", "key"] {
        assert!(dir.path().join(kept).exists(), "{kept} is kept");
    }

    // A phone paired with the gateway reaches the depot through the facade,
    // streams both ways included.
    let (_phone, client) = home.phone().await;
    let digest = put(&client, b"through the facade").await;
    assert!(has(&client, &digest).await);
    assert_eq!(get(&client, &digest).await, b"through the facade");
    drop(first);

    // The same command line, with no tickets: it serves again.
    let again = facade(dir.path());
    again.wait_for(&[REGISTERED, REACHED]);
    let (_phone, client) = home.phone().await;
    assert!(has(&client, &digest).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_depot_out_of_reach_at_start_is_dialed_until_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let mut home = Home::new().await;
    home.tickets(dir.path());
    facade(dir.path()).wait_for(&[REGISTERED, REACHED]);
    let at = home.stop_depot().await;

    // The facade starts all the same, serves through the gateway, and
    // answers that its storage is out of reach.
    let running = facade(dir.path());
    running.wait_for(&[REGISTERED, "the depot is out of reach"]);
    let (_phone, client) = home.phone().await;
    let refused = client
        .call(methods::KINDS, Value::Map(Vec::new()))
        .await
        .expect_err("no depot to answer");
    assert!(refused.to_string().contains("storage: "), "{refused}");

    home.start_depot(at).await;
    running.wait_for(&[REACHED]);
    client
        .call(methods::KINDS, Value::Map(Vec::new()))
        .await
        .expect("the depot answers through the facade");
}
