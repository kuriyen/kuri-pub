use super::*;
use std::sync::Arc;

use kuri_pub::{ManifestBuilder, Origin};
use kuri_pub_depot::{Depot, DepotService, Settings};

struct Fixture {
    dir: tempfile::TempDir,
    client: Pub,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let depot = Depot::open(&dir.path().join("depot"), Settings::default()).unwrap();
    Fixture {
        client: Pub(Client::in_process(DepotService(Arc::new(depot)))),
        dir,
    }
}

/// 300 KiB, more than one buffer of the depot's.
fn blob() -> Vec<u8> {
    (0..300 * 1024u32).map(|i| (i % 251) as u8).collect()
}

fn put_bytes(f: &Fixture, bytes: &[u8]) -> Digest {
    let digest = Digest::sha256(bytes);
    let path = f.dir.path().join("upload");
    std::fs::write(&path, bytes).unwrap();
    let rt = tokio::runtime::Handle::current();
    tokio::task::block_in_place(|| rt.block_on(f.client.put(&digest, &path))).unwrap();
    digest
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_carries_on_from_what_the_file_holds() {
    let f = fixture();
    let bytes = blob();
    let digest = put_bytes(&f, &bytes);
    let to = f.dir.path().join("half");
    std::fs::write(&to, &bytes[..100_000]).unwrap();
    f.client
        .fetch(&digest, bytes.len() as u64, &to)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), bytes);
    // Whole already: nothing asked, and still checked.
    f.client
        .fetch(&digest, bytes.len() as u64, &to)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_that_cannot_end_right_says_so() {
    let f = fixture();
    let bytes = blob();
    let digest = put_bytes(&f, &bytes);
    let size = bytes.len() as u64;
    // What the file held before was not this blob's start.
    let wrong = f.dir.path().join("wrong");
    std::fs::write(&wrong, vec![7u8; 1000]).unwrap();
    let e = f.client.fetch(&digest, size, &wrong).await.unwrap_err();
    assert_eq!(e.code, Code::DigestMismatch, "{e}");
    // The manifest says more than the blob holds.
    let more = f.dir.path().join("more");
    let fetched = f.client.fetch(&digest, size + 10, &more);
    let e = tokio::time::timeout(std::time::Duration::from_secs(30), fetched)
        .await
        .expect("it gives up")
        .unwrap_err();
    assert_ne!(e.code, Code::DigestMismatch, "{e}");
    assert_eq!(std::fs::read(&more).unwrap(), bytes, "what came is kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_fetch_has_a_bound() {
    let f = fixture();
    let bytes = blob();
    let digest = put_bytes(&f, &bytes);
    assert_eq!(
        f.client
            .fetch_whole(&digest, bytes.len() as u64)
            .await
            .unwrap(),
        bytes
    );
    let e = f
        .client
        .fetch_whole(&digest, bytes.len() as u64 - 1)
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::TooLarge, "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_is_found_with_its_position() {
    let f = fixture();
    let page = put_bytes(&f, b"page\n");
    let (kind, name) = (Kind::new("app").unwrap(), Name::new("page").unwrap());
    let mut published = Vec::new();
    for v in ["1.0", "1.1"] {
        let m = ManifestBuilder::new(&kind, &name, &Version::new(v).unwrap())
            .file("index.html", &page, 5)
            .origin(&Origin::Upload)
            .build()
            .unwrap();
        f.client.publish(&m).await.unwrap();
        published.push(m);
    }
    let stable = Channel::new("stable").unwrap();
    let first = f
        .client
        .set_channel(&published[0], &stable, Some(0))
        .await
        .unwrap();
    let found = f.client.on_channel(&kind, &name, &stable).await.unwrap();
    assert_eq!(found.manifest.version().as_str(), "1.0");
    assert_eq!(found.seq, Some(first.seq));
    // Moved under the caller's feet: refused.
    let e = f
        .client
        .set_channel(&published[1], &stable, Some(first.seq + 7))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::ChannelMoved, "{e}");
    assert_eq!(
        f.client.versions(&kind, &name).await.unwrap(),
        ["1.0".to_owned(), "1.1".to_owned()].into()
    );
}
