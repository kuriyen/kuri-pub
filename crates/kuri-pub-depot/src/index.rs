//! The index: which versions exist and where each channel points.
//!
//! ```text
//! <store>/index/log        append-only records, each synced before it counts
//! <store>/index/snapshot   every record the log held when it was compacted
//! ```
//!
//! A record is a version published, a channel moved or a person forgotten.
//! Each one in the log is
//! framed as a 4-byte little-endian length, a 4-byte CRC-32 of the payload,
//! and the payload, a CBOR map. An append is synced before the request that
//! made it is answered, so an answer the client saw survives a crash.
//!
//! On start the index loads the snapshot, replays the log over it, and cuts
//! off a torn last record: a bad frame (short, a failed checksum, a length no
//! record can have) that reaches the end of the file, as a crash in the middle
//! of an append leaves. A bad frame with more data after it is not a torn
//! write but damage, and the records after it were answered: the index then
//! refuses to open and names the offset, for a person to look at. An append
//! that fails is cut back off the log before the error is returned, so the
//! next record never lands behind it; if it cannot be cut back, the index
//! refuses every later write until the depot restarts. Replaying the log over
//! the snapshot it went into changes nothing, so a crash between writing that
//! and emptying the log loses nothing either. The state lives in memory: it holds names and
//! digests, not content, but for a person's words about a candidate. Those
//! go when it is kept, or when its person is forgotten, and the log is
//! compacted then, so that no file has them either.
//!
//! The snapshot is written to a temporary file, synced, and renamed over the
//! old one; only then is the log emptied.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kuri_pub::Digest;
use kuri_pub::told::Told;
use serde::{Deserialize, Serialize};

use crate::store::sync_dir;

/// The log is compacted into the snapshot once it holds this many records.
pub const COMPACT_AFTER: usize = 4096;

/// The largest record a log may hold. Names are short; anything larger is a
/// damaged frame, not a record.
const MAX_RECORD: u32 = 64 * 1024;

/// One change to the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Record {
    /// A version was recorded.
    Publish {
        /// Its kind.
        kind: String,
        /// Its name.
        name: String,
        /// Its version.
        version: String,
        /// Its manifest's digest.
        digest: Digest,
        /// When, in milliseconds since the Unix epoch.
        published: u64,
    },
    /// A candidate was recorded: a version held for one person until a
    /// channel points at it. A record of its own, not a mark on `Publish`:
    /// a depot from before candidates would pass over the mark and show the
    /// version to everyone, and this one it does not read at all.
    Offer {
        /// Its kind.
        kind: String,
        /// Its name.
        name: String,
        /// Its version.
        version: String,
        /// Its manifest's digest.
        digest: Digest,
        /// When, in milliseconds since the Unix epoch.
        published: u64,
        /// Whom it was made for.
        person: String,
        /// What they had told their assistant for it. Of a candidate only:
        /// it is dropped with the hold.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        told: Option<Told>,
    },
    /// A channel moved. A candidate it points at is one no longer.
    Channel {
        /// The kind.
        kind: String,
        /// The name.
        name: String,
        /// The channel.
        channel: String,
        /// Where it points now.
        version: String,
        /// Its position after the move.
        seq: u64,
    },
    /// A person no longer has pub: what is held for them is a version no
    /// more.
    Forget {
        /// Who.
        person: String,
        /// The number of the change that took pub from them.
        number: u64,
        /// The manifests of candidates that went before, whose blobs are not
        /// yet known to be off the disk. In a snapshot alone: in the log,
        /// the records before this one say which went.
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        left: BTreeSet<Digest>,
    },
    /// The blobs that were left of a person forgotten are off the disk.
    Removed {
        /// Who.
        person: String,
    },
}

/// One version of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRec {
    /// The version.
    pub version: String,
    /// Its manifest's digest.
    pub digest: Digest,
    /// When the depot recorded it.
    pub published: u64,
    /// Whom it is held for, while it is a candidate.
    pub held_for: Option<String>,
    /// What they had told their assistant for it, while it is one.
    pub told: Option<Told>,
}

