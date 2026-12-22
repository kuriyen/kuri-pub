//! The builder on its own: serves the Kuri Link app `pub-build:KIND:NAME` of
//! each app it may change through a home's gateway, and calls `pub` through
//! the same gateway as the service `builder`.
//!
//! ```text
//! kuri-pub-build CONFIG
//! ```
//!
//! CONFIG is the file [`kuri_pub_build::config`] describes; it names every
//! path, and the builder keeps its keys and both of the gateway's addresses
//! under its `state`. The first time, leave two tickets from the gateway
//! there ([`kuri_pub_client::resident`]): `gateway.ticket` from `pair
//! back-end`, for the back end that serves those apps, and `home.ticket` from
//! pairing the service `builder`, for the client that calls `pub`.

#[cfg(not(unix))]
fn main() {
    eprintln!("kuri-pub-build: the build's confinement needs a Unix host");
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

    use kuri_pub_build::config::Config;
    use kuri_pub_build::service::Builder;
    use kuri_pub_client::resident;

    pub async fn run() -> Result<(), String> {
        let mut args = std::env::args_os().skip(1);
        let (Some(config), None) = (args.next(), args.next()) else {
            return Err("usage: kuri-pub-build CONFIG".into());
        };
        let config = Config::read(Path::new(&config))?;
        let builder = Builder::new(config.settings())
            .map_err(|e| format!("{}: {e}", config.kept("jobs").display()))?;
        let served = config.served();
        let apps: Vec<&str> = served.iter().map(|(app, ..)| app.as_str()).collect();
        eprintln!("building {}", apps.join(" "));
        // One Kuri Link app per app, so an agent's pairing reaches the
        // builder for that app and no other.
        let serve = |node| {
            served
                .iter()
                .fold(node, |node: kuri_link::NodeBuilder, (app, kind, name)| {
                    node.serve(app, builder.served_for(kind.clone(), name.clone()))
                })
        };
        resident::run(&config.state, serve, |depot| builder.reach(depot)).await
    }
}
