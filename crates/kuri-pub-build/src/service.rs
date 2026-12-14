//! The builder's Kuri Link apps (builder.md, "The conversation"), one per
//! app whose pages may ask, `pub-build:KIND:NAME` ([`ServedFor`]): the
//! method `chat`, opened on a channel an app follows or on one version. The
//! person's words come in; the agent's words, progress, and each candidate
//! or failure go out. And `undo`, a call that takes back the builder's last
//! move of a channel, for a page that may not move channels itself.
//!
//! A conversation is three tasks: one reads the person's words, one works
//! through them in order, and one writes the events. Through a relay and a
//! facade a broken stream arrives as an ordinary end, so the end of the
//! person's side is taken as "done" either way: no more words are read,
//! the words already received are worked through to their candidates or
//! failures, and the conversation closes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Service, Value};
use kuri_pub::chat::{self, Base, ChatArgs, Event, Items, Message, UndoArgs};
use kuri_pub::methods::SetChannelReply;
use kuri_pub::{Channel, Code, Fault, Kind, Manifest, Name, Origin, Version};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::blobs::Blobs;
use crate::candidate::next_version;
use crate::ledger::{Ledger, Moved};
use crate::work::{Agent, Outcome, Sandbox, Work};
use kuri_pub_client::Pub as Depot;

/// The largest source tree fetched: a page's source is a few megabytes.
pub const MAX_SOURCE: u64 = 512 << 20;

/// Makes the agent and the sandbox for each attempt.
pub trait Tools: Send + Sync + 'static {
    /// The agent, for one attempt.
    fn agent(&self) -> Box<dyn Agent + Send>;
    /// The sandbox, for one attempt.
    fn sandbox(&self) -> Box<dyn Sandbox + Send>;
}

/// What a builder needs.
pub struct Settings {
    /// Where conversations and blobs are kept.
    pub state: PathBuf,
    /// The channel moved to each candidate of a conversation opened on a
    /// version: `preview`. One opened on a channel moves that channel.
    pub channel: Channel,
    /// The agent and the sandbox.
    pub tools: Arc<dyn Tools>,
}

/// The builder. Cheap to clone; every clone is the same builder, which holds
/// one conversation at a time whichever app it is about. Served as Kuri Link
/// apps through [`Builder::served_for`].
#[derive(Clone)]
pub struct Builder {
    inner: Arc<Inner>,
}

struct Inner {
    settings: Settings,
    depot: Mutex<Option<Depot>>,
    busy: AtomicBool,
    opened: AtomicU64,
    ledger: Ledger,
}

fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

/// The channel a conversation moves to each result, and, for one opened
/// on that channel, its position as last seen: a channel someone else moved
/// meanwhile is not moved again.
struct Moves {
    channel: Channel,
    expect: Option<u64>,
}

