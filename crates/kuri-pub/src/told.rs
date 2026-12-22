//! What a person told their assistant, beside what the assistant says it was
//! asked (docs/builder.md, "What the person said").
//!
//! An agent hands a change in with its own account of what it was asked for,
//! and something it read can have talked it into both. The bridge the person
//! speaks through has their own words, so the builder asks it for them when a
//! change is handed in, and the depot keeps them beside the candidate, for
//! the owner who decides on it and until they do.

use serde::{Deserialize, Deserializer, Serialize};

use crate::names::{Kind, Name, Version};

/// `call`, of two apps, each answering with [`ToldReply`]. The assistant's
/// bridge ([`crate::tinker::APP`]) says what a person told their assistant
/// that it is at work on now, [`OfPerson`], and only the builder asks it. The
/// depot ([`crate::methods::APP`]) says what was told when a candidate was
/// made, [`OfVersion`], and only an owner asks it, where they decide.
pub const TOLD: &str = "told";

/// Whose words are asked for, and for whose change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfPerson {
    /// The person, as the household names them.
    pub person: String,
    /// The agent of theirs that handed the change in, by the name it is
    /// paired under. A person can have several, and what they told one is
    /// not why another made a change.
    pub agent: String,
}

/// Of which candidate the words are asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfVersion {
    /// Its kind.
    pub kind: Kind,
    /// Its name.
    pub name: Name,
    /// Its version.
    pub version: Version,
}

/// Something a person told their assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    /// Their words, at most [`MAX_TEXT`](crate::tinker::MAX_TEXT) bytes.
    pub text: String,
    /// When they said it, in milliseconds since 1970-01-01 UTC.
    pub at: u64,
    /// Whether more was said than `text` holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// Reads the words that arguments bring
/// ([`OfferArgs::told`](crate::methods::OfferArgs::told)): as strictly as the
/// arguments themselves ([`crate::args`]), where a reader of a reply passes
/// over a field it does not know.
pub(crate) fn asked<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Told>, D::Error> {
    #[derive(Deserialize)]
    #[serde(remote = "Told", deny_unknown_fields)]
    struct Strict {
        text: String,
        at: u64,
        #[serde(default)]
        cut: bool,
    }
    #[derive(Deserialize)]
    struct Asked(#[serde(with = "Strict")] Told);
    Ok(Option::<Asked>::deserialize(from)?.map(|Asked(told)| told))
}

/// What was told, if anything was.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToldReply {
    /// Absent when the assistant was at work on nothing its person said where
    /// it is asked, when the change is another agent's, and when the builder
    /// could not learn it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Told>,
}
