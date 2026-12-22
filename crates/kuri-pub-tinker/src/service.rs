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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Person, Service, Value};
use kuri_pub::access::{self, Method};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::tinker::{
    self, AnswerArgs, FOLLOW_SECS, FollowArgs, Item, LinkArgs, MAX_TEXT, STILL_SECS, SayArgs,
    StopArgs, Welcome,
};
use kuri_pub::told::{OfPerson, TOLD, Told, ToldReply};
use kuri_pub::{Code, Fault};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::host::{Events, Host};
use crate::links::Links;
use crate::words::Words;

/// How many may follow one conversation at once: a person's devices, with
/// room for connections that broke and are not known to have.
pub const FOLLOWERS: usize = 8;

/// The longest name of a question, a turn or a log. The assistant's own are
/// a few letters.
const MAX_NAME: usize = 256;

/// The methods of a bridge whose people link their assistants.
const LINKS: [&str; 3] = [tinker::LINK, tinker::LINKING, tinker::STOP_LINKING];

/// Whose assistants there are.
#[derive(Debug, Clone)]
pub enum Assistants {
    /// Those of the owners who linked theirs.
    Linked(Arc<Links>),
    /// These people's.
    Written(BTreeMap<String, Host>),
}

/// The bridge.
#[derive(Debug, Clone)]
pub struct Bridge {
    assistants: Assistants,
    /// By person, what there is of their conversation here.
    people: Arc<Mutex<BTreeMap<String, Arc<Here>>>>,
    /// How long one `follow` lasts, and how often a quiet one says so.
    lasts: Duration,
    still: Duration,
}

/// What the bridge has of one person's conversation while it runs.
#[derive(Debug)]
struct Here {
    /// The places to follow it.
    places: Arc<Semaphore>,
    /// What they said. Locked while more is handed over, so that it is held in
    /// the order in which the assistant got it, and nobody asks for it between
    /// the two.
    words: tokio::sync::Mutex<Words>,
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
    pub fn new(assistants: Assistants) -> Bridge {
        let secs = Duration::from_secs;
        Bridge::with_times(assistants, secs(FOLLOW_SECS), secs(STILL_SECS))
    }

    /// The same, whose `follow` lasts `lasts` and says every `still` that
    /// it is there.
    pub fn with_times(assistants: Assistants, lasts: Duration, still: Duration) -> Bridge {
        Bridge {
            assistants,
            people: Arc::default(),
            lasts,
            still,
        }
    }

    /// Whether it answers `method` to a `call`.
    fn answers(&self, method: &str) -> bool {
        tinker::CALLS.contains(&method)
            && (matches!(self.assistants, Assistants::Linked(_)) || !LINKS.contains(&method))
    }

    /// The person who asks, if the assistant is to hear them.
    fn person(caller: &Caller) -> Result<Person, Fault> {
        let person = caller.person().ok_or_else(|| {
            Fault::new(
                Code::NoPerson,
                "this device is no one's: the assistant speaks with its own person",
            )
        })?;
        // Never from a page: the assistant can change those.
        if !access::decides(&caller.claims) {
            return Err(Fault::new(
                Code::ReadOnly,
                "the assistant speaks with an owner, in the app or on the setup page",
            ));
        }
        Ok(person)
    }

    /// Where `person`'s own conversation is.
    fn host(&self, person: &str) -> Result<Host, Fault> {
        let host = match &self.assistants {
            Assistants::Linked(links) => links.host(person),
            Assistants::Written(hosts) => hosts.get(person).cloned(),
        };
        host.ok_or_else(|| Fault::new(Code::NotLinked, format!("{person} has no assistant here")))
    }

    /// What there is here of `person`'s conversation, who has one.
    fn here(&self, person: &str) -> Arc<Here> {
        let new = || {
            Arc::new(Here {
                places: Arc::new(Semaphore::new(FOLLOWERS)),
                words: Default::default(),
            })
        };
        let mut people = self.people();
        people.entry(person.to_owned()).or_insert_with(new).clone()
    }