/// Where a channel points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRec {
    /// The version.
    pub version: String,
    /// How many times it has moved.
    pub seq: u64,
}

/// Everything known about one name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its versions in the order they were published.
    pub versions: Vec<VersionRec>,
    by_version: HashMap<String, usize>,
    /// Its channels.
    pub channels: BTreeMap<String, ChannelRec>,
}

impl Entry {
    /// The position of `version` in [`Entry::versions`].
    pub fn position(&self, version: &str) -> Option<usize> {
        self.by_version.get(version).copied()
    }

    /// The record of `version`.
    pub fn version(&self, version: &str) -> Option<&VersionRec> {
        self.position(version).map(|i| &self.versions[i])
    }

    /// Drops the candidates held for `person`, and adds the digests of their
    /// manifests to `gone`.
    fn drop_held_for(&mut self, person: &str, gone: &mut BTreeSet<Digest>) {
        let theirs = |v: &mut VersionRec| v.held_for.as_deref() == Some(person);
        let before = self.versions.len();
        gone.extend(self.versions.extract_if(.., theirs).map(|v| v.digest));
        if self.versions.len() == before {
            return;
        }
        let positions = self.versions.iter().enumerate();
        self.by_version = positions.map(|(i, v)| (v.version.clone(), i)).collect();
    }
}

/// The versions and channels: kind → name → entry, each level in bytewise
/// order.
pub type Kinds = BTreeMap<String, BTreeMap<String, Entry>>;

/// What is known of a person who was forgotten.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// The number of the newest change that took pub from them.
    pub number: u64,
    /// The manifests of the candidates that went, until their blobs are off
    /// the disk ([`Record::Removed`]).
    pub left: BTreeSet<Digest>,
}

/// What the records come to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct State {
    kinds: Kinds,
    /// By the person's name.
    forgotten: BTreeMap<String, Forgotten>,
}

/// The index of one store.
#[derive(Debug)]
pub struct Index {
    dir: PathBuf,
    log: File,
    /// The log's length after its last whole record.
    len: u64,
    in_log: usize,
    state: State,
    /// Why writes are refused, once an append could not be cut back.
    broken: Option<String>,
    /// Whether a file still has a person's words about a candidate that was
    /// kept since, or went with them.
    to_forget: bool,
    #[cfg(test)]
    fail: Fail,
}

/// Failures a test injects into the log's I/O.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
struct Fail {
    /// The write stops halfway.
    write: bool,
    /// The write lands, the sync fails.
    sync: bool,
    /// Cutting the log back fails.
    cut: bool,
}

