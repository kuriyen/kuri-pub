//! What is left on the disk of a person who no longer has pub: nothing, and
//! nothing of anyone else's is gone.

use std::fs;
use std::path::{Path, PathBuf};

use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::{
    self, HasArgs, OfferArgs, PublishArgs, PublishReply, VersionsArgs, VersionsPage,
};
use kuri_pub::told::Told;
use kuri_pub::{
    Code, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, PatchRecord, Version,
};
use kuri_pub_depot::store::Store;
use kuri_pub_depot::{Asker, Depot, Settings};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// What each person had told their assistant.
const SAID: &str = "larger letters, please";

struct Home {
    dir: tempfile::TempDir,
    depot: Option<Depot>,
}

/// A candidate and everything it leads to, in the order in which it is
/// named: what a blob leads to before the blob.
struct Candidate {
    manifest: Manifest,
    /// What no other version leads to.
    own: Vec<Digest>,
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name() -> Name {
    Name::new("site").unwrap()
}

impl Home {
    /// A home with version `1` of a page, which everyone reads.
    fn new() -> (Home, Manifest) {
        let dir = tempfile::tempdir().unwrap();
        let mut home = Home { dir, depot: None };
        home.open();
        let source = home.put(b"source of 1");
        let one = home.manifest("1", &[b"engine", b"page of 1"], &Origin::Build { source });
        let manifest = one.value().clone();
        let reply: PublishReply = home
            .ask(&Asker::Anyone, methods::PUBLISH, &PublishArgs { manifest })
            .unwrap();
        assert!(reply.created);
        (home, one)
    }

    fn open(&mut self) {
        self.depot = None;
        self.depot = Some(Depot::open(self.dir.path(), Settings::default()).unwrap());
    }

    fn path(&self, digest: &Digest) -> PathBuf {
        let hex = digest.hex();
        let blobs = self.dir.path().join("blobs/sha256");
        blobs.join(&hex[..2]).join(hex)
    }

    /// Puts a blob where the depot has them, as an upload would.
    fn put(&mut self, bytes: &[u8]) -> Digest {
        let digest = Digest::sha256(bytes);
        self.depot = None;
        let store = Store::open(self.dir.path()).unwrap();
        store.put_bytes(&digest, bytes).unwrap();
        drop(store);
        self.open();
        digest
    }

    fn manifest(&mut self, version: &str, files: &[&[u8]], origin: &Origin) -> Manifest {
        let version = Version::new(version).unwrap();
        let mut m = ManifestBuilder::new(&kind(), &name(), &version);
        for (i, bytes) in files.iter().enumerate() {
            let digest = self.put(bytes);
            m = m.file(&format!("{i}"), &digest, bytes.len() as u64);
        }
        m.origin(origin).build().unwrap()
    }

    /// Makes a candidate of `person`'s and offers it. Beside `engine`, which
    /// is everyone's, it has `shared` and blobs of its own.
    fn offer(&mut self, base: &Manifest, version: &str, person: &str, shared: &[u8]) -> Candidate {
        let own = |what: &str| format!("{what} of {version} for {person}").into_bytes();
        let page = own("page");
        let (diff, log, source) = (
            self.put(&own("diff")),
            self.put(&own("log")),
            self.put(&own("source")),
        );
        let record = PatchRecord {
            intent: vec![format!("{person} asked for {version}")],
            base: base.digest().clone(),
            diff: diff.clone(),
            passed: true,
            log: Some(log.clone()),
            agent: None,
            created: None,
        };
        let patch = self.put(&record.encode().unwrap());
        let origin = Origin::Patch {
            base: base.digest().clone(),
            patch: patch.clone(),
            source: source.clone(),
        };
        let manifest = self.manifest(version, &[b"engine", shared, &page], &origin);
        let args = OfferArgs {
            manifest: manifest.value().clone(),
            person: person.into(),
            told: Some(Told {
                text: SAID.into(),
                at: 1,
                cut: false,
            }),
        };
        let reply: PublishReply = self.ask(&Asker::Builder, methods::OFFER, &args).unwrap();
        assert!(reply.created);
        let page = Digest::sha256(&page);
        let own = vec![page, diff, log, source, patch, manifest.digest().clone()];
        Candidate { manifest, own }
    }

