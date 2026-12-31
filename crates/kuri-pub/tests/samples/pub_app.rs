//! `pub`, the depot's app (docs/contract.md).

use std::collections::BTreeMap;

use ciborium::Value;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::{
    self, ChannelPointer, DEFAULT_MAX_BLOB, DeliverArgs, DeliverReply, Delivered, Disk, Empty,
    GetArgs, HasArgs, KindCount, Layout, ListArgs, ListItem, ListPage, MAX_LIMIT, ManifestArgs,
    ManifestReply, OfferArgs, PublishArgs, PublishReply, PutArgs, PutResult, SetChannelArgs,
    SetChannelReply, Space, VersionItem, VersionsArgs, VersionsPage,
};
use kuri_pub::names::{MAX_LABEL, MAX_NAME, MAX_PATH, MAX_VERSION};
use kuri_pub::told::{OfVersion, TOLD};
use kuri_pub::{
    Channel, Code, Dep, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin,
    ReportedDigest, Version, access, cbor,
};

use crate::folder::{self, App, Folder};
use crate::{LARGE, WHEN, longest, longest_path};

pub const APP: App = App {
    name: methods::APP,
    methods: access::PUB,
    no_reply: &[FORGET],
    module: include_str!("../../src/methods.rs"),
    // What a facade asks its depot is between the two, and no page's.
    not_methods: &["APP", "ON_BEHALF", "FACADE"],
    document: include_str!("../../../../docs/contract.md"),
    served_by: &["kuri-pub-depot", "kuri-pub-facade"],
    make,
};

/// What a file of a version holds: `get` sends it, `put` takes it, and the
/// manifests name it.
const BLOB: &[u8] = "只是幾個字節\nonly a few bytes\n".as_bytes();

fn kind(s: &str) -> Kind {
    Kind::new(s).unwrap()
}

fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

fn version(s: &str) -> Version {
    Version::new(s).unwrap()
}

fn channel(s: &str) -> Channel {
    Channel::new(s).unwrap()
}

fn digest(of: &str) -> Digest {
    Digest::sha256(of.as_bytes())
}

/// The longest kind, name and version there are.
fn longest_names() -> (Kind, Name, Version) {
    let label = |c: &str| c.repeat(MAX_LABEL);
    (
        kind(&format!("{}.{}", label("k"), label("q"))),
        name(&longest(MAX_NAME)),
        version(&longest(MAX_VERSION)),
    )
}

/// A mod: two files and what its kind says of it.
fn camera() -> Manifest {
    ManifestBuilder::new(&kind("mod.bg3"), &name("Camera"), &version("1.1"))
        .file("Camera.pak", &Digest::sha256(BLOB), BLOB.len() as u64)
        .file("info.json", &digest("{}"), 2)
        .meta([("game", "bg3")])
        .build()
        .unwrap()
}

/// A list: no files, and what it names.
fn evening() -> Manifest {
    let dep = |name: &str, req: &str| Dep {
        kind: kind("mod.bg3"),
        name: self::name(name),
        req: req.into(),
    };
    ManifestBuilder::new(&kind("mod.bg3"), &name("晚間"), &version("1"))
        .deps(&[dep("Camera", "1.1"), dep("月光", "第三版")])
        .build()
        .unwrap()
}

/// A page changed for a person.
fn page() -> Manifest {
    ManifestBuilder::new(&kind("app"), &name("page"), &version("1.0+p1"))
        .file("index.html", &digest("<p>blue</p>"), 11)
        .origin(&Origin::Patch {
            base: digest("the manifest of 1.0"),
            patch: digest("the patch record"),
            source: digest("the source changed"),
        })
        .build()
        .unwrap()
}

