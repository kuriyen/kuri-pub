//! `kuri-pub-upload` against a depot behind a gateway, all on loopback.

use std::net::{Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{Gateway, Node, Pairing, PeerSet, Relays};
use kuri_pub::{Channel, Kind, Name, Origin, Version};
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings};

const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

async fn upload(args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_kuri-pub-upload"))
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

/// The one line of JSON a run prints.
fn json(said: &str) -> serde_json::Value {
    assert_eq!(said.lines().count(), 1, "{said}");
    serde_json::from_str(said).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_uploads_a_directory_and_a_list() {
    tokio::time::timeout(Duration::from_secs(90), async {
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

        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("home.ticket"),
            format!("{}\n", phones.issue(at.clone(), MINUTE)),
        )
        .unwrap();
        let s = state.to_str().unwrap();
        let tree = dir.path().join("mod");
        std::fs::create_dir_all(tree.join("extra")).unwrap();
        std::fs::write(tree.join("Camera.pak"), b"pak").unwrap();
        std::fs::write(tree.join("extra/readme.txt"), b"hello").unwrap();
        let t = tree.to_str().unwrap();

        let said = json(
            &upload(&[s, "mod.bg3", "Better Camera", "1.0", t])
                .await
                .unwrap(),
        );
        assert_eq!(said["kind"], "mod.bg3");
        assert_eq!(said["name"], "Better Camera");
        assert_eq!(said["version"], "1.0");
        assert_eq!(said["created"], true);
        assert_eq!(said["files"], 2);
        assert_eq!(said["bytes"], 8);
        assert!(said.get("channel").is_none());
        let m = depot
            .manifest(
                &Kind::new("mod.bg3").unwrap(),
                &Name::new("Better Camera").unwrap(),
                &Version::new("1.0").unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(said["manifest"], m.digest().to_string());
        let paths: Vec<&str> = m.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["Camera.pak", "extra/readme.txt"]);
        assert_eq!(m.origin(), Some(&Origin::Upload));
        assert!(!state.join("home.ticket").exists());

        // What the depot holds now, manifest and all, and what still fits.
        let asks = state.clone();
        let out = tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_kuri-pub-space"))
                .arg(asks)
                .output()
                .expect("it runs")
        })
        .await
        .unwrap();
        assert!(out.status.success(), "{out:?}");
        let space = json(&String::from_utf8_lossy(&out.stdout));
        assert_eq!(space["blobs"], 8 + m.bytes().len());
        assert_eq!(space["disk"].is_object(), cfg!(unix), "{space}");
        #[cfg(unix)]
        {
            let (total, free) = (&space["disk"]["total"], &space["disk"]["free"]);
            assert!(total.as_u64().unwrap() >= free.as_u64().unwrap(), "{space}");
        }

        // The same files again: published already, not a conflict.
        let again = json(
            &upload(&[s, "mod.bg3", "Better Camera", "1.0", t])
                .await
                .unwrap(),
        );
        assert_eq!(again["created"], false);
        assert_eq!(again["manifest"], said["manifest"]);

        // Other files under the same version: the depot's conflict.
        std::fs::write(tree.join("Camera.pak"), b"changed").unwrap();
        let e = upload(&[s, "mod.bg3", "Better Camera", "1.0", t])
            .await
            .unwrap_err();
        assert!(e.contains("conflict"), "{e}");

        // A list, with a fact, moving a channel.
        let list = json(
            &upload(&[
                s,
                "mod.bg3",
                "Evening",
                "1",
                "--dep",
                "mod.bg3",
                "Better Camera",
                "1.0",
                "--meta",
                "game",
                "bg3",
                "--channel",
                "stable",
            ])
            .await
            .unwrap(),
        );
        assert_eq!(list["files"], 0);
        assert_eq!(list["channel"]["name"], "stable");
        assert_eq!(list["channel"]["previous"], serde_json::Value::Null);
        assert_eq!(list["channel"]["seq"], 1);
        let found = depot
            .on_channel(
                &Kind::new("mod.bg3").unwrap(),
                &Name::new("Evening").unwrap(),
                &Channel::new("stable").unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(found.manifest.deps()[0].req, "1.0");
        assert_eq!(
            found.manifest.meta().get("game").map(String::as_str),
            Some("bg3")
        );

        // A STATE inside DIR would upload the key.
        let inner = tree.join(".state");
        std::fs::create_dir_all(&inner).unwrap();
        for f in ["client.key", "home"] {
            std::fs::copy(state.join(f), inner.join(f)).unwrap();
        }
        let e = upload(&[inner.to_str().unwrap(), "mod.bg3", "Keyed", "1", t])
            .await
            .unwrap_err();
        assert!(e.contains("inside DIR"), "{e}");
        std::fs::remove_dir_all(&inner).unwrap();

        let e = upload(&[s, "mod.bg3", "Evening", "2"]).await.unwrap_err();
        assert!(e.contains("nothing to publish"), "{e}");
        let e = upload(&[s, "mod.bg3", "Evening", "2", "--bogus"])
            .await
            .unwrap_err();
        assert!(e.contains("usage"), "{e}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("Camera.pak", tree.join("link.pak")).unwrap();
            let e = upload(&[s, "mod.bg3", "Linked", "1", t]).await.unwrap_err();
            assert!(e.contains("link"), "{e}");
        }
    })
    .await
    .expect("within 90 seconds");
}
