//! The programs a test runs, stopped when it ends, and what stands behind the
//! gateway in this process.

// Each test uses a part of it.
#![allow(dead_code)]

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use kuri_link::{Client, Node, PeerAddr, Relays, Service, Ticket};
use kuri_pub::setup::{self, Household, Issued, Made};
use kuri_pub_setup::gateway::{self, Socket};
use serde::de::DeserializeOwned;
use serde_json::json;

/// A running program, killed when it is dropped.
pub struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Program {
    /// Starts `command`.
    pub fn start(command: &mut Command) -> Program {
        Program(command.spawn().expect("the program starts"))
    }
}

/// Kuri Link's gateway with its state in `dir`, once it serves. The program
/// is no dependency: `KURI_LINK_GATEWAY` names it.
pub fn gateway(dir: &Path) -> Program {
    let program = std::env::var_os("KURI_LINK_GATEWAY").expect("KURI_LINK_GATEWAY is set");
    let mut command = Command::new(program);
    command.arg("--dir").arg(dir);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut gateway = Program::start(&mut command);
    let mut line = String::new();
    BufReader::new(gateway.0.stdout.take().unwrap())
        .read_line(&mut line)
        .expect("the gateway says it serves");
    gateway
}

/// The home's own kuri-dot with its state in `dir`, which it is behind the
/// gateway from. The program is no dependency: the variable `named` names it.
pub async fn kuri_dot(named: &str, gateway: &Socket, dir: &Path) -> Program {
    let program = std::env::var_os(named).unwrap_or_else(|| panic!("{named} is set"));
    std::fs::create_dir_all(dir).unwrap();
    if !dir.join("gateway").exists() {
        let ticket = gateway::issue_back_end(gateway).await.unwrap();
        std::fs::write(dir.join("gateway.ticket"), ticket.to_string()).unwrap();
    }
    let mut command = Command::new(program);
    command.arg(dir).stdout(Stdio::null()).stderr(Stdio::null());
    Program::start(&mut command)
}

/// A node that serves `app` behind the gateway.
pub async fn behind(gateway: &Socket, app: &str, service: impl Service) -> Node {
    let ticket: Ticket = gateway::issue_back_end(gateway).await.unwrap();
    let node = Node::builder()
        .relays(Relays::None)
        .serve(app, service)
        .behind_gateway(ticket.addr.clone())
        .bind()
        .await
        .unwrap();
    node.pair_gateway(&ticket).await.unwrap();
    node
}

/// Waits until `what` holds.
pub async fn soon(what: &str, holds: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if holds().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    panic!("not in 30 seconds: {what}");
}

/// A person's device.
pub struct Phone {
    node: Node,
    gateway: Option<PeerAddr>,
}

impl Phone {
    pub async fn new() -> Phone {
        let node = Node::builder().relays(Relays::None).bind().await.unwrap();
        let gateway = None;
        Phone { node, gateway }
    }

    pub fn key(&self) -> String {
        self.node.id().to_string()
    }

    pub async fn redeem(&mut self, issued: &Issued) {
        let ticket: Ticket = issued.ticket.parse().unwrap();
        self.spend(&ticket).await.unwrap();
    }

    /// Pairs with `ticket`, if it can be redeemed.
    pub async fn spend(&mut self, ticket: &Ticket) -> Result<(), String> {
        let gateway = self.node.pair(ticket).await.map_err(|e| e.to_string())?;
        self.gateway = Some(gateway);
        Ok(())
    }

    pub async fn app(&self, app: &str) -> Result<Client, String> {
        let gateway = self.gateway.clone().expect("it has paired");
        let client = self.node.connect(gateway, app).await;
        client.map_err(|e| e.to_string())
    }

    /// Asks setup for `method`.
    pub async fn asks<R: DeserializeOwned>(
        &self,
        method: &str,
        args: serde_json::Value,
    ) -> Result<R, String> {
        let setup = self.app(setup::APP).await?;
        let answer = setup.call_typed(method, &args).await;
        answer.map_err(|e| e.to_string())
    }

    /// Asks setup for `method`, which it answers.
    pub async fn ask<R: DeserializeOwned>(&self, method: &str, args: serde_json::Value) -> R {
        let answer = self.asks(method, args).await;
        answer.unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    /// Asks setup for a change, and waits until it is done.
    pub async fn make(&self, method: &str, args: serde_json::Value) {
        let made: Made = self.ask(method, args).await;
        if !made.done {
            let done = async || self.household().await.done >= made.number;
            soon(method, done).await;
        }
    }

    pub async fn household(&self) -> Household {
        self.ask(setup::HOUSEHOLD, json!({})).await
    }

    /// Pairs `phone` with a ticket this owner asks setup for, and waits until
    /// the household holds it.
    pub async fn pair(&self, phone: &mut Phone, args: serde_json::Value) -> Issued {
        let issued: Issued = self.ask(setup::PAIR, args).await;
        phone.redeem(&issued).await;
        let key = phone.key();
        soon("the device is in the household", async || {
            let household = self.household().await;
            let mut devices = household.persons.iter().flat_map(|p| &p.devices);
            household.done == household.number && devices.any(|d| d.device == key && d.paired)
        })
        .await;
        issued
    }
}

/// The program `kuri-pub-setup`, and its configuration.
pub struct Setup {
    config: PathBuf,
    said: PathBuf,
    program: Option<Program>,
}

impl Setup {
    /// One in `dir` whose gateway keeps its state in `gateway`, with `more`
    /// in its configuration. It does not run yet.
    pub fn of(dir: &Path, gateway: &Path, more: &str) -> Setup {
        let config = dir.join("setup.toml");
        let text = format!(
            "state = \"setup\"\ngateway = {:?}\napps = [\"app/kuri-pub\"]\n{more}\n\
             [pages]\nsetup = [\"https://setup.example\"]\npage = [\"https://pub.example\"]\n\
             preview = [\"https://preview.example\"]\n",
            gateway.to_str().unwrap()
        );
        std::fs::write(&config, text).unwrap();
        Setup {
            config,
            said: dir.join("said"),
            program: None,
        }
    }

    pub fn start(&mut self) {
        let said = append(&self.said);
        let mut command = Command::new(env!("CARGO_BIN_EXE_kuri-pub-setup"));
        command.arg(&self.config).stdin(Stdio::null()).stderr(said);
        self.program = Some(Program::start(&mut command));
    }

    pub fn stop(&mut self) {
        self.program = None;
    }

    /// Asks it from the machine it runs on.
    pub fn ask<R: DeserializeOwned>(
        &self,
        method: &str,
        args: serde_json::Value,
    ) -> Result<R, String> {
        let answer = Command::new(env!("CARGO_BIN_EXE_kuri-pub-setup"))
            .arg(&self.config)
            .args([method, &args.to_string()])
            .output()
            .unwrap();
        if answer.status.success() {
            Ok(serde_json::from_slice(&answer.stdout).unwrap())
        } else {
            Err(String::from_utf8(answer.stderr).unwrap())
        }
    }
}

/// What it said, if the test fails.
impl Drop for Setup {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let said = std::fs::read_to_string(&self.said).unwrap_or_default();
            eprintln!("kuri-pub-setup said:\n{said}");
        }
    }
}

/// The file at `path`, to write more into.
pub fn append(path: &Path) -> File {
    let mut options = File::options();
    options.create(true).append(true).open(path).unwrap()
}
