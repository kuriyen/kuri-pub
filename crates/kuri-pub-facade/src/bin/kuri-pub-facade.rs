//! The facade on its own: serves the Kuri Link app `pub` through a home's
//! gateway, and passes every request on to a depot on another host.
//!
//! ```text
//! kuri-pub-facade --depot FILE [--depot-ticket-file PATH]
//!                 --gateway FILE [--gateway-ticket-file PATH] --key FILE
//! ```
//!
//! `--depot FILE` holds the depot's address. The first time, put a pairing
//! ticket from the depot (a depot that listens prints one at each start) in
//! the file `--depot-ticket-file` names: the facade pairs with the depot,
//! keeps its address in FILE, and removes the ticket. `--gateway FILE` and
//! `--gateway-ticket-file` do the same with a back-end ticket from the home's
//! gateway. So the same command line serves every start, as it must where it
//! is fixed, as in a Fuchsia component's manifest, and it names no host: both
//! addresses come from tickets, and each file follows its peer when the peer
//! tells of a new address.
//!
//! `--key FILE` keeps the facade's own key, and is created if it is new. The
//! depot and the gateway know the facade by it, so it has to outlive a
//! restart.
//!
//! The facade keeps nothing else. A depot it cannot reach does not stop it:
//! it answers each request with `storage` meanwhile, and dials the depot
//! every few seconds until it gets through. After that, Kuri Link dials the
//! depot again by itself whenever a request finds the connection lost.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use kuri_link::{Client, Node, PeerAddr, Registration, Relays, Ticket};
use kuri_pub_facade::Facade;

/// How long to wait before dialing a depot that was out of reach again.
const RETRY: Duration = Duration::from_secs(5);

const CLOSED: &str = "the network endpoint closed by itself";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-facade: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let mut depot_file: Option<PathBuf> = None;
    let mut depot_ticket: Option<PathBuf> = None;
    let mut gateway_file: Option<PathBuf> = None;
    let mut gateway_ticket: Option<PathBuf> = None;
    let mut key_file: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .map(PathBuf::from)
            .ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--depot" => depot_file = Some(value?),
            "--depot-ticket-file" => depot_ticket = Some(value?),
            "--gateway" => gateway_file = Some(value?),
            "--gateway-ticket-file" => gateway_ticket = Some(value?),
            "--key" => key_file = Some(value?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let depot_file =
        depot_file.ok_or("--depot FILE is required: where the depot's address is kept")?;
    let gateway_file =
        gateway_file.ok_or("--gateway FILE is required: where the gateway's address is kept")?;
    let key_file = key_file
        .ok_or("--key FILE is required: the depot and the gateway know the facade by its key")?;
    let key = kuri_link::load_or_create_key(&key_file)
        .map_err(|e| format!("--key {}: {e}", key_file.display()))?;

    // Both peers are found before anything binds, so a facade with nothing to
    // reach says so at once.
    let gateway = find("--gateway", &gateway_file, gateway_ticket.as_deref())?;
    let depot = find("--depot", &depot_file, depot_ticket.as_deref())?;

    let facade = Facade::new();
    let node = Node::builder()
        .secret_key(key.clone())
        .relays(Relays::None)
        .serve(kuri_pub::APP, facade.clone())
        .behind_gateway(gateway.addr().clone())
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    // The depot is dialed from a node of its own, which the depot knows by
    // the same key. A node behind a gateway gives each of its connections up
    // after a few seconds without a word from the peer, which suits the
    // gateway; a depot can go quiet that long in the middle of a stream, and
    // every stream it was serving would end early.
    let to_depot = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let gateway = match gateway {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = node
                .pair_gateway(&ticket)
                .await
                .map_err(|e| format!("pairing with the gateway: {e}"))?;
            keep(&gateway_file, &addr)?;
            used(&path, "gateway")?;
            addr
        }
    };
    let depot = match depot {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = to_depot
                .pair(&ticket)
                .await
                .map_err(|e| format!("pairing with the depot: {e}"))?;
            keep(&depot_file, &addr)?;
            used(&path, "depot")?;
            addr
        }
    };
    eprintln!(
        "serving {} as {} through the gateway {}, for the depot {}",
        kuri_pub::APP,
        node.id().fmt_short(),
        gateway.id.fmt_short(),
        depot.id.fmt_short(),
    );

    let mut gateway_at = node.gateway_addr().expect("behind a gateway");
    let mut registration = node.registration().expect("behind a gateway");
    let stop = stopped();
    tokio::pin!(stop);
    let closed = node.closed();
    tokio::pin!(closed);
    let depot_side_closed = to_depot.closed();
    tokio::pin!(depot_side_closed);
    type Dialing<'a> = Pin<Box<dyn Future<Output = Result<Client, kuri_link::Error>> + 'a>>;
    let dial = || -> Dialing<'_> { Box::pin(to_depot.connect(depot.clone(), kuri_pub::APP)) };
    let mut dialing: Option<Dialing<'_>> = Some(dial());
    let retry = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(retry);
    let mut waiting = false;
    let mut depot_at: Option<tokio::sync::watch::Receiver<PeerAddr>> = None;
    let result = loop {
        tokio::select! {
            _ = &mut stop => break Ok(()),
            () = &mut closed => break Err(CLOSED.to_owned()),
            () = &mut depot_side_closed => break Err(CLOSED.to_owned()),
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
                eprintln!("{}", registered(&now));
            }
            reached = async { dialing.as_mut().expect("dialing").await }, if dialing.is_some() => {
                dialing = None;
                match reached {
                    Ok(client) => {
                        depot_at = client.peer_addr_updates();
                        facade.reach(client);
                        eprintln!("reached the depot: requests pass to it");
                    }
                    Err(e) => {
                        eprintln!(
                            "the depot is out of reach, dialing again in {} seconds: {e}",
                            RETRY.as_secs()
                        );
                        retry.as_mut().reset(tokio::time::Instant::now() + RETRY);
                        waiting = true;
                    }
                }
            }
            () = &mut retry, if waiting => {
                waiting = false;
                dialing = Some(dial());
            }
            changed = async { depot_at.as_mut().expect("following").changed().await }, if depot_at.is_some() => {
                let Some(at) = depot_at.as_mut().filter(|_| changed.is_ok()) else {
                    depot_at = None;
                    continue;
                };
                let now = at.borrow_and_update().clone();
                if let Err(e) = keep(&depot_file, &now) {
                    break Err(e);
                }
                eprintln!("the depot is now at {now}");
            }
        }
    };
    drop(dialing);
    node.shutdown().await;
    to_depot.shutdown().await;
    result
}

