//! Runs pub's services on the machine that has the files, as the home's
//! setup asks (docs/files.md).
//!
//! ```text
//! kuri-pub-files CONFIG
//! ```
//!
//! CONFIG is the file the crate's `config` module describes. The first time,
//! leave a ticket from the gateway's `pair back-end` in its `state` as
//! `own/gateway.ticket` ([`kuri_pub_client::resident`]).

fn main() {
    #[cfg(target_os = "linux")]
    let ended = run();
    #[cfg(not(target_os = "linux"))]
    let ended: Result<(), String> = Err("it runs on Linux".into());
    if let Err(e) = ended {
        eprintln!("kuri-pub-files: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), String> {
    use kuri_pub_files::child;
    use kuri_pub_files::config::Config;

    let mut args = std::env::args_os().skip(1);
    let (Some(first), None) = (args.next(), args.next()) else {
        return Err("usage: kuri-pub-files CONFIG".into());
    };
    if first == child::AS_SERVICE {
        return child::main();
    }
    let config = Config::read(std::path::Path::new(&first))?;
    let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    threads.block_on(keep(config))
}

#[cfg(target_os = "linux")]
async fn keep(config: kuri_pub_files::config::Config) -> Result<(), String> {
    use std::sync::Arc;

    use kuri_pub_files::config::OWN;
    use kuri_pub_files::keeper::Keeper;
    use kuri_pub_files::service::Files;

    let own = config.state.join(OWN);
    let keeper = Arc::new(Keeper::open(config)?);
    keeper.begin().await;
    let files = Files(keeper.clone());
    let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::files::APP, files);
    let result = kuri_pub_client::resident::run_alone(&own, serve).await;
    keeper.end().await;
    result
}
