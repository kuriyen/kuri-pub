//! The methods of app `pub`: their names, arguments and results.
//!
//! Every type here is what travels in a Kuri Link call or stream, through
//! serde.
//!
//! **Requests are checked, replies are read as written.** In an argument,
//! kinds, names, versions, channels and digests check their rules as they are
//! read, so a request that deserializes is one whose names are valid; the
//! depot is where the rules are enforced. In a reply they are plain text (and
//! a [`ReportedDigest`]), so that loosening a rule later is an addition: a
//! depot that allows more still answers an older client, which reads the
//! whole page and skips what it cannot act on. A client checks a value when it
//! is about to use one, by building the request that uses it.
//!
//! Paging cursors (`after`) are text in a request as well: a cursor is the
//! `next` a reply gave, and the depot only compares it bytewise.
//!
//! Read and write can be granted apart without touching this contract: Kuri
//! Link asks its authorizer about each request with the method's name. A
//! read-only grant is [`READ_METHODS`].
//!
//! [`DELIVER`] copies a selection into the depot's share, where a machine on
//! the same network (a PC's mod manager) reads the files directly; see
//! [`DeliverArgs`] and [`Layout`].

use std::collections::BTreeMap;

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::digest::{Digest, ReportedDigest};
use crate::fault::{Code, Fault};
use crate::names::{Channel, Kind, Name, Version};
use crate::told::Told;

/// The Kuri Link app a depot serves.
pub const APP: &str = "pub";

/// `call`: the kinds a depot holds.
pub const KINDS: &str = "kinds";
/// `call`: the names of a kind, a page at a time.
pub const LIST: &str = "list";
/// `call`: the versions of a name, a page at a time.
pub const VERSIONS: &str = "versions";
/// `call`: one version's manifest, by version or by channel.
pub const MANIFEST: &str = "manifest";
/// `call`: which blobs a depot holds.
pub const HAS: &str = "has";
/// `call`: how much room the disk of the depot's store has, and what its
/// blobs take.
pub const SPACE: &str = "space";
/// `call`: records a version.
pub const PUBLISH: &str = "publish";
/// `call`: records a candidate, a version only the person it was made for
/// and the owners may read until an owner keeps it.
pub const OFFER: &str = "offer";
/// `call`: moves a channel.
pub const SET_CHANNEL: &str = "set_channel";
/// `call`: copies versions into the depot's share.
pub const DELIVER: &str = "deliver";
/// `open`: streams a blob down.
pub const GET: &str = "get";
/// `open`: streams a blob up.
pub const PUT: &str = "put";

/// The methods a client `call`s.
pub const CALLS: [&str; 12] = [
    KINDS,
    LIST,
    VERSIONS,
    MANIFEST,
    HAS,
    SPACE,
    PUBLISH,
    OFFER,
    SET_CHANNEL,
    DELIVER,
    crate::told::TOLD,
    crate::forget::FORGET,
];
/// The methods a client `open`s a stream to.
pub const OPENS: [&str; 2] = [GET, PUT];

/// `call` and `open`: another method, asked by a facade for whoever asked
/// the facade; see [`OnBehalf`]. Between a facade and its depot only: a
/// facade does not answer it.
pub const ON_BEHALF: &str = "on_behalf";

/// The name a depot pairs its facade as, among the services.
pub const FACADE: &str = "facade";

/// The methods that change nothing.
pub const READ_METHODS: [&str; 7] = [KINDS, LIST, VERSIONS, MANIFEST, HAS, SPACE, GET];

/// Page size when a request names none.
pub const DEFAULT_LIMIT: u32 = 100;
/// Largest page a depot returns, whatever was asked.
pub const MAX_LIMIT: u32 = 1000;
/// Most digests in one `has`.
pub const MAX_HAS: usize = 1024;
/// Most manifests one `deliver` reads, the lists it expands and their
/// members included.
pub const MAX_DELIVER: usize = 1024;
/// A depot's default cap on one blob, in bytes (64 GiB).
pub const DEFAULT_MAX_BLOB: u64 = 64 << 30;
/// The buffer a depot streams a `put` through, so its memory does not depend
/// on a blob's size.
pub const PUT_BUFFER: usize = 64 * 1024;

