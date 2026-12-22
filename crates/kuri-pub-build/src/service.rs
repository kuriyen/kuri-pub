//! The builder's Kuri Link apps (builder.md), one per app it may change,
//! `pub-build:KIND:NAME`: `base` and `source` say and give what a version
//! was built from, and `make` takes a changed tree and offers what comes of
//! it as a candidate.
//!
//! It keeps nothing between requests. Each `make` works in a directory of its
//! own, removed when it ends; what it made is in the depot, and what it was
//! asked is in the candidate's patch record.
//!
//! A `make` once handed in is worked through to its end, whether or not the
//! agent stays to hear of it: a connection that broke would otherwise throw a
//! long build away, and the candidate is found in the depot. Only when its
//! person no longer has pub does nothing come of it ([`FORGET`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Service, Value};
use kuri_pub::args::Args;
use kuri_pub::build::{self, BaseArgs, BaseReply, Event, MakeArgs};
use kuri_pub::forget::{Answered, FORGET, ForgetArgs};
use kuri_pub::methods::VersionItem;
use kuri_pub::told::{OfPerson, TOLD, Told, ToldReply};
use kuri_pub::{
    Channel, Code, Digest, Fault, Kind, Manifest, Name, Origin, Version, access, tinker,
};
use kuri_pub_client::Pub as Depot;
use kuri_pub_client::resident::Home;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc};

use crate::blobs::Blobs;
use crate::candidate::next_version;
use crate::check::Check;
use crate::job::{Job, Outcome, Sandbox};

/// How often the step under way is said again.
const STILL: Duration = Duration::from_secs(15);

/// How long the agent's side may go without a byte of the tree it is handing
/// in before it is given up.
const STALLED: Duration = Duration::from_secs(60);

/// How long the assistant's bridge may take to say what a person told it.
const HEARD: Duration = Duration::from_secs(10);

/// What a builder needs.
pub struct Settings {
    /// Where trees are unpacked and built, each in a directory of its own.
    /// The builder's alone: whatever is in it when the builder starts is
    /// removed.
    pub jobs: PathBuf,
    /// The channel that says which version is in use: `stable`.
    pub channel: Channel,
    /// Where trees are built.
    pub sandbox: Arc<dyn Sandbox>,
    /// What searches them for secrets.
    pub check: Arc<dyn Check>,
}

/// The builder. Cheap to clone; every clone is the same builder, which builds
/// one tree at a time, whichever app it is for.
#[derive(Clone)]
pub struct Builder {
    inner: Arc<Inner>,
}

struct Inner {
    settings: Settings,
    home: Mutex<Option<Home>>,
    /// One build at a time, in the order they were handed in.
    turn: Semaphore,
    persons: Mutex<Persons>,
}

impl Inner {
    fn persons(&self) -> MutexGuard<'_, Persons> {
        self.persons.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[derive(Default)]
struct Persons {
    /// Whose trees are being worked on: one each, so no one's agent fills
    /// the queue or the disk.
    at_work: BTreeMap<String, Arc<Work>>,
    forgotten: Answered,
}

/// A tree being worked on, as [`FORGET`] finds it.
#[derive(Default)]
struct Work {
    /// Its person no longer has pub.
    for_no_one: AtomicBool,
    /// Held while what came of the tree is put in the depot.
    offering: tokio::sync::Mutex<()>,
}

/// A person's one tree; let go when dropped.
struct Turn {
    inner: Arc<Inner>,
    person: String,
    work: Arc<Work>,
}

impl Turn {
    /// Refuses to go on for a person who no longer has pub.
    fn still_wanted(&self) -> Result<(), Fault> {
        if self.work.for_no_one.load(Ordering::SeqCst) {
            let why = format!("{} no longer has pub", self.person);
            return Err(Fault::new(Code::ReadOnly, why));
        }
        Ok(())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.inner.persons().at_work.remove(&self.person);
    }
}

fn storage(e: impl std::fmt::Display) -> Fault {
    Fault::new(Code::Storage, e.to_string())
}

/// The agent that calls, as the gateway paired it.
struct Paired {
    /// Whom it acts for.
    person: String,
    /// Its name, which is not what it calls itself in what it hands in.
    agent: String,
}

/// The agent that calls. The person's own devices are no agent, and are not
/// taken for one: they hand in no tree.
fn paired(caller: &Caller) -> Option<Paired> {
    let agent = caller.agent()?;
    Some(Paired {
        person: agent.acts_for.as_str().to_owned(),
        agent: agent.name.as_str().to_owned(),
    })
}

impl Builder {
    /// A builder with no depot yet: it refuses every request with `storage`
    /// until [`Builder::reach`] hands it one. Removes what an earlier run
    /// left in its jobs' directory.
    pub fn new(settings: Settings) -> std::io::Result<Builder> {
        crate::tidy::remove(&settings.jobs)?;
        std::fs::create_dir_all(&settings.jobs)?;
        Ok(Builder {
            inner: Arc::new(Inner {
                settings,
                home: Mutex::new(None),
                turn: Semaphore::new(1),
                persons: Mutex::default(),
            }),
        })
    }

