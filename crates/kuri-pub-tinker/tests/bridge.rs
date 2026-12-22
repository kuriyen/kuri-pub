//! The bridge between devices of a home and a stand-in for the assistant's
//! program, which speaks its protocol over a real socket: who reaches which
//! conversation, what a reader is shown, and what it is told when something
//! is not there.

#![cfg(unix)]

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
    ANSWER, APP, AnswerArgs, Event, FOLLOW, FollowArgs, Item, Items, MAX_TEXT, SAY, STOP, Said,
    SayArgs, StopArgs, Welcome,
};
use kuri_pub::{Code, Fault};
use kuri_pub_tinker::host::Host;
use kuri_pub_tinker::service::{Bridge, FOLLOWERS};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

const PATIENCE: Duration = Duration::from_secs(20);

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

/// The claims of a person's device.
fn device(person: &str, role: &str, owner: bool) -> Value {
    Value::Map(vec![
        (text("person"), text(person)),
        (text("role"), text(role)),
        (text("household"), Value::Bool(true)),
        (text("owner"), Value::Bool(owner)),
    ])
}

struct Known(HashMap<PeerId, Value>);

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
struct Assistant {
    account: &'static str,
    welcome: &'static str,
    /// What it says instead to one who asks for what came since, when it
    /// no longer keeps all of that: a welcome, and the first line it has.
    gone: Option<(&'static str, &'static str)>,
    /// How long it stops in the middle of a line.
    pause: Duration,
    kept: Arc<Mutex<Vec<String>>>,
    news: broadcast::Sender<String>,
    answers: Arc<Mutex<HashMap<&'static str, String>>>,
    /// Every line a program wrote to it.
    heard: Arc<Mutex<Vec<String>>>,
}

impl Assistant {
    fn new(account: &'static str) -> Assistant {
        Assistant {
            account,
            welcome: r#""log":"L1","last":2,"missed":0"#,
            gone: None,
            pause: Duration::from_millis(20),
            kept: Arc::default(),
            news: broadcast::channel(64).0,
            answers: Arc::default(),
            heard: Arc::default(),
        }
    }

    /// Answers at `at` until the test ends.
    fn at(self, at: &Path) -> Assistant {
        let listener = UnixListener::bind(at).unwrap();
        let host = self.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(host.clone().meet(stream));
            }
        });
        self
    }

    async fn meet(self, stream: UnixStream) {
        let (from, mut to) = stream.into_split();
        let mut lines = BufReader::new(from).lines();
        let Ok(Some(first)) = lines.next_line().await else {
            return;
        };
        self.heard.lock().unwrap().push(first.clone());
        let mut news = self.news.subscribe();
        let mut kept = self.kept.lock().unwrap().clone();
        let mut welcome = self.welcome;
        if let Some((gone, line)) = self.gone.filter(|_| first.contains("since")) {
            (welcome, kept) = (gone, vec![line.into()]);
        }
        let welcome = format!(
            r#"{{"result":"welcome","v":1,"host":"stand-in","app":"pub","account":"{}",{welcome}}}"#,
            self.account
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
            match answer {
                Some((_, answer)) if answer.is_empty() => return,
                Some((_, answer)) => {
                    let _ = to.write_all(format!("{answer}\n").as_bytes()).await;
                }
                None => std::future::pending().await,
            }
        }
    }

    fn answer(&self, asked: &'static str, answer: &str) {
        self.answers.lock().unwrap().insert(asked, answer.into());
    }

    fn heard(&self) -> String {
        self.heard.lock().unwrap().join("\n")
    }
}

struct Home {
    dir: tempfile::TempDir,
    node: Node,
    keys: HashMap<&'static str, NodeKey>,
    nodes: Vec<Node>,
}

/// The devices of a home: ana and bo own it, cy lives there.
fn devices() -> Vec<(&'static str, Value)> {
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
        (
            "a service",
            Value::Map(vec![
                (text("service"), text("setup")),
                (text("role"), text("service")),
            ]),
        ),
    ]
}

