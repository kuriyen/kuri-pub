//! The depot: the app `pub` over a [`Store`] and an [`Index`], delivering
//! into a [`Share`] when it has one.

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{self, Seek, SeekFrom};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Person, Service, Value};
use kuri_pub::args::Args;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::manifest::MAX_MANIFEST;
use kuri_pub::methods::{
    self, At, ChannelPointer, DeliverArgs, DeliverReply, Delivered, Empty, GetArgs, HasArgs,
    KindCount, ListArgs, ListItem, ListPage, ManifestArgs, ManifestReply, OfferArgs, OnBehalf,
    PublishArgs, PublishReply, PutArgs, PutResult, SetChannelArgs, SetChannelReply, Space,
    VersionItem, VersionsArgs, VersionsPage,
};
use kuri_pub::names::{MAX_NAME, MAX_VERSION, check_paths_together};
use kuri_pub::patch::MAX_PATCH_RECORD;
use kuri_pub::tinker::MAX_TEXT;
use kuri_pub::told::{self, OfVersion, ToldReply};
use kuri_pub::{Code, Digest, Fault, Manifest, Origin, PatchRecord, ReportedDigest, cbor};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::asker::{self, Asker};
use crate::held::Held;
use crate::index::{Entry, Index, Record, VersionRec};
use crate::share::{Found, Share};
use crate::store::Store;

/// How a depot is set up.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The largest blob a `put` may store, in bytes.
    pub max_blob: u64,
    /// The directory `deliver` copies into, which must exist. Without one,
    /// `deliver` is refused with `no_share`.
    pub share: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            max_blob: methods::DEFAULT_MAX_BLOB,
            share: None,
        }
    }
}

/// How many missing blobs a `missing_blobs` fault names, and how many places
/// a delivery's `conflict` names; each counts the rest.
pub const MISSING_SHOWN: usize = 5;

/// The chunk a `get` reads and sends at a time, so its memory does not
/// depend on the blob's size.
pub const GET_CHUNK: usize = 64 * 1024;

/// A depot over one store directory. Serve it as [`kuri_pub::APP`].
#[derive(Debug)]
pub struct Depot {
    store: Store,
    index: Mutex<Index>,
    /// The blobs that only candidates lead to. Taken after `index`, never
    /// before it.
    held: Mutex<Held>,
    /// Shared while a version is recorded, from the look at whether its
    /// blobs are stored until the index has it. Alone while blobs are taken
    /// off the disk, so that no version is left without one of its own.
    /// Taken before `index`, never after it.
    recording: RwLock<()>,
    share: Option<Share>,
    settings: Settings,
}

impl Depot {
    /// Opens the depot whose store is `dir`, creating it if it is new.
    pub fn open(dir: &Path, settings: Settings) -> io::Result<Depot> {
        let store = Store::open(dir)?;
        let index = Index::open(&dir.join("index"))?;
        let share = match &settings.share {
            Some(root) => Some(Share::open(root).map_err(|e| {
                io::Error::new(e.kind(), format!("the share {}: {e}", root.display()))
            })?),
            None => None,
        };
        let depot = Depot {
            store,
            index: Mutex::new(index),
            held: Mutex::new(Held::default()),
            recording: RwLock::new(()),
            share,
            settings,
        };
        depot.hold_all();
        Ok(depot)
    }

