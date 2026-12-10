//! `kuri-pub-bg3mm` against a depot behind a gateway, all on loopback.

use std::net::{Ipv4Addr, SocketAddr};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{Gateway, Node, Pairing, PeerSet, Relays};
use kuri_pub::{Dep, Digest, Kind, ManifestBuilder, Name, Origin, Version};
use kuri_pub_bg3::pak::write::pak;
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings};

const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

async fn bg3mm(args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_kuri-pub-bg3mm"))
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

fn meta(uuid: &str, folder: &str) -> String {
    format!(
        r#"<save><node id="ModuleInfo"><attribute id="Folder" value="{folder}"/>
        <attribute id="Name" value="{folder}"/><attribute id="UUID" value="{uuid}"/>
        <attribute id="Version64" value="36028797018963968"/></node></save>"#
    )
}

/// Publishes NAME VERSION of `mod.bg3`, with `files` or, with none, as a
/// list of `deps`.
async fn publish(
    depot: &Pub,
    name: &str,
    version: &str,
    files: &[(&str, Vec<u8>)],
    deps: &[(&str, &str)],
) {
    let dir = tempfile::tempdir().unwrap();
    let mods = Kind::new("mod.bg3").unwrap();
    let mut m = ManifestBuilder::new(
        &mods,
        &Name::new(name).unwrap(),
        &Version::new(version).unwrap(),
    )
    .origin(&Origin::Upload);
    for (path, bytes) in files {
        let digest = Digest::sha256(bytes);
        let at = dir.path().join(digest.hex());
        std::fs::write(&at, bytes).unwrap();
        depot.put(&digest, &at).await.unwrap();
        m = m.file(path, &digest, bytes.len() as u64);
    }
    let deps: Vec<Dep> = deps
        .iter()
        .map(|(n, v)| Dep {
            kind: mods.clone(),
            name: Name::new(*n).unwrap(),
            req: (*v).into(),
        })
        .collect();
    depot
        .publish(&m.deps(&deps).build().unwrap())
        .await
        .unwrap();
}

/// The names in a zip and the bytes of its first file.
fn zip_names(zip: &[u8]) -> (Vec<String>, Vec<u8>) {
    let u16_at = |at: usize| u16::from_le_bytes(zip[at..at + 2].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap()) as usize;
    let end = zip.len() - 22;
    let mut at = u32_at(end + 16);
    let mut names = Vec::new();
    for _ in 0..u16_at(end + 10) {
        let len = u16_at(at + 28);
        names.push(String::from_utf8(zip[at + 46..at + 46 + len].to_vec()).unwrap());
        at += 46 + len;
    }
    let first = 30 + u16_at(26);
    (names, zip[first..first + u32_at(22)].to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_becomes_an_archive_bg3_mod_manager_imports() {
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

        let camera = pak(&[(
            "Mods/Camera/meta.lsx",
            meta("u-camera", "Camera").as_bytes(),
            2,
        )]);
        let tweaks = pak(&[(
            "Mods/Tweaks/meta.lsx",
            meta("u-tweaks", "Tweaks").as_bytes(),
            1,
        )]);
        let patch = pak(&[("Public/Shared/x.txt", b"x", 0)]);
        publish(
            &depot,
            "Better Camera",
            "1.0",
            &[("Camera.pak", camera), ("readme.txt", b"hi".to_vec())],
            &[],
        )
        .await;
        publish(
            &depot,
            "Tweaks",
            "3",
            &[("Tweaks.pak", tweaks), ("extra/Patch.pak", patch)],
            &[],
        )
        .await;
        publish(
            &depot,
            "Inner",
            "1",
            &[],
            &[("Tweaks", "3"), ("Better Camera", "1.0")],
        )
        .await;
        publish(
            &depot,
            "Evening",
            "1",
            &[],
            &[("Better Camera", "1.0"), ("Inner", "1")],
        )
        .await;
        publish(
            &depot,
            "Bare",
            "1",
            &[("readme.txt", b"no mod".to_vec())],
            &[],
        )
        .await;
        publish(&depot, "Broken", "1", &[], &[("Bare", "1")]).await;

        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("home.ticket"),
            format!("{}\n", phones.issue(at.clone(), MINUTE)),
        )
        .unwrap();
        let s = state.to_str().unwrap();

        let said = bg3mm(&[s, "Evening", "1"]).await.unwrap();
        let lines: Vec<&str> = said.lines().collect();
        assert!(lines[0].starts_with("bg3mm/Evening 1: sha256:"), "{said}");
        assert!(lines[0].contains("(Evening.zip, "), "{said}");
        assert_eq!(
            &lines[1..],
            [
                "  1. Camera 1.0.0.0  u-camera",
                "  2. Tweaks 1.0.0.0  u-tweaks",
                "  override: Patch.pak (Tweaks 3)",
            ]
        );
        let left: Vec<_> = std::fs::read_dir(&state)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("bg3mm."))
            .collect();
        assert!(left.is_empty(), "{left:?}");

        let archive = depot
            .manifest(
                &Kind::new("bg3mm").unwrap(),
                &Name::new("Evening").unwrap(),
                &Version::new("1").unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(archive.deps()[0].name.as_str(), "Evening");
        let file = &archive.files()[0];
        assert_eq!(file.path, "Evening.zip");
        let zip = depot.fetch_whole(&file.digest, file.size).await.unwrap();
        let (names, json) = zip_names(&zip);
        assert_eq!(
            names,
            ["Evening.json", "Camera.pak", "Tweaks.pak", "Patch.pak"]
        );
        let json = String::from_utf8(json).unwrap();
        assert!(
            json.find("u-camera").unwrap() < json.find("u-tweaks").unwrap(),
            "{json}"
        );

        // Again: the same archive, published already.
        let again = bg3mm(&[s, "Evening", "1"]).await.unwrap();
        assert_eq!(again.lines().next(), lines.first().copied());

        // One mod alone is an archive of one.
        let one = bg3mm(&[s, "Better Camera", "1.0"]).await.unwrap();
        assert!(
            one.contains("(Better Camera.zip, ") && one.contains("1. Camera"),
            "{one}"
        );

        // É.pak and é.pak are one file in a Windows folder.
        let upper = pak(&[("Mods/E1/meta.lsx", meta("u-e1", "E1").as_bytes(), 0)]);
        let lower = pak(&[("Mods/E2/meta.lsx", meta("u-e2", "E2").as_bytes(), 0)]);
        publish(&depot, "Upper", "1", &[("É.pak", upper)], &[]).await;
        publish(&depot, "Lower", "1", &[("é.pak", lower)], &[]).await;
        publish(
            &depot,
            "Accents",
            "1",
            &[],
            &[("Upper", "1"), ("Lower", "1")],
        )
        .await;
        let e = bg3mm(&[s, "Accents", "1"]).await.unwrap_err();
        assert!(
            e.contains("Lower 1 and Upper 1 both have a package named é.pak"),
            "{e}"
        );

        let e = bg3mm(&[s, "Broken", "1"]).await.unwrap_err();
        assert!(e.contains("Bare 1 has no .pak"), "{e}");
        let e = bg3mm(&[s, "Nowhere", "1"]).await.unwrap_err();
        assert!(e.contains("not_found"), "{e}");
    })
    .await
    .expect("within 90 seconds");
}
