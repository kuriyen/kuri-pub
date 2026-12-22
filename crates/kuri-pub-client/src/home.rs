//! How a program finds the home's gateway at each start with the same
//! command line, which names no host: by a ticket from the gateway left
//! for it once, which it pairs with, then by the address it kept.
//!
//! A ticket waiting at its path goes first, since one left there is for
//! pairing again. Once paired, the program [`keep`]s the address it was
//! given and removes the ticket ([`used`]): a ticket pairs one device,
//! once. It keeps following the gateway's address as it moves.

use std::path::{Path, PathBuf};

use kuri_link::{Node, PeerAddr, Relays, Ticket};

/// How a peer is found at start.
#[derive(Debug)]
pub enum Found {
    /// By a ticket, at this path, to pair with it first.
    Ticket(Box<Ticket>, PathBuf),
    /// At the address kept from before.
    Kept(PeerAddr),
}

impl Found {
    /// Where the peer is, as far as is known before pairing.
    pub fn addr(&self) -> &PeerAddr {
        match self {
            Found::Ticket(ticket, _) => &ticket.addr,
            Found::Kept(addr) => addr,
        }
    }
}

/// The ticket at `ticket` if there is one; else the address kept at
/// `file`. Neither is an error that says where to leave a ticket.
pub fn find(file: &Path, ticket: &Path) -> Result<Found, String> {
    match std::fs::read_to_string(ticket) {
        Ok(text) => {
            return text
                .trim()
                .parse()
                .map(|t| Found::Ticket(Box::new(t), ticket.to_owned()))
                .map_err(|e| format!("{}: {e}", ticket.display()));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", ticket.display())),
    }
    let text = std::fs::read_to_string(file).map_err(|e| {
        format!(
            "{}: {e}; leave a ticket from the gateway at {} to pair",
            file.display(),
            ticket.display()
        )
    })?;
    text.trim()
        .parse()
        .map(Found::Kept)
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Keeps `addr` in `file`, whole or not at all: it is all the program has
/// to find its peer by after a restart.
pub fn keep(file: &Path, addr: &PeerAddr) -> Result<(), String> {
    let mut next = file.as_os_str().to_owned();
    next.push(".next");
    let next = PathBuf::from(next);
    std::fs::write(&next, format!("{addr}\n"))
        .and_then(|()| std::fs::rename(&next, file))
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Removes a ticket that has paired.
pub fn used(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| {
        format!(
            "paired, but removing the used ticket {} failed: {e}; \
             remove it, or the next start tries it again",
            path.display()
        )
    })
}

/// A node of a program that only calls, and where its home's gateway is. The
/// program keeps `client.key` and `home` in the directory `state`, which it
/// pairs the first time with a ticket left there as `home.ticket`. Once
/// paired, nothing in `state` is written.
pub async fn reach(state: &Path) -> Result<(Node, PeerAddr), String> {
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
    Ok((node, home))
}
