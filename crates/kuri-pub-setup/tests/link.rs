//! How setup calls others: through a gateway in this process, whose control
//! socket issues the tickets setup asks for. `tests/home.rs` does the same
//! with the gateway's own program.

mod dot;

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{
    AppError, BoxFuture, Caller, Gateway, Node, NodeKey, PairedAs, Pairing, PeerAddr, PeerSet,
    Person, Registration, Relays, Scope, Service, Value, from_value, to_value,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub_setup::catalog::Catalog;
use kuri_pub_setup::forgets::Forget;
use kuri_pub_setup::gateway::Socket;
use kuri_pub_setup::household::Change;
use kuri_pub_setup::link::Services;
use kuri_pub_setup::log::{Log, LogError, ReadArgs, WriteArgs, Written};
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
        let catalog = Catalog::new(["one", "two"].map(|name| format!("pub-build:app:{name}")));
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
            if method == "household.read" {
                let ReadArgs { after } = from_value(args)?;
                to_value(&dot.read(after))
            } else {
                let WriteArgs { after, change } = from_value(args)?;
                let written = dot.write(after, &change);
                let number = written.map_err(|f| AppError::Failed(f.to_string()))?;
                to_value(&Written { number })
            }
        })
    }
}

/// A service that notes whom it was asked to forget, or cannot.
#[derive(Clone, Default)]
struct Forgetting {
    asked: Arc<Mutex<Vec<ForgetArgs>>>,
    fails: Option<&'static str>,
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
            assert_eq!(method, FORGET);
            self.asked.lock().unwrap().push(from_value(args)?);
            Ok(Value::Null)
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

fn forget(service: &str) -> Forget {
    Forget {
        service: service.into(),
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
        // One ticket does for all of it.
        assert_eq!(home.asked.lock().unwrap().len(), 1);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_app_of_a_service_is_asked_to_forget() {
    within(async {
        let home = Home::new().await;
        let builds = [Forgetting::default(), Forgetting::default()];
        let _behind = [
            home.serves("pub-build:app:one", builds[0].clone()).await,
            home.serves("pub-build:app:two", builds[1].clone()).await,
        ];
        let setup = home.setup().await;
        setup.forget(&forget("builder")).await.unwrap();
        for build in builds {
            let person = "bo".into();
            let asked = build.asked.lock().unwrap();
            assert_eq!(*asked, [ForgetArgs { person, number: 5 }]);
        }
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
            home.serves("pub-build:app:one", Forgetting::default())
                .await,
        ];
        let setup = home.setup().await;
        let why = BTreeMap::from([
            ("drive", "the disk is full"),
            ("library", "no_such_method"),
            // Nothing serves it.
            ("pub", "no answer"),
            // Half of it is off.
            ("builder", "no answer"),
            ("music", "does not know"),
        ]);
        for (service, why) in why {
            let refused = setup.forget(&forget(service)).await.unwrap_err();
            assert!(refused.contains(why), "{service}: {refused}");
        }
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
