//! Setup's own methods: what an owner asks of it, from the setup page or the
//! native app, as the Kuri Link app [`setup::APP`].
//!
//! **Who** asks is what the gateway's claims say, as in every service: a
//! person of the household, an owner, on a device paired as `app` or `setup`.
//! The app's page and a preview are refused though their person is an owner,
//! since the builder may have written what runs in them. An agent and a
//! service are no one's device. The gateway's scopes say all this first; it
//! is checked here again, so a device paired too widely by hand is refused.
//! Whether the person is an owner is then checked a third time, against the
//! household itself, as the change is made ([`Handle`]).
//!
//! Two methods are for anyone in the home. A device of a person may ask which
//! apps it may use ([`setup::APPS`]), and is told of no one else's. Their
//! app or setup page may ask for a ticket to look at what was made for them
//! ([`setup::LOOK_TICKET`]), and gets one for no one else.
//!
//! Whoever runs the machine setup is on asks the same through
//! [`local`](crate::local), as no person at all: the installer has to write
//! the first owner before there is one.

use std::sync::Arc;
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Service, Value};
use kuri_pub::args::{self, Args};
use kuri_pub::methods::Empty;
use kuri_pub::setup::{
    self, AddAgentArgs, AddLibraryArgs, AddPersonArgs, AgentArgs, AgentItem, Apps, DeviceArgs,
    DeviceItem, GiveArgs, Household, Issued, LibraryFolders, Made, Pages, PairArgs, PersonArgs,
    PersonItem, ServiceArgs, ServiceItem, SetDisplayArgs, SetMinorArgs, SetOwnerArgs, TicketArgs,
    TicketItem, To, WaitingItem,
};
use kuri_pub::{Code, Fault, access};
use serde::Serialize;

use crate::catalog::Catalog;
use crate::household::{Change, Device, Role};
use crate::runner::{Handle, Paired, View};

/// How long a device the gateway lets in, and setup does not have yet, is
/// waited for: it is a moment, as setup lets it in itself.
const DEVICE_WAIT: Duration = Duration::from_secs(5);

/// How long a change's answer waits for it to be done. Most are at once; one
/// that waits for a service that is off is answered `done: false`.
const DONE_WAIT: Duration = Duration::from_secs(5);

/// Setup, as those who ask it for something reach it. Cheap to clone.
#[derive(Clone)]
pub struct Setup {
    handle: Handle,
    catalog: Catalog,
    pages: Pages,
}

/// What a method answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Reply {
    /// To [`APPS`](setup::APPS).
    Apps(Apps),
    /// To [`HOUSEHOLD`](setup::HOUSEHOLD).
    Household(Household),
    /// To a change.
    Made(Made),
    /// To [`PAIR`](setup::PAIR) and [`LOOK_TICKET`](setup::LOOK_TICKET).
    Issued(Issued),
    /// To [`ADD_LIBRARY`](setup::ADD_LIBRARY).
    Library(LibraryFolders),
}

/// A method's arguments, in the form they came in.
pub trait Form: Send {
    /// The arguments as a `T`; why they are none.
    fn read<T: Args>(self) -> Result<T, String>;
}

impl Form for Value {
    fn read<T: Args>(self) -> Result<T, String> {
        args::read(self).map_err(|e| e.to_string())
    }
}

/// From this machine, and read just the same.
impl Form for serde_json::Value {
    fn read<T: Args>(self) -> Result<T, String> {
        Value::serialized(&self)
            .map_err(|e| e.to_string())
            .and_then(Form::read)
    }
}

/// The owner who is calling, as the claims say.
fn owner(caller: &Caller) -> Result<String, Fault> {
    let refused = |why: &str| Err(Fault::new(Code::NotOwner, why));
    let Some(person) = caller.person() else {
        return refused("only a person's device may ask setup for anything");
    };
    if !access::decides(&caller.claims) {
        return refused("only an owner sets the home up, on the setup page or in the native app");
    }
    Ok(person.as_str().to_owned())
}