    /// Answers a `call` made for `asker`.
    pub fn call(
        &self,
        asker: &Asker,
        method: &str,
        args: Value,
    ) -> Result<Result<Value, Fault>, AppError> {
        Ok(match method {
            methods::KINDS => self.kinds(args).and_then(encode),
            methods::LIST => self.list(asker, args).and_then(encode),
            methods::VERSIONS => self.versions(asker, args).and_then(encode),
            methods::MANIFEST => self.manifest(asker, args).and_then(encode),
            methods::HAS => self.has(asker, args).and_then(encode),
            methods::SPACE => self.space(args).and_then(encode),
            methods::PUBLISH => self.publish(args).and_then(encode),
            methods::OFFER => self.offer(asker, args).and_then(encode),
            methods::SET_CHANNEL => self.set_channel(asker, args).and_then(encode),
            methods::DELIVER => self.deliver(args).and_then(encode),
            told::TOLD => self.told(asker, args).and_then(encode),
            FORGET => self.forget(asker, args).and_then(encode),
            other => return Err(AppError::NoSuchMethod(other.to_owned())),
        })
    }

    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn recording(&self) -> std::sync::RwLockReadGuard<'_, ()> {
        self.recording.read().unwrap_or_else(|p| p.into_inner())
    }

    // A name is there for everyone or not at all: a candidate is a change to
    // a version of the same name (`check_origin`), so it never brings one.
    fn kinds(&self, args: Value) -> Result<Vec<KindCount>, Fault> {
        let Empty {} = parse(args, Code::BadName)?;
        Ok(self
            .index()
            .kinds()
            .iter()
            .map(|(kind, names)| KindCount {
                kind: kind.clone(),
                names: names.len() as u64,
            })
            .collect())
    }

    fn list(&self, asker: &Asker, args: Value) -> Result<ListPage, Fault> {
        let args: ListArgs = parse(args, Code::BadName)?;
        cursor(args.after.as_deref(), MAX_NAME)?;
        let size = methods::page_size(args.limit);
        let index = self.index();
        let Some(names) = index.kinds().get(args.kind.as_str()) else {
            return Ok(ListPage {
                items: Vec::new(),
                next: None,
            });
        };
        let start = match &args.after {
            Some(after) => Bound::Excluded(after.as_str()),
            None => Bound::Unbounded,
        };
        let mut items: Vec<ListItem> = names
            .range::<str, _>((start, Bound::Unbounded))
            .take(size + 1)
            .map(|(name, entry)| ListItem {
                name: name.clone(),
                versions: readable(asker, entry).count() as u64,
                channels: entry
                    .channels
                    .iter()
                    .map(|(c, p)| {
                        (
                            c.clone(),
                            ChannelPointer {
                                version: p.version.clone(),
                                seq: p.seq,
                            },
                        )
                    })
                    .collect(),
            })
            .collect();
        let next = if items.len() > size {
            items.truncate(size);
            items.last().map(|i| i.name.clone())
        } else {
            None
        };
        Ok(ListPage { items, next })
    }

    fn versions(&self, asker: &Asker, args: Value) -> Result<VersionsPage, Fault> {
        let args: VersionsArgs = parse(args, Code::BadName)?;
        cursor(args.after.as_deref(), MAX_VERSION)?;
        let size = methods::page_size(args.limit);
        let index = self.index();
        let entry = index
            .entry(args.kind.as_str(), args.name.as_str())
            .ok_or_else(|| not_found(format!("{} {}", args.kind, args.name)))?;
        let start = match &args.after {
            Some(after) => {
                entry
                    .position(after)
                    .filter(|at| asker.reads(entry.versions[*at].held_for.as_deref()))
                    .ok_or_else(|| not_found(format!("no version {after:?} to page after")))?
                    + 1
            }
            None => 0,
        };
        let mut items: Vec<VersionItem> = entry.versions[start..]
            .iter()
            .filter(|v| asker.reads(v.held_for.as_deref()))
            .take(size + 1)
            .map(|v| VersionItem {
                version: v.version.clone(),
                manifest: ReportedDigest::from(v.digest.clone()),
                published: v.published,
                held_for: v.held_for.clone(),
            })
            .collect();
        let next = if items.len() > size {
            items.truncate(size);
            items.last().map(|i| i.version.clone())
        } else {
            None
        };
        Ok(VersionsPage { items, next })
    }

    fn manifest(&self, asker: &Asker, args: Value) -> Result<ManifestReply, Fault> {
        let args: ManifestArgs = parse(args, Code::BadName)?;
        let at = args.at()?;
        let (version, digest, seq) = {
            let index = self.index();
            let entry = index
                .entry(args.kind.as_str(), args.name.as_str())
                .ok_or_else(|| not_found(format!("{} {}", args.kind, args.name)))?;
            let (version, seq) = match at {
                At::Version(v) => (v.as_str().to_owned(), None),
                At::Channel(c) => {
                    let p = entry
                        .channels
                        .get(c.as_str())
                        .ok_or_else(|| not_found(format!("channel {c}")))?;
                    (p.version.clone(), Some(p.seq))
                }
            };
            let rec = entry
                .version(&version)
                .filter(|v| asker.reads(v.held_for.as_deref()))
                .ok_or_else(|| not_found(format!("version {version}")))?;
            (version, rec.digest.clone(), seq)
        };
        let bytes = self.store.read(&digest).map_err(storage)?;
        let manifest = cbor::decode(&bytes).map_err(|e| {
            Fault::new(
                Code::Storage,
                format!("stored manifest {digest} does not decode: {e}"),
            )
        })?;
        Ok(ManifestReply {
            version,
            digest: ReportedDigest::from(digest),
            manifest,
            seq,
        })
    }

    fn has(&self, asker: &Asker, args: Value) -> Result<Vec<bool>, Fault> {
        let args: HasArgs = parse(args, Code::BadName)?;
        args.check()?;
        args.digests
            .iter()
            .map(|d| {
                let stored = self.store.size(d).map_err(storage)?.is_some();
                Ok(stored && self.held().readable(d, asker))
            })
            .collect()
    }

    fn space(&self, args: Value) -> Result<Space, Fault> {
        let Empty {} = parse(args, Code::BadName)?;
        Ok(Space {
            blobs: self.store.held().map_err(storage)?,
            disk: self.store.disk().map_err(storage)?,
        })
    }

    fn publish(&self, args: Value) -> Result<PublishReply, Fault> {
        let args: PublishArgs = parse(args, Code::BadManifest)?;
        let manifest = Manifest::from_value(args.manifest)?;
        let _recording = self.recording();
        self.check_complete(&manifest, &Asker::Anyone)?;
        let digest = manifest.digest().clone();
        let blobs = self.blobs_of(&manifest)?;
        let mut index = self.index();
        if let Some(stored) = index
            .entry(manifest.kind().as_str(), manifest.name().as_str())
            .and_then(|e| e.version(manifest.version().as_str()))
        {
            return if stored.held_for.is_some() {
                Err(taken(manifest.version().as_str()))
            } else if stored.digest == digest {
                Ok(PublishReply {
                    digest: digest.into(),
                    created: false,
                })
            } else {
                Err(methods::conflict(&stored.digest))
            };
        }
        // The manifest is on disk before the index names it, so an index entry
        // never points at a blob that is not there.
        self.store
            .put_bytes(&digest, manifest.bytes())
            .map_err(storage)?;
        index
            .append(Record::Publish {
                kind: manifest.kind().to_string(),
                name: manifest.name().to_string(),
                version: manifest.version().to_string(),
                digest: digest.clone(),
                published: now_ms(),
            })
            .map_err(storage)?;
        self.held().open(&blobs);
        Ok(PublishReply {
            digest: digest.into(),
            created: true,
        })
    }

    /// Records a candidate for one person. Only the home's builder offers
    /// one: whoever could would choose what a person is shown as the change
    /// they asked for.
    fn offer(&self, asker: &Asker, args: Value) -> Result<PublishReply, Fault> {
        if *asker != Asker::Builder {
            return Err(Fault::new(
                Code::ReadOnly,
                "only the home's builder offers a candidate",
            ));
        }
        let args: OfferArgs = parse(args, Code::BadManifest)?;
        let person = Person::new(args.person)
            .map_err(|e| Fault::new(Code::BadName, format!("person: {e}")))?;
        let person = person.as_str();
        if args.told.as_ref().is_some_and(|t| t.text.len() > MAX_TEXT) {
            let why = format!("what was told is over {MAX_TEXT} bytes");
            return Err(Fault::new(Code::TooLarge, why));
        }
        let manifest = Manifest::from_value(args.manifest)?;
        // What a home makes is a change to a version it has, and says so: a
        // candidate that called itself a build or an upload would pass for
        // one from upstream once an owner kept it.
        if !matches!(manifest.origin(), Some(Origin::Patch { .. })) {
            return Err(Fault::new(
                Code::BadManifest,
                "a candidate is a patch: its origin says on which version",
            ));
        }
        let _recording = self.recording();
        // As the person would find it: a patch on someone else's candidate
        // would show them that one's source.
        self.check_complete(&manifest, &Asker::Person(person.to_owned()))?;
        let digest = manifest.digest().clone();
        let mut alone = self.blobs_of(&manifest)?;
        // Reading every version's manifest takes a while on a slow disk, so
        // most of it is done before the index is held.
        let mut seen = HashSet::new();
        let open = open_versions(&self.index());
        self.drop_open(open, &mut seen, &mut alone)?;
        let mut index = self.index();
        self.drop_open(open_versions(&index), &mut seen, &mut alone)?;

        if let Some(stored) = index
            .entry(manifest.kind().as_str(), manifest.name().as_str())
            .and_then(|e| e.version(manifest.version().as_str()))
        {
            return match stored.held_for.as_deref() {
                None => Err(methods::conflict(&stored.digest)),
                Some(p) if p == person && stored.digest == digest => Ok(PublishReply {
                    digest: digest.into(),
                    created: false,
                }),
                Some(_) => Err(taken(manifest.version().as_str())),
            };
        }
        // Held before the manifest is stored or the index names it, so there
        // is no moment at which anyone else could read them. If the offer
        // then fails, they stay held: nothing else leads to them.
        self.held().hold(alone, person);
        self.store
            .put_bytes(&digest, manifest.bytes())
            .map_err(storage)?;
        index
            .append(Record::Offer {
                kind: manifest.kind().to_string(),
                name: manifest.name().to_string(),
                version: manifest.version().to_string(),
                digest: digest.clone(),
                published: now_ms(),
                person: person.to_owned(),
                told: args.told,
            })
            .map_err(storage)?;
        Ok(PublishReply {
            digest: digest.into(),
            created: true,
        })
    }

    /// What the person had told their assistant when it handed a candidate
    /// in. It was said to the assistant and to no one else, so it is only
    /// for an owner, only where they decide, and only until they have.
    fn told(&self, asker: &Asker, args: Value) -> Result<ToldReply, Fault> {
        if *asker != (Asker::Owner { decides: true }) {
            return Err(Fault::new(
                Code::ReadOnly,
                "only an owner reads this, in the app or on the setup page",
            ));
        }
        let args: OfVersion = parse(args, Code::BadName)?;
        let index = self.index();
        let version = index
            .entry(args.kind.as_str(), args.name.as_str())
            .and_then(|e| e.version(args.version.as_str()))
            .ok_or_else(|| not_found(format!("version {}", args.version)))?;
        Ok(ToldReply {
            told: version.told.clone(),
        })
    }

    /// Drops what the depot keeps of a person who no longer has pub: the
    /// candidates held for them, what they had told their assistant for
    /// each, and every blob that nothing else leads to.
    ///
    /// The candidates go first and all at once, in one record. It has the
    /// index keep their manifests' digests until the blobs are off the disk,
    /// so what fails after it, or is cut short, is done when setup asks
    /// again, as it does until it is answered.
    fn forget(&self, asker: &Asker, args: Value) -> Result<(), Fault> {
        if *asker != Asker::Setup {
            return Err(Fault::new(
                Code::ReadOnly,
                "only the home's setup says who no longer has pub",
            ));
        }
        let ForgetArgs { person, number } = parse(args, Code::BadName)?;
        let person = Person::new(person)
            .map_err(|e| Fault::new(Code::BadName, format!("person: {e}")))?
            .as_str()
            .to_owned();
        let _alone = self.recording.write().unwrap_or_else(|p| p.into_inner());
        let left = {
            let mut index = self.index();
            let known = index.forgotten().get(&person).map(|f| f.number);
            // They may have been given pub back after a number answered.
            if known.is_none_or(|known| known < number) {
                index
                    .append(Record::Forget {
                        person: person.clone(),
                        number,
                        left: BTreeSet::new(),
                    })
                    .map_err(storage)?;
            }
            index.settle().map_err(storage)?;
            index.forgotten()[&person].left.clone()
        };
        if left.is_empty() {
            return Ok(());
        }
        self.remove_left(&left, &person)?;
        let mut index = self.index();
        index.append(Record::Removed { person }).map_err(storage)
    }

    /// Takes off the disk what the manifests in `left`, of candidates that
    /// went with `person`, lead to and nothing else does. Without the index
    /// held, since it reads every manifest: only `recording` keeps a version
    /// from coming in between.
    fn remove_left(&self, left: &BTreeSet<Digest>, person: &str) -> Result<(), Fault> {
        let mut remains = Vec::new();
        for manifest in left {
            remains.extend(self.remains_of(manifest)?);
        }
        let mut going: HashSet<Digest> = remains.iter().cloned().collect();
        let mut let_go = going.clone();
        let versions: Vec<_> = versions_in(&self.index())
            .map(|v| (v.digest.clone(), v.held_for.as_deref() == Some(person)))
            .collect();
        for (manifest, theirs) in versions {
            let in_use = self.blobs_under(&manifest).map_err(|e| {
                let why = format!("{manifest}, a version there still is, does not read: {e}");
                Fault::new(Code::Storage, why)
            })?;
            for blob in &in_use {
                going.remove(blob);
                if theirs {
                    let_go.remove(blob);
                }
            }
        }
        for blob in remains.iter().filter(|blob| going.contains(blob)) {
            self.store.remove(blob).map_err(storage)?;
        }
        self.held().let_go(&let_go, person);
        Ok(())
    }

    /// What is on the disk of the version whose manifest is `digest`, in the
    /// order in which it can be taken off: what a blob leads to goes before
    /// the blob, so that the rest is still found if that is cut short.
    fn remains_of(&self, digest: &Digest) -> Result<Vec<Digest>, Fault> {
        let read = |digest: &Digest| match self.store.read(digest) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(storage(e)),
        };
        let Some(bytes) = read(digest)? else {
            return Ok(Vec::new());
        };
        let mut remains = Vec::new();
        // One that is damaged says nothing of what it led to.
        if let Ok(manifest) = Manifest::decode(&bytes) {
            remains.extend(manifest.files().iter().map(|f| f.digest.clone()));
            if let Some(origin) = manifest.origin() {
                if let Origin::Patch { patch, .. } = origin
                    && let Some(record) = read(patch)?
                    && let Ok(record) = PatchRecord::decode(&record)
                {
                    remains.extend(record.blobs().into_iter().cloned());
                }
                remains.extend(origin.blobs().into_iter().cloned());
            }
        }
        remains.push(digest.clone());
        Ok(remains)
    }

    /// Every blob `manifest` leads to, itself included: its files, what its
    /// origin names, and what its patch record names.
    fn blobs_of(&self, manifest: &Manifest) -> Result<BTreeSet<Digest>, Fault> {
        let mut blobs = BTreeSet::from([manifest.digest().clone()]);
        blobs.extend(manifest.files().iter().map(|f| f.digest.clone()));
        if let Some(origin) = manifest.origin() {
            blobs.extend(origin.blobs().into_iter().cloned());
            if let Origin::Patch { patch, .. } = origin {
                let record = self.store.read(patch).map_err(storage)?;
                let record = PatchRecord::decode(&record)?;
                blobs.extend(record.blobs().into_iter().cloned());
            }
        }
        Ok(blobs)
    }

    /// The blobs the version whose manifest is `digest` leads to.
    fn blobs_under(&self, digest: &Digest) -> Result<BTreeSet<Digest>, Fault> {
        let bytes = self.store.read(digest).map_err(storage)?;
        self.blobs_of(&Manifest::decode(&bytes)?)
    }

    /// Takes out of `blobs` those that the versions in `open` lead to,
    /// passing over the versions in `seen` and adding the rest to it.
    fn drop_open(
        &self,
        open: Vec<Digest>,
        seen: &mut HashSet<Digest>,
        blobs: &mut BTreeSet<Digest>,
    ) -> Result<(), Fault> {
        for digest in open {
            if !seen.contains(&digest) {
                for blob in self.blobs_under(&digest)? {
                    blobs.remove(&blob);
                }
                seen.insert(digest);
            }
        }
        Ok(())
    }

    /// Works out what is held, as the depot starts. A manifest that cannot
    /// be read is passed over: a candidate's leaves nothing to find its blobs
    /// by, and another version's leaves its own blobs held at worst.
    fn hold_all(&self) {
        let index = self.index();
        let mut held = self.held();
        for v in versions_in(&index) {
            if let Some(person) = &v.held_for
                && let Ok(blobs) = self.blobs_under(&v.digest)
            {
                held.hold(blobs, person);
            }
        }
        // Gone, but not yet off the disk.
        for (person, forgotten) in index.forgotten() {
            for manifest in &forgotten.left {
                if let Ok(blobs) = self.remains_of(manifest) {
                    held.hold(blobs, person);
                }
            }
        }
        if held.is_empty() {
            return;
        }
        for digest in open_versions(&index) {
            if let Ok(blobs) = self.blobs_under(&digest) {
                held.open(&blobs);
            }
        }
    }

    /// Checks that everything `manifest` names is stored, and what its
    /// origin names, as `reader` may read it.
    fn check_complete(&self, manifest: &Manifest, reader: &Asker) -> Result<(), Fault> {
        let mut missing = Vec::new();
        for f in manifest.files() {
            match self.store.size(&f.digest).map_err(storage)? {
                Some(size) if size == f.size => {}
                Some(size) => missing.push(format!(
                    "{} ({}: {size} bytes stored, {} claimed)",
                    f.digest, f.path, f.size
                )),
                None => missing.push(format!("{} ({})", f.digest, f.path)),
            }
        }
        let files_missing = missing.len();
        if let Some(origin) = manifest.origin() {
            self.check_origin(manifest, origin, reader, &mut missing)?;
        }
        if !missing.is_empty() {
            let detail = if missing.len() == files_missing {
                format!(
                    "{} of {} files not stored: {}",
                    missing.len(),
                    manifest.files().len(),
                    bounded(&missing)
                )
            } else {
                format!(
                    "{} blobs not stored ({} of {} files): {}",
                    missing.len(),
                    files_missing,
                    manifest.files().len(),
                    bounded(&missing)
                )
            };
            return Err(Fault::new(Code::MissingBlobs, detail));
        }
        Ok(())
    }

    /// Checks what a manifest's origin names (contract §2.1): its blobs are
    /// stored, and for a patch, that `base` is a published version of the
    /// same kind and name that `reader` may read, and that the patch record reads, names the same
    /// base, and has its own blobs stored. A missing blob is added to
    /// `missing`; anything else wrong is `bad_manifest`.
    fn check_origin(
        &self,
        manifest: &Manifest,
        origin: &Origin,
        reader: &Asker,
        missing: &mut Vec<String>,
    ) -> Result<(), Fault> {
        let bad = |detail: String| Fault::new(Code::BadManifest, detail);
        for d in origin.blobs() {
            if self.store.size(d).map_err(storage)?.is_none() {
                missing.push(format!("{d} (origin)"));
            }
        }
        let Origin::Patch { base, patch, .. } = origin else {
            return Ok(());
        };
        let not_published = || {
            bad(format!(
                "origin.base {base} is not a published version of {} {}",
                manifest.kind(),
                manifest.name()
            ))
        };
        let base_manifest = match self.published(base, reader) {
            Ok(m) => m,
            Err(f) if f.code == Code::NotFound => return Err(not_published()),
            Err(f) => return Err(f),
        };
        if base_manifest.kind() != manifest.kind() || base_manifest.name() != manifest.name() {
            return Err(not_published());
        }
        // So every patched version leads back, one base at a time, to a build.
        if !base_manifest.origin().is_some_and(Origin::patchable) {
            return Err(bad(format!(
                "origin.base {base} ({}) was not built from a source, so it cannot be patched",
                base_manifest.version()
            )));
        }
        match self.store.size(patch).map_err(storage)? {
            // Already counted missing above.
            None => return Ok(()),
            Some(size) if size > MAX_PATCH_RECORD as u64 => {
                return Err(bad(format!(
                    "origin.patch {patch} is {size} bytes, over {MAX_PATCH_RECORD}"
                )));
            }
            Some(_) => {}
        }
        let bytes = self.store.read(patch).map_err(storage)?;
        let actual = Digest::sha256(&bytes);
        if actual != *patch {
            return Err(Fault::new(
                Code::DigestMismatch,
                format!("the store's blob {patch} hashes to {actual}"),
            ));
        }
        let record = PatchRecord::decode(&bytes)?;
        if record.base != *base {
            return Err(bad(format!(
                "the patch record's base {} is not origin.base {base}",
                record.base
            )));
        }
        for d in record.blobs() {
            if self.store.size(d).map_err(storage)?.is_none() {
                missing.push(format!("{d} (patch record)"));
            }
        }
        Ok(())
    }

    /// Points a channel at a version. At a candidate, that keeps it, which
    /// is an owner's to do: everyone may read it from then on.
    fn set_channel(&self, asker: &Asker, args: Value) -> Result<SetChannelReply, Fault> {
        let args: SetChannelArgs = parse(args, Code::BadName)?;
        let mut index = self.index();
        let entry = index
            .entry(args.kind.as_str(), args.name.as_str())
            .ok_or_else(|| not_found(format!("{} {}", args.kind, args.name)))?;
        let version = entry
            .version(args.version.as_str())
            .filter(|v| asker.reads(v.held_for.as_deref()))
            .ok_or_else(|| not_found(format!("version {}", args.version)))?;
        let candidate = version.held_for.is_some().then(|| version.digest.clone());
        if candidate.is_some() && !matches!(asker, Asker::Owner { decides: true }) {
            return Err(Fault::new(
                Code::ReadOnly,
                format!(
                    "{} is a candidate, which only an owner keeps, in the native app or on \
                     the setup page",
                    args.version
                ),
            ));
        }
        let current = entry.channels.get(args.channel.as_str());
        let seq = current.map_or(0, |c| c.seq);
        let previous = current.map(|c| c.version.clone());
        if let Some(expect) = args.expect
            && expect != seq
        {
            return Err(Fault::new(
                Code::ChannelMoved,
                format!("channel {} is at {seq}, not {expect}", args.channel),
            ));
        }
        // Read before the move, which cannot be taken back if this fails.
        let kept = match &candidate {
            Some(digest) => self.blobs_under(digest)?,
            None => BTreeSet::new(),
        };
        index
            .append(Record::Channel {
                kind: args.kind.to_string(),
                name: args.name.to_string(),
                channel: args.channel.to_string(),
                version: args.version.to_string(),
                seq: seq + 1,
            })
            .map_err(storage)?;
        self.held().open(&kept);
        Ok(SetChannelReply {
            previous,
            seq: seq + 1,
        })
    }

    /// Copies the versions selected into the share. Everything is checked
    /// before anything is written: the manifests, the lists and their members,
    /// that no two files land on one path, that the share holds nothing else
    /// where a file goes, and that the store has every blob. Then each file is
    /// copied, checked against its digest and moved into place; one already
    /// there with the same content is left as it is.
    ///
    /// Each file is placed whole or not at all, but a delivery as a whole is
    /// not: a failure partway leaves the files placed so far, and delivering
    /// again places the rest.
    ///
    /// A candidate is not delivered, whoever asks: the share is read by
    /// everyone who reaches it.
    fn deliver(&self, args: Value) -> Result<DeliverReply, Fault> {
        let args: DeliverArgs = parse(args, Code::BadName)?;
        args.check()?;
        let share = self.share.as_ref().ok_or_else(|| {
            Fault::new(
                Code::NoShare,
                "this depot was started without a share to deliver to",
            )
        })?;
        let layout = args.layout.unwrap_or_default();
        let versions = self.expand(&args.manifests)?;

        let mut items = Vec::with_capacity(versions.len());
        let mut files = Vec::new();
        for (i, m) in versions.iter().enumerate() {
            let dir = layout.dir(m.kind(), m.name(), m.version());
            for f in m.files() {
                files.push((i, format!("{dir}/{}", f.path), f));
            }
            items.push(Delivered {
                kind: m.kind().to_string(),
                name: m.name().to_string(),
                version: m.version().to_string(),
                manifest: m.digest().clone().into(),
                dir,
                files: m.files().len() as u64,
                copied: 0,
                bytes: 0,
            });
        }
        check_paths_together(files.iter().map(|(_, rel, _)| rel.as_str())).map_err(|why| {
            Fault::new(
                Code::Conflict,
                format!("two files of this delivery would be one in the share: {why}"),
            )
        })?;

        let mut todo = Vec::new();
        let mut taken = Vec::new();
        for (i, rel, f) in &files {
            match share.look(rel, &f.digest, f.size)? {
                Found::Absent => todo.push((*i, rel, *f)),
                Found::Same => {}
                Found::Other(why) => taken.push(why),
            }
        }
        if !taken.is_empty() {
            return Err(Fault::new(
                Code::Conflict,
                format!(
                    "the share holds other things where {} of {} files go, and nothing was \
                     written: {}",
                    taken.len(),
                    files.len(),
                    bounded(&taken)
                ),
            ));
        }
        for (_, rel, f) in &todo {
            if self.store.size(&f.digest).map_err(storage)? != Some(f.size) {
                return Err(Fault::new(
                    Code::Storage,
                    format!(
                        "the store lacks the blob {} of {} bytes for {rel}",
                        f.digest, f.size
                    ),
                ));
            }
        }

        for (i, rel, f) in todo {
            let blob = File::open(self.store.path(&f.digest)).map_err(storage)?;
            if share.place(rel, blob, &f.digest, f.size)? {
                items[i].copied += 1;
                items[i].bytes += f.size;
            }
        }
        Ok(DeliverReply { items })
    }

    /// The manifests a selection delivers, in its order, with each list
    /// replaced by its members, and each manifest once.
    fn expand(&self, selection: &[Digest]) -> Result<Vec<Manifest>, Fault> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut stack: Vec<Digest> = selection.iter().rev().cloned().collect();
        while let Some(digest) = stack.pop() {
            if !seen.insert(digest.clone()) {
                continue;
            }
            if seen.len() > methods::MAX_DELIVER {
                return Err(Fault::new(
                    Code::TooLarge,
                    format!(
                        "the selection and its lists name over {} manifests",
                        methods::MAX_DELIVER
                    ),
                ));
            }
            let m = self.published(&digest, &Asker::Anyone)?;
            if !(m.files().is_empty() && !m.deps().is_empty()) {
                out.push(m);
                continue;
            }
            let index = self.index();
            let mut members = Vec::with_capacity(m.deps().len());
            for dep in m.deps() {
                let member = index
                    .entry(dep.kind.as_str(), dep.name.as_str())
                    .and_then(|e| e.version(&dep.req))
                    .filter(|v| v.held_for.is_none())
                    .ok_or_else(|| {
                        not_found(format!(
                            "the list {} {} {} names {} {} {:?}, which is not published",
                            m.kind(),
                            m.name(),
                            m.version(),
                            dep.kind,
                            dep.name,
                            dep.req
                        ))
                    })?;
                members.push(member.digest.clone());
            }
            stack.extend(members.into_iter().rev());
        }
        Ok(out)
    }

    /// The published manifest whose digest is `digest`, if `reader` may read
    /// it. A blob that is not a
    /// manifest, or a manifest the index does not name as a version, is
    /// `not_found`; a stored blob that no longer hashes to its name is
    /// `digest_mismatch`.
    ///
    /// The digest is the caller's, so it may name any blob in the store, a
    /// mod of many GiB included. A blob over [`MAX_MANIFEST`] cannot be a
    /// manifest and is refused by its size, without being read.
    fn published(&self, digest: &Digest, reader: &Asker) -> Result<Manifest, Fault> {
        let none = || not_found(format!("no published manifest {digest}"));
        match self.store.size(digest).map_err(storage)? {
            Some(size) if size <= MAX_MANIFEST as u64 => {}
            _ => return Err(none()),
        }
        let bytes = match self.store.read(digest) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(none()),
            Err(e) => return Err(storage(e)),
        };
        let actual = Digest::sha256(&bytes);
        if actual != *digest {
            return Err(Fault::new(
                Code::DigestMismatch,
                format!("the store's blob {digest} hashes to {actual}"),
            ));
        }
        let m = Manifest::decode(&bytes).map_err(|_| none())?;
        let named = self
            .index()
            .entry(m.kind().as_str(), m.name().as_str())
            .and_then(|e| e.version(m.version().as_str()))
            .is_some_and(|v| v.digest == *digest && reader.reads(v.held_for.as_deref()));
        if !named || m.digest() != digest {
            return Err(none());
        }
        Ok(m)
    }

    /// Decides whether to accept an `open` made for `asker`, and how to run
    /// it if so.
    pub fn accept(
        self: &Arc<Self>,
        asker: &Asker,
        method: &str,
        args: Value,
    ) -> Result<Result<Opened, Fault>, AppError> {
        Ok(match method {
            methods::GET => self.accept_get(asker, args).map(Opened::Get),
            methods::PUT => self.accept_put(args).map(Opened::Put),
            other => return Err(AppError::NoSuchMethod(other.to_owned())),
        })
    }

    fn accept_get(&self, asker: &Asker, args: Value) -> Result<Get, Fault> {
        let args: GetArgs = parse(args, Code::BadName)?;
        if !self.held().readable(&args.digest, asker) {
            return Err(not_found(format!("blob {}", args.digest)));
        }
        let mut file = match File::open(self.store.path(&args.digest)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(not_found(format!("blob {}", args.digest)));
            }
            Err(e) => return Err(storage(e)),
        };
        let size = file.metadata().map_err(storage)?.len();
        let offset = args.offset.unwrap_or(0);
        if offset > size {
            return Err(Fault::new(
                Code::BadRange,
                format!("offset {offset} is past the end ({size} bytes)"),
            ));
        }
        file.seek(SeekFrom::Start(offset)).map_err(storage)?;
        Ok(Get { file })
    }

    fn accept_put(self: &Arc<Self>, args: Value) -> Result<Put, Fault> {
        let args: PutArgs = parse(args, Code::BadName)?;
        if args.size > self.settings.max_blob {
            return Err(Fault::new(
                Code::TooLarge,
                format!(
                    "{} bytes, over this depot's {} per blob",
                    args.size, self.settings.max_blob
                ),
            ));
        }
        Ok(Put {
            depot: self.clone(),
            digest: args.digest,
            size: args.size,
        })
    }
}