/// The page size a depot serves for `limit`.
pub fn page_size(limit: Option<u32>) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize
}

/// Arguments of a method that takes none, as `kinds`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

/// One kind in the reply to `kinds`, which lists them in bytewise order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindCount {
    /// The kind, as the depot reports it.
    pub kind: String,
    /// How many names it has.
    pub names: u64,
}

/// The reply to `space`. All of it is in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    /// What the blobs in the store hold, manifests included.
    pub blobs: u64,
    /// The disk the store is on; absent where that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<Disk>,
}

/// The disk a depot's store is on, in [`Space`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// How large it is.
    pub total: u64,
    /// What the depot can still write to it. Others may write there too, and
    /// none of it is kept for whoever asked.
    pub free: u64,
}

/// Arguments of `list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// Which kind.
    pub kind: Kind,
    /// Start after this name; the previous page's `next`, as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Page size; see [`page_size`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Where a channel points, and how many times it has moved.
///
/// `seq` starts at 1 and grows on every move, a rollback included. A client
/// refuses a reply whose `seq` is below one it has already seen for that
/// channel: that reply is stale, not a rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPointer {
    /// The version it points at, as the depot reports it.
    pub version: String,
    /// Its position.
    pub seq: u64,
}

/// One name in a page of `list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    /// The name, as the depot reports it.
    pub name: String,
    /// How many versions it has.
    pub versions: u64,
    /// Its channels, by name as the depot reports them.
    pub channels: BTreeMap<String, ChannelPointer>,
}

/// A page of `list`, in bytewise order of the names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListPage {
    /// The names.
    pub items: Vec<ListItem>,
    /// Pass as `after` for the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Arguments of `versions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionsArgs {
    /// Which kind.
    pub kind: Kind,
    /// Which name.
    pub name: Name,
    /// Start after this version; the previous page's `next`, as given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Page size; see [`page_size`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// One version in a page of `versions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionItem {
    /// The version, as the depot reports it.
    pub version: String,
    /// Its manifest's digest.
    pub manifest: ReportedDigest,
    /// When the depot recorded it, in milliseconds since the Unix epoch.
    pub published: u64,
    /// Whom it was made for, while it is a candidate; absent on a version
    /// everyone may read. See [`OfferArgs`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_for: Option<String>,
}

/// A page of `versions`, in the order they were published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionsPage {
    /// The versions.
    pub items: Vec<VersionItem>,
    /// Pass as `after` for the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Arguments of `manifest`: a version, or a channel, not both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestArgs {
    /// Which kind.
    pub kind: Kind,
    /// Which name.
    pub name: Name,
    /// This version…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
    /// …or the one this channel points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
}

/// What `manifest` asks for, once checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At<'a> {
    /// A version.
    Version(&'a Version),
    /// A channel's version.
    Channel(&'a Channel),
}

impl ManifestArgs {
    /// The version or channel asked for. Both or neither is `bad_name`.
    pub fn at(&self) -> Result<At<'_>, Fault> {
        match (&self.version, &self.channel) {
            (Some(v), None) => Ok(At::Version(v)),
            (None, Some(c)) => Ok(At::Channel(c)),
            _ => Err(Fault::new(
                Code::BadName,
                "manifest takes a version or a channel, not both or neither",
            )),
        }
    }
}

/// The reply to `manifest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestReply {
    /// The version, as the depot reports it.
    pub version: String,
    /// The manifest's digest.
    pub digest: ReportedDigest,
    /// The manifest, as stored. A client checks it with
    /// [`crate::Manifest::from_value`] before acting on it; a manifest that
    /// uses a rule this client does not know yet fails there, alone.
    pub manifest: Value,
    /// The channel's position, when asked by channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

/// Arguments of `has`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HasArgs {
    /// At most [`MAX_HAS`]. The reply is one `bool` for each, in order.
    pub digests: Vec<Digest>,
}

