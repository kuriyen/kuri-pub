//! The depot through Kuri Link, as a client sees it.
//!
//! Every test runs three ways: against the depot in this process
//! (`Client::in_process`); against a depot on a real Kuri Link node over the
//! loopback interface, with relays off; and through a facade, on a node of
//! its own, that passes every request to such a depot. The same service must
//! answer the same way each way.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use kuri_link::{Allowlist, CallError, Client, FaultCode, Node, NodeKey, Relays, Value};
use kuri_pub::forget::FORGET;
use kuri_pub::methods::{
    self, DeliverArgs, DeliverReply, GetArgs, HasArgs, KindCount, Layout, ListArgs, ListPage,
    ManifestArgs, ManifestReply, PublishArgs, PublishReply, PutArgs, PutResult, SetChannelArgs,
    SetChannelReply, Space, VersionsArgs, VersionsPage,
};
use kuri_pub::patch::MAX_PATCH_RECORD;
use kuri_pub::told::TOLD;
use kuri_pub::{
    Channel, Code, Dep, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, PatchRecord,
    Version,
};
use kuri_pub_depot::{Asker, Depot, DepotService, Settings};
use kuri_pub_facade::Facade;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Harness {
    client: Client,
    dir: tempfile::TempDir,
    _nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    InProcess,
    Peer,
    Facade,
}

async fn harness(mode: Mode, settings: Settings) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let depot = Arc::new(Depot::open(dir.path(), settings).unwrap());
    match mode {
        Mode::InProcess => Harness {
            client: Client::in_process(DepotService(depot)),
            dir,
            _nodes: Vec::new(),
        },
        Mode::Peer => {
            let key = NodeKey::generate();
            let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            let server = Node::builder()
                .relays(Relays::None)
                .bind_addr(loopback)
                .authorizer(Allowlist::new([key.public()]))
                .serve(kuri_pub::APP, DepotService(depot))
                .bind()
                .await
                .unwrap();
            let client_node = Node::builder()
                .secret_key(key)
                .relays(Relays::None)
                .bind_addr(loopback)
                .bind()
                .await
                .unwrap();
            let client = client_node
                .connect(server.bound_addr(), kuri_pub::APP)
                .await
                .unwrap();
            Harness {
                client,
                dir,
                _nodes: vec![server, client_node],
            }
        }
        Mode::Facade => {
            let facade_key = NodeKey::generate();
            let client_key = NodeKey::generate();
            let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            // The depot admits the facade alone, and the facade the client.
            let depot_node = Node::builder()
                .relays(Relays::None)
                .bind_addr(loopback)
                .authorizer(Allowlist::new([facade_key.public()]))
                .serve(kuri_pub::APP, DepotService(depot))
                .bind()
                .await
                .unwrap();
            let facade = Facade::new();
            let facade_node = Node::builder()
                .secret_key(facade_key)
                .relays(Relays::None)
                .bind_addr(loopback)
                .authorizer(Allowlist::new([client_key.public()]))
                .serve(kuri_pub::APP, facade.clone())
                .bind()
                .await
                .unwrap();
            facade.reach(
                facade_node
                    .connect(depot_node.bound_addr(), kuri_pub::APP)
                    .await
                    .unwrap(),
            );
            let client_node = Node::builder()
                .secret_key(client_key)
                .relays(Relays::None)
                .bind_addr(loopback)
                .bind()
                .await
                .unwrap();
            let client = client_node
                .connect(facade_node.bound_addr(), kuri_pub::APP)
                .await
                .unwrap();
            Harness {
                client,
                dir,
                _nodes: vec![depot_node, facade_node, client_node],
            }
        }
    }
}

fn fault(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message),
        other => panic!("expected a depot's fault, got {other}"),
    }
}

impl Harness {
    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        args: impl Serialize,
    ) -> Result<T, Fault> {
        self.raw(method, Value::serialized(&args).unwrap()).await
    }

    async fn raw<T: DeserializeOwned>(&self, method: &str, args: Value) -> Result<T, Fault> {
        let v = self.client.call(method, args).await.map_err(fault)?;
        Ok(v.deserialized().unwrap())
    }

    /// Uploads `bytes` as announced by `digest` and `size`.
    async fn put_as(&self, digest: &Digest, size: u64, bytes: &[u8]) -> Result<bool, Fault> {
        let args = PutArgs {
            digest: digest.clone(),
            size,
        };
        let mut io = self
            .client
            .open(methods::PUT, Value::serialized(&args).unwrap())
            .await
            .map_err(fault)?;
        // A depot that already holds the blob answers before reading it all;
        // a failed write is then not the outcome, the answer is.
        let _ = io.send.write_all(bytes).await;
        let _ = io.send.shutdown().await;
        let mut answer = Vec::new();
        io.recv.read_to_end(&mut answer).await.unwrap();
        let result: PutResult = ciborium::from_reader(answer.as_slice()).unwrap();
        result.into_result()
    }

    async fn put(&self, bytes: &[u8]) -> Digest {
        let d = Digest::sha256(bytes);
        self.put_as(&d, bytes.len() as u64, bytes).await.unwrap();
        d
    }

    async fn get(&self, digest: &Digest, offset: Option<u64>) -> Result<Vec<u8>, Fault> {
        self.get_raw(
            Value::serialized(&GetArgs {
                digest: digest.clone(),
                offset,
            })
            .unwrap(),
        )
        .await
    }

    async fn get_raw(&self, args: Value) -> Result<Vec<u8>, Fault> {
        let mut io = self.client.open(methods::GET, args).await.map_err(fault)?;
        io.send.shutdown().await.unwrap();
        let mut out = Vec::new();
        io.recv.read_to_end(&mut out).await.unwrap();
        Ok(out)
    }

    async fn manifest_digest(&self, version: &str) -> Digest {
        let got: ManifestReply = self
            .call(
                methods::MANIFEST,
                ManifestArgs {
                    kind: kind(),
                    name: name(),
                    version: Some(Version::new(version).unwrap()),
                    channel: None,
                },
            )
            .await
            .unwrap();
        got.digest.known().unwrap()
    }

    async fn publish(&self, m: &Manifest) -> Result<PublishReply, Fault> {
        self.call(
            methods::PUBLISH,
            PublishArgs {
                manifest: m.value().clone(),
            },
        )
        .await
    }

    async fn set_channel(
        &self,
        version: &str,
        expect: Option<u64>,
    ) -> Result<SetChannelReply, Fault> {
        self.call(
            methods::SET_CHANNEL,
            SetChannelArgs {
                kind: kind(),
                name: name(),
                channel: Channel::new("stable").unwrap(),
                version: Version::new(version).unwrap(),
                expect,
            },
        )
        .await
    }

    fn tmp_is_empty(&self) -> bool {
        std::fs::read_dir(self.dir.path().join("tmp"))
            .unwrap()
            .next()
            .is_none()
    }
}

fn kind() -> Kind {
    Kind::new("mod.bg3").unwrap()
}

fn name() -> Name {
    Name::new("Better Camera").unwrap()
}

