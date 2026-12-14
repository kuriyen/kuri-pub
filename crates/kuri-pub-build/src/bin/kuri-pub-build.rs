//! The builder on its own: serves the Kuri Link app `pub-build` through a
//! home's gateway, and calls `pub` through the same gateway as a device.
//!
//! ```text
//! kuri-pub-build CONFIG
//! ```
//!
//! CONFIG is the file [`kuri_pub_build::config`] describes; it names every
//! path, and the builder keeps its keys and both of the gateway's addresses
//! under its `state`. The first time, leave two tickets from the gateway
//! there: `gateway.ticket` from `pair back-end`, for the back end that
//! serves `pub-build`, and `home.ticket` from pairing a device, for the
//! client that calls `pub`. Each pairs once, is replaced by the address it
//! gave, and is removed; so the same command line serves every start, and
//! it names no host.
//!
//! The two are separate nodes with separate keys (builder.md, "Where it
//! runs"): a node behind a gateway gives each of its connections up after a
//! few seconds without a word from the peer, and a depot can go that quiet
//! in the middle of a stream.

#[cfg(not(unix))]
fn main() {
    eprintln!("kuri-pub-build: the agent's confinement needs a Unix host");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    if let Err(e) = unix::run().await {
        eprintln!("kuri-pub-build: {e}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
mod unix {
    use std::path::Path;
    use std::time::Duration;

    use kuri_link::{Node, PeerAddr, Registration, Relays};
    use kuri_pub_build::config::Config;
    use kuri_pub_build::service::Builder;
    use kuri_pub_client::Pub;
    use kuri_pub_client::home::{Found, find, keep, used};

    /// How long to wait before dialing a home that was out of reach again.
    const RETRY: Duration = Duration::from_secs(5);

    pub async fn run() -> Result<(), String> {
        let mut args = std::env::args_os().skip(1);
        let (Some(config), None) = (args.next(), args.next()) else {
            return Err("usage: kuri-pub-build CONFIG".into());
        };
        let config = Config::read(Path::new(&config))?;
        std::fs::create_dir_all(&config.state)
            .map_err(|e| format!("{}: {e}", config.state.display()))?;
        let key = |name| {
            let path = config.kept(name);
            kuri_link::load_or_create_key(&path).map_err(|e| format!("{}: {e}", path.display()))
        };
        let (backend_key, client_key) = (key("backend.key")?, key("client.key")?);
        let (gateway_file, home_file) = (config.kept("gateway"), config.kept("home"));
        // Both are found before anything binds, so a builder with nothing to
        // reach says so at once.
        let gateway = find(&gateway_file, &config.kept("gateway.ticket"))?;
        let home = find(&home_file, &config.kept("home.ticket"))?;

        let proxy = config
            .proxy()
            .map_err(|e| format!("the agent's proxy: {e}"))?;
        let builder = Builder::new(config.settings(proxy));
        // One Kuri Link app per app whose pages may ask, so a page's pairing
        // reaches its own app's builder and no other's.
        let mut node = Node::builder().secret_key(backend_key).relays(Relays::None);
        for (app, kind, name) in config.served() {
            node = node.serve(&app, builder.served_for(Some((kind, name))));
        }
        if config.unbound {
            node = node.serve(kuri_pub::chat::APP, builder.served_for(None));
        }
        let node = node
            .behind_gateway(gateway.addr().clone())
            .bind()
            .await
            .map_err(|e| e.to_string())?;
        let client = Node::builder()
            .secret_key(client_key)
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
                    .map_err(|e| format!("pairing the back end: {e}"))?;
                keep(&gateway_file, &addr)?;
                used(&path)?;
                addr
            }
        };
        let home = match home {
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
        };
        let mut apps: Vec<String> = config.served().into_iter().map(|(app, ..)| app).collect();
        if config.unbound {
            apps.push(kuri_pub::chat::APP.to_owned());
        }
        eprintln!(
            "serving {} as {} through the gateway {}; calling {} as {}",
            apps.join(" "),
            node.id().fmt_short(),
            gateway.id.fmt_short(),
            kuri_pub::APP,
            client.id().fmt_short(),
        );

        let mut gateway_at = node.gateway_addr().expect("behind a gateway");
        let mut registration = node.registration().expect("behind a gateway");
        let stop = stopped();
        tokio::pin!(stop);
        let (closed, client_closed) = (node.closed(), client.closed());
        tokio::pin!(closed, client_closed);
        // `pub` is dialed until it answers once; Kuri Link dials it again by
        // itself after that. Until then `chat` is refused with `storage`.
        let dial = || client.connect(home.clone(), kuri_pub::APP);
        let mut dialing = Some(Box::pin(dial()));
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
                    eprintln!("{}", registered(&now));
                }
                reached = async { dialing.as_mut().expect("dialing").await }, if dialing.is_some() => {
                    dialing = None;
                    match reached {
                        Ok(pub_client) => {
                            home_at = pub_client.peer_addr_updates();
                            builder.reach(Pub(pub_client));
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
                    dialing = Some(Box::pin(dial()));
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
        client.shutdown().await;
        result
    }

    fn registered(registration: &Registration) -> String {
        match registration {
            Registration::Registered => {
                "registered with the gateway: devices paired with it reach this builder".into()
            }
            Registration::Refused(fault) => format!("the gateway refused this builder: {fault}"),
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
}