impl HasArgs {
    /// Refuses more than [`MAX_HAS`] digests with `too_large`.
    pub fn check(&self) -> Result<(), Fault> {
        if self.digests.len() > MAX_HAS {
            return Err(Fault::new(
                Code::TooLarge,
                format!("{} digests, over {MAX_HAS}", self.digests.len()),
            ));
        }
        Ok(())
    }
}

/// Arguments of `publish`. The manifest is checked with
/// [`crate::Manifest::from_value`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishArgs {
    /// The manifest.
    pub manifest: Value,
}

/// The reply to `publish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishReply {
    /// The manifest's digest.
    pub digest: ReportedDigest,
    /// `false` when this exact manifest was already the version.
    pub created: bool,
}

/// The fault `publish` returns when the version exists with other content.
/// Its detail names the stored manifest, so a client can tell a retry it got
/// wrong from a real conflict.
pub fn conflict(stored: &Digest) -> Fault {
    Fault::new(Code::Conflict, format!("stored {stored}"))
}

/// Arguments of `offer`, which records a candidate: a version made for one
/// person, which only they and the owners may read. To anyone else it, its
/// manifest and every blob that belongs to candidates alone are `not_found`,
/// as what does not exist is.
///
/// An owner keeps it by pointing a channel at it, and from then on it is a
/// version like any other, for good. So a channel never points at a
/// candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferArgs {
    /// The manifest, checked as `publish` checks one.
    pub manifest: Value,
    /// Whom it was made for: a person's name in this home.
    pub person: String,
    /// What they had told their assistant when it handed this in, as the
    /// builder learned it from the assistant's bridge. Kept beside the
    /// candidate until an owner keeps it, and told to no one but them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::told::asked"
    )]
    pub told: Option<Told>,
}

/// Arguments of `on_behalf`: what a facade passes on, and for whom.
///
/// A depot reads `claims` only from a peer it paired as [`FACADE`]. From any
/// other it answers as for someone it knows nothing of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnBehalf {
    /// The claims the facade's gateway vouched for.
    pub claims: Value,
    /// The method asked for.
    pub method: String,
    /// Its arguments, as they came.
    pub args: Value,
}

/// Arguments of `set_channel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetChannelArgs {
    /// Which kind.
    pub kind: Kind,
    /// Which name.
    pub name: Name,
    /// Which channel.
    pub channel: Channel,
    /// The version it is to point at; it must exist.
    pub version: Version,
    /// The `seq` the caller last saw, `0` if the channel did not exist. When
    /// given and not the channel's current `seq`, the move is refused with
    /// `channel_moved`. A position rather than a version: A→B→A would pass a
    /// version check although the channel moved twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<u64>,
}

/// The reply to `set_channel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetChannelReply {
    /// Where the channel pointed before, if it existed, as the depot reports
    /// it.
    pub previous: Option<String>,
    /// Its new position.
    pub seq: u64,
}

/// Arguments of `deliver`: what to copy into the depot's share.
///
/// Each digest names a published manifest, as `versions` and `manifest`
/// report it. A manifest with no files and some `deps` is a **list**: its
/// members are delivered in its place, each `dep` naming a version of its
/// `kind` and `name` exactly by `req` (a list may name other lists). Any other
/// manifest is delivered with its files; its `deps` are not followed.
///
/// The depot copies each file from its store, checks it against its digest,
/// and moves it into place under the share; see [`Layout`] for where. A file
/// already there with the same content is left as it is, so delivering again
/// is harmless. A file already there with other content is never replaced:
/// the delivery is refused with `conflict` before anything is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliverArgs {
    /// Manifests to deliver, at least one; with the lists they expand to, at
    /// most [`MAX_DELIVER`].
    pub manifests: Vec<Digest>,
    /// Where under the share the files go; [`Layout::Tree`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
}

impl DeliverArgs {
    /// Refuses an empty selection with `bad_name` and one over
    /// [`MAX_DELIVER`] with `too_large`. Lists are counted when the depot
    /// expands them.
    pub fn check(&self) -> Result<(), Fault> {
        if self.manifests.is_empty() {
            return Err(Fault::new(Code::BadName, "deliver needs a manifest"));
        }
        if self.manifests.len() > MAX_DELIVER {
            return Err(Fault::new(
                Code::TooLarge,
                format!("{} manifests, over {MAX_DELIVER}", self.manifests.len()),
            ));
        }
        Ok(())
    }
}

