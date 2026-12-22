//! The program as a supervisor runs it, behind a home's gateway: it pairs
//! from the one ticket it needs, is found by an owner's phone, and starts
//! again from what it kept.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kuri_link::{
    Gateway, Given, Household, Node, PairedAs, Pairing, PeerSet, Person, Relays, Role, Scope,
};
use kuri_pub::Code;
use kuri_pub::tinker::{APP, SAY, Said, SayArgs};

const PATIENCE: Duration = Duration::from_secs(40);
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

fn start(config: &Path) -> Running {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kuri-pub-tinker"))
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

impl Running {
    fn says(&self, what: &str) {
        let deadline = Instant::now() + PATIENCE;
        let mut said = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::task::block_in_place(|| self.lines.recv_timeout(left)) {
                Ok(line) if line.contains(what) => return,
                Ok(line) => said.push(line),
                Err(_) => panic!("no {what:?} in {said:#?}"),
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_ticket_pairs_it_and_an_owners_phone_reaches_it() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("tinker.toml");
    let text = "state = \"state\"\n[[conversation]]\nperson = \"ana\"\naccount = \"ana\"\n\
                app = \"pub\"\nat = \"nobody.sock\"\n";
    std::fs::write(&config, text).unwrap();
    start(&config).says("leave a ticket from the gateway");

    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let household = Household::new();
    let given = Given::from_words(1, ["ana=owner", "bo=adult"]).unwrap();
    household.set(given).unwrap();
    let peers = PeerSet::default().with_household(household);
    let gateway = Gateway::new(PeerSet::default());
    let phones = Pairing::new(peers.clone());
    let node = Node::builder()
        .relays(Relays::None)
        .bind_addr(loopback)
        .authorizer(peers)
        .pairing(phones.clone())
        .gateway(gateway.clone())
        .bind()
        .await
        .unwrap();
    let state = dir.path().join("state");
    let ticket = gateway.pairing().issue(node.bound_addr(), MINUTE);
    std::fs::write(state.join("gateway.ticket"), format!("{ticket}\n")).unwrap();

    let first = start(&config);
    first.says("registered with the gateway");
    assert!(!state.join("gateway.ticket").exists());
    // It calls nothing, so it has no key to call with.
    assert!(!state.join("client.key").exists() && !state.join("home").exists());

    let paired = async |who: PairedAs| {
        let scope = Scope::only([APP]).unwrap();
        let ticket = phones.issue_as(node.bound_addr(), MINUTE, scope, who);
        let own = Node::builder().relays(Relays::None).bind_addr(loopback);
        let own = own.bind().await.unwrap();
        let at = own.pair(&ticket).await.unwrap();
        let client = own.connect(at, APP).await.unwrap();
        (own, client)
    };
    let person = |name: &str| Person::new(name).unwrap();
    let phone = |name: &str| PairedAs::device(Role::App, Some(person(name)));
    let (_ana, ana) = paired(phone("ana")).await;
    let (_bo, bo) = paired(phone("bo")).await;
    // The assistant's own pairing, should it ever be given this app.
    let agent = PairedAs::Agent {
        name: "tinker".parse().unwrap(),
        acts_for: person("ana"),
    };
    let (_tinker, tinker) = paired(agent).await;
    let words = SayArgs {
        log: "L1".into(),
        text: "hi".into(),
    };
    // By the gateway's own claims: Ana's assistant does not run, Bo is no
    // owner, and the assistant does not give itself orders in Ana's name.
    let said = ana.call_typed::<_, Said>(SAY, &words).await.unwrap_err();
    assert!(said.to_string().contains(Code::NoConversation.as_str()));
    let said = bo.call_typed::<_, Said>(SAY, &words).await.unwrap_err();
    assert!(said.to_string().contains(Code::ReadOnly.as_str()));
    let said = tinker.call_typed::<_, Said>(SAY, &words).await.unwrap_err();
    assert!(said.to_string().contains(Code::NoPerson.as_str()));

    drop(first);
    start(&config).says("registered with the gateway");
}
