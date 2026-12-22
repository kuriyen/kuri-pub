//! Replies as this crate's types encode them, kept as files for the front
//! end's decoder tests (`app/test/golden/`, read by `app/test/depot_test.dart`).
//! The front end speaks the contract in Dart, a second implementation; these
//! files are what keeps the two in step.
//!
//! Each file must match what the types encode now. After a deliberate change
//! to a reply, rewrite them with `KURI_PUB_BLESS=1 cargo test -p kuri-pub
//! --test front_golden` and run the front end's tests.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ciborium::Value;
use kuri_pub::chat::{Event, Message, UndoArgs};
use kuri_pub::methods::{
    ChannelPointer, DeliverReply, Delivered, KindCount, ListItem, ListPage, ManifestReply,
    SetChannelReply, VersionItem, VersionsPage,
};
use kuri_pub::{Channel, Dep, Digest, Kind, ManifestBuilder, Name, Version, cbor};
use serde::Serialize;

fn golden(name: &str, reply: &impl Serialize) {
    let value = Value::serialized(reply).expect("serializes");
    let bytes = cbor::encode(&value).expect("in the contract's CBOR subset");
    golden_bytes(name, &bytes);
}

/// `bytes` as they are, for what is not one reply: a stream's items.
fn golden_bytes(name: &str, bytes: &[u8]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../app/test/golden")
        .join(format!("{name}.cbor"));
    if std::env::var_os("KURI_PUB_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
    }
    let kept = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; bless it (see the top of this file)",
            path.display()
        )
    });
    assert_eq!(kept, bytes, "{name}: the front end's sample is stale");
}

fn digest(text: &str) -> Digest {
    Digest::sha256(text.as_bytes())
}

#[test]
fn kinds() {
    golden(
        "kinds",
        &vec![
            KindCount {
                kind: "app".into(),
                names: 1,
            },
            KindCount {
                kind: "mod.bg3".into(),
                names: 3,
            },
        ],
    );
}

#[test]
fn list() {
    let channels = BTreeMap::from([(
        "stable".to_string(),
        ChannelPointer {
            version: "1.1".into(),
            seq: 3,
        },
    )]);
    golden(
        "list",
        &ListPage {
            items: vec![
                ListItem {
                    name: "Camera".into(),
                    versions: 2,
                    channels,
                },
                ListItem {
                    name: "筆記".into(),
                    versions: 1,
                    channels: BTreeMap::new(),
                },
            ],
            next: Some("筆記".into()),
        },
    );
}

#[test]
fn versions() {
    golden(
        "versions",
        &VersionsPage {
            items: vec![
                VersionItem {
                    version: "1.0".into(),
                    manifest: digest("camera 1.0").into(),
                    published: 1_764_547_200_000,
                    held_for: None,
                },
                VersionItem {
                    version: "1.1".into(),
                    manifest: digest("camera 1.1").into(),
                    published: 1_764_633_600_123,
                    held_for: None,
                },
            ],
            next: None,
        },
    );
}

#[test]
fn manifest_with_files() {
    let m = ManifestBuilder::new(
        &Kind::new("mod.bg3").unwrap(),
        &Name::new("Camera").unwrap(),
        &Version::new("1.1").unwrap(),
    )
    .file("Camera.pak", &digest("camera two"), 10)
    .file("info.json", &digest("{}"), 2)
    .meta([("game", "bg3")])
    .build()
    .unwrap();
    golden(
        "manifest_files",
        &ManifestReply {
            version: "1.1".into(),
            digest: m.digest().clone().into(),
            manifest: m.value().clone(),
            seq: None,
        },
    );
}

#[test]
fn manifest_of_a_list() {
    let dep = |name: &str, req: &str| Dep {
        kind: Kind::new("mod.bg3").unwrap(),
        name: Name::new(name).unwrap(),
        req: req.into(),
    };
    let m = ManifestBuilder::new(
        &Kind::new("mod.bg3").unwrap(),
        &Name::new("Evening").unwrap(),
        &Version::new("1").unwrap(),
    )
    .deps(&[dep("Camera", "1.1"), dep("Tweaks", "3")])
    .build()
    .unwrap();
    golden(
        "manifest_list",
        &ManifestReply {
            version: "1".into(),
            digest: m.digest().clone().into(),
            manifest: m.value().clone(),
            seq: Some(2),
        },
    );
}

