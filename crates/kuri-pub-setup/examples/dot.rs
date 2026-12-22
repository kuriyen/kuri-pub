//! For trying a home before kuri-dot serves its log as setup needs it, and
//! for nothing else: it forgets everything when it stops.
//!
//! It stands in for kuri-dot's log. It serves the app `dot` through the
//! home's gateway, to setup alone, by kuri-dot's rules and with an agent's
//! tickets, which kuri-dot does not take yet. It keeps the log in memory, and
//! has no chat.
//!
//! ```text
//! cargo run -p kuri-pub-setup --example dot -- DIR
//! ```
//!
//! DIR keeps its key and where the gateway is. The first time, leave a ticket
//! from the gateway's `pair back-end` there as `gateway.ticket`. How the rest
//! of the home is started is in `docs/setup.md`, "Trying a home".
//!
//! Setup and the gateway keep the household they were brought to, so a home
//! whose log is gone does not go on: setup says that the log ends before what
//! it has taken in. Begin again with empty directories for all three.

#[path = "../tests/dot/mod.rs"]
mod dot;

use std::path::Path;

use kuri_link::NodeBuilder;
use kuri_pub_setup::log;

#[tokio::main]
async fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(dir), None) = (args.next(), args.next()) else {
        eprintln!("usage: dot DIR");
        std::process::exit(2);
    };
    eprintln!("a household's log for trying: it is forgotten when this stops");
    let serve = |node: NodeBuilder| node.serve(log::APP, dot::Served::default());
    if let Err(e) = kuri_pub_client::resident::run_alone(Path::new(&dir), serve).await {
        eprintln!("dot: {e}");
        std::process::exit(1);
    }
}