/// Where a delivered version's files go under the share: always inside the
/// directory of its kind, so each kind can be one folder a program on the PC
/// is pointed at.
///
/// Every part of the path is a checked kind, name, version or manifest path,
/// so it is a valid relative path on Windows as well, and cannot climb out of
/// the share.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// `<kind>/<name>/<version>/<path>`: every version in a directory of its
    /// own, so nothing two versions hold can collide.
    #[default]
    Tree,
    /// `<kind>/<path>`: the manifest's paths straight under the kind's
    /// directory, for a program that only looks at the top of the folder it
    /// is given. MO2's Downloads tab lists only the archives at the top of
    /// its download directory, and a game's mod folder (Baldur's Gate 3's
    /// `Mods`) is flat as well. Two versions whose files share a path
    /// conflict, and the second is refused.
    Flat,
}

impl Layout {
    /// The directory, relative to the share and `/`-separated, that a
    /// version's manifest paths are placed under.
    pub fn dir(self, kind: &Kind, name: &Name, version: &Version) -> String {
        match self {
            Layout::Tree => format!("{kind}/{name}/{version}"),
            Layout::Flat => kind.to_string(),
        }
    }
}

/// One version a `deliver` placed, in the order it was reached: the
/// selection's order, with a list's members in place of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivered {
    /// Its kind, as the depot reports it.
    pub kind: String,
    /// Its name, as the depot reports it.
    pub name: String,
    /// Its version, as the depot reports it.
    pub version: String,
    /// Its manifest's digest.
    pub manifest: ReportedDigest,
    /// The directory its paths were placed under, relative to the share and
    /// `/`-separated.
    pub dir: String,
    /// How many files it has.
    pub files: u64,
    /// How many of them this delivery wrote; the rest were already there with
    /// the same content.
    pub copied: u64,
    /// How many bytes this delivery wrote.
    pub bytes: u64,
}

/// The reply to `deliver`, sent once every file is in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliverReply {
    /// What was delivered, one entry per version.
    pub items: Vec<Delivered>,
}

/// Arguments of `get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    /// Which blob.
    pub digest: Digest,
    /// Start here, to resume; past the end is `bad_range`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

/// Arguments of `put`. The client then sends exactly `size` bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutArgs {
    /// What the bytes must hash to.
    pub digest: Digest,
    /// How many bytes follow.
    pub size: u64,
}

/// A fault carried inside a stream, where Kuri Link has no fault to give.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultBody {
    /// The code, as [`Code::as_str`] spells it.
    pub code: String,
    /// For people.
    pub detail: String,
}

/// The one result a depot sends at the end of a `put`, or as soon as it
/// knows the blob is already there. A client reads it before treating a
/// failed write as the outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PutResult {
    /// Stored now (`true`), or already there (`false`).
    Stored {
        /// Whether this `put` stored it.
        stored: bool,
    },
    /// Refused after the stream began.
    Error {
        /// Why.
        error: FaultBody,
    },
}

impl From<Fault> for PutResult {
    fn from(f: Fault) -> PutResult {
        PutResult::Error {
            error: FaultBody {
                code: f.code.as_str().to_owned(),
                detail: f.detail,
            },
        }
    }
}