/// Where `stable` of an app stands after a change went live: what Undo
/// reads before it moves the channel back.
#[test]
fn manifest_on_channel() {
    let m = ManifestBuilder::new(
        &Kind::new("app").unwrap(),
        &Name::new("page").unwrap(),
        &Version::new("1.0+p1").unwrap(),
    )
    .file("index.html", &digest("<p>blue</p>"), 11)
    .build()
    .unwrap();
    golden(
        "manifest_on_channel",
        &ManifestReply {
            version: "1.0+p1".into(),
            digest: m.digest().clone().into(),
            manifest: m.value().clone(),
            seq: Some(3),
        },
    );
}

#[test]
fn deliver() {
    golden(
        "deliver",
        &DeliverReply {
            items: vec![
                Delivered {
                    kind: "mod.bg3".into(),
                    name: "Camera".into(),
                    version: "1.1".into(),
                    manifest: digest("camera 1.1").into(),
                    dir: "mod.bg3".into(),
                    files: 2,
                    copied: 2,
                    bytes: 12,
                },
                Delivered {
                    kind: "mod.skyrimse".into(),
                    name: "Big Eight".into(),
                    version: "1".into(),
                    manifest: digest("big eight").into(),
                    dir: "mod.skyrimse/Big Eight/1".into(),
                    files: 1,
                    copied: 0,
                    // Past 32 bits: a real delivery's size.
                    bytes: 8_589_934_592,
                },
            ],
        },
    );
}

#[test]
fn set_channel() {
    golden(
        "set_channel",
        &SetChannelReply {
            previous: Some("1.0".into()),
            seq: 3,
        },
    );
}

/// What a page sends the builder to take back a change (`undo`): not a
/// reply, but kept the same way, since the page encodes it by hand.
#[test]
fn undo_args() {
    golden(
        "undo_args",
        &UndoArgs {
            kind: Kind::new("app").unwrap(),
            name: Name::new("page").unwrap(),
            channel: Channel::new("stable").unwrap(),
            from: Version::new("1.0+p1").unwrap(),
            to: Version::new("1.0").unwrap(),
            expect: 3,
        },
    );
}

/// What the person says, as the builder reads it.
#[test]
fn chat_message() {
    let item = Message {
        say: "make the button blue".into(),
    }
    .encode()
    .unwrap();
    golden_bytes("chat_message", &item);
}

/// A conversation's events as the builder writes them, back to back, with
/// an item a newer builder might send, which a reader skips.
#[test]
fn chat_events() {
    let mut seq = Vec::new();
    for event in [
        Event::Step("writing".into()),
        Event::Say("I made it blue.".into()),
        Event::Step("building".into()),
    ] {
        seq.extend(event.encode().unwrap());
    }
    seq.extend(
        cbor::encode(&Value::Map(vec![(
            Value::Text("later".into()),
            Value::Integer(1.into()),
        )]))
        .unwrap(),
    );
    for event in [
        Event::candidate(
            &Version::new("1.0+p1").unwrap(),
            &digest("manifest"),
            &digest("patch"),
            "preview",
        ),
        Event::Failed("the build or its test failed:\nerror".into()),
    ] {
        seq.extend(event.encode().unwrap());
    }
    golden_bytes("chat_events", &seq);
}

/// A conversation on the channel an app follows, as the builder writes it
/// when a change goes live: the candidate is at that channel.
#[test]
fn chat_live() {
    let mut seq = Vec::new();
    for event in [
        Event::Step("writing".into()),
        Event::Say("I made it blue.".into()),
        Event::Step("building".into()),
        Event::Step("publishing".into()),
        Event::candidate(
            &Version::new("1.0+p1").unwrap(),
            &digest("manifest"),
            &digest("patch"),
            "stable",
        )
        .moved(Some("1.0".into()), 3),
    ] {
        seq.extend(event.encode().unwrap());
    }
    golden_bytes("chat_live", &seq);
}
