//! The previewer on its own: serves the Kuri Link app `pub-preview` through
//! a home's gateway, reads candidates from `pub` through the same gateway as
//! the service `previewer`, and shows them to browsers.
//!
//! ```text
//! kuri-pub-preview CONFIG
//! ```
//!
//! CONFIG is the file [`kuri_pub_preview::config`] describes. The first time,
//! leave two tickets from the gateway in its `state`
//! ([`kuri_pub_client::resident`]): `gateway.ticket` from `pair back-end`,
//! and `home.ticket` from pairing the service `previewer`.

#[cfg(not(unix))]
fn main() {
    eprintln!("kuri-pub-preview: it runs on a Unix host");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-preview: {e}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
async fn run() -> Result<(), String> {
    use kuri_pub_preview::config::Config;
    use kuri_pub_preview::files::Files;
    use kuri_pub_preview::service::Previewer;

    let mut args = std::env::args_os().skip(1);
    let (Some(config), None) = (args.next(), args.next()) else {
        return Err("usage: kuri-pub-preview CONFIG".into());
    };
    let config = Config::read(std::path::Path::new(&config))?;
    let dir = config.state.join("files");
    let files = Files::new(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let listen = config.settings.listen;
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("{listen}: {e}"))?;
    eprintln!("showing candidates at {}", config.settings.url);
    let previewer = Previewer::new(config.settings, files);
    let serve =
        |node: kuri_link::NodeBuilder| node.serve(kuri_pub::preview::APP, previewer.clone());
    let resident =
        kuri_pub_client::resident::run(&config.state, serve, |home| previewer.reach(home.depot));
    tokio::select! {
        ended = resident => ended,
        () = kuri_pub_preview::web::serve(previewer.clone(), listener) => unreachable!(),
    }
}
