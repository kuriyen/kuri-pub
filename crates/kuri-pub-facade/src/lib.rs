//! A kuri-pub facade: serves the Kuri Link app `pub` on a host that keeps
//! none of the home's files, by passing every request on to a depot that
//! does.
//!
//! A depot keeps its store and its share on the host that has the disks, and
//! that host's network share is where a PC reads what was delivered. The
//! facade is what the home's gateway reaches instead of the depot: it answers
//! each method of the contract by asking the depot the same thing, and
//! returns what the depot answered, faults included. It has no store of its
//! own, and nothing it serves is written to its disk.
//!
//! ```no_run
//! # async fn run(depot: kuri_link::PeerAddr) -> Result<(), Box<dyn std::error::Error>> {
//! use kuri_pub_facade::Facade;
//!
//! let facade = Facade::new();
//! let node = kuri_link::Node::builder()
//!     .serve(kuri_pub::APP, facade.clone())
//!     .bind()
//!     .await?;
//! facade.reach(node.connect(depot, kuri_pub::APP).await?);
//! # drop(node); Ok(()) }
//! ```
//!
//! It passes on with each request who asked it: the claims its own gateway
//! vouched for ([`methods::ON_BEHALF`]). The depot takes its word for them
//! only if it paired the facade as [`methods::FACADE`]; otherwise it answers
//! as for someone it knows nothing of, who is shown no candidate.
//!
//! Until it is handed its depot, and whenever the depot is out of reach, the
//! facade answers `storage`. It needs to be handed the depot once: Kuri Link's
//! client dials the depot again by itself before a request that finds the
//! connection lost.
//!
//! Served behind a gateway, the facade reaches its depot best from a second
//! node that is not, with the same key: a node behind a gateway gives each of
//! its connections up after a few seconds without a word from the peer, and a
//! depot can go that quiet in the middle of a stream: one did, more than once,
//! over a link that the stream kept full.
//!
//! Streams, `get` and `put`, pass through as bytes both ways, through a fixed
//! buffer each, so the facade's memory does not grow with a blob. A stream
//! that fails on one side ends early on the other instead of failing, since a
//! [`Duplex`] has no way to say it broke. The contract already has both ends
//! check what they got: the depot counts and hashes a `put`, and a client
//! checks what `get` gave it against the file's size in its manifest, or its
//! digest, and asks again from where it stopped.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::sync::{Arc, Mutex};

use kuri_link::{
    AppError, BoxFuture, CallError, Caller, Client, Duplex, FaultCode, OpenHandler, Service, Value,
};
use kuri_pub::methods::{self, OnBehalf};
use kuri_pub::{Code, Fault};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// The buffer each direction of a stream is copied through: the one a depot
/// reads a `put` with.
const STREAM_BUFFER: usize = methods::PUT_BUFFER;

/// The app `pub`, answered by a depot elsewhere. Cheap to clone; every clone
/// passes requests to the same depot, so one can be served while another is
/// kept to hand it the depot.
#[derive(Debug, Clone, Default)]
pub struct Facade {
    depot: Arc<Mutex<Option<Client>>>,
}

impl Facade {
    /// A facade with no depot yet: it answers every request with `storage`
    /// until [`Facade::reach`] hands it one.
    pub fn new() -> Facade {
        Facade::default()
    }

    /// Passes requests to `depot` from now on: a client of the app `pub` on
    /// the depot's node.
    pub fn reach(&self, depot: Client) {
        *self.depot.lock().unwrap_or_else(|p| p.into_inner()) = Some(depot);
    }

    fn depot(&self) -> Result<Client, AppError> {
        self.depot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| storage("this facade has not reached its depot yet"))
    }
}

/// The arguments that ask the depot for `method` on behalf of `caller`.
fn on_behalf(caller: Caller, method: &str, args: &Value) -> Result<Value, AppError> {
    Value::serialized(&OnBehalf {
        claims: caller.claims,
        method: method.to_owned(),
        args: args.clone(),
    })
    .map_err(|e| storage(format!("passing a request on: {e}")))
}

/// Whether the depot is from before candidates and cannot be told who asks.
/// It holds none, so it can be asked without.
fn cannot_be_told(e: &CallError) -> bool {
    matches!(e, CallError::Fault(f)
        if f.code == FaultCode::NoSuchMethod && f.message == methods::ON_BEHALF)
}

impl Service for Facade {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            // Only the contract's methods: whatever else the depot might
            // answer is not this facade's to offer.
            if !methods::CALLS.contains(&method.as_str()) {
                return Err(AppError::NoSuchMethod(method));
            }
            let depot = self.depot()?;
            let told = on_behalf(caller, &method, &args)?;
            let reply = match depot.call(methods::ON_BEHALF, told).await {
                Err(e) if cannot_be_told(&e) => depot.call(&method, args).await,
                reply => reply,
            };
            reply.map_err(passed_on)
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            if !methods::OPENS.contains(&method.as_str()) {
                return Err(AppError::NoSuchMethod(method));
            }
            // The depot accepts or refuses first, so its refusal reaches the
            // client as the fault it is, before any stream is committed.
            let depot = self.depot()?;
            let told = on_behalf(caller, &method, &args)?;
            let depot = match depot.open(methods::ON_BEHALF, told).await {
                Err(e) if cannot_be_told(&e) => depot.open(&method, args).await,
                opened => opened,
            }
            .map_err(passed_on)?;
            let run: OpenHandler = Box::new(move |client| Box::pin(splice(client, depot)));
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        methods::CALLS
            .iter()
            .chain(methods::OPENS.iter())
            .map(|m| (*m).to_owned())
            .collect()
    }
}

/// What the depot answered, as the facade answers it. A fault of the depot's
/// own passes through as it came; a depot that cannot be reached, or turns
/// the facade away, is a failure of the facade's storage.
fn passed_on(e: CallError) -> AppError {
    match e {
        CallError::Fault(f) => match f.code {
            FaultCode::App => AppError::Failed(f.message),
            FaultCode::NoSuchMethod => AppError::NoSuchMethod(f.message),
            FaultCode::BadRequest => AppError::BadArgs(f.message),
            // Denied, or a code from a newer peer: nothing the client can
            // mend, and not the client's fault.
            _ => storage(format!("the depot refused this facade: {f}")),
        },
        other => storage(format!("the depot is out of reach: {other}")),
    }
}

fn storage(detail: impl Into<String>) -> AppError {
    AppError::Failed(Fault::new(Code::Storage, detail).to_string())
}

/// Runs an accepted stream: the client's bytes to the depot and the depot's
/// to the client, each direction until it ends.
async fn splice(client: Duplex, depot: Duplex) {
    let Duplex {
        send: to_client,
        recv: from_client,
    } = client;
    let Duplex {
        send: to_depot,
        recv: from_depot,
    } = depot;
    tokio::join!(pass(from_client, to_depot), pass(from_depot, to_client));
}

/// Copies `from` into `to` until `from` ends or either side fails, then ends
/// `to`. Both are dropped as soon as this direction is done: a depot that
/// answers a `put` before reading all of it, as it does for a blob it holds,
/// then stops the client's writes as it would with no facade between them.
async fn pass(from: Box<dyn AsyncRead + Send + Unpin>, mut to: Box<dyn AsyncWrite + Send + Unpin>) {
    let mut from = BufReader::with_capacity(STREAM_BUFFER, from);
    // A failure is the stream's outcome, which the other side sees as an
    // early end; there is no one else to tell.
    let _ = tokio::io::copy_buf(&mut from, &mut to).await;
    let _ = to.shutdown().await;
}
