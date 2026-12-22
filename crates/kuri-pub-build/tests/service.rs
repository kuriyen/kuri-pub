//! The builder on Kuri Link nodes over loopback, relays off: a depot, the
//! builder as its service, and two persons' agents as the builder's clients.
//! The sandbox and the search are stand-ins; what is real is the service, its
//! streams, and every call to the depot.

use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kuri_link::{
    AppError, AuthRequest, Authorizer, BoxFuture, CallError, Caller, Client, Denied, Duplex,
    FaultCode, Node, NodeKey, OpenHandler, Origin as From, PeerId, Relays, Service, Value,
};
use kuri_pub::build::{self, BaseArgs, BaseReply, Event, Items, MakeArgs};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::OFFER;
use kuri_pub::told::{OfPerson, OfVersion, TOLD, Told, ToldReply};
use kuri_pub::{
    Channel, Code, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, Version,
};
use kuri_pub_build::check::Check;
use kuri_pub_build::job::{Built, Sandbox};
use kuri_pub_build::service::{Builder, Settings};
use kuri_pub_client::Pub;
use kuri_pub_client::resident::Home as Reached;
use kuri_pub_depot::{Depot, DepotService, Settings as DepotSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn claims(entries: &[(&str, &str)]) -> Value {
    let mut map: Vec<_> = entries.iter().map(|(k, v)| (text(k), text(v))).collect();
    // Whoever says they are an owner is of the household.
    if entries.contains(&("person", "ana")) {
        map.push((text("household"), Value::Bool(true)));
        map.push((text("owner"), Value::Bool(true)));
    }
    Value::Map(map)
}

fn agent_of(person: &str) -> Value {
    named_agent_of("tinker", person)
}

fn named_agent_of(agent: &str, person: &str) -> Value {
    claims(&[("role", "agent"), ("agent", agent), ("for", person)])
}

struct Known(HashMap<PeerId, Value>);

impl Authorizer for Known {
    fn authorize<'a>(&'a self, req: AuthRequest<'a>) -> BoxFuture<'a, Result<Caller, Denied>> {
        let claims = self.0.get(&req.peer).cloned();
        Box::pin(async move {
            Ok(Caller {
                origin: From::Peer(req.peer),
                claims: claims.ok_or_else(|| Denied("a stranger".into()))?,
            })
        })
    }
}

/// Makes the page the output. A page `fail` fails the build, `break` is a
/// sandbox that cannot run, and `slow` waits until it is let go.
#[derive(Default)]
struct Copy {
    go: AtomicBool,
    at_once: AtomicUsize,
    /// The pages it was given.
    built: Mutex<Vec<String>>,
}

impl Sandbox for Copy {
    fn build(&self, tree: &Path) -> Result<Built, String> {
        assert_eq!(self.at_once.fetch_add(1, Ordering::SeqCst), 0, "one build");
        let page = fs::read_to_string(tree.join("page.txt")).unwrap();
        self.built.lock().unwrap().push(page.clone());
        // Not for ever: a test that failed would wait for this to end.
        let late = Instant::now() + Duration::from_secs(20);
        while page == "slow" && !self.go.load(Ordering::SeqCst) && Instant::now() < late {
            std::thread::sleep(Duration::from_millis(5));
        }
        fs::create_dir_all(tree.join("out")).unwrap();
        fs::write(tree.join("out/index.txt"), &page).unwrap();
        self.at_once.fetch_sub(1, Ordering::SeqCst);
        if page == "break" {
            return Err("the sandbox is not ready".into());
        }
        Ok(Built {
            passed: page != "fail",
            log: b"copied\n".to_vec(),
        })
    }
}

struct Nothing;

impl Check for Nothing {
    fn holds(&self, _: &str, _: &[&Path]) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

/// Stands in for the assistant's bridge: what each person has just said to
/// their agent `tinker`.
#[derive(Clone, Default)]
struct Bridge(Arc<Mutex<HashMap<&'static str, Told>>>);

impl Service for Bridge {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            assert_eq!(method, TOLD);
            assert_eq!(caller.service().unwrap().as_str(), "builder");
            let OfPerson { person, agent } = args.deserialized().unwrap();
            // It has a conversation of Bo's and of no one else.
            if person != "bo" {
                return Err(AppError::Failed("not_linked: no assistant".into()));
            }
            let told = self.0.lock().unwrap().get(person.as_str()).cloned();
            let told = told.filter(|_| agent == "tinker");
            Ok(Value::serialized(&ToldReply { told }).unwrap())
        })
    }
}