/// An accepted `open`.
pub enum Opened {
    /// A `get`, ready to stream.
    Get(Get),
    /// A `put`, ready to receive.
    Put(Put),
}

impl Opened {
    /// Runs the stream to its end.
    pub async fn run(self, io: Duplex) {
        // The stream is the outcome; a failure here is the peer's to see.
        let _ = match self {
            Opened::Get(g) => g.run(io).await,
            Opened::Put(p) => p.run(io).await,
        };
    }
}

/// A `get` that has been accepted: the blob open at the requested offset.
pub struct Get {
    file: File,
}

impl Get {
    async fn run(self, mut io: Duplex) -> io::Result<()> {
        let mut file = tokio::fs::File::from_std(self.file);
        let mut buf = vec![0u8; GET_CHUNK];
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            io.send.write_all(&buf[..n]).await?;
        }
        io.send.shutdown().await
    }
}

/// A `put` that has been accepted.
pub struct Put {
    depot: Arc<Depot>,
    digest: Digest,
    size: u64,
}

impl Put {
    async fn run(self, mut io: Duplex) -> io::Result<()> {
        let result = match self.depot.store.size(&self.digest) {
            // Already stored: say so at once and read nothing more.
            Ok(Some(_)) => PutResult::Stored { stored: false },
            Ok(None) => match self.receive(&mut io).await {
                Ok(()) => PutResult::Stored { stored: true },
                Err(fault) => fault.into(),
            },
            Err(e) => storage(e).into(),
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(&result, &mut bytes).map_err(io::Error::other)?;
        io.send.write_all(&bytes).await?;
        io.send.shutdown().await
    }

    /// Streams the upload into a temporary file while hashing it, then checks
    /// it and moves it into place. Whatever goes wrong, no partial blob is
    /// left under the digest's name.
    async fn receive(&self, io: &mut Duplex) -> Result<(), Fault> {
        let store = &self.depot.store;
        let (tmp, file) = store.temporary().map_err(storage)?;
        // Removes the file however this ends short of a commit: a fault, or
        // the stream's future dropped mid-upload when its connection went.
        let mut guard = TmpGuard(Some(tmp.clone()));
        let file = self.write(io, file).await?.into_std().await;
        let (depot, digest) = (self.depot.clone(), self.digest.clone());
        tokio::task::spawn_blocking(move || depot.store.commit(&tmp, file, &digest))
            .await
            .map_err(|e| Fault::new(Code::Storage, e.to_string()))?
            .map_err(storage)?;
        guard.0 = None;
        Ok(())
    }

    async fn write(&self, io: &mut Duplex, file: File) -> Result<tokio::fs::File, Fault> {
        let mut file = tokio::fs::File::from_std(file);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; methods::PUT_BUFFER];
        let mut got = 0u64;
        loop {
            let n = io
                .recv
                .read(&mut buf)
                .await
                .map_err(|e| Fault::new(Code::Storage, format!("reading the upload: {e}")))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > self.size {
                return Err(Fault::new(
                    Code::SizeMismatch,
                    format!("more than the {} bytes announced", self.size),
                ));
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).await.map_err(storage)?;
        }
        if got != self.size {
            return Err(Fault::new(
                Code::SizeMismatch,
                format!("{got} bytes, {} announced", self.size),
            ));
        }
        let actual = Digest::from_sha256(hasher.finalize().into());
        if actual != self.digest {
            return Err(Fault::new(
                Code::DigestMismatch,
                format!("the bytes hash to {actual}, not {}", self.digest),
            ));
        }
        file.flush().await.map_err(storage)?;
        Ok(file)
    }
}

