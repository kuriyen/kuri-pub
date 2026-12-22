//! pub added to a home whose files are on a machine of their own, by the real
//! programs: `kuri-pub-setup`, Kuri Link's gateway, and `kuri-pub-files`,
//! which runs the real depot. The household's log is a stand-in.
//!
//! `KURI_LINK_GATEWAY` names the gateway's program (`tests/gateway.rs`).
//! `kuri-pub-files` is another crate's: it is taken from beside setup's own
//! program, or from where `KURI_PUB_FILES` says.
//!
//! ```text
//! cargo build -p kuri-pub-files
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup --test files -- --ignored
//! ```

#![cfg(target_os = "linux")]

mod dot;
mod programs;

use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use kuri_link::{Client, Node, PeerAddr, Relays, Ticket, Value};
use kuri_pub::setup::{self, Household, Issued, Made, ServiceItem, To};
use kuri_pub::{Digest, methods};
use kuri_pub_client::Pub;
use kuri_pub_setup::gateway::{self, Control, Socket};
use serde_json::json;

use dot::Served;
use programs::{Program, Setup, append, behind, soon};

/// The machine that has the files.
struct There {
    dir: PathBuf,
    program: Option<Program>,
}

impl There {
    /// Made ready as the installer does: configured, and with a ticket to pair
    /// by.
    async fn prepared(dir: PathBuf, gateway: &Socket) -> There {
        let mut own = DirBuilder::new();
        own.recursive(true).mode(0o700);
        own.create(dir.join("state/own")).unwrap();
        let at = dir.display();
        let text =
            format!("state = '{at}/state'\n[depot]\nstore = '{at}/store'\nshare = '{at}/mods'\n");
        fs::write(dir.join("files.toml"), text).unwrap();
        let ticket = gateway::issue_back_end(gateway).await.unwrap();
        fs::write(dir.join("state/own/gateway.ticket"), ticket.to_string()).unwrap();
        There { dir, program: None }
    }

    fn start(&mut self) {
        let program = std::env::var_os("KURI_PUB_FILES").map(PathBuf::from);
        let beside =
            Path::new(env!("CARGO_BIN_EXE_kuri-pub-setup")).with_file_name("kuri-pub-files");
        let program = program.unwrap_or(beside);
        assert!(program.exists(), "build kuri-pub-files first");
        let mut command = Command::new(program);
        command.arg(self.dir.join("files.toml"));
        command.stdin(Stdio::null()).stderr(append(&self.said()));
        self.program = Some(Program::start(&mut command));
    }

    fn stop(&mut self) {
        self.program = None;
    }

    fn said(&self) -> PathBuf {
        self.dir.join("said")
    }

    /// Whether the depot has a pairing.
    fn has_a_depot(&self) -> bool {
        self.dir.join("state/depot/gateway").exists()
    }
}

impl Drop for There {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let said = fs::read_to_string(self.said()).unwrap_or_default();
            eprintln!("kuri-pub-files said:\n{said}");
        }
    }
}

fn household(setup: &Setup) -> Household {
    setup.ask(setup::HOUSEHOLD, json!({})).unwrap()
}

/// Whether every change is done.
fn is_done(setup: &Setup) -> bool {
    let household = household(setup);
    household.done == household.number && household.waiting.is_empty()
}

fn service(setup: &Setup) -> ServiceItem {
    let mut services = household(setup).services.into_iter();
    services.find(|item| item.service == "pub").unwrap()
}

/// The line that says which back end serves pub, if one does.
async fn serves(gateway: &Socket) -> Option<String> {
    let status = gateway.ask(&gateway::Command::new("status")).await.unwrap();
    let line = status.lines().find(|line| line.starts_with("  pub "));
    line.map(str::to_owned)
}

/// Ana's phone.
struct Phone {
    node: Node,
    gateway: PeerAddr,
}

impl Phone {
    async fn depot(&self) -> Result<Client, String> {
        let client = self.node.connect(self.gateway.clone(), methods::APP);
        client.await.map_err(|e| e.to_string())
    }

