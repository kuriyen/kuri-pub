//! Setup's commands against Kuri Link's own gateway program, which is not a
//! dependency: `KURI_LINK_GATEWAY` names it. It must be 0.8.0 or later: 0.7.0
//! refuses to narrow a device before it is given the household, and pairs no
//! agent.
//!
//! ```text
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup -- --ignored
//! ```

mod model;
mod programs;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{
    AppError, BoxFuture, Caller, Node, NodeKey, PeerAddr, Registration, Relays, Service,
    TicketState, Value,
};
use kuri_pub::access;
use kuri_pub_setup::apart::Apart;
use kuri_pub_setup::forgets::Forgets;
use kuri_pub_setup::gateway::{
    self, AtGateway, Command, Control, ControlError, Phones, Socket, Stands, issue, stands,
};
use kuri_pub_setup::grants::{Served, Services};
use kuri_pub_setup::household::{Device, Home, Resident, Role, Ticket};

use programs::Program;

fn device(person: &str, role: Role) -> Device {
    Device {
        person: person.into(),
        role,
        agent: None,
    }
}

/// Setup as this test plays it: a household, and how far the gateway is.
struct Setup {
    socket: Socket,
    services: Services,
    home: Home,
    at: AtGateway,
    number: u64,
    /// What kuri-dot has otherwise, if it may.
    apart: Option<Apart>,
}

impl Setup {
    /// Takes the household in as one more change, and brings the gateway to
    /// it; which devices it does not hold.
    async fn change(&mut self) -> Vec<String> {
        self.number += 1;
        self.at.take(&self.home);
        self.bring().await.unwrap()
    }

    async fn bring(&mut self) -> Result<Vec<String>, ControlError> {
        let forgets = Forgets::default();
        let astray = self
            .at
            .bring(
                &self.socket,
                self.number,
                &self.home,
                &self.services,
                &forgets,
                self.apart.as_ref(),
            )
            .await?;
        Ok(astray.into_iter().collect())
    }

    fn add(&mut self, person: &str, owner: bool) {
        let resident = Resident {
            owner,
            ..Resident::default()
        };
        self.home.persons.insert(person.into(), resident);
    }

    /// A ticket that makes a device `pairs`, redeemed by `phone`; its name.
    async fn redeemed_by(&mut self, phone: &Node, pairs: &Device) -> String {
        let ticket = issue(&self.socket, pairs, "https://setup.example")
            .await
            .unwrap();
        let state = async || gateway::ticket(&self.socket, &ticket.id()).await.unwrap();
        assert_eq!(state().await, TicketState::Live);
        phone.pair(&ticket).await.unwrap();
        assert_eq!(state().await, TicketState::Redeemed(phone.id()));
        ticket.id()
    }

    /// What the gateway lets the device with `key` use, in its words.
    async fn may_use(&self, key: &str) -> String {
        let status = self.socket.ask(&Command::new("status")).await.unwrap();
        let line = status.lines().find(|line| line.contains(key));
        let (_, may) = line.expect("paired").split_once(", may use ").unwrap();
        may.to_owned()
    }
}

async fn node() -> Node {
    Node::builder().relays(Relays::None).bind().await.unwrap()
}

#[tokio::test]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY"]
async fn the_gateway_does_as_setup_says() {
    let whole = the_gateway_does();
    let whole = tokio::time::timeout(Duration::from_secs(120), whole);
    whole.await.expect("within two minutes");
}

