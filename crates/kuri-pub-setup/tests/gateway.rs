//! Setup's commands against Kuri Link's own gateway program, which is not a
//! dependency: `KURI_LINK_GATEWAY` names it. It must be newer than 0.7.0,
//! which refuses to narrow a device before it is given the household.
//!
//! ```text
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup -- --ignored
//! ```

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use kuri_link::{Node, Relays, Role, Ticket};
use kuri_pub::access;
use kuri_pub_setup::forgets::Forgets;
use kuri_pub_setup::gateway::{AtGateway, Control, Device, Home, Resident, Socket};
use kuri_pub_setup::grants::Served;

struct Gateway(Child);

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(dir: &Path) -> Gateway {
    let program = std::env::var_os("KURI_LINK_GATEWAY").expect("KURI_LINK_GATEWAY is set");
    let mut gateway = Gateway(
        Command::new(program)
            .arg("--dir")
            .arg(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the gateway starts"),
    );
    let mut line = String::new();
    BufReader::new(gateway.0.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("the gateway says it serves");
    gateway
}

#[tokio::test]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY"]
async fn the_gateway_does_as_setup_says() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let gateway = start(&dir);
    let socket = Socket::of(&dir);
    let status = async || socket.ask("status").await.unwrap();
    let services = BTreeMap::from([(
        "drive".to_owned(),
        vec![Served {
            app: "pub-drive".into(),
            methods: access::DRIVE,
        }],
    )]);
    let (mut at, forgets) = (AtGateway::default(), Forgets::default());

    // Ana, an owner, before she has any device.
    let mut home = Home::default();
    let ana = Resident {
        owner: true,
        ..Resident::default()
    };
    home.persons.insert("ana".into(), ana);
    at.take(&home);
    at.bring(&socket, 1, &home, &services, &forgets)
        .await
        .unwrap();

    // Her phone pairs, and may use nothing until setup says so.
    let issued = socket
        .ask("pair phone --role app --nothing --person ana")
        .await;
    let ticket: Ticket = issued.unwrap().trim().parse().unwrap();
    let phone = Node::builder().relays(Relays::None).bind().await.unwrap();
    phone.pair(&ticket).await.unwrap();
    let key = phone.id().to_string();
    let listed = format!("{key} ana's app, may use nothing");
    assert!(status().await.contains(&listed), "{}", status().await);
    let device = Device {
        person: "ana".into(),
        role: Role::App,
    };
    home.devices.insert(key.clone(), device);
    at.take(&home);
    let unknown = at.bring(&socket, 2, &home, &services, &forgets).await;
    assert!(unknown.unwrap().is_empty());
    assert!(status().await.contains("pub-drive/list"));

    // Started again, the gateway serves no device until it is given the
    // household, the same number again included.
    drop(gateway);
    let _gateway = start(&dir);
    assert!(status().await.contains("held until setup gives it again"));
    at.bring(&socket, 2, &home, &services, &forgets)
        .await
        .unwrap();
    assert!(!status().await.contains("held until"));

    // Unpaired there by hand, it is said to be unknown.
    socket.ask(&format!("unpair {key}")).await.unwrap();
    let unknown = at.bring(&socket, 2, &home, &services, &forgets).await;
    assert_eq!(unknown.unwrap(), [key]);

    // Bo's phone redeems a ticket just before setup withdraws it.
    let mut bo = home.clone();
    bo.persons.insert("bo".into(), Resident::default());
    at.take(&bo);
    at.bring(&socket, 3, &bo, &services, &forgets)
        .await
        .unwrap();
    let issued = socket
        .ask("pair phone --role app --nothing --person bo")
        .await;
    let ticket: Ticket = issued.unwrap().trim().parse().unwrap();
    bo.tickets.insert(ticket.id());
    at.take(&bo);
    let late = Node::builder().relays(Relays::None).bind().await.unwrap();
    late.pair(&ticket).await.unwrap();
    // Removed, with the phone the household never held, and ana's.
    home.devices.clear();
    home.removed.insert("bo".into());
    at.take(&home);
    at.bring(&socket, 4, &home, &services, &forgets)
        .await
        .unwrap();
    let now = status().await;
    assert!(now.contains("phones (0)"), "{now}");
    assert_eq!(at.number(), 4);
    let refused = socket
        .ask("pair phone --role app --nothing --person bo")
        .await;
    assert!(refused.is_err(), "a removed name is not given again");
}
