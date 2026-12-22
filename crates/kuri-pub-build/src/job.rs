//! One tree handed in, from its source to a candidate that can be offered.
//!
//! The order is what keeps the machine's files, and the agent's secrets, out
//! of a candidate:
//! 1. The tree is unpacked into `work/`, which nothing runs in. The archive
//!    is read only in the contract's one form (`kuri_pub::tree`), so its
//!    bytes are the candidate's source as they came.
//! 2. A change to the recipe is refused. How a candidate is built and tested
//!    is the base's to say, so that one that passed was put to the command
//!    the base names, and not to one the agent wrote. The tests that command
//!    runs are in the tree, and the agent can change those.
//! 3. The tree, what was asked and what its person said are searched for the
//!    agent's secrets ([`crate::check`]) before anything is run or kept.
//! 4. The tree is unpacked again into `build/`, where the build and its test
//!    run, offline and confined. What they write never reaches `work/`.
//! 5. Once the sandbox has exited, its log and its output are searched, and
//!    the files under the recipe's `out` are the candidate's files.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kuri_pub::tree::{self, EntryKind, TreeError};
use kuri_pub::{Digest, Manifest, ManifestBuilder, Origin, PatchRecord, Version};

use crate::blobs::Blobs;
use crate::check::Check;
use crate::diff::diff_trees;
use crate::recipe::{RECIPE, Recipe};

/// Runs a tree's recipe, offline, in a confinement.
pub trait Sandbox: Send + Sync + 'static {
    /// Runs the build and then the test in `tree`, and returns when every
    /// process they started has exited. An error is a failure of the
    /// sandbox itself, not of the build.
    fn build(&self, tree: &Path) -> Result<Built, String>;
}

/// What a build and its test did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// Whether both exited 0.
    pub passed: bool,
    /// What they wrote, kept with the patch record.
    pub log: Vec<u8>,
}

/// What is to be made into a candidate.
#[derive(Debug, Clone)]
pub struct Job {
    /// The version whose source was changed.
    pub base: Manifest,
    /// That source, packed.
    pub base_source: PathBuf,
    /// The changed tree, packed, and checked against its digest.
    pub tree: PathBuf,
    /// Whom it is for.
    pub person: String,
    /// What they told the assistant, in their own words, if it is known.
    pub told: Option<String>,
    /// What they asked for, as the assistant tells it.
    pub asked: Vec<String>,
    /// What wrote it.
    pub agent: Option<String>,
    /// The candidate's version.
    pub version: Version,
}

/// A candidate made, not yet offered.
#[derive(Debug, Clone)]
pub struct Made {
    /// Its manifest.
    pub manifest: Manifest,
    /// Every blob the manifest leads to, which the depot must hold before
    /// `offer`: the files, the source tree, the patch record, its diff and
    /// its log. They are kept in the job's [`Blobs`].
    pub blobs: Vec<Digest>,
}

/// How a job ended.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// A candidate, to offer.
    Made(Box<Made>),
    /// The tree is the base's own source.
    Unchanged,
    /// The tree could not be made into a candidate, and why, for the agent.
    Failed(String),
}

/// A failure of the builder itself.
#[derive(Debug)]
pub struct JobError(pub String);

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JobError {}

impl From<io::Error> for JobError {
    fn from(e: io::Error) -> JobError {
        JobError(e.to_string())
    }
}

impl From<TreeError> for JobError {
    fn from(e: TreeError) -> JobError {
        JobError(e.to_string())
    }
}

/// The most of a failed build's output its reason carries: the end, where
/// the error is.
pub const LOG_TAIL: usize = 12 * 1024;

/// The most a build's output may take in all, in bytes.
pub const MAX_OUT: u64 = 1 << 30;