impl Setup {
    /// What `handle` reaches, in a home whose services are `catalog`'s and
    /// whose pages are opened at `pages`.
    pub fn new(handle: Handle, catalog: Catalog, pages: Pages) -> Setup {
        Setup {
            handle,
            catalog,
            pages,
        }
    }

    /// What `method` answers to the owner `by`, or to whoever runs this
    /// machine. Who `by` is has been checked.
    pub async fn answer(
        &self,
        by: Option<&str>,
        method: &str,
        args: impl Form,
    ) -> Result<Reply, Fault> {
        let change = match method {
            setup::HOUSEHOLD => {
                let Empty {} = read(args)?;
                return Ok(Reply::Household(self.household(&self.handle.view())));
            }
            setup::APPS | setup::LOOK_TICKET => {
                return Err(Fault::new(
                    Code::NoPerson,
                    "only a device of a person may ask for this",
                ));
            }
            setup::PAIR => return self.pair(by, read(args)?).await.map(Reply::Issued),
            setup::ADD_LIBRARY => {
                let new: AddLibraryArgs = read(args)?;
                let made = self.handle.add_library(by, new).await;
                return made.map(Reply::Library);
            }
            setup::ADD_PERSON => {
                let AddPersonArgs {
                    person,
                    minor,
                    owner,
                } = read(args)?;
                Change::AddPerson {
                    person,
                    minor,
                    owner,
                }
            }
            setup::REMOVE_PERSON => {
                let PersonArgs { person } = read(args)?;
                Change::RemovePerson { person }
            }
            setup::SET_MINOR => {
                let SetMinorArgs { person, minor } = read(args)?;
                Change::SetMinor { person, minor }
            }
            setup::SET_OWNER => {
                let SetOwnerArgs { person, owner } = read(args)?;
                Change::SetOwner { person, owner }
            }
            setup::SET_DISPLAY => {
                let SetDisplayArgs { name, display } = read(args)?;
                Change::SetDisplay { name, display }
            }
            setup::ADD_AGENT => {
                let AddAgentArgs { person, agent } = read(args)?;
                Change::AddAgent { agent, person }
            }
            setup::REMOVE_AGENT => {
                let AgentArgs { agent } = read(args)?;
                Change::RemoveAgent { agent }
            }
            setup::ADD_SERVICE => {
                let ServiceArgs { service } = read(args)?;
                Change::AddService { service }
            }
            setup::REMOVE_SERVICE => {
                let ServiceArgs { service } = read(args)?;
                Change::RemoveService { service }
            }
            setup::GIVE => {
                let GiveArgs { person, service } = read(args)?;
                Change::Grant { person, service }
            }
            setup::TAKE_BACK => {
                let GiveArgs { person, service } = read(args)?;
                Change::Revoke { person, service }
            }
            setup::WITHDRAW => {
                let TicketArgs { ticket } = read(args)?;
                Change::WithdrawTicket { ticket }
            }
            setup::UNPAIR => {
                let DeviceArgs { device } = read(args)?;
                let key: Result<kuri_link::PeerId, _> = device.parse();
                let key = key.map_err(|e| {
                    Fault::new(Code::BadName, format!("{device:?} is no device's key: {e}"))
                })?;
                let device = key.to_string();
                Change::RemoveDevice { device }
            }
            _ => {
                return Err(Fault::new(
                    Code::NotFound,
                    format!("setup has no method {method}"),
                ));
            }
        };
        let number = self.handle.change(by, change).await?;
        let done = self.handle.done(number, DONE_WAIT).await;
        Ok(Reply::Made(Made { number, done }))
    }

