//! A home for the bridge's tests: its people's devices, the bridge, and a
//! stand-in for the assistant's program, which speaks its protocol over a
//! real socket.

// Each file of tests uses a part of it.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{
    AuthRequest, Authorizer, BoxFuture, CallError, Caller, Client, Denied, FaultCode, Node,
    NodeKey, Origin, PeerId, Relays, Value,
};
use kuri_pub::tinker::{
    ANSWER, APP, AnswerArgs, Event, FOLLOW, FollowArgs, Item, Items, SAY, STOP, Said, SayArgs,
    StopArgs,
};
use kuri_pub::{Code, Fault};
use kuri_pub_tinker::host::{Host, Whose};
use kuri_pub_tinker::links::{Asking, Links};
use kuri_pub_tinker::service::{Assistants, Bridge};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

pub const PATIENCE: Duration = Duration::from_secs(20);

pub fn text(s: &str) -> Value {
    Value::Text(s.into())
}

/// The claims of a person's device.
pub fn device(person: &str, role: &str, owner: bool) -> Value {
    Value::Map(vec![
        (text("person"), text(person)),
        (text("role"), text(role)),
        (text("household"), Value::Bool(true)),
        (text("owner"), Value::Bool(owner)),
    ])
}

/// The claims of a service of the home.
pub fn service(name: &str) -> Value {
    Value::Map(vec![
        (text("service"), text(name)),
        (text("role"), text("service")),
    ])
}

pub struct Known(HashMap<PeerId, Value>);

impl Authorizer for Known {
    fn authorize<'a>(&'a self, req: AuthRequest<'a>) -> BoxFuture<'a, Result<Caller, Denied>> {
        let claims = self.0.get(&req.peer).cloned();
        Box::pin(async move {
            Ok(Caller {
                origin: Origin::Peer(req.peer),
                claims: claims.ok_or_else(|| Denied("a stranger".into()))?,
            })
        })
    }
}

/// Stands in for the assistant's program: it says `welcome` and the lines
/// `kept`, then each line sent to `news`, and answers what it is asked by
/// `answers`, or with silence.
#[derive(Clone)]
pub struct Assistant {
    /// The app it says it is for.
    pub app: &'static str,
    pub account: &'static str,
    /// The account's number, if it was linked.
    pub account_id: Option<&'static str>,
    /// Whom it was linked for, if it says.
    pub person: Arc<Mutex<Option<&'static str>>>,
    pub welcome: &'static str,
    /// What it says instead from some time on.
    pub now: Arc<Mutex<Option<&'static str>>>,
    /// What it says instead to one who asks for what came since, when it
    /// no longer keeps all of that: a welcome, and the first line it has.
    pub gone: Option<(&'static str, &'static str)>,
    /// How long it stops in the middle of a line.
    pub pause: Duration,
    pub kept: Arc<Mutex<Vec<String>>>,
    pub news: broadcast::Sender<String>,
    pub answers: Arc<Mutex<HashMap<&'static str, String>>>,
    /// What it answers only after a while, and how long that is.
    pub slow: Option<(&'static str, Duration)>,
    /// Every line a program wrote to it.
    pub heard: Arc<Mutex<Vec<String>>>,
}

impl Assistant {
    pub fn new(account: &'static str) -> Assistant {
        Assistant {
            app: "pub",
            account,
            account_id: None,
            person: Arc::default(),
            welcome: r#""log":"L1","last":2,"missed":0"#,
            now: Arc::default(),
            gone: None,
            pause: Duration::from_millis(20),
            kept: Arc::default(),
            news: broadcast::channel(64).0,
            answers: Arc::default(),
            slow: None,
            heard: Arc::default(),
        }
    }