async fn the_gateway_does() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let program = programs::gateway(&dir);
    let served = Served {
        app: "pub-drive".into(),
        methods: access::DRIVE,
    };
    let mut setup = Setup {
        socket: Socket::of(&dir),
        services: BTreeMap::from([("drive".to_owned(), vec![served])]),
        home: Home::default(),
        at: AtGateway::default(),
        number: 0,
        apart: None,
    };
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::ByHand);

    // Ana, an owner, before she has any device.
    setup.add("ana", true);
    setup.change().await;
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::At(1));

    // Her phone pairs, and may use nothing until setup says so.
    let phone = node().await;
    let key = phone.id().to_string();
    let anas = device("ana", Role::App);
    setup.redeemed_by(&phone, &anas).await;
    assert_eq!(setup.may_use(&key).await, "nothing");
    let phones = Phones::of(&setup.socket).await.unwrap();
    assert!(phones.hold(&key, &anas) && !phones.hold(&key, &device("ana", Role::Setup)));
    setup.home.devices.insert(key.clone(), anas.clone());
    assert!(setup.change().await.is_empty());
    assert!(setup.may_use(&key).await.contains("pub-drive/list"));

    // Kuri-dot may have others than setup has: no one is given more, and what
    // is not in both may use nothing. Ana is an owner there still, and so the
    // household is said.
    let had = setup.may_use(&key).await;
    let more = node().await;
    let anas_too = device("ana", Role::App);
    setup.redeemed_by(&more, &anas_too).await;
    let more = more.id().to_string();
    setup.home.devices.insert(more.clone(), anas_too);
    setup.apart = Some(Apart::default());
    setup.change().await;
    assert_eq!(setup.may_use(&key).await, had);
    assert_eq!(setup.may_use(&more).await, "nothing");
    let devices = BTreeMap::from([(key.clone(), "another's".to_owned())]);
    let tickets = BTreeMap::new();
    setup.apart = Some(Apart { devices, tickets });
    setup.bring().await.unwrap();
    assert_eq!(setup.may_use(&key).await, "nothing");
    let number = setup.number;
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::At(number));
    assert_eq!(setup.at.number(), number - 1);
    setup.apart = None;
    setup.bring().await.unwrap();
    assert_eq!(setup.may_use(&key).await, had);
    assert_eq!(setup.may_use(&more).await, had);
    setup.home.devices.remove(&more);
    setup.change().await;

    // Started again, the gateway serves no device until it is given the
    // household, the same number again included.
    drop(program);
    let _program = programs::gateway(&dir);
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::Held(4));
    setup.bring().await.unwrap();
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::At(4));

    // The setup page's key is good at the page's own origin, which the
    // gateway says beside its role; an agent's names whom it acts for.
    let (page, agent) = (node().await, node().await);
    let of_page = device("ana", Role::Setup);
    setup.redeemed_by(&page, &of_page).await;
    let mut of_agent = device("ana", Role::Agent);
    of_agent.agent = Some("helper".into());
    setup.redeemed_by(&agent, &of_agent).await;
    let phones = Phones::of(&setup.socket).await.unwrap();
    assert!(phones.hold(&page.id().to_string(), &of_page));
    assert!(phones.hold(&agent.id().to_string(), &of_agent));
    for (node, of) in [(&page, of_page), (&agent, of_agent)] {
        setup.home.devices.insert(node.id().to_string(), of);
    }
    assert!(setup.change().await.is_empty());
    for node in [&page, &agent] {
        setup.home.devices.remove(&node.id().to_string());
    }
    assert!(setup.change().await.is_empty());

    // Ana's phone redeems a ticket of bo's, who was given nothing: what she
    // has is not said for it any more.
    setup.add("bo", false);
    setup.change().await;
    let bos = device("bo", Role::App);
    let ticket = setup.redeemed_by(&phone, &bos).await;
    let expires = 0;
    let issued = Ticket {
        pairs: bos.clone(),
        expires,
    };
    setup.home.tickets.insert(ticket.clone(), issued);
    assert_eq!(setup.change().await, std::slice::from_ref(&key));
    assert_eq!(setup.may_use(&key).await, "nothing");
    // Taken from her and given to him in two changes, it stays paired.
    setup.home.devices.remove(&key);
    assert!(setup.change().await.is_empty());
    setup.home.tickets.remove(&ticket);
    setup.home.devices.insert(key.clone(), bos);
    assert!(setup.change().await.is_empty(), "it is held as his");

    // Unpaired there by hand, it is said not to be held.
    let unpair = Command::new("unpair").word(&key).unwrap();
    setup.socket.ask(&unpair).await.unwrap();
    assert_eq!(setup.bring().await.unwrap(), [key]);

    // Another phone redeems a ticket just before setup withdraws it.
    let late = node().await;
    let bos = device("bo", Role::App);
    let ticket = setup.redeemed_by(&late, &bos).await;
    let issued = Ticket {
        pairs: bos.clone(),
        expires,
    };
    setup.home.tickets.insert(ticket, issued);
    setup.at.take(&setup.home);
    // Removed, with the phone the household never held.
    setup.home.persons.remove("bo");
    setup.home.removed.insert("bo".into());
    setup.home.devices.clear();
    setup.home.tickets.clear();
    assert!(setup.change().await.is_empty());
    let status = setup.socket.ask(&Command::new("status")).await.unwrap();
    assert!(status.contains("phones (0)"), "{status}");
    assert_eq!(setup.at.number(), setup.number);
    let again = issue(&setup.socket, &bos, "").await;
    assert!(again.is_err(), "a removed name is not given again");
}

/// The gateway, and the model of it that `tests/crashes.rs` runs setup with.
struct Both {
    dir: PathBuf,
    program: Option<Program>,
    model: model::Gateway,
    /// The tickets issued so far, and what the model named each.
    tickets: Vec<(kuri_link::Ticket, String)>,
}