/// Holds the builder's one conversation; let go when dropped.
struct Busy(Arc<Inner>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

impl Builder {
    /// A builder with no depot yet: it refuses every conversation with
    /// `storage` until [`Builder::reach`] hands it one.
    pub fn new(settings: Settings) -> Builder {
        let ledger = Ledger::new(&settings.state);
        Builder {
            inner: Arc::new(Inner {
                settings,
                depot: Mutex::new(None),
                busy: AtomicBool::new(false),
                opened: AtomicU64::new(0),
                ledger,
            }),
        }
    }

    /// This builder as it serves `app` alone, under [`chat::app_for`]'s name;
    /// or, for `None`, any app, under [`chat::APP`], while pages paired
    /// before per-app names move over.
    pub fn served_for(&self, app: Option<(Kind, Name)>) -> ServedFor {
        ServedFor {
            builder: Arc::new(self.clone()),
            app,
        }
    }

    /// Uses `depot` from now on: a client of `pub` through the gateway.
    pub fn reach(&self, depot: Depot) {
        *self.inner.depot.lock().unwrap_or_else(|p| p.into_inner()) = Some(depot);
    }

    fn depot(&self) -> Result<Depot, Fault> {
        self.inner
            .depot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| Fault::new(Code::Storage, "this builder has not reached a depot yet"))
    }

    /// `undo`: moves the channel back, if `args` name the builder's own last
    /// move of it and the channel still stands where that move left it.
    /// Any other move, or a channel moved since, is refused.
    async fn undo(&self, args: Value) -> Result<SetChannelReply, Fault> {
        let args: UndoArgs = args
            .deserialized()
            .map_err(|e| Fault::new(Code::BadName, format!("undo: {e}")))?;
        let depot = self.depot()?;
        let ledger = &self.inner.ledger;
        let storage = |e: std::io::Error| Fault::new(Code::Storage, format!("undo: {e}"));
        let named = Moved {
            to: args.from.clone(),
            replaced: args.to.clone(),
            seq: args.expect,
        };
        if ledger
            .last(&args.kind, &args.name, &args.channel)
            .map_err(storage)?
            != Some(named.clone())
        {
            return Err(Fault::new(
                Code::NotFound,
                format!(
                    "the builder's last move of {} was not {} to {} at {}",
                    args.channel, args.to, args.from, args.expect
                ),
            ));
        }
        let back = depot.manifest(&args.kind, &args.name, &args.to).await?;
        let moved = depot
            .set_channel(&back, &args.channel, Some(args.expect))
            .await?;
        // The channel is back: that is the answer, whatever happens to
        // the record. A record left behind undoes nothing twice, since the
        // channel no longer stands at `expect` and the depot refuses.
        let _ = ledger.forget(&args.kind, &args.name, &args.channel, &named);
        Ok(moved)
    }

    /// Everything `chat` checks before it accepts: the base, that it can
    /// be patched, and its source, fetched.
    async fn open(&self, args: Value) -> Result<(Work, Depot, Moves, Busy), Fault> {
        let args: ChatArgs = args
            .deserialized()
            .map_err(|e| Fault::new(Code::BadName, format!("chat: {e}")))?;
        let on = args
            .base()
            .map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        if self
            .inner
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(Fault::new(
                Code::Busy,
                "the builder holds a conversation already",
            ));
        }
        let busy = Busy(self.inner.clone());
        let depot = self.depot()?;
        let (base, moves) = match on {
            Base::Version(version) => (
                depot.manifest(&args.kind, &args.name, version).await?,
                Moves {
                    channel: self.inner.settings.channel.clone(),
                    expect: None,
                },
            ),
            Base::Channel(channel) => {
                let found = depot.on_channel(&args.kind, &args.name, channel).await?;
                // Without its position, a result would move the channel
                // over whoever moved it last.
                let Some(seq) = found.seq else {
                    return Err(Fault::new(
                        Code::Storage,
                        format!("the depot did not say where {channel} stands"),
                    ));
                };
                (
                    found.manifest,
                    Moves {
                        channel: channel.clone(),
                        expect: Some(seq),
                    },
                )
            }
        };
        let source = match base.origin() {
            Some(Origin::Build { source } | Origin::Patch { source, .. }) => source.clone(),
            _ => {
                return Err(Fault::new(
                    Code::NotPatchable,
                    format!("{} {} has no source to change", args.name, base.version()),
                ));
            }
        };
        // The first candidate's version must fit; later ones are checked as
        // they come, against what is published then.
        next_version(base.version(), &Default::default())?;
        let state = &self.inner.settings.state;
        let blobs = Blobs::new(&state.join("blobs"))
            .map_err(|e| Fault::new(Code::Storage, e.to_string()))?;
        if !blobs.path(&source).exists() {
            let bytes = depot.fetch_whole(&source, MAX_SOURCE).await?;
            blobs
                .add(&bytes)
                .map_err(|e| Fault::new(Code::Storage, e.to_string()))?;
        }
        let n = self.inner.opened.fetch_add(1, Ordering::SeqCst);
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let dir = state.join("conversations").join(format!("{ms}-{n}"));
        std::fs::create_dir_all(dir.parent().unwrap())
            .map_err(|e| Fault::new(Code::Storage, e.to_string()))?;
        let work = Work::open(&dir, blobs, base).inspect_err(|_| {
            let _ = crate::tidy::remove(&dir);
        })?;
        Ok((work, depot, moves, busy))
    }
}

impl Service for Builder {
    fn call(
        self: Arc<Self>,
        _caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if method != chat::UNDO {
                return Err(AppError::NoSuchMethod(method));
            }
            let moved = self.undo(args).await.map_err(failed)?;
            Value::serialized(&moved).map_err(|e| AppError::Failed(e.to_string()))
        })
    }

    fn accept_open(
        self: Arc<Self>,
        _caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            if method != chat::CHAT {
                return Err(AppError::NoSuchMethod(method));
            }
            let (work, depot, moves, busy) = self.open(args).await.map_err(failed)?;
            let inner = self.inner.clone();
            let run: OpenHandler =
                Box::new(move |io| Box::pin(converse(io, work, depot, moves, inner, busy)));
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        vec![chat::CHAT.to_owned(), chat::UNDO.to_owned()]
    }
}

