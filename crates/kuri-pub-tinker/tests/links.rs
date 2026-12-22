//! How a person's assistant comes to be theirs: they ask on a page, their
//! account answers somewhere else, and the bridge remembers. A stand-in for
//! the assistant's program is asked, and says what the test tells it to.

#![cfg(unix)]

mod home;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use home::{Assistant, Home, PATIENCE, code, follow, links, say, text};
use kuri_link::{CallError, Client, FaultCode, Value};
use kuri_pub::Code;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::tinker::{
    CALLS, FOLLOW, FollowArgs, Item, LINK, LINKING, LinkArgs, Linking, STOP_LINKING,
};
use kuri_pub::told::TOLD;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// Long after any test: 2100-01-01.
const UNTIL: u64 = 4_102_444_800_000;

/// Stands in for where links are asked for.
#[derive(Clone)]
struct Desk {
    /// What it says at once, before any answer.
    first: Arc<Mutex<String>>,
    /// Each question it was asked, by the person it names.
    asked: Arc<Mutex<Vec<String>>>,
    /// The people whose question ended without an answer.
    taken_back: Arc<Mutex<Vec<String>>>,
    /// A person, and the last line on their question.
    answers: broadcast::Sender<(&'static str, String)>,
}

impl Desk {
    fn at(home: &Home) -> Desk {
        let listener = UnixListener::bind(home.dir.path().join("id/link.sock")).unwrap();
        let asked = format!(r#"{{"result":"asked","v":1,"app":"pub","in":"app","until":{UNTIL}}}"#);
        let desk = Desk {
            first: Arc::new(Mutex::new(asked)),
            asked: Arc::default(),
            taken_back: Arc::default(),
            answers: broadcast::channel(16).0,
        };
        let of = desk.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(of.clone().meet(stream));
            }
        });
        desk
    }

    async fn meet(self, stream: UnixStream) {
        let (from, mut to) = stream.into_split();
        let mut lines = BufReader::new(from).lines();
        // One that only looks whether anything is here says nothing.
        let Ok(Some(line)) = lines.next_line().await else {
            return;
        };
        let line: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!((&line["v"], &line["open"]), (&1.into(), &"link".into()));
        let person = line["person"].as_str().unwrap().to_owned();
        let mut answers = self.answers.subscribe();
        self.asked.lock().unwrap().push(person.clone());
        let first = self.first.lock().unwrap().clone();
        to.write_all(format!("{first}\n").as_bytes()).await.unwrap();
        loop {
            tokio::select! {
                _ = lines.next_line() => {
                    self.taken_back.lock().unwrap().push(person);
                    return;
                }
                answer = answers.recv() => match answer {
                    Ok((whose, line)) if whose == person => {
                        let _ = to.write_all(format!("{line}\n").as_bytes()).await;
                        return;
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        }
    }

    fn answer(&self, person: &'static str, line: &str) {
        self.answers.send((person, line.into())).unwrap();
    }

    fn agree(&self, person: &'static str, id: &str) {
        self.answer(person, &agreed(id));
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn agreed(id: &str) -> String {
    format!(r#"{{"result":"linked","v":1,"app":"pub","account":"acc-{id}","account_id":"{id}"}}"#)
}

/// The assistant of the account `id`, which is linked for `person`.
fn assistant(home: &Home, id: &'static str, person: &'static str) -> Assistant {
    let mut assistant = Assistant::new("acc");
    assistant.account_id = Some(id);
    *assistant.person.lock().unwrap() = Some(person);
    let started = r#"{"id":1,"result":"started","message":"m1","turn":"t1"}"#;
    assistant.answer("say", started);
    assistant.at(&home.dir.path().join(format!("id/{id}.sock")))
}

async fn ask(client: &Client, method: &str) -> Result<Linking, CallError> {
    let asked = client.call_typed(method, &LinkArgs {});
    let asked = tokio::time::timeout(PATIENCE, asked);
    asked.await.expect("an answer in time")
}

async fn forget(client: &Client, person: &str, number: u64) -> Result<(), Code> {
    let person = person.into();
    let args = ForgetArgs { person, number };
    client.call_typed(FORGET, &args).await.map_err(code)
}

/// Waits until `client`'s question is over, and says how.
async fn over(client: &Client) -> Linking {
    let over = async {
        loop {
            match ask(client, LINKING).await.unwrap() {
                Linking::Asked { .. } => tokio::time::sleep(Duration::from_millis(20)).await,
                stands => return stands,
            }
        }
    };
    tokio::time::timeout(PATIENCE, over).await.expect("it ends")
}

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    let wait = async {
        while !is() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, wait).await.expect(what);
}

/// Links `person` to the account `id`.
async fn link(client: &Client, desk: &Desk, person: &'static str, id: &str) {
    let waits = ask(client, LINK).await.unwrap();
    assert!(matches!(waits, Linking::Asked { .. }), "{waits:?}");
    desk.agree(person, id);
    let account = format!("acc-{id}");
    assert_eq!(over(client).await, Linking::Linked { account });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_has_the_assistant_of_the_account_that_agreed() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let (first, other) = (assistant(&home, "17", "ana"), assistant(&home, "18", "bo"));
    let ana = home.client("ana's setup page").await;
    let bo = home.client("bo's app").await;
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
    assert_eq!(ask(&ana, LINKING).await.unwrap(), Linking::None);

    let waits = Linking::Asked {
        until: UNTIL,
        place: "the accounts' app".into(),
        open: None,
    };
    assert_eq!(ask(&ana, LINK).await.unwrap(), waits);
    assert_eq!(ask(&ana, LINKING).await.unwrap(), waits);
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
    desk.agree("ana", "17");
    let account = "acc-17".into();
    assert_eq!(over(&ana).await, Linking::Linked { account });

    say(&ana, "from ana").await.unwrap();
    let mut reader = follow(&ana, FollowArgs::default()).await.unwrap();
    let Some(Item::Welcome(welcome)) = reader.next().await else {
        panic!("no welcome");
    };
    assert_eq!(welcome.account.as_deref(), Some("acc"));
    // Bo has none by that, and gets their own.
    assert_eq!(say(&bo, "hello").await, Err(Code::NotLinked));
    assert_eq!(ask(&bo, LINKING).await.unwrap(), Linking::None);
    link(&bo, &desk, "bo", "18").await;
    say(&bo, "from bo").await.unwrap();
    assert!(!first.heard().contains("from bo") && !other.heard().contains("from ana"));

    // It is remembered.
    let Home { dir, node, .. } = home;
    node.shutdown().await;
    let mut home = Home::again(dir).await;
    let ana = home.client("ana's app").await;
    say(&ana, "again").await.unwrap();
    assert!(first.heard().contains("again"));
}

/// Who answers on the phone they asked with leaves the page to do it.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_outlasts_the_page_that_asked_it() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let _assistant = assistant(&home, "17", "ana");
    let page = home.client("ana's setup page").await;
    ask(&page, LINK).await.unwrap();
    drop(page);
    home.nodes.pop().unwrap().shutdown().await;

    // Another of their devices sees it wait, and to ask again asks no one
    // twice.
    let app = home.client("ana's app").await;
    for method in [LINKING, LINK] {
        let stands = ask(&app, method).await.unwrap();
        assert!(matches!(stands, Linking::Asked { .. }), "{stands:?}");
    }
    assert_eq!(desk.asked(), ["ana"]);
    desk.agree("ana", "17");
    assert!(matches!(over(&app).await, Linking::Linked { .. }));
    say(&app, "hello").await.unwrap();
    assert!(desk.taken_back.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_who_press_at_once_ask_once_and_two_people_ask_twice() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's setup page").await;
    let app = home.client("ana's app").await;
    let bo = home.client("bo's app").await;
    let all = tokio::join!(ask(&ana, LINK), ask(&app, LINK), ask(&bo, LINK));
    for stands in [all.0, all.1, all.2] {
        assert!(matches!(stands.unwrap(), Linking::Asked { .. }));
    }
    let mut asked = desk.asked();
    asked.sort();
    assert_eq!(asked, ["ana", "bo"]);
}

/// On a phone the way to that app is a button. The assistant's program says
/// where it leads, and it leads to that app's site or there is none.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_says_where_it_can_be_opened() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    let asked = desk.first.lock().unwrap().clone();
    let good = "https://account.example/q/7";
    let long = format!("https://account.example/{}", "q".repeat(2048));
    for (says, told) in [
        (good, Some(good)),
        ("javascript:alert(1)", None),
        ("http://account.example/q/7", None),
        ("https://elsewhere.example/q/7", None),
        ("https://account.example.elsewhere.example/q/7", None),
        ("https://account.example@elsewhere.example/q/7", None),
        ("https://account.example:7/q/7", None),
        ("https://account.example/ q", None),
        (&long, None),
        ("", None),
    ] {
        let opens = asked.replace(r#""in""#, &format!(r#""open":"{says}","in""#));
        *desk.first.lock().unwrap() = opens;
        ask(&ana, LINK).await.unwrap();
        let Linking::Asked { open, .. } = ask(&ana, LINKING).await.unwrap() else {
            panic!("{says}: it waits all the same");
        };
        assert_eq!(open.as_deref(), told, "{says}");
        ask(&ana, STOP_LINKING).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_taken_back() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    assert_eq!(ask(&ana, STOP_LINKING).await.unwrap(), Linking::None);
    ask(&ana, LINK).await.unwrap();
    let bo = home.client("bo's app").await;
    ask(&bo, LINK).await.unwrap();

    assert_eq!(ask(&ana, STOP_LINKING).await.unwrap(), Linking::None);
    until("ana's is taken back", || {
        *desk.taken_back.lock().unwrap() == ["ana"]
    })
    .await;
    assert_eq!(ask(&ana, LINKING).await.unwrap(), Linking::None);
    // Bo's waits on, and Ana may ask anew.
    link(&bo, &desk, "bo", "18").await;
    link(&ana, &desk, "ana", "17").await;
    // One that is over is not taken back by it.
    let stands = ask(&ana, STOP_LINKING).await.unwrap();
    assert!(matches!(stands, Linking::Linked { .. }), "{stands:?}");
    let _assistant = assistant(&home, "17", "ana");
    say(&ana, "hello").await.unwrap();
}

/// A field the bridge has never heard of is not dropped without a word, by
/// any method.
#[tokio::test(flavor = "multi_thread")]
async fn a_field_the_bridge_does_not_know_is_refused() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    let setup = home.client("setup").await;
    let builder = home.client("the builder").await;
    link(&ana, &desk, "ana", "17").await;
    for method in CALLS.into_iter().chain([FOLLOW]) {
        let more = Value::Map(vec![(text("in_reply_to"), text("t9"))]);
        let refused = match method {
            FOLLOW => ana.open(method, more).await.err(),
            FORGET => setup.call(method, more).await.err(),
            TOLD => builder.call(method, more).await.err(),
            _ => ana.call(method, more).await.err(),
        };
        let e = refused.unwrap_or_else(|| panic!("{method} took it"));
        assert!(e.to_string().contains("in_reply_to"), "{method}: {e}");
        assert_eq!(code(e), Code::BadName, "{method}");
    }
    assert_eq!(desk.asked(), ["ana"], "nobody was asked by it");
}

#[tokio::test(flavor = "multi_thread")]
async fn how_a_question_ended_is_told() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    let error = |word: &str| format!(r#"{{"result":"error","v":1,"error":"{word}","why":"so"}}"#);
    for (line, told, why) in [
        (error("refused"), "refused", "so"),
        (error("expired"), "expired", "so"),
        (error("linked"), "taken", "so"),
        (error("no_home"), "no_assistant", "so"),
        (error("unreachable"), "unreachable", "so"),
        (error("a word of tomorrow's"), "failed", "so"),
        // What is no account's number would name another file.
        (agreed("../17"), "failed", ""),
        (agreed("link"), "failed", ""),
        (agreed(""), "failed", ""),
        (agreed("17").replace("pub", "other"), "failed", ""),
        ("not even a line".into(), "failed", ""),
    ] {
        // After it was asked, and in place of that.
        for at_once in [false, true] {
            let stands = if at_once {
                let before = std::mem::replace(&mut *desk.first.lock().unwrap(), line.clone());
                let stands = ask(&ana, LINK).await;
                *desk.first.lock().unwrap() = before;
                match stands {
                    Ok(stands) => stands,
                    Err(e) => {
                        assert_eq!((code(e), why), (Code::Storage, ""), "{line}");
                        continue;
                    }
                }
            } else {
                ask(&ana, LINK).await.unwrap();
                desk.answer("ana", &line);
                over(&ana).await
            };
            let Linking::Ended { how, why: says } = stands else {
                panic!("{line}: {stands:?}");
            };
            assert_eq!(how, told, "{line}");
            assert!(if why.is_empty() {
                !says.is_empty()
            } else {
                says == why
            });
        }
    }
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
    assert!(!home.dir.path().join("state/links.json").exists());

    // It closed without a word: the question is over, and may be asked again.
    ask(&ana, LINK).await.unwrap();
    let asked = desk.asked().len();
    ask(&ana, STOP_LINKING).await.unwrap();
    ask(&ana, LINK).await.unwrap();
    assert_eq!(desk.asked().len(), asked + 1);
}

/// An account's assistant works with its files and logins: two people never
/// share one.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_is_one_persons() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let assistant = assistant(&home, "17", "ana");
    let ana = home.client("ana's app").await;
    let bo = home.client("bo's app").await;
    link(&ana, &desk, "ana", "17").await;
    say(&ana, "from ana").await.unwrap();
    link(&bo, &desk, "bo", "17").await;
    // Its program is told last, and says until then that it is Ana's.
    assert_eq!(say(&ana, "still ana").await, Err(Code::NotLinked));
    assert_eq!(say(&bo, "not yet").await, Err(Code::NotLinked));
    *assistant.person.lock().unwrap() = Some("bo");
    say(&bo, "from bo").await.unwrap();
    assert_eq!(say(&ana, "still ana").await, Err(Code::NotLinked));
    assert!(!assistant.heard().contains("still ana"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_was_taken_back_is_told_from_a_program_that_does_not_run() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    link(&ana, &desk, "ana", "17").await;
    let sockets = home.dir.path().join("id");
    let followed = async || {
        let followed = follow(&ana, FollowArgs::default()).await;
        followed.err()
    };

    // Links are asked for, and this account has no socket: it is linked no
    // longer.
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
    assert_eq!(followed().await, Some(Code::NotLinked));
    // Neither is there: nothing runs, and nothing is known of the link.
    let away = home.dir.path().join("away.sock");
    std::fs::rename(sockets.join("link.sock"), &away).unwrap();
    assert_eq!(say(&ana, "hello").await, Err(Code::NoConversation));
    assert_eq!(followed().await, Some(Code::NoConversation));
    assert_eq!(
        code(ask(&ana, LINK).await.unwrap_err()),
        Code::NoConversation
    );
    // It runs again, and the link is as it was.
    let _assistant = assistant(&home, "17", "ana");
    std::fs::rename(&away, sockets.join("link.sock")).unwrap();
    say(&ana, "hello").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assistant_that_is_another_accounts_is_shown_to_no_one() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let ana = home.client("ana's app").await;
    link(&ana, &desk, "ana", "17").await;
    // Its name is right. Its number is not, or whom it was linked for, as
    // after one of the two was restored from a copy; or it says neither.
    for (app, id, person) in [
        ("pub", Some("18"), Some("ana")),
        ("pub", Some("17"), Some("bo")),
        ("pub", Some("17"), None),
        ("pub", None, Some("ana")),
        ("pub", None, None),
        ("other", Some("17"), Some("ana")),
    ] {
        let at = home.dir.path().join("id/17.sock");
        let _ = std::fs::remove_file(&at);
        let mut other = Assistant::new("acc-17");
        (other.app, other.account_id) = (app, id);
        *other.person.lock().unwrap() = person;
        let other = other.at(&at);
        assert_eq!(say(&ana, "a secret").await, Err(Code::NotLinked));
        let followed = follow(&ana, FollowArgs::default()).await;
        assert_eq!(followed.err(), Some(Code::NotLinked));
        assert!(
            !other.heard().contains("a secret"),
            "{app} {id:?} {person:?}"
        );
    }
    // And with both right it is hers.
    std::fs::remove_file(home.dir.path().join("id/17.sock")).unwrap();
    let _hers = assistant(&home, "17", "ana");
    say(&ana, "a secret").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_owner_links_and_never_from_a_page_the_assistant_can_change() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    for (device, why) in [
        ("ana's page", Code::ReadOnly),
        ("ana's preview", Code::ReadOnly),
        ("cy's app", Code::ReadOnly),
        ("no one's app", Code::NoPerson),
        ("ana's agent", Code::NoPerson),
        ("setup", Code::NoPerson),
        ("the builder", Code::NoPerson),
    ] {
        let client = home.client(device).await;
        for method in [LINK, LINKING, STOP_LINKING] {
            let refused = ask(&client, method).await.unwrap_err();
            assert_eq!(code(refused), why, "{device}: {method}");
        }
    }
    assert!(desk.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_who_has_the_app_no_longer_is_forgotten() {
    let mut home = Home::linked().await;
    let desk = Desk::at(&home);
    let _assistants = (assistant(&home, "17", "ana"), assistant(&home, "18", "bo"));
    let ana = home.client("ana's app").await;
    let bo = home.client("bo's app").await;
    let setup = home.client("setup").await;
    link(&ana, &desk, "ana", "17").await;
    link(&bo, &desk, "bo", "18").await;
    for device in [
        "ana's app",
        "bo's app",
        "ana's agent",
        "no one's app",
        "the builder",
    ] {
        let client = home.client(device).await;
        assert_eq!(forget(&client, "ana", 9).await, Err(Code::ReadOnly));
    }
    say(&ana, "still here").await.unwrap();

    forget(&setup, "ana", 5).await.unwrap();
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
    assert_eq!(ask(&ana, LINKING).await.unwrap(), Linking::None);
    say(&bo, "hello").await.unwrap();

    // Given back, they link anew, and what setup asked before comes late.
    link(&ana, &desk, "ana", "17").await;
    let Home { dir, node, .. } = home;
    node.shutdown().await;
    let mut home = Home::again(dir).await;
    let setup = home.client("setup").await;
    let ana = home.client("ana's app").await;
    for before in [5, 4] {
        forget(&setup, "ana", before).await.unwrap();
    }
    say(&ana, "hello").await.unwrap();

    // A question that waits goes with them.
    ask(&ana, LINK).await.unwrap();
    forget(&setup, "ana", 6).await.unwrap();
    until("it is taken back", || {
        *desk.taken_back.lock().unwrap() == ["ana"]
    })
    .await;
    assert_eq!(say(&ana, "hello").await, Err(Code::NotLinked));
}

/// Where the conversations are written down there is nothing to link, and
/// setup's request is still answered.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_written_down_is_not_linked() {
    let minute = Duration::from_secs(60);
    let mut home = Home::new(minute, minute).await;
    let ana = home.client("ana's app").await;
    for method in [LINK, LINKING, STOP_LINKING] {
        let refused = ana.call(method, Value::Null).await.unwrap_err();
        let CallError::Fault(fault) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(fault.code, FaultCode::NoSuchMethod, "{method}");
    }
    let setup = home.client("setup").await;
    forget(&setup, "ana", 1).await.unwrap();
}

#[test]
fn what_cannot_be_what_was_kept_is_not_taken_for_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("state")).unwrap();
    let file = dir.path().join("state/links.json");
    assert!(links(dir.path()).is_ok());
    for (text, right) in [
        (
            r#"{"accounts":{"ana":"17","bo":"18"},"forgotten":{"cy":3}}"#,
            true,
        ),
        (
            r#"{"accounts":{"ana":"17","bo":"17"},"forgotten":{}}"#,
            false,
        ),
        (r#"{"accounts":{"ana":"../17"},"forgotten":{}}"#, false),
        (r#"{"accounts":{"ana":"17"}}"#, false),
        ("", false),
    ] {
        std::fs::write(&file, text).unwrap();
        assert_eq!(links(dir.path()).is_ok(), right, "{text}");
    }
}