/// The depot, whose answers to an offer can be made to wait.
#[derive(Clone)]
struct Gate {
    depot: DepotService,
    shut: Arc<AtomicBool>,
    waiting: Arc<AtomicBool>,
}

impl Service for Gate {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            while method == OFFER && self.shut.load(Ordering::SeqCst) {
                self.waiting.store(true, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Arc::new(self.depot.clone())
                .call(caller, method, args)
                .await
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Arc::new(self.depot.clone()).accept_open(caller, method, args)
    }
}

struct Home {
    dir: tempfile::TempDir,
    sandbox: Arc<Copy>,
    bridge: Bridge,
    gate: Gate,
    /// The builder's client.
    _calls: Arc<Node>,
    /// The depot, as its owner and its tools see it.
    ana: Pub,
    tools: Pub,
    /// The builder, as each of these reaches it for `app/page`.
    bos: Client,
    cys: Client,
    /// Bo himself, not his agent.
    bo: Client,
    /// Bo's agent for `app/other`.
    bos_other: Client,
    /// Another agent of Bo's.
    bos_second: Client,
    /// The home's setup.
    setup: Client,
    nodes: Vec<Node>,
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

fn tree(page: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let recipe = "build = \"b\"\ntest = \"t\"\nout = \"out\"\n";
    fs::write(dir.path().join("kuri-pub.build"), recipe).unwrap();
    fs::write(dir.path().join("page.txt"), page).unwrap();
    let mut tree = Vec::new();
    kuri_pub::tree::write(dir.path(), &|_, _| false, &mut tree).unwrap();
    tree
}

async fn put(depot: &Pub, bytes: &[u8]) -> Digest {
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), bytes).unwrap();
    let digest = Digest::sha256(bytes);
    depot.put(&digest, file.path()).await.unwrap();
    digest
}

/// Publishes `version`, built from a source or uploaded without one.
async fn publish(depot: &Pub, version: &str, built: bool) -> Manifest {
    let source = put(depot, &tree("base")).await;
    let page = put(depot, b"base").await;
    let origin = match built {
        true => Origin::Build { source },
        false => Origin::Upload,
    };
    let m = ManifestBuilder::new(&kind(), &name("page"), &Version::new(version).unwrap())
        .file("index.txt", &page, 4)
        .origin(&origin)
        .build()
        .unwrap();
    depot.publish(&m).await.unwrap();
    m
}

async fn node(key: NodeKey) -> Node {
    Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .bind()
        .await
        .unwrap()
}

async fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let keys: Vec<NodeKey> = (0..8).map(|_| NodeKey::generate()).collect();
    let [
        builder_key,
        ana_key,
        tools_key,
        bos_key,
        cys_key,
        bo_key,
        second_key,
        setup_key,
    ] = &keys[..]
    else {
        unreachable!()
    };
    let to_depot = Known(HashMap::from([
        (
            builder_key.public(),
            claims(&[("role", "service"), ("service", "builder")]),
        ),
        (
            ana_key.public(),
            claims(&[("role", "app"), ("person", "ana")]),
        ),
        (
            tools_key.public(),
            claims(&[("role", "service"), ("service", "tools")]),
        ),
    ]));
    let depot = Depot::open(&dir.path().join("depot"), DepotSettings::default()).unwrap();
    let bridge = Bridge::default();
    let gate = Gate {
        depot: DepotService(Arc::new(depot)),
        shut: Arc::default(),
        waiting: Arc::default(),
    };
    let depot = Node::builder()
        .relays(Relays::None)
        .bind_addr(loopback)
        .authorizer(to_depot)
        .serve(kuri_pub::APP, gate.clone())
        .serve(kuri_pub::tinker::APP, bridge.clone())
        .bind()
        .await
        .unwrap();

    let sandbox = Arc::new(Copy::default());
    let jobs = dir.path().join("jobs");
    fs::create_dir(&jobs).unwrap();
    fs::write(jobs.join("left"), "by an earlier run").unwrap();
    let builder = Builder::new(Settings {
        jobs,
        channel: Channel::new("stable").unwrap(),
        sandbox: sandbox.clone(),
        check: Arc::new(Nothing),
    })
    .unwrap();
    let to_builder = Known(HashMap::from([
        (bos_key.public(), agent_of("bo")),
        (cys_key.public(), agent_of("cy")),
        (second_key.public(), named_agent_of("second", "bo")),
        (
            setup_key.public(),
            claims(&[("role", "service"), ("service", "setup")]),
        ),
        (
            bo_key.public(),
            claims(&[("role", "app"), ("person", "bo")]),
        ),
    ]));
    let app = |n: &str| build::app_for(&kind(), &name(n)).unwrap();
    let builder_node = Node::builder()
        .relays(Relays::None)
        .bind_addr(loopback)
        .authorizer(to_builder)
        .serve(&app("page"), builder.served_for(kind(), name("page")))
        .serve(&app("other"), builder.served_for(kind(), name("other")))
        .bind()
        .await
        .unwrap();
    let calls = Arc::new(node(builder_key.clone()).await);
    let to = calls.connect(depot.bound_addr(), kuri_pub::APP);
    builder.reach(Reached::new(Pub(to.await.unwrap()), &calls));

    let mut nodes = vec![];
    let mut client = async |key: &NodeKey, to: &Node, app: &str| {
        let own = node(key.clone()).await;
        let client = own.connect(to.bound_addr(), app).await.unwrap();
        nodes.push(own);
        client
    };
    let ana = Pub(client(ana_key, &depot, kuri_pub::APP).await);
    let tools = Pub(client(tools_key, &depot, kuri_pub::APP).await);
    let bos = client(bos_key, &builder_node, &app("page")).await;
    let cys = client(cys_key, &builder_node, &app("page")).await;
    let bo = client(bo_key, &builder_node, &app("page")).await;
    let bos_other = client(bos_key, &builder_node, &app("other")).await;
    let bos_second = client(second_key, &builder_node, &app("page")).await;
    let setup = client(setup_key, &builder_node, &app("page")).await;
    nodes.extend([depot, builder_node]);
    let one = publish(&tools, "1.0", true).await;
    publish(&tools, "0.9", false).await;
    let stable = Channel::new("stable").unwrap();
    tools.set_channel(&one, &stable, None).await.unwrap();
    Home {
        dir,
        sandbox,
        bridge,
        gate,
        _calls: calls,
        ana,
        tools,
        bos,
        cys,
        bo,
        bos_other,
        bos_second,
        setup,
        nodes,
    }
}

fn fault(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message),
        other => panic!("expected the builder's fault, got {other}"),
    }
}

async fn base(client: &Client, version: Option<&str>) -> Result<BaseReply, Fault> {
    let args = BaseArgs {
        version: version.map(|v| Version::new(v).unwrap()),
    };
    let args = Value::serialized(&args).unwrap();
    let reply = client.call(build::BASE, args).await.map_err(fault)?;
    Ok(reply.deserialized().unwrap())
}

fn args(base: &str, tree: &[u8]) -> MakeArgs {
    MakeArgs {
        base: Version::new(base).unwrap(),
        asked: vec!["larger letters".into()],
        agent: Some("tinker".into()),
        tree: Digest::sha256(tree),
        size: tree.len() as u64,
    }
}

async fn make_with(client: &Client, args: &MakeArgs, tree: &[u8]) -> Result<Vec<Event>, Fault> {
    let args = Value::serialized(args).unwrap();
    let mut io = client.open(build::MAKE, args).await.map_err(fault)?;
    let _ = io.send.write_all(tree).await;
    let _ = io.send.shutdown().await;
    let mut bytes = Vec::new();
    io.recv.read_to_end(&mut bytes).await.unwrap();
    let mut items = Items::new();
    items.push(&bytes);
    let mut events = Vec::new();
    while let Some(value) = items.take_item().unwrap() {
        events.extend(Event::read(&value).unwrap());
    }
    assert!(!items.is_partial());
    Ok(events)
}

