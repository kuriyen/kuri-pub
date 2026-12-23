//! How setup calls others: through a gateway in this process, whose control
//! socket issues the tickets setup asks for. `tests/home.rs` does the same
//! with the gateway's own program.

mod dot;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{
    AppError, BoxFuture, Caller, Gateway, Node, NodeKey, PairedAs, Pairing, PeerAddr, PeerSet,
    Person, Registration, Relays, Scope, Service, Value, from_value, to_value,
};
use kuri_pub::Code;
use kuri_pub::drive::{self, LibraryFoldersArgs, MeetsPlaceArgs, PlaceMet};
use kuri_pub::files::{self, Standing, StartArgs, StopArgs};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::library::{self, AddLibraryArgs, Checked, LibraryFolders, Need, Needed};
use kuri_pub_setup::catalog::Catalog;
use kuri_pub_setup::files::{Files, Missed};
use kuri_pub_setup::folders::Folders;
use kuri_pub_setup::forgets::Forget;
use kuri_pub_setup::gateway::Socket;
use kuri_pub_setup::household::Change;
use kuri_pub_setup::link::Services;
use kuri_pub_setup::log::{Log, LogError, Pairings, ReadArgs, WriteArgs, Written};
use kuri_pub_setup::runner::Forgetful;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;

use dot::Dot;

const MINUTE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

fn node() -> kuri_link::NodeBuilder {
    Node::builder().relays(Relays::None).bind_addr(loopback())
}

/// A home's gateway, and what its control socket was asked.
struct Home {
    gateway: Gateway,
    phones: Pairing,
    node: Node,
    asked: Arc<Mutex<Vec<String>>>,
    dir: tempfile::TempDir,
}

impl Home {
    async fn new() -> Home {
        let gateway = Gateway::new(PeerSet::default());
        let phones = Pairing::new(PeerSet::default());
        let node = node().pairing(phones.clone()).gateway(gateway.clone());
        let node = node.bind().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("control")).unwrap();
        let home = Home {
            gateway,
            phones,
            node,
            asked: Arc::default(),
            dir,
        };
        let control = Control {
            gateway: home.gateway.clone(),
            phones: home.phones.clone(),
            at: home.node.bound_addr(),
            asked: home.asked.clone(),
        };
        tokio::spawn(control.answer(listener));
        home
    }

    /// Serves `app` behind the gateway; the node goes on doing so.
    async fn serves(&self, app: &str, service: impl Service) -> Node {
        let at = self.node.bound_addr();
        let back_end = node().serve(app, service).behind_gateway(at.clone());
        let back_end = back_end.bind().await.unwrap();
        let ticket = self.gateway.pairing().issue(at, MINUTE);
        back_end.pair_gateway(&ticket).await.unwrap();
        let mut registration = back_end.registration().unwrap();
        let registered = registration.wait_for(|r| matches!(r, Registration::Registered));
        registered.await.unwrap();
        back_end
    }

    async fn setup(&self) -> Services {
        self.setup_with(&[]).await
    }

    /// One of a home where `there` runs where the files are.
    async fn setup_with(&self, there: &[&str]) -> Services {
        let catalog = Catalog::new(["one", "two"].map(|name| format!("pub-build:app:{name}")));
        let there = there.iter().map(|service| (*service).to_owned());
        let catalog = catalog.running_there(there).unwrap();
        let key = NodeKey::from_bytes(&[7; 32]);
        let gateway = Socket::of(self.dir.path());
        Services::new(key, gateway, catalog).await.unwrap()
    }
}

struct Control {
    gateway: Gateway,
    phones: Pairing,
    at: PeerAddr,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Control {
    async fn answer(self, listener: UnixListener) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut line = String::new();
            stream.read_to_string(&mut line).await.unwrap();
            let words: Vec<&str> = line.split_whitespace().collect();
            let answer = match words.as_slice() {
                ["pair", "service", name, flags @ ..] => {
                    let rules = flags.iter().filter(|word| **word != "--app");
                    let scope = Scope::only(rules.map(|rule| (*rule).to_owned())).unwrap();
                    let service = PairedAs::Service(Person::new(*name).unwrap());
                    let ticket = self
                        .phones
                        .issue_as(self.at.clone(), MINUTE, scope, service);
                    ticket.to_string()
                }
                ["pair", "back-end"] => {
                    let ticket = self.gateway.pairing().issue(self.at.clone(), MINUTE);
                    ticket.to_string()
                }
                _ => "error: no such command".to_owned(),
            };
            self.asked.lock().unwrap().push(line);
            let _ = stream.write_all(format!("{answer}\n").as_bytes()).await;
        }
    }
}