/// Deletes an upload's temporary file when dropped, unless it was committed.
struct TmpGuard(Option<std::path::PathBuf>);

impl Drop for TmpGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The depot as a Kuri Link service.
#[derive(Debug, Clone)]
pub struct DepotService(pub Arc<Depot>);

impl Service for DepotService {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            let depot = self.0.clone();
            let (asker, method, args) = asked(&caller, method, args)?;
            // The index syncs its log on every change, and manifests are read
            // from disk: blocking work, kept off the async threads.
            tokio::task::spawn_blocking(move || depot.call(&asker, &method, args))
                .await
                .map_err(|e| {
                    AppError::Failed(Fault::new(Code::Storage, e.to_string()).to_string())
                })??
                .map_err(|f| AppError::Failed(f.to_string()))
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            let depot = self.0.clone();
            let (asker, method, args) = asked(&caller, method, args)?;
            let opened = tokio::task::spawn_blocking(move || depot.accept(&asker, &method, args))
                .await
                .map_err(|e| {
                    AppError::Failed(Fault::new(Code::Storage, e.to_string()).to_string())
                })??
                .map_err(|f| AppError::Failed(f.to_string()))?;
            let run: OpenHandler = Box::new(move |io| Box::pin(opened.run(io)));
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        methods::CALLS
            .iter()
            .chain(methods::OPENS.iter())
            .map(|m| (*m).to_owned())
            .collect()
    }
}

