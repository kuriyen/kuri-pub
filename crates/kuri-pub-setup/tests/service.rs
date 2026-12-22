//! Setup's own methods, as an owner's device calls them, with stand-ins for
//! the log and the gateway: who is answered, with what, and what is said when
//! something does not answer.

mod dot;
mod model;

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kuri_link::{AppError, Caller, NodeKey, Origin, Service, Ticket, Value, from_value, to_value};
use kuri_pub::Fault;
use kuri_pub_setup::catalog::Catalog;
use kuri_pub_setup::contract::{self, Household, Issued, Made, Pages};
use kuri_pub_setup::forgets::Forget;
use kuri_pub_setup::gateway::{Control, ControlError};
use kuri_pub_setup::household::Change;
use kuri_pub_setup::log::{Log, LogError, Page};
use kuri_pub_setup::runner::{Forgetful, Runner};
use kuri_pub_setup::service::Setup;
use kuri_pub_setup::state::{Directory, Store};
use kuri_pub_setup::{local, service::Reply};
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::time::Instant;

use dot::Dot;
use model::Gateway;

/// How the log answers a write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Writes {
    #[default]
    Well,
    /// Not at all, and nothing is written.
    Unanswered,
    /// It is written, and the answer is lost, once.
    Unheard,
    /// Its disk is full.
    Full,
}

/// Everything outside setup.
#[derive(Clone, Default)]
struct World(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    dot: Dot,
    writes: Writes,
    /// How many reads of the log are not answered from now on.
    unread: u32,
    gateway: Gateway,
    /// What the gateway was asked.
    asked: Vec<String>,
    /// Whether services answer that they forgot someone.
    deaf: bool,
}

impl World {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap()
    }
}

impl Log for World {
    async fn read(&self, after: u64) -> Result<Page, LogError> {
        let mut world = self.lock();
        if world.unread > 0 {
            world.unread -= 1;
            return Err(LogError::Unanswered("nothing".into()));
        }
        Ok(world.dot.read(after))
    }

    async fn write(&self, after: u64, change: &Change) -> Result<u64, LogError> {
        let mut world = self.lock();
        let unanswered = || LogError::Unanswered("nothing".into());
        match world.writes {
            Writes::Well => world.dot.write(after, change).map_err(LogError::Refused),
            Writes::Unanswered => Err(unanswered()),
            Writes::Unheard => {
                world.writes = Writes::Well;
                let _ = world.dot.write(after, change);
                Err(unanswered())
            }
            Writes::Full => Err(LogError::Refused(Fault::parse("storage: it is full"))),
        }
    }
}

impl Control for World {
    async fn ask(&self, line: &str) -> Result<String, ControlError> {
        let mut world = self.lock();
        world.asked.push(line.to_owned());
        world.gateway.answer(line).map_err(ControlError::Refused)
    }
}

impl Forgetful for World {
    async fn forget(&self, _: &Forget) -> Result<(), String> {
        match self.lock().deaf {
            true => Err("it does not hear".into()),
            false => Ok(()),
        }
    }
}

/// Setup at work, and the world it works in.
struct Home {
    world: World,
    setup: Setup,
    dir: tempfile::TempDir,
}

/// Whose request it is, as the gateway claims it.
fn claims(claims: serde_json::Value) -> Caller {
    Caller {
        origin: Origin::InProcess,
        claims: to_value(&claims).unwrap(),
    }
}

/// An owner's device with the role `role`.
fn owners(person: &str, role: &str) -> Caller {
    let household = true;
    claims(
        json!({"person": person, "household": household, "minor": false, "owner": true, "role": role}),
    )
}

impl Home {
    /// A home with an owner, ana.
    async fn new() -> Home {
        let world = World::default();
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::new(["pub-build:app:kuri-pub".to_owned()]);
        let store = Store::new(Directory::at(dir.path()));
        let (runner, handle) = Runner::new(
            world.clone(),
            world.clone(),
            world.clone(),
            catalog.clone(),
            store,
        )
        .unwrap();
        tokio::spawn(runner.run());
        let pages = Pages {
            setup: vec!["https://setup.example".into()],
            page: vec![
                "https://pub.example".into(),
                "https://pub.home.example".into(),
            ],
            preview: Vec::new(),
        };
        let setup = Setup::new(handle, catalog, pages);
        let home = Home { world, setup, dir };
        let ana = json!({"person": "ana", "minor": false, "owner": true});
        let made = home
            .setup
            .answer(None, contract::ADD_PERSON, ana)
            .await
            .unwrap();
        let done = Made {
            number: 1,
            done: true,
        };
        assert_eq!(made, Reply::Made(done));
        home
    }

