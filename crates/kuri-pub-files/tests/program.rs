//! The program as it runs on a machine that has files, with the depot it
//! runs, behind a home's gateway.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{
    CallError, Client, FaultCode, Gateway, Given, Household, Node, PairedAs, Pairing, PeerSet,
    Person, Relays, Role, Scope, Value,
};
use kuri_pub::files::{APP, SERVICES, START, STOP, Standing, StartArgs, StopArgs};
use kuri_pub::{Channel, Code, Fault, Kind, Name, methods};
use kuri_pub_client::Pub;
use serde::Serialize;
use serde::de::DeserializeOwned;

const PATIENCE: Duration = Duration::from_secs(60);
const MINUTE: Duration = Duration::from_secs(60);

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
    /// Waits until it says `what`, and gives all it said until then.
    fn says(&self, what: &str) -> Vec<String> {
        let deadline = Instant::now() + PATIENCE;
        let mut said = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::task::block_in_place(|| self.lines.recv_timeout(left)) {
                Ok(line) => {
                    said.push(line);
                    if said.last().is_some_and(|line| line.contains(what)) {
                        return said;
                    }
                }
                Err(_) => panic!("no {what:?} in {said:#?}"),
            }
        }
    }

    /// Ends it as a machine that shuts down does, and waits.
    fn end(mut self) -> bool {
        signal("-TERM", self.child.id());
        tokio::task::block_in_place(|| self.child.wait())
            .unwrap()
            .success()
    }
}

fn signal(which: &str, pid: u32) {
    let sent = Command::new("kill")
        .args([which, &pid.to_string()])
        .status();
    assert!(sent.unwrap().success());
}

/// A home's gateway, and the machine that has its files.
struct Home {
    dir: tempfile::TempDir,
    node: Node,
    gateway: Gateway,
    peers: Pairing,
}

