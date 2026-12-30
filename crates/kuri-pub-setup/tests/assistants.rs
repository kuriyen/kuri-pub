//! A home whose people each have an assistant of the same name, with the
//! programs a home runs: this crate's, Kuri Link's gateway and kuri-dot. Only
//! what the assistants use, the builder, is a stand-in.
//!
//! Neither program is a dependency. `KURI_LINK_GATEWAY` names the first,
//! 0.8.0 or later, and `KURI_DOT` the second, one that takes an agent's
//! ticket, has `chat.forget`, and serves calendars and notes.
//!
//! ```text
//! KURI_LINK_GATEWAY=…/kuri-link-gateway KURI_DOT=…/kuri-dot \
//!     cargo test -p kuri-pub-setup --test assistants -- --ignored
//! ```
//!
//! One test needs a log that says a minor may have programs act for them. If
//! the kuri-dot that `KURI_DOT` names lets no one say so any more,
//! `KURI_DOT_BEFORE` names one that did.

mod programs;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Client, Node, NodeKey, Service, Value};
use kuri_pub::access::{self, MethodKind};
use kuri_pub::setup::{self, Household, Issued, Made};
use kuri_pub_setup::catalog::Catalog;
use kuri_pub_setup::gateway::Socket;
use kuri_pub_setup::household::Change;
use kuri_pub_setup::link::Services;
use kuri_pub_setup::log::Log;
use serde_json::json;
use tokio::sync::Notify;

use programs::{Phone, Program, Setup, behind, soon};

/// The builder's app for `app/kuri-pub`.
const BUILD: &str = "pub-build:app:kuri-pub";
/// What the bridge calls everyone's assistant.
const NAME: &str = "tinker";
/// The variable that names the home's kuri-dot.
const DOT: &str = "KURI_DOT";
/// The one that names a kuri-dot which let a log say that a minor may have
/// one, if the home's own does not.
const DOT_BEFORE: &str = "KURI_DOT_BEFORE";

/// The builder, which counts what it was asked, by the agent that did and
/// whom it acts for.
#[derive(Clone, Default)]
struct Builder(Arc<Mutex<BTreeMap<(String, String), u32>>>);

impl Service for Builder {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        _method: String,
        _args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            if let Some(agent) = caller.agent() {
                let (name, person) = (agent.name.to_string(), agent.acts_for.to_string());
                *self.0.lock().unwrap().entry((name, person)).or_default() += 1;
            }
            Ok(Value::Null)
        })
    }
}

/// Whether the builder does what this one asks on `builder`.
async fn works(builder: &Client) -> bool {
    let mut its = access::BUILD.iter().filter(|m| m.kind == MethodKind::Agent);
    let method = its.next().expect("the builder has a method for one").name;
    answers(builder, method).await
}

/// Whether `method` is answered on `client`, and not refused.
async fn answers(client: &Client, method: &str) -> bool {
    let asked = client.call(method, Value::Map(Vec::new()));
    let asked = tokio::time::timeout(Duration::from_secs(10), asked);
    asked.await.is_ok_and(|answer| answer.is_ok())
}

/// Whether `device` can use `method` of `app` on a connection of its own.
async fn can(device: &Phone, app: &str, method: &str) -> bool {
    match device.app(app).await {
        Ok(client) => answers(&client, method).await,
        Err(_) => false,
    }
}

/// Someone's assistant, on the connection it has.
struct Assistant {
    device: Phone,
    builder: Client,
}

/// A home with an owner, ana, who has their phone.
struct Home {
    ana: Phone,
    builder: Builder,
    _behind: Node,
    _setup: Setup,
    _programs: [Program; 2],
    _scratch: tempfile::TempDir,
}

