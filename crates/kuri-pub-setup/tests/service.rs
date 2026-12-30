//! Setup's own methods, as an owner's device calls them, with stand-ins for
//! the log and the gateway: who is answered, with what, and what is said when
//! something does not answer.

mod dot;
mod model;

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;
use std::{process, thread};

use kuri_link::{AppError, Caller, NodeKey, Origin, Service, Ticket, Value, from_value, to_value};
use kuri_pub::drive::PlaceMet;
use kuri_pub::files::Standing;
use kuri_pub::library::{AddLibraryArgs, Checked, LibraryFolders, Needed};
use kuri_pub::setup::{self, Household, Issued, Made, Pages, ServiceItem, To};
use kuri_pub::{Fault, access};
use kuri_pub_setup::catalog::Catalog;
use kuri_pub_setup::files::{Files, Missed};
use kuri_pub_setup::folders::Folders;
use kuri_pub_setup::forgets::Forget;
use kuri_pub_setup::gateway::{self, Command, Control, ControlError};
use kuri_pub_setup::household::{Change, Device, Role};
use kuri_pub_setup::log::{Log, LogError, Page, State};
use kuri_pub_setup::runner::{Forgetful, Runner};
use kuri_pub_setup::service::Setup;
use kuri_pub_setup::state::{Directory, Store};
use kuri_pub_setup::{local, service::Reply};
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::time::Instant;

use dot::Dot;
use model::{Gateway, Program, Shelves};

/// Ends the run if this is not gone within a minute. The clock of these tests
/// stands still while there is something to do, so in one where setup is busy
/// for ever no timeout would ever be due.
struct Limit {
    _held: mpsc::Sender<()>,
}

impl Default for Limit {
    fn default() -> Limit {
        let (held, over) = mpsc::channel();
        let test = thread::current().name().unwrap_or_default().to_owned();
        thread::spawn(move || {
            let over = over.recv_timeout(Duration::from_secs(60));
            if over == Err(mpsc::RecvTimeoutError::Timeout) {
                let _ = writeln!(io::stderr(), "test {test} ... FAILED, not over in a minute");
                process::exit(101);
            }
        });
        Limit { _held: held }
    }
}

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

type Otherwise = Box<dyn Fn(State) -> Result<State, LogError> + Send>;

/// Everything outside setup.
#[derive(Clone, Default)]
struct World(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    _limit: Limit,
    dot: Dot,
    /// What kuri-dot makes of the household it has, if it is not that.
    otherwise: Option<Otherwise>,
    writes: Writes,
    /// How many reads of the log are not answered from now on.
    unread: u32,
    /// After how many more no read of it is, if that is so.
    silent: Option<u32>,
    gateway: Gateway,
    /// Whether it does not answer.
    gone: bool,
    /// What the gateway was asked.
    asked: Vec<String>,
    /// Whether services answer that they forgot someone.
    deaf: bool,
    /// The one person services cannot forget, if there is one.
    stuck: Option<String>,
    /// The one app that does not answer, if there is one.
    silent_app: Option<&'static str>,
    /// Which app was asked to forget whom.
    forget: Vec<String>,
    /// The services that run where the files are, and the program there.
    there: &'static [&'static str],
    program: Program,
    /// Whether that machine is off.
    off: bool,
    /// Whether the next service it starts is lost again, and the answer with
    /// it.
    loses: bool,
    /// The library and the drive, and whether either is off.
    shelves: Shelves,
    library_off: bool,
    drive_off: bool,
    /// Whether the drive answers late that it was told.
    slow: bool,
    /// Whether the library's answers about a new library are lost.
    mute: bool,
    /// Whether it is off as soon as it has answered about one.
    leaves: bool,
    /// Whether that service has no method yet by which it makes a library, nor
    /// one to be checked by.
    older: bool,
    /// How long it takes to say how it stands.
    thinks: Duration,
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
        match &mut world.silent {
            Some(0) => return Err(LogError::Unanswered("nothing".into())),
            Some(more) => *more -= 1,
            None => {}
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

    async fn state(&self) -> Result<State, LogError> {
        let world = self.lock();
        match &world.otherwise {
            Some(otherwise) => otherwise(world.dot.state()),
            None => Ok(world.dot.state()),
        }
    }
}

impl Control for World {
    async fn ask(&self, command: &Command) -> Result<String, ControlError> {
        let line = command.as_str();
        let mut world = self.lock();
        if world.gone {
            let gone = io::Error::from(io::ErrorKind::ConnectionRefused);
            return Err(ControlError::Unreachable(gone));
        }
        world.asked.push(line.to_owned());
        world.gateway.answer(line).map_err(ControlError::Refused)
    }
}

impl Forgetful for World {
    async fn forget(&self, app: &str, forget: &Forget) -> Result<(), String> {
        let mut world = self.lock();
        world.forget.push(format!("{app} {}", forget.person));
        let silent = world.silent_app == Some(app);
        match world.deaf || silent || world.stuck.as_ref() == Some(&forget.person) {
            true => Err("it does not hear".into()),
            false => Ok(()),
        }
    }
}

/// What that program was asked is among what the gateway was, since their
/// order matters.
impl Files for World {
    async fn services(&self) -> Result<Vec<Standing>, Missed> {
        Ok(self.there()?.program.services())
    }

    async fn start(&self, service: &str, ticket: &Ticket) -> Result<Standing, Missed> {
        let mut world = self.there()?;
        world.asked.push(format!("start {service}"));
        let Inner {
            program, gateway, ..
        } = &mut *world;
        let started = program.start(gateway, service, &ticket.id());
        if std::mem::take(&mut world.loses) {
            let _ = world.program.stop(service);
            return Err(Missed::Unanswered("it was lost".into()));
        }
        started.map_err(Missed::Refused)
    }

    async fn stop(&self, service: &str) -> Result<Standing, Missed> {
        let mut world = self.there()?;
        world.asked.push(format!("stop {service}"));
        world.program.stop(service).map_err(Missed::Refused)
    }
}

impl Inner {
    /// Whether the drive does not run.
    fn no_drive(&self) -> bool {
        let runs = self.program.services().into_iter();
        let mut drive = runs.filter(|stands| stands.service == "drive");
        self.drive_off || self.there.contains(&"drive") && drive.any(|stands| !stands.up)
    }
}

/// What these two were asked is there as well, for the same reason.
impl Folders for World {
    async fn check(&self) -> Result<Checked, Missed> {
        let (answer, slow) = {
            let mut world = self.on(|world| world.library_off)?;
            world.asked.push("check".into());
            if world.older {
                return Err(Missed::Refused(Fault::parse("no_such_method: check")));
            }
            (world.shelves.check(), world.thinks)
        };
        tokio::time::sleep(slow).await;
        Ok(answer)
    }

    async fn libraries(&self) -> Result<Vec<LibraryFolders>, Missed> {
        let world = self.on(|world| world.library_off)?;
        world.shelves.libraries().map_err(Missed::Refused)
    }

    async fn add_library(&self, new: &AddLibraryArgs) -> Result<LibraryFolders, Missed> {
        let mut world = self.on(|world| world.library_off)?;
        world.asked.push(format!("add_library {}", new.folder));
        if world.older {
            let none = Fault::parse("no_such_method: add_library");
            return Err(Missed::Refused(none));
        }
        let made = world.shelves.add_library(new);
        world.library_off = world.leaves;
        match world.mute {
            true => Err(Missed::Unanswered("nothing".into())),
            false => made.map_err(Missed::Refused),
        }
    }

    async fn meets(&self, folder: &str) -> Result<Vec<PlaceMet>, Missed> {
        let mut world = self.on(Inner::no_drive)?;
        world.asked.push(format!("meets_place {folder}"));
        world.shelves.meets(folder).map_err(Missed::Refused)
    }

    async fn tell(&self, folders: &BTreeSet<String>) -> Result<(), Missed> {
        let (answer, slow) = {
            let mut world = self.on(Inner::no_drive)?;
            let told: Vec<&str> = folders.iter().map(String::as_str).collect();
            world
                .asked
                .push(format!("library_folders {}", told.join(" ")));
            (world.shelves.tell(folders), world.slow)
        };
        if slow {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        answer.map_err(Missed::Refused)
    }
}

impl World {
    /// The world, unless what is asked is `off`.
    fn on(&self, off: impl Fn(&Inner) -> bool) -> Result<MutexGuard<'_, Inner>, Missed> {
        let world = self.lock();
        match off(&world) {
            true => Err(Missed::Unanswered("it is off".into())),
            false => Ok(world),
        }
    }

    /// The world, if the machine that has the files is on.
    fn there(&self) -> Result<MutexGuard<'_, Inner>, Missed> {
        let world = self.lock();
        match world.off {
            true => Err(Missed::Unanswered("the machine is off".into())),
            false => Ok(world),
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

/// Where a home with the builder shows what it made.
const PREVIEW: &str = "https://preview.example";

/// `device`, which the gateway claims to be `person`'s with the role `role`.
fn from(device: &str, person: &str, role: &str) -> Caller {
    let mut caller = claims(json!({"person": person, "household": true, "role": role}));
    caller.origin = Origin::Peer(device.parse().unwrap());
    caller
}

impl Home {
    /// A home with an owner, ana.
    async fn new() -> Home {
        Home::with(Vec::new()).await
    }

    /// The same, which shows previews at `preview`.
    async fn with(preview: Vec<String>) -> Home {
        Home::of(World::default(), preview, 1).await
    }

    /// The same, where setup has pub started where the files are.
    async fn with_files() -> Home {
        let world = World::default();
        {
            let mut world = world.lock();
            world.there = &["pub"];
            world.program = Program::of([("depot", "pub"), ("drive", "pub-drive")]);
        }
        Home::of(world, Vec::new(), 1).await
    }

    /// One where adding its owner is change `number`.
    async fn of(world: World, preview: Vec<String>, number: u64) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::start(world, dir, &["pub-build:app:kuri-pub"], preview);
        let ana = json!({"person": "ana", "minor": false, "owner": true});
        let made = home
            .setup
            .answer(None, setup::ADD_PERSON, ana)
            .await
            .unwrap();
        let done = Made { number, done: true };
        assert_eq!(made, Reply::Made(done));
        home
    }

    /// A setup in `world` that knows what `dir` holds. Its builder may change
    /// `builds`.
    fn start(world: World, dir: tempfile::TempDir, builds: &[&str], preview: Vec<String>) -> Home {
        let there = world.lock().there.iter().map(|name| name.to_string());
        let catalog = Catalog::new(builds.iter().map(|app| app.to_string()));
        let catalog = catalog.running_there(there).unwrap();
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
            preview,
        };
        let setup = Setup::new(handle, catalog, pages);
        Home { world, setup, dir }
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
        let caller = from(device, person, role);
        self.call(caller, setup::APPS, json!({})).await
    }

    /// The ticket to look at what was made for them that `device` is given,
    /// asking in the same way.
    async fn look(&self, device: &str, person: &str, role: &str) -> Result<Issued, String> {
        let caller = from(device, person, role);
        self.call(caller, setup::LOOK_TICKET, json!({})).await
    }

    /// A device of `person`'s with `role`, paired; its key.
    async fn paired(&self, person: &str, role: &str, seed: u8) -> String {
        let args = json!({"person": person, "role": role});
        let issued: Issued = self.ana(setup::PAIR, args).await.unwrap();
        let device = self.redeem(&issued.ticket, seed);
        self.settled().await;
        device
    }