fn socket(dir: &Path, person: &str) -> PathBuf {
    dir.join(format!("{person}.sock"))
}

impl Home {
    /// A bridge with a conversation each for ana, bo and cy, whose `follow`
    /// lasts `lasts`.
    async fn new(lasts: Duration, still: Duration) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let hosts = ["ana", "bo", "cy"].map(|person| {
            let host = Host {
                at: socket(dir.path(), person),
                app: "pub".into(),
                account: person.into(),
            };
            (person.to_owned(), host)
        });
        let bridge = Bridge::with_times(BTreeMap::from(hosts), lasts, still);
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

    async fn client(&mut self, device: &str) -> Client {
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

    fn assistant(&self, person: &'static str) -> Assistant {
        Assistant::new(person).at(&socket(self.dir.path(), person))
    }
}

/// The code of a refusal.
fn code(e: CallError) -> Code {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message).code,
        other => panic!("{other:?}"),
    }
}

async fn say(client: &Client, words: &str) -> Result<Said, Code> {
    let args = SayArgs { text: words.into() };
    let said = tokio::time::timeout(PATIENCE, client.call_typed(SAY, &args));
    said.await.expect("an answer in time").map_err(code)
}

async fn answer(client: &Client, log: &str, question: &str, allow: bool) -> Result<(), Code> {
    let (log, question) = (log.into(), question.into());
    let args = AnswerArgs {
        log,
        question,
        allow,
    };
    client.call_typed(ANSWER, &args).await.map_err(code)
}

async fn stop(client: &Client, log: &str, turn: &str) -> Result<(), Code> {
    let (log, turn) = (log.into(), turn.into());
    let args = StopArgs { log, turn };
    client.call_typed(STOP, &args).await.map_err(code)
}

/// A `follow`, read item by item.
struct Reader {
    io: kuri_link::Duplex,
    items: Items,
}

