//! The builder program as a supervisor runs it, on loopback with a home's
//! gateway and a depot behind it: it pairs its two nodes from the tickets
//! left in its state once, and a phone paired with the gateway converses
//! with it and finds the candidate in the depot. The agent and the build
//! sandbox are stand-in scripts named by the configuration, as the real
//! ones are; what is real is the program, both nodes, and the gateway.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{Client, Gateway, Node, Pairing, PeerSet, Relays, Value};
use kuri_pub::chat::{self, ChatArgs, Event, Items, Message};
use kuri_pub::methods::{self, ManifestArgs, ManifestReply, PublishArgs, PutArgs, PutResult};
use kuri_pub::{Channel, Digest, Kind, ManifestBuilder, Name, Origin, Version};
use kuri_pub_depot::{Depot, DepotService, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PATIENCE: Duration = Duration::from_secs(40);
const MINUTE: Duration = Duration::from_secs(60);
const REGISTERED: &str = "registered with the gateway";
const REACHED: &str = "reached pub through the gateway";

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// A running builder and the lines it writes to stderr; killed when dropped.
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
    /// Waits for a line containing each of `needles`, and fails the test
    /// with what the builder said if one does not come.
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
                Err(_) => panic!("no {left:?} in what the builder said: {said:#?}"),
            }
        }
    }
}

