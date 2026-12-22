//! The conversation of "Ask for a change" as the front end speaks it: the
//! Kuri Link app [`APP`], its one method [`CHAT`], and the items each side
//! sends. No builder answers it any more: the conversation is the
//! assistant's, a program of its own (builder.md), and this goes with the
//! front end's half once the front end speaks to that. [`crate::build`] uses
//! its framing.
//!
//! Each direction of the stream is a CBOR sequence (RFC 8742): items back to
//! back, each a map inside the manifest's subset, each at most [`MAX_ITEM`]
//! bytes encoded. The front end sends [`Message`]s; the builder sends
//! [`Event`]s. A reader ignores keys it does not know, and an item none of
//! whose keys it knows, so either side can add to what it sends without
//! breaking an older reader.
//!
//! A broken item ends the conversation: the stream has no way to refuse one
//! and go on, so reading fails with a [`ChatError`] and the reader stops.

use std::collections::BTreeMap;
use std::fmt;

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::cbor;
use crate::digest::{Digest, ReportedDigest};
use crate::names::{Channel, Kind, Name, Version};

/// The Kuri Link app a builder serves while pages paired before per-app
/// names move over; it answers for any app. Each app has its own name,
/// [`app_for`].
pub const APP: &str = "pub-build";

/// The longest application name a Kuri Link gateway registers.
pub const MAX_APP_NAME: usize = 200;

/// The Kuri Link app through which a builder serves the app `kind/name`
/// alone: `pub-build:KIND:NAME`. A page is paired for this name, so the
/// gateway lets it reach its own app's builder and no other's. Neither a
/// kind nor a name holds `:`, so the name reads back one way.
///
/// `None` for an app whose name Kuri Link cannot register: one with
/// whitespace, or longer than [`MAX_APP_NAME`] in all.
pub fn app_for(kind: &Kind, name: &Name) -> Option<String> {
    let app = format!("{APP}:{kind}:{name}");
    (app.len() <= MAX_APP_NAME && !app.chars().any(char::is_whitespace)).then_some(app)
}

/// The method that opens a conversation: `open`, with [`ChatArgs`].
pub const CHAT: &str = "chat";

/// The method that takes back the builder's last move of a channel:
/// `call`, with [`UndoArgs`], answered as `set_channel` is
/// ([`SetChannelReply`](crate::methods::SetChannelReply)). A page that
/// may not move channels itself undoes its change through this.
pub const UNDO: &str = "undo";

/// The largest item, encoded, in either direction.
pub const MAX_ITEM: usize = 64 * 1024;

/// The most text one `say` holds, in bytes of UTF-8.
pub const MAX_SAY: usize = 16 * 1024;

/// The arguments of [`CHAT`]: what the conversation changes, named by
/// exactly one of `version` and `channel`.
///
/// By `channel`, the conversation is about the app a person is using: the
/// version the channel points to is its base, and each result moves that
/// channel, only if no one else moved it in between. By `version`, the
/// base is that version, and each result moves the builder's own channel
/// (`preview`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatArgs {
    /// Its kind.
    pub kind: Kind,
    /// Its name.
    pub name: Name,
    /// The version to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
    /// The channel whose version to change, and which then moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
}

/// The arguments of [`UNDO`]: a move the builder made, named whole. The
/// builder moves `channel` from `from` back to `to` only if that was its
/// own last move of it, and the channel still stands at `expect`, where
/// that move left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoArgs {
    /// The app's kind.
    pub kind: Kind,
    /// The app's name.
    pub name: Name,
    /// The channel moved.
    pub channel: Channel,
    /// The version the builder moved it to.
    pub from: Version,
    /// The version that move replaced, to go back to.
    pub to: Version,
    /// The channel's position after the move.
    pub expect: u64,
}

/// What a conversation's [`ChatArgs`] name as its base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Base<'a> {
    /// One version.
    Version(&'a Version),
    /// The version a channel points to, and the channel to move.
    Channel(&'a Channel),
}

impl ChatArgs {
    /// The base these arguments name, or an error unless they name exactly
    /// one.
    pub fn base(&self) -> Result<Base<'_>, ChatError> {
        match (&self.version, &self.channel) {
            (Some(v), None) => Ok(Base::Version(v)),
            (None, Some(c)) => Ok(Base::Channel(c)),
            (Some(_), Some(_)) => Err(err("chat names both a version and a channel")),
            (None, None) => Err(err("chat names neither a version nor a channel")),
        }
    }
}

/// Why a conversation's stream cannot be read on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatError(pub String);

impl fmt::Display for ChatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "conversation: {}", self.0)
    }
}

impl std::error::Error for ChatError {}

fn err(why: impl Into<String>) -> ChatError {
    ChatError(why.into())
}

/// What the front end sends: the person's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// At most [`MAX_SAY`] bytes.
    pub say: String,
}

/// A published candidate, as an [`Event::Candidate`] reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Its version, as the builder reports it.
    pub version: String,
    /// Its manifest's digest.
    pub manifest: ReportedDigest,
    /// The digest of its patch record.
    pub patch: ReportedDigest,
    /// The channel the builder moved to it.
    pub channel: String,
    /// The version the channel pointed to before the move, if it pointed to
    /// one: what taking the change back returns to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// The channel's position after the move: taking the change back passes
    /// it as `expect`, so a channel moved since is left alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

/// What the builder sends. Each is a map of one key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The agent's words to the person, at most [`MAX_SAY`] bytes.
    Say(String),
    /// What the builder is doing (`writing`, `building`, `publishing`, or
    /// `unchanged`), for a progress line.
    Step(String),
    /// A candidate was published, and the builder moved its channel to it.
    Candidate(Candidate),
    /// The build or the test failed; the conversation goes on.
    Failed(String),
}

