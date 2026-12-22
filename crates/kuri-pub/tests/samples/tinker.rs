//! `pub-tinker`, the conversation with the home's assistant
//! (docs/tinker.md).

use std::collections::{BTreeMap, BTreeSet};

use ciborium::Value;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::tinker::{
    self, AnswerArgs, Event, FOLLOW, FollowArgs, Item, Items, LINK, LINKING, LinkArgs, Linking,
    STOP_LINKING, Said, SayArgs, StopArgs, Welcome,
};
use kuri_pub::told::{OfPerson, TOLD, ToldReply};
use kuri_pub::{Code, access, cbor};

use crate::WHEN;
use crate::folder::{self, App, Folder};

pub const APP: App = App {
    name: tinker::APP,
    methods: access::TINKER,
    no_reply: &[tinker::ANSWER, tinker::STOP, FORGET],
    module: include_str!("../../src/tinker.rs"),
    not_methods: &["APP"],
    document: include_str!("../../../../docs/tinker.md"),
    served_by: &["kuri-pub-tinker"],
    make,
};

/// Names the numbering of the events.
const LOG: &str = "19b77a5c400";

/// The conversation: every kind of event, some of them twice, as the number
/// of each rises. The case is empty for the plain one of its kind.
fn events() -> Vec<(&'static str, Event)> {
    let text = |s: &str| Value::Text(s.into());
    let said = [
        (
            "",
            "queued",
            vec![("message", text("m1")), ("text", text("把按鈕改成藍色"))],
        ),
        (
            "",
            "turn",
            vec![
                ("turn", text("t1")),
                ("message", text("m1")),
                ("text", text("把按鈕改成藍色")),
            ],
        ),
        (
            "",
            "remark",
            vec![("turn", text("t1")), ("text", text("我先看看這一頁。"))],
        ),
        (
            "",
            "doing",
            vec![
                ("turn", text("t1")),
                ("tool", text("read")),
                ("detail", text("lib/button.dart")),
            ],
        ),
        (
            "",
            "refused",
            vec![
                ("turn", text("t1")),
                ("tool", text("fetch")),
                ("detail", text("https://example.com/")),
                ("why", text("a rule of this home")),
            ],
        ),
        (
            "",
            "question",
            vec![
                ("question", text("q1")),
                ("turn", text("t1")),
                ("tool", text("shell")),
                ("detail", text("install a package")),
            ],
        ),
        (
            "",
            "answered",
            vec![("question", text("q1")), ("answer", text("allow"))],
        ),
        // Only the beginning of it is here, and the person must be told.
        (
            "cut",
            "question",
            vec![
                ("question", text("q2")),
                ("turn", text("t1")),
                ("tool", text("shell")),
                ("detail", text("the beginning of a long script")),
                ("cut", Value::Bool(true)),
            ],
        ),
        (
            "gone",
            "answered",
            vec![("question", text("q2")), ("answer", text("gone"))],
        ),
        (
            "",
            "ended",
            vec![
                ("turn", text("t1")),
                ("how", text("done")),
                ("text", text("按鈕是藍色的了。")),
            ],
        ),
        // The assistant began by itself: no message.
        (
            "alone",
            "turn",
            vec![("turn", text("t2")), ("text", text("the build is over"))],
        ),
        (
            "failed",
            "ended",
            vec![
                ("turn", text("t2")),
                ("how", text("failed")),
                ("text", text("")),
                ("why", text("the model did not answer")),
            ],
        ),
        (
            "",
            "notice",
            vec![("text", text("today's limit is nearly reached"))],
        ),
        (
            "",
            "down",
            vec![
                ("error", text("no_conversation")),
                ("why", text("the program restarts")),
            ],
        ),
        ("", "up", vec![]),
    ];
    let numbered = said.into_iter().zip(1..);
    numbered
        .map(|((case, kind, says), n)| {
            let says = says.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
            let event = Event {
                n,
                at: WHEN + n * 1000,
                kind: kind.into(),
                says,
            };
            (case, event)
        })
        .collect()
}

fn welcome(last: u64, missed: u64) -> Item {
    Item::Welcome(Welcome {
        log: LOG.into(),
        last,
        missed,
        account: None,
    })
}