impl Index {
    /// Opens the index in `dir`, creating it if it is new.
    pub fn open(dir: &Path) -> io::Result<Index> {
        fs::create_dir_all(dir)?;
        let mut state = State::default();
        match fs::read(dir.join("snapshot")) {
            Ok(bytes) => {
                let records: Vec<Record> =
                    ciborium::from_reader(bytes.as_slice()).map_err(|e| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("snapshot: {e}"))
                    })?;
                for r in &records {
                    apply(&mut state, r);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let log_path = dir.join("log");
        let mut log = File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(&log_path)?;
        let file_len = log.metadata()?.len();
        let (records, good) = read_log(&mut log, file_len)?;
        if good < file_len {
            // A torn last record: the append it belonged to was never
            // answered, so dropping it loses nothing a client was told.
            log.set_len(good)?;
            log.sync_all()?;
        }
        for r in &records {
            apply(&mut state, r);
        }
        sync_dir(dir)?;
        let mut index = Index {
            dir: dir.to_owned(),
            log,
            len: good,
            in_log: records.len(),
            state,
            broken: None,
            to_forget: false,
            #[cfg(test)]
            fail: Fail::default(),
        };
        if index.in_log > 0 {
            index.compact()?;
        }
        Ok(index)
    }

    /// The versions and channels.
    pub fn kinds(&self) -> &Kinds {
        &self.state.kinds
    }

    /// Everyone who was forgotten, by name.
    pub fn forgotten(&self) -> &BTreeMap<String, Forgotten> {
        &self.state.forgotten
    }

    /// The entry of `(kind, name)`.
    pub fn entry(&self, kind: &str, name: &str) -> Option<&Entry> {
        self.state.kinds.get(kind).and_then(|names| names.get(name))
    }

    /// Records `record`: appends it to the log, syncs it, then applies it.
    ///
    /// On failure nothing is applied, and the log is cut back to where it
    /// was, so the next append does not land behind a partial or unsynced
    /// frame. If that fails too, this and every later append is refused.
    pub fn append(&mut self, record: Record) -> io::Result<()> {
        if let Some(why) = &self.broken {
            return Err(io::Error::other(format!(
                "the index refuses writes until the depot restarts: {why}"
            )));
        }
        let frame = frame(&record)?;
        if let Err(e) = self.write_frame(&frame) {
            if let Err(cut) = self.cut_back() {
                self.broken = Some(format!(
                    "an append failed ({e}) and could not be cut back off the log ({cut})"
                ));
            }
            return Err(e);
        }
        self.len += frame.len() as u64;
        self.to_forget |= self.forgets(&record);
        apply(&mut self.state, &record);
        self.in_log += 1;
        if self.in_log >= COMPACT_AFTER {
            self.compact()?;
        }
        self.settle()
    }

    /// Compacts, if a file still has words that are to be in none. An
    /// [`Index::append`] does so itself; if that failed, it is still to do,
    /// though what was appended counts.
    pub fn settle(&mut self) -> io::Result<()> {
        if self.to_forget {
            self.compact()?;
        }
        Ok(())
    }

    /// Whether `record` keeps a candidate that has a person's words, or
    /// drops one, so that they are to be on no disk any more.
    fn forgets(&self, record: &Record) -> bool {
        match record {
            Record::Channel {
                kind,
                name,
                version,
                ..
            } => {
                let kept = self.entry(kind, name).and_then(|e| e.version(version));
                kept.is_some_and(|v| v.told.is_some())
            }
            Record::Forget { person, .. } => {
                let names = self.state.kinds.values().flat_map(|names| names.values());
                names
                    .flat_map(|entry| &entry.versions)
                    .any(|v| v.held_for.as_ref() == Some(person))
            }
            _ => false,
        }
    }

    fn write_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if self.fail.write {
            self.log.write_all(&frame[..frame.len() / 2])?;
            return Err(io::Error::other("injected: the write stopped halfway"));
        }
        self.log.write_all(frame)?;
        #[cfg(test)]
        if self.fail.sync {
            return Err(io::Error::other("injected: the sync failed"));
        }
        self.log.sync_data()
    }

    /// Cuts the log back to its last whole record.
    fn cut_back(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if self.fail.cut {
            return Err(io::Error::other("injected: the cut failed"));
        }
        self.log.set_len(self.len)?;
        self.log.sync_all()
    }

