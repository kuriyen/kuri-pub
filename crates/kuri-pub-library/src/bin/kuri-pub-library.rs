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
//! host. Before the first start, put an admin's Kavita key in `admin` (mode
//! 0600), and the bridge makes each person a Kavita user the first time
//! their device asks, and keeps in `given` what it gave each; or put each
//! person in `persons` (mode 0600) by hand.

use std::path::Path;
use std::time::Duration;

use kuri_link::{Node, Registration, Relays};
use kuri_pub_client::home::{Found, find, keep, used};
use kuri_pub_library::cache::Cache;
use kuri_pub_library::config::{self, Config, Given, Persons};
use kuri_pub_library::disk::Disk;
use kuri_pub_library::kavita::Kavita;
use kuri_pub_library::service::Bridge;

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
    std::fs::create_dir_all(&config.state)
        .map_err(|e| format!("{}: {e}", config.state.display()))?;
    let persons_file = config.kept("persons");
    config::clear_unfinished(&persons_file)?;
    let admin = config::read_admin(&config.kept("admin"))?;
    let persons = if admin.is_some() && !persons_file.exists() {
        Persons::new()
    } else {
        config::read_persons(&persons_file)?
    };
    if persons.is_empty() && admin.is_none() {
        return Err(format!(
            "{} names no one, and there is no admin key to make anyone with: the library \
             would refuse every reader",
            persons_file.display()
        ));
    }
    let names: Vec<String> = persons.keys().map(|p| p.to_string()).collect();
    let kavita = Kavita::new(&config.kavita)?;
    let cache = Cache::open(&config.kept("cache"), config.cache_bytes())?;
    let given_file = config.kept("given");
    config::clear_unfinished(&given_file)?;
    // Only a record: without it, Kavita is asked what each person has.
    let given = config::read_given(&given_file).unwrap_or_else(|e| {
        eprintln!("kuri-pub-library: {e}: asking Kavita again what each person was given");
        Given::new()
    });
    let mut bridge =
        Bridge::new(kavita, persons, cache, config.page_width).remembering(given_file, given);
    let making = admin.is_some();
    if !making && config.readers.is_some() {
        eprintln!(
            "kuri-pub-library: [readers] is not applied: there is no admin key to make or \
             change anyone with"
        );
    }
    if let Some(admin) = admin {
        // No default of every library: who sees what is said, or the
        // bridge makes no one.
        let Some(readers) = config.readers.clone() else {
            return Err(format!(
                "{} is an admin key, and {} has no [readers]: say which libraries adults \
                 and minors are given before the bridge may make anyone",
                config.kept("admin").display(),
                Path::new(&path).display()
            ));
        };
        bridge = bridge.making_persons(admin, persons_file, readers);
    }
    if let Some(at) = &config.disk {
        // Mounted so that the bridge can write nothing there, or not used.
        let disk = Disk::open(&at.mount, &at.kavita)?;
        eprintln!(
            "kuri-pub-library: reading PDFs from {}, read-only",
            at.mount.display()
        );
        bridge = bridge.reading_disk(disk);
    }
    // Kavita's API is not promised stable between its releases: say which
    // one this is. Not reaching it yet is no reason not to start, nor to
    // wait long.
    match tokio::time::timeout(Duration::from_secs(10), bridge.check_version()).await {
        Ok(Ok(version)) => eprintln!("kuri-pub-library: Kavita {version}"),
        Ok(Err(e)) => eprintln!("kuri-pub-library: asking Kavita its version: {e}"),
        Err(_) => eprintln!("kuri-pub-library: Kavita did not say its version within 10 s"),
    }
    // A library named in [readers] that Kavita has not would leave every
    // person made without it: refused now. Kavita not answering is no
    // reason not to start; each making asks again, and makes no one
    // short of a library.
    match tokio::time::timeout(Duration::from_secs(10), bridge.check_readers()).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(name))) => {
            return Err(format!(
                "[readers] names the library {name:?}, and Kavita has none by that name"
            ));
        }
        Ok(Err(e)) => eprintln!("kuri-pub-library: checking [readers]' libraries: {e}"),
        Err(_) => eprintln!("kuri-pub-library: Kavita did not list its libraries within 10 s"),
    }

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
        "serving {} as {} through the gateway {}, for {}{}",
        kuri_pub::library::APP,
        node.id().fmt_short(),
        gateway.id.fmt_short(),
        if names.is_empty() {
            "no one yet".to_owned()
        } else {
            names.join(" ")
        },
        if making {
            ", making each new person a Kavita user"
        } else {
            ""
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
