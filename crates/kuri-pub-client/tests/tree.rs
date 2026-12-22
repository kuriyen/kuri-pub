//! An agent's fetch from a builder that does not send what it said.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use kuri_link::{AppError, BoxFuture, Caller, Node, OpenHandler, PeerSet, Relays, Service, Value};
use kuri_pub::build::BaseReply;
use kuri_pub::{Code, Digest};
use kuri_pub_client::build::Builder;
use tokio::io::AsyncWriteExt;

/// Says the source is `said` and sends `sent`.
struct Sends {
    said: Vec<u8>,
    sent: Vec<u8>,
}

impl Service for Sends {
    fn call(
        self: Arc<Self>,
        _: Caller,
        _: String,
        _: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        let reply = BaseReply {
            version: "1.0".into(),
            manifest: Digest::sha256(b"manifest").into(),
            source: Digest::sha256(&self.said).into(),
        };
        Box::pin(async move { Ok(Value::serialized(&reply).unwrap()) })
    }

    fn accept_open(
        self: Arc<Self>,
        _: Caller,
        _: String,
        _: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            let run: OpenHandler = Box::new(move |mut io| {
                Box::pin(async move {
                    let _ = io.send.write_all(&self.sent).await;
                    let _ = io.send.shutdown().await;
                })
            });
            Ok(run)
        })
    }
}

fn packed(page: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("page.txt"), page).unwrap();
    let mut packed = Vec::new();
    kuri_pub::tree::write(dir.path(), &|_, _| false, &mut packed).unwrap();
    packed
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_is_not_the_one_said_is_not_unpacked() {
    let app = "pub-build:app:page";
    let node = || {
        Node::builder()
            .relays(Relays::None)
            .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
    };
    let own = node().bind().await.unwrap();
    let peers = PeerSet::new();
    peers.insert(own.id()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let fetch = async |sent: &str| {
        let (said, sent) = (packed("said"), packed(sent));
        let serving = node()
            .authorizer(peers.clone())
            .serve(app, Sends { said, sent })
            .bind();
        let serving = serving.await.unwrap();
        let client = own.connect(serving.bound_addr(), app).await.unwrap();
        let fetched = Builder(client).fetch(None, &dir.path().join("tree")).await;
        serving.shutdown().await;
        fetched
    };
    let fault = fetch("sent").await.unwrap_err();
    assert_eq!(fault.code, Code::Storage);
    assert!(fault.detail.contains("not the source"), "{fault}");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    assert_eq!(fetch("said").await.unwrap().as_str(), "1.0");
}