impl Home {
    async fn new() -> Home {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("gateway");
        let gateway = programs::gateway(&dir);
        let control = Socket::of(&dir);
        let dot = programs::kuri_dot(DOT, &control, &scratch.path().join("dot")).await;
        let builder = Builder::default();
        let behind = behind(&control, BUILD, builder.clone()).await;
        let mut setup = Setup::of(scratch.path(), &dir, "");
        setup.start();

        // The builder is written down before there is anyone, and so is chat,
        // which no one asked for.
        let service = json!({"service": "builder"});
        soon("the household's log is read", async || {
            setup
                .ask::<Made>(setup::ADD_SERVICE, service.clone())
                .is_ok()
        })
        .await;
        let household: Household = setup.ask(setup::HOUSEHOLD, json!({})).unwrap();
        let has = |service: &str| {
            let mut services = household.services.iter();
            services.any(|item| item.service == service && item.added)
        };
        assert!(has("builder") && has("chat") && !has("pub"));

        let ana_is = json!({"person": "ana", "minor": false, "owner": true});
        setup.ask::<Made>(setup::ADD_PERSON, ana_is).unwrap();
        let phone = json!({"person": "ana", "role": "app"});
        let issued: Issued = setup.ask(setup::PAIR, phone).unwrap();
        let mut ana = Phone::new().await;
        ana.redeem(&issued).await;
        soon("ana's phone reaches setup", async || {
            let household = ana.asks::<Household>(setup::HOUSEHOLD, json!({}));
            household.await.is_ok()
        })
        .await;
        Home {
            ana,
            builder,
            _behind: behind,
            _setup: setup,
            _programs: [gateway, dot],
            _scratch: scratch,
        }
    }

    /// A program that acts for `person`, paired as `agent`.
    async fn agent(&self, person: &str, agent: &str) -> Phone {
        let mut device = Phone::new().await;
        let args = json!({"person": person, "role": "agent", "agent": agent});
        self.ana.pair(&mut device, args).await;
        device
    }

    async fn assistant(&self, person: &str) -> Assistant {
        let device = self.agent(person, NAME).await;
        let builder = device.app(BUILD).await.unwrap();
        Assistant { device, builder }
    }
}

