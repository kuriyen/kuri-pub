//! The methods of app `pub-tinker`, through which an owner's device talks
//! with the assistant that acts for them (docs/tinker.md).
//!
//! The assistant is a program of its own on the same machine, which keeps
//! the conversation. The bridge that serves this app shows what it says and
//! does ([`FOLLOW`]) and hands it what the person says ([`SAY`],
//! [`ANSWER`], [`STOP`]). Whose conversation that is follows from the
//! device's claims, and no argument names it.
//!
//! [`FOLLOW`] answers with a CBOR sequence (RFC 8742) of [`Item`]s, each a
//! map of one key and at most [`MAX_ITEM`](crate::chat::MAX_ITEM) bytes
//! encoded, which [`Items`] cuts apart. A reader passes over an item whose
//! key it does not know, and an event of a `kind` it does not know.

use std::collections::BTreeMap;

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::chat::{self, ChatError};

pub use crate::chat::Items;

/// The Kuri Link app the bridge serves.
pub const APP: &str = "pub-tinker";

/// `open`: the conversation as it happens; [`FollowArgs`], then [`Item`]s
/// from the bridge. It ends by itself after [`FOLLOW_SECS`].
pub const FOLLOW: &str = "follow";
/// `call`: the person's words; [`SayArgs`], [`Said`].
pub const SAY: &str = "say";
/// `call`: whether the assistant may do what it asked about;
/// [`AnswerArgs`], and nothing in reply.
pub const ANSWER: &str = "answer";
/// `call`: stops the turn that runs; [`StopArgs`], and nothing in reply.
pub const STOP: &str = "stop";

/// How long one [`FOLLOW`] lasts. Who may follow is asked when it is opened,
/// so this is the longest it goes on for someone who no longer may. A reader
/// opens the next at once, from the last event it has.
pub const FOLLOW_SECS: u64 = 60;

/// How often [`Item::Still`] is said while nothing else is.
pub const STILL_SECS: u64 = 15;

/// The most text one message holds, and one text of an event, in bytes of
/// UTF-8.
pub const MAX_TEXT: usize = 32 * 1024;

/// Arguments of [`FOLLOW`]: what the reader has already. Without them, the
/// bridge sends everything that is still kept.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowArgs {
    /// The log its events are numbered in, from [`Welcome::log`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// The newest event it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

/// Arguments of [`SAY`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SayArgs {
    /// What the person says, at most [`MAX_TEXT`].
    pub text: String,
}

/// The reply to [`SAY`]: the assistant works on it, as `turn`, or it waits
/// behind `ahead` others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    /// Names the message in the events.
    pub message: String,
    /// The turn that began with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// How many wait before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
}

/// Arguments of [`ANSWER`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerArgs {
    /// The log its event was read in, from [`Welcome::log`]. An assistant
    /// that began anew gives the same names to other questions, and no one
    /// is to allow what they never saw.
    pub log: String,
    /// The question, as its event named it.
    pub question: String,
    /// Whether it may.
    pub allow: bool,
}

/// Arguments of [`STOP`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopArgs {
    /// The log its event was read in, as in [`AnswerArgs::log`].
    pub log: String,
    /// The turn, as its event named it: one that ended meanwhile stops
    /// nothing else.
    pub turn: String,
}

/// The first item of a [`FOLLOW`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    /// Names the numbering of the events. A reader that has events of
    /// another forgets them.
    pub log: String,
    /// The newest event there was: up to it is history, after it is news.
    pub last: u64,
    /// How many events after `since` are no longer kept. Unless it is 0,
    /// what comes begins anew, with whatever is not over yet first, and a
    /// reader forgets what it has.
    #[serde(default)]
    pub missed: u64,
}

/// One thing that happened in the conversation (docs/tinker.md lists them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Its number, which rises by one.
    pub n: u64,
    /// When, in milliseconds since 1970-01-01 UTC.
    pub at: u64,
    /// What it is.
    pub kind: String,
    /// What it says, by name: text, a number, or yes or no.
    #[serde(flatten)]
    pub says: BTreeMap<String, Value>,
}

