//! A program that stays: it serves Kuri Link apps through the home's gateway
//! and calls `pub` through the same gateway, as a builder and a previewer do.
//!
//! The two are separate nodes with separate keys (builder.md, "Where it
//! runs"): a node behind a gateway gives each of its connections up after a
//! few seconds without a word from the peer, and a depot can go that quiet
//! in the middle of a stream.
//!
//! A program that calls nothing has the first alone ([`run_alone`]). One that
//! calls other apps of the home beside `pub` does so from the same client
//! ([`Home::app`]).
//!
//! What it keeps, all in one directory:
//!
//! | Path | What |
//! |---|---|
//! | `backend.key` | the back end's key, which the gateway knows it by |
//! | `client.key` | the client's key, a device of the gateway's |
//! | `gateway`, `gateway.ticket` | the gateway's address as the back end reaches it; a `pair back-end` ticket left there pairs it |
//! | `home`, `home.ticket` | the gateway's address as the client reaches it; a ticket for the service it is, left there, pairs it |
//!
//! Each ticket pairs once, is replaced by the address it gave, and is
//! removed; so one command line serves every start, and it names no host.

use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use kuri_link::{Client, Node, NodeBuilder, PeerAddr, Registration, Relays};

use crate::Pub;
use crate::home::{Found, find, keep, used};

/// How long to wait before dialing a home that was out of reach again.
const RETRY: Duration = Duration::from_secs(5);

/// The home, as the program's client has reached it.
#[derive(Debug, Clone)]
pub struct Home {
    /// The app `pub`.
    pub depot: Pub,
    /// Not kept by this: the client ends when the program stops running,
    /// whoever still holds a `Home`.
    client: Weak<Node>,
}

impl Home {
    /// The home whose `depot` this `client` has reached.
    pub fn new(depot: Pub, client: &Arc<Node>) -> Home {
        let client = Arc::downgrade(client);
        Home { depot, client }
    }

    /// Another app of the home, over a connection of its own: the client
    /// asks for it as the service it is paired as.
    pub async fn app(&self, app: &str) -> Result<Client, String> {
        let client = self.client.upgrade().ok_or("this program is stopping")?;
        let at = self.depot.0.peer_addr().ok_or("the home has no address")?;
        client.connect(at, app).await.map_err(|e| e.to_string())
    }
}

/// Runs until Ctrl-C or SIGTERM. `serve` adds the program's apps to its back
/// end; `reached` is given the home once `pub` answers, and until then the
/// program has none. What happens is said on standard error.
pub async fn run(
    state: &Path,
    serve: impl FnOnce(NodeBuilder) -> NodeBuilder,
    reached: impl Fn(Home),
) -> Result<(), String> {
    both(state, serve, Some(&reached), &|_| {}).await
}

/// [`run`] for a program that serves and calls nothing: it has no client, no
/// `client.key` and no `home`, and needs only the ticket of a back end.
pub async fn run_alone(
    state: &Path,
    serve: impl FnOnce(NodeBuilder) -> NodeBuilder,
) -> Result<(), String> {
    run_alone_telling(state, serve, |_| {}).await
}

/// [`run_alone`], telling `registered` whether the gateway has it, each time
/// that changes: for a program that has to know whether another it started is
/// reached. Until it is told, it is not.
pub async fn run_alone_telling(
    state: &Path,
    serve: impl FnOnce(NodeBuilder) -> NodeBuilder,
    registered: impl Fn(bool),
) -> Result<(), String> {
    both(state, serve, None, &registered).await
}