    fn ask<T: DeserializeOwned>(
        &self,
        asker: &Asker,
        method: &str,
        args: &impl Serialize,
    ) -> Result<T, Fault> {
        let args = kuri_link::Value::serialized(args).unwrap();
        let depot = self.depot.as_ref().unwrap();
        let reply = depot.call(asker, method, args).unwrap()?;
        Ok(reply.deserialized().unwrap())
    }

    fn forget(&self, person: &str, number: u64) -> Result<(), Fault> {
        let person = person.into();
        self.ask(&Asker::Setup, FORGET, &ForgetArgs { person, number })
    }

    /// The versions an owner reads, who reads all there are.
    fn versions(&self) -> Vec<String> {
        let args = VersionsArgs {
            kind: kind(),
            name: name(),
            after: None,
            limit: None,
        };
        let owner = Asker::Owner { decides: true };
        let page: VersionsPage = self.ask(&owner, methods::VERSIONS, &args).unwrap();
        page.items.into_iter().map(|v| v.version).collect()
    }

    /// Whether `asker` is told that the depot has `digest`.
    fn has(&self, asker: &Asker, digest: &Digest) -> bool {
        let digests = vec![digest.clone()];
        let had: Vec<bool> = self.ask(asker, methods::HAS, &HasArgs { digests }).unwrap();
        had[0]
    }

    fn stored(&self, digests: &[Digest]) -> Vec<bool> {
        digests.iter().map(|d| self.path(d).exists()).collect()
    }