    /// Answers at `at` until the test ends.
    pub fn at(self, at: &Path) -> Assistant {
        let listener = UnixListener::bind(at).unwrap();
        let host = self.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(host.clone().meet(stream));
            }
        });
        self
    }

    pub async fn meet(self, stream: UnixStream) {
        let (from, mut to) = stream.into_split();
        let mut lines = BufReader::new(from).lines();
        let Ok(Some(first)) = lines.next_line().await else {
            return;
        };
        self.heard.lock().unwrap().push(first.clone());
        let mut news = self.news.subscribe();
        let mut kept = self.kept.lock().unwrap().clone();
        let mut welcome = self.now.lock().unwrap().unwrap_or(self.welcome);
        if let Some((gone, line)) = self.gone.filter(|_| first.contains("since")) {
            (welcome, kept) = (gone, vec![line.into()]);
        }
        let id = self.account_id.map(|id| format!(r#""account_id":"{id}","#));
        let person = *self.person.lock().unwrap();
        let person = person.map(|person| format!(r#""person":"{person}","#));
        let welcome = format!(
            r#"{{"result":"welcome","v":1,"host":"stand-in","app":"{}","account":"{}",{}{}{welcome}}}"#,
            self.app,
            self.account,
            id.unwrap_or_default(),
            person.unwrap_or_default()
        );
        let _ = to.write_all(format!("{welcome}\n").as_bytes()).await;
        if first.contains("follow") {
            for line in kept {
                let _ = to.write_all(format!("{line}\n").as_bytes()).await;
            }
            while let Ok(line) = news.recv().await {
                // In two halves, as a socket may hand any line over.
                let (a, b) = line.split_at(line.len() / 2);
                let _ = to.write_all(a.as_bytes()).await;
                tokio::time::sleep(self.pause).await;
                if to.write_all(format!("{b}\n").as_bytes()).await.is_err() {
                    return;
                }
            }
            return;
        }
        while let Ok(Some(ask)) = lines.next_line().await {
            self.heard.lock().unwrap().push(ask.clone());
            let answers = self.answers.lock().unwrap().clone();
            let answer = answers.iter().find(|(asked, _)| ask.contains(*asked));
            if let Some((_, long)) = self.slow.filter(|(asked, _)| ask.contains(asked)) {
                tokio::time::sleep(long).await;
            }
            match answer {
                Some((_, answer)) if answer.is_empty() => return,
                Some((_, answer)) => {
                    let _ = to.write_all(format!("{answer}\n").as_bytes()).await;
                }
                None => std::future::pending().await,
            }
        }
    }

    pub fn answer(&self, asked: &'static str, answer: &str) {
        self.answers.lock().unwrap().insert(asked, answer.into());
    }

    pub fn heard(&self) -> String {
        self.heard.lock().unwrap().join("\n")
    }
}

pub struct Home {
    pub dir: tempfile::TempDir,
    pub node: Node,
    pub keys: HashMap<&'static str, NodeKey>,
    pub nodes: Vec<Node>,
}

/// The devices of a home: ana and bo own it, cy lives there.
pub fn devices() -> Vec<(&'static str, Value)> {
    vec![
        ("ana's app", device("ana", "app", true)),
        ("ana's setup page", device("ana", "setup", true)),
        ("ana's page", device("ana", "page", true)),
        ("ana's preview", device("ana", "preview", true)),
        ("bo's app", device("bo", "app", true)),
        ("cy's app", device("cy", "app", false)),
        ("dee's app", device("dee", "app", true)),
        (
            "no one's app",
            Value::Map(vec![(text("role"), text("app"))]),
        ),
        (
            "ana's agent",
            Value::Map(vec![
                (text("agent"), text("tinker")),
                (text("for"), text("ana")),
                (text("role"), text("agent")),
            ]),
        ),
        ("setup", service("setup")),
        ("the builder", service("builder")),
        ("the previewer", service("previewer")),
    ]
}

pub fn socket(dir: &Path, person: &str) -> PathBuf {
    dir.join(format!("{person}.sock"))
}

pub fn links(dir: &Path) -> Result<Links, String> {
    let asking = Asking {
        app: "pub".into(),
        at: dir.join("id"),
        answered_in: "the accounts' app".into(),
        answered_at: Some("https://account.example".into()),
        agent: Some("tinker".into()),
    };
    Links::open(asking, &dir.join("state"))
}

impl Home {
    /// A bridge with a conversation each for ana, bo and cy, whose `follow`
    /// lasts `lasts`.
    pub async fn new(lasts: Duration, still: Duration) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let hosts = ["ana", "bo", "cy"].map(|person| {
            let host = Host {
                at: socket(dir.path(), person),
                app: "pub".into(),
                whose: Whose::Named(person.into()),
                // It is not said what bo's and cy's are paired as.
                agent: (person == "ana").then(|| "tinker".into()),
            };
            (person.to_owned(), host)
        });
        let written = Assistants::Written(BTreeMap::from(hosts));
        Home::with(dir, Bridge::with_times(written, lasts, still)).await
    }

    /// A bridge whose people link their assistants, at the sockets in `id`.
    pub async fn linked() -> Home {
        let dir = tempfile::tempdir().unwrap();
        for part in ["id", "state"] {
            std::fs::create_dir(dir.path().join(part)).unwrap();
        }
        Home::again(dir).await
    }

    /// The same bridge, started again from what it kept.
    pub async fn again(dir: tempfile::TempDir) -> Home {
        let links = links(dir.path()).unwrap();
        let bridge = Bridge::new(Assistants::Linked(Arc::new(links)));
        Home::with(dir, bridge).await
    }

    pub async fn with(dir: tempfile::TempDir, bridge: Bridge) -> Home {
        let devices = devices();
        let keys = devices.iter().map(|(name, _)| (*name, NodeKey::generate()));
        let keys: HashMap<&str, NodeKey> = keys.collect();
        let known = devices
            .into_iter()
            .map(|(name, claims)| (keys[name].public(), claims));
        let node = Node::builder()
            .relays(Relays::None)
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .authorizer(Known(known.collect()))
            .serve(APP, bridge)
            .bind()
            .await
            .unwrap();
        Home {
            dir,
            node,
            keys,
            nodes: Vec::new(),
        }
    }

    pub async fn client(&mut self, device: &str) -> Client {
        let own = Node::builder()
            .secret_key(self.keys[device].clone())
            .relays(Relays::None)
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .bind()
            .await
            .unwrap();
        let client = own.connect(self.node.bound_addr(), APP).await.unwrap();
        self.nodes.push(own);
        client
    }

    pub fn assistant(&self, person: &'static str) -> Assistant {
        Assistant::new(person).at(&socket(self.dir.path(), person))
    }
}

/// The code of a refusal.
pub fn code(e: CallError) -> Code {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message).code,
        other => panic!("{other:?}"),
    }
}