/// Who a request is for, and what it asks. A facade's says both itself
/// ([`methods::ON_BEHALF`]); one from a peer that is not this depot's facade
/// is answered, but as for [`Asker::Anyone`], since anyone can claim to ask
/// for an owner.
fn asked(caller: &Caller, method: String, args: Value) -> Result<(Asker, String, Value), AppError> {
    if method != methods::ON_BEHALF {
        return Ok((Asker::of(caller), method, args));
    }
    let on: OnBehalf = kuri_pub::args::read(args)
        .map_err(|e| AppError::BadArgs(format!("{}: {e}", methods::ON_BEHALF)))?;
    let asker = if asker::is_facade(caller) {
        Asker::of(&Caller {
            origin: caller.origin,
            claims: on.claims,
        })
    } else {
        Asker::Anyone
    };
    Ok((asker, on.method, on.args))
}

/// The versions of `entry` that `asker` may read.
fn readable<'a>(asker: &Asker, entry: &'a Entry) -> impl Iterator<Item = &'a VersionRec> {
    entry
        .versions
        .iter()
        .filter(|v| asker.reads(v.held_for.as_deref()))
}

fn versions_in(index: &Index) -> impl Iterator<Item = &VersionRec> {
    index
        .kinds()
        .values()
        .flat_map(|names| names.values())
        .flat_map(|entry| &entry.versions)
}