    /// Writes the state as the snapshot and empties the log.
    pub fn compact(&mut self) -> io::Result<()> {
        // Whoever was forgotten comes first: what is held for them now was
        // offered since.
        let forgotten = self.state.forgotten.iter();
        let mut records: Vec<Record> = forgotten
            .map(|(person, f)| Record::Forget {
                person: person.clone(),
                number: f.number,
                left: f.left.clone(),
            })
            .collect();
        for (kind, names) in &self.state.kinds {
            for (name, entry) in names {
                for v in &entry.versions {
                    let (kind, name) = (kind.clone(), name.clone());
                    let (version, digest) = (v.version.clone(), v.digest.clone());
                    records.push(match v.held_for.clone() {
                        None => Record::Publish {
                            kind,
                            name,
                            version,
                            digest,
                            published: v.published,
                        },
                        Some(person) => Record::Offer {
                            kind,
                            name,
                            version,
                            digest,
                            published: v.published,
                            person,
                            told: v.told.clone(),
                        },
                    });
                }
                for (channel, c) in &entry.channels {
                    records.push(Record::Channel {
                        kind: kind.clone(),
                        name: name.clone(),
                        channel: channel.clone(),
                        version: c.version.clone(),
                        seq: c.seq,
                    });
                }
            }
        }
        let tmp = self.dir.join("snapshot.tmp");
        let mut file = File::create(&tmp)?;
        ciborium::into_writer(&records, &mut file)
            .map_err(|e| io::Error::other(format!("encoding the snapshot: {e}")))?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, self.dir.join("snapshot"))?;
        sync_dir(&self.dir)?;
        // Only now is the log's content in the snapshot; a crash before this
        // line replays it over the snapshot, which changes nothing.
        self.log.set_len(0)?;
        self.log.sync_all()?;
        self.len = 0;
        self.in_log = 0;
        self.to_forget = false;
        Ok(())
    }
}

/// Applies `record` to `state`. Applying a log again to what it came to
/// changes nothing.
fn apply(state: &mut State, record: &Record) {
    let kinds = &mut state.kinds;
    match record {
        Record::Publish {
            kind,
            name,
            version,
            digest,
            published,
        } => {
            let version = VersionRec {
                version: version.clone(),
                digest: digest.clone(),
                published: *published,
                held_for: None,
                told: None,
            };
            add(kinds, kind, name, version);
        }
        Record::Offer {
            kind,
            name,
            version,
            digest,
            published,
            person,
            told,
        } => {
            let version = VersionRec {
                version: version.clone(),
                digest: digest.clone(),
                published: *published,
                held_for: Some(person.clone()),
                told: told.clone(),
            };
            add(kinds, kind, name, version);
        }
        Record::Channel {
            kind,
            name,
            channel,
            version,
            seq,
        } => {
            let entry = kinds
                .entry(kind.clone())
                .or_default()
                .entry(name.clone())
                .or_default();
            // Whatever the position: once a channel has pointed at it, it
            // was kept, and stays so when the channel moves on.
            if let Some(at) = entry.position(version) {
                entry.versions[at].held_for = None;
                entry.versions[at].told = None;
            }
            let current = entry.channels.get(channel).map_or(0, |c| c.seq);
            if *seq > current {
                entry.channels.insert(
                    channel.clone(),
                    ChannelRec {
                        version: version.clone(),
                        seq: *seq,
                    },
                );
            }
        }
        Record::Forget {
            person,
            number,
            left,
        } => {
            let forgotten = state.forgotten.entry(person.clone()).or_default();
            forgotten.number = *number;
            forgotten.left.extend(left.iter().cloned());
            for entry in kinds.values_mut().flat_map(|names| names.values_mut()) {
                entry.drop_held_for(person, &mut forgotten.left);
            }
        }
        Record::Removed { person } => {
            if let Some(forgotten) = state.forgotten.get_mut(person) {
                forgotten.left.clear();
            }
        }
    }
}

