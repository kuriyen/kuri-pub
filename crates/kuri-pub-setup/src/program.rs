//! The program `kuri-pub-setup`, from its configuration.
//!
//! In `state`, which no other user may open, it keeps:
//!
//! | Path | What |
//! |---|---|
//! | `household.json` | what it knows ([`state`](crate::state)); lost, it is made again from the household's log |
//! | `backend.key` | the key owners reach it by, behind the gateway |
//! | `client.key` | the key it calls the log and the services with |
//! | `control` | the socket [`local`] answers on |
//! | `lock` | held for as long as it runs, so that two never do |
//!
//! Either key lost, a new one is made. The gateway goes on naming the old
//! one as the back end that serves setup's app, until it is unpaired there.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use kuri_link::NodeKey;
use tokio::sync::watch;

use crate::catalog::Catalog;
use crate::config::Config;
use crate::gateway::Socket;
use crate::link::{self, Services};
use crate::local;
use crate::runner::{Runner, View};
use crate::service::Setup;
use crate::state::{Directory, ReadError, Store};

/// Runs setup until `stop`. What happens is said on standard error.
pub async fn run(config: Config, stop: impl Future<Output = ()>) -> Result<(), String> {
    let state = &config.state;
    let at = |path: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let own = Directory::own(state).map_err(|e| at(state, &e))?;
    let key = |name: &str| -> Result<NodeKey, String> {
        let path = state.join(name);
        kuri_link::load_or_create_key(&path).map_err(|e| at(&path, &e))
    };
    let (backend, client) = (key("backend.key")?, key("client.key")?);

    let catalog = Catalog::new(config.apps);
    let gateway = Socket::of(&config.gateway);
    let services = Services::new(client, gateway.clone(), catalog.clone()).await?;
    let start = || {
        Runner::new(
            services.clone(),
            gateway.clone(),
            services.clone(),
            catalog.clone(),
            Store::new(own.clone()),
        )
    };
    let started = match start() {
        Err(ReadError::Unreadable(why)) => {
            eprintln!("{why}: set aside, and read again from the household's log");
            let store = Store::new(own.clone());
            store.set_aside().map_err(|e| at(state, &e))?;
            start()
        }
        started => started,
    };
    let (runner, handle) = started.map_err(|e| at(state, &e))?;
    let views = handle.views();
    let setup = Setup::new(handle, catalog, config.pages);
    let socket = local::listen(state).map_err(|e| at(&state.join(local::CONTROL), &e))?;
    tokio::select! {
        // Stopped between any two steps, it goes on from there when it is
        // started again.
        () = stop => Ok(()),
        () = runner.run() => Err("nothing asks setup for anything any more".into()),
        () = link::serve(backend, gateway, setup.clone()) => Err("setup is served no more".into()),
        () = local::serve(socket, setup) => Err("the control socket is gone".into()),
        () = say(views) => Err("setup stopped by itself".into()),
    }
}

/// Says on standard error where setup stands, as it changes.
async fn say(mut views: watch::Receiver<Arc<View>>) {
    let (mut said, mut trouble) = (None, None);
    loop {
        let view = views.borrow_and_update().clone();
        if trouble != view.trouble {
            match &view.trouble {
                Some(why) => eprintln!("setup cannot go on: {why}"),
                None => eprintln!("setup goes on"),
            }
            trouble.clone_from(&view.trouble);
        }
        if said != Some((view.number, view.done)) {
            let (number, done) = (view.number, view.done);
            eprintln!("the household is at change {number}, done up to {done}");
            said = Some((number, done));
        }
        if views.changed().await.is_err() {
            return;
        }
    }
}
