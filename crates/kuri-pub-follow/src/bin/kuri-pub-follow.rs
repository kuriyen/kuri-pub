//! The follower on its own: keeps the directories a web server serves at
//! the versions their channels point at.
//!
//! ```text
//! kuri-pub-follow CONFIG
//! ```
//!
//! CONFIG is the file [`kuri_pub_follow::config`] describes. The first
//! time, leave a device ticket from the home's gateway at `home.ticket`
//! under its `state`: the follower pairs with it once, keeps the address,
//! and removes the ticket. It then looks at each channel every few
//! seconds, and says each version it starts serving. A look that fails is
//! said and tried again at the next; what is served stays as it was.

#[cfg(not(unix))]
fn main() {
    eprintln!("kuri-pub-follow: it serves through symbolic links, which need a Unix host");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    if let Err(e) = unix::run().await {
        eprintln!("kuri-pub-follow: {e}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::HashMap;
    use std::path::Path;

    use kuri_link::{Node, Relays};
    use kuri_pub_client::Pub;
    use kuri_pub_client::home::{Found, find, keep, used};
    use kuri_pub_follow::config::Config;

    pub async fn run() -> Result<(), String> {
        let mut args = std::env::args_os().skip(1);
        let (Some(config), None) = (args.next(), args.next()) else {
            return Err("usage: kuri-pub-follow CONFIG".into());
        };
        let config = Config::read(Path::new(&config))?;
        std::fs::create_dir_all(&config.state)
            .map_err(|e| format!("{}: {e}", config.state.display()))?;
        let key_file = config.state.join("client.key");
        let key = kuri_link::load_or_create_key(&key_file)
            .map_err(|e| format!("{}: {e}", key_file.display()))?;
        let home_file = config.state.join("home");
        let home = find(&home_file, &config.state.join("home.ticket"))?;
        let node = Node::builder()
            .secret_key(key)
            .relays(Relays::None)
            .bind()
            .await
            .map_err(|e| e.to_string())?;
        let home = match home {
            Found::Kept(addr) => addr,
            Found::Ticket(ticket, path) => {
                let addr = node
                    .pair(&ticket)
                    .await
                    .map_err(|e| format!("pairing: {e}"))?;
                keep(&home_file, &addr)?;
                used(&path)?;
                addr
            }
        };
        eprintln!(
            "following {} as {}",
            config
                .follows
                .iter()
                .map(|f| format!(
                    "{} {} {} at {}",
                    f.kind,
                    f.name,
                    f.channel,
                    f.root.display()
                ))
                .collect::<Vec<_>>()
                .join(", "),
            node.id().fmt_short()
        );

        let stop = stopped();
        tokio::pin!(stop);
        let mut tick = tokio::time::interval(config.every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut client: Option<Pub> = None;
        // The last thing said about each root, so a failure that goes on is
        // said once, not every few seconds.
        let mut said: HashMap<usize, String> = HashMap::new();
        loop {
            tokio::select! {
                _ = &mut stop => break,
                _ = tick.tick() => {}
            }
            let pub_client = match &client {
                Some(c) => c.clone(),
                None => match node.connect(home.clone(), kuri_pub::APP).await {
                    Ok(c) => {
                        eprintln!("reached {} through the gateway", kuri_pub::APP);
                        client.insert(Pub(c)).clone()
                    }
                    Err(e) => {
                        let line = format!("{} is out of reach: {e}", kuri_pub::APP);
                        if said.get(&usize::MAX) != Some(&line) {
                            eprintln!("{line}");
                            said.insert(usize::MAX, line);
                        }
                        continue;
                    }
                },
            };
            for (i, follow) in config.follows.iter().enumerate() {
                let line = match follow.once(&pub_client).await {
                    Ok(None) => continue,
                    Ok(Some(m)) => format!(
                        "{} at {}: serving {} {}",
                        follow.channel,
                        follow.root.display(),
                        m.name(),
                        m.version()
                    ),
                    Err(f) => format!("{} at {}: {f}", follow.channel, follow.root.display()),
                };
                if said.get(&i) != Some(&line) {
                    eprintln!("{line}");
                    said.insert(i, line);
                }
            }
        }
        node.shutdown().await;
        Ok(())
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