/// Every key a manifest may have, a file past 32 bits and the longest path.
fn full() -> Manifest {
    ManifestBuilder::new(&kind("app"), &name("筆記"), &version("2.0"))
        .file("素材/封面.png", &digest("a cover"), 7)
        .file("data.bin", &digest("a large file"), LARGE)
        .file(&longest_path(MAX_PATH), &digest(""), 0)
        .meta([("title", "筆記本"), ("license", "MIT")])
        .target("windows", "x86_64")
        .deps(&[Dep {
            kind: kind("lib"),
            name: name("fonts"),
            req: ">=3".into(),
        }])
        .origin(&Origin::Build {
            source: digest("the source"),
        })
        .created(WHEN)
        .build()
        .unwrap()
}

/// What `manifest` answers for `m`: as the depot stored it.
fn stored(m: &Manifest, seq: Option<u64>) -> ManifestReply {
    ManifestReply {
        version: m.version().to_string(),
        digest: m.digest().clone().into(),
        manifest: cbor::decode(m.bytes()).unwrap(),
        seq,
    }
}

fn make(f: &mut Folder) {
    lists(f);
    versions(f);
    manifests(f);
    changes(f);
    blobs(f);
    f.faults(
        &[
            (
                Code::BadName,
                "kind \"App\" is not a label, or two joined by a dot",
            ),
            (Code::BadManifest, "manifest has no format"),
            (Code::BadRange, "offset 12 is past the end (11 bytes)"),
            (Code::NotFound, "mod.bg3 月光"),
            (Code::Conflict, &format!("stored {}", camera().digest())),
            (
                Code::MissingBlobs,
                &format!("1 of 2 files not stored: {} (info.json)", digest("{}")),
            ),
            (
                Code::DigestMismatch,
                &format!("the store's blob {} hashes to {}", digest("a"), digest("b")),
            ),
            (Code::SizeMismatch, "10 bytes, 11 announced"),
            (Code::ChannelMoved, "channel stable is at 4, not 3"),
            (Code::TooLarge, "1025 digests, over 1024"),
            (Code::UnsupportedAlg, "digest algorithm \"md5\""),
            (Code::Storage, "the depot is out of reach: timed out"),
            (
                Code::NoShare,
                "this depot was started without a share to deliver to",
            ),
            (
                Code::ReadOnly,
                "1.0+p1 is a candidate, which only an owner keeps, in the native app or on \
                 the setup page",
            ),
        ],
        None,
    );
}

fn lists(f: &mut Folder) {
    f.args(methods::KINDS, "", &Empty {});
    let count = |kind: &str, names| KindCount {
        kind: kind.into(),
        names,
    };
    f.reply(
        methods::KINDS,
        "",
        &vec![count("app", 1), count("mod.bg3", 1204)],
    );
    f.reply(methods::KINDS, "empty", &Vec::<KindCount>::new());

    let args = ListArgs {
        kind: kind("mod.bg3"),
        after: None,
        limit: None,
    };
    f.args(methods::LIST, "", &args);
    let page = ListArgs {
        after: Some("月光".into()),
        limit: Some(2),
        ..args
    };
    f.args(methods::LIST, "page", &page);
    let (long_kind, long_name, _) = longest_names();
    let most = ListArgs {
        kind: long_kind,
        after: Some(long_name.to_string()),
        limit: Some(MAX_LIMIT),
    };
    f.args(methods::LIST, "longest", &most);

    let at = |version: &str, seq| ChannelPointer {
        version: version.into(),
        seq,
    };
    let item = |name: &str, versions, channels: Vec<(&str, ChannelPointer)>| ListItem {
        name: name.into(),
        versions,
        channels: channels
            .into_iter()
            .map(|(name, at)| (name.to_owned(), at))
            .collect(),
    };
    let camera = item(
        "Camera",
        2,
        vec![("beta", at("1.1", 1)), ("stable", at("1.0", 3))],
    );
    let last = ListPage {
        items: vec![camera, item("月光", 1, vec![])],
        next: None,
    };
    f.reply(methods::LIST, "", &last);
    let next = ListPage {
        items: vec![
            item("晚間", 1, vec![("stable", at("1", 1))]),
            item(long_name.as_str(), 1, vec![]),
        ],
        next: Some(long_name.to_string()),
    };
    f.reply(methods::LIST, "next", &next);
    let none = ListPage {
        items: vec![],
        next: None,
    };
    f.reply(methods::LIST, "empty", &none);

    // Names a later depot may allow, and this one's rules refuse in a
    // request. A client reads the page, and skips what it cannot ask for.
    let (looser, version, channel) = ("CON", "1.0.", "beta.2");
    Name::new(looser).unwrap_err();
    Version::new(version).unwrap_err();
    Channel::new(channel).unwrap_err();
    let read = f.later("list.reply.names", &none, |v| {
        *v = Value::serialized(&ListPage {
            items: vec![item(looser, 1, vec![(channel, at(version, 1))])],
            next: Some(looser.into()),
        })
        .unwrap();
    });
    assert_eq!(read.items[0].name, looser);
}

