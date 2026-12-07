//! One conversation's work (builder.md): the base's source unpacked twice,
//! once to diff against and once for the agent to change, and an attempt
//! for each thing the person says, ending in a candidate or a reason it
//! failed.
//!
//! An attempt runs in this order, and the order is what keeps the machine's
//! files out of the source blob (`kuri_pub::tree`):
//! 1. The agent changes `work/`, and returns only when every process it
//!    started has exited.
//! 2. `work/` is packed: the candidate's source tree.
//! 3. That tree is unpacked into a fresh `build/`, and the recipe read from
//!    there; the build and the test run there, so what they write never
//!    reaches `work/`, and the next attempt changes the source alone.
//! 4. Once the sandbox has exited, the files under the recipe's `out` are
//!    the candidate's files.
//!
//! Nothing of an attempt is kept that holds the agent's credentials
//! ([`crate::secrets`]): its words, the packed tree (and so the diff,
//! made of it and the base), the build's log and each file are searched
//! before they are said or kept, and a failure's reason before it is
//! given. Nor is a
//! change to the recipe taken: how a candidate is built and tested is the
//! base's, so that a candidate that passed has passed the test the base
//! had, not one the agent wrote.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kuri_pub::chat::Event;
use kuri_pub::tree::{self, EntryKind, TreeError};
use kuri_pub::{Code, Digest, Fault, Manifest, ManifestBuilder, Origin, PatchRecord, Version};

use crate::blobs::Blobs;
use crate::diff::diff_trees;
use crate::recipe::{RECIPE, Recipe};
use crate::secrets::Secrets;

/// Writes a change into a work tree.
pub trait Agent {
    /// What it is, for the patch record: say, `claude-code`.
    fn name(&self) -> String;

    /// Changes the tree at `tree` as the person asked. `intent` is every
    /// request of the conversation so far, the newest last. Its words to
    /// the person go to `say`. Returns only when every process it started
    /// has exited; an error is a reason for the person.
    fn change(
        &mut self,
        tree: &Path,
        intent: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String>;

    /// The secrets of the credentials it can read, which nothing it makes
    /// may carry out. An error is a reason for the person.
    fn secrets(&self) -> Result<Secrets, String> {
        Ok(Secrets::default())
    }
}

/// Runs a tree's recipe, offline, in a confinement.
pub trait Sandbox {
    /// Runs the build and then the test in `tree`, and returns when every
    /// process they started has exited. An error is a failure of the
    /// sandbox itself, not of the build.
    fn build(&mut self, tree: &Path) -> Result<Built, String>;
}

/// What a build and its test did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// Whether both exited 0.
    pub passed: bool,
    /// What they wrote, kept with the patch record.
    pub log: Vec<u8>,
}

/// A candidate made, not yet published.
#[derive(Debug, Clone)]
pub struct Made {
    /// Its manifest.
    pub manifest: Manifest,
    /// The digest of its patch record.
    pub patch: Digest,
    /// Every blob the manifest leads to, which the depot must hold before
    /// `publish`: the files, the source tree, the patch record, its diff
    /// and its log.
    pub blobs: Vec<Digest>,
}

/// How an attempt ended.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// A candidate, to publish.
    Made(Box<Made>),
    /// The agent changed nothing.
    Unchanged,
    /// The change could not be made into a candidate; the reason is for
    /// the person, and the conversation goes on.
    Failed(String),
}

/// A failure of the builder itself, which ends the conversation.
#[derive(Debug)]
pub struct WorkError(pub String);

impl fmt::Display for WorkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WorkError {}

impl From<io::Error> for WorkError {
    fn from(e: io::Error) -> WorkError {
        WorkError(e.to_string())
    }
}

impl From<TreeError> for WorkError {
    fn from(e: TreeError) -> WorkError {
        WorkError(e.to_string())
    }
}

/// The most of a failed build's output an event carries: its end, where
/// the error is.
pub const LOG_TAIL: usize = 4 * 1024;

/// What an attempt that found the agent's credentials says.
pub const CARRIES_CREDENTIALS: &str = "the change carries the agent's \
    credentials, so nothing of it is kept; ask for them to be taken out";

/// What a failed attempt says when its reason held the agent's
/// credentials: an error of the agent's, or a path in its tree, can.
pub const REASON_WITHHELD: &str = "the attempt failed, and the reason held \
    the agent's credentials, so it is not shown";

/// What is said in place of agent's words that hold its credentials.
pub const WORDS_WITHHELD: &str = "[The agent's answer held its credentials, \
    and is not shown.]";

/// Packs into memory, refusing more than `max` bytes.
struct Capped {
    bytes: Vec<u8>,
    max: u64,
    over: bool,
}

