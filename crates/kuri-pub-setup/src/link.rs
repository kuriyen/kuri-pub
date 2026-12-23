//! Setup on Kuri Link: the log and the services it calls, as the service
//! `setup`, and its own app, which owners reach. Both go through the home's
//! gateway, and are two nodes with two keys, as every resident program of
//! pub's has them.
//!
//! Setup pairs itself. It reaches the gateway's control socket, so it asks
//! there for its own two tickets, and no one ever carries one to it. It does
//! so at every start, and again when the gateway cannot be found where it
//! was or no longer knows it. The same key redeeming another ticket is the
//! same pairing, with what the newer ticket allows: so a setup that calls
//! something new is let to it by being started.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kuri_link::{
    CallError, Client, FaultCode, Node, NodeKey, PeerAddr, Registration, Relays, Ticket, Value,
};
use kuri_pub::drive::{LibraryFoldersArgs, MeetsPlaceArgs, PlaceMet};
use kuri_pub::files::{SERVICES, START, STOP, Standing, StartArgs, StopArgs};
use kuri_pub::forget::ForgetArgs;
use kuri_pub::library::{AddLibraryArgs, Checked, LibraryFolders};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, Fault, access, drive, files, library, setup};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::time::Instant;

use crate::catalog::Catalog;
use crate::files::{Files, Missed as MissedThere};
use crate::folders::Folders;
use crate::forgets::Forget;
use crate::gateway::{Command, Control, Socket};
use crate::household::Change;
use crate::log::{self, Log, LogError, Page, ReadArgs, State, WriteArgs, Written};
use crate::runner::Forgetful;
use crate::service::Setup;

/// The longest the log may take to answer, connecting to it included.
const LOG_WAIT: Duration = Duration::from_secs(10);
/// The longest a service may take to forget someone. One that takes longer, as
/// the builder does until a candidate it is handing over is, is asked again,
/// and answers once it has.
const FORGET_WAIT: Duration = Duration::from_secs(30);
/// The longest the program where the files are may take to say how its services
/// stand, to start one, which it gives half a minute to pair and ten seconds to
/// end if it did not, and to stop one.
const SERVICES_WAIT: Duration = Duration::from_secs(10);
const START_WAIT: Duration = Duration::from_secs(50);
const STOP_WAIT: Duration = Duration::from_secs(20);
/// The longest the library and the drive may take to say which folders they
/// have, and to be told some. Each looks at the disk the files are on, which
/// may have to wake up.
const FOLDERS_WAIT: Duration = Duration::from_secs(20);
/// The longest the library may take to make another, which it has its own
/// server do.
const MAKE_WAIT: Duration = Duration::from_secs(60);
/// How long pairing may take.
const PAIR_WAIT: Duration = Duration::from_secs(10);
/// How long setup goes on with one pairing while calls are not answered,
/// before it asks where the gateway is now.
const PAIR_AGAIN: Duration = Duration::from_secs(30);
/// The code of a call the gateway did not let through.
const DENIED: &str = "denied";
/// How long setup's app may be without the gateway before the gateway is
/// asked anew where it is.
const ALONE: Duration = Duration::from_secs(45);
/// The wait before what failed is tried again.
const RETRY: Duration = Duration::from_secs(5);

/// The home's services, as setup calls them. Cheap to clone.
#[derive(Clone)]
pub struct Services {
    inner: Arc<Inner>,
}

struct Inner {
    node: Node,
    gateway: Socket,
    catalog: Catalog,
    /// Where the gateway is, and since when it has setup paired.
    paired: tokio::sync::Mutex<Option<(PeerAddr, Instant)>>,
    /// By app, those that have been reached.
    clients: Mutex<BTreeMap<String, Client>>,
}

/// Why a call came to nothing.
enum Missed {
    /// No answer came. It may have been done, or not.
    Unanswered(String),
    /// It was refused, and not done.
    Refused(Fault),
    /// The answer does not read.
    Unreadable(String),
}

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Missed::Unanswered(why) => write!(f, "no answer: {why}"),
            Missed::Refused(fault) => fault.fmt(f),
            Missed::Unreadable(why) => write!(f, "its answer does not read: {why}"),
        }
    }
}

impl From<CallError> for Missed {
    fn from(e: CallError) -> Missed {
        let fault = match e {
            CallError::Fault(fault) => fault,
            CallError::Decode(why) => return Missed::Unreadable(why),
            e => return Missed::Unanswered(e.to_string()),
        };
        let refused = |code: &str| Missed::Refused(Fault::new(Code::parse(code), &*fault.message));
        match fault.code {
            FaultCode::App => Missed::Refused(Fault::parse(&fault.message)),
            FaultCode::BadRequest => refused(Code::BadName.as_str()),
            FaultCode::NoSuchMethod => refused("no_such_method"),
            FaultCode::Denied => refused(DENIED),
            FaultCode::UnsupportedVersion => refused("unsupported_version"),
            _ => Missed::Unanswered(fault.to_string()),
        }
    }
}

