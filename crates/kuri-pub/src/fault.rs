//! Faults: what a depot refuses with, and how a client tells them apart.
//!
//! Kuri Link gives an application one fault, `App`, carrying a text message.
//! A depot's message is always `<code>: <detail>`: `code` is one of [`Code`],
//! snake_case and stable; `detail` is for people. A client matches on the
//! code, never on the prose.
//!
//! A refused `open` can only be a fault (Kuri Link accepts a stream in two
//! phases), which is why the code rides in the fault's message rather than in
//! a result union.

use std::fmt;

/// Why a depot refused a request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Code {
    /// A kind, name, version, channel or digest breaks its rule.
    BadName,
    /// A manifest breaks a rule of its own.
    BadManifest,
    /// `get` asked to start past the end of the blob.
    BadRange,
    /// No such kind, name, version, channel or blob.
    NotFound,
    /// The version exists with other content, and the detail names the
    /// stored manifest's digest; or, from `deliver`, the share already holds
    /// something else where a file is to go, and the detail names the place.
    Conflict,
    /// `publish` named blobs the depot does not hold. A client calls `has`
    /// first; this is the fallback.
    MissingBlobs,
    /// The bytes of a `put` do not hash to the digest it named; or, from
    /// `deliver`, a blob in the depot's store no longer does.
    DigestMismatch,
    /// A `put` sent more or fewer bytes than it said it would.
    SizeMismatch,
    /// `set_channel` expected a channel position it no longer has.
    ChannelMoved,
    /// Over a limit: a manifest, a blob, or a list of digests.
    TooLarge,
    /// A digest algorithm this depot does not know.
    UnsupportedAlg,
    /// The depot's own storage failed, or the share it delivers to; from a
    /// facade, also that the depot it passes requests to cannot be reached.
    Storage,
    /// `deliver` was asked of a depot that has no share to deliver to.
    NoShare,
    /// From `pub-build`: the version cannot be patched, having no source,
    /// or its next candidate's version would be too long (builder.md).
    NotPatchable,
    /// From `pub-build`: the builder already holds a conversation.
    Busy,
    /// From `pub-library`: the calling device is no one's, or its person
    /// has no place in the library.
    NoPerson,
    /// From `pub-drive`: the person may read the place and not change it.
    /// From a depot: only an owner keeps a candidate, and only the home's
    /// builder offers one. From `pub-library`: only an owner says who reads
    /// what, and only the home's setup sets the library up.
    ReadOnly,
    /// From `pub-tinker`: the person has no assistant here.
    NotLinked,
    /// From `pub-tinker`: the assistant's conversation is not running. It
    /// may come back by itself.
    NoConversation,
    /// From `pub-drive` and `pub-library`: a folder is, holds or is inside one
    /// that it must be apart from, a place's or a library's, or the drive
    /// cannot tell whether it is.
    NotApart,
    /// From a service whose own setup is not done yet, and `pub-drive` until
    /// it was told the library's folders: it answers nothing else before.
    NotReady,
    /// From `pub-setup`: the caller is not an owner, or not on a device that
    /// an owner decides from; or what is asked is only for an owner.
    NotOwner,
    /// From `pub-setup`: the household's log did not answer, so the change may
    /// have been made or not.
    Unanswered,
    /// From `pub-setup`: the home's gateway refused, or could not be asked,
    /// and nothing was changed.
    Gateway,
    /// From `pub-setup`, and the household's own rule, as the next four: the
    /// name was given to someone once, and is never given again.
    NameUsed,
    /// From `pub-setup`: it is so already.
    NoChange,
    /// From `pub-setup`: the household would be left without an owner.
    LastOwner,
    /// From `pub-setup`: an owner is an adult.
    MinorOwner,
    /// From `pub-setup`: an agent is an adult's.
    MinorAgent,
    /// From `pub-setup`: a service could not start where it runs, and was not
    /// added. The detail is what it said.
    NotStarted,
    /// A code this version of the contract does not know, as sent; empty when
    /// the message had no code at all.
    Unknown(String),
}

/// Every code this contract defines, for tests and documentation.
pub const CODES: [Code; 30] = [
    Code::BadName,
    Code::BadManifest,
    Code::BadRange,
    Code::NotFound,
    Code::Conflict,
    Code::MissingBlobs,
    Code::DigestMismatch,
    Code::SizeMismatch,
    Code::ChannelMoved,
    Code::TooLarge,
    Code::UnsupportedAlg,
    Code::Storage,
    Code::NoShare,
    Code::NotPatchable,
    Code::Busy,
    Code::NoPerson,
    Code::ReadOnly,
    Code::NotLinked,
    Code::NoConversation,
    Code::NotApart,
    Code::NotReady,
    Code::NotOwner,
    Code::Unanswered,
    Code::Gateway,
    Code::NameUsed,
    Code::NoChange,
    Code::LastOwner,
    Code::MinorOwner,
    Code::MinorAgent,
    Code::NotStarted,
];

