//! `pub-build` on Kuri Link nodes over loopback, relays off: a depot, the
//! builder as its client, and a person's front end as the builder's client.
//! The agent and the sandbox are stand-ins; what is real is the service,
//! the conversation's stream, and every call to the depot.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{Allowlist, CallError, Client, Duplex, FaultCode, Node, NodeKey, Relays, Value};
use kuri_pub::chat::{self, ChatArgs, Event, Items, Message, UndoArgs};
use kuri_pub::methods::{
    self, ManifestArgs, ManifestReply, PublishArgs, PutArgs, PutResult, SetChannelArgs,
    SetChannelReply,
};
use kuri_pub::{
    Channel, Code, Digest, Fault, Kind, ManifestBuilder, Name, Origin, PatchRecord, Version,
};
use kuri_pub_build::service::{Builder, Settings, Tools};
use kuri_pub_build::work::{Agent, Built, Sandbox};
use kuri_pub_client::Pub as DepotClient;
use kuri_pub_depot::{Depot, DepotService, Settings as DepotSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PATIENCE: Duration = Duration::from_secs(60);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// Writes the person's words into `page.txt`; says so. Words starting
/// `fail` make the build fail; `same` changes nothing.
struct Writer;

impl Agent for Writer {
    fn name(&self) -> String {
        "writer".into()
    }
    fn change(
        &mut self,
        tree: &Path,
        intent: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        let last = intent.last().unwrap();
        if last != "same" {
            fs::write(tree.join("page.txt"), intent.join("\n")).unwrap();
        }
        say(&format!("wrote {last}"));
        Ok(())
    }
}

/// Copies the page to `out/index.txt`, failing if its last line starts
/// with `fail`; a last line `break` is a sandbox that cannot run at all.
struct Copy;

impl Sandbox for Copy {
    fn build(&mut self, tree: &Path) -> Result<Built, String> {
        let page = fs::read_to_string(tree.join("page.txt")).unwrap();
        if page.lines().last() == Some("break") {
            return Err("the sandbox is not ready".into());
        }
        fs::create_dir_all(tree.join("out")).unwrap();
        fs::write(tree.join("out/index.txt"), &page).unwrap();
        Ok(Built {
            passed: !page.lines().last().unwrap_or("").starts_with("fail"),
            log: b"copied\n".to_vec(),
        })
    }
}

struct Fakes;

impl Tools for Fakes {
    fn agent(&self) -> Box<dyn Agent + Send> {
        Box::new(Writer)
    }
    fn sandbox(&self) -> Box<dyn Sandbox + Send> {
        Box::new(Copy)
    }
}

struct Home {
    dir: tempfile::TempDir,
    _depot: Node,
    _builder: Node,
    _person: Node,
    _look: Node,
    /// The person's client of the builder, under the name of the app the
    /// tests change, `app/page`.
    person: Client,
    /// A client of the builder under another app's name, `app/other`.
    other: Client,
    /// A client of the builder under `pub-build`, which answers for any app.
    unbound: Client,
    /// A client of the depot, to look.
    look: Client,
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name() -> Name {
    Name::new("page").unwrap()
}

async fn put(client: &Client, bytes: &[u8]) -> Digest {
    let digest = Digest::sha256(bytes);
    let args = PutArgs {
        digest: digest.clone(),
        size: bytes.len() as u64,
    };
    let mut io = client
        .open(methods::PUT, Value::serialized(&args).unwrap())
        .await
        .unwrap();
    // A depot that holds the blob answers first and stops reading: its
    // answer, not the write's failure, is the outcome.
    let _ = io.send.write_all(bytes).await;
    let _ = io.send.shutdown().await;
    let mut reply = Vec::new();
    io.recv.read_to_end(&mut reply).await.unwrap();
    ciborium::from_reader::<PutResult, _>(reply.as_slice())
        .unwrap()
        .into_result()
        .unwrap();
    digest
}

/// Publishes `version` of the page, built from a source tree of a recipe
/// and `page.txt`, or uploaded with no source.
async fn publish_base(client: &Client, version: &str, built: bool) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("kuri-pub.build"),
        "build = \"b\"\ntest = \"t\"\nout = \"out\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("page.txt"), "base\n").unwrap();
    let mut tree = Vec::new();
    kuri_pub::tree::write(dir.path(), &|_, _| false, &mut tree).unwrap();
    let source = put(client, &tree).await;
    let page = put(client, b"base\n").await;
    let origin = if built {
        Origin::Build { source }
    } else {
        Origin::Upload
    };
    let manifest = ManifestBuilder::new(&kind(), &name(), &Version::new(version).unwrap())
        .file("index.txt", &page, 5)
        .origin(&origin)
        .build()
        .unwrap();
    client
        .call(
            methods::PUBLISH,
            Value::serialized(&PublishArgs {
                manifest: manifest.value().clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
}

async fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let (depot_key, builder_key, person_key, look_key) = (
        NodeKey::generate(),
        NodeKey::generate(),
        NodeKey::generate(),
        NodeKey::generate(),
    );
    let depot = Depot::open(&dir.path().join("depot"), DepotSettings::default()).unwrap();
    let depot_node = Node::builder()
        .secret_key(depot_key)
        .relays(Relays::None)
        .bind_addr(loopback())
        .authorizer(Allowlist::new([builder_key.public(), look_key.public()]))
        .serve(kuri_pub::APP, DepotService(Arc::new(depot)))
        .bind()
        .await
        .unwrap();
    let builder = Builder::new(Settings {
        state: dir.path().join("builder"),
        channel: Channel::new("preview").unwrap(),
        tools: Arc::new(Fakes),
    });
    let builder_node = Node::builder()
        .secret_key(builder_key)
        .relays(Relays::None)
        .bind_addr(loopback())
        .authorizer(Allowlist::new([person_key.public()]))
        .serve(
            &app_for(&kind(), &name()),
            builder.served_for(Some((kind(), name()))),
        )
        .serve(
            &app_for(&kind(), &other()),
            builder.served_for(Some((kind(), other()))),
        )
        .serve(chat::APP, builder.served_for(None))
        .bind()
        .await
        .unwrap();
    builder.reach(DepotClient(
        builder_node
            .connect(depot_node.bound_addr(), kuri_pub::APP)
            .await
            .unwrap(),
    ));
    let person_node = Node::builder()
        .secret_key(person_key)
        .relays(Relays::None)
        .bind_addr(loopback())
        .bind()
        .await
        .unwrap();
    let at = builder_node.bound_addr();
    let person = person_node
        .connect(at.clone(), &app_for(&kind(), &name()))
        .await
        .unwrap();
    let other = person_node
        .connect(at.clone(), &app_for(&kind(), &other()))
        .await
        .unwrap();
    let unbound = person_node.connect(at, chat::APP).await.unwrap();
    let look_node = Node::builder()
        .secret_key(look_key)
        .relays(Relays::None)
        .bind_addr(loopback())
        .bind()
        .await
        .unwrap();
    let look = look_node
        .connect(depot_node.bound_addr(), kuri_pub::APP)
        .await
        .unwrap();
    publish_base(&look, "1.0", true).await;
    publish_base(&look, "0.9", false).await;
    Home {
        dir,
        _depot: depot_node,
        _builder: builder_node,
        _person: person_node,
        _look: look_node,
        person,
        other,
        unbound,
        look,
    }
}

async fn open(client: &Client, version: &str) -> Result<Duplex, CallError> {
    open_with(
        client,
        ChatArgs {
            kind: kind(),
            name: name(),
            version: Some(Version::new(version).unwrap()),
            channel: None,
        },
    )
    .await
}

/// Opens `chat` on the app that follows `channel`.
async fn open_on(client: &Client, channel: &str) -> Result<Duplex, CallError> {
    open_with(
        client,
        ChatArgs {
            kind: kind(),
            name: name(),
            version: None,
            channel: Some(Channel::new(channel).unwrap()),
        },
    )
    .await
}

async fn open_with(client: &Client, args: ChatArgs) -> Result<Duplex, CallError> {
    client
        .open(chat::CHAT, Value::serialized(&args).unwrap())
        .await
}

/// Moves `channel` to `version` as someone other than the builder.
async fn move_channel(look: &Client, channel: &str, version: &str) {
    look.call(
        methods::SET_CHANNEL,
        Value::serialized(&SetChannelArgs {
            kind: kind(),
            name: name(),
            channel: Channel::new(channel).unwrap(),
            version: Version::new(version).unwrap(),
            expect: None,
        })
        .unwrap(),
    )
    .await
    .unwrap();
}

/// Opens a conversation once the builder is free, and ends it.
async fn open_when_free(client: &Client) {
    drop(when_free(|| open(client, "1.0")).await);
}

/// Opens with `open` once the builder is free: a conversation that ended
/// on the person's side lets the builder go only after its trees are
/// removed.
async fn when_free<F, O>(mut open: F) -> Duplex
where
    F: FnMut() -> O,
    O: std::future::Future<Output = Result<Duplex, CallError>>,
{
    loop {
        match open().await.map_err(fault_of) {
            Ok(io) => return io,
            Err(f) if f.code == Code::Busy => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(f) => panic!("{f}"),
        }
    }
}

/// The Kuri Link name the builder serves `kind/name` under.
fn app_for(kind: &Kind, name: &Name) -> String {
    chat::app_for(kind, name).unwrap()
}

/// Another app, whose builder name the person's page is not paired for in
/// production; here the same key reaches it, to see the builder refuse.
fn other() -> Name {
    Name::new("other").unwrap()
}

/// The message of a request refused as bad arguments; panics on anything
/// else.
fn bad_args<T: std::fmt::Debug>(r: Result<T, CallError>) -> String {
    match r {
        Err(CallError::Fault(f)) if f.code == FaultCode::BadRequest => f.message,
        other => panic!("not refused as bad arguments: {other:?}"),
    }
}

fn fault_of(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) => Fault::parse(&f.message),
        other => panic!("{other}"),
    }
}

/// Says each of `words`, ends the person's side, and reads every event to
/// the end of the builder's.
async fn converse(mut io: Duplex, words: &[&str]) -> Vec<Event> {
    for w in words {
        let item = Message { say: (*w).into() }.encode().unwrap();
        io.send.write_all(&item).await.unwrap();
    }
    io.send.shutdown().await.unwrap();
    let mut items = Items::new();
    let mut events = Vec::new();
    let mut buf = vec![0u8; 4096];
    loop {
        let n = io.recv.read(&mut buf).await.unwrap();
        if n == 0 {
            assert!(!items.is_partial());
            return events;
        }
        items.push(&buf[..n]);
        while let Some(v) = items.take_item().unwrap() {
            events.extend(Event::read(&v).unwrap());
        }
    }
}

async fn manifest_at(look: &Client, version: Option<&str>, channel: Option<&str>) -> ManifestReply {
    look.call(
        methods::MANIFEST,
        Value::serialized(&ManifestArgs {
            kind: kind(),
            name: name(),
            version: version.map(|v| Version::new(v).unwrap()),
            channel: channel.map(|c| Channel::new(c).unwrap()),
        })
        .unwrap(),
    )
    .await
    .unwrap()
    .deserialized()
    .unwrap()
}

async fn blob(look: &Client, digest: &Digest) -> Vec<u8> {
    let args = methods::GetArgs {
        digest: digest.clone(),
        offset: None,
    };
    let mut io = look
        .open(methods::GET, Value::serialized(&args).unwrap())
        .await
        .unwrap();
    io.send.shutdown().await.unwrap();
    let mut out = Vec::new();
    io.recv.read_to_end(&mut out).await.unwrap();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_publishes_its_candidates() {
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        let io = open(&h.person, "1.0").await.unwrap();
        let events = converse(io, &["one", "fail now", "same", "two"]).await;
        let step = |s: &str| Event::Step(s.into());
        let say = |s: &str| Event::Say(s.into());
        let mut expect = vec![
            step("writing"),
            say("wrote one"),
            step("building"),
            step("publishing"),
        ];
        let Event::Candidate(first) = &events[4] else {
            panic!("{events:?}")
        };
        assert_eq!(
            (first.version.as_str(), first.channel.as_str()),
            ("1.0+p1", "preview")
        );
        assert_eq!(events[..4], expect[..]);
        expect = vec![step("writing"), say("wrote fail now"), step("building")];
        assert_eq!(events[5..8], expect[..]);
        assert!(
            matches!(&events[8], Event::Failed(why) if why.contains("copied")),
            "{events:?}"
        );
        // "same" changes nothing beyond the failed attempt's own change,
        // which is still in the tree; so it builds and fails again.
        let rest = &events[9..];
        let Some(Event::Candidate(second)) = rest.last() else {
            panic!("{events:?}")
        };
        assert_eq!(second.version, "1.0+p2");

        // Published, `preview` on the last, and the record holds every request.
        let at_preview = manifest_at(&h.look, None, Some("preview")).await;
        assert_eq!(at_preview.version, "1.0+p2");
        let m = kuri_pub::Manifest::from_value(at_preview.manifest).unwrap();
        let Some(Origin::Patch { base, patch, .. }) = m.origin() else {
            panic!()
        };
        let base_reply = manifest_at(&h.look, Some("1.0"), None).await;
        assert_eq!(base, &base_reply.digest.known().unwrap());
        let record = PatchRecord::decode(&blob(&h.look, patch).await).unwrap();
        assert_eq!(record.intent, ["one", "fail now", "same", "two"]);
        assert_eq!(
            blob(&h.look, &m.files()[0].digest).await,
            b"one\nfail now\nsame\ntwo"
        );
        assert_eq!(&second.manifest.known().unwrap(), m.digest());

        // Its trees go once it ends; the builder is free only after that.
        open_when_free(&h.person).await;
        let conversations = h.dir.path().join("builder/conversations");
        let left: Vec<_> = fs::read_dir(&conversations).unwrap().collect();
        assert!(left.len() <= 1, "{left:?}");
    })
    .await
    .expect("within patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_on_a_channel_moves_that_channel() {
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        move_channel(&h.look, "stable", "1.0").await;

        // The app follows `stable`: the change is made to what it points
        // to, and `stable` itself moves; `preview` is not touched.
        // Two requests in one conversation: the second moves it again, past
        // the builder's own first move.
        let events = converse(open_on(&h.person, "stable").await.unwrap(), &["one", "two"]).await;
        let made: Vec<(&str, &str)> = events
            .iter()
            .filter_map(|e| match e {
                Event::Candidate(c) => Some((c.version.as_str(), c.channel.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            made,
            [("1.0+p1", "stable"), ("1.0+p2", "stable")],
            "{events:?}"
        );
        // Each says what it replaced and where the channel stands after it:
        // the second replaced the first, not the conversation's base.
        let moves: Vec<(Option<&str>, Option<u64>)> = events
            .iter()
            .filter_map(|e| match e {
                Event::Candidate(c) => Some((c.previous.as_deref(), c.seq)),
                _ => None,
            })
            .collect();
        assert_eq!(moves.len(), 2);
        assert_eq!(moves[0].0, Some("1.0"));
        assert_eq!(moves[1].0, Some("1.0+p1"));
        assert_eq!(moves[1].1, Some(moves[0].1.unwrap() + 1));
        assert_eq!(
            manifest_at(&h.look, None, Some("stable")).await.version,
            "1.0+p2"
        );

        // The next conversation starts from there. Someone else moves
        // `stable` while it works: the result is published, but `stable`
        // stays where they put it, and the person is told.
        let io = when_free(|| open_on(&h.person, "stable")).await;
        move_channel(&h.look, "stable", "1.0").await;
        let events = converse(io, &["two"]).await;
        assert!(
            matches!(events.last(), Some(Event::Failed(why)) if why.contains("channel_moved")),
            "{events:?}"
        );
        assert_eq!(
            manifest_at(&h.look, None, Some("stable")).await.version,
            "1.0"
        );
        assert_eq!(
            manifest_at(&h.look, Some("1.0+p2+p1"), None).await.version,
            "1.0+p2+p1"
        );
    })
    .await
    .expect("within patience");
}

/// Asks the builder to take back its move of `stable` from `from` to `to`
/// at `expect`.
async fn undo(
    person: &Client,
    from: &str,
    to: &str,
    expect: u64,
) -> Result<SetChannelReply, Fault> {
    let args = UndoArgs {
        kind: kind(),
        name: name(),
        channel: Channel::new("stable").unwrap(),
        from: Version::new(from).unwrap(),
        to: Version::new(to).unwrap(),
        expect,
    };
    person
        .call(chat::UNDO, Value::serialized(&args).unwrap())
        .await
        .map(|v| v.deserialized().unwrap())
        .map_err(fault_of)
}

/// Where `stable` stands: its version and position.
async fn stable(look: &Client) -> (String, u64) {
    let found = manifest_at(look, None, Some("stable")).await;
    (found.version.to_string(), found.seq.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_takes_back_the_builders_last_move_and_no_other() {
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        move_channel(&h.look, "stable", "1.0").await;
        let (_, before) = stable(&h.look).await;
        converse(open_on(&h.person, "stable").await.unwrap(), &["one", "two"]).await;
        let (at, seq) = stable(&h.look).await;
        assert_eq!(at, "1.0+p2");

        // Not its last move: the first one, and a move it never made.
        for (from, to, expect) in [("1.0+p1", "1.0", seq - 1), ("1.0+p2", "1.0", seq)] {
            let refused = undo(&h.person, from, to, expect).await.unwrap_err();
            assert_eq!(refused.code, Code::NotFound, "{refused}");
        }
        assert_eq!(stable(&h.look).await, (at.clone(), seq));

        // Its last move: back to what that move replaced, once.
        let moved = undo(&h.person, "1.0+p2", "1.0+p1", seq).await.unwrap();
        assert_eq!(moved.previous.as_deref(), Some("1.0+p2"));
        assert_eq!(stable(&h.look).await, ("1.0+p1".into(), moved.seq));
        let again = undo(&h.person, "1.0+p2", "1.0+p1", seq).await.unwrap_err();
        assert_eq!(again.code, Code::NotFound, "{again}");
        assert!(before < seq);

        // A later conversation's move is the one kept, on disk.
        let io = when_free(|| open_on(&h.person, "stable")).await;
        converse(io, &["three"]).await;
        let (at, seq) = stable(&h.look).await;
        let ledger = kuri_pub_build::ledger::Ledger::new(&h.dir.path().join("builder"));
        let last = ledger
            .last(&kind(), &name(), &Channel::new("stable").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!((last.to.to_string(), last.seq), (at.clone(), seq));

        // Someone else moved the channel since: nothing is undone, and the
        // channel stays where they put it.
        move_channel(&h.look, "stable", "1.0").await;
        let moved_on = undo(&h.person, &at, &last.replaced.to_string(), seq)
            .await
            .unwrap_err();
        assert_eq!(moved_on.code, Code::ChannelMoved, "{moved_on}");
        assert_eq!(stable(&h.look).await.0, "1.0");
    })
    .await
    .expect("within patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_undo_done_is_done_though_its_record_cannot_be_forgotten() {
    use std::os::unix::fs::PermissionsExt;
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        move_channel(&h.look, "stable", "1.0").await;
        converse(open_on(&h.person, "stable").await.unwrap(), &["one"]).await;
        let (at, seq) = stable(&h.look).await;
        assert_eq!(at, "1.0+p1");

        // The builder's state can no longer be written.
        let state = h.dir.path().join("builder");
        fs::set_permissions(&state, fs::Permissions::from_mode(0o555)).unwrap();
        let writable = fs::write(state.join("probe"), b"").is_ok();
        let undone = undo(&h.person, "1.0+p1", "1.0", seq).await;
        fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
        if writable {
            eprintln!("skipped: permissions do not stop this user writing");
            return;
        }

        let moved = undone.expect("the channel moved back, so the undo is done");
        assert_eq!(stable(&h.look).await, ("1.0".into(), moved.seq));
        // The record stayed, and still nothing is undone twice.
        let again = undo(&h.person, "1.0+p1", "1.0", seq).await.unwrap_err();
        assert_eq!(again.code, Code::ChannelMoved, "{again}");
    })
    .await
    .expect("within patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_chat_refuses() {
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        let code = |e| fault_of(e).code;
        assert_eq!(
            code(open(&h.person, "2.0").await.err().unwrap()),
            Code::NotFound
        );
        assert_eq!(
            code(open(&h.person, "0.9").await.err().unwrap()),
            Code::NotPatchable
        );
        let bad = h
            .person
            .open(chat::CHAT, Value::serialized(&("x",)).unwrap())
            .await
            .err()
            .unwrap();
        assert_eq!(code(bad), Code::BadName);
        let both = ChatArgs {
            kind: kind(),
            name: name(),
            version: Some(Version::new("1.0").unwrap()),
            channel: Some(Channel::new("stable").unwrap()),
        };
        assert_eq!(
            code(open_with(&h.person, both).await.err().unwrap()),
            Code::BadName
        );
        assert_eq!(
            code(open_on(&h.person, "nowhere").await.err().unwrap()),
            Code::NotFound
        );
        assert!(matches!(
            h.person.call(chat::CHAT, Value::Null).await,
            Err(CallError::Fault(_))
        ));

        // One conversation at a time; the next may open once it ends.
        let first = open(&h.person, "1.0").await.unwrap();
        assert_eq!(
            code(open(&h.person, "1.0").await.err().unwrap()),
            Code::Busy
        );
        converse(first, &[]).await;
        let again = when_free(|| open(&h.person, "1.0")).await;
        converse(again, &[]).await;
    })
    .await
    .expect("within patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_builder_that_fails_is_not_held_by_a_person_who_stays() {
    tokio::time::timeout(PATIENCE, async {
        let h = home().await;
        let mut io = open(&h.person, "1.0").await.unwrap();
        let item = Message {
            say: "break".into(),
        }
        .encode()
        .unwrap();
        io.send.write_all(&item).await.unwrap();
        // The person's side stays open; the builder's ends all the same.
        let mut items = Items::new();
        let mut events = Vec::new();
        let mut buf = vec![0u8; 4096];
        loop {
            let n = io.recv.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            items.push(&buf[..n]);
            while let Some(v) = items.take_item().unwrap() {
                events.extend(Event::read(&v).unwrap());
            }
        }
        assert!(
            matches!(events.last(), Some(Event::Failed(why)) if why.contains("not ready")),
            "{events:?}"
        );
        open_when_free(&h.person).await;
        drop(io);
    })
    .await
    .expect("within patience");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_builder_name_serves_its_own_app_and_no_other() {
    let h = home().await;
    // Under another app's name, neither a conversation nor an Undo about
    // this app reaches the builder.
    let chat = ChatArgs {
        kind: kind(),
        name: name(),
        channel: None,
        version: Some(Version::new("1.0").unwrap()),
    };
    let why = bad_args(open_with(&h.other, chat.clone()).await.map(|_| ()));
    assert!(why.contains("app/other here, not app/page"), "{why}");
    let undo_args = Value::serialized(&UndoArgs {
        kind: kind(),
        name: name(),
        channel: Channel::new("stable").unwrap(),
        from: Version::new("1.0").unwrap(),
        to: Version::new("0.9").unwrap(),
        expect: 1,
    })
    .unwrap();
    bad_args(h.other.call(chat::UNDO, undo_args.clone()).await);
    // Under its own name, and under `pub-build`, the same Undo reaches the
    // builder, which finds no move of its own to take back.
    for client in [&h.person, &h.unbound] {
        let found = client.call(chat::UNDO, undo_args.clone()).await;
        assert_eq!(fault_of(found.unwrap_err()).code, Code::NotFound);
    }
    // The refusals held nothing: the builder is free for a conversation.
    let io = open_with(&h.person, chat)
        .await
        .expect("the builder is free");
    converse(io, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn arguments_the_builder_cannot_read_never_reach_another_app() {
    let h = home().await;
    // Under its own name, a page that sends its arguments in another shape,
    // here an array, is refused as the builder refuses them: never served
    // for another app, and never NotFound there.
    let text = |s: &str| Value::Text(s.into());
    let chat = Value::Array(vec![text("app"), text("other"), text("1.0"), Value::Null]);
    let undo = Value::Array(vec![
        text("app"),
        text("other"),
        text("stable"),
        text("1.0"),
        text("0.9"),
        Value::Integer(1.into()),
    ]);
    let chat = h.person.open(chat::CHAT, chat).await.map(|_| ());
    let undo = h.person.call(chat::UNDO, undo).await.map(|_| ());
    for refused in [chat, undo] {
        assert_eq!(fault_of(refused.unwrap_err()).code, Code::BadName);
    }
}