impl io::Write for Capped {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if (self.bytes.len() + b.len()) as u64 > self.max {
            self.over = true;
            return Err(io::Error::other("over the bound"));
        }
        self.bytes.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One conversation's work on one base version.
pub struct Work {
    dir: PathBuf,
    blobs: Blobs,
    base: Manifest,
    base_source: Digest,
    intent: Vec<String>,
    max_source: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn tail(log: &[u8]) -> String {
    let start = log.len().saturating_sub(LOG_TAIL);
    String::from_utf8_lossy(&log[start..]).into_owned()
}

impl Work {
    /// Starts the work on `base`, whose source tree is in `blobs`, under
    /// `dir`, which must not exist yet. `not_patchable` if `base` has no
    /// source to change.
    pub fn open(dir: &Path, blobs: Blobs, base: Manifest) -> Result<Work, Fault> {
        let base_source = match base.origin() {
            Some(Origin::Build { source }) | Some(Origin::Patch { source, .. }) => source.clone(),
            _ => {
                return Err(Fault::new(
                    Code::NotPatchable,
                    format!("{} {} has no source to change", base.name(), base.version()),
                ));
            }
        };
        let storage = |e: &dyn fmt::Display| Fault::new(Code::Storage, e.to_string());
        fs::create_dir(dir).map_err(|e| storage(&e))?;
        for side in ["base", "work"] {
            fs::create_dir(dir.join(side)).map_err(|e| storage(&e))?;
            let mut source = blobs.open(&base_source).map_err(|e| storage(&e))?;
            tree::read(&mut source, &dir.join(side)).map_err(|e| storage(&e))?;
        }
        Ok(Work {
            dir: dir.to_owned(),
            blobs,
            base,
            base_source,
            intent: Vec::new(),
            max_source: crate::service::MAX_SOURCE,
        })
    }

    /// Sets the most a packed tree may take, as a test does.
    #[cfg(test)]
    pub(crate) fn max_source(&mut self, max: u64) {
        self.max_source = max;
    }

    /// The tree the agent changes.
    pub fn tree(&self) -> PathBuf {
        self.dir.join("work")
    }

    /// The conversation's directory: its trees, its record, its log.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The version the conversation opened.
    pub fn base(&self) -> &Manifest {
        &self.base
    }

    /// Where the candidate's blobs are kept.
    pub fn blobs(&self) -> &Blobs {
        &self.blobs
    }

    /// Every request so far.
    pub fn intent(&self) -> &[String] {
        &self.intent
    }

    /// One attempt: the person said `said`; the candidate, if one is made,
    /// is `version`. Progress and the agent's words go to `events`.
    pub fn attempt(
        &mut self,
        said: &str,
        version: &Version,
        agent: &mut dyn Agent,
        sandbox: &mut dyn Sandbox,
        events: &mut dyn FnMut(Event),
    ) -> Result<Outcome, WorkError> {
        self.intent.push(said.to_owned());
        let secrets = match agent.secrets() {
            Ok(s) => s,
            Err(why) => return Ok(Outcome::Failed(format!("the agent's credentials: {why}"))),
        };
        // A reason goes to the person as it is, and may quote the agent or
        // a path it chose. A `WorkError` is an I/O error of the builder's,
        // whose text names no path, and is not searched.
        match self.try_attempt(version, agent, sandbox, events, &secrets)? {
            Outcome::Failed(why) if secrets.found_in(why.as_bytes()) => {
                Ok(Outcome::Failed(REASON_WITHHELD.into()))
            }
            outcome => Ok(outcome),
        }
    }

