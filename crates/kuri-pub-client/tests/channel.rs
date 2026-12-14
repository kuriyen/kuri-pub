//! `kuri-pub-channel`, the way back when a change breaks the page, between
//! a real gateway and a depot behind it: paired from a ticket once, it
//! says where `stable` points and moves it back to the version before, and
//! with `--from` moves it only from the version named.

use std::net::{Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{Gateway, Node, Pairing, PeerSet, Relays};
use kuri_pub::{Channel, Digest, Kind, Manifest, ManifestBuilder, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings};

const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// Runs the program with `args`, on a thread so the test's runtime goes on
/// serving the gateway and the depot; its stdout, or its stderr if it
/// failed.
async fn channel(args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_kuri-pub-channel"))
            .args(&args)
            .output()
            .expect("it runs");
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    })
    .await
    .unwrap()
}

async fn release(depot: &Pub, version: &str) -> Manifest {
    let page = format!("<p>{version}</p>\n");
    let digest = Digest::sha256(page.as_bytes());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.html");
    std::fs::write(&path, &page).unwrap();
    depot.put(&digest, &path).await.unwrap();
    let m = ManifestBuilder::new(
        &Kind::new("app").unwrap(),
        &Name::new("page").unwrap(),
        &Version::new(version).unwrap(),
    )
    .file("index.html", &digest, page.len() as u64)
    .origin(&Origin::Upload)
    .build()
    .unwrap();
    depot.publish(&m).await.unwrap();
    m
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_where_stable_points_and_moves_it_back() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let gateway = Gateway::new(PeerSet::default());
        let phones = Pairing::new(PeerSet::default());
        let gateway_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .pairing(phones.clone())
            .gateway(gateway.clone())
            .bind()
            .await
            .unwrap();
        let at = gateway_node.bound_addr();
        let store = tempfile::tempdir().unwrap();
        let depot = Depot::open(store.path(), Settings::default()).unwrap();
        let depot_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .serve(kuri_pub::APP, DepotService(Arc::new(depot)))
            .behind_gateway(at.clone())
            .bind()
            .await
            .unwrap();
        depot_node
            .pair_gateway(&gateway.pairing().issue(at.clone(), MINUTE))
            .await
            .unwrap();
        // Paired is not yet registered: the gateway forwards `pub` to the
        // depot only once it is, and a phone that asks before is told the
        // app is not served.
        depot_node
            .registration()
            .expect("behind a gateway")
            .wait_for(|r| matches!(r, kuri_link::Registration::Registered))
            .await
            .expect("the depot registers");
        let phone = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .bind()
            .await
            .unwrap();
        phone.pair(&phones.issue(at.clone(), MINUTE)).await.unwrap();
        let depot = Pub(phone.connect(at.clone(), kuri_pub::APP).await.unwrap());
        let stable = Channel::new("stable").unwrap();
        let one = release(&depot, "1.0").await;
        depot.set_channel(&one, &stable, None).await.unwrap();
        let two = release(&depot, "1.1").await;
        depot.set_channel(&two, &stable, None).await.unwrap();

        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let s = state.to_str().unwrap();
        let e = channel(&[s, "app", "page", "stable"]).await.unwrap_err();
        assert!(e.contains("leave a ticket"), "{e}");
        std::fs::write(
            state.join("home.ticket"),
            format!("{}\n", phones.issue(at.clone(), MINUTE)),
        )
        .unwrap();
        let said = channel(&[s, "app", "page", "stable"]).await.unwrap();
        assert_eq!(said, "stable -> 1.1 (seq 2)\n  1.0\n  1.1 <-\n");
        assert!(!state.join("home.ticket").exists());

        let said = channel(&[s, "app", "page", "stable", "1.0"]).await.unwrap();
        assert_eq!(said, "stable: 1.1 -> 1.0 (seq 3)\n");
        let found = depot
            .on_channel(two.kind(), two.name(), &stable)
            .await
            .unwrap();
        assert_eq!(found.manifest.version().as_str(), "1.0");
        // A command written for stable at 1.1 leaves it alone at 1.0.
        let e = channel(&[s, "app", "page", "stable", "1.1", "--from", "1.1"])
            .await
            .unwrap_err();
        assert!(
            e.contains("stable points to 1.0, not 1.1: left where it is"),
            "{e}"
        );
        let said = channel(&[s, "app", "page", "stable", "1.1", "--from", "1.0"])
            .await
            .unwrap();
        assert_eq!(said, "stable: 1.0 -> 1.1 (seq 4)\n");
        let e = channel(&[s, "app", "page", "stable", "9.9"])
            .await
            .unwrap_err();
        assert!(e.contains("not_found"), "{e}");
    })
    .await
    .expect("within a minute");
}