/// The builder as one Kuri Link app serves it ([`Builder::served_for`]).
/// The gateway lets a page reach only the names it was paired for, so the
/// name a request came in on says which app it may be about: a `chat` or
/// `undo` about any other is refused before the builder hears of it.
#[derive(Clone)]
pub struct ServedFor {
    builder: Arc<Builder>,
    app: Option<(Kind, Name)>,
}

impl ServedFor {
    fn check(&self, method: &str, args: &Value) -> Result<(), AppError> {
        let Some((kind, name)) = &self.app else {
            return Ok(());
        };
        // Read as the builder reads them, with the same type: arguments
        // this cannot read, the builder cannot either, and it refuses them
        // with the fault it gives for them. A narrower reading here would
        // let through what it fails to read and the builder reads.
        let about = match method {
            chat::CHAT => args.deserialized::<ChatArgs>().map(|a| (a.kind, a.name)),
            chat::UNDO => args.deserialized::<UndoArgs>().map(|a| (a.kind, a.name)),
            _ => return Ok(()),
        };
        let Ok((asked_kind, asked_name)) = about else {
            return Ok(());
        };
        if (&asked_kind, &asked_name) != (kind, name) {
            return Err(AppError::BadArgs(format!(
                "this builder serves {kind}/{name} here, not {asked_kind}/{asked_name}"
            )));
        }
        Ok(())
    }
}

impl Service for ServedFor {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        if let Err(e) = self.check(&method, &args) {
            return Box::pin(async move { Err(e) });
        }
        self.builder.clone().call(caller, method, args)
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        if let Err(e) = self.check(&method, &args) {
            return Box::pin(async move { Err(e) });
        }
        self.builder.clone().accept_open(caller, method, args)
    }

    fn method_names(&self) -> Vec<String> {
        self.builder.method_names()
    }
}

/// Runs one conversation to its end, then removes its trees: what it made
/// is in the depot, and what it was asked is in each patch record.
async fn converse(
    io: Duplex,
    work: Work,
    depot: Depot,
    moves: Moves,
    inner: Arc<Inner>,
    busy: Busy,
) {
    let dir = work.dir().to_owned();
    let Duplex { send, recv } = io;
    let (said_tx, said_rx) = mpsc::unbounded_channel::<String>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<Event>();
    let read = read_words(recv, said_tx);
    let work_through = work_through(said_rx, event_tx, work, depot, moves, inner);
    let write = write_events(send, event_rx);
    tokio::join!(read, work_through, write);
    let _ = tokio::task::spawn_blocking(move || crate::tidy::remove(&dir)).await;
    drop(busy);
}

/// Reads the person's words until their side ends or breaks a rule, or
/// nothing works through them any more: a builder that failed must not
/// stay held by a person who keeps their side open.
async fn read_words(
    mut recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    said: mpsc::UnboundedSender<String>,
) {
    let mut items = Items::new();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = tokio::select! {
            read = recv.read(&mut buf) => match read {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            },
            () = said.closed() => return,
        };
        items.push(&buf[..n]);
        loop {
            match items.take_item() {
                Ok(Some(value)) => match Message::read(&value) {
                    Ok(Some(m)) => {
                        if said.send(m.say).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => return,
                },
                Ok(None) => break,
                Err(_) => return,
            }
        }
    }
}

/// Works through what the person said, in order, one attempt each.
/// A `failed` event for `why`, cut to [`chat::MAX_SAY`] bytes so that it
/// always fits its item: the head, which says what failed, and the tail,
/// where a log says why.
fn failure(why: String) -> Event {
    const HEAD: usize = 2 * 1024;
    const CUT: &str = "\n[…]\n";
    if why.len() <= chat::MAX_SAY {
        return Event::Failed(why);
    }
    let mut head = HEAD;
    while !why.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = why.len() - (chat::MAX_SAY - HEAD - CUT.len());
    while !why.is_char_boundary(tail) {
        tail += 1;
    }
    Event::Failed(format!("{}{CUT}{}", &why[..head], &why[tail..]))
}

