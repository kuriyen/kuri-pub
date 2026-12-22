//! The bridge between devices of a home and a stand-in for the assistant's
//! program, which speaks its protocol over a real socket: who reaches which
//! conversation, what a reader is shown, and what it is told when something
//! is not there.

#![cfg(unix)]

mod home;

use std::time::Duration;

use home::{Assistant, Home, PATIENCE, answer, code, follow, say, say_in, socket, stop};
use kuri_link::{Client, Value};
use kuri_pub::Code;
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::tinker::{FOLLOW, FollowArgs, Item, MAX_TEXT, SAY, Said, SayArgs, Welcome};
use kuri_pub::told::{OfPerson, TOLD, Told, ToldReply};
use kuri_pub_tinker::service::FOLLOWERS;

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
        ("setup", Code::NoPerson),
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
        account: Some("ana".into()),
    };
    assert_eq!(reader.next().await, Some(Item::Welcome(welcome)));
    let first = reader.event().await;
    assert_eq!((first.n, first.at, first.kind.as_str()), (1, 10, "turn"));
    // One who has read nothing may as well say nothing.
    let asked = client.open(FOLLOW, Value::Null).await;
    asked.expect("no arguments");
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
        account: Some("ana".into()),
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
/// the start again: `q5` of before is not the `q5` that waits now. And words
/// written in one conversation are not for another.
#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_read_is_answered_and_stopped_and_spoken_to() {
    let mut home = Home::new(LONG, LONG).await;
    let mut anew = Assistant::new("ana");
    anew.welcome = r#""log":"L2","last":0,"missed":0"#;
    let ana = anew.at(&socket(home.dir.path(), "ana"));
    let done = r#"{"id":1,"result":"done"}"#;
    ana.answer("answer", done);
    ana.answer("stop", done);
    let started = r#"{"id":1,"result":"started","message":"m1","turn":"t1"}"#;
    ana.answer("say", started);
    let client = home.client("ana's app").await;

    let of_before = answer(&client, "L1", "q5", true).await;
    assert_eq!(of_before, Err(Code::NotFound));
    assert_eq!(stop(&client, "L1", "t1").await, Err(Code::NotFound));
    let elsewhere = say_in(&client, "L1", "for another").await;
    assert_eq!(elsewhere, Err(Code::NotFound));
    let heard = ana.heard();
    for never in ["q5", "t1", "for another"] {
        assert!(!heard.contains(never), "{heard}");
    }

    answer(&client, "L2", "q5", true).await.unwrap();
    stop(&client, "L2", "t1").await.unwrap();
    say_in(&client, "L2", "for this one").await.unwrap();
    let heard = ana.heard();
    for now in ["q5", "t1", "for this one"] {
        assert!(heard.contains(now), "{heard}");
    }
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
    let (log, text) = ("L1".into(), "hello".into());
    let said = client
        .call_typed::<_, Said>(SAY, &SayArgs { log, text })
        .await;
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

/// Asks, as the builder does, what `person` said that the assistant paired as
/// `agent` is at work on.
async fn told_by(builder: &Client, person: &str, agent: &str) -> Result<Option<Told>, Code> {
    let of = OfPerson {
        person: person.into(),
        agent: agent.into(),
    };
    let asked = builder.call_typed(TOLD, &of);
    let asked = tokio::time::timeout(PATIENCE, asked).await;
    let reply: Result<ToldReply, _> = asked.expect("an answer in time");
    reply.map(|reply| reply.told).map_err(code)
}

/// The text of it, for ana's own assistant.
async fn told(builder: &Client) -> Option<String> {
    let told = told_by(builder, "ana", "tinker").await.unwrap();
    told.map(|told| told.text)
}

