//! `kuri-pub-drive CONFIG`: serves the places CONFIG names as the Kuri Link
//! app `pub-drive`, registered with the home's gateway as a back end.
//!
//! As the library's bridge, it keeps its key and the gateway's address in
//! the config's `state`, and pairs once from a back-end ticket left there as
//! `gateway.ticket`. It answers only through the gateway, whose claims say
//! whose device is asking: a facade does not pass drive requests on, since
//! it would not carry who the caller is.

use std::path::Path;

use kuri_link::{Node, Registration, Relays};
use kuri_pub_client::home::{Found, find, keep, used};
use kuri_pub_drive::config::{Config, Folder};
use kuri_pub_drive::service::Drive;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-drive: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err("usage: kuri-pub-drive CONFIG".into());
    };
    let config = Config::read(Path::new(&path))?;
    std::fs::create_dir_all(&config.state)
        .map_err(|e| format!("{}: {e}", config.state.display()))?;
    let places: Vec<String> = config
        .places
        .iter()
        .map(|p| match &p.folder {
            Folder::Shared(at) => format!("{} ({})", p.name, at.display()),
            Folder::PerPerson(at) => format!("{} ({}/<person>)", p.name, at.display()),
        })
        .collect();
    let key_path = config.kept("backend.key");
    let gateway_file = config.kept("gateway");
    let gateway = find(&gateway_file, &config.kept("gateway.ticket"))?;
    let drive = Drive::new(config)?;

    let key = kuri_link::load_or_create_key(&key_path)
        .map_err(|e| format!("{}: {e}", key_path.display()))?;
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .serve(kuri_pub::drive::APP, drive)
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
        "serving {} as {} through the gateway {}: {}",
        kuri_pub::drive::APP,
        node.id().fmt_short(),
        gateway.id.fmt_short(),
        places.join(", "),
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
            "registered with the gateway: devices paired with it reach the drive".into()
        }
        Registration::Refused(fault) => format!("the gateway refused the drive: {fault}"),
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