/// The manifests of the versions everyone may read.
fn open_versions(index: &Index) -> Vec<Digest> {
    versions_in(index)
        .filter(|v| v.held_for.is_none())
        .map(|v| v.digest.clone())
        .collect()
}

/// The version is a candidate's already. Its digest is not said, as
/// [`methods::conflict`] would say it.
fn taken(version: &str) -> Fault {
    Fault::new(
        Code::Conflict,
        format!("{version} is a candidate's already"),
    )
}

/// Reads a request's arguments. A refusal from a checked type keeps its own
/// code (`unsupported_alg` for a digest, `bad_name` for a name); any other
/// shape problem is `otherwise`.
fn parse<T: Args>(args: Value, otherwise: Code) -> Result<T, Fault> {
    kuri_pub::args::read(args).map_err(|e| {
        let message = e.to_string();
        // The fault a checked type raised is the first code in the text; a
        // later one can only be part of its detail, such as a digest
        // algorithm spelt like a code.
        kuri_pub::fault::CODES
            .iter()
            .filter_map(|code| message.find(&format!("{}: ", code.as_str())))
            .min()
            .map(|at| Fault::parse(message[at..].trim_end_matches(['"', ')'])))
            .unwrap_or_else(|| Fault::new(otherwise, message))
    })
}

