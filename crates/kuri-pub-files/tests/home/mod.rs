//! A home's gateway and the machine that has its files, with the program as
//! it runs there.

// Each test program takes what it needs of this.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{
    CallError, Client, FaultCode, Gateway, Given, Household, Node, PairedAs, Pairing, PeerSet,
    Person, Relays, Role, Scope, Value,
};
use kuri_pub::files::{SERVICES, START, STOP, Standing, StartArgs, StopArgs};
use kuri_pub::{Fault, methods};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub const PATIENCE: Duration = Duration::from_secs(60);
pub const MINUTE: Duration = Duration::from_secs(60);

pub struct Running {
    pub child: Child,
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
    pub fn says(&self, what: &str) -> Vec<String> {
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
    pub fn end(mut self) -> bool {
        signal("-TERM", self.child.id());
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(end) = self.child.try_wait().unwrap() {
                return end.success();
            }
            assert!(Instant::now() < deadline, "it does not end");
            tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(50)));
        }
    }
}

pub fn signal(which: &str, pid: u32) {
    let sent = Command::new("kill")
        .args([which, &pid.to_string()])
        .status();
    assert!(sent.unwrap().success());
}

/// A home's gateway, and the machine that has its files.
pub struct Home {
    pub dir: tempfile::TempDir,
    /// The program it runs.
    pub program: PathBuf,
    pub node: Node,
    pub gateway: Gateway,
    peers: Pairing,
}

impl Home {
    /// With a depot to run, and nothing else.
    pub async fn new() -> Home {
        Home::with("").await
    }

    /// With a depot, and what `more` adds to the configuration, in which
    /// `{at}` is where the home's folders are.
    pub async fn with(more: &str) -> Home {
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
        let more = more.replace("{at}", &at.to_string());
        std::fs::create_dir(dir.path().join("etc")).unwrap();
        std::fs::write(dir.path().join("etc/files.toml"), text + &more).unwrap();
        // One that serves the home's folders is where they are, as when it is
        // installed ([`installed`]).
        let program = match more.is_empty() {
            true => PROGRAM.into(),
            false => installed(dir.path()),
        };
        Home {
            dir,
            program,
            node,
            gateway,
            peers: pairing,
        }
    }

    pub fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    /// A ticket for a back end.
    pub fn ticket(&self) -> String {
        let ticket = self.gateway.pairing();
        ticket.issue(self.node.bound_addr(), MINUTE).to_string()
    }

    /// A ticket of a gateway that never answers, at `socket`.
    pub fn ticket_of(&self, socket: &UdpSocket) -> String {
        let mut at = self.node.bound_addr();
        at.addrs = [socket.local_addr().unwrap()].into();
        self.gateway.pairing().issue(at, MINUTE).to_string()
    }

    /// Takes the gateway away, as when its machine goes off, and leaves the
    /// folders.
    pub async fn goes_off(self) -> tempfile::TempDir {
        self.node.shutdown().await;
        self.dir
    }

    pub fn config(&self) -> PathBuf {
        self.at("etc/files.toml")
    }

    pub fn run(&self) -> Running {
        start(&self.program, &self.config())
    }

    /// The program, paired.
    pub fn paired(&self) -> Running {
        self.leave_a_ticket();
        let running = self.run();
        running.says("registered with the gateway");
        running
    }

    /// Leaves the ticket the program pairs with, as the installer does.
    pub fn leave_a_ticket(&self) {
        std::fs::create_dir_all(self.at("state/own")).unwrap();
        for folder in ["state", "state/own"] {
            let own = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(self.at(folder), own).unwrap();
        }
        std::fs::write(self.at("state/own/gateway.ticket"), self.ticket()).unwrap();
    }

    /// Someone paired as `who`, connected to `app` once it is there: a back
    /// end is paired a moment before it is registered with the gateway, which
    /// says until then that the app is not served.
    pub async fn as_(&self, who: PairedAs, app: &str) -> (Node, Client) {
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
                Err(e) if Instant::now() > deadline => panic!("{app}: {e}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

pub const PROGRAM: &str = env!("CARGO_BIN_EXE_kuri-pub-files");

/// Puts the program in the home's folders at `at`. The drive has to tell its
/// folder from those it shares, and where one of the two is on a union of
/// disks and the other is not, as in a container that builds on a volume and
/// has its `/tmp` for itself, it cannot.
pub fn installed(at: &Path) -> PathBuf {
    let program = at.join("bin/kuri-pub-files");
    std::fs::create_dir(at.join("bin")).unwrap();
    // Not written by this process: another test that starts something just
    // then would hold it open, and it could not be run.
    let mut copy = Command::new("cp");
    copy.args([Path::new(PROGRAM), &program]);
    assert!(copy.status().unwrap().success());
    program
}

pub fn start(program: &Path, config: &Path) -> Running {
    let mut child = Command::new(program)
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

pub fn setup() -> PairedAs {
    PairedAs::Service("setup".parse().unwrap())
}

pub fn ana() -> PairedAs {
    PairedAs::device(Role::App, Some(Person::new("ana").unwrap()))
}

pub async fn ask<T: DeserializeOwned>(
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

pub async fn begin(client: &Client, ticket: String) -> Result<Standing, Fault> {
    begin_the("depot", client, ticket).await
}

pub async fn begin_the(service: &str, client: &Client, ticket: String) -> Result<Standing, Fault> {
    let service = service.into();
    ask(client, START, &StartArgs { service, ticket }).await
}

/// Begins the depot. One that is not there then says why in what it said.
pub async fn begun(client: &Client, ticket: String) {
    let now = begin(client, ticket).await.unwrap();
    assert!(now.paired && now.up, "{now:?}");
}

pub async fn stop(client: &Client, service: &str) -> Result<Standing, Fault> {
    let service = service.into();
    ask(client, STOP, &StopArgs { service }).await
}

pub async fn standing(client: &Client) -> Standing {
    let all: Vec<Standing> = ask(client, SERVICES, &Value::Null).await.unwrap();
    let [one] = <[Standing; 1]>::try_from(all).unwrap();
    one
}

/// Asks the depot until it answers, since it takes a moment to be there.
pub async fn kinds(pub_: &Client) {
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

/// The depot's own process, where that is all it runs.
pub fn child_of(running: &Running) -> Option<u32> {
    let all = children_of(running.child.id());
    assert!(all.len() < 2, "{all:?}");
    all.first().copied()
}

/// The processes that `id` started.
pub fn children_of(id: u32) -> Vec<u32> {
    // Any thread may have started one.
    let tasks = std::fs::read_dir(format!("/proc/{id}/task"));
    let tasks = tasks.into_iter().flatten().flatten();
    let all: Vec<String> = tasks
        .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
        .collect();
    let all = all.iter().flat_map(|line| line.split_whitespace());
    all.filter_map(|pid| pid.parse().ok()).collect()
}

pub fn is_there(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
    // Not one that ended and that nobody has asked after yet.
    stat.is_ok_and(|s| !s.contains(") Z "))
}

pub fn until(what: &str, is_so: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !is_so() {
        assert!(Instant::now() < deadline, "not in time: {what}");
        tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(50)));
    }
}

/// Runs one of the installer's commands to its end: whether it did well, and
/// what it said on both.
pub fn command(args: &[&str]) -> (bool, String, String) {
    command_of(Path::new(PROGRAM), args)
}

/// [`command`] of the program at `program`.
pub fn command_of(program: &Path, args: &[&str]) -> (bool, String, String) {
    let done = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("it runs");
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (done.status.success(), text(done.stdout), text(done.stderr))
}