    /// Waits until no ticket is out that was redeemed.
    async fn settled(&self) {
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    /// The tickets withdrawn before anyone redeemed them, oldest first.
    fn withdrawn(&self) -> Vec<String> {
        let world = self.world.lock();
        let changes = (1..=world.dot.newest()).filter_map(|n| world.dot.change(n));
        let tickets = changes.filter_map(|change| match change {
            Change::WithdrawTicket { ticket } => Some(ticket.clone()),
            _ => None,
        });
        tickets.collect()
    }

    /// The roles of `person`'s devices, and how many tickets are out for them.
    async fn devices(&self, person: &str) -> (Vec<String>, usize) {
        let household = self.household().await;
        let person = household.persons.iter().find(|p| p.person == person);
        let person = person.unwrap();
        let roles = person.devices.iter().map(|d| {
            let role = Role::try_from(d.role).unwrap();
            role.to_string()
        });
        let mut roles: Vec<String> = roles.collect();
        roles.sort();
        (roles, person.tickets.len())
    }

    async fn household(&self) -> Household {
        self.ana(setup::HOUSEHOLD, json!({})).await.unwrap()
    }

    /// What an owner is shown of `service`.
    async fn service(&self, service: &str) -> ServiceItem {
        let services = self.household().await.services;
        let item = services.into_iter().find(|item| item.service == service);
        item.unwrap()
    }

    /// The key of the service that runs where the files are as `called`.
    fn key(&self, called: &str) -> Option<String> {
        let services = self.world.lock().program.services();
        let stands = services.into_iter().find(|s| s.service == called);
        stands.unwrap().key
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
        for method in access::PUB_SETUP {
            let args = json!({"person": "ana", "service": "drive", "role": "app"});
            let answer = home.call::<Value>(claims(says.clone()), method.name, args);
            let refused = answer.await.unwrap_err();
            let code = match method.name {
                setup::APPS | setup::LOOK_TICKET => "no_person: ",
                _ => "not_owner: ",
            };
            assert!(refused.starts_with(code), "{who}: {refused}");
        }
    }
    assert_eq!(home.newest(), 1);
    for role in ["app", "setup"] {
        let args = json!({});
        let answer = home.call::<Household>(owners("ana", role), setup::HOUSEHOLD, args);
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
        home.make(setup::ADD_SERVICE, json!({"service": service}))
            .await;
        home.make(setup::ADD_PERSON, json!({"person": person}))
            .await;
        let given = json!({"person": person, "service": service});
        home.make(setup::GIVE, given).await;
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
        let issued: Issued = home.ana(setup::PAIR, args).await.unwrap();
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
    for method in [setup::APPS, setup::LOOK_TICKET] {
        let answer = home.setup.answer(None, method, json!({})).await;
        assert_eq!(answer.unwrap_err().code.as_str(), "no_person");
    }

    home.make(
        setup::TAKE_BACK,
        json!({"person": "bo", "service": "drive"}),
    )
    .await;
    let none = json!({"apps": []});
    assert_eq!(home.told(bo, "bo", "app").await, Ok(none));
    // It may still ask, and no more.
    let may_use = home.world.lock().gateway.may_use(bo).clone();
    let asks = ["pub-setup/apps", "pub-setup/look_ticket"].map(str::to_owned);
    assert_eq!(may_use, asks.into());

    home.make(setup::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    assert!(home.told(bo, "bo", "app").await.is_err());
    assert!(!home.world.lock().gateway.devices().contains_key(bo));
    let cys = json!({"apps": ["pub-library"]});
    assert_eq!(home.told(&devices[5], "cy", "app").await, Ok(cys));
}

/// A home that shows what its builder made at [`PREVIEW`], and where bo
/// lives, who is no owner and was given the drive.
async fn a_home_with_previews() -> Home {
    let home = Home::with(vec![PREVIEW.into()]).await;
    for service in ["builder", "previewer", "drive"] {
        home.make(setup::ADD_SERVICE, json!({"service": service}))
            .await;
    }
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let given = json!({"person": "bo", "service": "drive"});
    home.make(setup::GIVE, given).await;
    home
}

/// Whoever lives here pairs a preview of their own from their phone, an owner
/// from their setup page too, and it only reads.
#[tokio::test(start_paused = true)]
async fn anyone_may_look_at_what_was_made_for_them() {
    let home = a_home_with_previews().await;
    for (seed, person, role) in [(1, "bo", "app"), (2, "ana", "app"), (3, "ana", "setup")] {
        let device = home.paired(person, role, seed).await;
        let may_use = home.world.lock().gateway.may_use(&device).clone();
        assert!(may_use.contains("pub-setup/look_ticket"), "{person} {role}");

        let issued = home.look(&device, person, role).await.unwrap();
        let link = format!("{PREVIEW}/#{}", issued.ticket);
        assert_eq!(issued.link.as_deref(), Some(link.as_str()));
        let asked = home.asked("pair ").pop().unwrap();
        for says in [
            format!("--person {person} "),
            "--role preview ".into(),
            format!("--origin {PREVIEW} "),
        ] {
            assert!(format!("{asked} ").contains(&says), "{asked}");
        }

        let page = home.redeem(&issued.ticket, 10 + seed);
        home.settled().await;
        let may_use = home.world.lock().gateway.may_use(&page).clone();
        assert!(may_use.contains("pub-drive/places"), "{may_use:?}");
        let writes = ["pub-drive/put", "pub-setup/look_ticket", "pub-setup/pair"];
        assert!(!writes.iter().any(|m| may_use.contains(*m)), "{may_use:?}");
        // From it, no one pairs another.
        let refused = home.look(&page, person, "preview").await.unwrap_err();
        assert!(refused.starts_with("no_person: "), "{refused}");
    }
    assert_eq!(home.devices("bo").await.0, ["app", "preview"]);
}

/// Whoever is not at their app or setup page is refused, by setup itself
/// too, and so is a device the household has as someone else's or not at all.
#[tokio::test(start_paused = true)]
async fn no_other_device_pairs_a_preview() {
    let home = a_home_with_previews().await;
    let app = home.paired("bo", "app", 1).await;
    let page = home.paired("bo", "page", 2).await;
    let stranger = NodeKey::from_bytes(&[9; 32]).public().to_string();
    let newest = home.newest();
    let refused = [
        (&page, "bo", "page"),
        (&page, "bo", "app"),
        (&app, "ana", "app"),
        (&app, "bo", "setup"),
        (&app, "bo", "agent"),
        (&stranger, "bo", "app"),
    ];
    for (device, person, role) in refused {
        let why = home.look(device, person, role).await.unwrap_err();
        assert!(why.starts_with("no_person: "), "{person} {role}: {why}");
    }
    let may_use = home.world.lock().gateway.may_use(&page).clone();
    assert!(!may_use.contains("pub-setup/look_ticket"), "{may_use:?}");
    assert_eq!(home.newest(), newest);

    home.make(setup::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    let why = home.look(&app, "bo", "app").await.unwrap_err();
    assert!(why.starts_with("no_person: "), "{why}");
}

#[tokio::test(start_paused = true)]
async fn a_home_without_a_preview_page_says_so() {
    let at = vec![PREVIEW.to_owned()];
    for (preview, runs) in [
        (at.clone(), vec![]),
        // Nothing answers at the page's address, though something is built.
        (at, vec!["builder"]),
        // Nor is there one to send anyone to.
        (Vec::new(), vec!["builder", "previewer"]),
    ] {
        let home = Home::with(preview).await;
        for service in runs {
            home.make(setup::ADD_SERVICE, json!({"service": service}))
                .await;
        }
        let app = home.paired("ana", "app", 1).await;
        let asked = home.asked("pair ");
        let why = home.look(&app, "ana", "app").await.unwrap_err();
        assert!(why.starts_with("not_found: "), "{why}");
        assert_eq!(home.asked("pair "), asked);
    }
}

/// However often someone looks from one device, one ticket is out for it,
/// and their browser is one device.
#[tokio::test(start_paused = true)]
async fn previews_do_not_pile_up() {
    let home = a_home_with_previews().await;
    let bo = home.paired("bo", "app", 1).await;
    let ana = home.paired("ana", "app", 2).await;
    let anas = home.look(&ana, "ana", "app").await.unwrap();

    let first = home.look(&bo, "bo", "app").await.unwrap();
    // Asked again it is the same one, and nothing is written.
    let newest = home.newest();
    for _ in 0..50 {
        assert_eq!(home.look(&bo, "bo", "app").await.as_ref(), Ok(&first));
    }
    assert_eq!((home.newest(), home.withdrawn()), (newest, vec![]));
    assert_eq!(home.devices("bo").await, (vec!["app".into()], 1));
    // No one else's is touched.
    assert_eq!(home.devices("ana").await, (vec!["app".into()], 1));
    home.redeem(&anas.ticket, 12);

    // One redeemed a moment ago, which setup has not heard of, is a device.
    let page = home.redeem(&first.ticket, 11);
    let third = home.look(&bo, "bo", "app").await.unwrap();
    let both = (vec!["app".into(), "preview".into()], 1);
    assert_eq!(home.devices("bo").await, both);
    assert_eq!(home.withdrawn(), [""; 0]);

    // The browser kept its key, and pairs with it once more.
    assert_eq!(home.redeem(&third.ticket, 11), page);
    home.settled().await;
    let one = (vec!["app".into(), "preview".into()], 0);
    assert_eq!(home.devices("bo").await, one);
    // Nor was it ever let go of: setup stopping just then would have left the
    // browser with nothing.
    let world = home.world.clone();
    let mut changes = (1..=home.newest()).map(|n| world.lock().dot.change(n).cloned());
    assert!(!changes.any(|change| matches!(change, Some(Change::RemoveDevice { .. }))));
    let may_use = home.world.lock().gateway.may_use(&page).clone();
    assert!(may_use.contains("pub-drive/places"), "{may_use:?}");
}

/// Each device has a ticket of its own. What a setup that ran before has
/// given out, no one can be given again, so it is withdrawn.
#[tokio::test(start_paused = true)]
async fn each_device_has_its_own_ticket_to_look() {
    let home = a_home_with_previews().await;
    let phone = home.paired("ana", "app", 1).await;
    let page = home.paired("ana", "setup", 2).await;
    let first = home.look(&phone, "ana", "app").await.unwrap();
    let other = home.look(&page, "ana", "setup").await.unwrap();
    assert_ne!(first.name, other.name);
    assert_eq!(home.withdrawn(), [""; 0]);
    assert_eq!(home.look(&phone, "ana", "app").await.unwrap(), first);

    let Home { world, setup, dir } = home;
    drop(setup);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let home = Home::start(
        world,
        dir,
        &["pub-build:app:kuri-pub"],
        vec![PREVIEW.into()],
    );
    let new = home.look(&phone, "ana", "app").await.unwrap();
    let mut old = [first.name, other.name];
    old.sort();
    assert_eq!(home.withdrawn(), old);
    assert_eq!(home.devices("ana").await.1, 1);
    assert_eq!(home.look(&phone, "ana", "app").await.unwrap(), new);
}

/// A ticket that is given again can be redeemed for a while yet.
#[tokio::test(start_paused = true)]
async fn a_ticket_about_to_run_out_is_given_to_no_one() {
    let home = a_home_with_previews().await;
    let bo = home.paired("bo", "app", 1).await;
    let first = home.look(&bo, "bo", "app").await.unwrap();
    // It is good for ten minutes.
    tokio::time::sleep(Duration::from_secs(4 * 60)).await;
    assert_eq!(home.look(&bo, "bo", "app").await.unwrap(), first);
    tokio::time::sleep(Duration::from_secs(2 * 60)).await;
    let second = home.look(&bo, "bo", "app").await.unwrap();
    assert_eq!(home.withdrawn(), [first.name]);
    assert_eq!(home.devices("bo").await.1, 1);
    // Nor is one that ran out, which setup may have yet to hear.
    tokio::time::sleep(Duration::from_secs(11 * 60)).await;
    let third = home.look(&bo, "bo", "app").await.unwrap();
    assert_ne!(third.name, second.name);
}

/// A phone that was passed on is given a ticket for whoever has it now, and
/// never the one that is out for whoever had it.
#[tokio::test(start_paused = true)]
async fn a_phone_passed_on_looks_for_its_new_person() {
    let home = a_home_with_previews().await;
    let phone = home.paired("ana", "app", 1).await;
    let anas = home.look(&phone, "ana", "app").await.unwrap();
    assert_eq!(home.paired("bo", "app", 1).await, phone);
    let bos = home.look(&phone, "bo", "app").await.unwrap();
    assert_ne!(bos.name, anas.name);
    let asked = home.asked("pair ").pop().unwrap();
    assert!(asked.contains("--person bo "), "{asked}");
}

/// A phone that was lost leaves no ticket it asked for behind it.
#[tokio::test(start_paused = true)]
async fn a_removed_phone_leaves_no_ticket_to_look() {
    let home = a_home_with_previews().await;
    let bo = home.paired("bo", "app", 1).await;
    let page = home.paired("bo", "page", 2).await;
    let issued = home.look(&bo, "bo", "app").await.unwrap();
    // A page asks for none, so nothing goes with it.
    home.make(setup::UNPAIR, json!({"device": page})).await;
    assert_eq!(home.devices("bo").await, (vec!["app".into()], 1));
    home.make(setup::UNPAIR, json!({"device": bo})).await;
    assert_eq!(home.devices("bo").await, (Vec::new(), 0));
    assert_eq!(home.withdrawn(), [issued.name.as_str()]);
}

/// A setup that lost what it kept reads the log from its start. Until it has
/// the end, the gateway is told nothing: by the household of some earlier
/// day, it would let go of whoever came since, and serve who is gone.
#[tokio::test(start_paused = true)]
async fn the_gateway_is_told_nothing_before_the_end_of_the_log() {
    let home = Home::new().await;
    // A ticket that is still out where the first page ends, and a phone that
    // is only in the last.
    let phone = json!({"person": "ana", "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, phone).await.unwrap();
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    home.make(setup::WITHDRAW, json!({"ticket": issued.name}))
        .await;
    let phone = home.paired("ana", "app", 1).await;
    let had = home.world.lock().gateway.may_use(&phone).clone();
    assert!(!had.is_empty());

    let world = home.world.clone();
    drop(home);
    {
        let mut world = world.lock();
        world.silent = Some(1);
        world.asked.clear();
    }
    let dir = tempfile::tempdir().unwrap();
    let home = Home::start(world, dir, &[], Vec::new());
    tokio::time::sleep(Duration::from_secs(120)).await;
    for told in [
        "household set ",
        "scope ",
        "unpair ",
        "withdraw ",
        "ticket ",
    ] {
        assert_eq!(home.asked(told), [""; 0], "{told}");
    }
    home.world.lock().silent = None;
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(!home.asked("household set ").is_empty());
    assert_eq!(home.asked("unpair "), [""; 0]);
    assert_eq!(home.world.lock().gateway.may_use(&phone), &had);
}

/// A setup that is started with more to give, such as another app the builder
/// may change, gives it, though no one in the household changed anything.
#[tokio::test(start_paused = true)]
async fn a_setup_started_anew_says_what_everyone_may_use() {
    let home = Home::new().await;
    home.make(setup::ADD_SERVICE, json!({"service": "builder"}))
        .await;
    let helper = json!({"person": "ana", "role": "agent", "agent": "helper"});
    let issued: Issued = home.ana(setup::PAIR, helper).await.unwrap();
    let helper = home.redeem(&issued.ticket, 1);
    home.settled().await;
    let apps = |home: &Home| -> BTreeSet<String> {
        let world = home.world.lock();
        let rules = world.gateway.may_use(&helper).iter();
        let apps = rules.map(|rule| rule.split_once('/').unwrap().0.to_owned());
        apps.collect()
    };
    let one = "pub-build:app:kuri-pub";
    let two = "pub-build:app:notes";
    assert_eq!(apps(&home), [one.to_owned()].into());

    let Home { world, setup, dir } = home;
    drop(setup);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let home = Home::start(world, dir, &[one, two], Vec::new());
    home.settled().await;
    assert_eq!(apps(&home), [one.to_owned(), two.to_owned()].into());
}

/// The bridge knows everyone's assistant by one name. So two people's can have
/// it, and each acts for its own person, with what that person was given.
#[tokio::test(start_paused = true)]
async fn everyones_assistant_can_have_the_same_name() {
    let home = Home::new().await;
    let bo = json!({"person": "bo", "minor": false, "owner": false});
    home.make(setup::ADD_PERSON, bo).await;
    home.make(setup::ADD_SERVICE, json!({"service": "builder"}))
        .await;
    for (person, seed, makes) in [("ana", 1, true), ("bo", 2, false)] {
        let assistant = json!({"person": person, "role": "agent", "agent": "tinker"});
        let issued: Issued = home.ana(setup::PAIR, assistant).await.unwrap();
        let key = home.redeem(&issued.ticket, seed);
        home.settled().await;
        let world = home.world.lock();
        let device = &world.gateway.devices()[&key];
        assert_eq!(device.person, person);
        assert_eq!(device.agent.as_deref(), Some("tinker"));
        assert_eq!(!world.gateway.may_use(&key).is_empty(), makes, "{person}");
    }
}

/// An owner says what people are called, and is shown it.
#[tokio::test(start_paused = true)]
async fn an_owner_says_what_someone_is_called() {
    let home = Home::new().await;
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let bo = async || home.household().await.persons.remove(1);
    assert_eq!(bo().await.display, None);

    let name = "\u{4f2f}\u{5b9d} 2";
    home.make(setup::SET_DISPLAY, json!({"name": "bo", "display": name}))
        .await;
    assert_eq!(bo().await.display.as_deref(), Some(name));
    home.make(setup::SET_DISPLAY, json!({"name": "bo"})).await;
    assert_eq!(bo().await.display, None);

    for (method, args, code) in [
        (setup::SET_DISPLAY, json!({"name": "bo"}), "no_change"),
        (
            setup::SET_DISPLAY,
            json!({"name": "bo", "display": " "}),
            "bad_name",
        ),
        (
            setup::SET_DISPLAY,
            json!({"name": "cy", "display": "Cy"}),
            "not_found",
        ),
    ] {
        assert_eq!(home.refused(method, args).await, code, "{method}");
    }
}

/// An agent is one adult's and talks in chat as itself. Whatever else is
/// paired to act for someone does not, and neither is ever taken for the
/// other, or for someone who lives here.
#[tokio::test(start_paused = true)]
async fn an_agent_is_one_adults_and_no_one_elses_name() {
    let home = Home::new().await;
    let bo = json!({"person": "bo", "minor": false});
    home.make(setup::ADD_PERSON, bo).await;
    home.make(setup::ADD_PERSON, json!({"person": "cy"})).await;
    home.make(setup::ADD_SERVICE, json!({"service": "chat"}))
        .await;
    let helper = json!({"person": "ana", "agent": "helper"});
    home.make(setup::ADD_AGENT, helper).await;
    let called = json!({"name": "helper", "display": "The helper"});
    home.make(setup::SET_DISPLAY, called).await;
    let ana = &home.household().await.persons[0];
    let shown: Vec<_> = ana.agents.iter().map(|a| (&*a.agent, &a.display)).collect();
    assert_eq!(shown, [("helper", &Some("The helper".to_owned()))]);

    let agent = |person: &str, name: &str| json!({"person": person, "agent": name});
    let program =
        |person: &str, name: &str| json!({"person": person, "role": "agent", "agent": name});
    let talks = |key: &str| {
        let world = home.world.lock();
        world.gateway.may_use(key).contains("chat/chat.say")
    };
    let pair = async |person: &str, name: &str, seed| {
        let issued = home.ana::<Issued>(setup::PAIR, program(person, name)).await;
        let key = home.redeem(&issued.unwrap().ticket, seed);
        home.settled().await;
        key
    };
    let own = pair("ana", "helper", 1).await;
    let acts = pair("bo", "tinker", 2).await;
    assert!(talks(&own) && !talks(&acts));

    home.make(setup::REMOVE_PERSON, json!({"person": "cy"}))
        .await;
    let (asked, newest) = (home.asked("pair "), home.newest());
    for (method, args, code) in [
        // The agent of someone else, a person, and one who left.
        (setup::PAIR, program("bo", "helper"), "not_found"),
        (setup::PAIR, program("ana", "bo"), "name_used"),
        (setup::PAIR, program("ana", "ana"), "name_used"),
        (setup::PAIR, program("ana", "cy"), "name_used"),
        // What acts for bo is no one, and is not to become someone.
        (setup::ADD_AGENT, agent("ana", "tinker"), "name_used"),
        (setup::ADD_AGENT, agent("bo", "tinker"), "name_used"),
        (setup::ADD_PERSON, json!({"person": "tinker"}), "name_used"),
        (setup::ADD_AGENT, agent("bo", "helper"), "name_used"),
        (setup::ADD_AGENT, agent("bo", "cy"), "name_used"),
        (setup::ADD_AGENT, agent("cy", "other"), "not_found"),
        (setup::REMOVE_AGENT, json!({"agent": "tinker"}), "not_found"),
    ] {
        assert_eq!(home.refused(method, args.clone()).await, code, "{args}");
    }
    assert_eq!((home.asked("pair "), home.newest()), (asked, newest));
    // None is a minor's, by whatever name, and no one is asked for one.
    home.make(setup::ADD_PERSON, json!({"person": "dee"})).await;
    let (asked, newest) = (home.asked("pair "), home.newest());
    for name in ["other", "tinker", "helper", "ana"] {
        for (method, args) in [
            (setup::ADD_AGENT, agent("dee", name)),
            (setup::PAIR, program("dee", name)),
        ] {
            let code = home.refused(method, args).await;
            assert_eq!(code, "minor_agent", "{method} {name}");
        }
    }
    let nameless = json!({"person": "dee", "role": "agent"});
    assert_eq!(home.refused(setup::PAIR, nameless).await, "minor_agent");
    assert_eq!((home.asked("pair "), home.newest()), (asked, newest));

    // The name is free once nothing goes by it.
    home.make(setup::UNPAIR, json!({"device": acts})).await;
    home.make(setup::ADD_AGENT, agent("bo", "tinker")).await;
}

/// Whoever is made a minor has no program that acts for them any more, paired
/// or about to be. What they use themselves stays, and so does everyone else's
/// program, whatever it is called.
#[tokio::test(start_paused = true)]
async fn who_is_made_a_minor_has_no_program_that_acts_for_them() {
    let home = Home::new().await;
    let cy = json!({"person": "cy", "minor": false});
    home.make(setup::ADD_PERSON, cy).await;
    let program = |person: &str| json!({"person": person, "role": "agent", "agent": "tinker"});
    let mut seed = 1;
    let mut pair = async |args: serde_json::Value| {
        let issued: Issued = home.ana(setup::PAIR, args).await.unwrap();
        let key = home.redeem(&issued.ticket, seed);
        seed += 1;
        home.settled().await;
        key
    };
    pair(program("ana")).await;
    let phone = pair(json!({"person": "cy", "role": "app"})).await;
    let acts = pair(program("cy")).await;
    let out: Issued = home.ana(setup::PAIR, program("cy")).await.unwrap();
    let mut paired = home.world.lock().gateway.devices();
    assert!(paired.contains_key(&phone) && paired.contains_key(&acts));

    let before = home.newest();
    let minor = json!({"person": "cy", "minor": true});
    home.make(setup::SET_MINOR, minor).await;
    assert_eq!(home.newest(), before + 1, "it is one change");
    assert_eq!(home.asked("unpair ").pop(), Some(format!("unpair {acts}")));
    let withdrawn = format!("withdraw {}", out.name);
    assert_eq!(home.asked("withdraw ").pop(), Some(withdrawn));
    paired.remove(&acts);
    assert_eq!(home.world.lock().gateway.devices(), paired);
    assert_eq!(home.devices("cy").await, (vec!["app".to_owned()], 0));
    let again = home.refused(setup::PAIR, program("cy")).await;
    assert_eq!(again, "minor_agent");
}

/// A log may name a service that only a newer setup knows. This one cannot ask
/// it to forget anyone, and says so: that change is not done.
#[tokio::test(start_paused = true)]
async fn a_service_setup_does_not_know_has_not_forgotten_anyone() {
    let world = World::default();
    let (bo, sky) = (String::from("bo"), String::from("sky"));
    let log = [
        Change::AddPerson {
            person: "ana".into(),
            minor: false,
            owner: true,
        },
        Change::AddPerson {
            person: bo.clone(),
            minor: false,
            owner: false,
        },
        Change::AddService {
            service: sky.clone(),
        },
        Change::Grant {
            person: bo.clone(),
            service: sky.clone(),
        },
        Change::Revoke {
            person: bo.clone(),
            service: sky.clone(),
        },
    ];
    for (after, change) in (0..).zip(&log) {
        world.lock().dot.write(after, change).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let home = Home::start(world, dir, &["pub-build:app:kuri-pub"], Vec::new());
    tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    let household = home.household().await;
    let [waits] = household.waiting.as_slice() else {
        panic!("{household:?}");
    };
    assert_eq!((&waits.service, &waits.person), (&sky, &Some(bo)));
    assert_eq!((waits.to, waits.number), (To::Forget, 5));
    assert_eq!(waits.why.as_deref(), Some("this setup does not know sky"));
    assert_eq!(household.done, 4);
}

/// A log from when an owner could let a minor have programs that act for them
/// reads, and gives them nothing: what was paired by that leave may use nothing
/// from the first word to the gateway on, and is gone at once. No one is given
/// it again, though this kuri-dot would let them.
#[tokio::test(start_paused = true)]
async fn an_older_logs_leave_gives_a_minor_nothing() {
    let world = World::default();
    let key = |seed: u8| NodeKey::from_bytes(&[seed; 32]).public().to_string();
    let (bo, builder) = (String::from("bo"), String::from("builder"));
    let device = |role, agent: Option<&str>| Device {
        person: bo.clone(),
        role,
        agent: agent.map(str::to_owned),
    };
    let add = |person: &str, owner: bool| Change::AddPerson {
        person: person.into(),
        minor: !owner,
        owner,
    };
    let mut log = vec![
        add("ana", true),
        add("bo", false),
        Change::AddService {
            service: builder.clone(),
        },
        Change::Grant {
            person: bo.clone(),
            service: builder,
        },
        Change::SetAgents {
            person: bo.clone(),
            allowed: true,
        },
    ];
    let issue = |ticket: &str, device: &Device| Change::IssueTicket {
        ticket: ticket.into(),
        person: device.person.clone(),
        role: device.role,
        agent: device.agent.clone(),
        expires: 600,
    };
    // As the setup of then had told the gateway.
    let members = format!("household set {} ana=owner bo=minor", log.len());
    world.lock().gateway.answer(&members).unwrap();
    // The phone and a program of bo's, one more that setup had not heard of
    // when it was stopped, and a ticket for another.
    let tinker = device(Role::Agent, Some("tinker"));
    let mut out = String::new();
    for (device, seed, heard) in [
        (&device(Role::App, None), 1, true),
        (&tinker, 2, true),
        (&tinker, 3, false),
        (&tinker, 0, false),
    ] {
        out = gateway::issue(&world, device, "").await.unwrap().id();
        log.push(issue(&out, device));
        if seed > 0 {
            let mut world = world.lock();
            assert!(world.gateway.redeem(&out, &key(seed), Instant::now()));
        }
        if heard {
            let (device, ticket) = (key(seed), out.clone());
            log.push(Change::PairDevice { device, ticket });
        }
    }
    let makes = "pub-build:app:kuri-pub/make";
    {
        let mut world = world.lock();
        for (after, change) in (0..).zip(&log) {
            world.dot.write(after, change).unwrap();
        }
        let scope = format!("scope {} --app {makes}", key(2));
        world.gateway.answer(&scope).unwrap();
        assert!(world.gateway.may_use(&key(2)).contains(makes));
    }

    let dir = tempfile::tempdir().unwrap();
    let home = Home::start(world, dir, &["pub-build:app:kuri-pub"], Vec::new());
    home.settled().await;
    let paired = home.world.lock().gateway.devices();
    assert_eq!(paired.keys().collect::<Vec<_>>(), [&key(1)]);
    let given = home.asked("scope ");
    assert!(given.iter().all(|line| !line.contains(makes)), "{given:?}");
    let withdrawn = format!("withdraw {out}");
    assert!(home.asked("withdraw ").contains(&withdrawn));
    let household = home.household().await;
    assert_eq!(
        (household.done, household.trouble),
        (household.number, None)
    );
    assert_eq!(home.devices("bo").await, (vec!["app".to_owned()], 0));

    let newest = home.newest();
    let args = json!({"person": "bo", "role": "agent", "agent": "tinker"});
    assert_eq!(home.refused(setup::PAIR, args).await, "minor_agent");
    assert_eq!(home.newest(), newest);
    let mut world = home.world.lock();
    let again = world.dot.write(newest, &issue("another", &tinker));
    again.expect("this kuri-dot would allow it");
}

/// Two programs fold one log. Where they come to different devices, no one is
/// given anything more, what is theirs can still be taken, and what is not in
/// both may use nothing. An owner is told, and it goes on once they agree.
#[tokio::test(start_paused = true)]
async fn no_one_is_given_more_while_kuri_dot_has_other_devices() {
    let home = a_home_with_previews().await;
    let cy = json!({"person": "cy", "minor": false});
    home.make(setup::ADD_PERSON, cy).await;
    let phone = home.paired("bo", "app", 1).await;
    let lost = home.paired("bo", "app", 2).await;
    let anas = home.paired("ana", "app", 3).await;
    let page = json!({"person": "ana", "role": "page"});
    let out: Issued = home.ana(setup::PAIR, page).await.unwrap();
    let uses = |key: &str| home.world.lock().gateway.may_use(key).clone();
    let had = uses(&anas);
    let drive = |key: &str| uses(key).iter().any(|rule| rule.starts_with("pub-drive"));
    assert!(drive(&phone) && drive(&lost));

    let (gone, ticket) = (lost.clone(), out.name.clone());
    home.world.lock().otherwise = Some(Box::new(move |mut state| {
        state.household.devices.remove(&gone);
        state.household.tickets.remove(&ticket);
        Ok(state)
    }));
    let bos = json!({"person": "bo", "service": "drive"});
    for (method, args) in [
        (setup::ADD_SERVICE, json!({"service": "library"})),
        (setup::TAKE_BACK, bos),
        (setup::SET_MINOR, json!({"person": "cy", "minor": true})),
    ] {
        let made: Made = home.ana(method, args).await.unwrap();
        assert!(!made.done, "{method}");
        assert_eq!(uses(&anas), had, "{method}");
        assert_eq!(uses(&lost).len(), 0, "{method}");
    }
    assert!(!drive(&phone) && uses(&phone).contains("pub-setup/look_ticket"));
    let withdrawn = format!("withdraw {}", out.name);
    assert!(home.asked("withdraw ").contains(&withdrawn));
    assert_eq!(home.world.lock().forget, [""; 0]);
    let said = home.asked("household set ").pop().unwrap();
    assert!(said.contains(" cy=minor"), "{said}");
    // Nor is anyone made more than they were.
    let adult = json!({"person": "cy", "minor": false});
    let made: Made = home.ana(setup::SET_MINOR, adult).await.unwrap();
    assert!(!made.done);
    let said = home.asked("household set ").pop().unwrap();
    assert!(said.contains(" cy=minor"), "{said}");

    let household = home.household().await;
    assert!(household.done < made.number);
    let trouble = household.trouble.unwrap();
    for name in [&lost, &out.name] {
        assert!(trouble.contains(name), "{trouble}");
    }
    assert!(!trouble.contains(&phone), "{trouble}");

    home.world.lock().otherwise = None;
    tokio::time::sleep(Duration::from_secs(60)).await;
    let household = home.household().await;
    assert_eq!((household.done, household.trouble), (home.newest(), None));
    assert!(uses(&anas).iter().any(|r| r.starts_with("pub-library")));
    assert_eq!(uses(&lost), uses(&phone));
    assert!(!uses(&lost).is_empty() && !drive(&lost));
    assert_eq!(home.world.lock().forget, ["pub-drive bo"]);
    let said = home.asked("household set ").pop().unwrap();
    assert!(said.contains(" cy=adult"), "{said}");
}

/// Not known to agree is not agreed: kuri-dot does not answer, or not of the
/// change setup asked after.
#[tokio::test(start_paused = true)]
async fn no_one_is_given_more_before_kuri_dot_has_answered() {
    let silent: fn(State) -> Result<State, LogError> =
        |_| Err(LogError::Unanswered("nothing".into()));
    let behind: fn(State) -> Result<State, LogError> = |state| {
        let number = state.number - 1;
        Ok(State { number, ..state })
    };
    for (otherwise, says) in [(silent, "nothing"), (behind, "stands at change ")] {
        let home = a_home_with_previews().await;
        let phone = home.paired("bo", "app", 1).await;
        let uses = |key: &str| home.world.lock().gateway.may_use(key).clone();
        let had = uses(&phone);
        home.world.lock().otherwise = Some(Box::new(otherwise));
        let library = json!({"service": "library"});
        let made: Made = home.ana(setup::ADD_SERVICE, library).await.unwrap();
        assert!(!made.done);
        let given = json!({"person": "bo", "service": "library"});
        let made: Made = home.ana(setup::GIVE, given).await.unwrap();
        assert!(!made.done);
        assert_eq!(uses(&phone), had);
        let household = home.household().await;
        assert!(household.done < made.number);
        assert!(household.trouble.unwrap().contains(says));

        home.world.lock().otherwise = None;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(uses(&phone).len() > had.len());
        let household = home.household().await;
        assert_eq!((household.done, household.trouble), (made.number, None));
    }
}

/// Whether `key` can use chat.
fn talks(home: &Home, key: &str) -> bool {
    let world = home.world.lock();
    world.gateway.may_use(key).contains("chat/chat.say")
}

/// As soon as a household runs any service, its kuri-dot has chat for those
/// who have the service `chat`, and before for everyone. So whatever comes
/// first, by setup or before there was one, owners have it in the end and
/// others once they were given it, in both.
#[tokio::test(start_paused = true)]
async fn no_order_of_the_first_steps_leaves_chat_off_or_open() {
    let person = |person: &str, owner| Change::AddPerson {
        person: person.into(),
        minor: false,
        owner,
    };
    let service = |service: &str| Change::AddService {
        service: service.into(),
    };
    let steps = [
        person("ana", true),
        person("bo", false),
        service("pub"),
        service("drive"),
    ];
    let args = |change: &Change| match change {
        Change::AddPerson {
            person,
            minor,
            owner,
        } => (
            setup::ADD_PERSON,
            json!({"person": person, "minor": minor, "owner": owner}),
        ),
        Change::AddService { service } => (setup::ADD_SERVICE, json!({"service": service})),
        _ => unreachable!(),
    };
    let mut orders = 0;
    for order in 0..4 * 4 * 4 * 4 {
        let at = |place: u32| order / 4usize.pow(place) % 4;
        let places: Vec<usize> = (0..4).map(at).collect();
        let place = |step| places.iter().position(|one| *one == step);
        let (Some(ana), Some(bo), Some(_), Some(_)) = (place(0), place(1), place(2), place(3))
        else {
            continue;
        };
        // The first person is an owner.
        if bo < ana {
            continue;
        }
        orders += 1;
        for before in 0..=4 {
            let world = World::default();
            world.lock().gateway.has_kuri_dot();
            let (theirs, ours) = places.split_at(before);
            for (after, step) in (0..).zip(theirs) {
                let written = world.lock().dot.write(after, &steps[*step]);
                assert!(written.is_ok());
            }
            let dir = tempfile::tempdir().unwrap();
            let home = Home::start(world, dir, &[], Vec::new());
            for step in ours {
                let (method, args) = args(&steps[*step]);
                home.setup.answer(None, method, args).await.unwrap();
            }
            home.settled().await;
            {
                let world = home.world.lock();
                let from = u64::try_from(before).unwrap() + 1;
                for number in from..=world.dot.newest() {
                    let services = &world.dot.home(number).services;
                    let off = !services.is_empty() && !services.contains("chat");
                    assert!(!off, "{places:?}, {before} of them before: at {number}");
                }
            }
            let (anas, bos) = (
                home.paired("ana", "app", 1).await,
                home.paired("bo", "app", 2).await,
            );
            assert!(talks(&home, &anas) && !talks(&home, &bos));
            home.make(setup::GIVE, json!({"person": "bo", "service": "chat"}))
                .await;
            assert!(talks(&home, &bos));
        }
    }
    assert_eq!(orders, 12);
}

/// An owner who takes chat out of the home has it stay out. With no service
/// left, kuri-dot would have it for everyone again, and the gateway lets no
/// one there.
#[tokio::test(start_paused = true)]
async fn a_home_that_stopped_running_chat_stays_without() {
    let world = World::default();
    world.lock().gateway.has_kuri_dot();
    let home = Home::of(world, Vec::new(), 2).await;
    let anas = home.paired("ana", "app", 1).await;
    assert!(talks(&home, &anas));
    home.make(setup::REMOVE_SERVICE, json!({"service": "chat"}))
        .await;
    assert!(!talks(&home, &anas));

    let Home { world, setup, dir } = home;
    drop(setup);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let home = Home::start(world, dir, &[], Vec::new());
    tokio::time::sleep(Duration::from_secs(120)).await;
    let drive = json!({"service": "drive"});
    home.make(setup::ADD_SERVICE, drive.clone()).await;
    let runs = |home: &Home| {
        let world = home.world.lock();
        world.dot.home(world.dot.newest()).services.clone()
    };
    assert_eq!(runs(&home), ["drive".to_owned()].into());
    assert!(!talks(&home, &anas));
    home.make(setup::REMOVE_SERVICE, drive).await;
    assert!(runs(&home).is_empty() && !talks(&home, &anas));
    home.make(setup::ADD_SERVICE, json!({"service": "chat"}))
        .await;
    assert!(talks(&home, &anas));
}

/// The home's kuri-dot is replaced by one that has chat. Setup hears of it by
/// itself, and before it writes down another service. If the gateway does not
/// say, no service is written down.
#[tokio::test(start_paused = true)]
async fn a_home_whose_kuri_dot_gains_chat_runs_it() {
    for adds in [false, true] {
        let home = Home::new().await;
        home.make(setup::ADD_SERVICE, json!({"service": "pub"}))
            .await;
        assert!(!home.service("chat").await.added);
        let drive = json!({"service": "drive"});
        home.world.lock().gone = true;
        let newest = home.newest();
        let refused = home.refused(setup::ADD_SERVICE, drive.clone()).await;
        assert_eq!((refused.as_str(), home.newest()), ("gateway", newest));
        {
            let mut world = home.world.lock();
            world.gone = false;
            world.gateway.has_kuri_dot();
        }
        if adds {
            home.make(setup::ADD_SERVICE, drive).await;
            let world = home.world.lock();
            let chat = "chat".to_owned();
            let first = world.dot.change(newest + 1);
            assert_eq!(first, Some(&Change::AddService { service: chat }));
        } else {
            tokio::time::sleep(Duration::from_secs(70)).await;
        }
        assert!(home.service("chat").await.added);
    }
}

/// The same for calendars and notes, in a home that has had chat for long: a
/// newer kuri-dot serves them, and an owner's phone that was paired before may
/// use them at once. Someone else may once they were given one, and only that
/// one. Nobody is asked to forget who loses it: kuri-dot looks for itself.
#[tokio::test(start_paused = true)]
async fn a_home_whose_kuri_dot_gains_calendars_and_notes_runs_them() {
    let world = World::default();
    world.lock().gateway.has_kuri_dot();
    let home = Home::of(world, Vec::new(), 2).await;
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let phones = [
        home.paired("ana", "app", 1).await,
        home.paired("bo", "app", 2).await,
    ];
    let may = || {
        let world = home.world.lock();
        phones.each_ref().map(|key| {
            let may = world.gateway.may_use(key);
            ["calendar/calendar.add", "note/note.write"].map(|rule| may.contains(rule))
        })
    };
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert!(!home.service("calendar").await.added);
    assert_eq!(may(), [[false; 2]; 2]);

    home.world.lock().gateway.has_calendars_and_notes();
    tokio::time::sleep(Duration::from_secs(70)).await;
    for service in ["calendar", "note"] {
        assert!(home.service(service).await.added, "{service}");
    }
    assert_eq!(may(), [[true; 2], [false; 2]]);

    let bos = json!({"person": "bo", "service": "calendar"});
    home.make(setup::GIVE, bos.clone()).await;
    assert_eq!(may(), [[true; 2], [true, false]]);
    home.make(setup::TAKE_BACK, bos.clone()).await;
    assert_eq!(may(), [[true; 2], [false; 2]]);
    home.make(setup::GIVE, bos).await;
    home.make(setup::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    assert_eq!(may(), [[true; 2], [false; 2]]);
    assert_eq!(home.world.lock().forget, ["chat bo"]);

    // Taken out of the home, one stays out, and the others stay.
    home.make(setup::REMOVE_SERVICE, json!({"service": "note"}))
        .await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(!home.service("note").await.added);
    assert_eq!(may()[0], [true, false]);
}

/// Whichever of kuri-dot's a home adds first, it runs all of them once that is
/// done, and none is off until setup looks again.
#[tokio::test(start_paused = true)]
async fn adding_one_of_kuri_dots_leaves_none_of_them_off() {
    for adds in ["chat", "calendar", "note", "drive"] {
        let home = Home::new().await;
        home.world.lock().gateway.has_calendars_and_notes();
        home.make(setup::ADD_SERVICE, json!({"service": adds}))
            .await;
        let world = home.world.lock();
        let runs = &world.dot.home(world.dot.newest()).services;
        for service in ["chat", "calendar", "note", adds] {
            assert!(runs.contains(service), "{service}, once {adds} is added");
        }
    }
}

/// An agent that is removed takes with it whatever is paired as it, or is
/// about to be.
#[tokio::test(start_paused = true)]
async fn a_removed_agent_leaves_nothing_paired() {
    let home = Home::new().await;
    for name in ["helper", "other"] {
        let agent = json!({"person": "ana", "agent": name});
        home.make(setup::ADD_AGENT, agent).await;
    }
    let program = |name: &str| json!({"person": "ana", "role": "agent", "agent": name});
    let mut keys = Vec::new();
    for (seed, name) in [(1, "helper"), (2, "other")] {
        let issued: Issued = home.ana(setup::PAIR, program(name)).await.unwrap();
        keys.push(home.redeem(&issued.ticket, seed));
        home.settled().await;
    }
    let out: Issued = home.ana(setup::PAIR, program("helper")).await.unwrap();
    // One that setup has not heard of yet is not left behind either.
    let late: Issued = home.ana(setup::PAIR, program("helper")).await.unwrap();
    let late = home.redeem(&late.ticket, 3);
    let before = home.newest();
    home.make(setup::REMOVE_AGENT, json!({"agent": "helper"}))
        .await;
    assert!(
        home.asked("unpair ")
            .contains(&format!("unpair {}", keys[0]))
    );
    assert!(home.asked("unpair ").contains(&format!("unpair {late}")));
    let withdrawn = format!("withdraw {}", out.name);
    assert!(home.asked("withdraw ").contains(&withdrawn));
    assert_eq!(home.newest(), before + 1, "it is one change");
    home.settled().await;
    let paired = home.world.lock().gateway.devices();
    assert_eq!(paired.keys().collect::<Vec<_>>(), [&keys[1]]);
    let out = format!("ticket {}", out.name);
    assert_eq!(
        home.world.lock().gateway.answer(&out).unwrap(),
        "gone
"
    );
    let ana = &home.household().await.persons[0];
    let left = (ana.agents.len(), ana.devices.len(), ana.tickets.len());
    assert_eq!(left, (1, 1, 0));
}

/// No service is asked to forget someone while the gateway is not known to
/// keep them out: they would be known there again at once.
#[tokio::test(start_paused = true)]
async fn no_one_is_forgotten_while_the_gateway_does_not_answer() {
    let home = a_home_with_previews().await;
    home.paired("bo", "app", 1).await;
    home.world.lock().deaf = true;
    let drive = json!({"person": "bo", "service": "drive"});
    let made: Made = home.ana(setup::TAKE_BACK, drive).await.unwrap();
    assert!(!made.done);
    {
        let mut world = home.world.lock();
        assert!(world.forget.iter().all(|asked| asked == "pub-drive bo"));
        assert!(!world.forget.is_empty());
        world.gone = true;
    }
    // Long enough to find out, and for the service to be asked once more.
    tokio::time::sleep(Duration::from_secs(10)).await;
    home.world.lock().forget.clear();
    home.world.lock().deaf = false;
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(home.world.lock().forget, [""; 0]);
    home.world.lock().gone = false;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(home.world.lock().forget, ["pub-drive bo"]);
    assert_eq!(home.household().await.done, made.number);
}

/// Nor while kuri-dot has other devices than setup: what a service has yet to
/// forget from before waits as well, until the two agree.
#[tokio::test(start_paused = true)]
async fn no_one_is_forgotten_while_kuri_dot_has_other_devices() {
    let home = a_home_with_previews().await;
    let phone = home.paired("bo", "app", 1).await;
    home.world.lock().deaf = true;
    let drive = json!({"person": "bo", "service": "drive"});
    let made: Made = home.ana(setup::TAKE_BACK, drive).await.unwrap();
    assert!(!made.done);
    home.world.lock().otherwise = Some(Box::new(move |mut state| {
        state.household.devices.remove(&phone);
        Ok(state)
    }));
    let cy = json!({"person": "cy"});
    let made: Made = home.ana(setup::ADD_PERSON, cy).await.unwrap();
    assert!(!made.done);
    // Long enough for a question that was out to be answered.
    tokio::time::sleep(Duration::from_secs(10)).await;
    home.world.lock().forget.clear();
    home.world.lock().deaf = false;
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(home.world.lock().forget, [""; 0]);
    home.world.lock().otherwise = None;
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(home.world.lock().forget, ["pub-drive bo"]);
    assert_eq!(home.household().await.done, made.number);
}

/// A device that redeemed a ticket and was unpaired by hand, before setup
/// heard of either, is not written down as someone's.
#[tokio::test(start_paused = true)]
async fn a_device_that_is_gone_again_is_no_ones() {
    let home = Home::new().await;
    let phone = json!({"person": "ana", "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, phone).await.unwrap();
    let device = home.redeem(&issued.ticket, 1);
    let unpair = format!("unpair {device}");
    home.world.lock().gateway.answer(&unpair).unwrap();
    home.settled().await;
    assert_eq!(home.devices("ana").await, (Vec::new(), 0));
    assert_eq!(home.withdrawn(), [issued.name.as_str()]);
}

/// The assistant is an owner's, and no one's to give. So whoever is no owner
/// any more does not have it, and the bridge to it is to forget them.
#[tokio::test(start_paused = true)]
async fn the_assistant_is_an_owners_for_as_long_as_they_are_one() {
    let home = a_home_with_previews().await;
    home.make(setup::ADD_SERVICE, json!({"service": "tinker"}))
        .await;
    let adult = json!({"person": "bo", "minor": false});
    home.make(setup::SET_MINOR, adult).await;
    let (tinker, builder) = ("tinker", "builder");
    for person in ["ana", "bo"] {
        let given = json!({"person": person, "service": tinker});
        assert_eq!(home.refused(setup::GIVE, given).await, "not_owner");
    }
    let services = home.household().await.services;
    let to_give = |name| services.iter().any(|s| s.service == name && s.given);
    assert!(!to_give(tinker) && to_give(builder));
    // What their assistant may do for them is given.
    let given = json!({"person": "bo", "service": builder});
    home.make(setup::GIVE, given).await;

    let mut phone = json!({"person": "bo", "owner": true});
    home.make(setup::SET_OWNER, phone.clone()).await;
    let app = home.paired("bo", "app", 1).await;
    let talks = |home: &Home| {
        let world = home.world.lock();
        world.gateway.may_use(&app).contains("pub-tinker/say")
    };
    assert!(talks(&home));
    assert_eq!(home.world.lock().forget, [""; 0]);
    phone["owner"] = json!(false);
    home.make(setup::SET_OWNER, phone).await;
    assert!(!talks(&home));
    // Nor were they given the previewer. The rest they keep.
    let mut forget = home.world.lock().forget.clone();
    forget.sort();
    assert_eq!(forget, ["pub-preview bo", "pub-tinker bo"]);
}

/// A home where bo was given pub and the builder, and is paired; bo's app.
async fn a_home_where_bo_has_pub() -> (Home, String) {
    let home = a_home_with_previews().await;
    home.make(setup::ADD_SERVICE, json!({"service": "pub"}))
        .await;
    for service in ["pub", "builder"] {
        let given = json!({"person": "bo", "service": service});
        home.make(setup::GIVE, given).await;
    }
    let adult = json!({"person": "bo", "minor": false});
    home.make(setup::SET_MINOR, adult).await;
    let args = json!({"person": "bo", "role": "agent", "agent": "tinker"});
    let issued: Issued = home.ana(setup::PAIR, args).await.unwrap();
    let agent = home.redeem(&issued.ticket, 1);
    home.settled().await;
    (home, agent)
}

/// What was made for whoever lost pub goes from the builder, the depot and
/// the previewer, in that order: none is asked before the one before it has
/// answered, whatever comes between, a restart of setup too.
#[tokio::test(start_paused = true)]
async fn pubs_programs_forget_in_turn() {
    const TURN: [&str; 3] = ["pub-build:app:kuri-pub bo", "pub bo", "pub-preview bo"];
    let (mut home, agent) = a_home_where_bo_has_pub().await;
    let makes = |home: &Home| {
        let world = home.world.lock();
        world
            .gateway
            .may_use(&agent)
            .contains("pub-build:app:kuri-pub/make")
    };
    assert!(makes(&home) && home.world.lock().forget.is_empty());

    home.world.lock().silent_app = Some("pub-build:app:kuri-pub");
    let lost = json!({"person": "bo", "service": "pub"});
    let made: Made = home.ana(setup::TAKE_BACK, lost).await.unwrap();
    assert!(!made.done);
    // Bo was given the builder, and would be known there again.
    assert!(!makes(&home));
    let mut asked = 0;
    for (turn, silent) in [Some("pub"), Some("pub-preview"), None].iter().enumerate() {
        tokio::time::sleep(Duration::from_secs(300)).await;
        {
            let world = home.world.lock();
            let since = &world.forget[asked..];
            assert!(since.len() > 2, "{since:?}");
            // Each time from the first on, to the one that does not answer.
            for (i, app) in since.iter().enumerate() {
                assert_eq!(app, TURN[i % (turn + 1)], "{since:?}");
            }
        }
        let household = home.household().await;
        let [waits] = household.waiting.as_slice() else {
            panic!("{household:?}");
        };
        assert_eq!((waits.service.as_str(), waits.number), ("pub", made.number));
        let (app, _) = TURN[turn].split_once(' ').unwrap();
        let why = waits.why.as_deref().unwrap();
        assert!(why.starts_with(&format!("{app}: ")), "{why}");
        assert_eq!(household.done, made.number - 1);

        let Home { world, setup, dir } = home;
        drop(setup);
        tokio::time::sleep(Duration::from_secs(1)).await;
        {
            let mut world = world.lock();
            world.silent_app = *silent;
            asked = world.forget.len();
        }
        home = Home::start(world, dir, &["pub-build:app:kuri-pub"], Vec::new());
    }
    home.settled().await;
    assert_eq!(home.world.lock().forget[asked..], TURN);
    let household = home.household().await;
    assert_eq!((household.waiting.len(), household.done), (0, made.number));
    assert!(makes(&home), "the builder is still theirs");
}

/// Someone who is removed is forgotten by each once, the three that go
/// together in their order.
#[tokio::test(start_paused = true)]
async fn someone_removed_is_forgotten_by_each_once() {
    let (home, _) = a_home_where_bo_has_pub().await;
    home.make(setup::REMOVE_PERSON, json!({"person": "bo"}))
        .await;
    home.settled().await;
    let asked = home.world.lock().forget.clone();
    let of_drive = |asked: &&String| asked.as_str() == "pub-drive bo";
    assert_eq!(asked.iter().filter(of_drive).count(), 1);
    let others: Vec<&String> = asked.iter().filter(|a| !of_drive(a)).collect();
    let turn = ["pub-build:app:kuri-pub bo", "pub bo", "pub-preview bo"];
    assert_eq!(others, turn);

    // Whoever loses the builder alone is forgotten there alone.
    home.make(setup::ADD_PERSON, json!({"person": "cy"})).await;
    for service in ["pub", "builder"] {
        let given = json!({"person": "cy", "service": service});
        home.make(setup::GIVE, given).await;
    }
    home.world.lock().forget.clear();
    let builder = json!({"person": "cy", "service": "builder"});
    home.make(setup::TAKE_BACK, builder).await;
    assert_eq!(home.world.lock().forget, ["pub-build:app:kuri-pub cy"]);
}

/// A service that cannot forget one person is still asked for the others.
#[tokio::test(start_paused = true)]
async fn one_who_cannot_be_forgotten_keeps_no_one_else_waiting() {
    let home = a_home_with_previews().await;
    home.make(setup::ADD_PERSON, json!({"person": "cy"})).await;
    let given = json!({"person": "cy", "service": "drive"});
    home.make(setup::GIVE, given).await;
    home.world.lock().stuck = Some("bo".into());
    for person in ["bo", "cy"] {
        let drive = json!({"person": person, "service": "drive"});
        let made: Made = home.ana(setup::TAKE_BACK, drive).await.unwrap();
        assert!(!made.done);
    }
    tokio::time::sleep(Duration::from_secs(300)).await;
    let waiting = home.household().await.waiting;
    let waiting: Vec<Option<&str>> = waiting.iter().map(|w| w.person.as_deref()).collect();
    assert_eq!(waiting, [Some("bo")]);
    home.world.lock().stuck = None;
    tokio::time::sleep(Duration::from_secs(300)).await;
    let household = home.household().await;
    assert_eq!(
        (household.waiting.len(), household.done),
        (0, home.newest())
    );
}

/// What the gateway holds as something else than the household does has
/// nothing, whoever's it is.
#[tokio::test(start_paused = true)]
async fn a_device_paired_again_by_hand_is_told_nothing() {
    let home = Home::new().await;
    let args = json!({"person": "ana", "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, args).await.unwrap();
    let device = home.redeem(&issued.ticket, 1);
    let ana = home.told(&device, "ana", "app").await.unwrap();
    assert_eq!(ana, json!({"apps": ["pub-setup"]}));
    let unpair = format!("unpair {device}");
    home.world.lock().gateway.answer(&unpair).unwrap();
    // The next change finds out.
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    assert!(home.told(&device, "ana", "app").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn an_owner_is_shown_the_household() {
    let home = Home::new().await;
    home.make(setup::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    // Under age and no owner, unless said otherwise.
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    home.make(setup::GIVE, json!({"person": "bo", "service": "drive"}))
        .await;
    let phone = json!({"person": "bo", "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, phone).await.unwrap();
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
    let runs = household.services.iter().filter(|s| s.added && s.runs);
    assert_eq!(
        runs.map(|s| s.service.as_str()).collect::<Vec<_>>(),
        ["drive"]
    );
    assert_eq!(household.services.len(), 9);
    assert_eq!(household.trouble, None);

    // Its key may be said in capitals, as the gateway takes it.
    let device = key.to_uppercase();
    home.make(setup::UNPAIR, json!({"device": device})).await;
    assert!(home.household().await.persons[1].devices.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_change_that_waits_says_for_what() {
    let home = Home::new().await;
    home.make(setup::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let drive = json!({"person": "bo", "service": "drive"});
    home.make(setup::GIVE, drive.clone()).await;
    home.world.lock().deaf = true;
    let made: Made = home.ana(setup::TAKE_BACK, drive).await.unwrap();
    assert!(!made.done);
    let household = home.household().await;
    assert_eq!(household.done, made.number - 1);
    let [waits] = household.waiting.as_slice() else {
        panic!("{household:?}");
    };
    let what = (waits.service.as_str(), waits.person.as_deref());
    assert_eq!(what, ("drive", Some("bo")));
    assert_eq!((waits.to, waits.number), (To::Forget, made.number));
    assert_eq!(waits.why.as_deref(), Some("it does not hear"));
    home.world.lock().deaf = false;
    tokio::time::sleep(Duration::from_secs(90)).await;
    let household = home.household().await;
    assert!(household.waiting.is_empty() && household.done == made.number);
}

/// An owner adds pub, and it runs where the files are, behind the gateway.
/// Removed, it is unpaired there before it is stopped, or its key would be
/// lost with it. So it can be added again.
#[tokio::test(start_paused = true)]
async fn a_service_is_started_where_the_files_are() {
    let home = Home::with_files().await;
    let service = json!({"service": "pub"});
    let mut keys = BTreeSet::new();
    for _ in 0..2 {
        assert!(!home.service("pub").await.added);
        home.make(setup::ADD_SERVICE, service.clone()).await;
        let runs = home.service("pub").await;
        assert!(runs.added && runs.runs && runs.why.is_none());
        let key = home.key("depot").expect("it is paired");
        assert_eq!(
            home.world.lock().gateway.holds("pub"),
            Some(key.as_str()),
            "it can be reached"
        );

        home.world.lock().asked.clear();
        home.make(setup::REMOVE_SERVICE, service.clone()).await;
        let asked = home.world.lock().asked.clone();
        let when = |line: &str| asked.iter().position(|asked| asked == line);
        let (unpaired, stopped) = (when(&format!("unpair {key}")), when("stop depot"));
        assert!(unpaired.is_some() && unpaired < stopped, "{asked:?}");
        assert_eq!(home.key("depot"), None);
        assert!(home.world.lock().gateway.back_ends().is_empty());
        let gone = home.service("pub").await;
        assert!(!gone.added && !gone.runs && gone.why.is_none());
        assert!(keys.insert(key), "each pairing has a key of its own");
    }
    // The drive runs there too, and is started by hand in this home.
    home.make(setup::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    assert!(home.service("drive").await.runs && home.key("depot").is_none());
}

/// The owner is told why, in the service's words, and there is nothing left
/// of it: no service in the log, and no ticket anyone could redeem.
#[tokio::test(start_paused = true)]
async fn a_service_that_cannot_start_is_not_added() {
    let home = Home::with_files().await;
    let service = json!({"service": "pub"});
    let why = "/srv/pub/mods: no such folder";
    home.world.lock().program.cannot("depot", Some(why));
    let before = Instant::now();
    let refused = home.ana::<Made>(setup::ADD_SERVICE, service.clone()).await;
    assert_eq!(refused.unwrap_err(), format!("not_started: {why}"));
    assert!(before.elapsed() < Duration::from_secs(5));
    home.settled().await;
    let household = home.household().await;
    assert_eq!(household.done, household.number);
    assert!(household.waiting.is_empty() && !home.service("pub").await.added);
    let withdrawn = home.asked("withdraw ");
    assert_eq!((withdrawn.len(), home.asked("start ").len()), (1, 1));

    // It is not asked for by anyone any more, and not tried again.
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(home.asked("start ").len(), 1);
    home.world.lock().program.cannot("depot", None);
    home.make(setup::ADD_SERVICE, service).await;
    assert!(home.service("pub").await.runs);
}

/// A machine that is off keeps the change waiting, and nothing else: not even
/// whoever asks for the next change, who would wait for it to be done.
#[tokio::test(start_paused = true)]
async fn a_machine_that_is_off_is_waited_for() {
    let home = Home::with_files().await;
    home.make(setup::ADD_SERVICE, json!({"service": "drive"}))
        .await;
    home.world.lock().off = true;
    let start = Instant::now();
    let service = json!({"service": "pub"});
    let made: Made = home.ana(setup::ADD_SERVICE, service).await.unwrap();
    assert!(!made.done);
    let household = home.household().await;
    let [waits] = household.waiting.as_slice() else {
        panic!("{household:?}");
    };
    assert_eq!((waits.service.as_str(), waits.to), ("pub", To::Start));
    assert_eq!((waits.number, &waits.person), (made.number, &None));
    assert!(waits.why.as_deref().unwrap().contains("the machine is off"));
    let pub_ = home.service("pub").await;
    assert!(pub_.added && !pub_.runs && pub_.why == waits.why);

    for (method, args) in [
        (setup::ADD_PERSON, json!({"person": "bo"})),
        (setup::GIVE, json!({"person": "bo", "service": "drive"})),
    ] {
        let made: Made = home.ana(method, args).await.unwrap();
        assert!(!made.done, "not before what is older");
    }
    let phone = json!({"person": "bo", "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, phone).await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    let phone = home.redeem(&issued.ticket, 1);
    home.settled().await;
    let may_use = home.world.lock().gateway.may_use(&phone).clone();
    assert!(may_use.contains("pub-drive/list"));

    // It is on again, however long that took.
    tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    home.world.lock().off = false;
    tokio::time::sleep(Duration::from_secs(70)).await;
    let household = home.household().await;
    assert!(household.waiting.is_empty() && household.done == household.number);
    assert!(home.service("pub").await.runs);
}

/// One that pairs and then ends is started again and again by the program
/// there. The owner is not kept for ever, and is shown what it says.
#[tokio::test(start_paused = true)]
async fn a_service_that_does_not_stay_up_is_not_said_to_run() {
    let home = Home::with_files().await;
    let why = "the store cannot be read";
    home.world.lock().program.ends("depot", Some(why));
    let start = Instant::now();
    let service = json!({"service": "pub"});
    let made: Made = home.ana(setup::ADD_SERVICE, service).await.unwrap();
    assert!(!made.done && start.elapsed() < Duration::from_secs(70));
    let item = home.service("pub").await;
    assert_eq!((item.added, item.runs), (true, false));
    assert_eq!(item.why.as_deref(), Some(why));
    assert_eq!(home.asked("start ").len(), 1, "it is paired");
    home.world.lock().program.ends("depot", None);
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert!(home.service("pub").await.runs);
    assert_eq!(home.household().await.done, made.number);

    // Long after, with no change to wait for it.
    home.world.lock().program.ends("depot", Some(why));
    tokio::time::sleep(Duration::from_secs(70)).await;
    let item = home.service("pub").await;
    assert_eq!((item.runs, item.why.as_deref()), (false, Some(why)));
    let household = home.household().await;
    assert!(household.waiting.is_empty() && household.done == household.number);
}

/// A pairing that is gone on either side is made anew, and the old key goes.
#[tokio::test(start_paused = true)]
async fn a_service_that_lost_its_pairing_is_paired_again() {
    let home = Home::with_files().await;
    home.make(setup::ADD_SERVICE, json!({"service": "pub"}))
        .await;
    let first = home.key("depot").unwrap();
    // That machine was set up afresh, say.
    home.world.lock().program.stop("depot").unwrap();
    tokio::time::sleep(Duration::from_secs(70)).await;
    let second = home.key("depot").unwrap();
    assert_ne!(first, second);
    let only = |key: &str| {
        let world = home.world.lock();
        *world.gateway.back_ends() == [key.to_owned()].into()
            && world.gateway.holds("pub") == Some(key)
    };
    assert!(only(&second));
    // Or someone unpaired it at the gateway.
    let unpair = format!("unpair {second}");
    home.world.lock().gateway.answer(&unpair).unwrap();
    tokio::time::sleep(Duration::from_secs(70)).await;
    let third = home.key("depot").unwrap();
    assert!(only(&third) && third != second);
    assert!(home.service("pub").await.runs);
}

/// If the answer to a start is lost, and what was started too, the gateway
/// alone can say which key it had. Left there, that would hold pub for ever.
#[tokio::test(start_paused = true)]
async fn a_service_that_was_lost_as_it_started_leaves_nothing() {
    let home = Home::with_files().await;
    home.world.lock().loses = true;
    let service = json!({"service": "pub"});
    let made: Made = home.ana(setup::ADD_SERVICE, service).await.unwrap();
    assert!(made.done, "it was tried again while ana waited");
    let key = home.key("depot").unwrap();
    let world = home.world.lock();
    assert_eq!(*world.gateway.back_ends(), [key.clone()].into());
    assert_eq!(world.gateway.holds("pub"), Some(key.as_str()));
}

/// The name of a ticket is on disk before the ticket is given away, or setup
/// would not know of it after a crash.
#[tokio::test(start_paused = true)]
async fn nothing_is_started_that_could_not_be_kept() {
    let home = Home::with_files().await;
    let kept = home.dir.path().with_extension("away");
    std::fs::rename(home.dir.path(), &kept).unwrap();
    let service = json!({"service": "pub"});
    let made: Made = home.ana(setup::ADD_SERVICE, service).await.unwrap();
    assert!(!made.done && home.asked("start ").is_empty());
    assert!(home.household().await.trouble.unwrap().contains("on disk"));
    std::fs::rename(&kept, home.dir.path()).unwrap();
    tokio::time::sleep(Duration::from_secs(70)).await;
    let household = home.household().await;
    assert_eq!((household.done, household.trouble), (made.number, None));
    assert!(home.service("pub").await.runs);
}

/// What someone runs through that program by hand, and no owner added, is not
/// setup's to stop.
#[tokio::test(start_paused = true)]
async fn what_no_one_added_is_left_alone() {
    let home = Home::with_files().await;
    {
        let mut world = home.world.lock();
        let ticket = world.gateway.answer("pair back-end").unwrap();
        let ticket = ticket.trim().parse::<Ticket>().unwrap().id();
        let Inner {
            program, gateway, ..
        } = &mut *world;
        assert!(program.start(gateway, "depot", &ticket).unwrap().paired);
    }
    let key = home.key("depot");
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert!(key.is_some() && home.key("depot") == key);
    // Added, it is what runs already.
    home.make(setup::ADD_SERVICE, json!({"service": "pub"}))
        .await;
    assert_eq!(home.key("depot"), key);
    assert!(home.service("pub").await.runs && home.asked("start ").is_empty());
}

/// Which key a service has, the program there says. It cannot have another
/// service of the home's unpaired by that, nor anyone's phone.
#[tokio::test(start_paused = true)]
async fn that_program_has_no_one_else_unpaired() {
    let home = Home::with_files().await;
    let service = json!({"service": "pub"});
    home.make(setup::ADD_SERVICE, service.clone()).await;
    let phone = home.paired("ana", "app", 1).await;
    // Chat, which someone paired by hand.
    let chat = NodeKey::from_bytes(&[50; 32]).public().to_string();
    {
        let mut world = home.world.lock();
        let ticket = world.gateway.answer("pair back-end").unwrap();
        let ticket = ticket.trim().parse::<Ticket>().unwrap().id();
        assert!(
            world
                .gateway
                .redeem_back_end(&ticket, &chat, Instant::now())
        );
        assert!(world.gateway.serve(&chat, "chat"));
    }
    let first = home.key("depot").unwrap();
    home.world.lock().program.says("depot", Some(&phone));
    home.make(setup::REMOVE_SERVICE, service.clone()).await;
    assert_eq!(home.asked("unpair "), [format!("unpair {first}")]);

    home.world.lock().program.says("depot", None);
    home.make(setup::ADD_SERVICE, service.clone()).await;
    let second = home.key("depot").unwrap();
    home.world.lock().program.says("depot", Some(&chat));
    let made: Made = home.ana(setup::REMOVE_SERVICE, service).await.unwrap();
    assert!(!made.done);
    let household = home.household().await;
    let [waits] = household.waiting.as_slice() else {
        panic!("{household:?}");
    };
    assert_eq!((waits.to, waits.number), (To::Stop, made.number));
    assert!(waits.why.as_deref().unwrap().contains("serves chat"));
    let unpaired = [first, second].map(|key| format!("unpair {key}"));
    assert_eq!(home.asked("unpair "), unpaired);
    let world = home.world.lock();
    assert!(world.gateway.back_ends().contains(&chat));
    assert!(world.gateway.devices().contains_key(&phone));
}

/// Another back end that serves pub, started by hand before setup did that,
/// keeps the app at the gateway. The new one is not said to run.
#[tokio::test(start_paused = true)]
async fn a_service_someone_runs_by_hand_is_in_the_way() {
    let home = Home::with_files().await;
    let by_hand = NodeKey::from_bytes(&[50; 32]).public().to_string();
    {
        let mut world = home.world.lock();
        let ticket = world.gateway.answer("pair back-end").unwrap();
        let ticket = ticket.trim().parse::<Ticket>().unwrap().id();
        assert!(
            world
                .gateway
                .redeem_back_end(&ticket, &by_hand, Instant::now())
        );
        assert!(world.gateway.serve(&by_hand, "pub"));
    }
    let service = json!({"service": "pub"});
    let made: Made = home.ana(setup::ADD_SERVICE, service).await.unwrap();
    assert!(!made.done);
    let item = home.service("pub").await;
    assert!(!item.runs && item.why.unwrap().contains(&by_hand));
    assert!(
        home.asked("unpair ").is_empty(),
        "it is not setup's to stop"
    );
    let unpair = format!("unpair {by_hand}");
    {
        let mut world = home.world.lock();
        world.gateway.answer(&unpair).unwrap();
        let key = world.program.services()[0].key.clone().unwrap();
        assert!(world.gateway.serve(&key, "pub"), "it tries again by itself");
    }
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert!(home.service("pub").await.runs);
}

/// A home without that program has its services started by hand, as before.
#[tokio::test(start_paused = true)]
async fn a_home_without_that_program_asks_nothing_of_it() {
    let home = Home::new().await;
    home.world.lock().program = Program::of([("depot", "pub")]);
    home.make(setup::ADD_SERVICE, json!({"service": "pub"}))
        .await;
    assert!(home.service("pub").await.runs);
    home.make(setup::REMOVE_SERVICE, json!({"service": "pub"}))
        .await;
    tokio::time::sleep(Duration::from_secs(300)).await;
    for line in ["pair back-end", "start ", "stop "] {
        assert!(home.asked(line).is_empty(), "{line}");
    }
}

/// The claims are of the moment a request was made. What the household says
/// when its turn comes counts.
#[tokio::test(start_paused = true)]
async fn who_is_no_owner_any_more_changes_nothing() {
    let home = Home::new().await;
    let bo = json!({"person": "bo", "minor": false, "owner": true});
    home.make(setup::ADD_PERSON, bo).await;
    let owner = json!({"person": "bo", "owner": false});
    home.make(setup::SET_OWNER, owner).await;
    home.make(setup::ADD_PERSON, json!({"person": "dee"})).await;
    let before = home.newest();
    for (method, args) in [
        (setup::ADD_PERSON, json!({"person": "cy"})),
        (setup::SET_OWNER, json!({"person": "bo", "owner": true})),
        (setup::PAIR, json!({"person": "bo", "role": "app"})),
        // Nor are they told what anyone is.
        (setup::ADD_AGENT, json!({"person": "dee", "agent": "x"})),
        (
            setup::PAIR,
            json!({"person": "dee", "role": "agent", "agent": "x"}),
        ),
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
    home.make(setup::ADD_PERSON, json!({"person": "bo", "minor": false}))
        .await;
    let page = json!({"person": "bo", "role": "setup"});
    assert_eq!(home.refused(setup::PAIR, page.clone()).await, "not_owner");
    // As an owner bo may have one. A ticket not redeemed goes first when bo
    // stops being one.
    home.make(setup::SET_OWNER, json!({"person": "bo", "owner": true}))
        .await;
    let issued: Issued = home.ana(setup::PAIR, page).await.unwrap();
    home.make(setup::SET_OWNER, json!({"person": "bo", "owner": false}))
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
    let issued: Issued = home.ana(setup::PAIR, page).await.unwrap();
    let owner = json!({"person": "ana", "owner": false});
    assert_eq!(home.refused(setup::SET_OWNER, owner).await, "last_owner");
    assert_eq!(home.withdrawn(), [""; 0]);
    home.settled().await;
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
        let _ = home.ana::<Issued>(setup::PAIR, args).await;
        let asked = home.asked("pair ").pop().unwrap();
        assert!(asked.contains(&format!("--origin {opens} ")), "{asked}");
    }
    let page = json!({"person": "ana", "role": "setup"});
    let issued: Issued = home.ana(setup::PAIR, page).await.unwrap();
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
        assert_eq!(home.refused(setup::PAIR, args).await, "bad_name");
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
        assert_eq!(home.refused(setup::PAIR, args).await, "bad_name");
    }
    let nobody = json!({"person": "bo", "role": "app"});
    assert_eq!(home.refused(setup::PAIR, nobody).await, "not_found");
    let other = json!({"service": "dive"});
    assert_eq!(home.refused(setup::ADD_SERVICE, other).await, "not_found");
    let key = json!({"device": "not a key"});
    assert_eq!(home.refused(setup::UNPAIR, key).await, "bad_name");
    // The first is a name to the log. It is not written there, since setup
    // could not take it in again.
    let newest = home.newest();
    for person in [
        "--all-apps",
        "bo --all-apps",
        "bo=owner",
        "bo\ncy",
        "Bo",
        "",
    ] {
        let named = json!({"person": person});
        for method in [setup::ADD_PERSON, setup::REMOVE_PERSON] {
            let code = home.refused(method, named.clone()).await;
            assert_eq!(code, "bad_name", "{method} {person:?}");
        }
    }
    assert_eq!(home.newest(), newest);
    assert!(home.asked("pair ").is_empty());
    assert_eq!(home.household().await.number, newest);
}

/// An argument setup does not know may be a condition of the caller's. So
/// nothing is done that was asked with one, whatever the method.
#[tokio::test(start_paused = true)]
async fn an_argument_setup_does_not_know_is_refused() {
    let home = a_home_with_previews().await;
    let phone = home.paired("ana", "app", 1).await;
    let caller = || {
        let mut caller = owners("ana", "app");
        caller.origin = Origin::Peer(phone.parse().unwrap());
        caller
    };
    let (newest, asked) = (home.newest(), home.asked(""));
    for method in access::PUB_SETUP.iter().map(|m| m.name) {
        let args = json!({"only_if": "nobody was added"});
        let refused = home.call::<Value>(caller(), method, args.clone()).await;
        let refused = refused.unwrap_err();
        assert!(refused.starts_with("bad_name: "), "{method}: {refused}");
        assert!(refused.contains("`only_if`"), "{method}: {refused}");
        // From this machine too, but for what only a device asks.
        if ![setup::APPS, setup::LOOK_TICKET].contains(&method) {
            let refused = home.setup.answer(None, method, args).await.unwrap_err();
            assert!(refused.to_string().contains("`only_if`"), "{refused}");
        }
    }
    assert_eq!((home.newest(), home.asked("")), (newest, asked));
    // Without any, `null` does as well as an empty map.
    for args in [json!(null), json!({})] {
        for method in [setup::HOUSEHOLD, setup::APPS, setup::LOOK_TICKET] {
            let answered = home.call::<Value>(caller(), method, args.clone()).await;
            assert!(answered.is_ok(), "{method} {args}: {answered:?}");
        }
        let answered = home.setup.answer(None, setup::HOUSEHOLD, args).await;
        assert!(answered.is_ok(), "{answered:?}");
    }
}

/// A phone that has just redeemed a ticket and is unpaired before setup
/// heard of it does not come back.
#[tokio::test(start_paused = true)]
async fn an_unpaired_device_stays_unpaired() {
    let home = Home::new().await;
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let phone = |person: &str| json!({"person": person, "role": "app"});
    let issued: Issued = home.ana(setup::PAIR, phone("bo")).await.unwrap();
    let device = home.redeem(&issued.ticket, 2);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let issued: Issued = home.ana(setup::PAIR, phone("ana")).await.unwrap();
    home.redeem(&issued.ticket, 2);
    home.make(setup::UNPAIR, json!({"device": device})).await;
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
    home.make(setup::ADD_PERSON, bo.clone()).await;
    // Nor were those that would have shown it at once.
    home.world.lock().writes = Writes::Unheard;
    home.world.lock().unread = 3;
    home.make(setup::ADD_PERSON, json!({"person": "dee"})).await;
    // Its disk is full: nothing was changed, and that is said.
    home.world.lock().writes = Writes::Full;
    let cy = json!({"person": "cy"});
    assert_eq!(home.refused(setup::ADD_PERSON, cy.clone()).await, "storage");
    // Not answered at all, it may arrive yet.
    home.world.lock().writes = Writes::Unanswered;
    let refused = home.refused(setup::ADD_PERSON, cy.clone()).await;
    assert_eq!(refused, "unanswered");
    // Nor is a ticket left that could still be redeemed.
    let phone = json!({"person": "bo", "role": "app"});
    assert_eq!(home.refused(setup::PAIR, phone).await, "unanswered");
    let last = home.asked("withdraw ").pop();
    let name = last.expect("withdrawn").replace("withdraw", "ticket");
    assert_eq!(home.world.lock().gateway.answer(&name).unwrap(), "gone\n");
    home.world.lock().writes = Writes::Well;
    home.make(setup::ADD_PERSON, cy).await;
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
    let none = local::ask(state, setup::HOUSEHOLD, json!({})).await;
    assert!(none.unwrap_err().contains("no setup runs"));
    // One left by a setup that was stopped short is in no one's way.
    drop(local::listen(state).unwrap());
    let listener = local::listen(state).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(state.join(local::CONTROL)).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    tokio::spawn(local::serve(listener, home.setup.clone()));
    let bo = json!({"person": "bo"});
    let made = local::ask(state, setup::ADD_PERSON, bo.clone()).await;
    assert_eq!(made.unwrap(), json!({"number": 2, "done": true}));
    let again = local::ask(state, setup::ADD_PERSON, bo).await;
    assert!(again.unwrap_err().starts_with("name_used: "));
    let household = local::ask(state, setup::HOUSEHOLD, json!({})).await;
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

/// What the drive and the library were asked that begins with `start`, with
/// what the gateway was told in between, if that gave the drive to a device.
fn of_folders(home: &Home) -> Vec<String> {
    let world = home.world.lock();
    let asked = world.asked.iter().filter_map(|line| {
        let gives = line.starts_with("scope ") && line.contains("pub-drive/");
        let folders = ["library_folders", "meets_place", "add_library"];
        match folders.iter().any(|asks| line.starts_with(asks)) {
            true => Some(line.trim_end().to_owned()),
            false => gives.then(|| "the drive is given".to_owned()),
        }
    });
    asked.collect()
}

impl Home {
    /// Whether the device `key` may use `app`.
    fn may_use(&self, key: &str, app: &str) -> bool {
        let world = self.world.lock();
        let mut rules = world.gateway.may_use(key).iter();
        rules.any(|rule| rule.split_once('/').is_some_and(|(of, _)| of == app))
    }

    /// The folders the drive keeps out for the library.
    fn kept_out(&self) -> Option<Vec<String>> {
        let told = self.world.lock().shelves.told.clone();
        told.map(|told| told.into_iter().collect())
    }

    /// Long enough for setup to tell the drive again, whatever has failed.
    async fn a_while(&self) {
        tokio::time::sleep(Duration::from_secs(130)).await;
    }

    /// The home runs `service` no more.
    async fn remove(&self, service: &str) {
        let service = json!({"service": service});
        let made: Result<Made, _> = self.ana(setup::REMOVE_SERVICE, service).await;
        made.unwrap();
    }

    async fn add(&self, service: &str) -> Made {
        let service = json!({"service": service});
        self.ana(setup::ADD_SERVICE, service).await.unwrap()
    }

    /// The library is asked to make `name` of `folder`.
    async fn library(&self, name: &str, folder: &str) -> Result<LibraryFolders, String> {
        let new = json!({"name": name, "folder": folder});
        let made = self.ana(setup::ADD_LIBRARY, new);
        let made = tokio::time::timeout(Duration::from_secs(300), made).await;
        made.expect("whoever asks is answered")
    }
}

/// A home with no library has none of its folders, and its drive is told so.
/// No device may use it before that, however long it takes.
#[tokio::test(start_paused = true)]
async fn no_one_uses_a_drive_that_was_not_told_the_librarys_folders() {
    let home = Home::new().await;
    let phone = home.paired("ana", "app", 1).await;
    home.world.lock().drive_off = true;
    let made = home.add("drive").await;
    assert!(!made.done);
    for wait in [0, 60 * 60] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        assert!(!home.may_use(&phone, "pub-drive"));
        let household = home.household().await;
        let [waits] = household.waiting.as_slice() else {
            panic!("{household:?}");
        };
        assert_eq!((waits.service.as_str(), waits.to), ("drive", To::Start));
        assert_eq!((waits.number, &waits.person), (made.number, &None));
        assert_eq!(
            waits.why.as_deref(),
            Some("the drive: no answer: it is off")
        );
        let drive = home.service("drive").await;
        assert!(drive.added && !drive.runs && drive.why == waits.why);
    }
    let apps = home.told(&phone, "ana", "app").await.unwrap();
    assert_eq!(apps, json!({"apps": ["pub-setup"]}));
    // Nothing else waits for that, but the library.
    assert_eq!(home.household().await.done, made.number - 1);
    home.add("pub").await;
    assert!(home.may_use(&phone, "pub"));
    home.add("library").await;
    assert!(!home.may_use(&phone, "pub-library"));
    home.remove("library").await;

    home.world.lock().drive_off = false;
    home.a_while().await;
    assert!(home.may_use(&phone, "pub-drive"));
    let first = &of_folders(&home)[..2];
    assert_eq!(first, ["library_folders", "the drive is given"]);
    let done = async || {
        let household = home.household().await;
        assert_eq!(
            (household.done, household.waiting),
            (household.number, vec![])
        );
    };
    done().await;
    let drive = home.service("drive").await;
    assert!(drive.runs && drive.why.is_none());

    // Whoever uses it goes on, and a library that came and went is not
    // waited for.
    home.world.lock().drive_off = true;
    assert!(!home.add("library").await.done);
    assert!(home.may_use(&phone, "pub-drive") && !home.may_use(&phone, "pub-library"));
    home.remove("library").await;
    done().await;
}

/// The drive may be started again by hand, having lost what it kept, and a
/// library deleted in its own server. Setup asks and tells again by itself,
/// and at its own start. Whoever uses the drive goes on using it.
#[tokio::test(start_paused = true)]
async fn a_drive_is_told_again_and_again() {
    let mut home = Home::new().await;
    {
        let mut world = home.world.lock();
        let books = [("Novels", "/books/novels"), ("Comics", "/books/comics")];
        let books = books.map(|(name, at)| (name.to_owned(), at.to_owned()));
        world.shelves.libraries = books.into();
    }
    let both = ["/books/comics", "/books/novels"].map(str::to_owned);
    let phone = home.paired("ana", "app", 1).await;
    assert!(home.add("library").await.done, "there is no drive to tell");
    assert!(of_folders(&home).is_empty());
    assert!(home.add("drive").await.done);
    assert_eq!(home.kept_out().unwrap(), both);

    home.world.lock().shelves.told = None;
    home.a_while().await;
    assert_eq!(home.kept_out().unwrap(), both);

    // While the library does not answer, it has what it had.
    home.world.lock().library_off = true;
    home.world.lock().shelves.told = None;
    home.a_while().await;
    assert_eq!(home.kept_out().unwrap(), both);
    home.world.lock().library_off = false;
    home.world.lock().shelves.libraries.remove("Comics");
    home.a_while().await;
    assert_eq!(home.kept_out().unwrap(), both[1..]);

    home.world.lock().shelves.told = None;
    home.world.lock().asked.clear();
    let Home { world, setup, dir } = home;
    drop(setup);
    tokio::time::sleep(Duration::from_secs(1)).await;
    home = Home::start(world, dir, &["pub-build:app:kuri-pub"], Vec::new());
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(home.kept_out().unwrap(), both[1..]);
    let told = home.asked("library_folders ");
    assert_eq!(told, ["library_folders /books/novels"]);
    assert!(home.may_use(&phone, "pub-drive"));
}

/// An owner reads what the library needs, with or without a drive, until it
/// needs nothing. One that does not answer does not run, as far as setup knows,
/// and whoever uses it goes on.
#[tokio::test(start_paused = true)]
async fn an_owner_reads_what_the_library_needs() {
    let home = Home::new().await;
    let phone = home.paired("ana", "app", 1).await;
    assert_eq!(home.service("library").await.needs, None);
    assert!(home.add("library").await.done);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let library = home.service("library").await;
    assert_eq!(library.needs.unwrap().what, Needed::Library);
    assert!(library.runs && library.why.is_none());
    assert!(home.service("chat").await.needs.is_none());

    // It is asked again as soon as it has made one, and not a minute later.
    home.library("Novels", "/books/novels").await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let library = home.service("library").await;
    assert!(library.runs && library.needs.is_none() && library.why.is_none());

    home.world.lock().library_off = true;
    home.a_while().await;
    let library = home.service("library").await;
    assert!(!library.runs && library.needs.is_none());
    assert!(library.why.unwrap().starts_with("no answer"));
    assert!(home.may_use(&phone, "pub-library"));
    assert!(home.household().await.waiting.is_empty());

    // One the home does not have is not asked, and what it said is of the one
    // the home had, and not of the next.
    home.remove("library").await;
    let library = home.service("library").await;
    assert!(!library.added && library.why.is_none());
    {
        let mut world = home.world.lock();
        (world.library_off, world.thinks) = (false, Duration::from_secs(5));
        world.asked.clear();
    }
    home.a_while().await;
    assert!(home.asked("check").is_empty());
    home.add("library").await;
    let library = home.service("library").await;
    assert!(library.runs && library.why.is_none());

    // Nor is what it was asked before it was removed.
    home.world.lock().shelves.libraries.clear();
    home.a_while().await;
    assert!(home.service("library").await.needs.is_some());
    home.world.lock().asked.clear();
    while home.asked("check").is_empty() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    home.remove("library").await;
    let novels = ("Novels".to_owned(), "/books/novels".to_owned());
    home.world.lock().shelves.libraries.extend([novels]);
    home.add("library").await;
    tokio::time::sleep(Duration::from_millis(5500)).await;
    assert_eq!(home.service("library").await.needs, None);
    home.world.lock().thinks = Duration::ZERO;

    // One of before setup asked says nothing, and is no worse for it.
    home.world.lock().older = true;
    home.a_while().await;
    let library = home.service("library").await;
    assert!(library.runs && library.why.is_none() && library.needs.is_none());
}

/// Why no one may use the drive yet is said, whichever of the two it waits
/// for. A library that is not set up has no folders. One that does not answer
/// may have some.
#[tokio::test(start_paused = true)]
async fn a_drive_waits_to_hear_from_the_library() {
    let home = Home::new().await;
    home.world.lock().shelves.fresh = true;
    home.add("library").await;
    assert!(home.add("drive").await.done);
    assert_eq!(home.kept_out(), Some(vec![]));

    let home = Home::new().await;
    home.world.lock().library_off = true;
    home.add("library").await;
    assert!(!home.add("drive").await.done);
    let why = home.service("drive").await.why;
    assert_eq!(why.as_deref(), Some("the library: no answer: it is off"));
    assert_eq!(home.kept_out(), None);
    // Without it there is none to wait for.
    home.remove("library").await;
    home.a_while().await;
    assert_eq!(home.kept_out(), Some(vec![]));
    assert!(home.service("drive").await.runs);

    // What it said is not of the one that is added later.
    home.world.lock().library_off = false;
    home.add("library").await;
    home.library("Novels", "/books/novels").await.unwrap();
    home.remove("library").await;
    home.world.lock().library_off = true;
    assert!(!home.add("library").await.done);
    let library = home.service("library").await;
    assert_eq!((library.runs, library.why), (false, why));
}

/// A library that is removed leaves its folders free to be shared. If one is
/// by the time it is added again, no one reads it before that place is gone.
/// The drive goes on as it is.
#[tokio::test(start_paused = true)]
async fn a_library_that_comes_back_does_not_meet_a_place() {
    let home = Home::new().await;
    let phone = home.paired("ana", "app", 1).await;
    home.add("library").await;
    home.add("drive").await;
    home.library("Novels", "/books/novels").await.unwrap();
    assert!(home.may_use(&phone, "pub-library"));
    home.remove("library").await;
    home.a_while().await;
    assert_eq!(home.kept_out(), Some(vec![]));

    let books = ("Books".to_owned(), "/books".to_owned());
    home.world.lock().shelves.places = [books].into();
    assert!(!home.add("library").await.done);
    home.a_while().await;
    assert!(!home.may_use(&phone, "pub-library") && home.may_use(&phone, "pub-drive"));
    let why = "the drive: not_apart: /books/novels meets the place Books";
    let household = home.household().await;
    let waits = &household.waiting;
    assert_eq!((waits.len(), waits[0].service.as_str()), (1, "library"));
    let library = home.service("library").await;
    assert_eq!((library.runs, library.why.as_deref()), (false, Some(why)));
    let drive = home.service("drive").await;
    assert_eq!((drive.runs, drive.why.as_deref()), (true, Some(why)));

    home.world.lock().shelves.places.clear();
    home.a_while().await;
    assert!(home.may_use(&phone, "pub-library"));
    assert_eq!(home.kept_out(), Some(vec!["/books/novels".to_owned()]));
    let household = home.household().await;
    assert!(household.waiting.is_empty() && household.services.iter().all(|s| s.why.is_none()));
}

/// The drive is asked first and told before the library is, so that no place
/// can come in between. What is refused is not kept out for long.
#[tokio::test(start_paused = true)]
async fn a_folder_is_the_librarys_once_the_drive_keeps_it_out() {
    let home = Home::new().await;
    home.add("library").await;
    home.add("drive").await;
    home.world.lock().asked.clear();
    let made = home.library("Novels", "/books/novels").await.unwrap();
    assert_eq!(
        (made.name.as_str(), &*made.folders),
        ("Novels", &["/books/novels".to_owned()][..])
    );
    assert_eq!(
        of_folders(&home)[..4],
        [
            "library_folders",
            "meets_place /books/novels",
            "library_folders /books/novels",
            "add_library /books/novels",
        ]
    );
    // It has it from then on, though it may not say so any more.
    home.world.lock().library_off = true;
    home.a_while().await;
    assert_eq!(home.kept_out(), Some(vec!["/books/novels".to_owned()]));
    assert_eq!(home.asked("add_library").len(), 1);
    home.world.lock().library_off = false;

    let film = ("Films".to_owned(), "/films/old".to_owned());
    let mine = ("Mine".to_owned(), "/films/new".to_owned());
    home.world.lock().shelves.places = [film, mine].into();
    let refused = home.library("Films", "/films").await.unwrap_err();
    assert_eq!(
        refused,
        "not_apart: /films is, holds or is inside a folder the drive shares, as \"Films\" and \
         \"Mine\": it can be the library's once that is no longer shared"
    );
    assert_eq!(
        home.asked("add_library").len(),
        1,
        "the library is not asked"
    );
    // Refused by the library, after the drive was told.
    home.world.lock().older = true;
    let refused = home.library("Films", "/more").await.unwrap_err();
    let why = "the library: no_such_method: add_library; this changed nothing";
    assert_eq!(refused, format!("not_ready: {why}"));
    home.world.lock().older = false;
    let refused = home.library("Novels", "/books/other").await.unwrap_err();
    assert_eq!(refused, "conflict: another has the name");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(home.kept_out(), Some(vec!["/books/novels".to_owned()]));
}

/// What the drive answers about a home without the library says nothing of one
/// that has it since. Until it was told again, no one uses the library.
#[tokio::test(start_paused = true)]
async fn a_library_added_while_the_drive_is_told_waits_until_it_is_told_again() {
    let home = Home::new().await;
    let phone = home.paired("ana", "app", 1).await;
    let novels = "/books/novels".to_owned();
    home.world.lock().shelves.libraries = [("Novels".into(), novels.clone())].into();
    home.add("drive").await;
    home.world.lock().asked.clear();
    home.world.lock().slow = true;
    let told = async || {
        while home.asked("library_folders").is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(300), told());
    told.await.expect("it is told every minute");
    let uses = || home.may_use(&phone, "pub-library");
    let kept_out = async {
        for _ in 0..200 {
            let kept_out = home.kept_out().unwrap();
            assert!(!uses() || kept_out == [novels.clone()], "{kept_out:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::join!(home.add("library"), kept_out);
    assert!(uses());
}

/// While the gateway does not answer, devices may still use a library that was
/// removed, so the drive goes on keeping its folders out.
#[tokio::test(start_paused = true)]
async fn a_librarys_folders_are_free_once_no_device_can_use_it() {
    let home = Home::new().await;
    let phone = home.paired("ana", "app", 1).await;
    home.add("library").await;
    home.add("drive").await;
    home.library("Novels", "/books/novels").await.unwrap();
    let novels = Some(vec!["/books/novels".to_owned()]);
    home.world.lock().gone = true;
    home.remove("library").await;
    home.a_while().await;
    assert!(home.may_use(&phone, "pub-library"));
    assert_eq!(home.kept_out(), novels);
    home.world.lock().gone = false;
    home.a_while().await;
    assert!(!home.may_use(&phone, "pub-library"));
    assert_eq!(home.kept_out(), Some(vec![]));
}

/// The library was not asked for its folders since it made this one, and the
/// drive keeps it out all the same.
#[tokio::test(start_paused = true)]
async fn a_library_that_went_away_has_what_it_made_last() {
    let home = Home::new().await;
    home.add("library").await;
    home.add("drive").await;
    home.world.lock().leaves = true;
    home.library("Novels", "/books/novels").await.unwrap();
    home.world.lock().asked.clear();
    home.a_while().await;
    assert!(home.asked("library_folders").len() > 1, "it is told again");
    assert_eq!(home.kept_out(), Some(vec!["/books/novels".to_owned()]));
}

/// Nothing is asked of the library that the drive does not know of, and an
/// owner is told that nothing was made.
#[tokio::test(start_paused = true)]
async fn no_library_is_made_behind_the_drives_back() {
    let home = Home::new().await;
    let refused = home.library("Novels", "/books").await.unwrap_err();
    assert_eq!(refused, "not_found: this home does not run the library");
    home.add("library").await;
    home.add("drive").await;
    home.world.lock().drive_off = true;
    let refused = home.library("Novels", "/books").await.unwrap_err();
    let why = "the drive: no answer: it is off; this changed nothing";
    assert_eq!(refused, format!("not_ready: {why}"));
    home.world.lock().drive_off = false;
    home.a_while().await;
    assert!(home.asked("add_library").is_empty());
    assert_eq!(home.kept_out(), Some(vec![]));
    // Nor anything that setup could not keep: it might be lost, half made.
    let state = home.dir.path().join("household.json.next");
    std::fs::create_dir(&state).unwrap();
    let refused = home.library("Novels", "/books").await.unwrap_err();
    assert!(refused.starts_with("storage: "), "{refused}");
    assert!(refused.ends_with("; this changed nothing"), "{refused}");
    std::fs::remove_dir(&state).unwrap();
    home.a_while().await;
    assert!(home.asked("add_library").is_empty());

    // Whoever is no owner by the household is refused, whatever their claims
    // said a moment ago.
    home.make(setup::ADD_PERSON, json!({"person": "bo"})).await;
    let new = json!({"name": "Novels", "folder": "/books"});
    let asked = home.call::<Value>(owners("bo", "app"), setup::ADD_LIBRARY, new);
    assert_eq!(asked.await.unwrap_err(), "not_owner: bo is not an owner");
    // Nor by what setup last heard of the household, when it did not hear what
    // came of a change.
    let cy = json!({"person": "cy", "minor": false, "owner": true});
    home.make(setup::ADD_PERSON, cy).await;
    {
        let mut world = home.world.lock();
        (world.writes, world.unread) = (Writes::Unheard, u32::MAX);
    }
    let no_more = json!({"person": "cy", "owner": false});
    let refused = home.refused(setup::SET_OWNER, no_more).await;
    assert_eq!(refused, "unanswered");
    home.world.lock().unread = 0;
    let new = json!({"name": "Novels", "folder": "/books"});
    let asked = home.call::<Value>(owners("cy", "app"), setup::ADD_LIBRARY, new);
    assert_eq!(asked.await.unwrap_err(), "not_owner: cy is not an owner");
    assert!(home.asked("add_library").is_empty());
    // A home without a drive has none to ask.
    home.remove("drive").await;
    home.world.lock().asked.clear();
    home.library("Novels", "/books").await.unwrap();
    assert_eq!(of_folders(&home), ["add_library /books"]);
    // And its library is asked again as any other.
    home.world.lock().library_off = true;
    home.library("Comics", "/comics").await.unwrap_err();
    home.world.lock().library_off = false;
    home.a_while().await;
    assert_eq!(home.asked("add_library").len(), 2);

    // One that is removed before it answered is to make nothing.
    home.world.lock().library_off = true;
    home.library("Papers", "/papers").await.unwrap_err();
    home.remove("library").await;
    home.world.lock().library_off = false;
    home.add("library").await;
    home.a_while().await;
    assert_eq!(home.asked("add_library").len(), 2);
}

/// The library may have made it, or be about to. So the drive goes on keeping
/// the folder out, and the library is asked again, until it answers: also by
/// a setup that was started since, and with an owner who asks again.
#[tokio::test(start_paused = true)]
async fn a_library_that_was_asked_for_is_made_or_refused() {
    let home = Home::new().await;
    home.add("library").await;
    home.add("drive").await;
    home.world.lock().library_off = true;
    let refused = home.library("Novels", "/books/novels").await.unwrap_err();
    let why = "the library: no answer: it is off; it is asked again until it answers";
    assert_eq!(refused, format!("unanswered: {why}"));
    let novels = Some(vec!["/books/novels".to_owned()]);
    home.a_while().await;
    assert_eq!(home.kept_out(), novels);
    // Made meanwhile, and that is not heard either.
    {
        let mut world = home.world.lock();
        (world.library_off, world.mute) = (false, true);
    }
    let refused = home.library("Novels", "/books/novels").await.unwrap_err();
    assert!(refused.starts_with("unanswered: "), "{refused}");
    let Home { world, setup, dir } = home;
    drop(setup);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = {
        let mut world = world.lock();
        (world.mute, world.shelves.told) = (false, None);
        world.asked.clear();
        world.shelves.libraries.clone()
    };
    let home = Home::start(world, dir, &["pub-build:app:kuri-pub"], Vec::new());
    home.a_while().await;
    assert_eq!(home.asked("add_library").len(), 1, "it has answered");
    assert_eq!(home.kept_out(), novels);
    assert_eq!(home.world.lock().shelves.libraries, before);
    assert_eq!(
        home.library("Novels", "/books/novels").await.unwrap().name,
        "Novels"
    );

    // One that will not be made is not kept out for ever, and holds up no
    // other.
    home.world.lock().library_off = true;
    home.library("Novels", "/books/other").await.unwrap_err();
    home.library("Comics", "/books/comics").await.unwrap_err();
    assert_eq!(home.kept_out().unwrap().len(), 3);
    home.world.lock().library_off = false;
    home.a_while().await;
    let all = ["/books/comics", "/books/novels"].map(str::to_owned);
    assert_eq!(home.kept_out().unwrap(), all);
}

/// A drive that setup has started where the files are is told at once, and
/// whoever added it is answered once people can use it.
#[tokio::test(start_paused = true)]
async fn a_drive_that_is_started_is_told_at_once() {
    let world = World::default();
    {
        let mut world = world.lock();
        world.there = &["drive"];
        world.program = Program::of([("depot", "pub"), ("drive", "pub-drive")]);
    }
    let home = Home::of(world, Vec::new(), 1).await;
    let phone = home.paired("ana", "app", 1).await;
    home.world.lock().asked.clear();
    let start = Instant::now();
    assert!(home.add("drive").await.done);
    // Before it would be tried again by itself.
    assert!(start.elapsed() < Duration::from_millis(900));
    assert!(home.may_use(&phone, "pub-drive"));
    let told = home.world.lock().asked.clone();
    let when = |line: &str| told.iter().position(|asked| asked.starts_with(line));
    assert!(when("start drive") < when("library_folders"), "{told:?}");

    // So is one that setup starts again, which may have lost what it knew.
    {
        let mut world = home.world.lock();
        world.program.stop("drive").unwrap();
        world.shelves.told = None;
        world.asked.clear();
    }
    let starts = async || {
        while home.asked("start drive").is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let started = tokio::time::timeout(Duration::from_secs(300), starts());
    started.await.expect("it is started again");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(home.kept_out(), Some(vec![]));
}

/// That its program is up is not that people can use it: until it was told, it
/// is said not to run, and why.
#[tokio::test(start_paused = true)]
async fn a_drive_that_is_up_does_not_run_before_it_was_told() {
    let world = World::default();
    {
        let mut world = world.lock();
        world.there = &["drive"];
        world.program = Program::of([("depot", "pub"), ("drive", "pub-drive")]);
        world.library_off = true;
    }
    let home = Home::of(world, Vec::new(), 1).await;
    let phone = home.paired("ana", "app", 1).await;
    home.add("library").await;
    assert!(!home.add("drive").await.done);
    home.a_while().await;
    let up = home.world.lock().program.services();
    assert!(
        up.iter()
            .any(|stands| stands.service == "drive" && stands.up)
    );
    let drive = home.service("drive").await;
    assert!(drive.added && !drive.runs && !home.may_use(&phone, "pub-drive"));
    let why = "the library: no answer: it is off";
    assert_eq!(drive.why.as_deref(), Some(why));

    home.world.lock().library_off = false;
    home.a_while().await;
    let drive = home.service("drive").await;
    assert!(drive.runs && drive.why.is_none() && home.may_use(&phone, "pub-drive"));
}

/// A drive may take a while to come up. Whoever added it is answered once it
/// has, and was told, and not with what failed before.
#[tokio::test(start_paused = true)]
async fn a_drive_that_comes_up_slowly_is_waited_for() {
    let world = World::default();
    {
        let mut world = world.lock();
        world.there = &["drive"];
        world.program = Program::of([("depot", "pub"), ("drive", "pub-drive")]);
        world.program.ends("drive", Some("it reads its folders"));
    }
    let home = Home::of(world, Vec::new(), 1).await;
    let phone = home.paired("ana", "app", 1).await;
    let comes_up = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!home.may_use(&phone, "pub-drive"));
        home.world.lock().program.ends("drive", None);
    };
    let (made, ()) = tokio::join!(home.add("drive"), comes_up);
    assert!(made.done);
    assert!(home.may_use(&phone, "pub-drive"));
}
