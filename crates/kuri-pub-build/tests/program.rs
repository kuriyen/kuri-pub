//! The builder program as a supervisor runs it, on loopback with a home's
//! gateway and a depot behind it: it pairs its two nodes from the tickets
//! left in its state once, and a person's agent, paired with the gateway,
//! fetches a source through it, changes it and hands it in. The build sandbox
//! and the search for secrets are stand-in scripts named by the
//! configuration, as the real ones are; what is real is the program, the
//! nodes, the gateway, and the agent's side.
//!
//! The second test is the whole loop: a candidate its person looks at and
//! someone else does not find, kept by an owner, seen by the page's server,
//! found broken, and taken back.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{
    AuthRequest, Authorizer, BoxFuture, Caller, Denied, Gateway, Given, Household, Node, PairedAs,
    Pairing, PeerSet, Person, Relays, Role, Scope, Value,
};
use kuri_pub::build::Event;
use kuri_pub::{Channel, Code, Digest, Kind, Manifest, ManifestBuilder, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::build::Builder;
use kuri_pub_client::home::reach;
use kuri_pub_depot::{Depot, DepotService, Settings};
use kuri_pub_follow::follow::Follow;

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

/// Stands in for `build-sandbox.sh build ENV TREE`: the page becomes the
/// output.
const SANDBOX: &str = r#"tree=$3
mkdir -p "$tree/out" && cp "$tree/page.txt" "$tree/out/index.txt" && echo built
"#;

/// Stands in for the program that finds the agent's secrets.
const CHECK: &str = r#"#!/bin/sh
person=$1; shift
grep -rl "login of $person" "$@" && exit 1 || exit 0
"#;

/// A configuration in `dir`, every path in it relative, and the stand-ins.
fn configure(dir: &Path) {
    std::fs::write(dir.join("sandbox.sh"), SANDBOX).unwrap();
    std::fs::write(dir.join("check.sh"), CHECK).unwrap();
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(dir.join("check.sh"), runs).unwrap();
    std::fs::create_dir_all(dir.join("env")).unwrap();
    std::fs::write(dir.join("env/toolchains"), "").unwrap();
    std::fs::write(
        dir.join("build.toml"),
        r#"state = "state"
apps = ["app/page"]
[check]
program = "check.sh"
[sandbox]
script = "sandbox.sh"
env = "env"
"#,
    )
    .unwrap();
}

/// Admits the gateway's paired keys as it does, and says of one paired as the
/// service `agent-WHO` what a gateway says of an agent paired for WHO, which
/// the Kuri Link this is built with cannot pair yet.
struct WithAgents(PeerSet);

impl Authorizer for WithAgents {
    fn authorize<'a>(&'a self, req: AuthRequest<'a>) -> BoxFuture<'a, Result<Caller, Denied>> {
        Box::pin(async move {
            let mut caller = self.0.authorize(req).await?;
            let service = caller.service().map(|s| s.as_str().to_owned());
            if let Some(person) = service.as_deref().and_then(|s| s.strip_prefix("agent-")) {
                let said = [("agent", "tinker"), ("for", person), ("role", "agent")];
                let said = said.map(|(k, v)| (Value::Text(k.into()), Value::Text(v.into())));
                caller.claims = Value::Map(said.to_vec());
            }
            Ok(caller)
        })
    }
}

/// A home on loopback: a gateway that pairs phones and back ends, and a
/// depot behind it. Ana owns it; Bo and Cy live there.
struct Home {
    gateway: Gateway,
    phones: Pairing,
    gateway_node: Node,
    _depot: Node,
    dir: tempfile::TempDir,
}

fn person(name: &str) -> Person {
    Person::new(name).unwrap()
}

impl Home {
    async fn new() -> Home {
        let household = Household::new();
        let given = Given::from_words(1, ["ana=owner", "bo=adult", "cy=adult"]).unwrap();
        household.set(given).unwrap();
        let peers = PeerSet::default().with_household(household);
        let gateway = Gateway::new(PeerSet::default());
        let phones = Pairing::new(peers.clone());
        let gateway_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .authorizer(WithAgents(peers))
            .pairing(phones.clone())
            .gateway(gateway.clone())
            .bind()
            .await
            .expect("the gateway binds");
        let dir = tempfile::tempdir().unwrap();
        let depot = Depot::open(&dir.path().join("depot"), Settings::default()).unwrap();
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
            gateway,
            phones,
            gateway_node,
            _depot: depot_node,
            dir,
        }
    }

    /// Leaves a ticket at `file` that pairs its holder as `paired`.
    fn ticket(&self, file: &Path, scope: Scope, paired: PairedAs) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let at = self.gateway_node.bound_addr();
        let ticket = self.phones.issue_as(at, MINUTE, scope, paired);
        std::fs::write(file, format!("{ticket}\n")).unwrap();
    }

    /// Leaves both tickets in the builder's state under `dir`.
    fn tickets(&self, dir: &Path) {
        let state = dir.join("state");
        let builder = PairedAs::Service(person("builder"));
        self.ticket(&state.join("home.ticket"), Scope::all(), builder);
        let at = self.gateway_node.bound_addr();
        let back_end = self.gateway.pairing().issue(at, MINUTE);
        std::fs::write(state.join("gateway.ticket"), format!("{back_end}\n")).unwrap();
    }

    /// A client of `app` with a pairing of its own, as `paired`.
    async fn client(&self, app: &str, paired: PairedAs) -> (Node, kuri_link::Client) {
        let state = tempfile::tempdir_in(self.dir.path()).unwrap().keep();
        let scope = Scope::only([app]).unwrap();
        self.ticket(&state.join("home.ticket"), scope, paired);
        let (node, at) = reach(&state).await.unwrap();
        let client = node.connect(at, app).await.unwrap();
        (node, client)
    }

    /// `whose` own phone, as a client of the depot.
    async fn phone(&self, whose: &str) -> (Node, Pub) {
        let phone = PairedAs::device(Role::App, Some(person(whose)));
        let (node, client) = self.client(kuri_pub::APP, phone).await;
        (node, Pub(client))
    }

    /// The agent that acts for `whom`, as a client of the builder.
    async fn agent(&self, whom: &str) -> (Node, Builder) {
        let app = kuri_pub::build::app_for(&kind(), &name()).unwrap();
        let agent = PairedAs::Service(person(&format!("agent-{whom}")));
        let (node, client) = self.client(&app, agent).await;
        (node, Builder(client))
    }
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name() -> Name {
    Name::new("page").unwrap()
}