async fn within(test: impl Future<Output = ()>) {
    let whole = tokio::time::timeout(Duration::from_secs(300), test);
    whole.await.expect("within five minutes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the programs named by KURI_LINK_GATEWAY and KURI_DOT"]
async fn each_ones_assistant_goes_when_theirs_does() {
    within(assistants()).await;
}

async fn assistants() {
    let home = Home::new().await;
    let ana = &home.ana;

    // Everyone has the builder, and every adult an assistant, all called the
    // same. Cy is a minor, and has none.
    let anas = home.assistant("ana").await;
    let mut theirs = BTreeMap::new();
    for (person, minor) in [("bo", false), ("cy", true), ("dee", false)] {
        ana.make(setup::ADD_PERSON, json!({"person": person, "minor": minor}))
            .await;
        let builder = json!({"person": person, "service": "builder"});
        ana.make(setup::GIVE, builder).await;
        if minor {
            has_no_agent(ana, person).await;
        } else {
            theirs.insert(person, home.assistant(person).await);
        }
    }

    // Used at once, each is its own person's.
    for _ in 0..20 {
        let builder = |person: &str| &theirs[person].builder;
        let all = tokio::join!(
            works(&anas.builder),
            works(builder("bo")),
            works(builder("dee"))
        );
        assert_eq!(all, (true, true, true));
    }
    let used = home.builder.0.lock().unwrap().clone();
    let each = ["ana", "bo", "dee"].map(|p| ((NAME.to_owned(), p.to_owned()), 20));
    assert_eq!(used, BTreeMap::from(each));

    // One goes with its person, and one as its person is made a minor. It is
    // refused at once, on the connection it has and on another, and everyone
    // else's goes on.
    for (person, method, args) in [
        ("bo", setup::REMOVE_PERSON, json!({"person": "bo"})),
        (
            "dee",
            setup::SET_MINOR,
            json!({"person": "dee", "minor": true}),
        ),
    ] {
        let lost = theirs.remove(person).unwrap();
        assert!(works(&lost.builder).await);
        let gone = Notify::new();
        let goes_on = async {
            let mut times = 0;
            loop {
                tokio::select! {
                    biased;
                    () = gone.notified() => return times,
                    works = works(&anas.builder) => {
                        assert!(works, "ana's goes on as {person}'s goes");
                        times += 1;
                    }
                }
            }
        };
        let goes = async {
            ana.make(method, args).await;
            assert!(!works(&lost.builder).await, "{person}'s goes at once");
            let comes_back = match lost.device.app(BUILD).await {
                Ok(builder) => works(&builder).await,
                Err(_) => false,
            };
            assert!(!comes_back, "{person}'s does not come back");
            gone.notify_one();
        };
        let (times, ()) = tokio::join!(goes_on, goes);
        assert!(times > 0);
        for (person, other) in &theirs {
            assert!(works(&other.builder).await, "{person}'s goes on");
        }
        let household = ana.household().await;
        assert_eq!(
            (household.done, household.trouble),
            (household.number, None)
        );
        let mut devices = household.persons.iter().flat_map(|p| &p.devices);
        let key = lost.device.key();
        assert!(!devices.any(|device| device.device == key), "{person}");
    }
    has_no_agent(ana, "dee").await;
}

/// `person`, a minor, is given no agent of either kind by `owner`.
async fn has_no_agent(owner: &Phone, person: &str) {
    let assistant = json!({"person": person, "role": "agent", "agent": NAME});
    let refused = owner.asks::<Issued>(setup::PAIR, assistant).await;
    assert!(refused.unwrap_err().contains("minor_agent: "));
    let own = json!({"person": person, "agent": "scribe"});
    let refused = owner.asks::<Made>(setup::ADD_AGENT, own).await;
    assert!(refused.unwrap_err().contains("minor_agent: "));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the programs named by KURI_LINK_GATEWAY and KURI_DOT"]
async fn an_older_logs_leave_gives_a_minor_nothing() {
    within(a_log_from_before()).await;
}

/// A home whose log, from a kuri-dot that took it, says that cy, a minor, may
/// have programs act for them.
async fn a_log_from_before() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("gateway");
    let _gateway = programs::gateway(&dir);
    let control = Socket::of(&dir);
    let dots = scratch.path().join("dot");
    let is_set = std::env::var_os(DOT_BEFORE).is_some();
    let before = if is_set { DOT_BEFORE } else { DOT };
    let dot = programs::kuri_dot(before, &control, &dots).await;
    let key = NodeKey::from_bytes(&[7; 32]);
    let catalog = Catalog::new([BUILD.to_owned()]);
    let log = Services::new(key, control.clone(), catalog).await.unwrap();
    soon("kuri-dot is behind the gateway", async || {
        log.read(0).await.is_ok()
    })
    .await;
    let add = |person: &str, owner: bool| Change::AddPerson {
        person: person.into(),
        minor: !owner,
        owner,
    };
    let leave = Change::SetAgents {
        person: "cy".into(),
        allowed: true,
    };
    for (after, change) in (0..).zip([add("ana", true), add("cy", false), leave]) {
        let written = log.write(after, &change).await;
        assert_eq!(written, Ok(after + 1), "{change:?}");
    }
    drop((log, dot));

    let _dot = programs::kuri_dot(DOT, &control, &dots).await;
    let mut setup = Setup::of(scratch.path(), &dir, "");
    setup.start();
    // Both programs read the log, and make the same household of it.
    soon("setup has read the log", async || {
        let household = setup.ask::<Household>(setup::HOUSEHOLD, json!({}));
        household.is_ok_and(|now| {
            let read = now.number >= 3;
            read && now.done == now.number && now.trouble.is_none()
        })
    })
    .await;

    // Whether the home's kuri-dot would let them or not.
    let phone = json!({"person": "ana", "role": "app"});
    let issued: Issued = setup.ask(setup::PAIR, phone).unwrap();
    let mut ana = Phone::new().await;
    ana.redeem(&issued).await;
    soon("ana's phone reaches setup", async || {
        let household = ana.asks::<Household>(setup::HOUSEHOLD, json!({}));
        household.await.is_ok()
    })
    .await;
    has_no_agent(&ana, "cy").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the programs named by KURI_LINK_GATEWAY and KURI_DOT"]
async fn chat_is_for_those_who_were_given_it() {
    within(chat()).await;
}

async fn chat() {
    let home = Home::new().await;
    let ana = &home.ana;
    ana.make(setup::ADD_PERSON, json!({"person": "bo", "minor": false}))
        .await;
    let mut bo = Phone::new().await;
    ana.pair(&mut bo, json!({"person": "bo", "role": "app"}))
        .await;

    // An owner has it. Bo does not until they are given it, and is not named.
    let asks = async |device: &Phone, method: &str, args: serde_json::Value| {
        let chat = device.app("chat").await.unwrap();
        let answer = chat.call_typed::<_, serde_json::Value>(method, &args).await;
        answer.unwrap_or_else(|e| panic!("{method}: {e}"))
    };
    let people = async |device: &Phone| {
        let people = asks(device, "chat.people", json!({})).await;
        let others = people["people"].as_array().unwrap();
        let others = others.iter().map(|other| other["dot"].clone());
        (people["me"]["dot"].clone(), others.collect::<Vec<_>>())
    };
    assert_eq!(people(ana).await, (json!("ana"), vec![]));
    assert!(!can(&bo, "chat", "chat.people").await);
    let chat = json!({"person": "bo", "service": "chat"});
    ana.make(setup::GIVE, chat.clone()).await;
    assert_eq!(people(&bo).await, (json!("bo"), vec![json!("ana")]));
    let group = json!({"id": "g1", "name": "Both", "members": ["bo"]});
    let group = asks(ana, "chat.group", group).await;
    assert_eq!(group["members"], json!(["ana", "bo"]));

    // An agent of ana's own talks there as itself, and their assistant does
    // not. It goes with the agent, and the assistant stays.
    ana.make(
        setup::ADD_AGENT,
        json!({"person": "ana", "agent": "scribe"}),
    )
    .await;
    let scribe = home.agent("ana", "scribe").await;
    let assistant = home.assistant("ana").await;
    assert_eq!(people(&scribe).await.0, json!("scribe"));
    assert!(!can(&assistant.device, "chat", "chat.people").await);
    ana.make(setup::REMOVE_AGENT, json!({"agent": "scribe"}))
        .await;
    assert!(!can(&scribe, "chat", "chat.people").await);
    assert!(works(&assistant.builder).await);

    // Once it is taken back and done, chat has forgotten them.
    ana.make(setup::TAKE_BACK, chat).await;
    assert!(!can(&bo, "chat", "chat.people").await);
    let get = json!({"conversation": group["id"]});
    let group = asks(ana, "chat.get", get).await;
    assert_eq!(group["members"], json!(["ana"]));
    let household = ana.household().await;
    assert_eq!(
        (household.done, household.trouble),
        (household.number, None)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the programs named by KURI_LINK_GATEWAY and KURI_DOT"]
async fn calendars_and_notes_are_for_those_who_were_given_them() {
    within(calendars_and_notes()).await;
}

/// The home began to run both by itself, and neither needs chat.
async fn calendars_and_notes() {
    let home = Home::new().await;
    let ana = &home.ana;
    ana.make(setup::ADD_PERSON, json!({"person": "bo", "minor": false}))
        .await;
    let mut bo = Phone::new().await;
    ana.pair(&mut bo, json!({"person": "bo", "role": "app"}))
        .await;
    let asks = async |device: &Phone, app: &str, method: &str, args: serde_json::Value| {
        let client = device.app(app).await.unwrap();
        let answer = client.call_typed::<_, serde_json::Value>(method, &args);
        answer.await.unwrap_or_else(|e| panic!("{method}: {e}"))
    };
    for (app, people, list) in [
        ("calendar", "calendar.people", "calendar.list"),
        ("note", "note.people", "note.list"),
    ] {
        assert!(can(ana, app, people).await, "{app}: an owner has it");
        assert!(!can(&bo, app, people).await, "{app}: bo was not given it");
        let bos = json!({"person": "bo", "service": app});
        ana.make(setup::GIVE, bos.clone()).await;
        let named = asks(&bo, app, people, json!({})).await;
        assert_eq!(named["me"]["dot"], json!("bo"), "{app}");
        assert_eq!(named["people"][0]["dot"], json!("ana"), "{app}");
        if app == "note" {
            let what = json!({"type": "text", "text": "Milk"});
            let note = json!({"id": "n1", "title": "To buy", "what": what});
            asks(&bo, app, "note.make", note).await;
        }
        let before = asks(&bo, app, list, json!({})).await;

        // It is done although no one was asked to forget them, and what they
        // had is there again with it.
        ana.make(setup::TAKE_BACK, bos.clone()).await;
        assert!(!can(&bo, app, people).await, "{app}: it was taken back");
        ana.make(setup::GIVE, bos).await;
        assert_eq!(asks(&bo, app, list, json!({})).await, before, "{app}");
        assert!(!can(&bo, "chat", "chat.people").await);
    }
    let notes = asks(&bo, "note", "note.list", json!({})).await;
    assert_eq!(notes["notes"][0]["title"], json!("To buy"));
    let household = ana.household().await;
    assert_eq!(
        (household.done, household.trouble),
        (household.number, None)
    );
}