fn versions(f: &mut Folder) {
    let args = VersionsArgs {
        kind: kind("mod.bg3"),
        name: name("Camera"),
        after: None,
        limit: None,
    };
    f.args(methods::VERSIONS, "", &args);
    let page = VersionsArgs {
        after: Some("1.0".into()),
        limit: Some(1),
        ..args
    };
    f.args(methods::VERSIONS, "page", &page);
    let (kind, name, version) = longest_names();
    let most = VersionsArgs {
        kind,
        name,
        after: Some(version.to_string()),
        limit: Some(MAX_LIMIT),
    };
    f.args(methods::VERSIONS, "longest", &most);

    let item = |version: &str, manifest: &Digest, held_for: Option<&str>| VersionItem {
        version: version.into(),
        manifest: manifest.clone().into(),
        published: WHEN,
        held_for: held_for.map(str::to_owned),
    };
    let last = VersionsPage {
        items: vec![
            item("1.1", camera().digest(), None),
            item("1.1+p1", &digest("a candidate"), Some("ana")),
        ],
        next: None,
    };
    f.reply(methods::VERSIONS, "", &last);
    let next = VersionsPage {
        items: vec![item(version.as_str(), &digest("another"), None)],
        next: Some(version.to_string()),
    };
    f.reply(methods::VERSIONS, "next", &next);
    let none = VersionsPage {
        items: vec![],
        next: None,
    };
    f.reply(methods::VERSIONS, "empty", &none);

    // The second algorithm the contract keeps a place for. A client reads
    // the page, and refuses the digest where it is about to use it.
    let read = f.later("versions.reply.alg", &last, |v| {
        let manifest = folder::at(folder::at(v, "items"), "manifest");
        folder::set(manifest, "alg", Value::Text("merkle".into()));
    });
    let known = read.items[0].manifest.known();
    assert_eq!(known.unwrap_err().code, Code::UnsupportedAlg);
}

fn manifests(f: &mut Folder) {
    let ask = |m: &Manifest| ManifestArgs {
        kind: m.kind().clone(),
        name: m.name().clone(),
        version: Some(m.version().clone()),
        channel: None,
    };
    let (kind, name, version) = longest_names();
    for (case, args) in [
        ("", ask(&camera())),
        (
            "channel",
            ManifestArgs {
                version: None,
                channel: Some(channel("stable")),
                ..ask(&page())
            },
        ),
        (
            "longest",
            ManifestArgs {
                kind,
                name,
                version: Some(version),
                channel: None,
            },
        ),
    ] {
        args.at().unwrap();
        f.args(methods::MANIFEST, case, &args);
    }

    f.reply(methods::MANIFEST, "", &stored(&camera(), None));
    f.reply(methods::MANIFEST, "channel", &stored(&page(), Some(3)));
    f.reply(methods::MANIFEST, "list", &stored(&evening(), None));
    f.reply(methods::MANIFEST, "full", &stored(&full(), None));
    let nothing = ManifestBuilder::new(&self::kind("app"), &self::name("空"), &self::version("1"));
    let nothing = nothing.build().unwrap();
    f.reply(methods::MANIFEST, "empty", &stored(&nothing, None));

    // A manifest with keys this contract does not have, which a depot keeps
    // at every depth, and its digest covers.
    let more = Manifest::from_value(folder::grown(full().value())).unwrap();
    let read = f.later("manifest.reply.keys", &stored(&full(), None), |v| {
        *v = Value::serialized(&stored(&more, None)).unwrap();
    });
    let read = Manifest::from_value(read.manifest).unwrap();
    assert_eq!(read.digest(), more.digest());
    assert_eq!(read.files(), full().files());
    assert_ne!(read.digest(), full().digest());
}

