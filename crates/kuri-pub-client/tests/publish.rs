//! `kuri-pub-publish`, the way a base gets into the depot, between a real
//! gateway and a depot behind it: the version it publishes has the built
//! files, and a source a builder can unpack to the same tree.

use std::net::{Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{Gateway, Node, Pairing, PeerSet, Relays};
use kuri_pub::{Kind, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings};

const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// Runs the program with `args` on a thread, so the test's runtime goes on
/// serving the gateway and the depot; its stdout, or its stderr if it
/// failed.
async fn publish(args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_kuri-pub-publish"))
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

#[tokio::test(flavor = "multi_thread")]
async fn it_publishes_a_base_with_its_source() {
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
        depot_node
            .registration()
            .expect("behind a gateway")
            .wait_for(|r| matches!(r, kuri_link::Registration::Registered))
            .await
            .expect("the depot registers");

        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("front")).unwrap();
        std::fs::write(tree.join("kuri-pub.build"), "build = \"b\"\n").unwrap();
        std::fs::write(tree.join("front/page.txt"), "source\n").unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir_all(out.join("assets")).unwrap();
        std::fs::write(out.join("index.html"), "<p>1.0</p>\n").unwrap();
        std::fs::write(out.join("assets/a.txt"), "a\n").unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        let state = dir.path().join("state");
        let s = state.to_str().unwrap();
        let (t, o) = (tree.to_str().unwrap(), out.to_str().unwrap());
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("home.ticket"),
            format!("{}\n", phones.issue(at.clone(), MINUTE)),
        )
        .unwrap();

        // Nothing to publish is refused before the depot is reached: the
        // ticket is still there.
        let e = publish(&[s, "app", "page", "1.0", t, empty.to_str().unwrap()])
            .await
            .unwrap_err();
        assert!(e.contains("no files to publish"), "{e}");
        // Packed before the outputs were read, and removed all the same.
        assert_eq!(
            tars(&state),
            Vec::<String>::new(),
            "a failed run leaves no tree"
        );
        assert!(state.join("home.ticket").exists());

        let said = publish(&[s, "app", "page", "1.0", t, o]).await.unwrap();
        assert!(said.starts_with("app/page 1.0: "), "{said}");
        assert!(said.contains("(2 files, source sha256:"), "{said}");
        assert!(!state.join("home.ticket").exists());
        assert_eq!(
            tars(&state),
            Vec::<String>::new(),
            "the packed tree is removed"
        );
        // Once more is the same version, and fine.
        publish(&[s, "app", "page", "1.0", t, o]).await.unwrap();

        let phone = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback())
            .bind()
            .await
            .unwrap();
        phone.pair(&phones.issue(at.clone(), MINUTE)).await.unwrap();
        let depot = Pub(phone.connect(at.clone(), kuri_pub::APP).await.unwrap());
        let m = depot
            .manifest(
                &Kind::new("app").unwrap(),
                &Name::new("page").unwrap(),
                &Version::new("1.0").unwrap(),
            )
            .await
            .unwrap();
        let mut files: Vec<(&str, u64)> = m
            .files()
            .iter()
            .map(|f| (f.path.as_str(), f.size))
            .collect();
        files.sort();
        assert_eq!(files, [("assets/a.txt", 2), ("index.html", 11)]);
        let Some(Origin::Build { source }) = m.origin() else {
            panic!("built from a source: {:?}", m.origin());
        };
        let packed = depot.fetch_whole(source, 1 << 20).await.unwrap();
        let mut expected = Vec::new();
        kuri_pub::tree::write(&tree, &|_, _| false, &mut expected).unwrap();
        assert_eq!(
            packed, expected,
            "the source is the tree, packed as a builder unpacks it"
        );
    })
    .await
    .expect("within a minute");
}

/// The packed trees left in STATE.
fn tars(state: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(state)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tar"))
        .collect()
}
