//! The bridge on its own: serves the Kuri Link app `pub-tinker` through a
//! home's gateway.
//!
//! ```text
//! kuri-pub-tinker CONFIG
//! ```
//!
//! CONFIG is the file the crate's `config` module describes. The first time,
//! leave a ticket from the gateway's `pair back-end` in its `state` as
//! `gateway.ticket` ([`kuri_pub_client::resident`]). It runs as the user
//! whose assistant's programs it reaches, since no one else can.

#[cfg(not(unix))]
fn main() {
    eprintln!("kuri-pub-tinker: it runs on a Unix host");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-tinker: {e}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
async fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let (Some(config), None) = (args.next(), args.next()) else {
        return Err("usage: kuri-pub-tinker CONFIG".into());
    };
    let config = kuri_pub_tinker::config::Config::read(std::path::Path::new(&config))?;
    for (person, host) in &config.hosts {
        eprintln!("{person}'s assistant: {}", host.at.display());
    }
    let bridge = kuri_pub_tinker::service::Bridge::new(config.hosts);
    let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::tinker::APP, bridge);
    kuri_pub_client::resident::run_alone(&config.state, serve).await
}