fn changes(f: &mut Folder) {
    let publish = |m: &Manifest| PublishArgs {
        manifest: m.value().clone(),
    };
    let published = |m: &Manifest, created| PublishReply {
        digest: m.digest().clone().into(),
        created,
    };
    f.args(methods::PUBLISH, "", &publish(&camera()));
    f.args(methods::PUBLISH, "list", &publish(&evening()));
    f.args(methods::PUBLISH, "full", &publish(&full()));
    f.reply(methods::PUBLISH, "", &published(&camera(), true));
    f.reply(methods::PUBLISH, "again", &published(&camera(), false));

    let offer = OfferArgs {
        manifest: page().value().clone(),
        person: "ana".into(),
        told: None,
    };
    f.args(methods::OFFER, "", &offer);
    let with_their_words = OfferArgs {
        told: Some(crate::words()),
        ..offer
    };
    f.args(methods::OFFER, "told", &with_their_words);
    f.reply(methods::OFFER, "", &published(&page(), true));
    f.reply(methods::OFFER, "again", &published(&page(), false));
    let of = OfVersion {
        kind: page().kind().clone(),
        name: page().name().clone(),
        version: page().version().clone(),
    };
    f.args(TOLD, "", &of);
    crate::told(f);
    let gone = ForgetArgs {
        person: "ana".into(),
        number: 41,
    };
    f.args(FORGET, "", &gone);

    let args = SetChannelArgs {
        kind: kind("mod.bg3"),
        name: name("Camera"),
        channel: channel("stable"),
        version: version("1.1"),
        expect: Some(3),
    };
    f.args(methods::SET_CHANNEL, "", &args);
    let first = SetChannelArgs {
        expect: Some(0),
        ..args.clone()
    };
    f.args(methods::SET_CHANNEL, "first", &first);
    let whatever = SetChannelArgs {
        expect: None,
        ..args
    };
    f.args(methods::SET_CHANNEL, "whatever", &whatever);
    let (kind, name, version) = longest_names();
    let most = SetChannelArgs {
        kind,
        name,
        channel: channel(&"c".repeat(MAX_LABEL)),
        version,
        expect: Some(LARGE),
    };
    f.args(methods::SET_CHANNEL, "longest", &most);
    let moved = SetChannelReply {
        previous: Some("1.0".into()),
        seq: 4,
    };
    f.reply(methods::SET_CHANNEL, "", &moved);
    let first = SetChannelReply {
        previous: None,
        seq: 1,
    };
    f.reply(methods::SET_CHANNEL, "first", &first);

    let deliver = |layout| DeliverArgs {
        manifests: vec![evening().digest().clone()],
        layout,
    };
    for (case, args) in [
        ("", deliver(None)),
        ("tree", deliver(Some(Layout::Tree))),
        ("flat", deliver(Some(Layout::Flat))),
    ] {
        args.check().unwrap();
        f.args(methods::DELIVER, case, &args);
    }
    let delivered = |layout: Layout, copied, bytes| {
        let m = camera();
        let one = Delivered {
            kind: m.kind().to_string(),
            name: m.name().to_string(),
            version: m.version().to_string(),
            manifest: m.digest().clone().into(),
            dir: layout.dir(m.kind(), m.name(), m.version()),
            files: 2,
            copied,
            bytes,
        };
        let (kind, name, version) = (
            self::kind("mod.bg3"),
            self::name("月光"),
            self::version("第三版"),
        );
        let other = Delivered {
            kind: kind.to_string(),
            name: name.to_string(),
            version: version.to_string(),
            manifest: ReportedDigest::from(digest("月光")),
            dir: layout.dir(&kind, &name, &version),
            files: 1,
            copied: copied.min(1),
            bytes: if copied > 0 { LARGE } else { 0 },
        };
        DeliverReply {
            items: vec![one, other],
        }
    };
    let written = BLOB.len() as u64 + 2;
    f.reply(methods::DELIVER, "", &delivered(Layout::Tree, 2, written));
    // Again: all of it was there.
    f.reply(methods::DELIVER, "again", &delivered(Layout::Flat, 0, 0));
}

