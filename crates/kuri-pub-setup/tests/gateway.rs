//! Setup's commands against Kuri Link's own gateway program, which is not a
//! dependency: `KURI_LINK_GATEWAY` names it. It must be 0.8.0 or later: 0.7.0
//! refuses to narrow a device before it is given the household, and pairs no
//! agent.
//!
//! ```text
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup -- --ignored
//! ```

mod programs;

use std::collections::BTreeMap;
use std::time::Duration;

use kuri_link::{Node, Relays, TicketState};
use kuri_pub::access;
use kuri_pub_setup::forgets::Forgets;
use kuri_pub_setup::gateway::{
    self, AtGateway, Control, ControlError, Phones, Socket, Stands, issue, stands,
};
use kuri_pub_setup::grants::{Served, Services};
use kuri_pub_setup::household::{Device, Home, Resident, Role, Ticket};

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
        let status = self.socket.ask("status").await.unwrap();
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

    // Started again, the gateway serves no device until it is given the
    // household, the same number again included.
    drop(program);
    let _program = programs::gateway(&dir);
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::Held(2));
    setup.bring().await.unwrap();
    assert_eq!(stands(&setup.socket).await.unwrap(), Stands::At(2));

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
    let unpair = format!("unpair {key}");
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
    let status = setup.socket.ask("status").await.unwrap();
    assert!(status.contains("phones (0)"), "{status}");
    assert_eq!(setup.at.number(), setup.number);
    let again = issue(&setup.socket, &bos, "").await;
    assert!(again.is_err(), "a removed name is not given again");
}
