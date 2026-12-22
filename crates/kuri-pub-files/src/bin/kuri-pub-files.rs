//! Runs pub's services on the machine that has the files, as the home's
//! setup asks (docs/files.md).
//!
//! ```text
//! kuri-pub-files CONFIG
//! kuri-pub-files prepare CONFIG
//! kuri-pub-files publish CONFIG KIND NAME VERSION TREE OUT CHANNEL
//! kuri-pub-files mark FOLDER
//! kuri-pub-files unmark FOLDER NAME
//! kuri-pub-files unit CONFIG
//! kuri-pub-files script CONFIG
//! kuri-pub-files check CONFIG
//! kuri-pub-files status CONFIG
//! kuri-pub-files end CONFIG
//! ```
//!
//! CONFIG is the file the crate's `config` module describes. The first time,
//! leave a ticket from the gateway's `pair back-end` in its `state` as
//! `own/gateway.ticket` ([`kuri_pub_client::resident`]).
//!
//! The next ones are the installer's, for before it first runs:
//! - `prepare` makes the folders that are not there, and has each service try
//!   its own.
//! - `publish` puts the version of OUT's files, built from the source TREE,
//!   in the depot's store, and points CHANNEL to it if that points nowhere
//!   yet.
//! - `mark` leaves a mark in FOLDER and prints its name and its text, by
//!   which the installer tells whether a share is that folder; `unmark`
//!   removes it.
//! - `unit` prints what has systemd start it at boot, `script` what has any
//!   other machine do so.
//!
//! The last ones are for while it runs:
//! - `check` reads the configuration, and changes nothing.
//! - `status` says how it and its services stand.
//! - `end` ends it, as the script does before the machine goes off.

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
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use kuri_pub::{Channel, Kind, Name, Version};
    use kuri_pub_files::child::{self, Release};
    use kuri_pub_files::config::{Config, OWN};
    use kuri_pub_files::keeper::Keeper;
    use kuri_pub_files::local::{self, Answer, Ask, Desk, Now, Paths};
    use kuri_pub_files::service::Files;
    use kuri_pub_files::{boot, mark};
    use tokio::time::{Instant, sleep};

    const USAGE: &str = "usage: kuri-pub-files CONFIG
       kuri-pub-files prepare CONFIG
       kuri-pub-files publish CONFIG KIND NAME VERSION TREE OUT CHANNEL
       kuri-pub-files mark FOLDER
       kuri-pub-files unmark FOLDER NAME
       kuri-pub-files unit CONFIG
       kuri-pub-files script CONFIG
       kuri-pub-files check CONFIG
       kuri-pub-files status CONFIG
       kuri-pub-files end CONFIG";

    /// The words that are commands, and so no file's name.
    const COMMANDS: [&str; 9] = [
        "prepare", "publish", "mark", "unmark", "unit", "script", "check", "status", "end",
    ];

    /// How long a program that was told to end is waited for.
    const PATIENCE: Duration = Duration::from_secs(60);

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
            [word] if COMMANDS.contains(&word) => Err(USAGE.into()),
            [config] => stay(config),
            ["prepare", config] => {
                let keeper = Keeper::open(read(config)?.0)?;
                wait_for(async move { keeper.prepare().await })
            }
            ["publish", config, ref release @ ..] => {
                let release = release_of(release)?;
                let keeper = Keeper::open(read(config)?.0)?;
                wait_for(async move { keeper.publish(release).await })
            }
            ["unit", config] => {
                print!("{}", boot::unit(&read(config)?.1)?);
                Ok(())
            }
            ["script", config] => {
                print!("{}", boot::script(&read(config)?.1)?);
                Ok(())
            }
            ["check", config] => {
                let (config, _) = read(config)?;
                let services: Vec<_> = config.services.keys().map(|s| s.as_str()).collect();
                println!("it can run: {}", services.join(", "));
                Ok(())
            }
            ["status", config] => wait_for(status(read(config)?.1)),
            ["end", config] => wait_for(end(read(config)?.1)),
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

    fn wait_for<T>(it: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        let threads = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        threads.block_on(it)
    }

    /// The configuration, and where this program is with it.
    fn read(config: &str) -> Result<(Config, Paths), String> {
        let program = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
        let at = std::path::absolute(config).map_err(|e| format!("{config}: {e}"))?;
        let config = Config::read(&at)?;
        let paths = Paths {
            own: config.state.join(OWN),
            program,
            config: at,
        };
        Ok((config, paths))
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

    /// Keeps the services until this program is told to end.
    fn stay(config: &str) -> Result<(), String> {
        let (config, paths) = read(config)?;
        let keeper = Arc::new(Keeper::open(config)?);
        wait_for(keep(paths, keeper.clone()))?;
        // The kernel lets go of the state, once this process is gone: whoever
        // waits for that then knows that it is.
        std::mem::forget(keeper);
        Ok(())
    }

    async fn keep(paths: Paths, keeper: Arc<Keeper>) -> Result<(), String> {
        let own = paths.own;
        let desk = Desk::new(keeper.clone());
        let listening = desk.listen(&own)?;
        keeper.begin().await;
        let files = Files(keeper.clone());
        let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::files::APP, files);
        let registered = |is| desk.registered(is);
        let result = kuri_pub_client::resident::run_alone_telling(&own, serve, registered).await;
        drop(listening);
        keeper.end().await;
        result
    }

    /// Says how the program that runs stands, and fails if none does.
    async fn status(at: Paths) -> Result<(), String> {
        let Some(now) = local::standing(&at.own).await? else {
            return Err("it does not run".into());
        };
        for line in said(&now) {
            println!("{line}");
        }
        Ok(())
    }

    fn said(now: &Now) -> Vec<String> {
        let reached = |is| {
            if is {
                "registered with the gateway"
            } else {
                "not connected to the gateway"
            }
        };
        let mut all = vec![format!("this program: {}", reached(now.registered))];
        for service in &now.services {
            let is = match (service.paired, service.up) {
                (false, _) => "not started by setup",
                (true, false) => "it ended, and is started again",
                (true, true) => reached(service.registered),
            };
            all.push(format!("{}: {is}", service.service));
        }
        all
    }

    /// Whether it is so that none runs, where none answers.
    fn none_runs(at: &Paths) -> Result<(), String> {
        if Keeper::is_free(&at.own)? {
            return Ok(());
        }
        Err("something has its state and does not answer: ask again in a minute".into())
    }

    /// Ends the program that runs, if one does, and waits until it has.
    async fn end(at: Paths) -> Result<(), String> {
        match local::ask(&at.own, &Ask::End).await? {
            // There is nothing left to end.
            None => return none_runs(&at),
            Some(Answer::Done(_)) => {}
            Some(other) => return Err(refused(other)),
        }
        let until = Instant::now() + PATIENCE;
        while !Keeper::is_free(&at.own)? {
            if Instant::now() > until {
                return Err(format!("it has not ended in {} s", PATIENCE.as_secs()));
            }
            sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    fn refused(answer: Answer) -> String {
        match answer {
            Answer::Failed(why) => why,
            other => format!("it answers {other:?}"),
        }
    }
}