    fn try_attempt(
        &mut self,
        version: &Version,
        agent: &mut dyn Agent,
        sandbox: &mut dyn Sandbox,
        events: &mut dyn FnMut(Event),
        secrets: &Secrets,
    ) -> Result<Outcome, WorkError> {
        events(Event::Step("writing".into()));
        let work = self.tree();
        let changed = agent.change(&work, &self.intent, &mut |words| {
            if secrets.found_in(words.as_bytes()) {
                events(Event::Say(WORDS_WITHHELD.into()));
                return;
            }
            for piece in kuri_pub::chat::say_pieces(words) {
                events(Event::Say(piece.to_owned()));
            }
        });
        if let Err(why) = changed {
            return Ok(Outcome::Failed(format!("the agent stopped: {why}")));
        }

        // The agent has exited; nobody writes the tree while it is read.
        let mut capped = Capped {
            bytes: Vec::new(),
            max: self.max_source,
            over: false,
        };
        match tree::write(&work, &|_, _| false, &mut capped) {
            Ok(_) => {}
            Err(_) if capped.over => {
                return Ok(Outcome::Failed(format!(
                    "the changed tree is over {} MiB",
                    self.max_source >> 20
                )));
            }
            Err(TreeError::Refused(why)) => {
                return Ok(Outcome::Failed(format!("the changed tree: {why}")));
            }
            Err(e) => return Err(e.into()),
        }
        let packed = capped.bytes;
        if secrets.found_in(&packed) {
            return Ok(Outcome::Failed(CARRIES_CREDENTIALS.into()));
        }
        let (source, _) = self.blobs.add(&packed)?;
        if source == self.base_source {
            return Ok(Outcome::Unchanged);
        }
        // Anything but the same file, or none on both sides, is a change:
        // a directory put in the recipe's place too.
        let recipe_of = |side: &Path| -> Option<Result<Vec<u8>, io::ErrorKind>> {
            match fs::read(side.join(RECIPE)) {
                Ok(bytes) => Some(Ok(bytes)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => Some(Err(e.kind())),
            }
        };
        let (theirs, base) = (recipe_of(&work), recipe_of(&self.dir.join("base")));
        if theirs != base {
            return Ok(Outcome::Failed(format!(
                "the change touches {RECIPE}, which says how a candidate is \
                 built and tested: that stays as the base has it, so ask for \
                 the change without it"
            )));
        }
        // The diff holds only what the base and the packed tree hold, and
        // the packed tree was searched.
        let (diff, _) = self
            .blobs
            .add(&diff_trees(&self.dir.join("base"), &work)?)?;

        let build = self.dir.join("build");
        // The last attempt's build may have closed a directory to its
        // owner; `tidy` opens it again.
        crate::tidy::remove(&build)?;
        fs::create_dir(&build)?;
        tree::read(&mut &packed[..], &build)?;
        // Read before anything runs in `build`: unpacked by `tree::read`, it
        // holds regular files and directories only.
        let recipe = match fs::read(build.join(RECIPE)) {
            Ok(bytes) => Recipe::parse(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(format!("the tree has no {RECIPE}"))
            }
            // A directory, say, which a tree may hold: the tree's fault,
            // not the builder's, so the conversation goes on.
            Err(e) => Err(format!("{RECIPE} cannot be read: {e}")),
        };
        let recipe = match recipe {
            Ok(r) => r,
            Err(why) => return Ok(Outcome::Failed(why)),
        };

        events(Event::Step("building".into()));
        let built = sandbox.build(&build).map_err(WorkError)?;
        if secrets.found_in(&built.log) {
            return Ok(Outcome::Failed(CARRIES_CREDENTIALS.into()));
        }
        let (log, _) = self.blobs.add(&built.log)?;
        if !built.passed {
            return Ok(Outcome::Failed(format!(
                "the build or its test failed:\n{}",
                tail(&built.log)
            )));
        }

        // The sandbox has exited; nothing writes `build` now. Each step
        // down to `out` must be a directory, not a link: a build could
        // make `a` a link to `/` and name `a/etc` as its output.
        let mut out = build.clone();
        for part in recipe.out.split('/').filter(|p| !p.is_empty() && *p != ".") {
            out.push(part);
            if !fs::symlink_metadata(&out).is_ok_and(|m| m.is_dir()) {
                return Ok(Outcome::Failed(format!(
                    "the build left no directory at {}",
                    recipe.out
                )));
            }
        }
        let listed = match tree::entries(&out, &|_, _| false) {
            Ok(listed) => listed,
            Err(TreeError::Refused(why)) => {
                return Ok(Outcome::Failed(format!("the build's output: {why}")));
            }
            Err(e) => return Err(e.into()),
        };
        let created = now_ms();
        let mut files = Vec::new();
        for entry in listed {
            if let EntryKind::File(_) = entry.kind {
                if secrets.found_in_file(&out.join(&entry.path))? {
                    return Ok(Outcome::Failed(CARRIES_CREDENTIALS.into()));
                }
                let mut file = fs::File::open(out.join(&entry.path))?;
                let (digest, size) = self.blobs.add_from(&mut file)?;
                files.push((entry.path, digest, size));
            }
        }

        let record = PatchRecord {
            intent: self.intent.clone(),
            base: self.base.digest().clone(),
            diff: diff.clone(),
            passed: true,
            log: Some(log.clone()),
            agent: Some(agent.name()),
            created: Some(created),
        };
        let record = record.encode().map_err(|f| WorkError(f.to_string()))?;
        let (patch, _) = self.blobs.add(&record)?;

        let base = &self.base;
        let mut m = ManifestBuilder::new(base.kind(), base.name(), version)
            .origin(&Origin::Patch {
                base: base.digest().clone(),
                patch: patch.clone(),
                source: source.clone(),
            })
            .created(created);
        // Each only if the base has it: an empty `deps` would say something.
        if !base.deps().is_empty() {
            m = m.deps(base.deps());
        }
        if !base.meta().is_empty() {
            m = m.meta(base.meta().iter().map(|(k, v)| (k.as_str(), v.as_str())));
        }
        if let Some(t) = base.target() {
            m = m.target(&t.os, &t.arch);
        }
        for (path, digest, size) in &files {
            m = m.file(path, digest, *size);
        }
        let manifest = match m.build() {
            Ok(m) => m,
            Err(f) => return Ok(Outcome::Failed(format!("the candidate's manifest: {f}"))),
        };
        crate::tidy::remove(&build)?;

        let mut blobs: Vec<Digest> = files.into_iter().map(|(_, d, _)| d).collect();
        blobs.extend([source, patch.clone(), diff, log]);
        blobs.sort();
        blobs.dedup();
        Ok(Outcome::Made(Box::new(Made {
            manifest,
            patch,
            blobs,
        })))
    }
}

#[cfg(all(test, unix))]
mod tests;