    /// Every blob on the disk.
    fn blobs(&self) -> usize {
        let dirs = |dir: &Path| fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        dirs(&self.dir.path().join("blobs/sha256"))
            .map(|dir| dirs(&dir).count())
            .sum()
    }
}

fn person(name: &str) -> Asker {
    Asker::Person(name.into())
}

#[test]
fn what_only_theirs_led_to_is_off_the_disk_and_the_rest_is_not() {
    let (mut home, one) = Home::new();
    let before = home.blobs();
    let shared = Digest::sha256(b"shared");
    let first = home.offer(&one, "1+p1", "bo", b"shared");
    let second = home.offer(&one, "1+p2", "cy", b"shared");
    // On a candidate of his own, whose blobs lead to that one's no more
    // than to anyone's.
    let third = home.offer(&first.manifest, "1+p3", "bo", b"another");
    assert!(home.has(&person("bo"), &shared));

    home.forget("bo", 5).unwrap();
    assert_eq!(home.versions(), ["1", "1+p2"]);
    for gone in [&first, &third] {
        assert_eq!(home.stored(&gone.own), [false; 6]);
    }
    assert!(!home.path(&Digest::sha256(b"another")).exists());
    assert_eq!(home.stored(&second.own), [true; 6]);
    assert_eq!(home.blobs(), before + second.own.len() + 1);
    // Put again, one of them is like any that nothing leads to yet.
    let another = Digest::sha256(b"another");
    fs::write(home.path(&another), b"another").unwrap();
    assert!(home.has(&Asker::Anyone, &another));
    fs::remove_file(home.path(&another)).unwrap();
    // What both had is hers alone now.
    assert!(home.has(&person("cy"), &shared) && !home.has(&person("bo"), &shared));

    home.forget("cy", 6).unwrap();
    assert_eq!(home.versions(), ["1"]);
    assert_eq!(home.blobs(), before);
    // Of someone who had nothing, too.
    home.forget("di", 7).unwrap();
}

#[test]
fn a_number_answered_takes_nothing_that_came_since() {
    let (mut home, one) = Home::new();
    home.offer(&one, "1+p1", "bo", b"shared");
    home.forget("bo", 5).unwrap();
    // Given pub back, he asks for a change again, and it gets the version
    // that the first one had.
    let again = home.offer(&one, "1+p1", "bo", b"shared");
    for _ in 0..2 {
        for number in [5, 4] {
            home.forget("bo", number).unwrap();
            assert_eq!(home.versions(), ["1", "1+p1"]);
            assert_eq!(home.stored(&again.own), [true; 6]);
        }
        home.open();
    }
    // Another's number is not his.
    home.forget("cy", 9).unwrap();
    assert_eq!(home.versions(), ["1", "1+p1"]);
    home.forget("bo", 6).unwrap();
    assert_eq!(home.versions(), ["1"]);
    assert_eq!(home.stored(&again.own), [false; 6]);
}

#[test]
fn what_fails_partway_is_no_ones_and_goes_when_asked_again() {
    let (mut home, one) = Home::new();
    let before = home.blobs();
    let theirs = home.offer(&one, "1+p1", "bo", b"shared");
    // A folder in the place of the log's blob cannot be taken off as one.
    let log = home.path(&theirs.own[2]);
    let bytes = fs::read(&log).unwrap();
    fs::remove_file(&log).unwrap();
    fs::create_dir(&log).unwrap();

    assert_eq!(home.forget("bo", 5).unwrap_err().code, Code::Storage);
    for _ in 0..2 {
        // Gone at once, and what is still there is not to be had: nothing
        // else leads to it, so nothing else says whose it was.
        assert_eq!(home.versions(), ["1"]);
        assert!(!home.path(&theirs.own[1]).exists());
        for blob in &theirs.own[2..] {
            assert!(home.path(blob).exists());
            assert!(!home.has(&person("cy"), blob) && !home.has(&Asker::Anyone, blob));
        }
        assert_eq!(home.forget("bo", 5).unwrap_err().code, Code::Storage);
        home.open();
    }
    // One that was still being built is offered meanwhile.
    let late = home.offer(&one, "1+p2", "bo", b"shared");
    fs::remove_dir(&log).unwrap();
    fs::write(&log, bytes).unwrap();
    home.forget("bo", 5).unwrap();
    assert_eq!(home.stored(&theirs.own), [false; 6]);
    assert_eq!(home.stored(&late.own), [true; 6]);
    let shared = Digest::sha256(b"shared");
    assert!(home.has(&person("bo"), &shared) && !home.has(&person("cy"), &shared));
    home.forget("bo", 6).unwrap();
    assert_eq!(home.blobs(), before);
}

#[test]
fn it_is_not_done_while_a_file_has_their_words() {
    let (mut home, one) = Home::new();
    home.offer(&one, "1+p1", "bo", b"shared");
    let index = home.dir.path().join("index");
    let words = || {
        let files = ["log", "snapshot"].map(|file| fs::read(index.join(file)).unwrap());
        let words = SAID.as_bytes();
        files.concat().windows(words.len()).any(|w| w == words)
    };
    assert!(words());
    // A folder where the next snapshot is written.
    fs::create_dir(index.join("snapshot.tmp")).unwrap();
    for _ in 0..3 {
        assert_eq!(home.forget("bo", 5).unwrap_err().code, Code::Storage);
        assert!(words());
    }
    fs::remove_dir(index.join("snapshot.tmp")).unwrap();
    home.forget("bo", 5).unwrap();
    assert!(!words());
}

#[test]
fn nothing_goes_while_a_version_that_stays_does_not_read() {
    let (mut home, one) = Home::new();
    let theirs = home.offer(&one, "1+p1", "bo", b"shared");
    // What the damaged one leads to cannot be told, so it may be any blob.
    let path = home.path(one.digest());
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"damaged").unwrap();
    let e = home.forget("bo", 5).unwrap_err();
    assert_eq!(e.code, Code::Storage);
    assert!(e.detail.contains(one.digest().hex()), "{e}");
    assert_eq!(home.stored(&theirs.own), [true; 6]);
    fs::write(&path, bytes).unwrap();
    home.forget("bo", 5).unwrap();
    assert_eq!(home.stored(&theirs.own), [false; 6]);
}

#[test]
fn a_candidate_that_does_not_read_goes_by_itself() {
    let (mut home, one) = Home::new();
    let damaged = home.offer(&one, "1+p1", "bo", b"shared");
    let whole = home.offer(&one, "1+p2", "bo", b"another");
    let path = home.path(damaged.manifest.digest());
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"damaged").unwrap();
    home.forget("bo", 5).unwrap();
    assert_eq!(home.versions(), ["1"]);
    assert_eq!(
        home.stored(&damaged.own),
        [true, true, true, true, true, false]
    );
    assert_eq!(home.stored(&whole.own), [false; 6]);
}