fn manifest(version: &str, files: &[(&str, &[u8])]) -> Manifest {
    let mut b = ManifestBuilder::new(&kind(), &name(), &Version::new(version).unwrap());
    for (path, bytes) in files {
        b = b.file(path, &Digest::sha256(bytes), bytes.len() as u64);
    }
    b.build().unwrap()
}

/// Publishes `version` with one file whose content is the version itself.
async fn publish_simple(h: &Harness, version: &str) {
    h.put(version.as_bytes()).await;
    let m = manifest(version, &[("mod.pak", version.as_bytes())]);
    assert!(h.publish(&m).await.unwrap().created);
}

macro_rules! every_way {
    ($($name:ident),* $(,)?) => {
        mod in_process {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $name() { super::$name(super::Mode::InProcess).await })*
        }
        mod peer {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $name() { super::$name(super::Mode::Peer).await })*
        }
        mod facade {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $name() { super::$name(super::Mode::Facade).await })*
        }
    };
}

every_way!(
    publish_manifest_get_round_trip,
    republishing_the_same_manifest_succeeds_and_other_content_conflicts,
    publish_needs_every_blob_at_its_size,
    get_resumes_from_an_offset,
    get_refusals,
    a_bad_upload_leaves_no_blob,
    a_stored_blob_is_answered_at_once,
    put_refuses_a_blob_over_the_cap,
    channels_move_with_a_position,
    concurrent_moves_of_one_channel_let_one_through,
    pages_follow_their_cursors,
    cursors_are_capped,
    bad_names_are_refused,
    a_field_the_depot_does_not_know_is_refused,
    has_answers_in_order_and_is_capped,
    space_says_what_is_held_and_what_is_free,
    manifest_refusals,
    a_fault_keeps_the_first_code_in_its_text,
    missing_blobs_names_a_few_and_counts_the_rest,
    deliver_places_a_version_and_again_is_harmless,
    deliver_expands_a_list_in_order,
    deliver_refuses_two_files_on_one_place,
    deliver_never_replaces_what_the_share_holds,
    deliver_sees_a_name_held_in_another_case,
    deliver_refusals,
    deliver_checks_the_store_before_writing,
    deliver_takes_only_published_manifests,
    deliver_does_not_read_a_blob_too_large_for_a_manifest,
    a_build_and_its_patch_publish_with_everything_they_name,
    a_patch_needs_a_published_base_and_a_record_that_agrees,
);

/// A version built from a source tree, as a builder publishes it.
async fn publish_build(h: &Harness, version: &str) -> (Manifest, Digest) {
    let source = h.put(format!("source of {version}").as_bytes()).await;
    h.put(version.as_bytes()).await;
    let m = ManifestBuilder::new(&kind(), &name(), &Version::new(version).unwrap())
        .file(
            "index.html",
            &Digest::sha256(version.as_bytes()),
            version.len() as u64,
        )
        .origin(&Origin::Build {
            source: source.clone(),
        })
        .build()
        .unwrap();
    (m, source)
}

fn record(base: &Digest, diff: &Digest, log: Option<&Digest>) -> PatchRecord {
    PatchRecord {
        intent: vec!["make the button larger".into()],
        base: base.clone(),
        diff: diff.clone(),
        passed: true,
        log: log.cloned(),
        agent: None,
        created: None,
    }
}

fn patched(version: &str, base: &Digest, patch: &Digest, source: &Digest) -> Manifest {
    ManifestBuilder::new(&kind(), &name(), &Version::new(version).unwrap())
        .file(
            "index.html",
            &Digest::sha256(version.as_bytes()),
            version.len() as u64,
        )
        .origin(&Origin::Patch {
            base: base.clone(),
            patch: patch.clone(),
            source: source.clone(),
        })
        .build()
        .unwrap()
}

async fn a_build_and_its_patch_publish_with_everything_they_name(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    // A build needs its source stored.
    let (m, source) = publish_build(&h, "1.0").await;
    assert!(h.publish(&m).await.unwrap().created);
    let base = m.digest().clone();
    let got: ManifestReply = h
        .call(
            methods::MANIFEST,
            ManifestArgs {
                kind: kind(),
                name: name(),
                version: Some(Version::new("1.0").unwrap()),
                channel: None,
            },
        )
        .await
        .unwrap();
    let read_back = Manifest::from_value(got.manifest).unwrap();
    assert_eq!(read_back.origin(), Some(&Origin::Build { source }));

    // A patch: its record, the record's diff and log, and the new source.
    h.put(b"1.0+p1").await;
    let new_source = h.put(b"source of 1.0+p1").await;
    let diff = Digest::sha256(b"--- a/x\n+++ b/x\n");
    let log = Digest::sha256(b"10 tests passed");
    let rec = record(&base, &diff, Some(&log));
    let rec_bytes = rec.encode().unwrap();
    let patch = h.put(&rec_bytes).await;
    let p = patched("1.0+p1", &base, &patch, &new_source);
    let e = h.publish(&p).await.unwrap_err();
    assert_eq!(e.code, Code::MissingBlobs, "the diff and the log: {e}");
    assert!(e.detail.contains("patch record"), "{e}");
    h.put(b"--- a/x\n+++ b/x\n").await;
    h.put(b"10 tests passed").await;
    assert!(h.publish(&p).await.unwrap().created);

    // A patch on that patch: its base was itself patched, so it can be.
    h.put(b"1.0+p2").await;
    let source2 = h.put(b"source of 1.0+p2").await;
    let rec2 = h
        .put(&record(p.digest(), &diff, None).encode().unwrap())
        .await;
    let p2 = patched("1.0+p2", p.digest(), &rec2, &source2);
    assert!(h.publish(&p2).await.unwrap().created);
}

