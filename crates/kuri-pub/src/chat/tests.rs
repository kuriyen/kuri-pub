use super::*;

fn read_all(bytes: &[u8], step: usize) -> Result<Vec<Value>, ChatError> {
    let mut items = Items::new();
    let mut out = Vec::new();
    for chunk in bytes.chunks(step) {
        items.push(chunk);
        while let Some(v) = items.take_item()? {
            out.push(v);
        }
    }
    assert!(!items.is_partial());
    Ok(out)
}

fn digest(b: u8) -> Digest {
    Digest::sha256(&[b])
}

fn events() -> Vec<Event> {
    vec![
        Event::Say("好的，按鈕改大一點。".into()),
        Event::Step("building".into()),
        Event::candidate(
            &Version::new("1.0+p1").unwrap(),
            &digest(1),
            &digest(2),
            "preview",
        ),
        Event::Failed("test: 2 failed".into()),
    ]
}

#[test]
fn events_read_back_as_sent_whatever_the_chunks() {
    let mut stream = Vec::new();
    for e in events() {
        stream.extend(e.encode().unwrap());
    }
    for step in [1, 7, stream.len()] {
        let got: Vec<Event> = read_all(&stream, step)
            .unwrap()
            .iter()
            .map(|v| Event::read(v).unwrap().unwrap())
            .collect();
        assert_eq!(got, events());
    }
}

#[test]
fn a_message_reads_back_as_sent() {
    let m = Message {
        say: "make the button bigger".into(),
    };
    let got = read_all(&m.encode().unwrap(), 3).unwrap();
    assert_eq!(Message::read(&got[0]).unwrap(), Some(m));
}

fn map(entries: &[(&str, Value)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
            .collect(),
    )
}

#[test]
fn unknown_keys_and_items_are_ignored() {
    let v = map(&[
        ("say", Value::Text("hi".into())),
        ("mood", Value::Bool(true)),
    ]);
    assert_eq!(Event::read(&v).unwrap(), Some(Event::Say("hi".into())));
    assert_eq!(
        Message::read(&v).unwrap(),
        Some(Message { say: "hi".into() })
    );
    let v = map(&[("mood", Value::Bool(true))]);
    assert_eq!(Event::read(&v).unwrap(), None);
    assert_eq!(Message::read(&v).unwrap(), None);
}

#[test]
fn an_event_of_two_known_keys_is_refused() {
    let v = map(&[
        ("say", Value::Text("hi".into())),
        ("failed", Value::Text("no".into())),
    ]);
    assert!(Event::read(&v).unwrap_err().0.contains("not one"));
}

#[test]
fn wrong_types_are_refused() {
    for key in ["say", "step", "failed"] {
        let v = map(&[(key, Value::Bool(true))]);
        assert!(Event::read(&v).is_err(), "{key}");
    }
    assert!(Event::read(&map(&[("candidate", Value::Text("x".into()))])).is_err());
    assert!(Message::read(&map(&[("say", Value::Bool(true))])).is_err());
    assert!(Event::read(&Value::Text("say".into())).is_err());
}

#[test]
fn a_say_is_at_most_16_kib() {
    let at = "a".repeat(MAX_SAY);
    let over = "a".repeat(MAX_SAY + 1);
    Message { say: at.clone() }.encode().unwrap();
    Event::Say(at).encode().unwrap();
    assert!(Message { say: over.clone() }.encode().is_err());
    assert!(Event::Say(over.clone()).encode().is_err());
    let v = map(&[("say", Value::Text(over))]);
    assert!(Message::read(&v).is_err());
    assert!(Event::read(&v).is_err());
}

#[test]
fn long_text_is_cut_at_character_boundaries() {
    assert_eq!(say_pieces(""), [""]);
    assert_eq!(say_pieces("short"), ["short"]);
    // Three bytes a character, so 16 KiB falls inside one.
    let text = "字".repeat(MAX_SAY / 3 * 2);
    let pieces = say_pieces(&text);
    assert!(pieces.len() > 1);
    assert!(pieces.iter().all(|p| p.len() <= MAX_SAY && !p.is_empty()));
    assert_eq!(pieces.concat(), text);
}

/// The head of a text string of `n` bytes, as CBOR writes it.
fn text_head(n: u32) -> Vec<u8> {
    let mut h = vec![0x7a];
    h.extend(n.to_be_bytes());
    h
}