async fn make(client: &Client, base: &str, page: &str) -> Result<Vec<Event>, Fault> {
    let tree = tree(page);
    make_with(client, &args(base, &tree), &tree).await
}

async fn forget(client: &Client, person: &str, number: u64) -> Result<(), Fault> {
    let person = person.into();
    let args = Value::serialized(&ForgetArgs { person, number }).unwrap();
    client.call(FORGET, args).await.map(drop).map_err(fault)
}

/// Hands in a tree whose build waits to be let go, and returns once it is
/// under way.
async fn slow(client: &Client) -> Duplex {
    let slow = tree("slow");
    let wanted = Value::serialized(&args("1.0", &slow)).unwrap();
    let mut io = client.open(build::MAKE, wanted).await.unwrap();
    io.send.write_all(&slow).await.unwrap();
    io.send.shutdown().await.unwrap();
    let mut heard = Vec::new();
    while !heard.windows(8).any(|w| w == b"building") {
        assert_ne!(io.recv.read_buf(&mut heard).await.unwrap(), 0);
    }
    io
}

/// The version a `make` ended with.
fn version_of(events: Vec<Event>) -> String {
    match events.last() {
        Some(Event::Made(made)) => made.version.clone(),
        other => panic!("{other:?}"),
    }
}

fn why(events: Vec<Event>) -> String {
    match events.last() {
        Some(Event::Failed(why)) => why.clone(),
        other => panic!("{other:?}"),
    }
}

impl Home {
    /// What an owner sees of the versions, and whom each is held for.
    async fn versions(&self) -> Vec<(String, Option<String>)> {
        let items = self.ana.version_items(&kind(), &name("page")).await;
        let items = items.unwrap().into_iter();
        items.map(|v| (v.version, v.held_for)).collect()
    }

    /// What Ana is told that a candidate's person said.
    async fn told(&self, version: &str) -> Option<Told> {
        let of = OfVersion {
            kind: kind(),
            name: name("page"),
            version: Version::new(version).unwrap(),
        };
        let reply = self.ana.0.call_typed(TOLD, &of).await;
        reply.map(|reply: ToldReply| reply.told).unwrap()
    }