/// `record` as the log holds it: its length, its checksum, and it.
fn frame(record: &Record) -> io::Result<Vec<u8>> {
    let mut payload = Vec::new();
    ciborium::into_writer(record, &mut payload)
        .map_err(|e| io::Error::other(format!("encoding a record: {e}")))?;
    // A longer one would be read back as damage, and close the index.
    if payload.len() > MAX_RECORD as usize {
        return Err(io::Error::other(format!(
            "a record of {} bytes, over the cap of {MAX_RECORD}",
            payload.len()
        )));
    }
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Adds a version, unless the name has it: what it is by now, kept or not,
/// is then for the records after the first to say.
fn add(kinds: &mut Kinds, kind: &str, name: &str, version: VersionRec) {
    let entry = kinds
        .entry(kind.to_owned())
        .or_default()
        .entry(name.to_owned())
        .or_default();
    if entry.by_version.contains_key(&version.version) {
        return;
    }
    entry
        .by_version
        .insert(version.version.clone(), entry.versions.len());
    entry.versions.push(version);
}

/// Reads the log's records, and the length of the part that holds whole,
/// intact ones. A bad frame that reaches the end of the file is a torn write
/// and ends the log there; one with data after it is damage, and an error.
fn read_log(log: &mut File, file_len: u64) -> io::Result<(Vec<Record>, u64)> {
    log.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::new(&*log);
    let mut records = Vec::new();
    let mut good = 0u64;
    loop {
        let mut head = [0u8; 8];
        if !read_full(&mut reader, &mut head)? {
            break;
        }
        let len = u32::from_le_bytes(head[..4].try_into().unwrap());
        let crc = u32::from_le_bytes(head[4..].try_into().unwrap());
        let end = good + 8 + u64::from(len);
        let whole = len <= MAX_RECORD && end <= file_len;
        let record = if whole {
            let mut payload = vec![0u8; len as usize];
            if !read_full(&mut reader, &mut payload)? {
                break;
            }
            (crc32fast::hash(&payload) == crc)
                .then(|| ciborium::from_reader::<Record, _>(payload.as_slice()).ok())
                .flatten()
        } else {
            None
        };
        match record {
            Some(record) => {
                records.push(record);
                good = end;
            }
            // Torn: the bad frame runs to the end of the file, or past it.
            None if end >= file_len => break,
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "the index log is damaged at byte {good} of {file_len}: a bad record \
                         with whole records after it, so not a torn write; those records \
                         were answered and are not dropped. Move the log aside to start \
                         without them."
                    ),
                ));
            }
        }
    }
    Ok((records, good))
}