fn make(f: &mut Folder) {
    f.args(FOLLOW, "", &FollowArgs::default());
    let back = FollowArgs {
        log: Some(LOG.into()),
        since: Some(12),
    };
    f.args(FOLLOW, "back", &back);
    let mut stream = vec![welcome(6, 0)];
    f.event(FOLLOW, "welcome", "", encoded(&stream[0]));
    f.event(FOLLOW, "welcome", "missed", encoded(&welcome(1 << 33, 40)));
    let named = Item::Welcome(Welcome {
        log: LOG.into(),
        last: 6,
        missed: 0,
        account: Some("ana".into()),
    });
    f.event(FOLLOW, "welcome", "account", encoded(&named));
    f.event(FOLLOW, "still", "", encoded(&Item::Still));
    for (case, event) in events() {
        let kind = event.kind.clone();
        let item = Item::Event(event);
        f.event(FOLLOW, &kind, case, encoded(&item));
        stream.push(item);
    }
    stream.push(Item::Still);
    let bytes: Vec<u8> = stream.iter().flat_map(encoded).collect();
    f.stream(FOLLOW, &bytes);

    let say = SayArgs {
        log: LOG.into(),
        text: "把按鈕改成藍色".into(),
    };
    f.args(tinker::SAY, "", &say);
    let began = Said {
        message: "m1".into(),
        turn: Some("t1".into()),
        ahead: None,
    };
    f.reply(tinker::SAY, "", &began);
    let waits = Said {
        message: "m2".into(),
        turn: None,
        ahead: Some(1),
    };
    f.reply(tinker::SAY, "waits", &waits);

    let answer = |allow| AnswerArgs {
        log: LOG.into(),
        question: "q1".into(),
        allow,
    };
    f.args(tinker::ANSWER, "", &answer(true));
    f.args(tinker::ANSWER, "deny", &answer(false));
    let stop = StopArgs {
        log: LOG.into(),
        turn: "t1".into(),
    };
    f.args(tinker::STOP, "", &stop);

    linking(f);
    let gone = ForgetArgs {
        person: "ana".into(),
        number: 7,
    };
    f.args(FORGET, "", &gone);
    let whose = |agent: &str| OfPerson {
        person: "ana".into(),
        agent: agent.into(),
    };
    f.args(TOLD, "", &whose("tinker"));
    crate::told(f);
    f.args(TOLD, "other", &whose("another"));
    f.reply(TOLD, "other", &ToldReply { told: None });

    later(f);
    f.faults(
        &[
            (Code::BadName, "this says nothing"),
            (
                Code::NotFound,
                "the conversation is another one by now, and that is over",
            ),
            (Code::TooLarge, "32769 bytes, over 32768"),
            (
                Code::Storage,
                "the assistant's program did not say whether it took this; \
                 the conversation shows it if it did",
            ),
            (Code::Busy, "8 devices follow this conversation already"),
            (
                Code::NoPerson,
                "this device is no one's: the assistant speaks with its own person",
            ),
            (
                Code::ReadOnly,
                "the assistant speaks with an owner, in the app or on the setup page",
            ),
            (Code::NotLinked, "ana has no assistant here"),
            (
                Code::NoConversation,
                "the assistant's program does not answer: connection refused",
            ),
        ],
        None,
    );
}

/// How a question for a person's assistant stands: every way there is, for
/// the method that only asks that, and for the two that change it what they
/// mostly answer.
fn linking(f: &mut Folder) {
    for method in [LINK, LINKING, STOP_LINKING] {
        f.args(method, "", &LinkArgs {});
    }
    let asked = |open: Option<&str>| Linking::Asked {
        until: WHEN + 600_000,
        place: "home".into(),
        open: open.map(str::to_owned),
    };
    let opens = asked(Some("https://home.example/q/7"));
    f.reply(LINK, "", &asked(None));
    f.reply(LINK, "open", &opens);
    f.reply(STOP_LINKING, "", &Linking::None);

    f.reply(LINKING, "", &Linking::None);
    f.reply(LINKING, "asked", &asked(None));
    f.reply(LINKING, "open", &opens);
    let linked = Linking::Linked {
        account: "ana".into(),
    };
    f.reply(LINKING, "linked", &linked);
    let ended = Linking::Ended {
        how: "refused".into(),
        why: "the account said no".into(),
    };
    f.reply(LINKING, "ended", &ended);

    // Whoever adds a way to stand comes by here, and gives it a sample.
    match linked {
        Linking::None | Linking::Asked { .. } | Linking::Linked { .. } => {}
        Linking::Ended { .. } | Linking::Unknown => {}
    }

    // A way to stand that this has no word for: not linked, whatever else
    // it is.
    let read = f.later("linking.reply.state", &linked, |v| {
        folder::set(v, "state", Value::Text("paused".into()));
    });
    assert_eq!(read, Linking::Unknown);
}

