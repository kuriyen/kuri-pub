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
//! kuri-pub-files update CONFIG PROGRAM [SECONDS]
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
//! - `update` puts another version of it in its place, and keeps this one. If
//!   the other does not come up in SECONDS, 120 unless said, this one goes on.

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
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use kuri_pub::{Channel, Kind, Name, Version};
    use kuri_pub_files::child::{self, Release};
    use kuri_pub_files::config::{Config, OWN};
    use kuri_pub_files::keeper::Keeper;
    use kuri_pub_files::local::{self, Answer, Ask, Desk, Now, Paths};
    use kuri_pub_files::service::Files;
    use kuri_pub_files::update::{Next, ON_TRIAL, WITHIN};
    use kuri_pub_files::{boot, mark};
    use tokio::signal::unix::{SignalKind, signal};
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
       kuri-pub-files end CONFIG
       kuri-pub-files update CONFIG PROGRAM [SECONDS]";

    /// The words that are commands, and so no file's name.
    const COMMANDS: [&str; 10] = [
        "prepare", "publish", "mark", "unmark", "unit", "script", "check", "status", "end",
        "update",
    ];

    /// How long a program that was told to end, or that begins again, is
    /// waited for.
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
            [config] => stay(config, false),
            [ON_TRIAL, config] => stay(config, true),
            ["prepare", config] => {
                let keeper = Keeper::open(read_safe(config)?.0)?;
                wait_for(async move { keeper.prepare().await })
            }
            ["publish", config, ref release @ ..] => {
                let release = release_of(release)?;
                let keeper = Keeper::open(read(config)?.0)?;
                wait_for(async move { keeper.publish(release).await })
            }
            ["unit", config] => {
                print!("{}", boot::unit(&read_safe(config)?.1)?);
                Ok(())
            }
            ["script", config] => {
                print!("{}", boot::script(&read_safe(config)?.1)?);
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
            ["update", config, program] => wait_for(update(read(config)?.1, program, WITHIN)),
            ["update", config, program, seconds] => {
                let seconds = seconds.parse().map_err(|_| USAGE)?;
                wait_for(update(read(config)?.1, program, seconds))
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

    /// The same, for what has root run this program, now or at every boot.
    fn read_safe(config: &str) -> Result<(Config, Paths), String> {
        let (config, paths) = read(config)?;
        paths.are_roots_alone()?;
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

    /// Keeps the services until this program is told to end. If it ended for
    /// a newer one, it begins again, as whichever has its name now.
    fn stay(config: &str, on_trial: bool) -> Result<(), String> {
        let (config, paths) = read_safe(config)?;
        let program = paths.program.clone();
        let keeper = Arc::new(Keeper::open(config)?);
        match wait_for(keep(paths, keeper.clone(), on_trial))? {
            Next::End => {
                // The kernel lets go of the state, once this process is gone:
                // whoever waits for that then knows that it is.
                std::mem::forget(keeper);
                Ok(())
            }
            Next::Again => {
                let mut args = std::env::args_os();
                let mut command = std::process::Command::new(&program);
                if let Some(name) = args.next() {
                    command.arg0(name);
                }
                // The same process goes on, so whatever keeps it sees none
                // of this. It comes back only if that fails.
                let e = command.args(args).exec();
                Err(format!("{}: {e}", program.display()))
            }
        }
    }

    async fn keep(paths: Paths, keeper: Arc<Keeper>, on_trial: bool) -> Result<Next, String> {
        if on_trial {
            child::end_with_the_program();
        }
        let own = paths.own.clone();
        let desk = Desk::new(paths, keeper.clone(), on_trial);
        let listening = desk.listen()?;
        keeper.begin().await;
        let files = Files(keeper.clone());
        let serve = |node: kuri_link::NodeBuilder| node.serve(kuri_pub::files::APP, files);
        let registered = |is| desk.registered(is);
        let result = kuri_pub_client::resident::run_alone_telling(&own, serve, registered).await;
        // Whatever listened to this has ended, and it may come once more.
        let told_to_end = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
        // Now, and not once all has ended: one told to end while an update is
        // still made ready ends.
        let next = desk.next();
        drop(listening);
        keeper.end().await;
        match next {
            Some(update) => {
                keeper.let_go();
                update.run(told_to_end).await
            }
            None => result.map(|()| Next::End),
        }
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
        match local::ask(&at.own, &Ask::End, |_| {}).await? {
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

    /// Has the program that runs give its place to `program`, and waits until
    /// one of the two is back.
    async fn update(at: Paths, program: &str, within: u32) -> Result<(), String> {
        let program = std::path::absolute(program).map_err(|e| format!("{program}: {e}"))?;
        let ask = Ask::Update { program, within };
        let done = match local::ask(&at.own, &ask, |line| eprintln!("{line}")).await? {
            None => {
                none_runs(&at)?;
                let why = "it does not run, so there is nothing to compare the other with: put \
                           that in its place by hand, and start it";
                return Err(why.into());
            }
            Some(Answer::Done(done)) => Ok(done),
            Some(other) => Err(refused(other)),
        };
        let until = Instant::now() + PATIENCE;
        while !matches!(local::standing(&at.own).await, Ok(Some(_))) {
            if Instant::now() > until {
                let done = done.unwrap_or_else(|why| why);
                return Err(format!("{done}\nbut nothing answers since"));
            }
            sleep(Duration::from_millis(100)).await;
        }
        eprintln!("{}", done?);
        Ok(())
    }

    fn refused(answer: Answer) -> String {
        match answer {
            Answer::Failed(why) => why,
            other => format!("it answers {other:?}"),
        }
    }
}
