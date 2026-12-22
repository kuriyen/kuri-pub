//! What a person's agent uses to change an app: it fetches the source of the
//! version in use, and hands the changed tree in to be built into a
//! candidate.
//!
//! ```text
//! kuri-pub-tree PAIRING pair
//! kuri-pub-tree PAIRING fetch KIND/NAME DIR [VERSION]
//! kuri-pub-tree PAIRING make KIND/NAME DIR [--agent NAME] --asked TEXT...
//! ```
//!
//! PAIRING is a directory that holds the agent's own pairing: its key,
//! `client.key`, and the gateway's address, `home`. `pair` makes them from
//! the ticket left there as `home.ticket`, which the gateway gives for an
//! agent that acts for one person. Whoever runs the agent does this once,
//! outside the agent's sandbox; the other two write nothing in PAIRING, so
//! the sandbox needs it only to read.
//!
//! `fetch` unpacks the source of VERSION, or of the version in use, into DIR,
//! and notes in `DIR.base` which it was. `make` packs DIR, without a `.git`,
//! and prints how the build goes. It names in order everything the person
//! asked for that DIR holds, each with an `--asked` of its own. It ends with
//! `candidate VERSION DIGEST` and exits 0, or says why there is none and
//! exits 1; then DIR is as it was, to be changed and handed in again.
//!
//! A candidate is shown to the person who asked and to the home's owners. No
//! command here makes it the version in use: they do.

use std::path::Path;

use kuri_link::Client;
use kuri_pub::build::{self, Event};
use kuri_pub::{Kind, Name, Version};
use kuri_pub_client::build::Builder;
use kuri_pub_client::home::reach;

const USAGE: &str = "usage: kuri-pub-tree PAIRING pair
       kuri-pub-tree PAIRING fetch KIND/NAME DIR [VERSION]
       kuri-pub-tree PAIRING make KIND/NAME DIR [--agent NAME] --asked TEXT...";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-tree: {e}");
        std::process::exit(1);
    }
}

/// What the command line asks for.
enum Verb<'a> {
    Fetch(&'a Path, Option<Version>),
    Make(&'a Path, Vec<String>, Option<String>),
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (pairing, app, verb) = match &args[..] {
        [pairing, "pair"] => {
            let (node, _) = reach(Path::new(pairing)).await?;
            node.shutdown().await;
            println!("paired");
            return Ok(());
        }
        [pairing, "fetch", app, dir] => (pairing, app, Verb::Fetch(Path::new(dir), None)),
        [pairing, "fetch", app, dir, version] => {
            let version = Version::new(*version).map_err(|e| e.to_string())?;
            (pairing, app, Verb::Fetch(Path::new(dir), Some(version)))
        }
        [pairing, "make", app, dir, rest @ ..] => {
            let (asked, agent) = said(rest)?;
            (pairing, app, Verb::Make(Path::new(dir), asked, agent))
        }
        _ => return Err(USAGE.into()),
    };
    let (kind, name) = app.split_once('/').ok_or("an app is KIND/NAME")?;
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let served = build::app_for(&kind, &name).ok_or_else(|| format!("no builder serves {app}"))?;

    let (node, home) = reach(Path::new(pairing)).await?;
    let result = match node.connect(home, &served).await {
        Ok(client) => act(client, verb).await,
        Err(e) => Err(format!("reaching the builder for {app}: {e}")),
    };
    node.shutdown().await;
    result
}

/// The words of `make`: what was asked, and the agent's name.
fn said(words: &[&str]) -> Result<(Vec<String>, Option<String>), String> {
    let (mut asked, mut agent) = (Vec::new(), None);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match (*word, words.next()) {
            ("--asked", Some(text)) => asked.push((*text).to_owned()),
            ("--agent", Some(name)) if agent.is_none() => agent = Some((*name).to_owned()),
            _ => return Err(USAGE.into()),
        }
    }
    if asked.is_empty() {
        return Err("say what the person asked for with --asked".into());
    }
    Ok((asked, agent))
}

async fn act(client: Client, verb: Verb<'_>) -> Result<(), String> {
    let builder = Builder(client);
    match verb {
        Verb::Fetch(dir, version) => {
            let version = builder.fetch(version, dir).await;
            let version = version.map_err(|f| f.to_string())?;
            println!("version {version} in {}", dir.display());
            Ok(())
        }
        Verb::Make(dir, asked, agent) => {
            // A step is said again while it lasts; it is printed once.
            let mut now = String::new();
            let mut heard = |event: &Event| {
                if let Event::Step(step) = event
                    && *step != now
                {
                    println!("{step}");
                    now.clone_from(step);
                }
            };
            let last = builder.make(dir, asked, agent, &mut heard).await;
            match last.map_err(|f| f.to_string())? {
                Event::Made(made) => {
                    let digest = made.manifest.known().map_err(|f| f.to_string())?;
                    println!("candidate {} {digest}", made.version);
                    Ok(())
                }
                Event::Unchanged => Err("the tree is the same as the version it came from".into()),
                Event::Failed(why) => Err(why),
                Event::Step(_) => Err("the builder stopped partway".into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::said;

    #[test]
    fn make_names_everything_asked() {
        let (asked, agent) = said(&["--asked", "a", "--agent", "t", "--asked", "b"]).unwrap();
        assert_eq!(
            (asked, agent),
            (vec!["a".into(), "b".into()], Some("t".into()))
        );
        for bad in [&[][..], &["--agent", "t"], &["--asked"], &["a"]] {
            assert!(said(bad).is_err(), "{bad:?}");
        }
        assert!(said(&["--agent", "t", "--agent", "u", "--asked", "a"]).is_err());
    }
}