impl Services {
    /// `catalog`'s services and the log, called with the key `key` through
    /// the gateway that `gateway` controls.
    pub async fn new(key: NodeKey, gateway: Socket, catalog: Catalog) -> Result<Services, String> {
        let node = Node::builder().secret_key(key).relays(Relays::None);
        Ok(Services {
            inner: Arc::new(Inner {
                node: node.bind().await.map_err(|e| e.to_string())?,
                gateway,
                catalog,
                paired: tokio::sync::Mutex::default(),
                clients: Mutex::default(),
            }),
        })
    }

    fn clients(&self) -> MutexGuard<'_, BTreeMap<String, Client>> {
        self.inner.clients.lock().expect("not poisoned")
    }

    /// Where the gateway is, once setup is paired with it.
    async fn paired(&self) -> Result<PeerAddr, String> {
        let mut paired = self.inner.paired.lock().await;
        if let Some((gateway, _)) = &*paired {
            return Ok(gateway.clone());
        }
        let scope = self.inner.catalog.for_setup();
        let pair = Command::new("pair service").word(access::SETUP);
        let pair = pair.and_then(|pair| pair.allowing(&scope));
        let pair = pair.map_err(|e| e.to_string())?;
        let ticket = ticket(&self.inner.gateway, &pair).await?;
        let gateway = tokio::time::timeout(PAIR_WAIT, self.inner.node.pair(&ticket))
            .await
            .map_err(|_| "the gateway did not pair setup in time".to_owned())?
            .map_err(|e| format!("the gateway did not pair setup: {e}"))?;
        *paired = Some((gateway.clone(), Instant::now()));
        Ok(gateway)
    }

    async fn client(&self, app: &str) -> Result<Client, Missed> {
        if let Some(client) = self.clients().get(app) {
            return Ok(client.clone());
        }
        let gateway = self.paired().await.map_err(Missed::Unanswered)?;
        let client = self.inner.node.connect(gateway, app).await;
        let client = client.map_err(|e| Missed::Unanswered(e.to_string()))?;
        self.clients().insert(app.to_owned(), client.clone());
        Ok(client)
    }

    /// Calls `method` of `app`, for `wait` at most.
    async fn call<A, R>(
        &self,
        app: &str,
        method: &str,
        args: &A,
        wait: Duration,
    ) -> Result<R, Missed>
    where
        A: Serialize + Sync,
        R: DeserializeOwned,
    {
        let called = async {
            let client = self.client(app).await?;
            Ok(client.call_typed(method, args).await?)
        };
        let answer = tokio::time::timeout(wait, called).await;
        let answer = answer.unwrap_or_else(|_| {
            let secs = wait.as_secs();
            Err(Missed::Unanswered(format!("nothing in {secs} seconds")))
        });
        // A gateway that lost its state no longer knows setup, and refuses
        // it: setup pairs again at once. Who did not answer may only be off.
        let wait = match &answer {
            Err(Missed::Refused(fault)) if fault.code.as_str() == DENIED => Duration::ZERO,
            Err(Missed::Unanswered(_)) => PAIR_AGAIN,
            _ => return answer,
        };
        self.clients().remove(app);
        let mut paired = self.inner.paired.lock().await;
        let old = |(_, at): &(PeerAddr, Instant)| at.elapsed() >= wait;
        if paired.as_ref().is_some_and(old) {
            *paired = None;
        }
        answer
    }
}

/// The ticket the gateway answers `pair` with.
async fn ticket(gateway: &Socket, pair: &Command) -> Result<Ticket, String> {
    let answer = gateway.ask(pair).await.map_err(|e| e.to_string())?;
    // What it answered is a secret, and is not in the error.
    let ticket: Result<Ticket, _> = answer.trim().parse();
    ticket.map_err(|e| format!("the gateway answered with no ticket: {e}"))
}

impl From<Missed> for LogError {
    fn from(missed: Missed) -> LogError {
        match missed {
            Missed::Unanswered(why) => LogError::Unanswered(why),
            Missed::Refused(fault) => LogError::Refused(fault),
            Missed::Unreadable(why) => LogError::Unreadable(why),
        }
    }
}

impl Log for Services {
    async fn read(&self, after: u64) -> Result<Page, LogError> {
        let args = ReadArgs { after };
        Ok(self.call(log::APP, log::READ, &args, LOG_WAIT).await?)
    }

    async fn write(&self, after: u64, change: &Change) -> Result<u64, LogError> {
        let change = change.clone();
        let args = WriteArgs { after, change };
        let Written { number } = self.call(log::APP, log::WRITE, &args, LOG_WAIT).await?;
        Ok(number)
    }

    async fn state(&self) -> Result<State, LogError> {
        let asked = self.call(log::APP, log::STATE, &Empty {}, LOG_WAIT);
        Ok(asked.await?)
    }
}