    /// `method`, called by `caller`; a refusal is `<code>: <detail>`.
    async fn call<R: DeserializeOwned>(
        &self,
        caller: Caller,
        method: &str,
        args: serde_json::Value,
    ) -> Result<R, String> {
        let setup = Arc::new(self.setup.clone());
        let answer = setup.call(caller, method.into(), to_value(&args).unwrap());
        match answer.await {
            Ok(answer) => Ok(from_value(answer).unwrap()),
            Err(AppError::Failed(why)) => Err(why),
            Err(e) => panic!("{method}: {e:?}"),
        }
    }

    /// `method`, called from ana's phone.
    async fn ana<R: DeserializeOwned>(
        &self,
        method: &str,
        args: serde_json::Value,
    ) -> Result<R, String> {
        self.call(owners("ana", "app"), method, args).await
    }

    /// A change ana makes, which is then done.
    async fn make(&self, method: &str, args: serde_json::Value) {
        let made: Made = self.ana(method, args).await.unwrap();
        assert!(made.done, "{method}");
    }

    /// The code ana is refused with.
    async fn refused(&self, method: &str, args: serde_json::Value) -> String {
        let refused = self.ana::<Value>(method, args).await.unwrap_err();
        let (code, _) = refused.split_once(": ").expect("a code and a detail");
        code.to_owned()
    }

    /// What `device` is told of the apps it may use, asking with the claims
    /// of `person`'s device with the role `role`.
    async fn told(
        &self,
        device: &str,
        person: &str,
        role: &str,
    ) -> Result<serde_json::Value, String> {
        let says = json!({"person": person, "household": true, "role": role});
        let mut caller = claims(says);
        caller.origin = Origin::Peer(device.parse().unwrap());
        self.call(caller, contract::APPS, json!({})).await
    }

    async fn household(&self) -> Household {
        self.ana(contract::HOUSEHOLD, json!({})).await.unwrap()
    }

    fn newest(&self) -> u64 {
        self.world.lock().dot.newest()
    }

    /// What the gateway was told that begins with `start`.
    fn asked(&self, start: &str) -> Vec<String> {
        let world = self.world.lock();
        let lines = world.asked.iter().filter(|line| line.starts_with(start));
        lines.cloned().collect()
    }

    /// The device with this key redeems `ticket`.
    fn redeem(&self, ticket: &str, seed: u8) -> String {
        let name = ticket.parse::<Ticket>().unwrap().id();
        let key = NodeKey::from_bytes(&[seed; 32]).public().to_string();
        let mut world = self.world.lock();
        assert!(world.gateway.redeem(&name, &key, Instant::now()));
        key
    }
}

#[tokio::test(start_paused = true)]
async fn only_an_owner_at_their_app_or_setup_page_is_answered() {
    let home = Home::new().await;
    let refused = [
        ("no claims", json!(null)),
        (
            "someone who is no owner",
            json!({"person": "bo", "household": true, "minor": false, "owner": false, "role": "app"}),
        ),
        (
            "an owner the household does not hold",
            json!({"person": "ana", "household": false, "owner": true, "role": "app"}),
        ),
        (
            "an owner's page",
            json!({"person": "ana", "household": true, "owner": true, "role": "page"}),
        ),
        (
            "an owner's preview",
            json!({"person": "ana", "household": true, "owner": true, "role": "preview"}),
        ),
        (
            "an owner's assistant",
            json!({"agent": "helper", "for": "ana", "household": true, "owner": true, "role": "agent"}),
        ),
        (
            "a device with no role",
            json!({"person": "ana", "household": true, "owner": true}),
        ),
        (
            "a service",
            json!({"service": "tools", "household": true, "owner": true, "role": "service"}),
        ),
    ];
    for (who, says) in refused {
        for method in contract::METHODS {
            let args = json!({"person": "ana", "service": "drive", "role": "app"});
            let answer = home.call::<Value>(claims(says.clone()), method.name, args);
            let refused = answer.await.unwrap_err();
            let code = match method.name {
                contract::APPS => "no_person: ",
                _ => "not_owner: ",
            };
            assert!(refused.starts_with(code), "{who}: {refused}");
        }
    }
    assert_eq!(home.newest(), 1);
    for role in ["app", "setup"] {
        let args = json!({});
        let answer = home.call::<Household>(owners("ana", role), contract::HOUSEHOLD, args);
        assert_eq!(answer.await.unwrap().persons.len(), 1);
    }
    let setup = Arc::new(home.setup.clone());
    let answer = setup.call(owners("ana", "app"), "delete".into(), Value::Null);
    assert!(matches!(answer.await, Err(AppError::NoSuchMethod(_))));
}

