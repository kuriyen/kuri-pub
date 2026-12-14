//! Where a channel points, and moving it: the way back when a change
//! breaks the page. The builder moves the channel the app follows to each
//! change it makes, and the page's Undo moves it back; a page the change
//! broke cannot ask for that, so this does it from a home machine. The
//! patch tab's from-home plans use it too, with `--from`.
//!
//! ```text
//! kuri-pub-channel STATE KIND NAME CHANNEL [VERSION [--from VERSION]]
//! ```
//!
//! STATE is a directory of the program's own: its key, `client.key`, and
//! the gateway's address, `home`, paired the first time from a device
//! ticket left there as `home.ticket`. Without VERSION it says where the
//! channel points and lists the name's versions, oldest first. With
//! VERSION it moves the channel there, but only if nobody moved it since
//! it looked (`expect`), and says from where. With `--from` it moves the
//! channel only if it points there: a command written for a channel at
//! one version leaves it alone once someone has moved it on.

use std::path::Path;

use kuri_link::{Node, Relays};
use kuri_pub::{Channel, Code, Kind, Name, Version};
use kuri_pub_client::Pub;
use kuri_pub_client::home::{Found, find, keep, used};

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-channel: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (state, kind, name, channel, to, from) = match &args[..] {
        [s, k, n, c] => (s, k, n, c, None, None),
        [s, k, n, c, v] => (s, k, n, c, Some(v), None),
        [s, k, n, c, v, flag, f] if flag == "--from" => (s, k, n, c, Some(v), Some(f)),
        _ => {
            return Err(
                "usage: kuri-pub-channel STATE KIND NAME CHANNEL [VERSION [--from VERSION]]".into(),
            );
        }
    };
    let kind = Kind::new(kind).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let channel = Channel::new(channel).map_err(|e| e.to_string())?;
    let to = to
        .map(|v| Version::new(v).map_err(|e| e.to_string()))
        .transpose()?;
    let from = from
        .map(|v| Version::new(v).map_err(|e| e.to_string()))
        .transpose()?;

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    let key_file = state.join("client.key");
    let key = kuri_link::load_or_create_key(&key_file)
        .map_err(|e| format!("{}: {e}", key_file.display()))?;
    let home_file = state.join("home");
    let home = find(&home_file, &state.join("home.ticket"))?;
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let home = match home {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = node
                .pair(&ticket)
                .await
                .map_err(|e| format!("pairing: {e}"))?;
            keep(&home_file, &addr)?;
            used(&path)?;
            addr
        }
    };
    let client = Pub(node
        .connect(home, kuri_pub::APP)
        .await
        .map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?);
    let result = act(&client, &kind, &name, &channel, to.as_ref(), from.as_ref()).await;
    node.shutdown().await;
    result
}

async fn act(
    client: &Pub,
    kind: &Kind,
    name: &Name,
    channel: &Channel,
    to: Option<&Version>,
    from: Option<&Version>,
) -> Result<(), String> {
    let now = match client.on_channel(kind, name, channel).await {
        Ok(found) => Some(found),
        Err(f) if f.code == Code::NotFound => None,
        Err(f) => return Err(f.to_string()),
    };
    let Some(to) = to else {
        match &now {
            Some(found) => println!(
                "{channel} -> {} (seq {})",
                found.manifest.version(),
                found.seq.unwrap_or(0)
            ),
            None => println!("{channel} -> nothing"),
        }
        let at = now
            .as_ref()
            .map(|f| f.manifest.version().as_str().to_owned());
        for v in client
            .versions_in_order(kind, name)
            .await
            .map_err(|f| f.to_string())?
        {
            let mark = if Some(&v) == at.as_ref() { " <-" } else { "" };
            println!("  {v}{mark}");
        }
        return Ok(());
    };
    // The move below passes the seq read here, so this check and the move
    // are one: a channel moved in between is refused by the depot.
    if let Some(from) = from {
        let at = now.as_ref().map(|f| f.manifest.version());
        if at != Some(from) {
            return Err(format!(
                "{channel} points to {}, not {from}: left where it is",
                at.map_or("nothing", |v| v.as_str())
            ));
        }
    }
    let target = client
        .manifest(kind, name, to)
        .await
        .map_err(|f| f.to_string())?;
    let expect = Some(now.as_ref().and_then(|f| f.seq).unwrap_or(0));
    let moved = client
        .set_channel(&target, channel, expect)
        .await
        .map_err(|f| f.to_string())?;
    println!(
        "{channel}: {} -> {to} (seq {})",
        moved.previous.as_deref().unwrap_or("nothing"),
        moved.seq
    );
    Ok(())
}
