//! What a builder and a person's agent agree on (builder.md): the methods of
//! the Kuri Link app the builder serves for one app, [`app_for`], and the
//! [`Event`]s it answers [`MAKE`] with.
//!
//! The builder runs no model. The agent asks what the version in use was
//! built from, changes that source where it runs, and hands the changed tree
//! in; the builder builds and tests it, and offers what comes out as a
//! candidate for the person the agent acts for. Whom that is, the agent's
//! pairing says and no argument does.
//!
//! The events are a CBOR sequence (RFC 8742): items back to back, each a map
//! of one key inside the manifest's subset, at most
//! [`MAX_ITEM`](crate::chat::MAX_ITEM) bytes encoded. A reader passes over an
//! item whose key it does not know.

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::chat::{self, ChatError};
use crate::digest::{Digest, ReportedDigest};
use crate::names::Version;

pub use crate::chat::{Items, app_for};

/// `call`: what a version was built from; [`BaseArgs`], [`BaseReply`].
pub const BASE: &str = "base";
/// `open`: a version's source tree (contract.md §2.1), from the builder to
/// the agent; [`BaseArgs`]. A stream that broke ends as one that is whole
/// does, so what came is checked against [`BaseReply::source`].
pub const SOURCE: &str = "source";
/// `open`: a changed source tree, from the agent to the builder, and then
/// [`Event`]s the other way; [`MakeArgs`].
pub const MAKE: &str = "make";

/// The largest source tree handed either way, in bytes.
pub const MAX_TREE: u64 = 512 << 20;

/// The most requests one patch record keeps.
pub const MAX_ASKED: usize = 256;

/// The most text one [`Event::Failed`] carries, in bytes of UTF-8.
pub const MAX_WHY: usize = 16 * 1024;

/// Arguments of [`BASE`] and [`SOURCE`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaseArgs {
    /// The version; without one, the version in use. A candidate only if it
    /// was made for the person the agent acts for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
}

/// The reply to [`BASE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseReply {
    /// The version.
    pub version: String,
    /// Its manifest's digest.
    pub manifest: ReportedDigest,
    /// Its source tree's digest.
    pub source: ReportedDigest,
}

/// Arguments of [`MAKE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakeArgs {
    /// The version whose source was changed.
    pub base: Version,
    /// What the agent says the person asked for: everything that the tree
    /// holds, in their words, in order. A tree changed twice from one base
    /// names both requests: the record says what the whole difference is
    /// for. Nobody checked it against what the person said.
    pub asked: Vec<String>,
    /// What wrote the change, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The digest of the tree that follows on the stream.
    pub tree: Digest,
    /// Its size in bytes, at most [`MAX_TREE`].
    pub size: u64,
}

/// A candidate, as [`Event::Made`] reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// Its version.
    pub version: String,
    /// Its manifest's digest.
    pub manifest: ReportedDigest,
}

/// What the builder says while it makes a candidate. The last event is one
/// of `made`, `unchanged` and `failed`; a stream that ends without one broke,
/// and `versions` tells whether a candidate came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What it is doing: `waiting`, `checking`, `building` or `offering`.
    /// Said again now and then while it lasts, so a long build is not taken
    /// for a stream that broke.
    Step(String),
    /// The candidate is in the depot, for the person to look at.
    Made(Made),
    /// The tree is the base's own source.
    Unchanged,
    /// Nothing came of it, and why, for the agent: the end of a failed
    /// build's output, or what the tree may not hold.
    Failed(String),
}

impl Event {
    /// The item that carries it.
    pub fn encode(&self) -> Result<Vec<u8>, ChatError> {
        match self {
            Event::Step(step) => chat::item(&[("step", Value::Text(step.clone()))]),
            Event::Made(made) => {
                let made = Value::serialized(made).map_err(|e| ChatError(e.to_string()))?;
                chat::item(&[("made", made)])
            }
            Event::Unchanged => chat::item(&[("unchanged", Value::Bool(true))]),
            Event::Failed(why) => chat::item(&[("failed", Value::Text(why.clone()))]),
        }
    }

    /// Reads an event; `None` for one whose key this reader does not know.
    pub fn read(value: &Value) -> Result<Option<Event>, ChatError> {
        let bad = |why: String| Err(ChatError(why));
        let Value::Map(entries) = value else {
            return bad("an event that is not a map".into());
        };
        let [(Value::Text(key), value)] = &entries[..] else {
            return bad(format!("an event with {} keys, not one", entries.len()));
        };
        Ok(Some(match (key.as_str(), value) {
            ("step", Value::Text(step)) => Event::Step(step.clone()),
            ("failed", Value::Text(why)) => Event::Failed(why.clone()),
            ("unchanged", _) => Event::Unchanged,
            ("made", made) => Event::Made(
                made.deserialized()
                    .map_err(|e| ChatError(format!("made: {e}")))?,
            ),
            ("step" | "failed", _) => return bad(format!("{key} is not text")),
            _ => return Ok(None),
        }))
    }

    /// Whether nothing follows it.
    pub fn is_last(&self) -> bool {
        !matches!(self, Event::Step(_))
    }
}

/// `why`, cut in its middle to [`MAX_WHY`] bytes: its head says what failed,
/// its tail is where a log says why.
pub fn failed(why: &str) -> Event {
    const HEAD: usize = 2 * 1024;
    const CUT: &str = "\n[…]\n";
    if why.len() <= MAX_WHY {
        return Event::Failed(why.to_owned());
    }
    let head = why.floor_char_boundary(HEAD);
    let tail = why.ceil_char_boundary(why.len() - (MAX_WHY - HEAD - CUT.len()));
    Event::Failed(format!("{}{CUT}{}", &why[..head], &why[tail..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_back() {
        let mut items = Items::new();
        let events = [
            Event::Step("building".into()),
            Event::Made(Made {
                version: "1+p1".into(),
                manifest: Digest::sha256(b"m").into(),
            }),
            Event::Unchanged,
            Event::Failed("no".into()),
        ];
        for event in &events {
            items.push(&event.encode().unwrap());
        }
        for event in &events {
            let value = items.take_item().unwrap().unwrap();
            assert_eq!(Event::read(&value).unwrap().as_ref(), Some(event));
        }
        assert!(!items.is_partial());
        let map = |entries: &[(&str, Value)]| {
            let entries = entries.iter();
            Value::Map(
                entries
                    .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                    .collect(),
            )
        };
        assert_eq!(Event::read(&map(&[("later", Value::Null)])), Ok(None));
        for broken in [
            Value::Null,
            map(&[]),
            map(&[("step", Value::Null)]),
            map(&[("made", Value::Null)]),
            map(&[("step", Value::Null), ("failed", Value::Null)]),
        ] {
            assert!(Event::read(&broken).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn a_failure_always_fits_its_item() {
        for why in [
            "short".to_owned(),
            "é".repeat(40 * 1024),
            "x".repeat(1 << 20),
        ] {
            let event = failed(&why);
            event.encode().expect("it fits");
            let Event::Failed(said) = event else { panic!() };
            assert!(said.len() <= MAX_WHY);
            assert!(why.starts_with(said.get(..4).unwrap()));
            assert!(why.ends_with(said.get(said.len() - 4..).unwrap()));
        }
    }
}
