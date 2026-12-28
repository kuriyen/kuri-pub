use super::*;

fn read_all(bytes: &[u8], step: usize) -> Result<Vec<Value>, StreamError> {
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

#[test]
fn items_read_back_as_sent_whatever_the_chunks() {
    let sent: Vec<Vec<u8>> = ["好的，按鈕改大一點。", "building", ""]
        .iter()
        .map(|text| item(&[("step", Value::Text((*text).into()))]).unwrap())
        .collect();
    let stream = sent.concat();
    for step in [1, 7, stream.len()] {
        let got = read_all(&stream, step).unwrap();
        let again: Vec<_> = got.iter().map(|v| cbor::encode(v).unwrap()).collect();
        assert_eq!(again, sent);
    }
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

    let big = item(&[("a", Value::Text("x".repeat(MAX_ITEM)))]).unwrap_err();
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
    items.push(&item(&[("step", Value::Text("testing".into()))]).unwrap()[..3]);
    assert_eq!(items.take_item().unwrap(), None);
    assert!(items.is_partial());
}