async fn a_patch_needs_a_published_base_and_a_record_that_agrees(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    // A build whose source is not stored.
    let unstored = ManifestBuilder::new(&kind(), &name(), &Version::new("0").unwrap())
        .origin(&Origin::Build {
            source: Digest::sha256(b"nowhere"),
        })
        .build()
        .unwrap();
    assert_eq!(
        h.publish(&unstored).await.unwrap_err().code,
        Code::MissingBlobs
    );

    let (m, _) = publish_build(&h, "1.0").await;
    h.publish(&m).await.unwrap();
    let base = m.digest().clone();
    h.put(b"1.0+p1").await;
    let source = h.put(b"new source").await;
    let diff = h.put(b"a diff").await;

    // The base must be a published version of the same kind and name.
    let rec = h.put(&record(&diff, &diff, None).encode().unwrap()).await;
    let e = h
        .publish(&patched("1.0+p1", &diff, &rec, &source))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");

    // Nor one of another name, even one built from a source.
    let other_name = Name::new("Other Mod").unwrap();
    let other_src = h.put(b"other source").await;
    let other = ManifestBuilder::new(&kind(), &other_name, &Version::new("1.0").unwrap())
        .origin(&Origin::Build { source: other_src })
        .build()
        .unwrap();
    h.publish(&other).await.unwrap();
    let rec = h
        .put(&record(other.digest(), &diff, None).encode().unwrap())
        .await;
    let e = h
        .publish(&patched("1.0+p1", other.digest(), &rec, &source))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    assert!(e.detail.contains("not a published version"), "{e}");

    // An uploaded version has no source to patch.
    publish_simple(&h, "0.9").await;
    let upload = h.manifest_digest("0.9").await;
    let rec = h.put(&record(&upload, &diff, None).encode().unwrap()).await;
    let e = h
        .publish(&patched("0.9+p1", &upload, &rec, &source))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    assert!(e.detail.contains("cannot be patched"), "{e}");

    // Nor one that says outright it was uploaded.
    let said = ManifestBuilder::new(&kind(), &name(), &Version::new("0.8").unwrap())
        .origin(&Origin::Upload)
        .build()
        .unwrap();
    h.publish(&said).await.unwrap();
    let rec = h
        .put(&record(said.digest(), &diff, None).encode().unwrap())
        .await;
    let e = h
        .publish(&patched("0.8+p1", said.digest(), &rec, &source))
        .await
        .unwrap_err();
    assert!(e.detail.contains("cannot be patched"), "{e}");

    // A record too large to be one is refused by its size, not read.
    let huge = h.put(&vec![0xa0; MAX_PATCH_RECORD + 1]).await;
    let e = h
        .publish(&patched("1.0+p1", &base, &huge, &source))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    // The depot's own words, not the record reader's: the blob was not read.
    assert!(e.detail.contains("origin.patch"), "{e}");

    // The record's base must be the origin's.
    let other = h.put(b"other base").await;
    let rec = h.put(&record(&other, &diff, None).encode().unwrap()).await;
    let e = h
        .publish(&patched("1.0+p1", &base, &rec, &source))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");

    // The record must read as one. That is said before what is missing, so
    // that no one uploads a file for a version that is refused all the same.
    let junk = h.put(b"not a record").await;
    for source in [&source, &Digest::sha256(b"nowhere")] {
        let e = h
            .publish(&patched("1.0+p1", &base, &junk, source))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::BadManifest, "{e}");
    }

    // A type not defined is refused.
    let v = map(&[(
        "manifest",
        map(&[
            ("format", Value::Integer(1.into())),
            ("kind", Value::Text("mod.bg3".into())),
            ("name", Value::Text("Better Camera".into())),
            ("version", Value::Text("2".into())),
            ("files", Value::Array(vec![])),
            ("origin", map(&[("type", Value::Text("upstream".into()))])),
        ]),
    )]);
    let f = h.raw::<Value>(methods::PUBLISH, v).await.unwrap_err();
    assert_eq!(f.code, Code::BadManifest);

    // With everything right, it publishes.
    let rec = h.put(&record(&base, &diff, None).encode().unwrap()).await;
    assert!(
        h.publish(&patched("1.0+p1", &base, &rec, &source))
            .await
            .unwrap()
            .created
    );
}

