//! The follower program as a supervisor runs it, on loopback with a home's
//! gateway and a depot behind it: it pairs from the ticket left in its
//! state once, serves what `stable` points at, and follows it when it
//! moves, started again with the same command line too.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{Client, Gateway, Node, Pairing, PeerSet, Relays};
use kuri_pub::{Channel, Digest, Kind, Manifest, ManifestBuilder, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings};

const PATIENCE: Duration = Duration::from_secs(40);
const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// A running follower and the lines it writes to stderr; killed when
/// dropped.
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
                Err(_) => panic!("no {left:?} in what the follower said: {said:#?}"),
            }
        }
    }
}

fn follower(config: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-follow"))
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the follower starts");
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

struct Home {
    phones: Pairing,
    gateway_node: Node,
    _depot: Node,
    _store: tempfile::TempDir,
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
        let store = tempfile::tempdir().unwrap();
        let depot = Depot::open(store.path(), Settings::default()).unwrap();
        let depot_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .serve(kuri_pub::APP, DepotService(Arc::new(depot)))
            .behind_gateway(gateway_node.bound_addr())
            .bind()
            .await
            .expect("the depot binds");
        depot_node
            .pair_gateway(&gateway.pairing().issue(gateway_node.bound_addr(), MINUTE))
            .await
            .expect("the depot pairs as a back end");
        // Paired is not yet registered: the gateway forwards `pub` to the
        // depot only once it is, and a phone that asks before is told the
        // app is not served.
        depot_node
            .registration()
            .expect("behind a gateway")
            .wait_for(|r| matches!(r, kuri_link::Registration::Registered))
            .await
            .expect("the depot registers");
        Home {
            phones,
            gateway_node,
            _depot: depot_node,
            _store: store,
        }
    }

    /// A phone paired with the gateway, and its client of `pub`.
    async fn phone(&self) -> (Node, Pub) {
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
        let client: Client = phone.connect(at, kuri_pub::APP).await.unwrap();
        (phone, Pub(client))
    }
}

/// Publishes `version` of the page and moves `stable` to it.
async fn release(depot: &Pub, version: &str) -> Manifest {
    let index = format!("<p>{version}</p>\n");
    let digest = Digest::sha256(index.as_bytes());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.html");
    std::fs::write(&path, &index).unwrap();
    depot.put(&digest, &path).await.unwrap();
    let m = ManifestBuilder::new(
        &Kind::new("app").unwrap(),
        &Name::new("page").unwrap(),
        &Version::new(version).unwrap(),
    )
    .file("index.html", &digest, index.len() as u64)
    .origin(&Origin::Upload)
    .build()
    .unwrap();
    depot.publish(&m).await.unwrap();
    depot
        .set_channel(&m, &Channel::new("stable").unwrap(), None)
        .await
        .unwrap();
    m
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_pairs_it_once_and_the_root_follows_stable() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("follow.toml");
    std::fs::write(
        &config,
        "state = \"state\"\nkind = \"app\"\nname = \"page\"\nevery_secs = 1\n\
         [[follow]]\nchannel = \"stable\"\nroot = \"www/stable\"\n",
    )
    .unwrap();
    let home = Home::new().await;
    let (_phone, depot) = home.phone().await;
    release(&depot, "1.0").await;

    // No ticket and nothing kept: it says where to leave one.
    follower(&config).wait_for(&["leave a ticket from the gateway"]);

    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let ticket = home.phones.issue(home.gateway_node.bound_addr(), MINUTE);
    std::fs::write(state.join("home.ticket"), format!("{ticket}\n")).unwrap();
    let first = follower(&config);
    first.wait_for(&["stable at", "serving page 1.0"]);
    assert!(!state.join("home.ticket").exists(), "the ticket is removed");
    let root = dir.path().join("www/stable");
    assert_eq!(
        std::fs::read_to_string(root.join("index.html")).unwrap(),
        "<p>1.0</p>\n"
    );

    release(&depot, "1.1").await;
    first.wait_for(&["serving page 1.1"]);
    assert_eq!(
        std::fs::read_to_string(root.join("index.html")).unwrap(),
        "<p>1.1</p>\n"
    );
    drop(first);

    // The same command line, no ticket: it follows on from where it was.
    let again = follower(&config);
    again.wait_for(&["reached pub"]);
    release(&depot, "1.2").await;
    again.wait_for(&["serving page 1.2"]);
    assert_eq!(
        std::fs::read_to_string(root.join("index.html")).unwrap(),
        "<p>1.2</p>\n"
    );
}