impl Event {
    /// The text it says as `key`.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.says.get(key).and_then(Value::as_text)
    }

    /// Whether a text of it was cut. A person who is asked a question must
    /// be told that they do not see all of it.
    pub fn is_cut(&self) -> bool {
        self.says.get("cut").and_then(Value::as_bool) == Some(true)
    }
}

/// What a [`FOLLOW`] is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Said once, first.
    Welcome(Welcome),
    /// Something happened.
    Event(Event),
    /// Nothing did, and the stream is not broken.
    Still,
}

impl Item {
    /// The item's bytes.
    pub fn encode(&self) -> Result<Vec<u8>, ChatError> {
        let value = |v: Result<Value, _>| v.map_err(|e: ciborium::value::Error| bad(e.to_string()));
        match self {
            Item::Welcome(w) => chat::item(&[("welcome", value(Value::serialized(w))?)]),
            Item::Event(e) => chat::item(&[("event", value(Value::serialized(e))?)]),
            Item::Still => chat::item(&[("still", Value::Bool(true))]),
        }
    }

    /// Reads an item; `None` for one whose key this reader does not know.
    pub fn read(value: &Value) -> Result<Option<Item>, ChatError> {
        let Value::Map(entries) = value else {
            return Err(bad("an item that is not a map"));
        };
        let [(Value::Text(key), value)] = &entries[..] else {
            return Err(bad(format!("an item with {} keys, not one", entries.len())));
        };
        let not = |e: ciborium::value::Error| bad(format!("{key}: {e}"));
        Ok(match key.as_str() {
            "welcome" => Some(Item::Welcome(value.deserialized().map_err(not)?)),
            "event" => Some(Item::Event(value.deserialized().map_err(not)?)),
            "still" => Some(Item::Still),
            _ => None,
        })
    }
}

fn bad(why: impl Into<String>) -> ChatError {
    ChatError(why.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn items_read_back() {
        let says = [
            ("question", text("q5")),
            ("detail", text("install it")),
            ("cut", Value::Bool(true)),
        ];
        let question = Event {
            n: 5,
            at: 1_797_840_004_000,
            kind: "question".into(),
            says: says.map(|(k, v)| (k.to_owned(), v)).into(),
        };
        assert_eq!(question.text("detail"), Some("install it"));
        assert_eq!(question.text("cut"), None);
        assert!(question.is_cut());
        let items = [
            Item::Welcome(Welcome {
                log: "18a3".into(),
                last: 57,
                missed: 2,
            }),
            Item::Event(question),
            Item::Still,
        ];
        let mut read = Items::new();
        for item in &items {
            read.push(&item.encode().unwrap());
        }
        for item in &items {
            let value = read.take_item().unwrap().unwrap();
            assert_eq!(Item::read(&value).unwrap().as_ref(), Some(item));
        }
        assert!(!read.is_partial());
    }

    #[test]
    fn what_a_reader_does_not_know_is_passed_over_and_what_is_broken_refused() {
        let map = |entries: &[(&str, Value)]| {
            let entries = entries.iter().map(|(k, v)| (text(k), v.clone()));
            Value::Map(entries.collect())
        };
        assert_eq!(Item::read(&map(&[("later", Value::Null)])), Ok(None));
        let numberless = map(&[("at", 1.into()), ("kind", text("up"))]);
        for broken in [
            Value::Null,
            map(&[]),
            map(&[("still", Value::Null), ("later", Value::Null)]),
            map(&[("welcome", Value::Null)]),
            map(&[("event", numberless)]),
        ] {
            assert!(Item::read(&broken).is_err(), "{broken:?}");
        }
        // A welcome from before `missed` was said reads as none missed.
        let old = map(&[("log", text("a")), ("last", 0.into())]);
        let read = Item::read(&map(&[("welcome", old)])).unwrap().unwrap();
        assert!(matches!(read, Item::Welcome(w) if w.missed == 0));
    }
}