    /// The device that is calling, by the key the gateway vouches for, if the
    /// household has it as what the gateway says it is; with where things
    /// stand.
    async fn device(&self, caller: &Caller) -> Result<(String, Arc<View>), Fault> {
        let (Some(key), Some(person), Some(role)) = (caller.peer(), caller.person(), caller.role())
        else {
            return Err(no_ones());
        };
        let key = key.to_string();
        let held = |view: &Arc<View>| {
            let device = view.home.devices.get(&key);
            let theirs = device.is_some_and(|device| {
                device.person == person.as_str() && device.role.as_str() == role.as_str()
            });
            theirs && !view.astray.contains(&key)
        };
        let mut views = self.handle.views();
        let shown = tokio::time::timeout(DEVICE_WAIT, views.wait_for(held)).await;
        let Ok(Ok(view)) = shown else {
            return Err(no_ones());
        };
        Ok((key, Arc::clone(&view)))
    }

    /// Which apps the device that is calling may use.
    async fn apps(&self, caller: &Caller, args: Value) -> Result<Apps, Fault> {
        let (key, view) = self.device(caller).await?;
        let Empty {} = read(args)?;
        let apps = view.apps.get(&key).ok_or_else(no_ones)?;
        Ok(Apps {
            apps: apps.iter().cloned().collect(),
        })
    }

    /// A ticket for a preview page of the caller's person, whoever they are.
    async fn look(&self, caller: &Caller, args: Value) -> Result<Issued, Fault> {
        let (key, view) = self.device(caller).await?;
        let Empty {} = read(args)?;
        let origin = self.pages.preview.first();
        let shown = view.home.services.contains(access::PREVIEWER);
        let Some(origin) = origin.filter(|_| shown) else {
            return Err(Fault::new(
                Code::NotFound,
                "this home has no preview page: it does not run the previewer, which \
                 comes with the builder, or has no address for it",
            ));
        };
        let paired = self.handle.preview(&key, origin).await?;
        Ok(self.issued(paired, Some(origin)).await)
    }

    async fn pair(&self, by: Option<&str>, args: PairArgs) -> Result<Issued, Fault> {
        let PairArgs {
            person,
            role,
            agent,
            origin,
        } = args;
        let role = Role::try_from(role).map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        let origin = self.origin(role, origin)?;
        let device = Device {
            person,
            role,
            agent,
        };
        let at = origin.as_deref().unwrap_or_default();
        let paired = self.handle.pair(by, device, at).await?;
        Ok(self.issued(paired, origin.as_deref()).await)
    }

    /// What is told of a ticket, for a page at `origin` if it is a page's.
    async fn issued(&self, paired: Paired, origin: Option<&str>) -> Issued {
        let ticket = paired.ticket.to_string();
        Issued {
            number: paired.number,
            done: self.handle.done(paired.number, DONE_WAIT).await,
            // After the `#`, which a browser sends to no server.
            link: origin.map(|origin| format!("{origin}/#{ticket}")),
            name: paired.ticket.id(),
            ticket,
            expires: millis(paired.expires),
        }
    }

    /// Where the page of a device paired as `role` is opened, `asked` if it
    /// is one of its addresses; nowhere for what is no page.
    fn origin(&self, role: Role, asked: Option<String>) -> Result<Option<String>, Fault> {
        let refused = |why: String| Err(Fault::new(Code::BadName, why));
        let origins = match role {
            Role::Setup => &self.pages.setup,
            Role::Page => &self.pages.page,
            Role::Preview => &self.pages.preview,
            Role::App | Role::Agent => {
                return match asked {
                    None => Ok(None),
                    Some(_) => refused(format!("a device paired as {role} is no page")),
                };
            }
        };
        match asked {
            Some(asked) if origins.contains(&asked) => Ok(Some(asked)),
            Some(asked) => refused(format!("the {role} page is not at {asked:?}")),
            None => match origins.first() {
                Some(first) => Ok(Some(first.clone())),
                None => refused(format!("this home has no address for the {role} page")),
            },
        }
    }

