//! Setup on its own: it keeps the home's gateway and services in step with
//! the household, and answers its owners as the Kuri Link app `pub-setup`.
//!
//! ```text
//! kuri-pub-setup CONFIG
//! kuri-pub-setup CONFIG METHOD [ARGS]
//! ```
//!
//! CONFIG is the file [`kuri_pub_setup::config`] describes. The second form
//! asks the setup that runs with CONFIG for METHOD, one of those in
//! [`kuri_pub_setup::contract`], with ARGS, its arguments as JSON, and
//! prints what it answers as JSON. It asks as whoever runs this machine and
//! as no person, which is how a home gets its first owner:
//!
//! ```text
//! kuri-pub-setup setup.toml add_person '{"person": "ana", "minor": false, "owner": true}'
//! kuri-pub-setup setup.toml pair '{"person": "ana", "role": "app"}'
//! ```

use std::path::Path;

use kuri_pub_setup::config::Config;
use kuri_pub_setup::{local, program};
use tokio::signal::unix::{SignalKind, signal};

const USAGE: &str = "usage: kuri-pub-setup CONFIG [METHOD [ARGS]]";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-setup: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (config, ask) = match args.as_slice() {
        [config] => (config, None),
        [config, method] => (config, Some((method, None))),
        [config, method, args] => (config, Some((method, Some(args)))),
        _ => return Err(USAGE.into()),
    };
    let config = Config::read(Path::new(config))?;
    if let Some((method, args)) = ask {
        let method = method.to_str().ok_or(USAGE)?;
        let args = args.map_or(Some("{}"), |args| args.to_str()).ok_or(USAGE)?;
        let args = serde_json::from_str(args).map_err(|e| format!("ARGS is not JSON: {e}"))?;
        let answer = local::ask(&config.state, method, args).await?;
        println!("{answer}");
        return Ok(());
    }
    let mut terminate = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let stop = async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    };
    program::run(config, stop).await
}