    /// Uses `home` from now on, reached through the gateway by a client that
    /// is paired as the service `builder`.
    pub fn reach(&self, home: Home) {
        *self.inner.home.lock().unwrap_or_else(|p| p.into_inner()) = Some(home);
    }

    /// This builder as it serves the app `kind/name`, under
    /// [`build::app_for`]'s name. The gateway lets an agent reach only the
    /// names it was paired for, so it changes that app and no other.
    pub fn served_for(&self, kind: Kind, name: Name) -> ServedFor {
        ServedFor {
            builder: self.clone(),
            kind,
            name,
        }
    }

    fn home(&self) -> Result<Home, Fault> {
        self.inner
            .home
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| storage("this builder has not reached a depot yet"))
    }

    fn depot(&self) -> Result<Depot, Fault> {
        Ok(self.home()?.depot)
    }

    /// Lets `person` have one tree worked on, if none of theirs is.
    fn turn_of(&self, person: &str) -> Result<Turn, Fault> {
        let mut persons = self.inner.persons();
        if persons.at_work.contains_key(person) {
            return Err(Fault::new(
                Code::Busy,
                format!("a tree handed in for {person} is being worked on; wait for it"),
            ));
        }
        let work = Arc::<Work>::default();
        persons.at_work.insert(person.to_owned(), work.clone());
        Ok(Turn {
            inner: self.inner.clone(),
            person: person.to_owned(),
            work,
        })
    }

    /// What setup asks when a person no longer has pub: nothing comes of a
    /// tree of theirs that is still being worked on. Answered once nothing
    /// more of theirs can reach the depot, which setup asks after this. So
    /// what was on its way there is there by then, and goes with the rest.
    async fn forget(&self, caller: &Caller, args: Value) -> Result<(), Fault> {
        let serves = access::Method::of(access::BUILD, FORGET);
        let service = caller.service();
        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {
            let why = "only the home's setup says who no longer has pub";
            return Err(Fault::new(Code::ReadOnly, why));
        }
        let args: ForgetArgs = parse(FORGET, args)?;
        let work = {
            let mut persons = self.inner.persons();
            let new = persons.forgotten.is_new(&args);
            let work = persons.at_work.get(&args.person).cloned();
            if let (true, Some(work)) = (new, &work) {
                work.for_no_one.store(true, Ordering::SeqCst);
            }
            work
        };
        if let Some(work) = work {
            let _ = work.offering.lock().await;
        }
        Ok(())
    }
}

/// The builder as it serves one app ([`Builder::served_for`]).
#[derive(Clone)]
pub struct ServedFor {
    builder: Builder,
    kind: Kind,
    name: Name,
}