impl PutResult {
    /// `Ok(stored)`, or the fault.
    pub fn into_result(self) -> Result<bool, Fault> {
        match self {
            PutResult::Stored { stored } => Ok(stored),
            PutResult::Error { error } => Err(Fault::new(Code::parse(&error.code), error.detail)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(t: &T) {
        let v = Value::serialized(t).unwrap();
        assert_eq!(&v.deserialized::<T>().unwrap(), t);
    }

    fn map(entries: &[(&str, Value)]) -> Value {
        Value::Map(
            entries
                .iter()
                .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                .collect(),
        )
    }

    /// What serves the contract by these lists, a depot or a facade, serves
    /// each method once and every read among them.
    #[test]
    fn calls_and_opens_name_each_method_once() {
        let all: Vec<&str> = CALLS.iter().chain(OPENS.iter()).copied().collect();
        let mut unique = all.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), all.len(), "{all:?}");
        for read in READ_METHODS {
            assert!(all.contains(&read), "{read}");
        }
    }

    #[test]
    fn page_size_defaults_and_caps() {
        assert_eq!(page_size(None), 100);
        assert_eq!(page_size(Some(5)), 5);
        assert_eq!(page_size(Some(5000)), 1000);
        assert_eq!(page_size(Some(0)), 1);
    }

    #[test]
    fn optional_arguments_are_left_out_not_null() {
        let args = ListArgs {
            kind: Kind::new("mod.bg3").unwrap(),
            after: None,
            limit: None,
        };
        assert_eq!(
            Value::serialized(&args).unwrap(),
            map(&[("kind", Value::Text("mod.bg3".into()))])
        );
        round_trip(&args);
    }

    #[test]
    fn arguments_with_a_bad_name_do_not_deserialize() {
        let v = map(&[("kind", Value::Text("App".into()))]);
        v.deserialized::<ListArgs>().unwrap_err();
        let v = map(&[
            ("kind", Value::Text("app".into())),
            ("name", Value::Text("CON".into())),
        ]);
        v.deserialized::<VersionsArgs>().unwrap_err();
    }

    #[test]
    fn manifest_takes_a_version_or_a_channel() {
        let mut args = ManifestArgs {
            kind: Kind::new("app").unwrap(),
            name: Name::new("x").unwrap(),
            version: Some(Version::new("1").unwrap()),
            channel: None,
        };
        assert!(matches!(args.at(), Ok(At::Version(_))));
        args.channel = Some(Channel::new("stable").unwrap());
        assert_eq!(args.at().unwrap_err().code, Code::BadName);
        args.version = None;
        assert!(matches!(args.at(), Ok(At::Channel(_))));
        args.channel = None;
        assert_eq!(args.at().unwrap_err().code, Code::BadName);
    }

    #[test]
    fn has_is_capped() {
        let d = Digest::sha256(b"");
        HasArgs {
            digests: vec![d.clone(); MAX_HAS],
        }
        .check()
        .unwrap();
        let err = HasArgs {
            digests: vec![d; MAX_HAS + 1],
        }
        .check()
        .unwrap_err();
        assert_eq!(err.code, Code::TooLarge);
    }

    #[test]
    fn conflict_names_the_stored_manifest() {
        let d = Digest::sha256(b"x");
        let f = Fault::parse(&conflict(&d).to_string());
        assert_eq!(f.code, Code::Conflict);
        assert_eq!(f.detail, format!("stored sha256:{}", d.hex()));
    }

    #[test]
    fn set_channel_round_trips_with_and_without_expect() {
        let mut args = SetChannelArgs {
            kind: Kind::new("app").unwrap(),
            name: Name::new("x").unwrap(),
            channel: Channel::new("stable").unwrap(),
            version: Version::new("2").unwrap(),
            expect: Some(0),
        };
        round_trip(&args);
        args.expect = None;
        round_trip(&args);
        // Replies are built from the wire here and below, as a client meets
        // them, so the tests read the same whatever type a field has.
        for reply in [
            map(&[("previous", Value::Null), ("seq", Value::Integer(1.into()))]),
            map(&[
                ("previous", Value::Text("1".into())),
                ("seq", Value::Integer(7.into())),
            ]),
        ] {
            let r: SetChannelReply = reply.deserialized().unwrap();
            assert_eq!(Value::serialized(&r).unwrap(), reply);
        }
    }

    #[test]
    fn list_pages_carry_channel_positions() {
        let wire = map(&[(
            "items",
            Value::Array(vec![map(&[
                ("name", Value::Text("x".into())),
                ("versions", Value::Integer(2.into())),
                (
                    "channels",
                    map(&[(
                        "stable",
                        map(&[
                            ("version", Value::Text("1".into())),
                            ("seq", Value::Integer(3.into())),
                        ]),
                    )]),
                ),
            ])]),
        )]);
        let page: ListPage = wire.deserialized().unwrap();
        assert_eq!(page.items[0].channels.values().next().unwrap().seq, 3);
        assert_eq!(Value::serialized(&page).unwrap(), wire);
    }

    fn digest_wire(alg: &str, hex: &str) -> Value {
        map(&[
            ("alg", Value::Text(alg.into())),
            ("hex", Value::Text(hex.into())),
        ])
    }

    /// What a later depot may say: a kind with two dots, a name and a version
    /// today's segment rule refuses, a channel with a dot, a digest under an
    /// algorithm this contract does not define yet.
    const LATER_KIND: &str = "mod.bg3.extra";
    const LATER_NAME: &str = "CON";
    const LATER_VERSION: &str = "1.0.";
    const LATER_CHANNEL: &str = "beta.2";

    #[test]
    fn replies_read_what_a_later_depot_may_allow() {
        for (what, s) in [
            ("kind", Kind::new(LATER_KIND).err()),
            ("name", Name::new(LATER_NAME).err()),
            ("version", Version::new(LATER_VERSION).err()),
            ("channel", Channel::new(LATER_CHANNEL).err()),
        ] {
            assert!(s.is_some(), "{what}: pick a value today's rule refuses");
        }
        let later_digest = digest_wire("merkle", &"0".repeat(64));
        Digest::new("merkle", "0".repeat(64)).unwrap_err();

        let kinds = Value::Array(vec![map(&[
            ("kind", Value::Text(LATER_KIND.into())),
            ("names", Value::Integer(1.into())),
        ])]);
        kinds.deserialized::<Vec<KindCount>>().expect("kinds");

        let list = map(&[
            (
                "items",
                Value::Array(vec![map(&[
                    ("name", Value::Text(LATER_NAME.into())),
                    ("versions", Value::Integer(1.into())),
                    (
                        "channels",
                        map(&[(
                            LATER_CHANNEL,
                            map(&[
                                ("version", Value::Text(LATER_VERSION.into())),
                                ("seq", Value::Integer(1.into())),
                            ]),
                        )]),
                    ),
                ])]),
            ),
            ("next", Value::Text(LATER_NAME.into())),
        ]);
        let page: ListPage = list.deserialized().expect("list");
        // The cursor a later depot gave goes back to it unchanged.
        let next = map(&[
            ("kind", Value::Text("app".into())),
            (
                "after",
                Value::Text(page.next.as_ref().map(|n| n.to_string()).unwrap()),
            ),
        ]);
        next.deserialized::<ListArgs>().expect("list cursor");

        let versions = map(&[
            (
                "items",
                Value::Array(vec![map(&[
                    ("version", Value::Text(LATER_VERSION.into())),
                    ("manifest", later_digest.clone()),
                    ("published", Value::Integer(1.into())),
                ])]),
            ),
            ("next", Value::Text(LATER_VERSION.into())),
        ]);
        let page: VersionsPage = versions.deserialized().expect("versions");
        let reported: ReportedDigest = Value::serialized(&page.items[0].manifest)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(reported.known().unwrap_err().code, Code::UnsupportedAlg);
        let next = map(&[
            ("kind", Value::Text("app".into())),
            ("name", Value::Text("x".into())),
            ("after", Value::Text(LATER_VERSION.into())),
        ]);
        next.deserialized::<VersionsArgs>()
            .expect("versions cursor");

        map(&[
            ("version", Value::Text(LATER_VERSION.into())),
            ("digest", later_digest.clone()),
            ("manifest", map(&[])),
            ("seq", Value::Integer(2.into())),
        ])
        .deserialized::<ManifestReply>()
        .expect("manifest");

        map(&[("digest", later_digest), ("created", Value::Bool(true))])
            .deserialized::<PublishReply>()
            .expect("publish");

        map(&[
            ("previous", Value::Text(LATER_VERSION.into())),
            ("seq", Value::Integer(2.into())),
        ])
        .deserialized::<SetChannelReply>()
        .expect("set_channel");
    }

    #[test]
    fn a_reported_digest_is_checked_when_used() {
        let d = Digest::sha256(b"x");
        let reported = ReportedDigest::from(d.clone());
        assert_eq!(reported.known().unwrap(), d);
        let short = ReportedDigest {
            alg: "sha256".into(),
            hex: "00".into(),
        };
        assert_eq!(short.known().unwrap_err().code, Code::BadName);
    }

    #[test]
    fn put_result_wire_forms() {
        let stored = PutResult::Stored { stored: false };
        assert_eq!(
            Value::serialized(&stored).unwrap(),
            map(&[("stored", Value::Bool(false))])
        );
        round_trip(&stored);
        let failed = PutResult::from(Fault::new(Code::DigestMismatch, "got sha256:00"));
        round_trip(&failed);
        let fault = failed.into_result().unwrap_err();
        assert_eq!(fault.code, Code::DigestMismatch);
        assert!(stored.into_result().is_ok());
    }

    #[test]
    fn read_methods_are_the_ones_that_change_nothing() {
        for m in [PUBLISH, SET_CHANNEL, PUT, DELIVER] {
            assert!(!READ_METHODS.contains(&m));
        }
    }

    #[test]
    fn deliver_takes_one_to_max_deliver_manifests() {
        let d = Digest::sha256(b"m");
        let args = |n| DeliverArgs {
            manifests: vec![d.clone(); n],
            layout: None,
        };
        assert_eq!(args(0).check().unwrap_err().code, Code::BadName);
        args(1).check().unwrap();
        args(MAX_DELIVER).check().unwrap();
        assert_eq!(
            args(MAX_DELIVER + 1).check().unwrap_err().code,
            Code::TooLarge
        );
    }

    #[test]
    fn deliver_layout_on_the_wire() {
        let d = Digest::sha256(b"m");
        let mut args = DeliverArgs {
            manifests: vec![d.clone()],
            layout: None,
        };
        assert_eq!(
            Value::serialized(&args).unwrap(),
            map(&[(
                "manifests",
                Value::Array(vec![Value::serialized(&d).unwrap()])
            )])
        );
        round_trip(&args);
        args.layout = Some(Layout::Flat);
        let wire = Value::serialized(&args).unwrap();
        assert_eq!(
            wire.as_map().unwrap()[1],
            (Value::Text("layout".into()), Value::Text("flat".into()))
        );
        round_trip(&args);
        for (layout, ok) in [
            ("tree", true),
            ("flat", true),
            ("Tree", false),
            ("../x", false),
        ] {
            let v = map(&[
                (
                    "manifests",
                    Value::Array(vec![Value::serialized(&d).unwrap()]),
                ),
                ("layout", Value::Text(layout.into())),
            ]);
            assert_eq!(v.deserialized::<DeliverArgs>().is_ok(), ok, "{layout}");
        }
        assert_eq!(Layout::default(), Layout::Tree);
    }

    #[test]
    fn layouts_place_a_version_under_its_kind() {
        let kind = Kind::new("mod.bg3").unwrap();
        let name = Name::new("Better Camera").unwrap();
        let version = Version::new("1.0").unwrap();
        assert_eq!(
            Layout::Tree.dir(&kind, &name, &version),
            "mod.bg3/Better Camera/1.0"
        );
        assert_eq!(Layout::Flat.dir(&kind, &name, &version), "mod.bg3");
    }

    #[test]
    fn a_deliver_reply_is_read_as_written() {
        let wire = map(&[(
            "items",
            Value::Array(vec![map(&[
                ("kind", Value::Text(LATER_KIND.into())),
                ("name", Value::Text(LATER_NAME.into())),
                ("version", Value::Text(LATER_VERSION.into())),
                ("manifest", digest_wire("merkle", &"0".repeat(64))),
                ("dir", Value::Text("anything/at/all".into())),
                ("files", Value::Integer(2.into())),
                ("copied", Value::Integer(1.into())),
                ("bytes", Value::Integer(5.into())),
            ])]),
        )]);
        let reply: DeliverReply = wire.deserialized().unwrap();
        assert_eq!(reply.items[0].copied, 1);
        assert_eq!(Value::serialized(&reply).unwrap(), wire);
    }
}
