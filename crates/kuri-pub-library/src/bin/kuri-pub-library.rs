//! The bridge on its own: serves the Kuri Link app `pub-library` through a
//! home's gateway, in front of the home's Kavita.
//!
//! ```text
//! kuri-pub-library CONFIG
//! ```
//!
//! CONFIG is the file [`kuri_pub_library::config`] describes. The bridge
//! keeps its key, the gateway's address, its persons and its cache under its
//! `state`. The first time, leave there `gateway.ticket`, from the gateway's
//! `pair back-end`: it pairs once, is replaced by the address it gave, and
//! is removed; so the same command line serves every start, and it names no
//! host. In front of a Kavita that has no admin yet, the bridge makes itself
//! one; for one that has, put an admin's Kavita key in `admin` (mode 0600), or
//! each person in `persons` (mode 0600) by hand. It makes each person it does
//! not know a Kavita user the first time their device asks. The rest is an
//! owner's to say, in the app.

use std::path::Path;
use std::time::Duration;

use kuri_link::{Node, Registration, Relays};
use kuri_pub::Fault;
use kuri_pub_client::home::{Found, find, keep, used};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::Config;
use kuri_pub_library::disk::Disk;
use kuri_pub_library::kavita::Kavita;
use kuri_pub_library::rules;
use kuri_pub_library::service::Bridge;
use kuri_pub_library::state::{self, Files};

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-library: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err("usage: kuri-pub-library CONFIG".into());
    };
    let config = Config::read(Path::new(&path))?;
    if let Err(e) = state::open(&config.state) {
        // What is in it is closed all the same, or not read; and no admin is
        // made to be kept in it.
        eprintln!("kuri-pub-library: others may look into its state: {e}");
    }
    let files = Files::of(&config.state);
    files.clear_unfinished()?;
    if let Some(readers) = &config.readers {
        let whose = Path::new(&path).display();
        if rules::move_in(&files.rules, readers)? {
            eprintln!(
                "kuri-pub-library: who reads what is moved out of {whose}: an owner says it in \
                 the app from now on"
            );
        }
        eprintln!("kuri-pub-library: [readers] in {whose} is not read any more: take it out");
        if readers.adults {
            eprintln!(
                "kuri-pub-library: nor is its list of adults. Who is one is said once, for the \
                 whole home, to its gateway (docs/library.md, \"Moving over an installation \
                 from before\")"
            );
        }
    }
    let kavita = Kavita::new(&config.kavita)?;
    let cache = Cache::open(&config.kept("cache"), config.cache_bytes())?;
    let mut bridge = Bridge::open(kavita, files, cache, config.page_width)?;
    if let Some(at) = &config.disk {
        // Mounted so that the bridge can write nothing there, or not used.
        let mut disk = Disk::open(&at.mount, &at.kavita)?;
        if let Some(share) = &at.share {
            disk = disk.shared_as(share.clone());
        }
        eprintln!(
            "kuri-pub-library: reading PDFs from {}, read-only",
            at.mount.display()
        );
        bridge = bridge.reading_disk(disk);
    }
    // Kavita's API is not promised stable between its releases: say which
    // one this is. Not reaching it yet is no reason not to start, nor to
    // wait long.
    let look = async {
        if let Some(version) = bridge.check_version().await? {
            eprintln!("kuri-pub-library: Kavita {version}");
        }
        for name in bridge.missing().await? {
            eprintln!(
                "kuri-pub-library: Kavita has no library named {name:?}, which someone is to \
                 read: no one new is made a reader until it has, or an owner says otherwise"
            );
        }
        Ok::<(), Fault>(())
    };
    match tokio::time::timeout(Duration::from_secs(10), look).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("kuri-pub-library: asking Kavita what it is: {e}"),
        Err(_) => eprintln!("kuri-pub-library: Kavita did not say what it is within 10 s"),
    }
    let names: Vec<String> = bridge.readers().iter().map(|p| p.to_string()).collect();
    // For as long as Kavita takes: it may be starting for the first time.
    tokio::spawn(bridge.finding_admin());

    let key_path = config.kept("backend.key");
    let key = kuri_link::load_or_create_key(&key_path)
        .map_err(|e| format!("{}: {e}", key_path.display()))?;
    let gateway_file = config.kept("gateway");
    let gateway = find(&gateway_file, &config.kept("gateway.ticket"))?;
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .serve(kuri_pub::library::APP, bridge)
        .behind_gateway(gateway.addr().clone())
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
            used(&path)?;
            addr
        }
    };
    eprintln!(
        "serving {} as {} through the gateway {}, for {}",
        kuri_pub::library::APP,
        node.id().fmt_short(),
        gateway.id.fmt_short(),
        if names.is_empty() {
            "no one yet".to_owned()
        } else {
            names.join(" ")
        },
    );

    let mut gateway_at = node.gateway_addr().expect("behind a gateway");
    let mut registration = node.registration().expect("behind a gateway");
    let stop = stopped();
    tokio::pin!(stop);
    let closed = node.closed();
    tokio::pin!(closed);
    let result = loop {
        tokio::select! {
            _ = &mut stop => break Ok(()),
            () = &mut closed => break Err("the endpoint closed by itself".into()),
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
        }
    };
    node.shutdown().await;
    result
}

fn registered(registration: &Registration) -> String {
    match registration {
        Registration::Registered => {
            "registered with the gateway: devices paired with it reach the library".into()
        }
        Registration::Refused(fault) => format!("the gateway refused the library: {fault}"),
        _ => "not connected to the gateway; dialing it again".into(),
    }
}

/// Finishes on Ctrl-C, or SIGTERM on Unix.
async fn stopped() {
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
