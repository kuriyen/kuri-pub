//! The previewer as the Kuri Link app `pub-preview`: who may have a link to
//! which candidate.
//!
//! **Who** is what the gateway's claims say, as in every service. The depot
//! lets the previewer read every candidate, so it is the previewer that
//! keeps each to its person and the owners: a candidate of someone else's is
//! refused in the words used for one that does not exist.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use kuri_link::{AppError, BoxFuture, Caller, Service, Value};
use kuri_pub::args::Args;
use kuri_pub::forget::{Answered, FORGET, ForgetArgs};
use kuri_pub::preview::{self, Look, LookArgs};
use kuri_pub::{Code, Digest, Fault, Kind, Name, access};
use kuri_pub_client::Pub;

use crate::files::Files;
use crate::session::{LINK, Sessions, Shown};

/// The file a page starts at.
pub const INDEX: &str = "index.html";

/// What a previewer is started with.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Where the web server listens.
    pub listen: SocketAddr,
    /// The address browsers open it at, `https://HOST`, with no path.
    pub url: String,
    /// The home's relay, `https://HOST`, the one place a candidate may
    /// connect to besides its own files.
    pub relay: String,
    /// The pages it shows candidates for.
    pub apps: Vec<(Kind, Name)>,
}

/// The previewer. Cheap to clone; every clone is the same one.
#[derive(Debug, Clone)]
pub struct Previewer {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub(crate) settings: Settings,
    pub(crate) files: Files,
    sessions: Mutex<Sessions>,
    forgotten: Mutex<Answered>,
    depot: Mutex<Option<Pub>>,
}

impl Inner {
    pub(crate) fn sessions(&self) -> MutexGuard<'_, Sessions> {
        self.sessions.lock().expect("not poisoned")
    }

    pub(crate) fn depot(&self) -> Option<Pub> {
        self.depot.lock().expect("not poisoned").clone()
    }
}

/// Whether the caller, `person`, may look at what is held for `held_for`.
fn may_look(caller: &Caller, person: &str, held_for: &str) -> bool {
    let owner = caller.role().is_some() && access::is_owner(&caller.claims);
    owner || person == held_for
}

impl Previewer {
    /// A previewer with no depot yet: it refuses every request with
    /// `storage` until [`Previewer::reach`] hands it one.
    pub fn new(settings: Settings, files: Files) -> Previewer {
        Previewer {
            inner: Arc::new(Inner {
                settings,
                files,
                sessions: Mutex::default(),
                forgotten: Mutex::default(),
                depot: Mutex::default(),
            }),
        }
    }

    /// The depot, as the service `previewer` reaches it.
    pub fn reach(&self, depot: Pub) {
        *self.inner.depot.lock().expect("not poisoned") = Some(depot);
    }

    /// Forgets the links and sessions that are over, and the files only
    /// they needed.
    pub fn sweep(&self) {
        let mut sessions = self.inner.sessions();
        sessions.sweep(Instant::now());
        let files = sessions.all().flat_map(|m| m.files());
        let keep: BTreeSet<Digest> = files.map(|f| f.digest.clone()).collect();
        self.inner.files.keep_only(&keep);
    }

    async fn look(&self, caller: &Caller, args: LookArgs) -> Result<Look, Fault> {
        let person = caller.person().ok_or_else(|| {
            Fault::new(
                Code::NoPerson,
                "this device is no one's: pair it for a person to look at their candidates",
            )
        })?;
        let LookArgs {
            kind,
            name,
            version,
        } = args;
        let settings = &self.inner.settings;
        if !settings.apps.iter().any(|(k, n)| *k == kind && *n == name) {
            return Err(Fault::new(
                Code::NotFound,
                format!("candidates for {kind}/{name} are not shown here"),
            ));
        }
        let depot = self.inner.depot();
        let depot = depot.ok_or_else(|| Fault::new(Code::Storage, "pub is out of reach"))?;
        let versions = depot.version_items(&kind, &name).await?;
        let held = versions
            .iter()
            .find(|v| v.version == version.as_str())
            .and_then(|v| v.held_for.as_deref());
        let Some(held_for) = held.filter(|p| may_look(caller, person.as_str(), p)) else {
            return Err(Fault::new(
                Code::NotFound,
                format!("no candidate {version} of {kind}/{name} for {person}"),
            ));
        };
        let manifest = depot.manifest(&kind, &name, &version).await?;
        if !manifest.files().iter().any(|f| f.path == INDEX) {
            return Err(Fault::new(
                Code::BadManifest,
                format!("{version} of {kind}/{name} has no {INDEX}: it is no page"),
            ));
        }
        let shown = Shown {
            manifest: Arc::new(manifest),
            held_for: held_for.to_owned(),
            asked: person.as_str().to_owned(),
        };
        let link = self
            .inner
            .sessions()
            .link(shown, Instant::now())
            .map_err(|e| Fault::new(Code::Storage, e))?;
        Ok(Look {
            // After the `#`, which a browser sends to no server: the link is
            // then in no log, and nothing that fetches it uses it up.
            url: format!("{}{}#{link}", settings.url, crate::web::OPEN),
            secs: LINK.as_secs(),
        })
    }

    /// What setup asks when a person no longer has pub, once the depot has
    /// answered the same: their links and sessions end, and those in which
    /// an owner looks at a candidate made for them.
    fn forget(&self, caller: &Caller, args: &ForgetArgs) -> Result<(), Fault> {
        let serves = access::Method::of(access::PREVIEW, FORGET);
        let service = caller.service();
        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {
            let why = "only the home's setup says who no longer has pub";
            return Err(Fault::new(Code::ReadOnly, why));
        }
        let mut forgotten = self.inner.forgotten.lock().expect("not poisoned");
        if forgotten.is_new(args) {
            self.inner.sessions().forget(&args.person);
            self.sweep();
        }
        Ok(())
    }
}

fn parse<T: Args>(method: &str, args: Value) -> Result<T, Fault> {
    kuri_pub::args::read(args).map_err(|e| Fault::new(Code::BadName, format!("{method}: {e}")))
}

fn failed(fault: Fault) -> AppError {
    AppError::Failed(fault.to_string())
}

impl Service for Previewer {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            match method.as_str() {
                preview::LOOK => {
                    let args = parse(preview::LOOK, args).map_err(failed)?;
                    let look = self.look(&caller, args).await.map_err(failed)?;
                    Value::serialized(&look).map_err(|e| AppError::Failed(format!("storage: {e}")))
                }
                FORGET => {
                    let args = parse(FORGET, args).map_err(failed)?;
                    self.forget(&caller, &args).map_err(failed)?;
                    Ok(Value::Null)
                }
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}
