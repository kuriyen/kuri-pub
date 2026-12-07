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

/// Gives `bytes`, then breaks, as a stream the network resets does.
struct Breaks(Vec<u8>);

impl tokio::io::AsyncRead for Breaks {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.0.is_empty() {
            return std::task::Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()));
        }
        let n = self.0.len().min(buf.remaining());
        buf.put_slice(&self.0[..n]);
        self.0.drain(..n);
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn what_came_before_a_break_counts() {
    let mut to = Vec::new();
    let got = append(&mut Breaks(vec![1; 1000]), &mut to).await.unwrap();
    assert_eq!((got, to.len()), (1000, 1000));
}

/// A disk with no room left.
struct Full;

impl tokio::io::AsyncWrite for Full {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Err(std::io::ErrorKind::StorageFull.into()))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_failure_to_write_is_this_sides() {
    let e = append(&mut Breaks(vec![1; 1000]), &mut Full)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::StorageFull, "{e}");
}

/// Holds what is written until it is flushed, as a tokio file may.
#[derive(Default)]
struct Lazy {
    held: Vec<u8>,
    flushed: Vec<u8>,
}

impl tokio::io::AsyncWrite for Lazy {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.held.extend_from_slice(bytes);
        std::task::Poll::Ready(Ok(bytes.len()))
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let held = std::mem::take(&mut self.held);
        self.flushed.extend(held);
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// The next ask starts from the file's length, so what came is in it
/// before `append` returns.
#[tokio::test]
async fn what_came_is_written_out_before_the_next_ask() {
    let mut to = Lazy::default();
    append(&mut Breaks(vec![1; 1000]), &mut to).await.unwrap();
    assert_eq!(to.flushed.len(), 1000);
}