/// Publishes page 1.0, built from a source tree, and puts it in use.
async fn publish_base(depot: &Pub) -> Manifest {
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    std::fs::create_dir(&tree).unwrap();
    let recipe = "build = \"b\"\ntest = \"t\"\nout = \"out\"\n";
    std::fs::write(tree.join("kuri-pub.build"), recipe).unwrap();
    std::fs::write(tree.join("page.txt"), "base\n").unwrap();
    let mut packed = Vec::new();
    kuri_pub::tree::write(&tree, &|_, _| false, &mut packed).unwrap();
    let source = Digest::sha256(&packed);
    let file = dir.path().join("source.tar");
    std::fs::write(&file, packed).unwrap();
    depot.put(&source, &file).await.unwrap();
    let page = Digest::sha256(b"base\n");
    depot.put(&page, &tree.join("page.txt")).await.unwrap();
    let manifest = ManifestBuilder::new(&kind(), &name(), &Version::new("1.0").unwrap())
        .file("index.txt", &page, 5)
        .origin(&Origin::Build { source })
        .build()
        .unwrap();
    depot.publish(&manifest).await.unwrap();
    let stable = Channel::new("stable").unwrap();
    depot.set_channel(&manifest, &stable, None).await.unwrap();
    manifest
}

/// Fetches the version in use into `tree`, writes `page` as its page, and
/// hands it in: the last event.
async fn change(builder: &Builder, tree: &Path, page: &str) -> Event {
    builder.fetch(None, tree).await.unwrap();
    std::fs::write(tree.join("page.txt"), page).unwrap();
    make(builder, tree).await
}

async fn make(builder: &Builder, tree: &Path) -> Event {
    let asked = vec!["another page".into()];
    let agent = Some("tinker".into());
    builder.make(tree, asked, agent, &mut |_| {}).await.unwrap()
}