impl Home {
    async fn new() -> Home {
        let household = Household::new();
        let given = Given::from_words(1, ["ana=owner"]).unwrap();
        household.set(given).unwrap();
        let peers = PeerSet::default().with_household(household);
        let gateway = Gateway::new(PeerSet::default());
        let pairing = Pairing::new(peers.clone());
        let node = Node::builder()
            .relays(Relays::None)
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .authorizer(peers)
            .pairing(pairing.clone())
            .gateway(gateway.clone())
            .bind()
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("mods")).unwrap();
        let at = dir.path().display();
        let text =
            format!("state = '{at}/state'\n[depot]\nstore = '{at}/store'\nshare = '{at}/mods'\n");
        std::fs::write(dir.path().join("files.toml"), text).unwrap();
        Home {
            dir,
            node,
            gateway,
            peers: pairing,
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    /// A ticket for a back end.
    fn ticket(&self) -> String {
        let ticket = self.gateway.pairing();
        ticket.issue(self.node.bound_addr(), MINUTE).to_string()
    }

    fn run(&self) -> Running {
        start(&self.at("files.toml"))
    }

    /// The program, paired.
    fn paired(&self) -> Running {
        std::fs::create_dir_all(self.at("state/own")).unwrap();
        for folder in ["state", "state/own"] {
            let own = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(self.at(folder), own).unwrap();
        }
        std::fs::write(self.at("state/own/gateway.ticket"), self.ticket()).unwrap();
        let running = self.run();
        running.says("registered with the gateway");
        running
    }

    /// Someone paired as `who`, connected to `app` once it is there: a back
    /// end is paired a moment before it is registered with the gateway, which
    /// says until then that the app is not served.
    async fn as_(&self, who: PairedAs, app: &str) -> (Node, Client) {
        let scope = Scope::only([app]).unwrap();
        let at = self.node.bound_addr();
        let ticket = self.peers.issue_as(at, MINUTE, scope, who);
        let own = Node::builder()
            .relays(Relays::None)
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
        let own = own.bind().await.unwrap();
        let at = own.pair(&ticket).await.unwrap();
        let deadline = Instant::now() + PATIENCE;
        loop {
            match own.connect(at.clone(), app).await {
                Ok(client) => return (own, client),
                Err(e) if Instant::now() > deadline => panic!("{e}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

fn start(config: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-files"))
        .arg(config)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("it starts");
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

fn setup() -> PairedAs {
    PairedAs::Service("setup".parse().unwrap())
}

fn ana() -> PairedAs {
    PairedAs::device(Role::App, Some(Person::new("ana").unwrap()))
}

async fn ask<T: DeserializeOwned>(
    client: &Client,
    method: &str,
    args: &impl Serialize,
) -> Result<T, Fault> {
    let asked = client.call_typed(method, args);
    match tokio::time::timeout(PATIENCE, asked)
        .await
        .expect("answers")
    {
        Ok(reply) => Ok(reply),
        Err(CallError::Fault(f)) if f.code == FaultCode::App => Err(Fault::parse(&f.message)),
        Err(e) => panic!("{method}: {e}"),
    }
}

async fn begin(client: &Client, ticket: String) -> Result<Standing, Fault> {
    let service = "depot".into();
    ask(client, START, &StartArgs { service, ticket }).await
}

/// Begins the depot. One that is not there then says why in what it said.
async fn begun(client: &Client, ticket: String) {
    let now = begin(client, ticket).await.unwrap();
    assert!(now.paired && now.up, "{now:?}");
}

async fn stop(client: &Client, service: &str) -> Result<Standing, Fault> {
    let service = service.into();
    ask(client, STOP, &StopArgs { service }).await
}

async fn standing(client: &Client) -> Standing {
    let all: Vec<Standing> = ask(client, SERVICES, &Value::Null).await.unwrap();
    let [one] = <[Standing; 1]>::try_from(all).unwrap();
    one
}

/// Asks the depot until it answers, since it takes a moment to be there.
async fn kinds(pub_: &Client) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let asked = pub_.call(methods::KINDS, Value::Map(Vec::new())).await;
        match asked {
            Ok(_) => return,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// The depot's own process, by what its parent is.
fn child_of(running: &Running) -> Option<u32> {
    let id = running.child.id();
    let children = format!("/proc/{id}/task/{id}/children");
    let all = std::fs::read_to_string(children).ok();
    // Any thread may have started it.
    let tasks = std::fs::read_dir(format!("/proc/{id}/task")).ok()?;
    let more = tasks.filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("children")).ok());
    let all: Vec<String> = all.into_iter().chain(more).collect();
    all.iter()
        .flat_map(|line| line.split_whitespace())
        .find_map(|pid| pid.parse().ok())
}

fn is_there(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
    // Not one that ended and that nobody has asked after yet.
    stat.is_ok_and(|s| !s.contains(") Z "))
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !is_so() {
        assert!(Instant::now() < deadline, "not in time: {what}");
        tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(50)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_starts_the_depot_and_it_stays_until_setup_stops_it() {
    let home = Home::new().await;
    // It has nothing to answer by yet, and says how to pair it.
    home.run().says("leave a ticket from the gateway");
    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    let fresh = Standing {
        service: "depot".into(),
        paired: false,
        key: None,
        up: false,
        said: vec![],
    };
    assert_eq!(standing(&files).await, fresh);
    assert!(!home.at("store").exists(), "nothing before it is asked for");

    begun(&files, home.ticket()).await;
    let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
    kinds(&pub_).await;
    // Its key is its own, and not this program's.
    let key = |of: &str| std::fs::read(home.at(&format!("state/{of}/backend.key"))).unwrap();
    assert_ne!(key("depot"), key("own"));

    // A second ticket is not taken while it has a pairing.
    let twice = begin(&files, home.ticket()).await.unwrap_err();
    assert_eq!(twice.code, Code::Conflict, "{twice}");
    kinds(&pub_).await;

    // One that ends is there again.
    let was = child_of(&program).expect("a process of its own");
    signal("-KILL", was);
    program.says("again in 1 s");
    let said = standing(&files).await.said;
    assert!(said.iter().any(|l| l.contains("signal: 9")), "{said:?}");
    kinds(&pub_).await;
    assert_ne!(child_of(&program), Some(was));

    // So is it after a restart of the machine, with nothing asked.
    let depot = child_of(&program).unwrap();
    assert!(program.end());
    assert!(!is_there(depot));
    let program = home.run();
    kinds(&pub_).await;

    // To take it from the home, setup unpairs it at the gateway, by the key
    // it is told, and then stops it.
    let (_setup, files) = home.as_(setup(), APP).await;
    let depot = home.gateway.apps().into_iter();
    let depot = depot
        .filter(|app| app.name == kuri_pub::APP)
        .map(|a| a.owner);
    let depot: Vec<_> = depot.collect();
    let key = standing(&files).await.key.expect("it is paired");
    assert_eq!(key, depot[0].to_string());
    assert!(home.gateway.pairing().peers().remove(&depot[0]).unwrap());
    let stopped = stop(&files, "depot").await.unwrap();
    assert!(!stopped.paired && !stopped.up, "{stopped:?}");
    assert_eq!(stopped.key, None);
    assert_eq!(child_of(&program), None);
    // Its pairing is gone and its store is not.
    let left: Vec<_> = std::fs::read_dir(home.at("state/depot")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(home.at("store/index").exists());
    assert!(!stop(&files, "depot").await.unwrap().paired, "and again");
    drop(files);
    assert!(program.end());

    // Nor does it come back by itself. It does by another ticket.
    let program = home.run();
    program.says("registered with the gateway");
    assert_eq!(child_of(&program), None);
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    kinds(&pub_).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_cannot_pair_is_left_without_a_pairing() {
    let home = Home::new().await;
    let program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;

    // What is no ticket does not get as far as a process, and is not said.
    let ticket = home.ticket();
    let bad = begin(&files, ticket[..60].into()).await.unwrap_err();
    assert_eq!(bad.code, Code::BadName, "{bad}");
    assert!(!bad.detail.contains(&ticket[12..30]), "{bad}");
    assert_eq!(standing(&files).await.said, [""; 0]);

    // One the gateway never gave, or no longer takes.
    let other = Gateway::new(PeerSet::default());
    let other = other.pairing().issue(home.node.bound_addr(), MINUTE);
    let refused = begin(&files, other.to_string()).await.unwrap();
    assert!(!refused.paired && !refused.up, "{refused:?}");
    let said = refused.said.join("\n");
    assert!(said.contains("pairing"), "{said}");
    assert_eq!(child_of(&program), None);
    assert!(!home.at("state/depot/gateway.ticket").exists());

    // And the next is taken.
    begun(&files, home.ticket()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_but_setup_asks_it_and_only_for_what_is_configured() {
    let home = Home::new().await;
    let _program = home.paired();
    let agent = PairedAs::Agent {
        name: "tinker".parse().unwrap(),
        acts_for: Person::new("ana").unwrap(),
    };
    let builder = PairedAs::Service("builder".parse().unwrap());
    for who in [ana(), agent, builder] {
        let said = format!("{who:?}");
        let (_node, other) = home.as_(who, APP).await;
        let begun = begin(&other, home.ticket()).await.unwrap_err();
        assert_eq!(begun.code, Code::ReadOnly, "{said}: {begun}");
        let stopped = stop(&other, "depot").await.unwrap_err();
        assert_eq!(stopped.code, Code::ReadOnly, "{said}: {stopped}");
        let all = ask::<Vec<Standing>>(&other, SERVICES, &Value::Null).await;
        assert_eq!(all.unwrap_err().code, Code::ReadOnly, "{said}");
    }
    let (_setup, files) = home.as_(setup(), APP).await;
    for service in ["drive", "own", "../state", ""] {
        let none = stop(&files, service).await.unwrap_err();
        assert_eq!(none.code, Code::NotFound, "{none}");
    }
    // A field nobody knows may be a guard.
    let more = Value::Map(vec![
        ("service".into(), "depot".into()),
        ("unless".into(), "it is busy".into()),
    ]);
    let more = ask::<Standing>(&files, STOP, &more).await.unwrap_err();
    assert_eq!(more.code, Code::BadName, "{more}");
}

/// Killed, it cannot stop what it started. The depot has to notice: another
/// could not open the store.
#[tokio::test(flavor = "multi_thread")]
async fn a_service_does_not_outlive_the_program() {
    let home = Home::new().await;
    let mut program = home.paired();
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    let depot = child_of(&program).unwrap();
    program.child.kill().unwrap();
    until("the depot has ended", || !is_there(depot));

    // Two at once would each start the depot.
    let program = home.run();
    program.says("depot: registered with the gateway");
    home.run().says("this program runs already");
}

/// Runs one of the installer's commands to its end: whether it did well, and
/// what it said on both.
fn command(args: &[&str]) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_kuri-pub-files"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("it runs");
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (done.status.success(), text(done.stdout), text(done.stderr))
}

#[tokio::test(flavor = "multi_thread")]
async fn before_its_first_start_it_is_made_ready_and_given_a_page() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new().await;
    std::fs::remove_dir(home.at("mods")).unwrap();
    let config = home.at("files.toml");
    let config = config.to_str().unwrap();
    let mode = |of: &str| home.at(of).metadata().unwrap().permissions().mode() & 0o777;
    let names = |of: &str| std::fs::read_dir(home.at(of)).unwrap().count();
    for _ in 0..2 {
        let (well, _, said) = command(&["prepare", config]);
        assert!(well, "{said}");
        for (folder, is) in [("state/depot", 0o700), ("store", 0o700), ("mods", 0o755)] {
            assert_eq!((mode(folder), names(folder)), (is, 0), "{folder}");
        }
    }

    let (tree, out) = (home.at("tree"), home.at("out"));
    for dir in [&tree, &out] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("index.html"), "<p>hello</p>").unwrap();
    }
    let (tree, out) = (tree.to_str().unwrap(), out.to_str().unwrap());
    let publish = |version, config| {
        let of = [
            "publish", config, "app", "page", version, tree, out, "stable",
        ];
        command(&of)
    };
    for (version, then) in [
        ("1.0", "stable points to 1.0 now"),
        ("1.0", "stable points to 1.0, and is left there"),
        // Someone chose what is on it, for all this knows.
        ("1.1", "stable points to 1.0, and is left there"),
    ] {
        let (well, _, said) = publish(version, config);
        assert!(well && said.contains(then), "{version}: {said}");
    }
    assert_eq!(names("state/depot"), 0, "nothing of it stays there");

    let _program = home.paired();
    let (well, _, said) = publish("1.2", config);
    assert!(
        !well && said.contains("this program runs already"),
        "{said}"
    );
    let (_setup, files) = home.as_(setup(), APP).await;
    begun(&files, home.ticket()).await;
    let (_ana, pub_) = home.as_(ana(), kuri_pub::APP).await;
    kinds(&pub_).await;
    let (kind, name) = (Kind::new("app").unwrap(), Name::new("page").unwrap());
    let pub_ = Pub(pub_);
    let stable = Channel::new("stable").unwrap();
    let on = pub_.on_channel(&kind, &name, &stable).await.unwrap();
    assert_eq!(on.manifest.version().as_str(), "1.0");
    assert_eq!(on.manifest.files()[0].path, "index.html");
    let all = pub_.versions_in_order(&kind, &name).await.unwrap();
    assert_eq!(all, ["1.0", "1.1"]);
}

#[test]
fn every_folder_it_cannot_work_in_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().display();
    let config = dir.path().join("files.toml");
    let prepare = |store: &str, share: &str| {
        let text = format!(
            "state = '{at}/state'\n[depot]\nstore = '{at}/{store}'\nshare = '{at}/{share}'\n"
        );
        std::fs::write(&config, text).unwrap();
        command(&["prepare", config.to_str().unwrap()])
    };
    // As where the disk is not mounted.
    let (well, _, said) = prepare("disk/store", "other/mods");
    assert!(!well);
    for folder in ["disk/store", "other/mods"] {
        let why = format!("{at}/{folder}: the folder it is to be in is not there");
        assert!(said.contains(&why), "{said}");
    }
    assert!(!dir.path().join("disk").exists());
    for file in ["a", "b"] {
        std::fs::write(dir.path().join(file), "").unwrap();
    }
    let (well, _, said) = prepare("a", "b");
    assert!(!well);
    for folder in ["a", "b"] {
        assert!(
            said.contains(&format!("{at}/{folder}: Not a dir")),
            "{said}"
        );
    }
}

#[test]
fn a_mark_tells_which_folder_a_share_is() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().to_str().unwrap();
    let (well, left, _) = command(&["mark", at]);
    assert!(well);
    let (name, text) = left.trim_end().split_once(' ').unwrap();
    let there = std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(there, text);
    assert!(command(&["unmark", at, name]).0);
    assert!(!dir.path().join(name).exists());
    assert!(!command(&["unmark", at, "../x"]).0);
    let (well, _, said) = command(&["mark"]);
    assert!(!well && said.contains("usage"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_others_can_look_into_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new().await;
    std::fs::create_dir(home.at("state")).unwrap();
    let open = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(home.at("state"), open).unwrap();
    home.run().says("others may look into it: make it 700");
}