async fn work_through(
    mut said: mpsc::UnboundedReceiver<String>,
    events: mpsc::UnboundedSender<Event>,
    mut work: Work,
    depot: Depot,
    mut moves: Moves,
    inner: Arc<Inner>,
) {
    let settings = &inner.settings;
    while let Some(words) = said.recv().await {
        let base = work.base().clone();
        let version = match depot.versions(base.kind(), base.name()).await {
            Ok(taken) => next_version(base.version(), &taken),
            Err(f) => Err(f),
        };
        let version = match version {
            Ok(v) => v,
            Err(f) => {
                let _ = events.send(failure(f.to_string()));
                continue;
            }
        };
        let (agent, sandbox) = (settings.tools.agent(), settings.tools.sandbox());
        let tx = events.clone();
        let ran = tokio::task::spawn_blocking(move || {
            let (mut agent, mut sandbox) = (agent, sandbox);
            let outcome = work.attempt(&words, &version, &mut *agent, &mut *sandbox, &mut |e| {
                let _ = tx.send(e);
            });
            (work, outcome)
        })
        .await;
        let outcome;
        (work, outcome) = match ran {
            Ok(pair) => pair,
            Err(e) => {
                let _ = events.send(failure(format!("the builder failed: {e}")));
                return;
            }
        };
        match outcome {
            Ok(Outcome::Made(made)) => {
                let _ = events.send(Event::Step("publishing".into()));
                match publish(&depot, &work, &made.manifest, &made.blobs, &moves).await {
                    Ok(moved) => {
                        if moves.expect.is_some() {
                            moves.expect = Some(moved.seq);
                        }
                        let kept = keep_for_undo(&inner.ledger, &made.manifest, &moves, &moved);
                        if let Err(e) = kept {
                            let _ = events.send(Event::Step(format!(
                                "this change cannot be undone from the page: {e}"
                            )));
                        }
                        let _ = events.send(
                            Event::candidate(
                                made.manifest.version(),
                                made.manifest.digest(),
                                &made.patch,
                                moves.channel.as_str(),
                            )
                            .moved(moved.previous, moved.seq),
                        );
                    }
                    Err(f) => {
                        let _ = events.send(failure(format!("publishing: {f}")));
                    }
                }
            }
            Ok(Outcome::Unchanged) => {
                let _ = events.send(Event::Step("unchanged".into()));
            }
            Ok(Outcome::Failed(why)) => {
                let _ = events.send(failure(why));
            }
            Err(e) => {
                let _ = events.send(failure(format!("the builder failed: {e}")));
                return;
            }
        }
    }
}

/// Keeps a move the builder just made as the channel's last, for `undo`.
/// A move that replaced nothing leaves nothing to go back to.
fn keep_for_undo(
    ledger: &Ledger,
    to: &Manifest,
    moves: &Moves,
    moved: &SetChannelReply,
) -> std::io::Result<()> {
    let replaced = moved.previous.as_deref().and_then(|v| Version::new(v).ok());
    ledger.record(
        to.kind(),
        to.name(),
        &moves.channel,
        replaced.map(|replaced| Moved {
            to: to.version().clone(),
            replaced,
            seq: moved.seq,
        }),
    )
}

async fn publish(
    depot: &Depot,
    work: &Work,
    manifest: &Manifest,
    blobs: &[kuri_pub::Digest],
    moves: &Moves,
) -> Result<SetChannelReply, Fault> {
    depot.put_missing(blobs, |d| work.blobs().path(d)).await?;
    depot.publish(manifest).await?;
    depot
        .set_channel(manifest, &moves.channel, moves.expect)
        .await
}

/// Writes the events as they come, and ends the builder's side after the
/// last.
async fn write_events(
    mut send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
    mut events: mpsc::UnboundedReceiver<Event>,
) {
    while let Some(event) = events.recv().await {
        // Every event the builder makes fits; one that did not would be a
        // bug here, and the person still learns that something failed.
        let bytes = event
            .encode()
            .or_else(|_| failure("an event too large to send".into()).encode());
        let Ok(bytes) = bytes else { continue };
        if send.write_all(&bytes).await.is_err() {
            // The person's side is gone; the work goes on to its end, and
            // its result is where any front end finds it.
            while events.recv().await.is_some() {}
            return;
        }
    }
    let _ = send.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_always_fits_its_item() {
        for why in [
            "short".to_owned(),
            format!("the agent stopped:\n{}", "é".repeat(40 * 1024)),
            "x".repeat(chat::MAX_ITEM * 2),
        ] {
            let event = failure(why.clone());
            event.encode().expect("it fits");
            let Event::Failed(said) = event else { panic!() };
            assert!(said.len() <= chat::MAX_SAY);
            assert_eq!(said.get(..5), why.get(..5), "the head is kept");
            assert_eq!(
                said.get(said.len() - 4..),
                why.get(why.len() - 4..),
                "the tail is kept"
            );
        }
    }
}
