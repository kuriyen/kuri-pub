//! A home as its owner meets it: the program `kuri-pub-setup` beside Kuri
//! Link's own gateway, both run as programs, and phones that pair and call as
//! phones do. The household's log and the services are stand-ins behind the
//! gateway: the log keeps kuri-dot's rules, and a service answers every
//! method, so what a phone can use is what the gateway lets through.
//!
//! The gateway is no dependency: `KURI_LINK_GATEWAY` names it. It must be
//! 0.8.0 or later (`tests/gateway.rs`).
//!
//! ```text
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup -- --ignored
//! ```

mod dot;
mod programs;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{self, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{
    AppError, BoxFuture, CallError, Caller, Client, FaultCode, Node, PeerAddr, Relays, Service,
    Ticket, Value, from_value, to_value,
};
use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub_setup::contract::{self, Apps, Household, Issued, Made};
use kuri_pub_setup::gateway::{Command, Control, Socket};
use kuri_pub_setup::household::Role;
use kuri_pub_setup::log::{ReadArgs, WriteArgs, Written};
use serde::de::DeserializeOwned;
use serde_json::json;

use dot::Dot;
use programs::Program;

/// The builder's app for `app/kuri-pub`.
const BUILD: &str = "pub-build:app:kuri-pub";

/// The log, served as kuri-dot serves it: to setup alone.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Dot>>);

impl Service for Log {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if caller.service().is_none_or(|s| s.as_str() != "setup") {
                return Err(AppError::Failed("not_setup: only setup may".into()));
            }
            let mut dot = self.0.lock().unwrap();
            match method.as_str() {
                "household.read" => {
                    let ReadArgs { after } = from_value(args)?;
                    to_value(&dot.read(after))
                }
                "household.write" => {
                    let WriteArgs { after, change } = from_value(args)?;
                    let number = dot.write(after, &change);
                    let number = number.map_err(|f| AppError::Failed(f.to_string()))?;
                    to_value(&Written { number })
                }
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}

/// A service that knows whoever used it until it is asked to forget them.
#[derive(Clone, Default)]
struct Stand(Arc<Mutex<Knows>>);

#[derive(Default)]
struct Knows {
    persons: BTreeSet<String>,
    /// Whether it cannot forget anyone now.
    fails: bool,
}

impl Stand {
    fn knows(&self, person: &str) -> bool {
        self.0.lock().unwrap().persons.contains(person)
    }

    fn fails(&self, fails: bool) {
        self.0.lock().unwrap().fails = fails;
    }
}

impl Service for Stand {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            let mut knows = self.0.lock().unwrap();
            if method != FORGET {
                let person = caller.person();
                knows.persons.extend(person.map(|p| p.as_str().to_owned()));
                return Ok(Value::Null);
            }
            if caller.service().is_none_or(|s| s.as_str() != "setup") {
                return Err(AppError::Failed("not_setup: only setup may".into()));
            }
            if knows.fails {
                return Err(AppError::Failed("storage: the disk is full".into()));
            }
            let ForgetArgs { person, .. } = from_value(args)?;
            knows.persons.remove(&person);
            Ok(Value::Null)
        })
    }
}

