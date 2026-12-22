//! The bridge as the Kuri Link app `pub-tinker`: who may see which
//! conversation, and speak in it.
//!
//! **Who** is what the gateway's claims say, as in every service: a person
//! reaches their own conversation, and an argument names none. They must be
//! an owner, on a device paired as the native app or the setup page. The
//! assistant acts with its person's files and logins, and what it says may
//! be anything it read; the home's other pages are code it can change, and
//! one that spoke here would let that code give it orders.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Role, Service, Value};
use kuri_pub::tinker::{
    self, AnswerArgs, FOLLOW_SECS, FollowArgs, Item, MAX_TEXT, STILL_SECS, SayArgs, StopArgs,
    Welcome,
};
use kuri_pub::{Code, Fault, access};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::host::{Events, Host};

/// How many may follow one conversation at once: a person's devices, with
/// room for connections that broke and are not known to have.
pub const FOLLOWERS: usize = 8;

/// The longest name of a question, a turn or a log. The assistant's own are
/// a few letters.
const MAX_NAME: usize = 256;

/// The bridge.
#[derive(Debug, Clone)]
pub struct Bridge {
    persons: Arc<BTreeMap<String, Conversation>>,
    /// How long one `follow` lasts, and how often a quiet one says so.
    lasts: Duration,
    still: Duration,
}

#[derive(Debug)]
struct Conversation {
    host: Host,
    followers: Arc<Semaphore>,
}

fn is_owner_device(caller: &Caller) -> bool {
    // Never a page: the assistant can change those.
    matches!(caller.role(), Some(Role::App | Role::Setup)) && access::is_owner(&caller.claims)
}

fn read<T: DeserializeOwned>(method: &str, args: Value) -> Result<T, Fault> {
    args.deserialized()
        .map_err(|e| Fault::new(Code::BadName, format!("{method}: {e}")))
}

fn short(what: &str, name: &str) -> Result<(), Fault> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(Fault::new(Code::BadName, format!("this names no {what}")));
    }
    Ok(())
}

fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

fn encoded<T: serde::Serialize>(reply: &T) -> Result<Value, Fault> {
    Value::serialized(reply).map_err(|e| Fault::new(Code::Storage, e.to_string()))
}

impl Bridge {
    /// A bridge to each person's conversation.
    pub fn new(hosts: BTreeMap<String, Host>) -> Bridge {
        let secs = Duration::from_secs;
        Bridge::with_times(hosts, secs(FOLLOW_SECS), secs(STILL_SECS))
    }

    /// The same, whose `follow` lasts `lasts` and says every `still` that
    /// it is there.
    pub fn with_times(hosts: BTreeMap<String, Host>, lasts: Duration, still: Duration) -> Bridge {
        let persons = hosts.into_iter().map(|(person, host)| {
            let followers = Arc::new(Semaphore::new(FOLLOWERS));
            (person, Conversation { host, followers })
        });
        Bridge {
            persons: Arc::new(persons.collect()),
            lasts,
            still,
        }
    }

    /// The caller's own conversation.
    fn conversation(&self, caller: &Caller) -> Result<&Conversation, Fault> {
        let person = caller.person().ok_or_else(|| {
            Fault::new(
                Code::NoPerson,
                "this device is no one's: the assistant speaks with its own person",
            )
        })?;
        if !is_owner_device(caller) {
            return Err(Fault::new(
                Code::ReadOnly,
                "the assistant speaks with an owner, in the app or on the setup page",
            ));
        }
        self.persons.get(person.as_str()).ok_or_else(|| {
            let why = format!("{person} has no assistant here");
            Fault::new(Code::NotLinked, why)
        })
    }

    async fn answer(&self, caller: &Caller, method: &str, args: Value) -> Result<Value, Fault> {
        let host = &self.conversation(caller)?.host;
        match method {
            tinker::SAY => {
                let SayArgs { text } = read(method, args)?;
                if text.trim().is_empty() {
                    return Err(Fault::new(Code::BadName, "this says nothing"));
                }
                if text.len() > MAX_TEXT {
                    let why = format!("{} bytes, over {MAX_TEXT}", text.len());
                    return Err(Fault::new(Code::TooLarge, why));
                }
                encoded(&host.say(&text).await?)
            }
            tinker::ANSWER => {
                let args: AnswerArgs = read(method, args)?;
                short("log", &args.log)?;
                short("question", &args.question)?;
                encoded(&host.answer(&args).await?)
            }
            _ => {
                let args: StopArgs = read(method, args)?;
                short("log", &args.log)?;
                short("turn", &args.turn)?;
                encoded(&host.stop(&args).await?)
            }
        }
    }

    async fn follow(&self, caller: &Caller, args: Value) -> Result<Following, Fault> {
        let conversation = self.conversation(caller)?;
        let args: FollowArgs = read(tinker::FOLLOW, args)?;
        if let Some(log) = &args.log {
            short("log", log)?;
        }
        let place = conversation.followers.clone().try_acquire_owned();
        let place = place.map_err(|_| {
            let why = format!("{FOLLOWERS} devices follow this conversation already");
            Fault::new(Code::Busy, why)
        })?;
        let (welcome, events) = conversation.host.follow(&args).await?;
        Ok(Following {
            welcome,
            events,
            until: Instant::now() + self.lasts,
            still: self.still,
            _place: place,
        })
    }
}

/// A `follow` accepted.
struct Following {
    welcome: Welcome,
    events: Events,
    until: Instant,
    still: Duration,
    _place: OwnedSemaphorePermit,
}

impl Following {
    /// Writes what happens until its time is over, the host closes, or no
    /// one reads. The end says nothing of which: a reader comes back either
    /// way, and is told then if there is nothing to come back to.
    async fn run(mut self, mut send: Box<dyn AsyncWrite + Send + Unpin>) {
        let until = self.until;
        // Around the writes too: one that waits for a reader who has gone
        // is not to outlast the rest.
        let _ = tokio::time::timeout_at(until, self.write(&mut send)).await;
        let _ = tokio::time::timeout(self.still, send.shutdown()).await;
    }

    async fn write(&mut self, send: &mut Box<dyn AsyncWrite + Send + Unpin>) {
        let mut item = Item::Welcome(self.welcome.clone());
        loop {
            let Ok(bytes) = item.encode() else { return };
            if send.write_all(&bytes).await.is_err() || send.flush().await.is_err() {
                return;
            }
            item = match tokio::time::timeout(self.still, self.events.next()).await {
                Ok(Ok(Some(event))) => Item::Event(event),
                Ok(Ok(None)) => return,
                Ok(Err(why)) => {
                    eprintln!("following a conversation: {why}");
                    return;
                }
                Err(_) => Item::Still,
            };
        }
    }
}

impl Service for Bridge {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if ![tinker::SAY, tinker::ANSWER, tinker::STOP].contains(&method.as_str()) {
                return Err(AppError::NoSuchMethod(method));
            }
            // A task of its own: what the person said is handed over whole
            // though their connection ends meanwhile.
            tokio::spawn(async move { self.answer(&caller, &method, args).await })
                .await
                .map_err(|e| AppError::Failed(format!("storage: {e}")))?
                .map_err(failed)
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            if method != tinker::FOLLOW {
                return Err(AppError::NoSuchMethod(method));
            }
            let following = self.follow(&caller, args).await.map_err(failed)?;
            let run: OpenHandler =
                Box::new(move |io: Duplex| Box::pin(async move { following.run(io.send).await }));
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        [tinker::FOLLOW, tinker::SAY, tinker::ANSWER, tinker::STOP]
            .map(str::to_owned)
            .to_vec()
    }
}