impl ServedFor {
    /// The version `asked` names, or the one in use, if `person` may read
    /// it. The builder reads every candidate, so who else may is its to
    /// check: another person's is not found, as one that does not exist is.
    async fn base(
        &self,
        depot: &Depot,
        person: &str,
        asked: Option<&Version>,
    ) -> Result<(Manifest, Digest), Fault> {
        let manifest = match asked {
            // A channel never points at a candidate.
            None => {
                let channel = &self.builder.inner.settings.channel;
                depot
                    .on_channel(&self.kind, &self.name, channel)
                    .await?
                    .manifest
            }
            Some(version) => {
                let versions = depot.version_items(&self.kind, &self.name).await?;
                let theirs = |v: &VersionItem| {
                    v.version == version.as_str()
                        && v.held_for.as_deref().is_none_or(|p| p == person)
                };
                if !versions.iter().any(theirs) {
                    return Err(Fault::new(Code::NotFound, format!("version {version}")));
                }
                depot.manifest(&self.kind, &self.name, version).await?
            }
        };
        match manifest.origin() {
            Some(Origin::Build { source } | Origin::Patch { source, .. }) => {
                let source = source.clone();
                Ok((manifest, source))
            }
            _ => Err(Fault::new(
                Code::NotPatchable,
                format!(
                    "{} {} has no source to change",
                    self.name,
                    manifest.version()
                ),
            )),
        }
    }

    /// Refuses what is wrong with a `make` before its tree is sent.
    fn check(&self, args: &MakeArgs) -> Result<(), Fault> {
        if args.size > build::MAX_TREE {
            return Err(Fault::new(
                Code::TooLarge,
                format!(
                    "a tree of {} bytes, over {} MiB",
                    args.size,
                    build::MAX_TREE >> 20
                ),
            ));
        }
        let bad = |why: String| Err(Fault::new(Code::BadName, why));
        if args.asked.is_empty() || args.asked.iter().any(|a| a.trim().is_empty()) {
            return bad("asked says what the person asked for, and none of it is empty".into());
        }
        if args.asked.len() > build::MAX_ASKED {
            return bad(format!("over {} requests", build::MAX_ASKED));
        }
        Ok(())
    }

    /// What the person told the agent `by` that it is at work on now, in
    /// their own words: from the bridge they speak through, since the agent's
    /// account of it is all that the agent hands in. A change is made without
    /// them where the bridge has none to give, and an owner is then told so.
    async fn told(&self, by: &Paired) -> Option<Told> {
        let (person, agent) = (by.person.clone(), by.agent.clone());
        let home = self.builder.home().ok()?;
        let asked = async {
            let bridge = home.app(tinker::APP).await?;
            let of = OfPerson { person, agent };
            let reply = bridge.call_typed(TOLD, &of).await;
            reply.map_err(|e| e.to_string())
        };
        let why = match tokio::time::timeout(HEARD, asked).await {
            Ok(Ok(ToldReply { told })) => return told,
            Ok(Err(why)) => why,
            Err(_) => "it did not answer in time".into(),
        };
        let Paired { person, agent } = by;
        eprintln!("what {person} said for {agent}'s change is not known: {why}");
        None
    }

    /// Everything a `make` needs that can be refused before its tree is
    /// sent: its base, that base's source, and room for the result's
    /// version.
    async fn prepare(&self, by: Paired, args: MakeArgs) -> Result<Making, Fault> {
        self.check(&args)?;
        let depot = self.builder.depot()?;
        let turn = self.builder.turn_of(&by.person)?;
        let (base, source) = self.base(&depot, &by.person, Some(&args.base)).await?;
        next_version(base.version(), &BTreeSet::new())?;
        // Now, while the agent waits for this: once it has handed the tree
        // in, it may have gone on to something else.
        let told = self.told(&by).await;
        let dir = tempfile::Builder::new()
            .prefix("job-")
            .tempdir_in(&self.builder.inner.settings.jobs)
            .map_err(storage)?
            .keep();
        let dir = JobDir(dir);
        let packed = depot.fetch_whole(&source, build::MAX_TREE).await?;
        std::fs::write(dir.0.join("base.tar"), packed).map_err(storage)?;
        Ok(Making {
            served: self.clone(),
            depot,
            base,
            person: by.person,
            told,
            args,
            dir,
            turn,
        })
    }
}

/// One job's directory, removed when the job ends however it ends.
struct JobDir(PathBuf);

impl Drop for JobDir {
    fn drop(&mut self) {
        let _ = crate::tidy::remove(&self.0);
    }
}