fn tail(log: &[u8]) -> String {
    let start = log.len().saturating_sub(LOG_TAIL);
    String::from_utf8_lossy(&log[start..]).into_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Unpacks the archive at `from` into a new directory `to`.
fn unpack(from: &Path, to: &Path) -> Result<(), TreeError> {
    fs::create_dir(to)?;
    tree::read(&mut io::BufReader::new(fs::File::open(from)?), to)?;
    Ok(())
}

/// Anything at the recipe's place but the same file, or nothing on both
/// sides, is a change: a directory put there too.
fn recipe_at(side: &Path) -> Option<Result<Vec<u8>, io::ErrorKind>> {
    match fs::read(side.join(RECIPE)) {
        Ok(bytes) => Some(Ok(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(e.kind())),
    }
}

/// The search's finds as a reason, if there are any.
fn found(what: &str, found: Vec<String>) -> Option<Outcome> {
    (!found.is_empty()).then(|| {
        Outcome::Failed(format!(
            "{what} holds a secret, so nothing of it is kept. Take it out and hand the tree \
             in again:\n{}",
            found.join("\n")
        ))
    })
}

impl Job {
    /// Makes the candidate in `dir`, an empty directory the job may fill,
    /// keeping its blobs in `blobs`. `step` is told what is being done.
    pub fn run(
        &self,
        dir: &Path,
        blobs: &Blobs,
        sandbox: &dyn Sandbox,
        check: &dyn Check,
        step: &mut dyn FnMut(&str),
    ) -> Result<Outcome, JobError> {
        step("checking");
        let (base, work, build) = (dir.join("base"), dir.join("work"), dir.join("build"));
        unpack(&self.base_source, &base)?;
        match unpack(&self.tree, &work) {
            Ok(()) => {}
            Err(TreeError::Refused(why) | TreeError::NotCanonical(why)) => {
                return Ok(Outcome::Failed(format!("the changed tree: {why}")));
            }
            // Its bytes are the ones said, so one cut short was packed so.
            Err(TreeError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Ok(Outcome::Failed("the changed tree: it ends partway".into()));
            }
            Err(e) => return Err(e.into()),
        }
        if recipe_at(&work) != recipe_at(&base) {
            return Ok(Outcome::Failed(format!(
                "the change touches {RECIPE}, which says how a candidate is built and tested: \
                 that stays as the base has it, so hand the tree in without that change"
            )));
        }
        let asked = dir.join("asked");
        let mut words = self.asked.join("\n");
        words.push('\n');
        words.push_str(self.agent.as_deref().unwrap_or_default());
        fs::write(&asked, words)?;
        // An owner reads these too, and a person can say a secret in passing.
        let told = dir.join("told");
        fs::write(&told, self.told.as_deref().unwrap_or_default())?;
        let holds = check
            .holds(&self.person, &[&work, &asked, &told])
            .map_err(JobError)?;
        if let Some(outcome) = found("the changed tree, or what was asked or told,", holds) {
            return Ok(outcome);
        }
        let (source, _) = blobs.add_from(&mut fs::File::open(&self.tree)?)?;
        let base_source = match self.base.origin() {
            Some(Origin::Build { source } | Origin::Patch { source, .. }) => source,
            _ => return Err(JobError("the base has no source".into())),
        };
        if source == *base_source {
            return Ok(Outcome::Unchanged);
        }

        unpack(&self.tree, &build)?;
        // Read before anything runs in `build`: just unpacked, it holds
        // regular files and directories only.
        let recipe = match recipe_at(&build) {
            Some(Ok(bytes)) => Recipe::parse(&bytes),
            None => Err(format!("the tree has no {RECIPE}")),
            Some(Err(e)) => Err(format!("{RECIPE} cannot be read: {e}")),
        };
        let recipe = match recipe {
            Ok(recipe) => recipe,
            Err(why) => return Ok(Outcome::Failed(why)),
        };

        step("building");
        let built = sandbox.build(&build).map_err(JobError)?;
        let log_file = dir.join("log");
        fs::write(&log_file, &built.log)?;
        // The log goes to the agent when the build failed, so it is searched
        // whether or not it is kept.
        let holds = check.holds(&self.person, &[&log_file]).map_err(JobError)?;
        if let Some(outcome) = found("the build's log", holds) {
            return Ok(outcome);
        }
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
        let size = |kind: &EntryKind| match kind {
            EntryKind::File(size) => *size,
            _ => 0,
        };
        if listed.iter().map(|e| size(&e.kind)).sum::<u64>() > MAX_OUT {
            return Ok(Outcome::Failed(format!(
                "the build's output is over {} MiB",
                MAX_OUT >> 20
            )));
        }
        let holds = check.holds(&self.person, &[&out]).map_err(JobError)?;
        if let Some(outcome) = found("the build's output", holds) {
            return Ok(outcome);
        }

        let mut files = Vec::new();
        for entry in listed {
            if let EntryKind::File(_) = entry.kind {
                let mut file = fs::File::open(out.join(&entry.path))?;
                let (digest, size) = blobs.add_from(&mut file)?;
                files.push((entry.path, digest, size));
            }
        }
        let (diff, _) = blobs.add(&diff_trees(&base, &work)?)?;
        let (log, _) = blobs.add(&built.log)?;
        let created = now_ms();
        let record = PatchRecord {
            intent: self.asked.clone(),
            base: self.base.digest().clone(),
            diff: diff.clone(),
            passed: true,
            log: Some(log.clone()),
            agent: self.agent.clone(),
            created: Some(created),
        };
        let record = match record.encode() {
            Ok(record) => record,
            Err(f) => return Ok(Outcome::Failed(format!("what was asked: {f}"))),
        };
        let (patch, _) = blobs.add(&record)?;
        let manifest = match self.manifest(&files, &patch, &source, created) {
            Ok(m) => m,
            Err(why) => return Ok(Outcome::Failed(format!("the candidate's manifest: {why}"))),
        };
        let mut all: Vec<Digest> = files.into_iter().map(|(_, d, _)| d).collect();
        all.extend([source, patch, diff, log]);
        all.sort();
        all.dedup();
        Ok(Outcome::Made(Box::new(Made {
            manifest,
            blobs: all,
        })))
    }

    fn manifest(
        &self,
        files: &[(String, Digest, u64)],
        patch: &Digest,
        source: &Digest,
        created: u64,
    ) -> Result<Manifest, kuri_pub::Fault> {
        let base = &self.base;
        let mut m = ManifestBuilder::new(base.kind(), base.name(), &self.version)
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
        for (path, digest, size) in files {
            m = m.file(path, digest, *size);
        }
        m.build()
    }
}

#[cfg(all(test, unix))]
mod tests;