/// How a peer is found at start: by a ticket to pair with it first, or at
/// the address kept from before.
enum Found {
    Ticket(Box<Ticket>, PathBuf),
    Kept(PeerAddr),
}

impl Found {
    fn addr(&self) -> &PeerAddr {
        match self {
            Found::Ticket(ticket, _) => &ticket.addr,
            Found::Kept(addr) => addr,
        }
    }
}

/// The peer that `flag FILE` keeps the address of, or the ticket in
/// `ticket`, if there is such a file: a ticket waiting there is for pairing
/// again, so it goes first.
fn find(flag: &str, file: &Path, ticket: Option<&Path>) -> Result<Found, String> {
    let ticket_flag = format!("{flag}-ticket-file");
    if let Some(path) = ticket {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                return text
                    .trim()
                    .parse()
                    .map(|t| Found::Ticket(Box::new(t), path.to_owned()))
                    .map_err(|e| format!("{ticket_flag} {}: {e}", path.display()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{ticket_flag} {}: {e}", path.display())),
        }
    }
    let peer = flag.trim_start_matches('-');
    let text = std::fs::read_to_string(file).map_err(|e| {
        format!(
            "{flag} {}: {e}; pair with the {peer} first ({ticket_flag})",
            file.display()
        )
    })?;
    text.trim()
        .parse()
        .map(Found::Kept)
        .map_err(|e| format!("{flag} {}: {e}", file.display()))
}

/// Keeps `addr` in `file`, whole or not at all: it is all the facade has to
/// find its peer by after a restart.
fn keep(file: &Path, addr: &PeerAddr) -> Result<(), String> {
    let mut next = file.as_os_str().to_owned();
    next.push(".next");
    let next = PathBuf::from(next);
    std::fs::write(&next, format!("{addr}\n"))
        .and_then(|()| std::fs::rename(&next, file))
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Removes a ticket that has paired: it pairs one device, once.
fn used(path: &Path, peer: &str) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| {
        format!(
            "paired with the {peer}, but removing the used ticket {} failed: {e}; \
             remove it, or the next start tries it again",
            path.display()
        )
    })
}

fn registered(registration: &Registration) -> String {
    match registration {
        Registration::Registered => {
            "registered with the gateway: devices paired with it reach this facade".into()
        }
        Registration::Refused(fault) => format!("the gateway refused this facade: {fault}"),
        _ => "not connected to the gateway; dialing it again".into(),
    }
}

/// Finishes when the facade is told to stop: Ctrl-C, or SIGTERM from a
/// supervisor. On Fuchsia, which has no signals, it never finishes: component
/// manager stops the facade by ending its process, and the facade has nothing
/// to lose by that.
async fn stopped() {
    #[cfg(target_os = "fuchsia")]
    std::future::pending::<()>().await;
    #[cfg(not(target_os = "fuchsia"))]
    {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut terminate) = signal(SignalKind::terminate()) {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
                return;
            }
        }
        let _ = tokio::signal::ctrl_c().await;
    }
}