#[test]
fn an_item_is_at_most_64_kib() {
    // A map of one key whose text fills the item to exactly MAX_ITEM.
    let fixed = 1 + 1 + 1 + 5; // map head, key head, key "a", text head
    let mut exact = vec![0xa1, 0x61, b'a'];
    exact.extend(text_head((MAX_ITEM - fixed) as u32));
    exact.extend(vec![b'x'; MAX_ITEM - fixed]);
    assert_eq!(exact.len(), MAX_ITEM);
    assert_eq!(read_all(&exact, 4096).unwrap().len(), 1);

    let mut over = vec![0xa1, 0x61, b'a'];
    over.extend(text_head((MAX_ITEM - fixed + 1) as u32));
    over.extend(vec![b'x'; MAX_ITEM - fixed + 1]);
    let e = read_all(&over, 4096).unwrap_err();
    assert!(e.0.contains("longer than"), "{e}");

    // A length that claims far more is refused once the window is full,
    // not waited on.
    let mut items = Items::new();
    let mut claim = vec![0xa1, 0x61, b'a', 0x7b];
    claim.extend(u64::MAX.to_be_bytes());
    items.push(&claim);
    assert_eq!(items.take_item().unwrap(), None);
    items.push(&vec![0u8; MAX_ITEM]);
    assert!(items.take_item().is_err());

    let big = Event::Failed("x".repeat(MAX_ITEM)).encode().unwrap_err();
    assert!(big.0.contains("over"), "{big}");
}

#[test]
fn what_is_not_an_item_is_refused() {
    // A float is outside the subset.
    let mut items = Items::new();
    items.push(&[0xa1, 0x61, b'a', 0xf9, 0x3c, 0x00]);
    assert!(items.take_item().is_err());
    // A cut-short item is held, and shows at the end.
    let mut items = Items::new();
    items.push(&Event::Step("testing".into()).encode().unwrap()[..3]);
    assert_eq!(items.take_item().unwrap(), None);
    assert!(items.is_partial());
}

#[test]
fn the_args_name_a_version_or_a_channel() {
    let args = ChatArgs {
        kind: Kind::new("app").unwrap(),
        name: Name::new("kuri-pub").unwrap(),
        version: Some(Version::new("0.5").unwrap()),
        channel: None,
    };
    let v = Value::serialized(&args).unwrap();
    assert_eq!(v.deserialized::<ChatArgs>().unwrap(), args);
    assert_eq!(
        args.base().unwrap(),
        Base::Version(&Version::new("0.5").unwrap())
    );
    // An older front end's arguments, three keys, still read.
    let old = map(&[
        ("kind", Value::Text("app".into())),
        ("name", Value::Text("kuri-pub".into())),
        ("version", Value::Text("0.5".into())),
    ]);
    assert_eq!(old.deserialized::<ChatArgs>().unwrap(), args);

    let stable = Channel::new("stable").unwrap();
    let on = ChatArgs {
        version: None,
        channel: Some(stable.clone()),
        ..args.clone()
    };
    let v = Value::serialized(&on).unwrap();
    assert_eq!(v.deserialized::<ChatArgs>().unwrap(), on);
    assert_eq!(on.base().unwrap(), Base::Channel(&stable));
    let both = ChatArgs {
        channel: Some(stable),
        ..args.clone()
    };
    assert!(both.base().is_err());
    let neither = ChatArgs {
        version: None,
        ..args
    };
    assert!(neither.base().is_err());
    let bad = map(&[
        ("kind", Value::Text("app".into())),
        ("name", Value::Text("a/b".into())),
        ("version", Value::Text("1".into())),
    ]);
    assert!(bad.deserialized::<ChatArgs>().is_err());
}

#[test]
fn each_app_has_its_own_builder_name_and_it_reads_one_way() {
    let app = |k: &str, n: &str| app_for(&Kind::new(k).unwrap(), &Name::new(n).unwrap());
    // The page's own name, which front/lib/builder.dart writes the same way.
    assert_eq!(
        app("app", "kuri-pub").as_deref(),
        Some("pub-build:app:kuri-pub")
    );
    // A qualified kind keeps its dot; `:` still splits it one way.
    assert_eq!(
        app("mod.bg3", "a.b").as_deref(),
        Some("pub-build:mod.bg3:a.b")
    );
    // Kuri Link registers no name with whitespace, nor one over its limit.
    assert_eq!(app("app", "two words"), None);
    // A name alone stays under it; a long qualified kind can pass it.
    let kind = format!("{}.{}", "k".repeat(64), "q".repeat(64));
    let fits = "n".repeat(MAX_APP_NAME - "pub-build:".len() - kind.len() - 1);
    assert_eq!(app(&kind, &fits).map(|a| a.len()), Some(MAX_APP_NAME));
    assert_eq!(app(&kind, &format!("{fits}n")), None);
}