impl Both {
    /// Asks both `line`, in which `T0` is the first ticket issued, `T1` the
    /// next. Both are to answer the same.
    async fn ask(&mut self, line: &str) -> String {
        let named = |name: &dyn Fn(usize) -> String| {
            let words = line.split(' ').map(|word| {
                let ticket = word.strip_prefix('T').and_then(|n| n.parse().ok());
                ticket.map_or(word.to_owned(), name)
            });
            words.collect::<Vec<String>>().join(" ")
        };
        // Each is written in this test, if not in one piece.
        let said = named(&|n| self.tickets[n].0.id());
        let said = Command::new(String::leak(said));
        let real = Socket::of(&self.dir).ask(&said).await;
        let real = real.map_err(|e| match e {
            ControlError::Refused(why) => why,
            e => panic!("{line}: {e}"),
        });
        let model = self.model.answer(&named(&|n| self.tickets[n].1.clone()));
        if let (Ok(real), Ok(model)) = (&real, &model)
            && line.starts_with("pair ")
        {
            let ticket = |text: &String| text.trim().parse::<kuri_link::Ticket>().unwrap();
            self.tickets.push((ticket(real), ticket(model).id()));
            return "a ticket".into();
        }
        let (real, model) = (what_counts(line, real), what_counts(line, model));
        assert_eq!(real, model, "{line}: the gateway, and the model of it");
        real
    }

    /// `node` redeems the ticket `n`; whether it could.
    async fn redeem(&mut self, n: usize, node: &Node) -> bool {
        let (ticket, name) = self.tickets[n].clone();
        // A device paired already is answered that it is, with a ticket that
        // is good or with one that is not. What came of it counts.
        let _ = node.pair(&ticket).await;
        let now = tokio::time::Instant::now();
        let redeemed = self.model.redeem(&name, &node.id().to_string(), now);
        self.ask(&format!("ticket T{n}")).await;
        self.ask("status").await;
        redeemed
    }

    /// The back end `node` redeems the ticket `n`; whether it could.
    async fn redeem_back_end(&mut self, n: usize, node: &Node) -> bool {
        let (ticket, name) = self.tickets[n].clone();
        let _ = node.pair_gateway(&ticket).await;
        let (key, now) = (node.id().to_string(), tokio::time::Instant::now());
        let redeemed = self.model.redeem_back_end(&name, &key, now);
        // What it serves it may say at any time from now on: see `serves`.
        self.ask(&format!("ticket T{n}")).await;
        redeemed
    }

    /// Waits until the gateway has said whether `node` serves its app, and
    /// asks both who does.
    async fn serves(&mut self, node: &Node, does: bool) {
        let mut registration = node.registration().expect("behind a gateway");
        let said = |now: &Registration| match now {
            Registration::Registered => true,
            Registration::Refused(why) => !does && why.to_string().contains("belongs to"),
            _ => false,
        };
        let now = registration.wait_for(said).await.unwrap().clone();
        assert_eq!(matches!(now, Registration::Registered), does, "{now:?}");
        assert_eq!(self.model.serve(&node.id().to_string(), "pub"), does);
        self.ask("status").await;
    }

    fn start_again(&mut self) {
        drop(self.program.take());
        self.program = Some(programs::gateway(&self.dir));
        self.model.start_again();
    }
}

/// Answers nothing.
struct Nothing;

impl Service for Nothing {
    fn call(
        self: Arc<Self>,
        _: Caller,
        method: String,
        _: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move { Err(AppError::NoSuchMethod(method)) })
    }
}

/// A back end that serves pub to the gateway at `at`, once it has paired.
async fn depot(at: &PeerAddr) -> Node {
    let node = Node::builder().relays(Relays::None).serve("pub", Nothing);
    node.behind_gateway(at.clone()).bind().await.unwrap()
}

/// What setup reads of an answer to `line`.
fn what_counts(line: &str, answer: Result<String, String>) -> String {
    let answer = match answer {
        Ok(answer) => answer,
        Err(why) => {
            let known = [
                "no phone is paired with the key",
                "no phone or back end is paired with the key",
                "no ticket named",
            ];
            let known = known.into_iter().find(|start| why.starts_with(start));
            return format!("refused: {}", known.unwrap_or("for another reason"));
        }
    };
    match line.split(' ').next().unwrap() {
        "household" if line == "household" => answer,
        "ticket" => answer,
        "status" => {
            // The apps, and which back end has each; what is paired.
            let mut lists: Vec<Vec<String>> = Vec::new();
            let mut counts = false;
            for line in answer.lines() {
                if !line.starts_with("  ") {
                    let starts = ["apps (", "phones (", "back ends ("];
                    counts = starts.iter().any(|start| line.starts_with(start));
                    lists.push(Vec::new());
                }
                if let Some(list) = lists.last_mut().filter(|_| counts) {
                    // Whether it is reached now is not the model's to know.
                    list.push(line.replace(" offline by ", " served by "));
                }
            }
            lists.iter_mut().for_each(|list| list.sort_unstable());
            lists.concat().join("\n")
        }
        _ => "done".into(),
    }
}