/// The log, as kuri-dot serves it.
#[derive(Clone, Default)]
struct Household(Arc<Mutex<Dot>>);

fn setups(caller: &Caller) -> Result<(), AppError> {
    match caller.service() {
        Some(service) if service.as_str() == "setup" => Ok(()),
        _ => Err(AppError::Failed("not_setup: only setup may".into())),
    }
}

impl Service for Household {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            setups(&caller)?;
            let mut dot = self.0.lock().unwrap();
            match method.as_str() {
                "household.read" => {
                    let ReadArgs { after } = from_value(args)?;
                    to_value(&dot.read(after))
                }
                "household.write" => {
                    let WriteArgs { after, change } = from_value(args)?;
                    let written = dot.write(after, &change);
                    let number = written.map_err(|f| AppError::Failed(f.to_string()))?;
                    to_value(&Written { number })
                }
                _ => to_value(&dot.state()),
            }
        })
    }
}

/// A service that notes whom it was asked to forget, or cannot.
#[derive(Clone)]
struct Forgetting {
    asked: Arc<Mutex<Vec<ForgetArgs>>>,
    fails: Option<&'static str>,
    /// The method it is asked by.
    by: &'static str,
}

impl Default for Forgetting {
    fn default() -> Forgetting {
        Forgetting {
            asked: Arc::default(),
            fails: None,
            by: FORGET,
        }
    }
}

impl Service for Forgetting {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            setups(&caller)?;
            if let Some(why) = self.fails {
                return Err(AppError::Failed(why.into()));
            }
            assert_eq!(method, self.by);
            self.asked.lock().unwrap().push(from_value(args)?);
            Ok(Value::Null)
        })
    }
}

/// The program that runs services where the files are, with one of them. It
/// notes the tickets it was given.
#[derive(Clone, Default)]
struct Programs(Arc<Mutex<(Option<String>, Vec<String>)>>);

impl Service for Programs {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            setups(&caller)?;
            let mut state = self.0.lock().unwrap();
            let (key, tickets) = &mut *state;
            match method.as_str() {
                files::SERVICES => {}
                files::START => {
                    let StartArgs { service, ticket } = from_value(args)?;
                    if service != "depot" {
                        return Err(AppError::Failed(format!("not_found: {service}")));
                    }
                    tickets.push(ticket);
                    *key = Some("its key".into());
                }
                files::STOP => {
                    let StopArgs { service } = from_value(args)?;
                    assert_eq!(service, "depot");
                    *key = None;
                }
                _ => return Err(AppError::NoSuchMethod(method)),
            }
            let depot = Standing {
                service: "depot".into(),
                paired: key.is_some(),
                key: key.clone(),
                up: key.is_some(),
                said: Vec::new(),
            };
            match method.as_str() {
                files::SERVICES => to_value(&vec![depot]),
                _ => to_value(&depot),
            }
        })
    }
}

/// One that has no such method.
struct Older;

impl Service for Older {
    fn call(
        self: Arc<Self>,
        _: Caller,
        method: String,
        _: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move { Err(AppError::NoSuchMethod(method)) })
    }
}

fn add(person: &str) -> Change {
    Change::AddPerson {
        person: person.into(),
        minor: false,
        owner: true,
    }
}

/// Bo, whom some service is to forget.
fn bo() -> Forget {
    Forget {
        service: "any".into(),
        person: "bo".into(),
        number: 5,
    }
}