async fn follow(client: &Client, after: FollowArgs) -> Result<Reader, Code> {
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
    async fn next(&mut self) -> Option<Item> {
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

    async fn event(&mut self) -> Event {
        loop {
            match self.next().await {
                Some(Item::Event(event)) => return event,
                Some(_) => {}
                None => panic!("it ended"),
            }
        }
    }
}

const LONG: Duration = Duration::from_secs(60);

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_is_its_own_persons_on_an_owners_app_or_setup_page() {
    let mut home = Home::new(LONG, LONG).await;
    let (ana, bo) = (home.assistant("ana"), home.assistant("bo"));
    let cy = home.assistant("cy");
    let started = r#"{"id":1,"result":"started","message":"m1","turn":"t1"}"#;
    for host in [&ana, &bo, &cy] {
        host.answer("say", started);
    }

    for device in ["ana's app", "ana's setup page"] {
        let client = home.client(device).await;
        let said = say(&client, "from ana").await.unwrap();
        assert_eq!(said.turn.as_deref(), Some("t1"));
        assert!(follow(&client, FollowArgs::default()).await.is_ok());
    }
    let client = home.client("bo's app").await;
    say(&client, "from bo").await.unwrap();
    assert!(!ana.heard().contains("from bo") && bo.heard().contains("from bo"));
    assert!(!bo.heard().contains("from ana"));

    let before = ana.heard();
    for (device, why) in [
        ("ana's page", Code::ReadOnly),
        ("ana's preview", Code::ReadOnly),
        ("cy's app", Code::ReadOnly),
        ("dee's app", Code::NotLinked),
        ("no one's app", Code::NoPerson),
        ("ana's agent", Code::NoPerson),
        ("a service", Code::NoPerson),
    ] {
        let client = home.client(device).await;
        assert_eq!(say(&client, "hello").await, Err(why.clone()), "{device}");
        assert_eq!(answer(&client, "L1", "q1", true).await, Err(why.clone()));
        assert_eq!(stop(&client, "L1", "t1").await, Err(why.clone()));
        let followed = follow(&client, FollowArgs::default()).await;
        assert_eq!(followed.err(), Some(why), "{device}");
    }
    assert_eq!(ana.heard(), before, "none of them reached it");
    assert_eq!(cy.heard(), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_sees_what_was_and_what_happens_and_goes_on_from_there() {
    let mut home = Home::new(LONG, Duration::from_millis(300)).await;
    let ana = home.assistant("ana");
    ana.kept.lock().unwrap().extend([
        r#"{"n":1,"at":10,"kind":"turn","turn":"t1","message":"m1","text":"a button"}"#.into(),
        r#"{"n":2,"at":11,"kind":"question","question":"q2","turn":"t1","tool":"Bash","detail":"rm x","cut":true}"#.into(),
    ]);
    let client = home.client("ana's app").await;
    let mut reader = follow(&client, FollowArgs::default()).await.unwrap();
    let welcome = Welcome {
        log: "L1".into(),
        last: 2,
        missed: 0,
    };
    assert_eq!(reader.next().await, Some(Item::Welcome(welcome)));
    let first = reader.event().await;
    assert_eq!((first.n, first.at, first.kind.as_str()), (1, 10, "turn"));
    assert_eq!(first.text("text"), Some("a button"));
    let question = reader.event().await;
    assert!(question.is_cut() && question.text("detail") == Some("rm x"));

    // Nothing happens for a while, and it says so; then something does.
    assert_eq!(reader.next().await, Some(Item::Still));
    let news = r#"{"n":3,"at":12,"kind":"answered","question":"q2","answer":"deny"}"#;
    ana.news.send(news.into()).unwrap();
    let answered = reader.event().await;
    assert_eq!((answered.n, answered.text("answer")), (3, Some("deny")));

    // From where it was: the assistant's program is told both or neither.
    let after = |log: Option<&str>, since| FollowArgs {
        log: log.map(str::to_owned),
        since,
    };
    for (args, told) in [
        (after(Some("L1"), Some(3)), true),
        (after(Some("L1"), None), false),
        (after(None, Some(3)), false),
    ] {
        follow(&client, args).await.unwrap();
        let heard = ana.heard();
        let last = heard.lines().last().unwrap();
        let both = last.contains(r#""log":"L1""#) && last.contains(r#""since":3"#);
        let any = last.contains("log") || last.contains("since");
        assert_eq!((both, any), (told, told), "{last}");
    }
}

/// The assistant's program leaves what is not over yet out of what came
/// since, when that is older: a reader who missed something would never hear
/// of the question that waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_who_missed_something_is_told_everything_again() {
    let mut home = Home::new(LONG, LONG).await;
    let mut long = Assistant::new("ana");
    long.welcome = r#""log":"L1","last":120,"missed":0"#;
    let later = r#"{"n":93,"at":2,"kind":"remark","turn":"t1","text":"later"}"#;
    long.gone = Some((r#""log":"L1","last":120,"missed":87"#, later));
    let ana = long.at(&socket(home.dir.path(), "ana"));
    ana.kept.lock().unwrap().extend([
        r#"{"n":1,"at":1,"kind":"question","question":"q1","turn":"t1","tool":"Bash","detail":"rm x"}"#.into(),
        later.into(),
    ]);
    let client = home.client("ana's app").await;
    let after = FollowArgs {
        log: Some("L1".into()),
        since: Some(5),
    };
    let mut reader = follow(&client, after).await.unwrap();
    // It is told that it missed something, though the program, asked for
    // everything, no longer says so.
    let welcome = Welcome {
        log: "L1".into(),
        last: 120,
        missed: 87,
    };
    assert_eq!(reader.next().await, Some(Item::Welcome(welcome)));
    let waits = reader.event().await;
    assert_eq!((waits.n, waits.text("question")), (1, Some("q1")));
    assert_eq!(reader.event().await.n, 93);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_takes_long_to_arrive_is_read_whole() {
    let mut home = Home::new(LONG, Duration::from_millis(50)).await;
    let mut slow = Assistant::new("ana");
    slow.pause = Duration::from_secs(1);
    let ana = slow.at(&socket(home.dir.path(), "ana"));
    let client = home.client("ana's app").await;
    let mut reader = follow(&client, FollowArgs::default()).await.unwrap();
    assert!(matches!(reader.next().await, Some(Item::Welcome(_))));
    let news = r#"{"n":3,"at":1,"kind":"remark","turn":"t1","text":"both halves"}"#;
    ana.news.send(news.into()).unwrap();
    let mut still = 0;
    let event = loop {
        match reader.next().await {
            Some(Item::Still) => still += 1,
            Some(Item::Event(event)) => break event,
            other => panic!("{other:?}"),
        }
    };
    assert!(still > 1, "it was read while half of it was there");
    assert_eq!(event.text("text"), Some("both halves"));
}

/// Who may follow is asked when a `follow` opens, so none goes on for long.
#[tokio::test(flavor = "multi_thread")]
async fn a_follow_ends_by_itself_however_much_happens() {
    let mut home = Home::new(Duration::from_secs(2), Duration::from_millis(100)).await;
    let ana = home.assistant("ana");
    let client = home.client("ana's app").await;
    let mut reader = follow(&client, FollowArgs::default()).await.unwrap();
    let news = ana.news.clone();
    let busy = tokio::spawn(async move {
        for n in 3.. {
            let _ = news.send(format!(r#"{{"n":{n},"at":1,"kind":"up"}}"#));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let mut seen = 0;
    let ends = async {
        while let Some(item) = reader.next().await {
            seen += usize::from(matches!(item, Item::Event(_)));
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ends)
        .await
        .expect("it ends");
    assert!(seen > 0);
    busy.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn so_many_follow_one_conversation_and_a_place_is_free_again() {
    let mut home = Home::new(LONG, Duration::from_millis(50)).await;
    let _ana = home.assistant("ana");
    let _bo = home.assistant("bo");
    let client = home.client("ana's app").await;
    let mut readers = Vec::new();
    for _ in 0..FOLLOWERS {
        readers.push(follow(&client, FollowArgs::default()).await.unwrap());
    }
    let more = follow(&client, FollowArgs::default()).await;
    assert_eq!(more.err(), Some(Code::Busy));
    let other = home.client("bo's app").await;
    assert!(follow(&other, FollowArgs::default()).await.is_ok());

    // One that goes away is noticed by what is said to it.
    readers.pop();
    let again = async {
        while follow(&client, FollowArgs::default()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(PATIENCE, again)
        .await
        .expect("a place");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_person_says_is_handed_over_as_they_said_it() {
    let mut home = Home::new(LONG, LONG).await;
    let ana = home.assistant("ana");
    let client = home.client("ana's app").await;

    ana.answer(
        "say",
        r#"{"id":1,"result":"queued","message":"m4","ahead":2}"#,
    );
    let words = "/quit\n!rm \"é\"\u{1b}";
    let said = say(&client, words).await.unwrap();
    let (message, turn, ahead) = ("m4".into(), None, Some(2));
    assert_eq!(
        said,
        Said {
            message,
            turn,
            ahead
        }
    );
    let heard = ana.heard();
    let asked: serde_json::Value = serde_json::from_str(heard.lines().last().unwrap()).unwrap();
    assert_eq!(asked["text"], words);

    let done = r#"{"id":1,"result":"done"}"#;
    ana.answer("answer", done);
    ana.answer("stop", done);
    for (allow, word) in [(true, r#""allow""#), (false, r#""deny""#)] {
        answer(&client, "L1", "q5", allow).await.unwrap();
        let heard = ana.heard();
        let last = heard.lines().last().unwrap();
        assert!(last.contains(word) && last.contains("q5"), "{last}");
    }
    stop(&client, "L1", "t9").await.unwrap();
    let heard = ana.heard();
    let last = heard.lines().last().unwrap();
    assert!(last.contains("stop") && last.contains("t9"), "{last}");

    // What is no message is refused here, and never handed over.
    let before = ana.heard();
    assert_eq!(say(&client, " \n").await, Err(Code::BadName));
    let long = "x".repeat(MAX_TEXT + 1);
    assert_eq!(say(&client, &long).await, Err(Code::TooLarge));
    for no_name in [String::new(), "t".repeat(300)] {
        for (log, name) in [("L1", no_name.as_str()), (&no_name, "t9")] {
            assert_eq!(stop(&client, log, name).await, Err(Code::BadName));
            let answered = answer(&client, log, name, true).await;
            assert_eq!(answered, Err(Code::BadName));
        }
    }
    assert_eq!(ana.heard(), before);
}

/// An assistant's program that began anew names its questions and turns from
/// the start again: `q5` of before is not the `q5` that waits now.
#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_read_is_answered_and_stopped() {
    let mut home = Home::new(LONG, LONG).await;
    let mut anew = Assistant::new("ana");
    anew.welcome = r#""log":"L2","last":0,"missed":0"#;
    let ana = anew.at(&socket(home.dir.path(), "ana"));
    let done = r#"{"id":1,"result":"done"}"#;
    ana.answer("answer", done);
    ana.answer("stop", done);
    let client = home.client("ana's app").await;

    let of_before = answer(&client, "L1", "q5", true).await;
    assert_eq!(of_before, Err(Code::NotFound));
    assert_eq!(stop(&client, "L1", "t1").await, Err(Code::NotFound));
    let heard = ana.heard();
    assert!(!heard.contains("q5") && !heard.contains("t1"), "{heard}");

    answer(&client, "L2", "q5", true).await.unwrap();
    stop(&client, "L2", "t1").await.unwrap();
    let heard = ana.heard();
    assert!(heard.contains("q5") && heard.contains("t1"), "{heard}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_assistant_refuses_is_told_apart() {
    let mut home = Home::new(LONG, LONG).await;
    let client = home.client("ana's app").await;
    // Its program does not run.
    assert_eq!(say(&client, "hello").await, Err(Code::NoConversation));
    let followed = follow(&client, FollowArgs::default()).await;
    assert_eq!(followed.err(), Some(Code::NoConversation));

    let ana = home.assistant("ana");
    for (word, told) in [
        ("not_linked", Code::NotLinked),
        ("no_soul", Code::NotLinked),
        ("no_conversation", Code::NoConversation),
        ("queue_full", Code::Busy),
        ("no_turn", Code::NotFound),
        ("no_question", Code::NotFound),
        ("a word of tomorrow's", Code::Storage),
    ] {
        let refused = format!(r#"{{"id":1,"result":"error","error":"{word}","why":"so"}}"#);
        ana.answer("say", &refused);
        assert_eq!(say(&client, "hello").await, Err(told), "{word}");
    }
    // It took the words and closed without a word: nobody knows, and the
    // person is told so, lest they say it twice.
    ana.answer("say", "");
    let text = "hello".into();
    let said = client.call_typed::<_, Said>(SAY, &SayArgs { text }).await;
    let why = said.unwrap_err().to_string();
    assert!(why.contains("storage: "), "{why}");
    assert!(why.contains("did not say whether it took this"), "{why}");
}

/// A socket that keeps someone else's conversation shows it to no one.
#[tokio::test(flavor = "multi_thread")]
async fn another_accounts_conversation_is_not_shown() {
    let mut home = Home::new(LONG, LONG).await;
    let wrong = Assistant::new("bo").at(&socket(home.dir.path(), "ana"));
    let client = home.client("ana's app").await;
    let followed = follow(&client, FollowArgs::default()).await;
    assert_eq!(followed.err(), Some(Code::NotLinked));
    assert_eq!(say(&client, "a secret").await, Err(Code::NotLinked));
    assert!(!wrong.heard().contains("a secret"));
}