#[tokio::test]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY"]
async fn the_model_of_the_gateway_answers_as_it_does() {
    let whole = tokio::time::timeout(Duration::from_secs(120), the_model_answers());
    whole.await.expect("within two minutes");
}

async fn the_model_answers() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let mut both = Both {
        program: Some(programs::gateway(&dir)),
        dir,
        model: model::Gateway::default(),
        tickets: Vec::new(),
    };
    let (phone, agent, other) = (node().await, node().await, node().await);
    let (key, agents) = (phone.id().to_string(), agent.id().to_string());

    both.ask("household").await;
    let pair = |person: &str| format!("pair phone --role app --person {person} --nothing");
    let page = format!("--origin {} --person ana --nothing", model::ORIGIN);
    let mut asks = vec![
        "household set 3 ana=owner bo=minor".to_owned(),
        "household".into(),
        "household set 3 bo=minor ana=owner".into(),
        "household set 2 ana=owner bo=minor".into(),
        "household set 3 ana=owner bo=adult".into(),
        pair("bo"),
        "ticket T0".into(),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }
    assert!(both.redeem(0, &phone).await);
    asks = vec![
        "ticket T0".into(),
        "withdraw T0".into(),
        "status".into(),
        format!("scope {key} --app drive/use --app drive/look"),
        "status".into(),
        pair("ana"),
        "withdraw T1".into(),
        "ticket T1".into(),
        "withdraw T1".into(),
        pair("ana"),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }
    assert!(!both.redeem(1, &phone).await, "it was withdrawn");
    assert!(!both.redeem(0, &phone).await, "it was redeemed already");
    assert!(!both.redeem(0, &agent).await, "by another device");
    // Passed on to ana, the phone may use nothing.
    assert!(both.redeem(2, &phone).await);
    assert!(
        both.ask("status")
            .await
            .contains("ana's app, may use nothing")
    );
    // It stays an app, whatever ticket it redeems.
    both.ask(&format!("pair browser --role setup {page}")).await;
    assert!(!both.redeem(3, &phone).await);
    both.ask("pair agent helper --person bo --nothing").await;
    assert!(both.redeem(4, &agent).await);
    // And an agent stays the one it is.
    both.ask("pair agent other --person bo --nothing").await;
    assert!(!both.redeem(5, &agent).await);
    both.ask(&pair("bo")).await;
    asks = vec![
        "pair agent helper --person dee --nothing".into(),
        format!("scope {agents} --app builder/make"),
        "status".into(),
        format!("unpair {}", NodeKey::from_bytes(&[7; 32]).public()),
        format!("scope {} --nothing", NodeKey::from_bytes(&[7; 32]).public()),
        "household set 5 ana=owner bo=removed".into(),
        "ticket T6".into(),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }
    assert!(!both.redeem(6, &other).await, "bo was removed");
    asks = vec![
        format!("scope {agents} --nothing"),
        pair("bo"),
        "status".into(),
        format!("unpair {agents}"),
        format!("unpair {agents}"),
        "household set 6 ana=owner".into(),
        "household set 6 ana=owner bo=adult".into(),
        "household".into(),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }

    // Back ends: the first to serve an app has it until it is unpaired.
    let gateway = both.tickets[0].0.addr.clone();
    let (first, second) = (depot(&gateway).await, depot(&gateway).await);
    let keys = [&first, &second].map(|node| node.id().to_string());
    both.ask("pair back-end").await;
    assert!(!both.redeem(7, &other).await, "it is no phone's");
    assert!(both.redeem_back_end(7, &first).await);
    both.serves(&first, true).await;
    both.ask("pair back-end").await;
    assert!(both.redeem_back_end(8, &second).await);
    both.serves(&second, false).await;
    both.ask("pair back-end").await;
    asks = vec![
        "withdraw T9".into(),
        "ticket T9".into(),
        format!("unpair {}", keys[0]),
        "status".into(),
        format!("unpair {}", keys[0]),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }

    both.start_again();
    assert!(both.ask("household").await.contains("held"));
    asks = vec![
        "ticket T3".into(),
        "withdraw T3".into(),
        format!("scope {key} --app drive/look"),
        "status".into(),
        pair("ana"),
        "household set 4 ana=owner bo=removed".into(),
        "household".into(),
        "household set 5 ana=owner bo=removed".into(),
        "household".into(),
        pair("ana"),
        "ticket T10".into(),
        "household set 6 ana=owner bo=removed cy=adult".into(),
        "household".into(),
    ];
    for ask in asks.drain(..) {
        both.ask(&ask).await;
    }
}