    fn people(&self) -> MutexGuard<'_, BTreeMap<String, Arc<Here>>> {
        self.people.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `person` said that the assistant at `host` is at work on now. The
    /// words are the ones that were said here: of the assistant's program it
    /// is only asked which.
    async fn told(&self, person: &str, host: &Host) -> Result<Option<Told>, Fault> {
        let here = self.here(person);
        let mut words = here.words.lock().await;
        let Some((log, since)) = words.since() else {
            return Ok(None);
        };
        let message = host.at_work(log, since).await?;
        Ok(message.and_then(|message| words.told(&message)))
    }

    /// What another service of the home asks, of a person it names: setup,
    /// to keep nothing more of them, and the builder, what they told the
    /// assistant that it is at work on now.
    async fn serve(&self, caller: &Caller, method: &str, args: Value) -> Result<Value, Fault> {
        let serves = Method::of(access::TINKER, method);
        let service = caller.service();
        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {
            let why = "a service of the home asks this, and no one else";
            return Err(Fault::new(Code::ReadOnly, why));
        }
        if method == TOLD {
            let OfPerson { person, agent } = read(method, args)?;
            let host = self.host(&person)?;
            // Beside another agent's change they would pass for what that
            // one was asked for.
            let told = if host.agent == Some(agent) {
                self.told(&person, &host).await?
            } else {
                None
            };
            return encoded(&ToldReply { told });
        }
        let ForgetArgs { person, number } = read(method, args)?;
        if let Assistants::Linked(links) = &self.assistants {
            links.forget(&person, number).await?;
        }
        let here = self.people().get(&person).cloned();
        if let Some(here) = here {
            here.words.lock().await.forget();
        }
        Ok(Value::Null)
    }

    async fn answer(&self, caller: &Caller, method: &str, args: Value) -> Result<Value, Fault> {
        if [FORGET, TOLD].contains(&method) {
            return self.serve(caller, method, args).await;
        }
        let person = Bridge::person(caller)?;
        if let (Assistants::Linked(links), true) = (&self.assistants, LINKS.contains(&method)) {
            let LinkArgs {} = read(method, args)?;
            let person = person.as_str();
            return encoded(&match method {
                tinker::LINK => links.ask(person).await?,
                tinker::LINKING => links.stands(person),
                _ => links.take_back(person),
            });
        }
        let host = self.host(person.as_str())?;
        match method {
            tinker::SAY => {
                let SayArgs { log, text } = read(method, args)?;
                short("log", &log)?;
                if text.trim().is_empty() {
                    return Err(Fault::new(Code::BadName, "this says nothing"));
                }
                if text.len() > MAX_TEXT {
                    let why = format!("{} bytes, over {MAX_TEXT}", text.len());
                    return Err(Fault::new(Code::TooLarge, why));
                }
                let here = self.here(person.as_str());
                let mut words = here.words.lock().await;
                let (said, since) = host.say(&log, &text).await?;
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let told = Told {
                    text,
                    at: now.map_or(0, |now| now.as_millis() as u64),
                    cut: false,
                };
                words.hold(&log, since, told, &said);
                encoded(&said)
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
        let person = Bridge::person(caller)?;
        let host = self.host(person.as_str())?;
        let args: FollowArgs = read(tinker::FOLLOW, args)?;
        if let Some(log) = &args.log {
            short("log", log)?;
        }
        let places = self.here(person.as_str()).places.clone();
        let place = places.try_acquire_owned().map_err(|_| {
            let why = format!("{FOLLOWERS} devices follow this conversation already");
            Fault::new(Code::Busy, why)
        })?;
        let (welcome, events) = host.follow(&args).await?;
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
            if !self.answers(&method) {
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
        let calls = tinker::CALLS.into_iter().filter(|m| self.answers(m));
        calls.chain([tinker::FOLLOW]).map(str::to_owned).collect()
    }
}