async fn both(
    state: &Path,
    serve: impl FnOnce(NodeBuilder) -> NodeBuilder,
    reached: Option<&dyn Fn(Home)>,
    told: &dyn Fn(bool),
) -> Result<(), String> {
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    let key = |name| {
        let path = state.join(name);
        kuri_link::load_or_create_key(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let backend_key = key("backend.key")?;
    let client_key = reached.map(|_| key("client.key")).transpose()?;
    let (gateway_file, home_file) = (state.join("gateway"), state.join("home"));
    // Both are found before anything binds, so a program with nothing to
    // reach says so at once.
    let gateway = find(&gateway_file, &state.join("gateway.ticket"))?;
    let home = reached
        .map(|_| find(&home_file, &state.join("home.ticket")))
        .transpose()?;

    let node = serve(Node::builder().secret_key(backend_key).relays(Relays::None))
        .behind_gateway(gateway.addr().clone())
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let client = match client_key {
        Some(key) => {
            let client = Node::builder().secret_key(key).relays(Relays::None);
            Some(Arc::new(client.bind().await.map_err(|e| e.to_string())?))
        }
        None => None,
    };
    let gateway = match gateway {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = node
                .pair_gateway(&ticket)
                .await
                .map_err(|e| format!("pairing the back end: {e}"))?;
            keep(&gateway_file, &addr)?;
            used(&path)?;
            addr
        }
    };
    let mut home_addr = None;
    if let (Some(client), Some(home)) = (&client, home) {
        home_addr = Some(match home {
            Found::Kept(addr) => addr,
            Found::Ticket(ticket, path) => {
                let addr = client
                    .pair(&ticket)
                    .await
                    .map_err(|e| format!("pairing the client: {e}"))?;
                keep(&home_file, &addr)?;
                used(&path)?;
                addr
            }
        });
    }
    eprintln!(
        "serving as {} through the gateway {}",
        node.id().fmt_short(),
        gateway.id.fmt_short(),
    );
    if let Some(client) = &client {
        eprintln!("calling {} as {}", kuri_pub::APP, client.id().fmt_short());
    }

    let mut gateway_at = node.gateway_addr().expect("behind a gateway");
    let mut registration = node.registration().expect("behind a gateway");
    let stop = stopped();
    tokio::pin!(stop);
    let closed = node.closed();
    let client_closed = {
        let closed = client.as_deref().map(Node::closed);
        async {
            match closed {
                Some(closed) => closed.await,
                None => std::future::pending().await,
            }
        }
    };
    tokio::pin!(closed, client_closed);
    // `pub` is dialed until it answers once; Kuri Link dials it again by
    // itself after that. Until then every request is refused with `storage`.
    let dial = || {
        let (client, home) = (client.as_ref()?, home_addr.clone()?);
        Some(Box::pin(client.connect(home, kuri_pub::APP)))
    };
    let mut dialing = dial();
    let retry = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(retry);
    let mut waiting = false;
    let mut home_at: Option<tokio::sync::watch::Receiver<PeerAddr>> = None;
    let result = loop {
        tokio::select! {
            _ = &mut stop => break Ok(()),
            () = &mut closed => break Err("the back end's endpoint closed by itself".into()),
            () = &mut client_closed => break Err("the client's endpoint closed by itself".into()),
            changed = gateway_at.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
                let now = gateway_at.borrow_and_update().clone();
                if let Err(e) = keep(&gateway_file, &now) {
                    break Err(e);
                }
                eprintln!("the gateway is now at {now}");
            }
            changed = registration.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
                let now = registration.borrow_and_update().clone();
                told(matches!(now, Registration::Registered));
                eprintln!("{}", registered(&now));
            }
            found = async { dialing.as_mut().expect("dialing").await }, if dialing.is_some() => {
                dialing = None;
                match found {
                    Ok(pub_client) => {
                        home_at = pub_client.peer_addr_updates();
                        if let (Some(reached), Some(client)) = (reached, &client) {
                            reached(Home::new(Pub(pub_client), client));
                        }
                        eprintln!("reached {} through the gateway", kuri_pub::APP);
                    }
                    Err(e) => {
                        eprintln!(
                            "{} is out of reach, dialing again in {} seconds: {e}",
                            kuri_pub::APP,
                            RETRY.as_secs()
                        );
                        retry.as_mut().reset(tokio::time::Instant::now() + RETRY);
                        waiting = true;
                    }
                }
            }
            () = &mut retry, if waiting => {
                waiting = false;
                dialing = dial();
            }
            changed = async { home_at.as_mut().expect("following").changed().await }, if home_at.is_some() => {
                let Some(at) = home_at.as_mut().filter(|_| changed.is_ok()) else {
                    home_at = None;
                    continue;
                };
                let now = at.borrow_and_update().clone();
                if let Err(e) = keep(&home_file, &now) {
                    break Err(e);
                }
                eprintln!("the gateway, as the client reaches it, is now at {now}");
            }
        }
    };
    drop(dialing);
    node.shutdown().await;
    // Unless an app is being dialed just now; that ends with the program.
    if let Some(client) = client.and_then(Arc::into_inner) {
        client.shutdown().await;
    }
    result
}

fn registered(registration: &Registration) -> String {
    match registration {
        Registration::Registered => {
            "registered with the gateway: whoever is paired with it for this reaches it".into()
        }
        Registration::Refused(fault) => format!("the gateway refused it: {fault}"),
        _ => "not connected to the gateway; dialing it again".into(),
    }
}

/// Finishes on Ctrl-C or SIGTERM.
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    if let Ok(mut terminate) = signal(SignalKind::terminate()) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