async fn publish_manifest_get_round_trip(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let pak = vec![7u8; 300_000];
    let readme = b"read me".to_vec();
    let d_pak = h.put(&pak).await;
    let d_readme = h.put(&readme).await;
    let m = manifest("1.0", &[("mod.pak", &pak), ("docs/README.txt", &readme)]);
    let reply = h.publish(&m).await.unwrap();
    assert!(reply.created);
    assert_eq!(reply.digest.known().unwrap(), *m.digest());

    let got: ManifestReply = h
        .call(
            methods::MANIFEST,
            ManifestArgs {
                kind: kind(),
                name: name(),
                version: Some(Version::new("1.0").unwrap()),
                channel: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(got.version, "1.0");
    assert_eq!(got.digest.known().unwrap(), *m.digest());
    assert_eq!(got.seq, None);
    let back = Manifest::from_value(got.manifest).unwrap();
    assert_eq!(back.digest(), m.digest());
    assert_eq!(h.get(&d_pak, None).await.unwrap(), pak);
    assert_eq!(h.get(&d_readme, None).await.unwrap(), readme);
    // The manifest is a blob like any other.
    assert_eq!(h.get(m.digest(), None).await.unwrap(), m.bytes());

    let kinds: Vec<KindCount> = h.call(methods::KINDS, methods::Empty {}).await.unwrap();
    let again: Vec<KindCount> = h.raw(methods::KINDS, Value::Null).await.unwrap();
    assert_eq!(again, kinds, "null asks for as much as an empty map");
    assert_eq!(
        kinds,
        [KindCount {
            kind: "mod.bg3".into(),
            names: 1
        }]
    );
    let versions: VersionsPage = h
        .call(
            methods::VERSIONS,
            VersionsArgs {
                kind: kind(),
                name: name(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(versions.items.len(), 1);
    assert_eq!(versions.items[0].manifest.known().unwrap(), *m.digest());
    assert!(versions.items[0].published > 0);
}

async fn republishing_the_same_manifest_succeeds_and_other_content_conflicts(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    h.put(b"a").await;
    h.put(b"b").await;
    let first = manifest("1", &[("x", b"a")]);
    assert!(h.publish(&first).await.unwrap().created);
    let again = h.publish(&first).await.unwrap();
    assert!(!again.created);
    assert_eq!(again.digest.known().unwrap(), *first.digest());

    let other = manifest("1", &[("x", b"b")]);
    let f = h.publish(&other).await.unwrap_err();
    assert_eq!(f.code, Code::Conflict);
    assert_eq!(f.detail, format!("stored {}", first.digest()));
    // A new `created` is new content: a retry must resend the same manifest.
    let late = ManifestBuilder::new(&kind(), &name(), &Version::new("1").unwrap())
        .file("x", &Digest::sha256(b"a"), 1)
        .created(5)
        .build()
        .unwrap();
    assert_eq!(h.publish(&late).await.unwrap_err().code, Code::Conflict);
}

async fn publish_needs_every_blob_at_its_size(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let m = manifest("1", &[("x", b"absent")]);
    assert_eq!(h.publish(&m).await.unwrap_err().code, Code::MissingBlobs);
    // Stored, but not the size the manifest claims.
    h.put(b"abc").await;
    let wrong = ManifestBuilder::new(&kind(), &name(), &Version::new("1").unwrap())
        .file("x", &Digest::sha256(b"abc"), 4)
        .build()
        .unwrap();
    assert_eq!(
        h.publish(&wrong).await.unwrap_err().code,
        Code::MissingBlobs
    );
    let bad = map(&[("manifest", map(&[("format", Value::Integer(1.into()))]))]);
    let f = h.raw::<Value>(methods::PUBLISH, bad).await.unwrap_err();
    assert_eq!(f.code, Code::BadManifest);
    let f = h
        .raw::<Value>(methods::PUBLISH, map(&[]))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadManifest);
}

async fn get_resumes_from_an_offset(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let d = h.put(&bytes).await;
    let mut got = h.get(&d, None).await.unwrap();
    got.truncate(70_001);
    got.extend(h.get(&d, Some(70_001)).await.unwrap());
    assert_eq!(got, bytes);
    assert_eq!(Digest::sha256(&got), d);
    assert!(
        h.get(&d, Some(bytes.len() as u64))
            .await
            .unwrap()
            .is_empty()
    );
}

async fn get_refusals(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let d = h.put(b"four").await;
    assert_eq!(h.get(&d, Some(5)).await.unwrap_err().code, Code::BadRange);
    let absent = Digest::sha256(b"absent");
    assert_eq!(h.get(&absent, None).await.unwrap_err().code, Code::NotFound);
    let merkle = map(&[("digest", digest_wire("merkle", &"0".repeat(64)))]);
    assert_eq!(
        h.get_raw(merkle).await.unwrap_err().code,
        Code::UnsupportedAlg
    );
    let short = map(&[("digest", digest_wire("sha256", "00"))]);
    assert_eq!(h.get_raw(short).await.unwrap_err().code, Code::BadName);
}

async fn a_bad_upload_leaves_no_blob(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let claimed = Digest::sha256(b"what was promised");
    let f = h.put_as(&claimed, 4, b"else").await.unwrap_err();
    assert_eq!(f.code, Code::DigestMismatch);
    let d = Digest::sha256(b"exact");
    let f = h.put_as(&d, 5, b"exa").await.unwrap_err();
    assert_eq!(f.code, Code::SizeMismatch);
    let f = h.put_as(&d, 5, b"exact and more").await.unwrap_err();
    assert_eq!(f.code, Code::SizeMismatch);
    // Refused as soon as it passes the size announced, not after reading
    // whatever the client sends.
    assert!(f.detail.starts_with("more than"), "{}", f.detail);
    let has: Vec<bool> = h
        .call(
            methods::HAS,
            HasArgs {
                digests: vec![claimed, d.clone()],
            },
        )
        .await
        .unwrap();
    assert_eq!(has, [false, false]);
    assert!(
        !h.dir
            .path()
            .join("blobs/sha256")
            .join(&d.hex()[..2])
            .join(d.hex())
            .exists()
    );
    // The temporary files went with them.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(h.tmp_is_empty());
    // And the right bytes still go in afterwards.
    assert!(h.put_as(&d, 5, b"exact").await.unwrap());
}

async fn a_stored_blob_is_answered_at_once(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let big = vec![1u8; 2 << 20];
    let d = Digest::sha256(&big);
    assert!(h.put_as(&d, big.len() as u64, &big).await.unwrap());
    // The second upload is answered `stored: false`, whatever the client
    // still sends; the depot does not read it.
    assert!(!h.put_as(&d, big.len() as u64, &big).await.unwrap());
    assert!(h.tmp_is_empty());
}

async fn put_refuses_a_blob_over_the_cap(mode: Mode) {
    let h = harness(
        mode,
        Settings {
            max_blob: 10,
            ..Settings::default()
        },
    )
    .await;
    assert!(
        h.put_as(&Digest::sha256(&[0; 10]), 10, &[0; 10])
            .await
            .unwrap()
    );
    let args = PutArgs {
        digest: Digest::sha256(&[0; 11]),
        size: 11,
    };
    let e = h
        .client
        .open(methods::PUT, Value::serialized(&args).unwrap())
        .await
        .unwrap_err();
    assert_eq!(fault(e).code, Code::TooLarge);
    let merkle = map(&[
        ("digest", digest_wire("merkle", &"0".repeat(64))),
        ("size", Value::Integer(1.into())),
    ]);
    let e = h.client.open(methods::PUT, merkle).await.unwrap_err();
    assert_eq!(fault(e).code, Code::UnsupportedAlg);
}

async fn channels_move_with_a_position(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    publish_simple(&h, "1").await;
    publish_simple(&h, "2").await;
    let r = h.set_channel("1", Some(0)).await.unwrap();
    assert_eq!((r.previous, r.seq), (None, 1));
    let r = h.set_channel("2", None).await.unwrap();
    assert_eq!((r.previous.as_deref(), r.seq), (Some("1"), 2));
    // Rolling back is a move like any other, and the position still grows.
    let r = h.set_channel("1", Some(2)).await.unwrap();
    assert_eq!((r.previous.as_deref(), r.seq), (Some("2"), 3));
    let f = h.set_channel("2", Some(2)).await.unwrap_err();
    assert_eq!(f.code, Code::ChannelMoved);
    let f = h.set_channel("2", Some(0)).await.unwrap_err();
    assert_eq!(f.code, Code::ChannelMoved);
    assert_eq!(
        h.set_channel("9", None).await.unwrap_err().code,
        Code::NotFound
    );

    let by_channel: ManifestReply = h
        .call(
            methods::MANIFEST,
            ManifestArgs {
                kind: kind(),
                name: name(),
                version: None,
                channel: Some(Channel::new("stable").unwrap()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (by_channel.version.as_str(), by_channel.seq),
        ("1", Some(3))
    );
    let page: ListPage = h
        .call(
            methods::LIST,
            ListArgs {
                kind: kind(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let pointer = &page.items[0].channels["stable"];
    assert_eq!((pointer.version.as_str(), pointer.seq), ("1", 3));
    assert_eq!(page.items[0].versions, 2);
}

async fn concurrent_moves_of_one_channel_let_one_through(mode: Mode) {
    let h = Arc::new(harness(mode, Settings::default()).await);
    for v in ["1", "2", "3", "4", "5", "6"] {
        publish_simple(&h, v).await;
    }
    h.set_channel("1", Some(0)).await.unwrap();
    let moves = ["2", "3", "4", "5", "6"].map(|v| {
        let h = h.clone();
        tokio::spawn(async move { h.set_channel(v, Some(1)).await })
    });
    let mut won = 0;
    for m in moves {
        match m.await.unwrap() {
            Ok(r) => {
                won += 1;
                assert_eq!(r.seq, 2);
            }
            Err(f) => assert_eq!(f.code, Code::ChannelMoved),
        }
    }
    assert_eq!(won, 1);
}

async fn pages_follow_their_cursors(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let names = ["b", "a", "C", "é", "aa"];
    for n in names {
        h.put(n.as_bytes()).await;
        let m = ManifestBuilder::new(&kind(), &Name::new(n).unwrap(), &Version::new("1").unwrap())
            .file("f", &Digest::sha256(n.as_bytes()), n.len() as u64)
            .build()
            .unwrap();
        h.publish(&m).await.unwrap();
    }
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page: ListPage = h
            .call(
                methods::LIST,
                ListArgs {
                    kind: kind(),
                    after: after.clone(),
                    limit: Some(2),
                },
            )
            .await
            .unwrap();
        seen.extend(page.items.iter().map(|i| i.name.clone()));
        match page.next {
            Some(n) => after = Some(n),
            None => break,
        }
    }
    // Bytewise: upper case before lower, "a" before "aa", "é" last.
    assert_eq!(seen, ["C", "a", "aa", "b", "é"]);
    let empty: ListPage = h
        .call(
            methods::LIST,
            ListArgs {
                kind: Kind::new("app").unwrap(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert!(empty.items.is_empty() && empty.next.is_none());

    for v in ["3", "1", "2"] {
        publish_simple(&h, v).await;
    }
    let mut order = Vec::new();
    let mut after = None;
    loop {
        let page: VersionsPage = h
            .call(
                methods::VERSIONS,
                VersionsArgs {
                    kind: kind(),
                    name: name(),
                    after: after.clone(),
                    limit: Some(1),
                },
            )
            .await
            .unwrap();
        order.extend(page.items.iter().map(|i| i.version.clone()));
        match page.next {
            Some(n) => after = Some(n),
            None => break,
        }
    }
    // Publish order, not any order of the versions themselves.
    assert_eq!(order, ["3", "1", "2"]);
    let f = h
        .call::<VersionsPage>(
            methods::VERSIONS,
            VersionsArgs {
                kind: kind(),
                name: name(),
                after: Some("9".into()),
                limit: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::NotFound);
    let f = h
        .call::<VersionsPage>(
            methods::VERSIONS,
            VersionsArgs {
                kind: kind(),
                name: Name::new("nobody").unwrap(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::NotFound);
}

async fn cursors_are_capped(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    publish_simple(&h, "1").await;
    let list = |after: String| ListArgs {
        kind: kind(),
        after: Some(after),
        limit: None,
    };
    h.call::<ListPage>(methods::LIST, list("x".repeat(128)))
        .await
        .unwrap();
    let f = h
        .call::<ListPage>(methods::LIST, list("x".repeat(129)))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName);
    let versions = |after: String| VersionsArgs {
        kind: kind(),
        name: name(),
        after: Some(after),
        limit: None,
    };
    // At the cap the cursor is read (and names no version); over it, refused.
    let f = h
        .call::<VersionsPage>(methods::VERSIONS, versions("x".repeat(64)))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::NotFound);
    let f = h
        .call::<VersionsPage>(methods::VERSIONS, versions("x".repeat(65)))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName);
}

async fn bad_names_are_refused(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let f = h
        .raw::<Value>(methods::LIST, map(&[("kind", Value::Text("App".into()))]))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName);
    let f = h
        .raw::<Value>(
            methods::VERSIONS,
            map(&[
                ("kind", Value::Text("app".into())),
                ("name", Value::Text("CON".into())),
            ]),
        )
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName);
    let e = h.client.call("delete", map(&[])).await.unwrap_err();
    match e {
        CallError::Fault(f) => assert_eq!(f.code, FaultCode::NoSuchMethod),
        other => panic!("{other}"),
    }
}

/// A guard the depot has never heard of is not dropped without a word: the
/// call is refused as malformed, and changes nothing.
async fn a_field_the_depot_does_not_know_is_refused(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    publish_simple(&h, "1").await;
    let text = |s: &str| Value::Text(s.into());
    let to_stable = [
        ("kind", text("mod.bg3")),
        ("name", text("Better Camera")),
        ("channel", text("stable")),
        ("version", text("1")),
    ];
    let mut guarded = to_stable.to_vec();
    guarded.push(("only_if_signed", Value::Bool(true)));
    let f = h
        .raw::<Value>(methods::SET_CHANNEL, map(&guarded))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName, "{f}");
    assert!(f.detail.contains("only_if_signed"), "{f}");
    let moved: SetChannelReply = h.raw(methods::SET_CHANNEL, map(&to_stable)).await.unwrap();
    assert_eq!(moved.previous, None, "what was refused moved nothing");

    // So does every method, as it does with any arguments that are not its
    // own.
    let more = map(&[("only_if_signed", Value::Bool(true))]);
    for method in methods::CALLS.into_iter().chain(methods::OPENS) {
        let refused = if methods::OPENS.contains(&method) {
            h.client.open(method, more.clone()).await.err()
        } else {
            h.client.call(method, more.clone()).await.err()
        };
        let f = fault(refused.unwrap_or_else(|| panic!("{method} took it")));
        let code = match method {
            // The builder's alone, an owner's and setup's, and what anyone
            // else says is not even read.
            methods::OFFER | TOLD | FORGET => Code::ReadOnly,
            methods::PUBLISH => Code::BadManifest,
            _ => Code::BadName,
        };
        assert_eq!(f.code, code, "{method}: {f}");
        assert!(
            f.detail.contains("only_if_signed") || code == Code::ReadOnly,
            "{method}: {f}"
        );
    }
}

async fn space_says_what_is_held_and_what_is_free(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let space = async || -> Space { h.call(methods::SPACE, methods::Empty {}).await.unwrap() };
    assert_eq!(space().await.blobs, 0);
    h.put(b"twelve bytes").await;
    h.put(b"twelve bytes").await;
    h.put(b"five.").await;
    let now = space().await;
    assert_eq!(now.blobs, 17);
    // Only there is the disk asked.
    assert_eq!(now.disk.is_some(), cfg!(unix));
    if let Some(disk) = now.disk {
        assert!(disk.total > 0 && disk.free <= disk.total, "{disk:?}");
    }
}

async fn has_answers_in_order_and_is_capped(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let a = h.put(b"a").await;
    let b = Digest::sha256(b"b");
    let has: Vec<bool> = h
        .call(
            methods::HAS,
            HasArgs {
                digests: vec![b.clone(), a.clone(), b.clone()],
            },
        )
        .await
        .unwrap();
    assert_eq!(has, [false, true, false]);
    let f = h
        .call::<Vec<bool>>(
            methods::HAS,
            HasArgs {
                digests: vec![a; methods::MAX_HAS + 1],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::TooLarge);
    let merkle = map(&[(
        "digests",
        Value::Array(vec![digest_wire("merkle", &"0".repeat(64))]),
    )]);
    let f = h.raw::<Vec<bool>>(methods::HAS, merkle).await.unwrap_err();
    assert_eq!(f.code, Code::UnsupportedAlg);
}

async fn manifest_refusals(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    publish_simple(&h, "1").await;
    let ask = |version: Option<&str>, channel: Option<&str>| ManifestArgs {
        kind: kind(),
        name: name(),
        version: version.map(|v| Version::new(v).unwrap()),
        channel: channel.map(|c| Channel::new(c).unwrap()),
    };
    for (args, code) in [
        (ask(Some("2"), None), Code::NotFound),
        (ask(None, Some("stable")), Code::NotFound),
        (ask(Some("1"), Some("stable")), Code::BadName),
        (ask(None, None), Code::BadName),
    ] {
        let f = h
            .call::<ManifestReply>(methods::MANIFEST, args)
            .await
            .unwrap_err();
        assert_eq!(f.code, code);
    }
}

async fn a_fault_keeps_the_first_code_in_its_text(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    // An algorithm spelt like a code: the fault is still `unsupported_alg`,
    // with that spelling only in its detail.
    let odd = map(&[(
        "digests",
        Value::Array(vec![digest_wire("bad_name: x", &"0".repeat(64))]),
    )]);
    let f = h.raw::<Vec<bool>>(methods::HAS, odd).await.unwrap_err();
    assert_eq!(f.code, Code::UnsupportedAlg, "{}", f.detail);
}

async fn missing_blobs_names_a_few_and_counts_the_rest(mode: Mode) {
    let h = harness(mode, Settings::default()).await;
    let contents: Vec<Vec<u8>> = (0..8u8).map(|i| vec![i]).collect();
    let files: Vec<(String, &[u8])> = contents
        .iter()
        .enumerate()
        .map(|(i, c)| (format!("f{i}"), c.as_slice()))
        .collect();
    let files: Vec<(&str, &[u8])> = files.iter().map(|(p, c)| (p.as_str(), *c)).collect();
    let f = h.publish(&manifest("1", &files)).await.unwrap_err();
    assert_eq!(f.code, Code::MissingBlobs);
    assert!(
        f.detail.starts_with("8 of 8 files not stored"),
        "{}",
        f.detail
    );
    assert_eq!(f.detail.matches("sha256:").count(), 5, "{}", f.detail);
    assert!(f.detail.ends_with("and 3 more"), "{}", f.detail);
}

/// Waits until `dir` holds no file, or panics after a few seconds.
async fn until_empty(dir: &Path) {
    for _ in 0..200 {
        if std::fs::read_dir(dir).unwrap().next().is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{} still holds a file", dir.display());
}

/// An upload whose stream is dropped mid-way, as when its connection goes
/// and the stream's future with it, leaves no temporary file behind.
#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_upload_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let depot = Arc::new(Depot::open(dir.path(), Settings::default()).unwrap());
    let size = 1u64 << 20;
    let args = PutArgs {
        digest: Digest::sha256(&vec![0; size as usize]),
        size,
    };
    let opened = depot
        .accept(
            &Asker::Anyone,
            methods::PUT,
            Value::serialized(&args).unwrap(),
        )
        .unwrap()
        .unwrap();
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (server_recv, server_send) = tokio::io::split(server);
    let io = kuri_link::Duplex {
        send: Box::new(server_send),
        recv: Box::new(server_recv),
    };
    let task = tokio::spawn(opened.run(io));
    let (_client_recv, mut client_send) = tokio::io::split(client);
    client_send.write_all(&[0; 200_000]).await.unwrap();
    let tmp = dir.path().join("tmp");
    for _ in 0..200 {
        if std::fs::read_dir(&tmp).unwrap().next().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        std::fs::read_dir(&tmp).unwrap().next().is_some(),
        "the upload began"
    );
    task.abort();
    let _ = task.await;
    until_empty(&tmp).await;
    // The client side was never closed: only dropping the future cleaned up.
    drop(client_send);
}

/// The same over a real connection: the client goes away mid-upload.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_lost_mid_upload_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let depot = Arc::new(Depot::open(dir.path(), Settings::default()).unwrap());
    let key = NodeKey::generate();
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let server = Node::builder()
        .relays(Relays::None)
        .bind_addr(loopback)
        .authorizer(Allowlist::new([key.public()]))
        .serve(kuri_pub::APP, DepotService(depot))
        .bind()
        .await
        .unwrap();
    let client_node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind_addr(loopback)
        .bind()
        .await
        .unwrap();
    let client = client_node
        .connect(server.bound_addr(), kuri_pub::APP)
        .await
        .unwrap();
    let size = 8u64 << 20;
    let args = PutArgs {
        digest: Digest::sha256(&vec![0; size as usize]),
        size,
    };
    let mut io = client
        .open(methods::PUT, Value::serialized(&args).unwrap())
        .await
        .unwrap();
    io.send.write_all(&[0; 1 << 20]).await.unwrap();
    let tmp = dir.path().join("tmp");
    for _ in 0..200 {
        if std::fs::read_dir(&tmp).unwrap().next().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    drop(io);
    drop(client);
    client_node.shutdown().await;
    until_empty(&tmp).await;
    drop(server);
}

/// What a crash leaves: the depot reopens on a log whose last record is torn,
/// keeps everything before it, and takes the lost publish again.
#[tokio::test(flavor = "multi_thread")]
async fn a_torn_index_record_is_dropped_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let open = |dir: &Path| Arc::new(Depot::open(dir, Settings::default()).unwrap());
    let h = Harness {
        client: Client::in_process(DepotService(open(dir.path()))),
        dir,
        _nodes: Vec::new(),
    };
    publish_simple(&h, "1").await;
    publish_simple(&h, "2").await;
    let Harness { client, dir, .. } = h;
    drop(client);
    let log = dir.path().join("index/log");
    let len = std::fs::metadata(&log).unwrap().len();
    std::fs::File::options()
        .write(true)
        .open(&log)
        .unwrap()
        .set_len(len - 3)
        .unwrap();
    // The client is dropped, but the depot is freed, and its store's lock
    // let go, only once the in-process tasks that held it have ended.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let reopened = loop {
        match Depot::open(dir.path(), Settings::default()) {
            Err(e)
                if e.kind() == std::io::ErrorKind::ResourceBusy
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await
            }
            opened => break Arc::new(opened.expect("the depot reopens")),
        }
    };
    let h = Harness {
        client: Client::in_process(DepotService(reopened)),
        dir,
        _nodes: Vec::new(),
    };
    let page: VersionsPage = h
        .call(
            methods::VERSIONS,
            VersionsArgs {
                kind: kind(),
                name: name(),
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    let versions: Vec<_> = page.items.iter().map(|i| i.version.as_str()).collect();
    assert_eq!(versions, ["1"]);
    let m = manifest("2", &[("mod.pak", b"2")]);
    assert!(h.publish(&m).await.unwrap().created);
}

fn map(entries: &[(&str, Value)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
            .collect(),
    )
}

fn digest_wire(alg: &str, hex: &str) -> Value {
    map(&[
        ("alg", Value::Text(alg.into())),
        ("hex", Value::Text(hex.into())),
    ])
}

// ---- deliver --------------------------------------------------------------

/// A depot delivering into a share of its own, kept alive with the harness.
async fn with_share(mode: Mode) -> (Harness, tempfile::TempDir) {
    let share = tempfile::tempdir().unwrap();
    let h = harness(
        mode,
        Settings {
            share: Some(share.path().to_owned()),
            ..Settings::default()
        },
    )
    .await;
    (h, share)
}

async fn publish_files(h: &Harness, name: &str, version: &str, files: &[(&str, &[u8])]) -> Digest {
    let mut b = ManifestBuilder::new(
        &kind(),
        &Name::new(name).unwrap(),
        &Version::new(version).unwrap(),
    );
    for (path, bytes) in files {
        h.put(bytes).await;
        b = b.file(path, &Digest::sha256(bytes), bytes.len() as u64);
    }
    let m = b.build().unwrap();
    h.publish(&m).await.unwrap();
    m.digest().clone()
}

async fn deliver(
    h: &Harness,
    manifests: &[&Digest],
    layout: Option<Layout>,
) -> Result<DeliverReply, Fault> {
    h.call(
        methods::DELIVER,
        DeliverArgs {
            manifests: manifests.iter().map(|d| (*d).clone()).collect(),
            layout,
        },
    )
    .await
}

/// Every file under `dir`, relative and `/`-separated, with its content,
/// leaving out the depot's own directory.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for e in std::fs::read_dir(at).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            if rel == ".kuri-pub" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(root, &p, out);
            } else {
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

async fn deliver_places_a_version_and_again_is_harmless(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let d = publish_files(
        &h,
        "Better Camera",
        "1.0",
        &[("mod.pak", b"pak"), ("docs/README.txt", b"read me")],
    )
    .await;

    let reply = deliver(&h, &[&d], None).await.unwrap();
    assert_eq!(reply.items.len(), 1);
    let item = &reply.items[0];
    assert_eq!(
        (
            item.kind.as_str(),
            item.name.as_str(),
            item.version.as_str()
        ),
        ("mod.bg3", "Better Camera", "1.0")
    );
    assert_eq!(item.dir, "mod.bg3/Better Camera/1.0");
    assert_eq!(item.manifest, d.clone().into());
    assert_eq!((item.files, item.copied, item.bytes), (2, 2, 10));
    let expected = vec![
        (
            "mod.bg3/Better Camera/1.0/docs/README.txt".to_owned(),
            b"read me".to_vec(),
        ),
        (
            "mod.bg3/Better Camera/1.0/mod.pak".to_owned(),
            b"pak".to_vec(),
        ),
    ];
    assert_eq!(tree(share.path()), expected);

    // Again: nothing written, nothing changed.
    let again = deliver(&h, &[&d], None).await.unwrap();
    assert_eq!(
        (
            again.items[0].files,
            again.items[0].copied,
            again.items[0].bytes
        ),
        (2, 0, 0)
    );
    assert_eq!(tree(share.path()), expected);

    // One file lost from the share: delivering again puts back that one.
    std::fs::remove_file(share.path().join("mod.bg3/Better Camera/1.0/mod.pak")).unwrap();
    let mended = deliver(&h, &[&d], None).await.unwrap();
    assert_eq!((mended.items[0].copied, mended.items[0].bytes), (1, 3));
    assert_eq!(tree(share.path()), expected);

    // Flat: the paths straight under the kind's directory.
    let flat = deliver(&h, &[&d], Some(Layout::Flat)).await.unwrap();
    assert_eq!(flat.items[0].dir, "mod.bg3");
    assert_eq!(
        std::fs::read(share.path().join("mod.bg3/mod.pak")).unwrap(),
        b"pak"
    );
    assert_eq!(
        std::fs::read(share.path().join("mod.bg3/docs/README.txt")).unwrap(),
        b"read me"
    );
    assert!(
        std::fs::read_dir(share.path().join(".kuri-pub/tmp"))
            .unwrap()
            .next()
            .is_none()
    );
}

async fn deliver_expands_a_list_in_order(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let a = publish_files(&h, "Camera", "1", &[("camera.pak", b"camera")]).await;
    let b = publish_files(&h, "Tweaks", "2", &[("tweaks.pak", b"tweaks")]).await;
    let dep = |name: &str, req: &str| Dep {
        kind: kind(),
        name: Name::new(name).unwrap(),
        req: req.into(),
    };
    let inner = ManifestBuilder::new(
        &kind(),
        &Name::new("Inner").unwrap(),
        &Version::new("1").unwrap(),
    )
    .deps(&[dep("Camera", "1")])
    .build()
    .unwrap();
    h.publish(&inner).await.unwrap();
    // Tweaks first, then a list holding Camera, then Camera again by itself.
    let outer = ManifestBuilder::new(
        &kind(),
        &Name::new("Pack").unwrap(),
        &Version::new("1").unwrap(),
    )
    .deps(&[dep("Tweaks", "2"), dep("Inner", "1")])
    .build()
    .unwrap();
    h.publish(&outer).await.unwrap();

    let reply = deliver(&h, &[outer.digest(), &a], Some(Layout::Flat))
        .await
        .unwrap();
    let got: Vec<(&str, &str)> = reply
        .items
        .iter()
        .map(|i| (i.name.as_str(), i.version.as_str()))
        .collect();
    assert_eq!(got, [("Tweaks", "2"), ("Camera", "1")]);
    assert_eq!(reply.items[0].manifest, b.into());
    assert_eq!(
        tree(share.path()),
        vec![
            ("mod.bg3/camera.pak".to_owned(), b"camera".to_vec()),
            ("mod.bg3/tweaks.pak".to_owned(), b"tweaks".to_vec()),
        ]
    );

    // A list naming a version that is not published.
    let broken = ManifestBuilder::new(
        &kind(),
        &Name::new("Broken").unwrap(),
        &Version::new("1").unwrap(),
    )
    .deps(&[dep("Camera", "9")])
    .build()
    .unwrap();
    h.publish(&broken).await.unwrap();
    let f = deliver(&h, &[broken.digest()], None).await.unwrap_err();
    assert_eq!(f.code, Code::NotFound, "{}", f.detail);
}

async fn deliver_refuses_two_files_on_one_place(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let one = publish_files(&h, "Camera", "1", &[("Mod.pak", b"one")]).await;
    let two = publish_files(&h, "Camera", "2", &[("mod.pak", b"two")]).await;
    // Apart, in their own directories, both go.
    deliver(&h, &[&one, &two], None).await.unwrap();
    // Flat, they would be one file on Windows: refused, and nothing written.
    let f = deliver(&h, &[&one, &two], Some(Layout::Flat))
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::Conflict, "{}", f.detail);
    assert!(!share.path().join("mod.bg3/Mod.pak").exists());
    assert!(!share.path().join("mod.bg3/mod.pak").exists());
}

async fn deliver_never_replaces_what_the_share_holds(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let d = publish_files(&h, "Camera", "1", &[("a.pak", b"aaa"), ("b.pak", b"bbb")]).await;
    let kind_dir = share.path().join("mod.bg3");
    std::fs::create_dir_all(&kind_dir).unwrap();
    std::fs::write(kind_dir.join("b.pak"), b"mine").unwrap();

    let f = deliver(&h, &[&d], Some(Layout::Flat)).await.unwrap_err();
    assert_eq!(f.code, Code::Conflict, "{}", f.detail);
    assert!(f.detail.contains("mod.bg3/b.pak"), "{}", f.detail);
    assert!(f.detail.contains("nothing was written"), "{}", f.detail);
    assert_eq!(std::fs::read(kind_dir.join("b.pak")).unwrap(), b"mine");
    assert!(
        !kind_dir.join("a.pak").exists(),
        "checked before anything was written"
    );

    // A directory where a file goes, too.
    std::fs::remove_file(kind_dir.join("b.pak")).unwrap();
    std::fs::create_dir(kind_dir.join("b.pak")).unwrap();
    let f = deliver(&h, &[&d], Some(Layout::Flat)).await.unwrap_err();
    assert_eq!(f.code, Code::Conflict, "{}", f.detail);
}

async fn deliver_sees_a_name_held_in_another_case(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let one = publish_files(&h, "Camera", "1", &[("Textures/a.dds", b"a")]).await;
    let two = publish_files(&h, "Light", "1", &[("textures/b.dds", b"b")]).await;
    deliver(&h, &[&one], Some(Layout::Flat)).await.unwrap();
    // Flat, the second would make a `textures` beside `Textures`: one
    // directory to a PC on Windows, two on the NAS.
    let f = deliver(&h, &[&two], Some(Layout::Flat)).await.unwrap_err();
    assert_eq!(f.code, Code::Conflict, "{}", f.detail);
    assert!(f.detail.contains("mod.bg3/Textures"), "{}", f.detail);
    assert!(!share.path().join("mod.bg3/textures").exists());
}

async fn deliver_refusals(mode: Mode) {
    // No share.
    let h = harness(mode, Settings::default()).await;
    publish_simple(&h, "1").await;
    let m = manifest("1", &[("mod.pak", b"1")]);
    let f = deliver(&h, &[m.digest()], None).await.unwrap_err();
    assert_eq!(f.code, Code::NoShare, "{}", f.detail);

    let (h, share) = with_share(mode).await;
    // Nothing selected.
    let f = deliver(&h, &[], None).await.unwrap_err();
    assert_eq!(f.code, Code::BadName, "{}", f.detail);
    // A blob that is stored but is no published manifest, and one not stored.
    let blob = h.put(b"just bytes").await;
    for d in [blob, Digest::sha256(b"nothing")] {
        let f = deliver(&h, &[&d], None).await.unwrap_err();
        assert_eq!(f.code, Code::NotFound, "{}", f.detail);
    }
    // A layout this depot does not know.
    let f: Fault = h
        .raw::<DeliverReply>(
            methods::DELIVER,
            map(&[
                (
                    "manifests",
                    Value::Array(vec![Value::serialized(m.digest()).unwrap()]),
                ),
                ("layout", Value::Text("../up".into())),
            ]),
        )
        .await
        .unwrap_err();
    assert_eq!(f.code, Code::BadName, "{}", f.detail);
    assert_eq!(tree(share.path()), vec![]);
}

async fn deliver_checks_the_store_before_writing(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let d = publish_files(&h, "Camera", "1", &[("a.pak", b"aaa"), ("b.pak", b"bbb")]).await;
    // The second file's blob is lost from the store after publishing.
    let hex = Digest::sha256(b"bbb").hex().to_owned();
    let lost = h.dir.path().join("blobs/sha256").join(&hex[..2]).join(&hex);
    std::fs::remove_file(&lost).unwrap();
    let f = deliver(&h, &[&d], None).await.unwrap_err();
    assert_eq!(f.code, Code::Storage, "{}", f.detail);
    assert!(f.detail.contains("b.pak"), "{}", f.detail);
    assert_eq!(
        tree(share.path()),
        vec![],
        "nothing written before the check"
    );
}

async fn deliver_takes_only_published_manifests(mode: Mode) {
    let (h, share) = with_share(mode).await;
    publish_files(&h, "Camera", "1", &[("a.pak", b"aaa")]).await;
    // A valid manifest stored as a blob, but never published.
    let m = manifest("2", &[("a.pak", b"aaa")]);
    h.put(m.bytes()).await;
    let f = deliver(&h, &[m.digest()], None).await.unwrap_err();
    assert_eq!(f.code, Code::NotFound, "{}", f.detail);
    assert_eq!(tree(share.path()), vec![]);
}

async fn deliver_does_not_read_a_blob_too_large_for_a_manifest(mode: Mode) {
    let (h, share) = with_share(mode).await;
    let big = vec![b'x'; kuri_pub::manifest::MAX_MANIFEST + 1];
    let d = h.put(&big).await;
    // Spoiled on disk, so reading it would show: its bytes would no longer
    // hash to its name, and that is `digest_mismatch`, not `not_found`.
    let hex = d.hex().to_owned();
    let path = h.dir.path().join("blobs/sha256").join(&hex[..2]).join(&hex);
    let mut writable = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    std::fs::set_permissions(&path, writable).unwrap();
    std::fs::write(&path, vec![b'y'; big.len()]).unwrap();
    let f = deliver(&h, &[&d], None).await.unwrap_err();
    assert_eq!(f.code, Code::NotFound, "{}", f.detail);
    assert_eq!(tree(share.path()), vec![]);
}

/// A share open to everyone opens what is delivered into it, and nothing of
/// the depot's own: its store, index and temporary files keep the umask the
/// depot runs with. Linux only, where the umask can be read without setting
/// it; and only with a umask that closes writing to others, or there is
/// nothing to tell.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn an_open_share_leaves_the_store_as_the_umask_makes_it() {
    use std::os::unix::fs::PermissionsExt;
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let umask = status
        .lines()
        .find_map(|l| l.strip_prefix("Umask:"))
        .map(|v| u32::from_str_radix(v.trim(), 8).unwrap())
        .unwrap();
    if umask & 0o002 == 0 {
        eprintln!("umask {umask:o} lets others write: nothing to tell");
        return;
    }
    let share = tempfile::tempdir().unwrap();
    std::fs::set_permissions(share.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let h = harness(
        Mode::InProcess,
        Settings {
            share: Some(share.path().to_owned()),
            ..Settings::default()
        },
    )
    .await;
    let d = publish_files(&h, "Camera", "1", &[("a/b.pak", b"b")]).await;
    deliver(&h, &[&d], None).await.unwrap();
    let delivered = share.path().join("mod.bg3/Camera/1/a/b.pak");
    assert_eq!(
        std::fs::metadata(&delivered).unwrap().permissions().mode() & 0o777,
        0o666
    );

    fn walk(at: &Path, umask: u32, seen: &mut usize) {
        for e in std::fs::read_dir(at).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            let mode = m.permissions().mode() & 0o777;
            assert_eq!(mode & umask, 0, "{} is {mode:o}", p.display());
            *seen += 1;
            if m.is_dir() {
                walk(&p, umask, seen);
            }
        }
    }
    let mut seen = 0;
    walk(h.dir.path(), umask, &mut seen);
    walk(&share.path().join(".kuri-pub"), umask, &mut seen);
    assert!(seen > 5, "the store holds blobs, an index and a lock");
}

/// A list counts toward the cap with its members: 1024 manifests selected,
/// one of them a list naming one more, is over it. In process only: it
/// publishes over a thousand versions.
#[tokio::test(flavor = "multi_thread")]
async fn deliver_caps_a_selection_with_its_lists() {
    let (h, _share) = with_share(Mode::InProcess).await;
    let empty = |v: usize| {
        ManifestBuilder::new(&kind(), &name(), &Version::new(v.to_string()).unwrap())
            .build()
            .unwrap()
    };
    let mut selected = Vec::new();
    for v in 0..methods::MAX_DELIVER {
        let m = empty(v);
        h.publish(&m).await.unwrap();
        selected.push(m.digest().clone());
    }
    let extra = empty(methods::MAX_DELIVER);
    h.publish(&extra).await.unwrap();
    let list = ManifestBuilder::new(
        &kind(),
        &Name::new("Pack").unwrap(),
        &Version::new("1").unwrap(),
    )
    .deps(&[Dep {
        kind: kind(),
        name: name(),
        req: methods::MAX_DELIVER.to_string(),
    }])
    .build()
    .unwrap();
    h.publish(&list).await.unwrap();

    // 1024 plain manifests are fine.
    let refs: Vec<&Digest> = selected.iter().collect();
    assert_eq!(
        deliver(&h, &refs, None).await.unwrap().items.len(),
        methods::MAX_DELIVER
    );
    // One of them swapped for the list: 1023 + the list + its member.
    let mut refs = refs;
    refs[0] = list.digest();
    let f = deliver(&h, &refs, None).await.unwrap_err();
    assert_eq!(f.code, Code::TooLarge, "{}", f.detail);
}