async fn within<T>(test: impl Future<Output = T>) -> T {
    let test = tokio::time::timeout(MINUTE, test);
    test.await.expect("within a minute")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_pairs_itself_and_writes_the_log() {
    within(async {
        let home = Home::new().await;
        let _dot = home.serves("dot", Household::default()).await;
        let setup = home.setup().await;
        assert_eq!(setup.read(0).await.unwrap().newest, 0);
        assert_eq!(setup.write(0, &add("ana")).await, Ok(1));
        // A lost answer costs nothing.
        assert_eq!(setup.write(0, &add("ana")).await, Ok(1));
        for (after, person, code) in [(1, "ana", "name_used"), (0, "bo", "moved")] {
            match setup.write(after, &add(person)).await {
                Err(LogError::Refused(fault)) => assert_eq!(fault.code.as_str(), code),
                other => panic!("{other:?}"),
            }
        }
        let page = setup.read(0).await.unwrap();
        assert_eq!((page.newest, &page.entries[0].change), (1, &add("ana")));
        let state = setup.state().await.unwrap();
        assert_eq!((state.number, state.household), (1, Pairings::default()));
        // One ticket does for all of it.
        assert_eq!(home.asked.lock().unwrap().len(), 1);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_is_told_whom_to_forget() {
    within(async {
        let home = Home::new().await;
        let builds = [Forgetting::default(), Forgetting::default()];
        let chat = Forgetting {
            by: "chat.forget",
            ..Forgetting::default()
        };
        let _behind = [
            home.serves("pub-build:app:one", builds[0].clone()).await,
            home.serves("pub-build:app:two", builds[1].clone()).await,
            home.serves("chat", chat.clone()).await,
        ];
        let setup = home.setup().await;
        setup.forget("pub-build:app:two", &bo()).await.unwrap();
        assert!(builds[0].asked.lock().unwrap().is_empty());
        let asked = || ForgetArgs {
            person: "bo".into(),
            number: 5,
        };
        assert_eq!(*builds[1].asked.lock().unwrap(), [asked()]);
        // Chat has a name of its own for it.
        assert!(chat.asked.lock().unwrap().is_empty());
        setup.forget("chat", &bo()).await.unwrap();
        assert_eq!(*chat.asked.lock().unwrap(), [asked()]);
    })
    .await;
}

/// Whatever keeps a service from answering, it is not taken to have
/// forgotten anyone, and the owner is told what it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_that_did_not_forget_is_not_said_to_have() {
    within(async {
        let home = Home::new().await;
        let fails = Forgetting {
            fails: Some("storage: the disk is full"),
            ..Forgetting::default()
        };
        let _behind = [
            home.serves("pub-drive", fails).await,
            home.serves("pub-library", Older).await,
        ];
        let setup = home.setup().await;
        for (app, why) in [
            ("pub-drive", "the disk is full"),
            ("pub-library", "no_such_method"),
            // Nothing serves it.
            ("pub", "no answer"),
        ] {
            let refused = setup.forget(app, &bo()).await.unwrap_err();
            assert!(refused.contains(why), "{app}: {refused}");
        }
    })
    .await;
}

/// Setup starts and stops what runs where the files are, and tells a refusal
/// from an answer that did not come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_is_started_where_the_files_are() {
    within(async {
        let home = Home::new().await;
        let programs = Programs::default();
        let there = home.serves(files::APP, programs.clone()).await;
        // A home where none does gives setup no way to that program.
        let services = home.setup().await.services().await;
        assert!(matches!(services, Err(Missed::Refused(_))), "{services:?}");

        let setup = home.setup_with(&["pub"]).await;
        let up = |standing: &Standing| (standing.paired, standing.key.is_some(), standing.up);
        let services = setup.services().await.unwrap();
        assert_eq!(
            services.iter().map(up).collect::<Vec<_>>(),
            [(false, false, false)]
        );

        let ticket = home.gateway.pairing().issue(home.node.bound_addr(), MINUTE);
        assert_eq!(
            up(&setup.start("depot", &ticket).await.unwrap()),
            (true, true, true)
        );
        assert_eq!(programs.0.lock().unwrap().1, [ticket.to_string()]);
        match setup.start("music", &ticket).await {
            Err(Missed::Refused(fault)) => assert_eq!(fault.code, Code::NotFound),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            up(&setup.stop("depot").await.unwrap()),
            (false, false, false)
        );

        there.shutdown().await;
        let services = setup.services().await;
        assert!(
            matches!(services, Err(Missed::Unanswered(_))),
            "{services:?}"
        );
    })
    .await;
}

/// The library with one library, and the drive, which was told folders or
/// not. Each notes its last arguments.
#[derive(Clone, Default)]
struct Shelves(Arc<Mutex<Option<Value>>>);

impl Service for Shelves {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            setups(&caller)?;
            let novels = LibraryFolders {
                id: 3,
                name: "Novels".into(),
                folders: vec!["/books/novels".into()],
                elsewhere: Vec::new(),
            };
            let told = self.0.lock().unwrap().replace(args);
            match method.as_str() {
                library::FOLDERS => to_value(&vec![novels]),
                library::CHECK => to_value(&Checked {
                    ready: false,
                    server: None,
                    needs: Some(Need {
                        what: Needed::Server,
                        detail: "it may be starting".into(),
                    }),
                }),
                library::ADD_LIBRARY => to_value(&novels),
                drive::MEETS_PLACE if told.is_none() => {
                    Err(AppError::Failed("not_ready: it was told none".into()))
                }
                drive::MEETS_PLACE => to_value(&vec![PlaceMet {
                    place: "7".into(),
                    name: "Books".into(),
                }]),
                drive::LIBRARY_FOLDERS => Ok(Value::Null),
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}

/// Setup asks the library and the drive about folders by the contract, and
/// tells a refusal from an answer that did not come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_drive_and_the_library_are_asked_about_folders() {
    within(async {
        let home = Home::new().await;
        let (library, drive) = (Shelves::default(), Shelves::default());
        let _library = home.serves(library::APP, library.clone()).await;
        let behind = home.serves(drive::APP, drive.clone()).await;
        let setup = home.setup().await;
        let said = |shelves: &Shelves| shelves.0.lock().unwrap().clone().unwrap();

        let libraries = setup.libraries().await.unwrap();
        assert_eq!(libraries[0].folders, ["/books/novels"]);
        let needs = setup.check().await.unwrap().needs.unwrap();
        assert_eq!(needs.what, Needed::Server);
        let new = AddLibraryArgs {
            name: "Novels".into(),
            folder: "/books/novels".into(),
        };
        assert_eq!(setup.add_library(&new).await.unwrap().id, 3);
        assert_eq!(from_value::<AddLibraryArgs>(said(&library)).unwrap(), new);

        match setup.meets("/books").await {
            Err(Missed::Refused(fault)) => assert_eq!(fault.code, Code::NotReady),
            other => panic!("{other:?}"),
        }
        let folders = ["/books/comics", "/books/novels"].map(str::to_owned);
        setup.tell(&folders.clone().into()).await.unwrap();
        let told: LibraryFoldersArgs = from_value(said(&drive)).unwrap();
        assert_eq!(told.folders, folders);
        assert_eq!(setup.meets("/books").await.unwrap()[0].name, "Books");
        let asked: MeetsPlaceArgs = from_value(said(&drive)).unwrap();
        assert_eq!(asked.folder, "/books");

        behind.shutdown().await;
        let told = setup.tell(&folders.into()).await;
        assert!(matches!(told, Err(Missed::Unanswered(_))), "{told:?}");
    })
    .await;
}

/// A log that is gone has not refused anything: what was asked of it may
/// have been done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_that_went_away_has_not_refused() {
    within(async {
        let home = Home::new().await;
        let dot = home.serves("dot", Household::default()).await;
        let setup = home.setup().await;
        assert_eq!(setup.write(0, &add("ana")).await, Ok(1));
        dot.shutdown().await;
        // On the connection it has, and on another.
        for _ in 0..2 {
            let answer = setup.write(1, &add("bo")).await;
            assert!(matches!(answer, Err(LogError::Unanswered(_))), "{answer:?}");
        }
    })
    .await;
}

/// The gateway lost its state, or someone unpaired setup by hand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_pairs_again_with_a_gateway_that_no_longer_knows_it() {
    within(async {
        let home = Home::new().await;
        let _dot = home.serves("dot", Household::default()).await;
        let setup = home.setup().await;
        setup.read(0).await.unwrap();
        let peers = home.phones.peers();
        for peer in peers.peers() {
            assert!(peers.remove(&peer).unwrap());
        }
        while setup.read(0).await.is_err() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(home.asked.lock().unwrap().len(), 2);
    })
    .await;
}