/// Fills `buf`, or returns `false` at the end of the file, whole or partway.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut at = 0;
    while at < buf.len() {
        match r.read(&mut buf[at..])? {
            0 => return Ok(false),
            n => at += n,
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn publish(name: &str, version: &str) -> Record {
        Record::Publish {
            kind: "app".into(),
            name: name.into(),
            version: version.into(),
            digest: Digest::sha256(version.as_bytes()),
            published: 1,
        }
    }

    fn channel(version: &str, seq: u64) -> Record {
        Record::Channel {
            kind: "app".into(),
            name: "x".into(),
            channel: "stable".into(),
            version: version.into(),
            seq,
        }
    }

    #[test]
    fn records_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(publish("x", "2")).unwrap();
        index.append(channel("2", 1)).unwrap();
        let before = index.kinds().clone();
        drop(index);
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.kinds(), &before);
        let e = index.entry("app", "x").unwrap();
        assert_eq!(e.versions.len(), 2);
        assert_eq!(e.position("2"), Some(1));
        assert_eq!(e.channels["stable"].seq, 1);
    }

    fn told(what: &str) -> Told {
        Told {
            text: format!("words for {what}"),
            at: 1,
            cut: false,
        }
    }

    #[test]
    fn a_candidate_is_held_until_a_channel_points_at_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        let offer = |version: &str| offer(version, "bo");
        let held = |index: &Index| -> Vec<Option<String>> {
            let e = index.entry("app", "x").unwrap();
            for v in &e.versions {
                // Bo's words go where the hold goes.
                let words = v.held_for.as_ref().map(|_| told(&v.version));
                assert_eq!(v.told, words);
            }
            e.versions.iter().map(|v| v.held_for.clone()).collect()
        };
        let bo = || Some("bo".to_owned());
        index.append(publish("x", "1")).unwrap();
        index.append(offer("1+p1")).unwrap();
        index.append(offer("1+p2")).unwrap();
        assert_eq!(held(&index), [None, bo(), bo()]);
        // From the log, then from the snapshot opening made of it.
        for _ in 0..2 {
            drop(index);
            index = Index::open(dir.path()).unwrap();
            assert_eq!(held(&index), [None, bo(), bo()]);
        }
        // Kept, and still kept once the channel has moved back.
        let mut log = [offer("1+p1"), offer("1+p2"), channel("1+p1", 1)]
            .map(|record| frame(&record).unwrap())
            .concat();
        index.append(channel("1+p1", 1)).unwrap();
        // And what was said for it is in no file any more.
        assert!(holds(dir.path(), "1+p2") && !holds(dir.path(), "1+p1"));
        index.append(channel("1", 2)).unwrap();
        log.extend(frame(&channel("1", 2)).unwrap());
        assert_eq!(held(&index), [None, None, bo()]);
        for _ in 0..2 {
            drop(index);
            index = Index::open(dir.path()).unwrap();
            assert_eq!(held(&index), [None, None, bo()]);
        }
        // A crash after the snapshot and before the log was emptied replays
        // the log over it, the offer included.
        drop(index);
        fs::write(dir.path().join("log"), &log).unwrap();
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(held(&index), [None, None, bo()]);
    }

    fn offer(version: &str, person: &str) -> Record {
        Record::Offer {
            kind: "app".into(),
            name: "x".into(),
            version: version.into(),
            digest: Digest::sha256(version.as_bytes()),
            published: 1,
            person: person.into(),
            told: Some(told(version)),
        }
    }

    fn forget(person: &str, number: u64) -> Record {
        Record::Forget {
            person: person.into(),
            number,
            left: BTreeSet::new(),
        }
    }

    fn on_disk(dir: &Path) -> Vec<u8> {
        let files = fs::read_dir(dir).unwrap();
        let files = files.map(|file| fs::read(file.unwrap().path()).unwrap());
        files.collect::<Vec<_>>().concat()
    }

    fn holds(dir: &Path, version: &str) -> bool {
        let words = told(version).text;
        on_disk(dir)
            .windows(words.len())
            .any(|w| w == words.as_bytes())
    }

    #[test]
    fn what_is_held_for_a_person_goes_with_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        let records = [
            publish("x", "1"),
            offer("1+p1", "bo"),
            offer("1+p2", "cy"),
            offer("1+p3", "bo"),
            channel("1+p3", 1),
            forget("bo", 5),
        ];
        let log = records.each_ref().map(|r| frame(r).unwrap()).concat();
        for record in records {
            index.append(record).unwrap();
        }
        let as_it_is = |index: &Index| {
            // One that was kept is everyone's, and stays.
            assert_eq!(versions(index), ["1", "1+p2", "1+p3"]);
            let e = index.entry("app", "x").unwrap();
            assert_eq!(e.position("1+p1"), None);
            assert_eq!(e.version("1+p3").unwrap().version, "1+p3");
            let bo = &index.forgotten()["bo"];
            assert_eq!(bo.number, 5);
            assert_eq!(bo.left, [Digest::sha256(b"1+p1")].into());
            assert!(!index.forgotten().contains_key("cy"));
        };
        as_it_is(&index);
        assert!(holds(dir.path(), "1+p2") && !holds(dir.path(), "1+p1"));
        for _ in 0..2 {
            drop(index);
            index = Index::open(dir.path()).unwrap();
            as_it_is(&index);
        }
        // A crash after the snapshot and before the log was emptied.
        drop(index);
        fs::write(dir.path().join("log"), &log).unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        as_it_is(&index);

        // What is offered to them later is theirs, whatever came before.
        index.append(offer("1+p4", "bo")).unwrap();
        let removed = Record::Removed {
            person: "bo".into(),
        };
        index.append(removed).unwrap();
        for _ in 0..3 {
            assert_eq!(versions(&index), ["1", "1+p2", "1+p3", "1+p4"]);
            let bo = &index.forgotten()["bo"];
            assert_eq!((bo.number, bo.left.len()), (5, 0));
            drop(index);
            index = Index::open(dir.path()).unwrap();
        }
    }

    #[test]
    fn words_that_a_snapshot_could_not_let_go_are_let_go_later() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(offer("1+p1", "bo")).unwrap();
        // A folder where the next snapshot is written.
        let tmp = dir.path().join("snapshot.tmp");
        fs::create_dir(&tmp).unwrap();
        index.append(forget("bo", 5)).unwrap_err();
        assert_eq!(versions(&index), ["1"]);
        index.settle().unwrap_err();
        fs::remove_dir(&tmp).unwrap();
        assert!(holds(dir.path(), "1+p1"));
        index.settle().unwrap();
        assert!(!holds(dir.path(), "1+p1"));
        assert_eq!(index.forgotten()["bo"].left.len(), 1);
    }

    #[test]
    fn a_torn_last_record_is_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        // Open compacts an empty log to nothing; append two records after.
        index.append(publish("x", "1")).unwrap();
        index.append(publish("x", "2")).unwrap();
        drop(index);
        let log = dir.path().join("log");
        let len = fs::metadata(&log).unwrap().len();
        for cut in [1u64, 5, 9] {
            let copy = tempfile::tempdir().unwrap();
            fs::copy(&log, copy.path().join("log")).unwrap();
            let f = File::options()
                .write(true)
                .open(copy.path().join("log"))
                .unwrap();
            f.set_len(len - cut).unwrap();
            drop(f);
            let index = Index::open(copy.path()).unwrap();
            let e = index.entry("app", "x").unwrap();
            assert_eq!(e.versions.len(), 1, "cut {cut}");
            assert_eq!(e.versions[0].version, "1");
        }
    }

    #[test]
    fn a_damaged_record_ends_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(publish("x", "2")).unwrap();
        drop(index);
        let log = dir.path().join("log");
        let mut bytes = fs::read(&log).unwrap();
        // The last byte is `published: 1`; as 2 the record still decodes, so
        // only the checksum tells it was damaged.
        let last = bytes.len() - 1;
        assert_eq!(bytes[last], 1);
        bytes[last] = 2;
        fs::write(&log, &bytes).unwrap();
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.entry("app", "x").unwrap().versions.len(), 1);
    }

    #[test]
    fn damage_before_whole_records_refuses_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(publish("x", "2")).unwrap();
        drop(index);
        let log = dir.path().join("log");
        let mut bytes = fs::read(&log).unwrap();
        bytes[8] ^= 0x01;
        fs::write(&log, &bytes).unwrap();
        let e = Index::open(dir.path()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(e.to_string().contains("at byte 0 of"), "{e}");
        // Nothing was cut.
        assert_eq!(fs::read(&log).unwrap(), bytes);
    }

    fn versions(index: &Index) -> Vec<String> {
        index
            .entry("app", "x")
            .unwrap()
            .versions
            .iter()
            .map(|v| v.version.clone())
            .collect()
    }

    #[test]
    fn a_write_that_stops_halfway_is_cut_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.fail.write = true;
        index.append(publish("x", "2")).unwrap_err();
        index.fail.write = false;
        assert_eq!(versions(&index), ["1"]);
        index.append(publish("x", "3")).unwrap();
        drop(index);
        assert_eq!(versions(&Index::open(dir.path()).unwrap()), ["1", "3"]);
    }

    #[test]
    fn a_failed_sync_is_cut_back() {
        // The failed move and the next one carry the same position; only the
        // one the client was told succeeded may survive a restart.
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(channel("1", 1)).unwrap();
        index.fail.sync = true;
        index.append(channel("2", 2)).unwrap_err();
        index.fail.sync = false;
        assert_eq!(index.entry("app", "x").unwrap().channels["stable"].seq, 1);
        index.append(channel("3", 2)).unwrap();
        drop(index);
        let index = Index::open(dir.path()).unwrap();
        let c = &index.entry("app", "x").unwrap().channels["stable"];
        assert_eq!((c.version.as_str(), c.seq), ("3", 2));
    }

    #[test]
    fn an_append_that_cannot_be_cut_back_stops_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.fail.write = true;
        index.fail.cut = true;
        index.append(publish("x", "2")).unwrap_err();
        index.fail = Fail::default();
        let e = index.append(publish("x", "3")).unwrap_err();
        assert!(e.to_string().contains("refuses writes"), "{e}");
        // What was answered before is still there after a restart, which cuts
        // the partial frame off as a torn tail.
        drop(index);
        assert_eq!(versions(&Index::open(dir.path()).unwrap()), ["1"]);
    }

    #[test]
    fn a_log_that_is_only_a_torn_record_still_takes_appends() {
        // Nothing whole to replay, so no compaction empties the log: the torn
        // bytes have to be cut, or every later append lands behind them.
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("log"), [9, 0, 0, 0, 1]).unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        drop(index);
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.entry("app", "x").unwrap().versions.len(), 1);
    }

    #[test]
    fn a_record_over_the_limit_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        let long = publish(&"y".repeat(MAX_RECORD as usize), "1");
        let e = index.append(long).unwrap_err();
        assert!(e.to_string().contains("over the cap"), "{e}");
        assert!(index.kinds().is_empty());
        index.append(publish("x", "1")).unwrap();
        drop(index);
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.kinds()["app"].len(), 1);
    }

    #[test]
    fn a_record_over_the_limit_is_not_read() {
        // Whole and with a good checksum, but longer than any record can be:
        // a damaged length, so the log ends before it.
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        drop(index);
        let mut payload = Vec::new();
        ciborium::into_writer(
            &publish(&"y".repeat(MAX_RECORD as usize), "1"),
            &mut payload,
        )
        .unwrap();
        let mut bytes = fs::read(dir.path().join("log")).unwrap();
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        fs::write(dir.path().join("log"), &bytes).unwrap();
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.kinds()["app"].len(), 1);
    }

    #[test]
    fn compaction_keeps_everything_and_empties_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        for v in 0..10 {
            index.append(publish("x", &v.to_string())).unwrap();
        }
        index.append(channel("3", 1)).unwrap();
        index.append(channel("7", 2)).unwrap();
        let before = index.kinds().clone();
        index.compact().unwrap();
        assert_eq!(fs::metadata(dir.path().join("log")).unwrap().len(), 0);
        drop(index);
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.kinds(), &before);
        let e = index.entry("app", "x").unwrap();
        let order: Vec<_> = e.versions.iter().map(|v| v.version.as_str()).collect();
        assert_eq!(order, ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]);
    }

    #[test]
    fn a_log_replayed_over_its_snapshot_changes_nothing() {
        // As after a crash between renaming the snapshot and emptying the log.
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        index.append(publish("x", "1")).unwrap();
        index.append(channel("1", 1)).unwrap();
        let log = fs::read(dir.path().join("log")).unwrap();
        index.compact().unwrap();
        let before = index.kinds().clone();
        drop(index);
        fs::write(dir.path().join("log"), &log).unwrap();
        let index = Index::open(dir.path()).unwrap();
        assert_eq!(index.kinds(), &before);
    }

    #[test]
    fn the_log_compacts_itself_when_long() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = Index::open(dir.path()).unwrap();
        for v in 0..COMPACT_AFTER {
            index.append(publish("x", &v.to_string())).unwrap();
        }
        assert_eq!(fs::metadata(dir.path().join("log")).unwrap().len(), 0);
        assert!(dir.path().join("snapshot").exists());
    }

    #[test]
    fn an_older_channel_record_does_not_win() {
        let mut state = State::default();
        apply(&mut state, &channel("2", 2));
        apply(&mut state, &channel("1", 1));
        assert_eq!(state.kinds["app"]["x"].channels["stable"].version, "2");
    }
}