    /// Whether the depot answers it.
    async fn uses_pub(&self) -> bool {
        match self.depot().await {
            Ok(depot) => depot
                .call(methods::KINDS, Value::Map(Vec::new()))
                .await
                .is_ok(),
            Err(_) => false,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY, and kuri-pub-files"]
async fn pub_runs_where_the_files_are() {
    let whole = tokio::time::timeout(Duration::from_secs(400), pub_is_added_and_removed());
    whole.await.expect("within seven minutes");
}

async fn pub_is_added_and_removed() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let _gateway = programs::gateway(&dir);
    let control = Socket::of(&dir);
    let _log = behind(&control, "dot", Served::default()).await;
    let mut there = There::prepared(scratch.path().join("files"), &control).await;
    there.start();
    let mut setup = Setup::of(scratch.path(), &dir, "files = [\"pub\"]");
    setup.start();
    soon("setup answers on its machine", async || {
        setup.ask::<Household>(setup::HOUSEHOLD, json!({})).is_ok()
    })
    .await;
    soon("the program there is behind the gateway", async || {
        let status = control.ask(&gateway::Command::new("status")).await;
        status.is_ok_and(|status| status.contains("  pub-files served by "))
    })
    .await;
    let ana = json!({"person": "ana", "minor": false, "owner": true});
    let _: Made = setup.ask(setup::ADD_PERSON, ana).unwrap();
    let args = json!({"person": "ana", "role": "app"});
    let issued: Issued = setup.ask(setup::PAIR, args).unwrap();
    let node = Node::builder().relays(Relays::None).bind().await.unwrap();
    let ticket: Ticket = issued.ticket.parse().unwrap();
    let gateway = node.pair(&ticket).await.unwrap();
    let phone = Phone { node, gateway };
    soon("ana's phone is in the household", async || is_done(&setup)).await;

    // The folder that mods are delivered to is not there: the depot says so,
    // and nothing is left of it.
    let pub_ = json!({"service": "pub"});
    let refused = setup.ask::<Made>(setup::ADD_SERVICE, pub_.clone());
    let refused = refused.unwrap_err();
    assert!(
        refused.contains("not_started") && refused.contains("mods"),
        "{refused}"
    );
    assert!(!service(&setup).added && !there.has_a_depot());
    soon("all of it is undone", async || is_done(&setup)).await;
    fs::create_dir(there.dir.join("mods")).unwrap();

    // Added, ana's phone keeps something in it.
    let made: Made = setup.ask(setup::ADD_SERVICE, pub_.clone()).unwrap();
    assert!(made.done, "it runs once it is said to be added");
    assert!(service(&setup).runs && there.has_a_depot());
    let first = serves(&control).await.expect("it is behind the gateway");
    soon("ana's phone uses it", async || phone.uses_pub().await).await;
    let kept = scratch.path().join("kept");
    fs::write(&kept, "a story").unwrap();
    let digest = Digest::sha256(b"a story");
    let depot = Pub(phone.depot().await.unwrap());
    depot.put(&digest, &kept).await.unwrap();

    // Removed, it is gone at once from that machine and from the gateway.
    let remove = |setup: &Setup| {
        setup
            .ask::<Made>(setup::REMOVE_SERVICE, pub_.clone())
            .unwrap()
    };
    remove(&setup);
    soon("it is stopped", async || is_done(&setup)).await;
    assert!(!phone.uses_pub().await && !there.has_a_depot());
    assert_eq!(serves(&control).await, None);

    // Added again, it is another back end with the same store.
    let made: Made = setup.ask(setup::ADD_SERVICE, pub_.clone()).unwrap();
    assert!(made.done);
    let second = serves(&control).await.expect("it is behind the gateway");
    assert_ne!(first, second);
    soon("ana's phone uses it again", async || phone.uses_pub().await).await;
    let depot = Pub(phone.depot().await.unwrap());
    assert_eq!(depot.fetch_whole(&digest, 100).await.unwrap(), b"a story");

    // With that machine off, removing it waits, and so does adding it, though
    // setup stops as well.
    there.stop();
    let made = remove(&setup);
    assert!(!made.done);
    let waits = household(&setup).waiting;
    assert_eq!((waits[0].to, waits[0].number), (To::Stop, made.number));
    assert!(!phone.uses_pub().await);
    setup.stop();
    there.start();
    setup.start();
    soon("setup answers again", async || {
        setup.ask::<Household>(setup::HOUSEHOLD, json!({})).is_ok()
    })
    .await;
    soon("it is stopped as well", async || is_done(&setup)).await;
    assert!(!there.has_a_depot() && serves(&control).await.is_none());

    there.stop();
    let made: Made = setup.ask(setup::ADD_SERVICE, pub_).unwrap();
    assert!(!made.done && !service(&setup).runs);
    there.start();
    soon("it runs", async || is_done(&setup)).await;
    assert!(service(&setup).runs);
    soon("ana's phone uses it", async || phone.uses_pub().await).await;
}