/// A `make` accepted. Its directory goes before the person's turn does.
struct Making {
    served: ServedFor,
    depot: Depot,
    base: Manifest,
    person: String,
    told: Option<Told>,
    args: MakeArgs,
    dir: JobDir,
    turn: Turn,
}

impl Making {
    async fn run(self, io: Duplex) {
        let Duplex { send, recv } = io;
        let (events, heard) = mpsc::unbounded_channel();
        let work = async move {
            let last = match self.receive(recv).await {
                Ok(()) => self.make(&events).await,
                Err(why) => build::failed(&why),
            };
            // Before the agent hears of the end, so it may hand in the next.
            drop(self);
            let _ = events.send(last);
        };
        tokio::join!(work, say(send, heard));
    }

    /// Writes the tree the agent sends beside its base, checked.
    async fn receive(&self, mut recv: Box<dyn AsyncRead + Send + Unpin>) -> Result<(), String> {
        let short = |e: std::io::Error| format!("receiving the tree: {e}");
        let mut file = tokio::fs::File::create(self.dir.0.join("handed.tar"))
            .await
            .map_err(short)?;
        let (mut hash, mut got) = (Sha256::new(), 0u64);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = tokio::time::timeout(STALLED, recv.read(&mut buf))
                .await
                .map_err(|_| "the tree stopped coming partway; hand it in again".to_owned())?
                .map_err(short)?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > self.args.size {
                return Err(format!(
                    "the tree is over the {} bytes said",
                    self.args.size
                ));
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).await.map_err(short)?;
        }
        file.flush().await.map_err(short)?;
        if got != self.args.size || Digest::from_sha256(hash.finalize().into()) != self.args.tree {
            return Err(format!(
                "the tree came as {got} bytes that are not the {} said; hand it in again",
                self.args.size
            ));
        }
        Ok(())
    }

    /// Builds the tree and offers what comes of it. The last event.
    async fn make(&self, events: &mpsc::UnboundedSender<Event>) -> Event {
        let step = |what: &str| {
            let _ = events.send(Event::Step(what.to_owned()));
        };
        let builder = &self.served.builder.inner;
        step("waiting");
        let _turn = builder.turn.acquire().await.expect("never closed");
        if let Err(f) = self.turn.still_wanted() {
            return build::failed(&f.to_string());
        }
        match self.build(events).await {
            Ok(Outcome::Unchanged) => Event::Unchanged,
            Ok(Outcome::Failed(why)) => build::failed(&why),
            Ok(Outcome::Made(made)) => {
                step("offering");
                match self.offer(&made.manifest, &made.blobs).await {
                    Ok(()) => Event::Made(build::Made {
                        version: made.manifest.version().to_string(),
                        manifest: made.manifest.digest().clone().into(),
                    }),
                    Err(f) => build::failed(&format!("offering the candidate: {f}")),
                }
            }
            Err(why) => build::failed(&format!("the builder itself failed, not the change: {why}")),
        }
    }

    fn blobs(&self) -> std::io::Result<Blobs> {
        Blobs::new(&self.dir.0.join("blobs"))
    }

    async fn build(&self, events: &mpsc::UnboundedSender<Event>) -> Result<Outcome, String> {
        // Only now that it is this tree's turn: whatever was offered while
        // it waited has its number.
        let (kind, name) = (&self.served.kind, &self.served.name);
        let taken = self
            .depot
            .versions(kind, name)
            .await
            .map_err(|f| f.to_string())?;
        let job = Job {
            base: self.base.clone(),
            base_source: self.dir.0.join("base.tar"),
            tree: self.dir.0.join("handed.tar"),
            person: self.person.clone(),
            told: self.told.as_ref().map(|told| told.text.clone()),
            asked: self.args.asked.clone(),
            agent: self.args.agent.clone(),
            version: next_version(self.base.version(), &taken).map_err(|f| f.to_string())?,
        };
        let blobs = self.blobs().map_err(|e| e.to_string())?;
        let (dir, events) = (self.dir.0.clone(), events.clone());
        let settings = &self.served.builder.inner.settings;
        let (sandbox, check) = (settings.sandbox.clone(), settings.check.clone());
        tokio::task::spawn_blocking(move || {
            job.run(&dir, &blobs, &*sandbox, &*check, &mut |step| {
                let _ = events.send(Event::Step(step.to_owned()));
            })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }

    async fn offer(&self, manifest: &Manifest, digests: &[Digest]) -> Result<(), Fault> {
        let _offering = self.turn.work.offering.lock().await;
        self.turn.still_wanted()?;
        let blobs = self.blobs().map_err(storage)?;
        self.depot.put_missing(digests, |d| blobs.path(d)).await?;
        let told = self.told.clone();
        self.depot.offer_told(manifest, &self.person, told).await?;
        Ok(())
    }
}

/// Writes the events as they come, the step under way again every
/// [`STILL`], and ends the builder's side after the last.
async fn say(
    mut send: Box<dyn AsyncWrite + Send + Unpin>,
    mut events: mpsc::UnboundedReceiver<Event>,
) {
    let mut now = Event::Step("receiving".into());
    loop {
        let event = match tokio::time::timeout(STILL, events.recv()).await {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(_) => now.clone(),
        };
        // Every event the builder makes fits its item.
        let Ok(bytes) = event.encode() else { continue };
        if send.write_all(&bytes).await.is_err() {
            // No one listens any more. The work goes on without this.
            return;
        }
        now = event;
    }
    let _ = send.shutdown().await;
}

/// The agent that calls and the arguments of a request, or its refusal.
fn read<T: Args>(caller: &Caller, method: &str, args: Value) -> Result<(Paired, T), Fault> {
    let by = paired(caller).ok_or_else(|| {
        Fault::new(
            Code::NoPerson,
            "the builder takes trees from a person's agent, paired as one",
        )
    })?;
    Ok((by, parse(method, args)?))
}

fn parse<T: Args>(method: &str, args: Value) -> Result<T, Fault> {
    kuri_pub::args::read(args).map_err(|e| Fault::new(Code::BadName, format!("{method}: {e}")))
}

fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

impl Service for ServedFor {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if method == FORGET {
                let forgot = self.builder.forget(&caller, args).await;
                return forgot.map(|()| Value::Null).map_err(failed);
            }
            if method != build::BASE {
                return Err(AppError::NoSuchMethod(method));
            }
            let reply = async {
                let (by, args): (_, BaseArgs) = read(&caller, &method, args)?;
                let depot = self.builder.depot()?;
                let (manifest, source) =
                    self.base(&depot, &by.person, args.version.as_ref()).await?;
                let reply = BaseReply {
                    version: manifest.version().to_string(),
                    manifest: manifest.digest().clone().into(),
                    source: source.into(),
                };
                Value::serialized(&reply).map_err(storage)
            };
            reply.await.map_err(failed)
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            match method.as_str() {
                build::SOURCE => {
                    let packed = async {
                        let (by, args): (_, BaseArgs) = read(&caller, &method, args)?;
                        let depot = self.builder.depot()?;
                        let (_, source) =
                            self.base(&depot, &by.person, args.version.as_ref()).await?;
                        depot.fetch_whole(&source, build::MAX_TREE).await
                    };
                    let packed = packed.await.map_err(failed)?;
                    let run: OpenHandler = Box::new(move |mut io| {
                        Box::pin(async move {
                            let _ = io.send.write_all(&packed).await;
                            let _ = io.send.shutdown().await;
                        })
                    });
                    Ok(run)
                }
                build::MAKE => {
                    let making = async {
                        let (by, args) = read(&caller, &method, args)?;
                        self.prepare(by, args).await
                    };
                    let making = making.await.map_err(failed)?;
                    // A task of its own, so the connection's end does not end
                    // it partway.
                    let run: OpenHandler = Box::new(move |io| {
                        Box::pin(async move {
                            let _ = tokio::spawn(making.run(io)).await;
                        })
                    });
                    Ok(run)
                }
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }

    fn method_names(&self) -> Vec<String> {
        [build::BASE, build::SOURCE, build::MAKE, FORGET]
            .map(str::to_owned)
            .to_vec()
    }
}