fn version_of(event: Event) -> Version {
    match event {
        Event::Made(made) => Version::new(&made.version).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tickets_pair_both_nodes_once_and_an_agent_hands_a_change_in() {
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

    let (_ana, depot) = home.phone("ana").await;
    publish_base(&depot).await;
    let (_agent, bos) = home.agent("bo").await;
    let tree = dir.path().join("tree");
    // A tree not fetched cannot be handed in: of what version would it be?
    let asked = vec!["x".into()];
    let made = bos.make(&tree, asked, None, &mut |_| {}).await;
    assert!(made.unwrap_err().to_string().contains("fetch"));
    let event = change(&bos, &tree, "his page, and the login of bo\n").await;
    let Event::Failed(why) = event else {
        panic!("{event:?}");
    };
    assert!(why.contains("secret") && why.contains("page.txt"), "{why}");
    // Put right in the same directory. Git's own is left out of it.
    std::fs::write(tree.join("page.txt"), "his page\n").unwrap();
    std::fs::create_dir(tree.join(".git")).unwrap();
    std::fs::write(tree.join(".git/HEAD"), "x").unwrap();
    let version = version_of(make(&bos, &tree).await);
    assert_eq!(version.as_str(), "1.0+p1");
    let again = dir.path().join("again");
    bos.fetch(Some(version), &again).await.unwrap();
    let page = std::fs::read_to_string(again.join("page.txt")).unwrap();
    assert!(page == "his page\n" && !again.join(".git").exists());
    drop(first);

    // The same command line, with no tickets: it serves again, and the next
    // candidate counts from what the depot holds.
    let second = builder(&config);
    second.wait_for(&[REGISTERED, REACHED]);
    let (_agent, cys) = home.agent("cy").await;
    let event = change(&cys, &dir.path().join("cys"), "her page\n").await;
    assert_eq!(version_of(event).as_str(), "1.0+p2");
}

/// What a follower of `stable` serves now, after one look.
async fn served(depot: &Pub, root: &Path) -> String {
    let follow = Follow {
        kind: kind(),
        name: name(),
        channel: Channel::new("stable").unwrap(),
        root: root.to_owned(),
    };
    follow.once(depot).await.unwrap();
    std::fs::read_to_string(follow.root.join("index.txt")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_is_looked_at_kept_and_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    configure(dir.path());
    let home = Home::new().await;
    home.tickets(dir.path());
    let running = builder(&dir.path().join("build.toml"));
    running.wait_for(&[REGISTERED, REACHED]);

    // The page in use, 1.0, as its server serves it.
    let (_ana, anas) = home.phone("ana").await;
    let base = publish_base(&anas).await;
    let follower = PairedAs::Service(person("follower"));
    let (_server, server) = home.client(kuri_pub::APP, follower).await;
    let (server, www) = (Pub(server), dir.path().join("www"));
    assert_eq!(served(&server, &www).await, "base\n");

    let (_agent, bos) = home.agent("bo").await;
    let version = version_of(change(&bos, &dir.path().join("tree"), "broken\n").await);
    // Nothing moved. Bo sees his candidate and Ana, who owns the home, does;
    // Cy finds none.
    assert_eq!(served(&server, &www).await, "base\n");
    let (_bo, bos_phone) = home.phone("bo").await;
    let (_cy, cys_phone) = home.phone("cy").await;
    for phone in [&bos_phone, &anas] {
        let seen = phone.manifest(&kind(), &name(), &version).await.unwrap();
        assert_eq!(seen.files()[0].digest, Digest::sha256(b"broken\n"));
    }
    let e = cys_phone.manifest(&kind(), &name(), &version).await;
    assert_eq!(e.unwrap_err().code, Code::NotFound);

    // Ana keeps it, from where the channel was just seen, and it is everyone's.
    let stable = Channel::new("stable").unwrap();
    let kept = anas.manifest(&kind(), &name(), &version).await.unwrap();
    let seen = anas.on_channel(&kind(), &name(), &stable).await.unwrap();
    anas.set_channel(&kept, &stable, seen.seq).await.unwrap();
    assert_eq!(served(&server, &www).await, "broken\n");
    cys_phone
        .manifest(&kind(), &name(), &version)
        .await
        .unwrap();

    // The page is broken. The version before it is put back from outside the
    // page, and the candidate stays in the depot.
    let seen = anas.on_channel(&kind(), &name(), &stable).await.unwrap();
    assert_eq!(seen.manifest.version(), &version);
    anas.set_channel(&base, &stable, seen.seq).await.unwrap();
    assert_eq!(served(&server, &www).await, "base\n");
    let versions = anas.versions(&kind(), &name()).await.unwrap();
    assert!(versions.contains(version.as_str()));
}