/// Says `words` in the log every stand-in begins with.
pub async fn say(client: &Client, words: &str) -> Result<Said, Code> {
    say_in(client, "L1", words).await
}

pub async fn say_in(client: &Client, log: &str, words: &str) -> Result<Said, Code> {
    let (log, text) = (log.into(), words.into());
    let args = SayArgs { log, text };
    let said = tokio::time::timeout(PATIENCE, client.call_typed(SAY, &args));
    said.await.expect("an answer in time").map_err(code)
}

pub async fn answer(client: &Client, log: &str, question: &str, allow: bool) -> Result<(), Code> {
    let (log, question) = (log.into(), question.into());
    let args = AnswerArgs {
        log,
        question,
        allow,
    };
    client.call_typed(ANSWER, &args).await.map_err(code)
}

pub async fn stop(client: &Client, log: &str, turn: &str) -> Result<(), Code> {
    let (log, turn) = (log.into(), turn.into());
    let args = StopArgs { log, turn };
    client.call_typed(STOP, &args).await.map_err(code)
}

/// A `follow`, read item by item.
pub struct Reader {
    pub io: kuri_link::Duplex,
    pub items: Items,
}

pub async fn follow(client: &Client, after: FollowArgs) -> Result<Reader, Code> {
    let args = Value::serialized(&after).unwrap();
    let opened = tokio::time::timeout(PATIENCE, client.open(FOLLOW, args)).await;
    match opened.expect("an answer in time") {
        Ok(io) => Ok(Reader {
            io,
            items: Items::new(),
        }),
        Err(e) => Err(code(e)),
    }
}

impl Reader {
    /// The next item, or `None` at the end.
    pub async fn next(&mut self) -> Option<Item> {
        let mut buf = [0; 4096];
        loop {
            if let Some(value) = self.items.take_item().unwrap() {
                return Some(Item::read(&value).unwrap().expect("a known item"));
            }
            let read = tokio::time::timeout(PATIENCE, self.io.recv.read(&mut buf)).await;
            let n = read.expect("something in time").unwrap();
            if n == 0 {
                assert!(!self.items.is_partial(), "it ends between items");
                return None;
            }
            self.items.push(&buf[..n]);
        }
    }

    pub async fn event(&mut self) -> Event {
        loop {
            match self.next().await {
                Some(Item::Event(event)) => return event,
                Some(_) => {}
                None => panic!("it ended"),
            }
        }
    }
}