/// Any device is told its own apps, and nothing of what anyone else has.
#[tokio::test(start_paused = true)]
async fn a_device_is_told_which_apps_it_may_use() {
    let home = Home::new().await;
    for (person, service) in [("bo", "drive"), ("cy", "library")] {
        home.make(contract::ADD_SERVICE, json!({"service": service}))
            .await;
        home.make(contract::ADD_PERSON, json!({"person": person}))
            .await;
        let given = json!({"person": person, "service": service});
        home.make(contract::GIVE, given).await;
    }
    let mut devices = Vec::new();
    for (seed, (person, role, apps)) in (1..).zip([
        ("ana", "app", "pub-drive pub-library pub-setup"),
        ("ana", "setup", "pub-drive pub-library pub-setup"),
        ("ana", "page", "pub-drive pub-library"),
        ("bo", "app", "pub-drive"),
        ("bo", "page", "pub-drive"),
        ("cy", "app", "pub-library"),
    ]) {
        let args = json!({"person": person, "role": role});
        let issued: Issued = home.ana(contract::PAIR, args).await.unwrap();
        let device = home.redeem(&issued.ticket, seed);
        // Asked at once, before setup has heard that it was redeemed.
        let told = home.told(&device, person, role).await.unwrap();
        let apps: Vec<&str> = apps.split(' ').collect();
        assert_eq!(told, json!({"apps": apps}), "{person}'s {role}");
        devices.push(device);
    }
    let bo = devices[3].as_str();
    let stranger = NodeKey::from_bytes(&[9; 32]).public().to_string();

    // It is told as whom the household has it as, or not at all.
    let refused = [
        (bo, "cy", "app"),
        (bo, "ana", "app"),
        (bo, "bo", "page"),
        (bo, "bo", "service"),
        (stranger.as_str(), "bo", "app"),
    ];
    for (device, person, role) in refused {
        let why = home.told(device, person, role).await.unwrap_err();
        assert!(why.starts_with("no_person: "), "{person} {role}: {why}");
    }
    // Nor is whoever runs this machine, who is no device.
    let answer = home.setup.answer(None, contract::APPS, json!({})).await;
    assert_eq!(answer.unwrap_err().code.as_str(), "no_person");

    home.make(
        contract::TAKE_BACK,
        json!({"person": "bo", "service": "drive"}),
    )
    .await;
    let none = json!({"apps": []});
    assert_eq!(home.told(bo, "bo", "app").await, Ok(none));
    // It may still ask, and no more.
    let may_use = home.world.lock().gateway.may_use(bo).clone();
    assert_eq!(may_use, ["pub-setup/apps".to_owned()].into());

    home.make(contract::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    assert!(home.told(bo, "bo", "app").await.is_err());
    assert!(!home.world.lock().gateway.devices().contains_key(bo));
    let cys = json!({"apps": ["pub-library"]});
    assert_eq!(home.told(&devices[5], "cy", "app").await, Ok(cys));
}

/// What the gateway holds as something else than the household does has
/// nothing, whoever's it is.
#[tokio::test(start_paused = true)]
async fn a_device_paired_again_by_hand_is_told_nothing() {
    let home = Home::new().await;
    let args = json!({"person": "ana", "role": "app"});
    let issued: Issued = home.ana(contract::PAIR, args).await.unwrap();
    let device = home.redeem(&issued.ticket, 1);
    let ana = home.told(&device, "ana", "app").await.unwrap();
    assert_eq!(ana, json!({"apps": ["pub-setup"]}));
    let unpair = format!("unpair {device}");
    home.world.lock().gateway.answer(&unpair).unwrap();
    // The next change finds out.
    home.make(contract::ADD_PERSON, json!({"person": "bo"}))
        .await;
    assert!(home.told(&device, "ana", "app").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn an_owner_is_shown_the_household() {
    let home = Home::new().await;
    home.make(contract::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    // Under age and no owner, unless said otherwise.
    home.make(contract::ADD_PERSON, json!({"person": "bo"}))
        .await;
    home.make(contract::GIVE, json!({"person": "bo", "service": "drive"}))
        .await;
    let phone = json!({"person": "bo", "role": "app"});
    let issued: Issued = home.ana(contract::PAIR, phone).await.unwrap();
    assert!(issued.done && issued.link.is_none());
    let bo = &home.household().await.persons[1];
    assert_eq!(
        (bo.person.as_str(), bo.minor, bo.owner),
        ("bo", true, false)
    );
    assert_eq!(bo.services, ["drive"]);
    assert_eq!(bo.tickets[0].ticket, issued.name);
    assert_eq!(bo.tickets[0].expires, issued.expires);
    let key = home.redeem(&issued.ticket, 2);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let household = home.household().await;
    let bo = &household.persons[1];
    assert!(bo.tickets.is_empty());
    assert_eq!((&bo.devices[0].device, bo.devices[0].paired), (&key, true));
    assert_eq!((household.number, household.done), (6, 6));
    let runs = household.services.iter().filter(|s| s.runs);
    assert_eq!(
        runs.map(|s| s.service.as_str()).collect::<Vec<_>>(),
        ["drive"]
    );
    assert_eq!(household.services.len(), 5);
    assert_eq!(household.trouble, None);

    // Its key may be said in capitals, as the gateway takes it.
    let device = key.to_uppercase();
    home.make(contract::UNPAIR, json!({"device": device})).await;
    assert!(home.household().await.persons[1].devices.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_change_that_waits_says_for_what() {
    let home = Home::new().await;
    home.make(contract::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    home.make(contract::ADD_PERSON, json!({"person": "bo"}))
        .await;
    let drive = json!({"person": "bo", "service": "drive"});
    home.make(contract::GIVE, drive.clone()).await;
    home.world.lock().deaf = true;
    let made: Made = home.ana(contract::TAKE_BACK, drive).await.unwrap();
    assert!(!made.done);
    let household = home.household().await;
    assert_eq!(household.done, made.number - 1);
    let [waits] = household.waiting.as_slice() else {
        panic!("{household:?}");
    };
    let what = (waits.service.as_str(), waits.person.as_str(), waits.number);
    assert_eq!(what, ("drive", "bo", made.number));
    assert_eq!(waits.why.as_deref(), Some("it does not hear"));
    home.world.lock().deaf = false;
    tokio::time::sleep(Duration::from_secs(90)).await;
    let household = home.household().await;
    assert!(household.waiting.is_empty() && household.done == made.number);
}

/// The claims are of the moment a request was made. What the household says
/// when its turn comes counts.
#[tokio::test(start_paused = true)]
async fn who_is_no_owner_any_more_changes_nothing() {
    let home = Home::new().await;
    let bo = json!({"person": "bo", "minor": false, "owner": true});
    home.make(contract::ADD_PERSON, bo).await;
    let owner = json!({"person": "bo", "owner": false});
    home.make(contract::SET_OWNER, owner).await;
    let before = home.newest();
    for (method, args) in [
        (contract::ADD_PERSON, json!({"person": "cy"})),
        (contract::SET_OWNER, json!({"person": "bo", "owner": true})),
        (contract::PAIR, json!({"person": "bo", "role": "app"})),
    ] {
        let answer = home.call::<Value>(owners("bo", "setup"), method, args);
        assert!(answer.await.unwrap_err().starts_with("not_owner: "));
    }
    assert_eq!(home.newest(), before);
    assert!(home.asked("pair ").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_setup_page_is_for_an_owner_alone() {
    let home = Home::new().await;
    home.make(
        contract::ADD_PERSON,
        json!({"person": "bo", "minor": false}),
    )
    .await;
    let page = json!({"person": "bo", "role": "setup"});
    assert_eq!(
        home.refused(contract::PAIR, page.clone()).await,
        "not_owner"
    );
    // As an owner bo may have one. A ticket not redeemed goes first when bo
    // stops being one.
    home.make(contract::SET_OWNER, json!({"person": "bo", "owner": true}))
        .await;
    let issued: Issued = home.ana(contract::PAIR, page).await.unwrap();
    home.make(contract::SET_OWNER, json!({"person": "bo", "owner": false}))
        .await;
    let ticket = issued.name;
    let withdrawn = Change::WithdrawTicket {
        ticket: ticket.clone(),
    };
    let world = home.world.lock();
    let newest = world.dot.newest();
    assert_eq!(world.dot.change(newest - 1), Some(&withdrawn));
    assert!(world.asked.contains(&format!("withdraw {ticket}")));
}

/// The last owner stays one, and keeps the ticket they are about to use.
#[tokio::test(start_paused = true)]
async fn the_last_owner_keeps_their_ticket() {
    let home = Home::new().await;
    let page = json!({"person": "ana", "role": "setup"});
    let issued: Issued = home.ana(contract::PAIR, page).await.unwrap();
    let owner = json!({"person": "ana", "owner": false});
    assert_eq!(home.refused(contract::SET_OWNER, owner).await, "last_owner");
    let ana = &home.household().await.persons[0];
    assert_eq!(ana.tickets[0].ticket, issued.name);
}

#[tokio::test(start_paused = true)]
async fn a_link_opens_the_page_its_ticket_is_for() {
    let home = Home::new().await;
    for (role, origin, opens) in [
        ("setup", None, "https://setup.example"),
        ("page", None, "https://pub.example"),
        (
            "page",
            Some("https://pub.home.example"),
            "https://pub.home.example",
        ),
    ] {
        let mut args = json!({"person": "ana", "role": role});
        if let Some(origin) = origin {
            args["origin"] = json!(origin);
        }
        // The model of the gateway knows one origin, so its answer is no
        // ticket for the others; what it was asked is what counts.
        let _ = home.ana::<Issued>(contract::PAIR, args).await;
        let asked = home.asked("pair ").pop().unwrap();
        assert!(asked.contains(&format!("--origin {opens} ")), "{asked}");
    }
    let page = json!({"person": "ana", "role": "setup"});
    let issued: Issued = home.ana(contract::PAIR, page).await.unwrap();
    let link = format!("https://setup.example/#{}", issued.ticket);
    assert_eq!(issued.link.unwrap(), link);
    let asked = home.asked("pair ");
    for args in [
        // Another page's, no page's, and none at all.
        json!({"person": "ana", "role": "setup", "origin": "https://pub.example"}),
        json!({"person": "ana", "role": "page", "origin": "https://evil.example"}),
        json!({"person": "ana", "role": "app", "origin": "https://pub.example"}),
        json!({"person": "ana", "role": "preview"}),
    ] {
        assert_eq!(home.refused(contract::PAIR, args).await, "bad_name");
    }
    assert_eq!(home.asked("pair "), asked);
}

#[tokio::test(start_paused = true)]
async fn what_is_no_name_is_refused_before_the_gateway_is_asked() {
    let home = Home::new().await;
    for args in [
        json!({"person": "ana", "role": "agent"}),
        json!({"person": "ana", "role": "agent", "agent": "helper --all-apps"}),
        json!({"person": "ana", "role": "agent", "agent": ""}),
        json!({"person": "ana", "role": "app", "agent": "helper"}),
        json!({"person": "ana", "role": "service"}),
        json!({"role": "app"}),
    ] {
        assert_eq!(home.refused(contract::PAIR, args).await, "bad_name");
    }
    let nobody = json!({"person": "bo", "role": "app"});
    assert_eq!(home.refused(contract::PAIR, nobody).await, "not_found");
    let other = json!({"service": "dive"});
    assert_eq!(
        home.refused(contract::ADD_SERVICE, other).await,
        "not_found"
    );
    let key = json!({"device": "not a key"});
    assert_eq!(home.refused(contract::UNPAIR, key).await, "bad_name");
    assert!(home.asked("pair ").is_empty());
}

/// A phone that has just redeemed a ticket and is unpaired before setup
/// heard of it does not come back.
#[tokio::test(start_paused = true)]
async fn an_unpaired_device_stays_unpaired() {
    let home = Home::new().await;
    home.make(contract::ADD_PERSON, json!({"person": "bo"}))
        .await;
    let phone = |person: &str| json!({"person": person, "role": "app"});
    let issued: Issued = home.ana(contract::PAIR, phone("bo")).await.unwrap();
    let device = home.redeem(&issued.ticket, 2);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let issued: Issued = home.ana(contract::PAIR, phone("ana")).await.unwrap();
    home.redeem(&issued.ticket, 2);
    home.make(contract::UNPAIR, json!({"device": device})).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let household = home.household().await;
    assert!(household.persons.iter().all(|p| p.devices.is_empty()));
    assert!(home.world.lock().gateway.devices().is_empty());
}

#[tokio::test(start_paused = true)]
async fn what_the_log_did_not_answer_is_not_said_to_be_so() {
    let home = Home::new().await;
    let bo = json!({"person": "bo"});
    // Written, though the answer was lost.
    home.world.lock().writes = Writes::Unheard;
    home.make(contract::ADD_PERSON, bo.clone()).await;
    // Nor were those that would have shown it at once.
    home.world.lock().writes = Writes::Unheard;
    home.world.lock().unread = 3;
    home.make(contract::ADD_PERSON, json!({"person": "dee"}))
        .await;
    // Its disk is full: nothing was changed, and that is said.
    home.world.lock().writes = Writes::Full;
    let cy = json!({"person": "cy"});
    assert_eq!(
        home.refused(contract::ADD_PERSON, cy.clone()).await,
        "storage"
    );
    // Not answered at all, it may arrive yet.
    home.world.lock().writes = Writes::Unanswered;
    let refused = home.refused(contract::ADD_PERSON, cy.clone()).await;
    assert_eq!(refused, "unanswered");
    // Nor is a ticket left that could still be redeemed.
    let phone = json!({"person": "bo", "role": "app"});
    assert_eq!(home.refused(contract::PAIR, phone).await, "unanswered");
    let last = home.asked("withdraw ").pop();
    let name = last.expect("withdrawn").replace("withdraw", "ticket");
    assert_eq!(home.world.lock().gateway.answer(&name).unwrap(), "gone\n");
    home.world.lock().writes = Writes::Well;
    home.make(contract::ADD_PERSON, cy).await;
    let household = home.household().await;
    let names: BTreeSet<&str> = household
        .persons
        .iter()
        .map(|p| p.person.as_str())
        .collect();
    assert_eq!(names, ["ana", "bo", "cy", "dee"].into());
}

/// Whoever runs the machine asks through a socket, as no person.
#[tokio::test]
async fn the_machine_asks_through_a_socket() {
    let home = Home::new().await;
    let state = home.dir.path();
    let none = local::ask(state, contract::HOUSEHOLD, json!({})).await;
    assert!(none.unwrap_err().contains("no setup runs"));
    // One left by a setup that was stopped short is in no one's way.
    drop(local::listen(state).unwrap());
    let listener = local::listen(state).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(state.join(local::CONTROL)).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    tokio::spawn(local::serve(listener, home.setup.clone()));
    let bo = json!({"person": "bo"});
    let made = local::ask(state, contract::ADD_PERSON, bo.clone()).await;
    assert_eq!(made.unwrap(), json!({"number": 2, "done": true}));
    let again = local::ask(state, contract::ADD_PERSON, bo).await;
    assert!(again.unwrap_err().starts_with("name_used: "));
    let household = local::ask(state, contract::HOUSEHOLD, json!({})).await;
    assert_eq!(household.unwrap()["persons"][1]["person"], "bo");
    let other = local::ask(state, "delete", json!({})).await;
    assert!(other.unwrap_err().contains("no method delete"));
    let mut stream = std::os::unix::net::UnixStream::connect(state.join(local::CONTROL)).unwrap();
    io::Write::write_all(&mut stream, b"not a request\n").unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let answer = tokio::task::spawn_blocking(move || io::read_to_string(stream));
    let answer = answer.await.unwrap().unwrap();
    assert!(answer.starts_with("{\"error\":\"bad_name: "), "{answer}");
}