fn builder(config: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-build"))
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the builder starts");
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

/// Stands in for `agent-sandbox.sh` with Claude Code in it: writes every
/// request into the tree's page and answers as Claude Code would.
const AGENT: &str = r#"tree=$1 io=$2
sed -n '/^--- request/{n;p}' "$io/prompt" > "$tree/page.txt"
printf '{"is_error":false,"result":"wrote %s"}\n' "$(tail -1 "$tree/page.txt")" > "$io/answer.json"
"#;

/// Stands in for `build-sandbox.sh build ENV TREE`: the page becomes the
/// output.
const SANDBOX: &str = r#"tree=$3
mkdir -p "$tree/out" && cp "$tree/page.txt" "$tree/out/index.txt" && echo built
"#;

/// A configuration in `dir`, every path in it relative, and the stand-ins.
fn configure(dir: &Path) {
    std::fs::write(dir.join("agent.sh"), AGENT).unwrap();
    std::fs::write(dir.join("sandbox.sh"), SANDBOX).unwrap();
    std::fs::create_dir_all(dir.join("env")).unwrap();
    std::fs::write(dir.join("env/toolchains"), "").unwrap();
    std::fs::write(dir.join("program"), "").unwrap();
    std::fs::write(dir.join("credentials.json"), "{}").unwrap();
    std::fs::write(
        dir.join("build.toml"),
        r#"state = "state"
[agent]
script = "agent.sh"
program = "program"
credentials = "credentials.json"
allow = ["model.invalid:443"]
[sandbox]
script = "sandbox.sh"
env = "env"
"#,
    )
    .unwrap();
}

/// A home on loopback: a gateway that pairs phones and back ends, and a
/// depot behind it.
struct Home {
    gateway: Gateway,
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
        Home {
            gateway,
            phones,
            gateway_node,
            _depot: depot_node,
            _store: store,
        }
    }

    /// Leaves both tickets in the builder's state under `dir`.
    fn tickets(&self, dir: &Path) {
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let at = self.gateway_node.bound_addr();
        let back_end = self.gateway.pairing().issue(at.clone(), MINUTE);
        std::fs::write(state.join("gateway.ticket"), format!("{back_end}\n")).unwrap();
        let device = self.phones.issue(at, MINUTE);
        std::fs::write(state.join("home.ticket"), format!("{device}\n")).unwrap();
    }

    /// A phone paired with the gateway, and its clients of `pub` and
    /// `pub-build` there.
    async fn phone(&self) -> (Node, Client, Client) {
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
        let depot = phone.connect(at.clone(), kuri_pub::APP).await.unwrap();
        let builder = phone.connect(at, chat::APP).await.unwrap();
        (phone, depot, builder)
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
        .unwrap();
    let _ = io.send.write_all(bytes).await;
    let _ = io.send.shutdown().await;
    let mut reply = Vec::new();
    io.recv.read_to_end(&mut reply).await.unwrap();
    ciborium::from_reader::<PutResult, _>(reply.as_slice())
        .unwrap()
        .into_result()
        .unwrap();
    digest
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name() -> Name {
    Name::new("page").unwrap()
}

/// Publishes page 1.0, built from a source tree.
async fn publish_base(depot: &Client) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("kuri-pub.build"),
        "build = \"b\"\ntest = \"t\"\nout = \"out\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("page.txt"), "base\n").unwrap();
    let mut tree = Vec::new();
    kuri_pub::tree::write(dir.path(), &|_, _| false, &mut tree).unwrap();
    let source = put(depot, &tree).await;
    let page = put(depot, b"base\n").await;
    let manifest = ManifestBuilder::new(&kind(), &name(), &Version::new("1.0").unwrap())
        .file("index.txt", &page, 5)
        .origin(&Origin::Build { source })
        .build()
        .unwrap();
    depot
        .call(
            methods::PUBLISH,
            Value::serialized(&PublishArgs {
                manifest: manifest.value().clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
}

/// Opens `chat` on page 1.0, says `words`, and reads every event.
async fn converse(builder: &Client, words: &[&str]) -> Vec<Event> {
    let args = ChatArgs {
        kind: kind(),
        name: name(),
        version: Version::new("1.0").unwrap(),
    };
    let mut io = builder
        .open(chat::CHAT, Value::serialized(&args).unwrap())
        .await
        .unwrap();
    for w in words {
        let item = Message { say: (*w).into() }.encode().unwrap();
        io.send.write_all(&item).await.unwrap();
    }
    io.send.shutdown().await.unwrap();
    let mut items = Items::new();
    let mut events = Vec::new();
    let mut buf = vec![0u8; 4096];
    loop {
        let n = io.recv.read(&mut buf).await.unwrap();
        if n == 0 {
            return events;
        }
        items.push(&buf[..n]);
        while let Some(v) = items.take_item().unwrap() {
            events.extend(Event::read(&v).unwrap());
        }
    }
}

async fn preview(depot: &Client) -> String {
    let reply: ManifestReply = depot
        .call(
            methods::MANIFEST,
            Value::serialized(&ManifestArgs {
                kind: kind(),
                name: name(),
                version: None,
                channel: Some(Channel::new("preview").unwrap()),
            })
            .unwrap(),
        )
        .await
        .unwrap()
        .deserialized()
        .unwrap();
    reply.version
}

#[tokio::test(flavor = "multi_thread")]
async fn tickets_pair_both_nodes_once_and_a_phone_converses_through_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path());
    let config = dir.path().join("build.toml");
    let home = Home::new().await;

    // No tickets and nothing kept: it says where to leave one, and stops.
    builder(&config).wait_for(&["leave a ticket from the gateway"]);

    home.tickets(dir.path());
    let first = builder(&config);
    first.wait_for(&[REGISTERED, REACHED]);
    let state = dir.path().join("state");
    for used in ["gateway.ticket", "home.ticket"] {
        assert!(!state.join(used).exists(), "{used} is removed");
    }
    for kept in ["gateway", "home", "backend.key", "client.key"] {
        assert!(state.join(kept).exists(), "{kept} is kept");
    }

    let (_phone, depot, chat_client) = home.phone().await;
    publish_base(&depot).await;
    let events = converse(&chat_client, &["blue"]).await;
    assert!(
        events.contains(&Event::Say("wrote blue".into())),
        "{events:?}"
    );
    assert!(
        matches!(events.last(), Some(Event::Candidate(c)) if c.version == "1.0+p1"),
        "{events:?}"
    );
    assert_eq!(preview(&depot).await, "1.0+p1");
    drop(first);

    // The same command line, with no tickets: it serves again, and the next
    // candidate counts from what the depot holds.
    let again = builder(&config);
    again.wait_for(&[REGISTERED, REACHED]);
    let (_phone, depot, chat_client) = home.phone().await;
    let events = converse(&chat_client, &["green"]).await;
    assert!(
        matches!(events.last(), Some(Event::Candidate(c)) if c.version == "1.0+p2"),
        "{events:?}"
    );
    assert_eq!(preview(&depot).await, "1.0+p2");
}