fn blobs(f: &mut Folder) {
    let blob = Digest::sha256(BLOB);
    let has = |digests| {
        let args = HasArgs { digests };
        args.check().unwrap();
        args
    };
    f.args(
        methods::HAS,
        "",
        &has(vec![blob.clone(), digest("nowhere")]),
    );
    f.reply(methods::HAS, "", &vec![true, false]);
    f.args(methods::HAS, "empty", &has(vec![]));
    f.reply(methods::HAS, "empty", &Vec::<bool>::new());

    f.args(methods::SPACE, "", &Empty {});
    let disk = Disk {
        total: 11 << 40,
        free: 700 << 30,
    };
    let space = |disk| Space {
        blobs: 3 << 40,
        disk,
    };
    f.reply(methods::SPACE, "", &space(Some(disk)));
    f.reply(methods::SPACE, "unsaid", &space(None));

    let get = |digest, offset| GetArgs { digest, offset };
    f.args(methods::GET, "", &get(blob.clone(), None));
    // The rest of the large file of `manifest.reply.full`.
    let rest = get(digest("a large file"), Some(LARGE - 1));
    f.args(methods::GET, "offset", &rest);
    f.stream(methods::GET, BLOB);

    let put = |digest, size| PutArgs { digest, size };
    f.args(methods::PUT, "", &put(blob.clone(), BLOB.len() as u64));
    let largest = put(digest("a larger file"), DEFAULT_MAX_BLOB);
    f.args(methods::PUT, "largest", &largest);
    f.stream(methods::PUT, BLOB);
    f.result(methods::PUT, "", &PutResult::Stored { stored: true });
    f.result(
        methods::PUT,
        "present",
        &PutResult::Stored { stored: false },
    );
    let refused = Fault::new(
        Code::DigestMismatch,
        format!("the bytes hash to {}, not {blob}", digest("other")),
    );
    f.result(methods::PUT, "error", &PutResult::from(refused));
}

/// The samples tell of the same things, so one can be held against another:
/// a reader that works out a manifest's digest finds it in the reply.
#[test]
fn a_digest_is_of_what_another_sample_holds() {
    let folder = Folder::of(&APP);
    let of = |name: &str| folder.files()[name].as_slice();
    let args: PublishArgs = folder::read("args", of("publish.args.cbor"));
    let reply: PublishReply = folder::read("reply", of("publish.reply.cbor"));
    let canonical = cbor::encode(&args.manifest).unwrap();
    assert_eq!(reply.digest.known().unwrap(), Digest::sha256(&canonical));
    let found: ManifestReply = folder::read("manifest", of("manifest.reply.cbor"));
    assert_eq!(found.digest, reply.digest);
    for method in ["get", "put"] {
        let sent = Digest::sha256(of(&format!("{method}.stream.bin")));
        let args = cbor::decode(of(&format!("{method}.args.cbor"))).unwrap();
        let args: BTreeMap<String, Value> = args.deserialized().unwrap();
        assert_eq!(args["digest"], Value::serialized(&sent).unwrap());
    }
}