/// What a newer bridge, or a newer assistant behind this one, may say.
fn later(f: &mut Folder) {
    let read = |item: &[u8]| Item::read(&cbor::decode(item).unwrap()).unwrap();
    let (_, turn) = events().remove(1);
    assert_eq!(turn.kind, "turn");

    // A kind nobody knows: an event still, to pass over by its kind.
    let new = Event {
        kind: "moved".into(),
        ..turn.clone()
    };
    let item = encoded(&Item::Event(new.clone()));
    assert_eq!(read(&item), Some(Item::Event(new)));
    f.later_item("follow.event.kind", item);

    // A kind this has, that says more.
    let more = |item: &Item| {
        let value = cbor::decode(&encoded(item)).unwrap();
        let Value::Map(mut one) = value else {
            panic!("an item is a map")
        };
        // Inside the item, which is a map of one key and stays so.
        one[0].1 = folder::grown(&one[0].1);
        cbor::encode(&Value::Map(one)).unwrap()
    };
    let item = more(&Item::Event(turn.clone()));
    let Some(Item::Event(said)) = read(&item) else {
        panic!("an event")
    };
    assert_eq!((said.n, said.at, &said.kind), (turn.n, turn.at, &turn.kind));
    for (key, value) in &turn.says {
        assert_eq!(said.says.get(key), Some(value), "{key}");
    }
    f.later_item("follow.event.turn", item);
    let item = more(&welcome(6, 0));
    assert_eq!(read(&item), Some(welcome(6, 0)));
    f.later_item("follow.event.welcome", item);

    // An item that is none of the three.
    let item = cbor::encode(&folder::grown(&Value::Map(vec![]))).unwrap();
    assert_eq!(read(&item), None);
    f.later_item("follow.item", item);
}

fn encoded(item: &Item) -> Vec<u8> {
    item.encode().unwrap()
}

/// The stream is cut apart as a reader does it, a few bytes at a time.
#[test]
fn the_stream_is_the_events_back_to_back() {
    let folder = Folder::of(&APP);
    let mut items = Items::new();
    let mut read = Vec::new();
    for bytes in folder.files()["follow.stream.bin"].chunks(7) {
        items.push(bytes);
        while let Some(value) = items.take_item().unwrap() {
            read.push(Item::read(&value).unwrap().expect("one this knows"));
        }
    }
    assert!(!items.is_partial(), "it ends between two items");
    let first = welcome(6, 0);
    let events = events().into_iter().map(|(_, event)| Item::Event(event));
    let all: Vec<Item> = [first]
        .into_iter()
        .chain(events)
        .chain([Item::Still])
        .collect();
    assert_eq!(read, all);
}

/// The kinds of event are named in the document alone, as the bridge passes
/// on whatever the assistant says. So its table is what the samples are
/// held against: every kind in it has one, says all it is to say, and
/// nothing else but `cut`.
#[test]
fn every_kind_of_event_in_the_document_has_a_sample() {
    let table = APP.document.split("| `kind` | Says | |\n").nth(1);
    let table = table.expect("the table of the kinds of event");
    let mut listed = BTreeMap::new();
    for row in table.lines().skip(1).take_while(|l| l.starts_with('|')) {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let fields: BTreeSet<&str> = cells[2].split('`').skip(1).step_by(2).collect();
        listed.insert(cells[1].trim_matches('`').to_owned(), fields);
    }
    assert!(listed.len() > 10, "{listed:?}");

    let mut said: BTreeMap<String, Vec<BTreeSet<String>>> = BTreeMap::new();
    for (_, event) in events() {
        let keys = event.says.into_keys().filter(|k| k != "cut").collect();
        said.entry(event.kind).or_default().push(keys);
    }
    let kinds = |of: Vec<&String>| of.into_iter().cloned().collect::<Vec<_>>();
    assert_eq!(kinds(said.keys().collect()), kinds(listed.keys().collect()));
    for (kind, fields) in listed {
        let of = |all: bool| -> BTreeSet<String> {
            let fields = fields.iter().filter(|f| all || !f.ends_with('?'));
            fields.map(|f| f.trim_end_matches('?').to_owned()).collect()
        };
        let (most, least) = (of(true), of(false));
        assert!(said[&kind].contains(&most), "{kind} with all of {most:?}");
        assert!(said[&kind].contains(&least), "{kind} with only {least:?}");
        for keys in &said[&kind] {
            assert!(keys.is_subset(&most), "{kind} says {keys:?}");
        }
    }
}