    fn jobs(&self) -> usize {
        fs::read_dir(self.dir.path().join("jobs")).unwrap().count()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_fetches_a_source_and_hands_in_a_change() {
    let home = home().await;
    // Without a version, the one in use.
    let from = base(&home.bos, None).await.unwrap();
    assert_eq!(from.version, "1.0");
    let source = Value::serialized(&BaseArgs::default()).unwrap();
    let mut io = home.bos.open(build::SOURCE, source).await.unwrap();
    let mut bytes = Vec::new();
    io.recv.read_to_end(&mut bytes).await.unwrap();
    assert_eq!(bytes, tree("base"));
    assert_eq!(from.source, Digest::sha256(&bytes).into());

    let events = make(&home.bos, "1.0", "new").await.unwrap();
    let steps: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            Event::Step(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(steps, ["waiting", "checking", "building", "offering"]);
    assert_eq!(version_of(events), "1.0+p1");
    let bo = || Some("bo".to_owned());
    let held = ("1.0+p1".to_owned(), bo());
    assert_eq!(home.versions().await[2..], [held]);
    // No channel moved, and nothing is left of the work.
    let stable = Channel::new("stable").unwrap();
    let kept = home.tools.on_channel(&kind(), &name("page"), &stable).await;
    assert_eq!(kept.unwrap().manifest.version().as_str(), "1.0");
    assert_eq!(home.jobs(), 0);

    // Bo's agent goes on from his candidate; Cy's does not find it.
    assert_eq!(
        base(&home.bos, Some("1.0+p1")).await.unwrap().version,
        "1.0+p1"
    );
    let e = base(&home.cys, Some("1.0+p1")).await.unwrap_err();
    assert_eq!(e.to_string(), "not_found: version 1.0+p1");
    let e = make(&home.cys, "1.0+p1", "x").await.unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let events = make(&home.bos, "1.0+p1", "newer").await.unwrap();
    assert_eq!(version_of(events), "1.0+p1+p1");
    // Numbers are the app's: Cy's own candidate takes the next.
    let events = make(&home.cys, "1.0", "cy's").await.unwrap();
    assert_eq!(version_of(events), "1.0+p2");
}

/// The agent says what it was asked. Beside that goes what its person said to
/// it, and to no other.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_learns_what_the_person_said_and_not_only_the_agents_account() {
    let home = home().await;
    let said = Told {
        text: "larger letters, please".into(),
        at: 7,
        cut: false,
    };
    // Nothing is being said: the change is made all the same.
    let version = version_of(make(&home.bos, "1.0", "one").await.unwrap());
    assert_eq!(home.told(&version).await, None);
    home.bridge.0.lock().unwrap().insert("bo", said.clone());
    let version = version_of(make(&home.bos, "1.0", "two").await.unwrap());
    assert_eq!(home.told(&version).await, Some(said));
    // Another agent of his hands a change in meanwhile, and says that it is
    // the one he speaks to: they are no words of his about that change.
    let version = version_of(make(&home.bos_second, "1.0", "other").await.unwrap());
    assert_eq!(home.told(&version).await, None);
    // The bridge refuses to say, as one that is not there does.
    let version = version_of(make(&home.cys, "1.0", "three").await.unwrap());
    assert_eq!(home.told(&version).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_makes_no_candidate_says_why() {
    let home = home().await;
    let events = make(&home.bos, "1.0", "base").await.unwrap();
    assert_eq!(events.last(), Some(&Event::Unchanged));
    let said = why(make(&home.bos, "1.0", "fail").await.unwrap());
    assert!(said.ends_with("copied\n"), "{said}");
    let said = why(make(&home.bos, "1.0", "break").await.unwrap());
    assert!(said.contains("the builder itself failed"), "{said}");

    // A tree cut short, one longer than said, and other bytes.
    let whole = tree("new");
    let right = args("1.0", &whole);
    let mut other = whole.clone();
    other[600] ^= 1;
    for (sent, says) in [
        (&whole[..whole.len() - 1], "hand it in again"),
        (&[&whole[..], b"x"].concat()[..], "over the"),
        (&other[..], "hand it in again"),
    ] {
        let said = why(make_with(&home.bos, &right, sent).await.unwrap());
        assert!(said.contains(says), "{said}");
    }
    assert_eq!(home.versions().await.len(), 2);
    assert_eq!(home.jobs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_refused_before_a_tree_is_sent() {
    let home = home().await;
    // The person's own device, whatever it may do elsewhere, is no agent.
    let e = base(&home.bo, None).await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson);
    let e = make(&home.bo, "1.0", "x").await.unwrap_err();
    assert_eq!(e.code, Code::NoPerson);
    // An app is reached under its own name alone.
    let e = base(&home.bos_other, Some("1.0")).await.unwrap_err();
    assert_eq!(e.code, Code::NotFound);

    let e = make(&home.bos, "0.9", "x").await.unwrap_err();
    assert_eq!(e.code, Code::NotPatchable);
    let e = make(&home.bos, "7", "x").await.unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    let mut large = args("1.0", b"");
    large.size = build::MAX_TREE + 1;
    let e = make_with(&home.bos, &large, b"").await.unwrap_err();
    assert_eq!(e.code, Code::TooLarge);
    for asked in [vec![], vec!["a".into(), " ".into()], vec!["a".into(); 257]] {
        let mut unsaid = args("1.0", b"");
        unsaid.asked = asked;
        let e = make_with(&home.bos, &unsaid, b"").await.unwrap_err();
        assert_eq!(e.code, Code::BadName);
    }
    // What the builder does not know is not passed over.
    let more = || Value::Map(vec![("dry_run".into(), true.into())]);
    let refused = [
        home.bos.call(build::BASE, more()).await.err(),
        home.bos.open(build::SOURCE, more()).await.err(),
        home.bos.open(build::MAKE, more()).await.err(),
    ];
    for e in refused {
        let e = fault(e.expect("a refusal"));
        assert_eq!(e.code, Code::BadName);
        assert!(e.detail.contains("dry_run"), "{e}");
    }
    assert_eq!(home.jobs(), 0);
}

/// One build at a time, one tree a person, and a build goes on when its agent
/// has gone.
#[tokio::test(flavor = "multi_thread")]
async fn trees_wait_their_turn_and_outlive_their_agents() {
    let home = home().await;
    let io = slow(&home.bos).await;
    let e = make(&home.bos, "1.0", "another").await.unwrap_err();
    assert_eq!(e.code, Code::Busy);
    drop(io);

    let cys = make(&home.cys, "1.0", "cy's");
    tokio::pin!(cys);
    let early = tokio::time::timeout(Duration::from_millis(300), &mut cys).await;
    assert!(early.is_err(), "it waits for the one before");
    home.sandbox.go.store(true, Ordering::SeqCst);
    // Bo's was made though no one stayed to hear, so Cy's is the second.
    assert_eq!(version_of(cys.await.unwrap()), "1.0+p2");
    let versions = home.versions().await;
    assert_eq!(versions[2], ("1.0+p1".to_owned(), Some("bo".to_owned())));
    for node in home.nodes {
        node.shutdown().await;
    }
}

/// Nothing comes of a tree whose person no longer has pub, handed in before.
#[tokio::test(flavor = "multi_thread")]
async fn a_tree_of_someone_who_no_longer_has_pub_comes_to_nothing() {
    let home = home().await;
    for who in [&home.bo, &home.bos, &home.cys] {
        let e = forget(who, "bo", 5).await.unwrap_err();
        assert_eq!(e.code, Code::ReadOnly);
        assert_eq!(e, forget(who, "no-one", 5).await.unwrap_err());
    }
    let more = Value::Map(vec![("only_if".into(), true.into())]);
    let e = fault(home.setup.call(FORGET, more).await.unwrap_err());
    assert_eq!(e.code, Code::BadName);

    let mut bos = slow(&home.bos).await;
    let cys = make(&home.cys, "1.0", "cy's");
    tokio::pin!(cys);
    let waits = tokio::time::timeout(Duration::from_millis(300), &mut cys).await;
    assert!(waits.is_err());
    // Bo's is being built and Cy's waits its turn; neither holds setup up.
    forget(&home.setup, "bo", 5).await.unwrap();
    forget(&home.setup, "cy", 6).await.unwrap();
    home.sandbox.go.store(true, Ordering::SeqCst);
    assert!(why(cys.await.unwrap()).contains("cy no longer has pub"));
    let built = home.sandbox.built.lock().unwrap().clone();
    assert_eq!(built, ["slow"], "Cy's turn came for no one");
    let mut heard = Vec::new();
    bos.recv.read_to_end(&mut heard).await.unwrap();
    assert!(heard.windows(19).any(|w| w == b"bo no longer has pu"));
    assert_eq!(home.versions().await.len(), 2);
    assert_eq!(home.jobs(), 0);

    // Given pub back, he hands in another: the number answered is not for it.
    home.sandbox.go.store(false, Ordering::SeqCst);
    let mut again = slow(&home.bos).await;
    for number in [5, 4] {
        forget(&home.setup, "bo", number).await.unwrap();
    }
    home.sandbox.go.store(true, Ordering::SeqCst);
    again.recv.read_to_end(&mut heard).await.unwrap();
    let last = home.versions().await.pop().unwrap();
    assert_eq!(last, ("1.0+p1".to_owned(), Some("bo".to_owned())));
}

/// Setup asks the depot once the builder has answered, so what is on its way
/// there has to have come by then.
#[tokio::test(flavor = "multi_thread")]
async fn setup_is_answered_once_an_offer_under_way_is_made() {
    let home = home().await;
    home.gate.shut.store(true, Ordering::SeqCst);
    let made = make(&home.bos, "1.0", "larger");
    let asked = async {
        while !home.gate.waiting.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Asked again, as setup does when it has heard nothing, it still
        // is not done.
        for _ in 0..2 {
            let answer = forget(&home.setup, "bo", 5);
            let early = tokio::time::timeout(Duration::from_millis(300), answer).await;
            assert!(early.is_err(), "the offer is not made yet");
        }
        home.gate.shut.store(false, Ordering::SeqCst);
        forget(&home.setup, "bo", 5).await.unwrap();
        assert_eq!(home.versions().await.len(), 3);
    };
    let (made, ()) = tokio::join!(made, asked);
    assert_eq!(version_of(made.unwrap()), "1.0+p1");
}