/// A node that serves `app` behind the gateway.
async fn behind(gateway: &Socket, app: &str, service: impl Service) -> Node {
    let ticket: Ticket = gateway
        .ask(&Command::new("pair back-end"))
        .await
        .unwrap()
        .trim()
        .parse()
        .unwrap();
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

/// A person's device.
struct Phone {
    node: Node,
    gateway: Option<PeerAddr>,
}

impl Phone {
    async fn new() -> Phone {
        let node = Node::builder().relays(Relays::None).bind().await.unwrap();
        let gateway = None;
        Phone { node, gateway }
    }

    fn key(&self) -> String {
        self.node.id().to_string()
    }

    async fn redeem(&mut self, issued: &Issued) {
        let ticket: Ticket = issued.ticket.parse().unwrap();
        self.gateway = Some(self.node.pair(&ticket).await.unwrap());
    }

    async fn app(&self, app: &str) -> Result<Client, String> {
        let gateway = self.gateway.clone().expect("it has paired");
        let client = self.node.connect(gateway, app).await;
        client.map_err(|e| e.to_string())
    }

    /// Every method the gateway lets through, of every app behind it.
    async fn can(&self) -> BTreeSet<String> {
        let mut can = BTreeSet::new();
        for (app, methods) in apps() {
            let client = self.app(app).await.unwrap();
            let methods: BTreeSet<&str> = methods.iter().map(|m| m.name).chain([FORGET]).collect();
            for method in methods {
                // With no arguments, a method of setup's own changes nothing,
                // unless it is a ticket to look that is asked for.
                match client.call(method, Value::Null).await {
                    Err(CallError::Fault(f)) if f.code == FaultCode::Denied => {}
                    Ok(_) => drop(can.insert(format!("{app}/{method}"))),
                    Err(CallError::Fault(f)) if f.code == FaultCode::App => {
                        can.insert(format!("{app}/{method}"));
                    }
                    Err(e) => panic!("{app}/{method}: {e}"),
                }
            }
        }
        can
    }

    /// Asks setup for `method`.
    async fn asks<R: DeserializeOwned>(
        &self,
        method: &str,
        args: serde_json::Value,
    ) -> Result<R, String> {
        let setup = self.app(contract::APP).await?;
        let answer = setup.call_typed(method, &args).await;
        answer.map_err(|e| e.to_string())
    }

    /// Asks setup for `method`, which it answers.
    async fn ask<R: DeserializeOwned>(&self, method: &str, args: serde_json::Value) -> R {
        let answer = self.asks(method, args).await;
        answer.unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    /// Asks setup for a change, and waits until it is done.
    async fn make(&self, method: &str, args: serde_json::Value) {
        let made: Made = self.ask(method, args).await;
        if !made.done {
            let done = async || self.household().await.done >= made.number;
            soon(method, done).await;
        }
    }

    /// The apps setup says it may use.
    async fn told(&self) -> BTreeSet<String> {
        let Apps { apps } = self.ask(contract::APPS, json!({})).await;
        apps.into_iter().collect()
    }

    async fn household(&self) -> Household {
        self.ask(contract::HOUSEHOLD, json!({})).await
    }

    /// Pairs `phone` with a ticket this owner asks setup for, and waits until
    /// the household holds it.
    async fn pair(&self, phone: &mut Phone, args: serde_json::Value) -> Issued {
        let issued: Issued = self.ask(contract::PAIR, args).await;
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

/// The apps behind the gateway of this home, and what each answers.
fn apps() -> BTreeMap<&'static str, &'static [Method]> {
    BTreeMap::from([
        (contract::APP, contract::METHODS),
        ("pub-drive", access::DRIVE),
        ("pub", access::PUB),
        (BUILD, access::BUILD),
        ("pub-preview", access::PREVIEW),
        ("pub-tinker", access::TINKER),
    ])
}

/// The methods of `kinds` of each of `apps`.
fn of(apps: &[&str], kinds: &[MethodKind]) -> BTreeSet<String> {
    let methods = apps.iter().flat_map(|app| {
        let methods = self::apps()[app].iter();
        methods
            .filter(|m| kinds.contains(&m.kind))
            .map(move |m| format!("{app}/{}", m.name))
    });
    methods.collect()
}

/// The apps of which a device that can use `can` can use anything, besides
/// what anyone may ask setup.
fn names(can: &BTreeSet<String>) -> BTreeSet<String> {
    let asks = of(&[contract::APP], &[MethodKind::Read, MethodKind::Member]);
    let methods = can.difference(&asks);
    let apps = methods.map(|method| method.split_once('/').unwrap().0.to_owned());
    apps.collect()
}

/// Waits until `what` holds.
async fn soon(what: &str, holds: impl AsyncFn() -> bool) {
    for _ in 0..200 {
        if holds().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    panic!("not in 30 seconds: {what}");
}

/// Waits until every app, the log among them, is behind the gateway.
async fn all_behind(gateway: &Socket) {
    soon("everything is behind the gateway", async || {
        let status = gateway.ask(&Command::new("status")).await.unwrap();
        let mut apps = apps().into_keys().chain(["dot"]);
        apps.all(|app| status.contains(&format!("  {app} served by ")))
    })
    .await;
}

/// The program `kuri-pub-setup`, and its configuration.
struct Setup {
    config: PathBuf,
    said: PathBuf,
    program: Option<Program>,
}

impl Setup {
    fn start(&mut self) {
        let said = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&self.said)
            .unwrap();
        let mut command = process::Command::new(env!("CARGO_BIN_EXE_kuri-pub-setup"));
        command.arg(&self.config).stdin(Stdio::null()).stderr(said);
        self.program = Some(Program::start(&mut command));
    }

    /// Asks it from the machine it runs on.
    fn ask<R: DeserializeOwned>(&self, method: &str, args: serde_json::Value) -> Result<R, String> {
        let answer = process::Command::new(env!("CARGO_BIN_EXE_kuri-pub-setup"))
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

fn write_config(dir: &Path, gateway: &Path) -> PathBuf {
    let config = dir.join("setup.toml");
    let text = format!(
        "state = \"setup\"\ngateway = {:?}\napps = [\"app/kuri-pub\"]\n\
         [pages]\nsetup = [\"https://setup.example\"]\npage = [\"https://pub.example\"]\n\
         preview = [\"https://preview.example\"]\n",
        gateway.to_str().unwrap()
    );
    std::fs::write(&config, text).unwrap();
    config
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY"]
async fn a_phone_can_use_exactly_what_it_should() {
    let whole = tokio::time::timeout(Duration::from_secs(300), a_household());
    whole.await.expect("within five minutes");
}

async fn a_household() {
    use MethodKind::{Agent, Member, Owner, Read};

    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let mut gateway = Some(programs::gateway(&dir));
    let control = Socket::of(&dir);
    let (log, drive) = (Log::default(), Stand::default());
    let _behind = [
        behind(&control, "dot", log.clone()).await,
        behind(&control, "pub-drive", drive.clone()).await,
        behind(&control, "pub", Stand::default()).await,
        behind(&control, BUILD, Stand::default()).await,
        behind(&control, "pub-preview", Stand::default()).await,
        behind(&control, "pub-tinker", Stand::default()).await,
    ];
    let mut setup = Setup {
        config: write_config(scratch.path(), &dir),
        said: scratch.path().join("said"),
        program: None,
    };
    let e = setup.ask::<Household>(contract::HOUSEHOLD, json!({}));
    assert!(e.unwrap_err().contains("no setup runs"));
    setup.start();
    soon("setup answers on its machine", async || {
        setup
            .ask::<Household>(contract::HOUSEHOLD, json!({}))
            .is_ok()
    })
    .await;
    all_behind(&control).await;

    // The first owner and their first phone, from the machine itself.
    let ana_is = json!({"person": "ana", "minor": false, "owner": true});
    let made: Made = setup.ask(contract::ADD_PERSON, ana_is).unwrap();
    assert_eq!(made.number, 1);
    let made: Made = setup
        .ask(contract::ADD_SERVICE, json!({"service": "drive"}))
        .unwrap();
    assert_eq!(made.number, 2);
    let e = setup.ask::<Made>(contract::ADD_SERVICE, json!({"service": "dive"}));
    assert!(e.unwrap_err().contains("not_found"));
    let issued: Issued = setup
        .ask(contract::PAIR, json!({"person": "ana", "role": "app"}))
        .unwrap();
    let mut ana = Phone::new().await;
    ana.redeem(&issued).await;
    let mut all = of(&["pub-drive"], &[Read, Member, Owner]);
    all.extend(of(&[contract::APP], &[Read, Member, Owner]));
    soon("ana's phone can use what an owner may", async || {
        ana.can().await == all
    })
    .await;
    assert_eq!(ana.told().await, names(&all));

    // Bo is added, and pairs a phone: it can ask what it may use, which is
    // nothing yet, and for a ticket to look.
    let asks = of(&[contract::APP], &[Read, Member]);
    ana.make(contract::ADD_PERSON, json!({"person": "bo"}))
        .await;
    let mut bo = Phone::new().await;
    let phone = json!({"person": "bo", "role": "app"});
    ana.pair(&mut bo, phone.clone()).await;
    assert_eq!(bo.can().await, asks);
    assert_eq!(bo.told().await, BTreeSet::new());

    // Given the drive, it can use the drive, and no more.
    let drive_is = json!({"person": "bo", "service": "drive"});
    ana.make(contract::GIVE, drive_is.clone()).await;
    let mut bos = of(&["pub-drive"], &[Read, Member]);
    bos.extend(asks.clone());
    assert_eq!(bo.can().await, bos);
    assert_eq!(bo.told().await, names(&bos));
    assert!(drive.knows("bo"));

    // Taken back while the drive cannot forget anyone, it is lost at once,
    // and shown as waiting.
    drive.fails(true);
    let made: Made = ana.ask(contract::TAKE_BACK, drive_is.clone()).await;
    assert!(!made.done);
    assert_eq!(bo.can().await, asks);
    assert_eq!(bo.told().await, BTreeSet::new());
    let household = ana.household().await;
    let waits = &household.waiting[0];
    assert_eq!((waits.number, waits.person.as_str()), (made.number, "bo"));
    assert!(waits.why.as_ref().unwrap().contains("the disk is full"));
    // Given back meanwhile, it is not had before the drive has forgotten bo.
    let made: Made = ana.ask(contract::GIVE, drive_is.clone()).await;
    assert!(!made.done);
    assert_eq!(bo.can().await, asks);
    assert!(drive.knows("bo"));
    drive.fails(false);
    soon("the drive forgets bo", async || {
        ana.household().await.done == made.number
    })
    .await;
    assert!(!drive.knows("bo"));
    assert_eq!(bo.can().await, bos);

    // The gateway starts again, and serves no one's phone until setup has
    // given it the household.
    drop(gateway.take());
    gateway = Some(programs::gateway(&dir));
    soon("the gateway has the household again", async || {
        let household = control.ask(&Command::new("household")).await;
        household.is_ok_and(|household| !household.contains("held"))
    })
    .await;
    all_behind(&control).await;
    assert_eq!(bo.can().await, bos);

    // Setup is killed, and says at once what it had said before.
    let before = ana.household().await;
    assert_eq!((before.done, &before.trouble), (before.number, &None));
    drop(setup.program.take());
    setup.start();
    soon("ana's phone reaches setup again", async || {
        let household = ana.asks::<Household>(contract::HOUSEHOLD, json!({}));
        let household = tokio::time::timeout(Duration::from_secs(5), household).await;
        household.is_ok_and(|now| now.is_ok_and(|now| now == before))
    })
    .await;

    // Bo's assistant can use what is kept for one, of what bo was given.
    ana.make(contract::ADD_SERVICE, json!({"service": "builder"}))
        .await;
    let helper = json!({"person": "bo", "role": "agent", "agent": "helper"});
    let mut agent = Phone::new().await;
    ana.pair(&mut agent, helper).await;
    assert_eq!(agent.can().await, BTreeSet::new());
    ana.make(
        contract::GIVE,
        json!({"person": "bo", "service": "builder"}),
    )
    .await;
    assert_eq!(agent.can().await, of(&[BUILD], &[Agent]));
    // The rest of "Ask for a change". The conversation is for owners, and
    // cannot be given to bo.
    for service in ["previewer", "tinker"] {
        ana.make(contract::ADD_SERVICE, json!({"service": service}))
            .await;
        let given = json!({"person": "bo", "service": service});
        let given = ana.asks::<Made>(contract::GIVE, given).await;
        assert_eq!(given.is_ok(), service == "previewer", "{given:?}");
    }
    soon("bo can look", async || {
        bo.told().await.contains("pub-preview")
    })
    .await;
    assert!(!bo.told().await.contains("pub-tinker"));
    assert!(ana.told().await.contains("pub-tinker"));

    // Pages: the setup page is an owner's alone, and the app's page has no
    // owner's method, its person an owner or not.
    let mut page = Phone::new().await;
    let issued = ana
        .pair(&mut page, json!({"person": "ana", "role": "page"}))
        .await;
    let link = issued.link.unwrap();
    assert!(link.starts_with("https://pub.example/#"));
    let run = ["pub-drive", BUILD, "pub-preview", "pub-tinker"];
    let mut pages = of(&run, &[Read, Member]);
    pages.extend(of(&[contract::APP], &[Read]));
    assert_eq!(page.can().await, pages);
    assert_eq!(page.told().await, names(&pages));
    let mut page = Phone::new().await;
    ana.pair(&mut page, json!({"person": "ana", "role": "setup"}))
        .await;
    let mut steps = of(&run, &[Read, Owner]);
    steps.extend(of(&[contract::APP], &[Read, Member, Owner]));
    assert_eq!(page.can().await, steps);

    // Bo asks from their phone to look at what was made for them, twice, and
    // opens both in one browser. It is one device, and only reads.
    let mut preview = Phone::new().await;
    let mut reads = of(&run, &[Read]);
    reads.extend(of(&[contract::APP], &[Read]));
    for _ in 0..2 {
        let issued: Issued = bo.ask(contract::LOOK_TICKET, json!({})).await;
        let link = issued.link.as_deref().unwrap();
        assert!(link.starts_with("https://preview.example/#"));
        preview.redeem(&issued).await;
        soon("the household holds bo's preview", async || {
            let household = ana.household().await;
            let bo = household.persons.iter().find(|p| p.person == "bo").unwrap();
            let previews = bo.devices.iter().filter(|d| d.role == Role::Preview);
            let keys: Vec<&str> = previews.map(|d| d.device.as_str()).collect();
            let settled = bo.tickets.is_empty() && household.done == household.number;
            settled && keys == [preview.key()]
        })
        .await;
        assert_eq!(preview.can().await, reads);
    }

    // Bo's phone reaches no owner's method of setup's. Were it let to one by
    // hand, setup would refuse it.
    let scope = Command::new("scope").word(&bo.key()).unwrap();
    let scope = scope.option("--app", contract::APP).unwrap();
    control.ask(&scope).await.unwrap();
    let asked = bo.asks::<Household>(contract::HOUSEHOLD, json!({}));
    let refused = asked.await.unwrap_err();
    assert!(refused.contains("not_owner: "), "{refused}");

    // Removed, bo's phone and assistant can use nothing, and are paired with
    // nothing.
    ana.make(contract::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    let status = control.ask(&Command::new("status")).await.unwrap();
    let theirs = [&bo, &agent, &preview];
    assert!(theirs.iter().all(|device| !status.contains(&device.key())));
    assert!(!drive.knows("bo"));
    assert!(bo.asks::<Apps>(contract::APPS, json!({})).await.is_err());
    for device in theirs {
        if let Ok(drive) = device.app("pub-drive").await {
            assert!(drive.call("places", Value::Null).await.is_err());
        }
    }
    let household = ana.household().await;
    assert_eq!(household.persons.len(), 1);
    assert_eq!(household.done, log.0.lock().unwrap().newest());
    drop(gateway);
}