impl Forgetful for Services {
    async fn forget(&self, app: &str, forget: &Forget) -> Result<(), String> {
        let args = ForgetArgs {
            person: forget.person.clone(),
            number: forget.number,
        };
        // Whatever it answers with, it has answered that it did.
        let forget = Catalog::forget(app);
        let answer: Result<Value, Missed> = self.call(app, forget, &args, FORGET_WAIT).await;
        answer.map(drop).map_err(|e| e.to_string())
    }
}

impl From<Missed> for MissedThere {
    fn from(missed: Missed) -> MissedThere {
        match missed {
            Missed::Unanswered(why) => MissedThere::Unanswered(why),
            Missed::Refused(fault) => MissedThere::Refused(fault),
            unreadable @ Missed::Unreadable(_) => MissedThere::Unanswered(unreadable.to_string()),
        }
    }
}

impl Files for Services {
    async fn services(&self) -> Result<Vec<Standing>, MissedThere> {
        let asked = self.call(files::APP, SERVICES, &Empty {}, SERVICES_WAIT);
        Ok(asked.await?)
    }

    async fn start(&self, service: &str, ticket: &Ticket) -> Result<Standing, MissedThere> {
        let args = StartArgs {
            service: service.to_owned(),
            ticket: ticket.to_string(),
        };
        Ok(self.call(files::APP, START, &args, START_WAIT).await?)
    }

    async fn stop(&self, service: &str) -> Result<Standing, MissedThere> {
        let service = service.to_owned();
        let args = StopArgs { service };
        Ok(self.call(files::APP, STOP, &args, STOP_WAIT).await?)
    }
}

impl Folders for Services {
    async fn check(&self) -> Result<Checked, MissedThere> {
        let asked = self.call(library::APP, library::CHECK, &Empty {}, FOLDERS_WAIT);
        Ok(asked.await?)
    }

    async fn libraries(&self) -> Result<Vec<LibraryFolders>, MissedThere> {
        let asked = self.call(library::APP, library::FOLDERS, &Empty {}, FOLDERS_WAIT);
        Ok(asked.await?)
    }

    async fn add_library(&self, new: &AddLibraryArgs) -> Result<LibraryFolders, MissedThere> {
        let asked = self.call(library::APP, library::ADD_LIBRARY, new, MAKE_WAIT);
        Ok(asked.await?)
    }

    async fn meets(&self, folder: &str) -> Result<Vec<PlaceMet>, MissedThere> {
        let folder = folder.to_owned();
        let args = MeetsPlaceArgs { folder };
        let asked = self.call(drive::APP, drive::MEETS_PLACE, &args, FOLDERS_WAIT);
        Ok(asked.await?)
    }

    async fn tell(&self, folders: &BTreeSet<String>) -> Result<(), MissedThere> {
        let folders = folders.iter().cloned().collect();
        let args = LibraryFoldersArgs { folders };
        // Whatever it answers with, it has answered that it has them.
        let asked = self.call(drive::APP, drive::LIBRARY_FOLDERS, &args, FOLDERS_WAIT);
        let answer: Result<Value, Missed> = asked.await;
        Ok(answer.map(drop)?)
    }
}

/// Serves `setup` through the gateway that `gateway` controls, with the key
/// `key`, for as long as it is polled.
pub async fn serve(key: NodeKey, gateway: Socket, setup: Setup) {
    loop {
        if let Err(e) = served(&key, &gateway, &setup).await {
            let secs = RETRY.as_secs();
            eprintln!("no owner can reach setup: {e}; trying again in {secs} seconds");
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Serves until the gateway has been out of reach for too long.
async fn served(key: &NodeKey, gateway: &Socket, setup: &Setup) -> Result<(), String> {
    let ticket = ticket(gateway, &Command::new("pair back-end")).await?;
    let node = Node::builder()
        .secret_key(key.clone())
        .relays(Relays::None)
        .serve(setup::APP, setup.clone())
        .behind_gateway(ticket.addr.clone())
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let ended = async {
        tokio::time::timeout(PAIR_WAIT, node.pair_gateway(&ticket))
            .await
            .map_err(|_| "the gateway did not pair setup in time".to_owned())?
            .map_err(|e| format!("the gateway did not pair setup: {e}"))?;
        let mut registration = node.registration().expect("behind a gateway");
        loop {
            let now = registration.borrow_and_update().clone();
            let alone = match &now {
                Registration::Registered => {
                    eprintln!("owners reach setup through the gateway");
                    None
                }
                Registration::Refused(why) => return Err(why.to_string()),
                _ => Some("the gateway cannot be found where it was"),
            };
            tokio::select! {
                changed = registration.changed() => {
                    changed.map_err(|_| "the gateway was given up".to_owned())?;
                }
                () = node.closed() => return Err("the endpoint closed by itself".into()),
                () = tokio::time::sleep(ALONE), if alone.is_some() => {
                    return Err(alone.unwrap_or_default().into());
                }
            }
        }
    };
    let ended = ended.await;
    node.shutdown().await;
    ended
}