    /// The household as `view` shows it.
    fn household(&self, view: &View) -> Household {
        let persons = view.home.persons.iter().map(|(person, resident)| {
            let devices = view.home.devices.iter();
            let devices = devices.filter(|(_, device)| device.person == *person);
            let tickets = view.home.tickets.iter();
            let tickets = tickets.filter(|(_, ticket)| ticket.pairs.person == *person);
            let agents = view.home.agents.iter();
            let agents = agents.filter(|(_, agent)| agent.person == *person);
            PersonItem {
                person: person.clone(),
                display: resident.display.clone(),
                minor: resident.minor,
                owner: resident.owner,
                agents: agents
                    .map(|(name, agent)| AgentItem {
                        agent: name.clone(),
                        display: agent.display.clone(),
                    })
                    .collect(),
                services: resident.given.iter().cloned().collect(),
                devices: devices
                    .map(|(key, device)| DeviceItem {
                        device: key.clone(),
                        role: device.role.into(),
                        agent: device.agent.clone(),
                        paired: !view.astray.contains(key),
                    })
                    .collect(),
                tickets: tickets
                    .map(|(name, ticket)| TicketItem {
                        ticket: name.clone(),
                        role: ticket.pairs.role.into(),
                        agent: ticket.pairs.agent.clone(),
                        expires: millis(ticket.expires),
                    })
                    .collect(),
            }
        });
        let runs = &view.home.services;
        // One the log has and this setup does not know can still be removed.
        let mut services: Vec<String> = self.catalog.names().map(str::to_owned).collect();
        services.extend(runs.iter().filter(|s| !self.catalog.knows(s)).cloned());
        services.sort_unstable();
        Household {
            number: view.number,
            done: view.done,
            persons: persons.collect(),
            services: services
                .into_iter()
                .map(|service| {
                    let added = runs.contains(&service);
                    let there = view.there.get(&service).filter(|_| added);
                    ServiceItem {
                        added,
                        runs: added && there.is_none_or(|stood| stood.runs),
                        given: self.catalog.is_given(&service),
                        why: there.and_then(|stood| stood.why.clone()),
                        needs: there.and_then(|stood| stood.needs.clone()),
                        service,
                    }
                })
                .collect(),
            pages: self.pages.clone(),
            waiting: waiting(view),
            trouble: view.trouble.clone(),
        }
    }
}

/// What the changes that are not done wait for.
fn waiting(view: &View) -> Vec<WaitingItem> {
    let forgets = view.owed.iter().map(|(forget, why)| WaitingItem {
        number: forget.number,
        service: forget.service.clone(),
        to: To::Forget,
        person: Some(forget.person.clone()),
        why: why.clone(),
    });
    let there = view.there.iter().filter_map(|(service, stood)| {
        Some(WaitingItem {
            number: stood.owed?,
            service: service.clone(),
            to: match view.home.services.contains(service) {
                true => To::Start,
                false => To::Stop,
            },
            person: None,
            why: stood.why.clone(),
        })
    });
    forgets.chain(there).collect()
}

/// The refusal of a device the household does not hold as what it says.
fn no_ones() -> Fault {
    Fault::new(Code::NoPerson, "this device is no one's in this home")
}

fn read<T: Args>(args: impl Form) -> Result<T, Fault> {
    args.read().map_err(|why| Fault::new(Code::BadName, why))
}

fn millis(secs: u64) -> u64 {
    secs.saturating_mul(1000)
}

impl Service for Setup {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if !access::PUB_SETUP.iter().any(|m| m.name == method) {
                return Err(AppError::NoSuchMethod(method));
            }
            let answered = match method.as_str() {
                setup::APPS => self.apps(&caller, args).await.map(Reply::Apps),
                setup::LOOK_TICKET => self.look(&caller, args).await.map(Reply::Issued),
                _ => match owner(&caller) {
                    Ok(by) => self.answer(Some(&by), &method, args).await,
                    Err(e) => Err(e),
                },
            };
            let reply = answered.map_err(|f| AppError::Failed(f.to_string()))?;
            Value::serialized(&reply).map_err(|e| AppError::Failed(format!("storage: {e}")))
        })
    }

    fn method_names(&self) -> Vec<String> {
        let names = access::PUB_SETUP.iter().map(|m| m.name);
        names.map(str::to_owned).collect()
    }
}