impl Code {
    /// The code as it appears on the wire.
    pub fn as_str(&self) -> &str {
        match self {
            Code::BadName => "bad_name",
            Code::BadManifest => "bad_manifest",
            Code::BadRange => "bad_range",
            Code::NotFound => "not_found",
            Code::Conflict => "conflict",
            Code::MissingBlobs => "missing_blobs",
            Code::DigestMismatch => "digest_mismatch",
            Code::SizeMismatch => "size_mismatch",
            Code::ChannelMoved => "channel_moved",
            Code::TooLarge => "too_large",
            Code::UnsupportedAlg => "unsupported_alg",
            Code::Storage => "storage",
            Code::NoShare => "no_share",
            Code::NotPatchable => "not_patchable",
            Code::Busy => "busy",
            Code::NoPerson => "no_person",
            Code::ReadOnly => "read_only",
            Code::NotLinked => "not_linked",
            Code::NoConversation => "no_conversation",
            Code::NotApart => "not_apart",
            Code::NotReady => "not_ready",
            Code::NotOwner => "not_owner",
            Code::Unanswered => "unanswered",
            Code::Gateway => "gateway",
            Code::NameUsed => "name_used",
            Code::NoChange => "no_change",
            Code::LastOwner => "last_owner",
            Code::MinorOwner => "minor_owner",
            Code::MinorAgent => "minor_agent",
            Code::NotStarted => "not_started",
            Code::Unknown(code) => code,
        }
    }

    /// The code named by `s`; [`Code::Unknown`] if this contract does not
    /// define it.
    pub fn parse(s: &str) -> Code {
        CODES
            .into_iter()
            .find(|code| code.as_str() == s)
            .unwrap_or_else(|| Code::Unknown(s.to_owned()))
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A depot's refusal: a code to match on and a detail for people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// What to match on.
    pub code: Code,
    /// For people; never parsed.
    pub detail: String,
}

impl Fault {
    /// A fault with `code` and `detail`.
    pub fn new(code: Code, detail: impl Into<String>) -> Fault {
        Fault {
            code,
            detail: detail.into(),
        }
    }

    /// Reads a fault from the message of a Kuri Link `App` fault.
    ///
    /// A message that does not start with a snake_case code and `": "` came
    /// from something other than a depot; it is returned whole as the detail,
    /// with an empty [`Code::Unknown`].
    pub fn parse(message: &str) -> Fault {
        match message.split_once(": ") {
            Some((code, detail)) if is_code(code) => Fault::new(Code::parse(code), detail),
            _ => Fault::new(Code::Unknown(String::new()), message),
        }
    }
}

/// `[a-z][a-z0-9_]*`: the shape every code has, so prose with a colon in it
/// is not mistaken for one.
fn is_code(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The message to put in a Kuri Link `App` fault.
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for Fault {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_round_trips_through_a_message() {
        for code in CODES {
            let fault = Fault::new(code.clone(), "some detail: with a colon");
            assert_eq!(Fault::parse(&fault.to_string()), fault);
        }
    }

    #[test]
    fn codes_are_distinct_snake_case() {
        let mut seen = std::collections::HashSet::new();
        for code in CODES {
            assert!(is_code(code.as_str()), "{code}");
            assert!(seen.insert(code.as_str().to_owned()), "{code} twice");
        }
    }

    #[test]
    fn a_code_from_a_newer_depot_is_kept() {
        let fault = Fault::parse("quota_exceeded: the home's share is full");
        assert_eq!(fault.code, Code::Unknown("quota_exceeded".into()));
        assert_eq!(fault.detail, "the home's share is full");
        assert_eq!(
            fault.to_string(),
            "quota_exceeded: the home's share is full"
        );
    }

    #[test]
    fn prose_is_not_taken_for_a_code() {
        for message in ["Connection reset: by peer", "timed out", "a b: c", ": x"] {
            let fault = Fault::parse(message);
            assert_eq!(fault.code, Code::Unknown(String::new()), "{message}");
            assert_eq!(fault.detail, message);
        }
    }
}