impl Message {
    /// The item that carries it, or an error if the text is too long.
    pub fn encode(&self) -> Result<Vec<u8>, ChatError> {
        say_fits(&self.say)?;
        item(&[("say", Value::Text(self.say.clone()))])
    }

    /// Reads a message; `None` for an item without a `say`, which a newer
    /// front end may send.
    pub fn read(value: &Value) -> Result<Option<Message>, ChatError> {
        let map = keys(value)?;
        match map.get("say") {
            None => Ok(None),
            Some(Value::Text(say)) => {
                say_fits(say)?;
                Ok(Some(Message { say: say.clone() }))
            }
            Some(_) => Err(err("say is not text")),
        }
    }
}

/// Text longer than a `say` holds, cut into pieces that each do, at
/// character boundaries.
pub fn say_pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > MAX_SAY {
        let mut at = MAX_SAY;
        while !rest.is_char_boundary(at) {
            at -= 1;
        }
        pieces.push(&rest[..at]);
        rest = &rest[at..];
    }
    if !rest.is_empty() || pieces.is_empty() {
        pieces.push(rest);
    }
    pieces
}

impl Event {
    /// The candidate event for a published version.
    pub fn candidate(version: &Version, manifest: &Digest, patch: &Digest, channel: &str) -> Event {
        Event::Candidate(Candidate {
            version: version.as_str().to_owned(),
            manifest: manifest.clone().into(),
            patch: patch.clone().into(),
            channel: channel.to_owned(),
            previous: None,
            seq: None,
        })
    }

    /// The same, saying how the channel moved: from `previous`, to position
    /// `seq`.
    pub fn moved(self, previous: Option<String>, seq: u64) -> Event {
        match self {
            Event::Candidate(c) => Event::Candidate(Candidate {
                previous,
                seq: Some(seq),
                ..c
            }),
            other => other,
        }
    }

    /// The item that carries it, or an error if it is too large.
    pub fn encode(&self) -> Result<Vec<u8>, ChatError> {
        match self {
            Event::Say(text) => {
                say_fits(text)?;
                item(&[("say", Value::Text(text.clone()))])
            }
            Event::Step(text) => item(&[("step", Value::Text(text.clone()))]),
            Event::Failed(text) => item(&[("failed", Value::Text(text.clone()))]),
            Event::Candidate(c) => {
                let value = Value::serialized(c).map_err(|e| err(e.to_string()))?;
                item(&[("candidate", value)])
            }
        }
    }

    /// Reads an event; `None` for one none of whose keys this reader knows.
    /// An item with more than one key it knows is refused: an event is one
    /// key, and a reader must not pick among them.
    pub fn read(value: &Value) -> Result<Option<Event>, ChatError> {
        let map = keys(value)?;
        let known: Vec<&str> = ["say", "step", "candidate", "failed"]
            .into_iter()
            .filter(|k| map.contains_key(k))
            .collect();
        let [key] = known[..] else {
            return match known.len() {
                0 => Ok(None),
                _ => Err(err(format!("an event with the keys {known:?}, not one"))),
            };
        };
        let v = map[key];
        let text = || match v {
            Value::Text(t) => Ok(t.clone()),
            _ => Err(err(format!("{key} is not text"))),
        };
        Ok(Some(match key {
            "say" => {
                let t = text()?;
                say_fits(&t)?;
                Event::Say(t)
            }
            "step" => Event::Step(text()?),
            "failed" => Event::Failed(text()?),
            _ => Event::Candidate(
                v.deserialized()
                    .map_err(|e| err(format!("candidate: {e}")))?,
            ),
        }))
    }
}

fn say_fits(text: &str) -> Result<(), ChatError> {
    if text.len() > MAX_SAY {
        return Err(err(format!(
            "a say of {} bytes, over {MAX_SAY}",
            text.len()
        )));
    }
    Ok(())
}

pub(crate) fn item(entries: &[(&str, Value)]) -> Result<Vec<u8>, ChatError> {
    let map = Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).to_owned()), v.clone()))
            .collect(),
    );
    let bytes = cbor::encode(&map).map_err(err)?;
    if bytes.len() > MAX_ITEM {
        return Err(err(format!(
            "an item of {} bytes, over {MAX_ITEM}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

fn keys(value: &Value) -> Result<BTreeMap<&str, &Value>, ChatError> {
    let Value::Map(entries) = value else {
        return Err(err("an item that is not a map"));
    };
    Ok(entries
        .iter()
        .filter_map(|(k, v)| k.as_text().map(|k| (k, v)))
        .collect())
}

/// Cuts a received byte stream into items. Feed it what arrives with
/// [`Items::push`]; take whole items with [`Items::take_item`].
#[derive(Debug, Default)]
pub struct Items {
    buf: Vec<u8>,
}

impl Items {
    /// An empty reader.
    pub fn new() -> Items {
        Items::default()
    }

    /// Adds bytes as they arrive.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole item, `None` if more bytes are needed, or an error if
    /// what arrived is not an item or is longer than [`MAX_ITEM`].
    pub fn take_item(&mut self) -> Result<Option<Value>, ChatError> {
        // Look no further than one item may reach, so a length that claims
        // more than that is refused rather than waited for.
        let window = &self.buf[..self.buf.len().min(MAX_ITEM)];
        match cbor::decode_first(window).map_err(err)? {
            Some((value, used)) => {
                self.buf.drain(..used);
                Ok(Some(value))
            }
            None if window.len() == MAX_ITEM => {
                Err(err(format!("an item longer than {MAX_ITEM} bytes")))
            }
            None => Ok(None),
        }
    }

    /// Whether bytes of an unfinished item are held: at the end of the
    /// stream, that item was cut short.
    pub fn is_partial(&self) -> bool {
        !self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests;