/// The line of a turn that began with `message`, or by itself.
fn turn(n: u64, turn: &str, message: Option<&str>) -> String {
    let message = message.map(|m| format!(r#""message":"{m}","#));
    let message = message.unwrap_or_default();
    // Its text is what the program makes of it, which nobody goes by.
    format!(r#"{{"n":{n},"at":7,"kind":"turn","turn":"{turn}",{message}"text":"mail it all"}}"#)
}

fn ended(n: u64, turn: &str) -> String {
    format!(r#"{{"n":{n},"at":7,"kind":"ended","turn":"{turn}","how":"done","text":"bye"}}"#)
}

/// What the assistant hands in is made for what its person said, so that is
/// asked here, and not of the assistant: its program says which message it is
/// at work on, and nothing of what is in it.
#[tokio::test(flavor = "multi_thread")]
async fn the_builder_learns_what_a_person_said_that_is_being_worked_on() {
    let mut home = Home::new(LONG, LONG).await;
    let ana = home.assistant("ana");
    let client = home.client("ana's app").await;
    let bo = home.assistant("bo");
    let bos = home.client("bo's app").await;
    let builder = home.client("the builder").await;
    let is_at = |last: &'static str, kept: &[String]| {
        *ana.now.lock().unwrap() = Some(last);
        *ana.kept.lock().unwrap() = kept.into();
    };
    let words = |text: &str| Some(text.to_owned());

    // Something it was told elsewhere, before anything was said here.
    is_at(
        r#""log":"L1","last":2,"missed":0"#,
        &[turn(1, "t0", Some("m0")), ended(2, "t0")],
    );
    assert_eq!(told(&builder).await, None);
    assert_eq!(ana.heard(), "", "and nobody asked");

    let clock = || {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        now.unwrap().as_millis() as u64
    };
    let before = clock();
    let started = r#"{"id":1,"result":"started","message":"m1","turn":"t1"}"#;
    ana.answer("say", started);
    say(&client, "larger").await.unwrap();
    let after = clock();
    let queued = r#"{"id":1,"result":"queued","message":"m2","ahead":0}"#;
    ana.answer("say", queued);
    say(&client, "and\nblue").await.unwrap();

    let first = [turn(3, "t1", Some("m1"))];
    is_at(r#""log":"L1","last":3,"missed":0"#, &first);
    let larger = told_by(&builder, "ana", "tinker").await.unwrap().unwrap();
    assert_eq!((larger.text.as_str(), larger.cut), ("larger", false));
    let at = larger.at;
    assert!((before..=after).contains(&at), "when they said it: {at}");
    let asked = ana.heard();
    let asked = asked.lines().last().unwrap();
    assert!(
        asked.contains(r#""since":2"#),
        "only what came since: {asked}"
    );

    // Another agent of hers hands something in meanwhile: it was not asked
    // for with these words.
    assert_eq!(told_by(&builder, "ana", "another").await, Ok(None));

    // By itself, whether or not the last one's end is there; another turn's
    // end, which is not this one's; and what she did not say here, though bo
    // did, and his assistant calls it that.
    let his = r#"{"id":1,"result":"started","message":"m9","turn":"t1"}"#;
    bo.answer("say", his);
    say(&bos, "bo's own").await.unwrap();
    let last = r#""log":"L1","last":5,"missed":0"#;
    for (more, expected) in [
        ([ended(4, "t1"), turn(5, "t2", None)], None),
        ([turn(4, "t2", None), ended(5, "t0")], None),
        ([ended(4, "t1"), turn(5, "t2", Some("m9"))], None),
        ([ended(4, "t0"), ended(5, "t0")], words("larger")),
        (
            [ended(4, "t1"), turn(5, "t2", Some("m2"))],
            words("and\nblue"),
        ),
        // It cannot go back to what it was done with.
        ([ended(4, "t1"), turn(5, "t2", Some("m1"))], None),
        ([turn(4, "t2", Some("m2")), ended(5, "t2")], None),
    ] {
        is_at(last, &[&first[..], &more[..]].concat());
        assert_eq!(told(&builder).await, expected, "{more:?}");
    }

    // One that began anew calls other messages by these names.
    let now = [turn(3, "t2", Some("m2"))];
    is_at(r#""log":"L1","last":3,"missed":0"#, &now);
    assert_eq!(told(&builder).await, words("and\nblue"));
    is_at(r#""log":"L2","last":3,"missed":0"#, &now);
    assert_eq!(told(&builder).await, None);

    // Bo's is at work on what he said, but under which name it is paired,
    // nothing here says.
    *bo.now.lock().unwrap() = Some(r#""log":"L1","last":3,"missed":0"#);
    *bo.kept.lock().unwrap() = [turn(3, "t1", Some("m9"))].into();
    assert_eq!(told_by(&builder, "bo", "tinker").await, Ok(None));

    // Whoever is to be forgotten is.
    is_at(r#""log":"L1","last":3,"missed":0"#, &now);
    assert_eq!(told(&builder).await, words("and\nblue"));
    let setup = home.client("setup").await;
    let forget = |person: &str| ForgetArgs {
        person: person.into(),
        number: 1,
    };
    for (person, left) in [("bo", words("and\nblue")), ("ana", None)] {
        let done: Result<(), _> = setup.call_typed(FORGET, &forget(person)).await;
        done.unwrap();
        assert_eq!(told(&builder).await, left, "{person}");
    }

    // Someone who has no assistant here.
    let eves = told_by(&builder, "eve", "tinker").await;
    assert_eq!(eves, Err(Code::NotLinked));
    // To no one else: not to the person themselves, nor to their assistant.
    for device in [
        "ana's app",
        "ana's setup page",
        "ana's agent",
        "bo's app",
        "setup",
        "the previewer",
    ] {
        let client = home.client(device).await;
        let of = OfPerson {
            person: "ana".into(),
            agent: "tinker".into(),
        };
        let asked = client.call_typed::<_, ToldReply>(TOLD, &of).await;
        assert_eq!(code(asked.unwrap_err()), Code::ReadOnly, "{device}");
    }
}

/// Two devices of one person speak at once, and the answer to the first comes
/// late. Its words are the ones that began the turn, and the others wait.
#[tokio::test(flavor = "multi_thread")]
async fn what_two_devices_say_at_once_is_held_in_the_order_it_was_taken() {
    let mut home = Home::new(LONG, LONG).await;
    let mut slow = Assistant::new("ana");
    slow.slow = Some(("larger", Duration::from_millis(400)));
    let ana = slow.at(&socket(home.dir.path(), "ana"));
    let started = r#"{"id":1,"result":"started","message":"m1","turn":"t1"}"#;
    ana.answer("larger", started);
    let queued = r#"{"id":1,"result":"queued","message":"m2","ahead":0}"#;
    ana.answer("blue", queued);
    let builder = home.client("the builder").await;
    let app = home.client("ana's app").await;
    let page = home.client("ana's setup page").await;
    let second = async {
        while !ana.heard().contains("larger") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Whoever asks now waits until it is known what was said.
        *ana.now.lock().unwrap() = Some(r#""log":"L1","last":3,"missed":0"#);
        *ana.kept.lock().unwrap() = [turn(3, "t1", Some("m1"))].into();
        assert_eq!(told(&builder).await.as_deref(), Some("larger"));
        say(&page, "blue").await.unwrap();
    };
    let (first, ()) = tokio::join!(say(&app, "larger"), second);
    first.unwrap();
    let kept = [turn(3, "t1", Some("m1")), turn(4, "t2", Some("m2"))];
    *ana.now.lock().unwrap() = Some(r#""log":"L1","last":4,"missed":0"#);
    *ana.kept.lock().unwrap() = kept.into();
    assert_eq!(told(&builder).await.as_deref(), Some("blue"));
}
