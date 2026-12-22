//! Runs pub's services on the machine that has the files, as the home's
//! setup asks (docs/files.md).
//!
//! ```text
//! kuri-pub-files CONFIG
//! kuri-pub-files prepare CONFIG
//! kuri-pub-files publish CONFIG KIND NAME VERSION TREE OUT CHANNEL
//! kuri-pub-files mark FOLDER
//! kuri-pub-files unmark FOLDER NAME
//! ```
//!
//! CONFIG is the file the crate's `config` module describes. The first time,
//! leave a ticket from the gateway's `pair back-end` in its `state` as
//! `own/gateway.ticket` ([`kuri_pub_client::resident`]).
//!
//! The others are the installer's, for before it first runs:
//! - `prepare` makes the folders that are not there, and has each service try
//!   its own.
//! - `publish` puts the version of OUT's files, built from the source TREE,
//!   in the depot's store, and points CHANNEL to it if that points nowhere
//!   yet.
//! - `mark` leaves a mark in FOLDER and prints its name and its text, by
//!   which the installer tells whether a share is that folder; `unmark`
//!   removes it.

fn main() {
    #[cfg(target_os = "linux")]
    let ended = linux::run();
    #[cfg(not(target_os = "linux"))]
    let ended: Result<(), String> = Err("it runs on Linux".into());
    if let Err(e) = ended {
        eprintln!("kuri-pub-files: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use kuri_pub::{Channel, Kind, Name, Version};
    use kuri_pub_files::child::{self, Release};
    use kuri_pub_files::config::{Config, OWN};
    use kuri_pub_files::keeper::Keeper;
    use kuri_pub_files::mark;
    use kuri_pub_files::service::Files;

    const USAGE: &str = "usage: kuri-pub-files CONFIG
       kuri-pub-files prepare CONFIG
       kuri-pub-files publish CONFIG KIND NAME VERSION TREE OUT CHANNEL
       kuri-pub-files mark FOLDER
       kuri-pub-files unmark FOLDER NAME";

    pub fn run() -> Result<(), String> {
        let args: Result<Vec<String>, _> = std::env::args_os()
            .skip(1)
            .map(|a| a.into_string())
            .collect();
        let args = args.map_err(|a| format!("{} is not UTF-8", a.display()))?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args[..] {
            [child::AS_SERVICE] => {
                // Said by itself: who hears it puts the service's name first.
                if let Err(e) = child::main() {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
                Ok(())
            }
            // One of the words by itself is a mistake, not a file.
            ["prepare" | "publish" | "mark" | "unmark"] => Err(USAGE.into()),
            [config] => wait_for(keep(open(config)?)),
            ["prepare", config] => {
                let (_, keeper) = open(config)?;
                wait_for(async move { keeper.prepare().await })
            }
            ["publish", config, ref release @ ..] => {
                let release = release_of(release)?;
                let (_, keeper) = open(config)?;
                wait_for(async move { keeper.publish(release).await })
            }
            ["mark", dir] => {
                let left = mark::leave(Path::new(dir));
                let left = left.map_err(|e| format!("{dir}: {e}"))?;
                println!("{} {}", left.name, left.text);
                Ok(())
            }
            ["unmark", dir, name] => {
                mark::remove(Path::new(dir), name).map_err(|e| format!("{dir}: {e}"))
            }
            _ => Err(USAGE.into()),
        }
    }

    fn wait_for(it: impl Future<Output = Result<(), String>>) -> Result<(), String> {
        let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        threads.block_on(it)
    }

    /// The program's own folder, and its services, none of them started.
    fn open(config: &str) -> Result<(PathBuf, Keeper), String> {
        let config = Config::read(Path::new(config))?;
        let own = config.state.join(OWN);
        Ok((own, Keeper::open(config)?))
    }

    fn release_of(args: &[&str]) -> Result<Release, String> {
        let &[kind, name, version, tree, out, channel] = args else {
            return Err(USAGE.into());
        };
        // The service's process stands elsewhere.
        let whole = |path| std::path::absolute(path).map_err(|e| format!("{path}: {e}"));
        Ok(Release {
            kind: Kind::new(kind).map_err(|e| e.to_string())?,
            name: Name::new(name).map_err(|e| e.to_string())?,
            version: Version::new(version).map_err(|e| e.to_string())?,
            tree: whole(tree)?,
            out: whole(out)?,
            channel: Channel::new(channel).map_err(|e| e.to_string())?,
        })
    }

    async fn keep((own, keeper): (PathBuf, Keeper)) -> Result<(), String> {
        let keeper = Arc::new(keeper);
        keeper.begin().await;
        let files = Files(keeper.clone());
        let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::files::APP, files);
        let result = kuri_pub_client::resident::run_alone(&own, serve).await;
        keeper.end().await;
        result
    }
}