/// A paging cursor is text the depot only compares; it still may not be
/// longer than anything it could name.
fn cursor(after: Option<&str>, max: usize) -> Result<(), Fault> {
    match after {
        Some(a) if a.len() > max => Err(Fault::new(
            Code::BadName,
            format!("cursor of {} bytes, over {max}", a.len()),
        )),
        _ => Ok(()),
    }
}

/// The first [`MISSING_SHOWN`] of `items`, joined, and how many more: a
/// fault's detail is for people, and a manifest can name thousands of files.
fn bounded(items: &[String]) -> String {
    let shown = items.len().min(MISSING_SHOWN);
    let more = items.len() - shown;
    let mut out = items[..shown].join(", ");
    if more > 0 {
        out.push_str(&format!(", and {more} more"));
    }
    out
}

fn encode<T: Serialize>(t: T) -> Result<Value, Fault> {
    Value::serialized(&t).map_err(|e| Fault::new(Code::Storage, format!("encoding a reply: {e}")))
}

fn not_found(what: impl Into<String>) -> Fault {
    Fault::new(Code::NotFound, what)
}

fn storage(e: io::Error) -> Fault {
    Fault::new(Code::Storage, e.to_string())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use kuri_pub::{Kind, ManifestBuilder, Name, Version};

    use super::*;

    /// Whether `run` waits for `held` to be let go; and that it ends then.
    fn waits<G>(held: G, run: impl FnOnce() + Send + 'static) -> bool {
        let (done, ended) = mpsc::channel();
        let run = std::thread::spawn(move || {
            run();
            let _ = done.send(());
        });
        let waited = ended.recv_timeout(Duration::from_millis(500)).is_err();
        drop(held);
        run.join().unwrap();
        waited
    }

    /// None of the blobs named need be there: each is asked for only once
    /// its turn has come.
    #[test]
    fn blobs_are_not_removed_while_a_version_is_recorded_nor_the_other_way() {
        let dir = tempfile::tempdir().unwrap();
        let depot = Arc::new(Depot::open(dir.path(), Settings::default()).unwrap());
        let ask = |asker: Asker, method: &'static str, args: Value| {
            let depot = depot.clone();
            move || drop(depot.call(&asker, method, args))
        };
        let forget = ForgetArgs {
            person: "bo".into(),
            number: 1,
        };
        let forget = Value::serialized(&forget).unwrap();
        assert!(waits(depot.recording(), ask(Asker::Setup, FORGET, forget)));

        let names = (Kind::new("app"), Name::new("x"), Version::new("1"));
        let (kind, name, version) = (names.0.unwrap(), names.1.unwrap(), names.2.unwrap());
        let some = Digest::sha256(b"");
        let origin = Origin::Patch {
            base: some.clone(),
            patch: some.clone(),
            source: some.clone(),
        };
        let manifest = ManifestBuilder::new(&kind, &name, &version)
            .file("a", &some, 0)
            .origin(&origin)
            .build()
            .unwrap();
        let publish = PublishArgs {
            manifest: manifest.value().clone(),
        };
        let offer = OfferArgs {
            manifest: publish.manifest.clone(),
            person: "bo".into(),
            told: None,
        };
        for (method, args) in [
            (methods::PUBLISH, Value::serialized(&publish)),
            (methods::OFFER, Value::serialized(&offer)),
        ] {
            let alone = depot.recording.write().unwrap();
            assert!(
                waits(alone, ask(Asker::Builder, method, args.unwrap())),
                "{method}"
            );
        }
    }
}
