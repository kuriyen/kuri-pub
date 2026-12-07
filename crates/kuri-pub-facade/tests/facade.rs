//! What a facade adds between a client and a depot, on Kuri Link nodes over
//! loopback with relays off: answering when it has no depot, keeping to the
//! contract's methods, passing the depot's faults on as they came, and
//! finding its depot again. That it answers the whole contract as the depot
//! does is the depot's own test suite, which runs through a facade too.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kuri_link::{
    Allowlist, AppError, CallError, Client, FaultCode, Methods, Node, NodeKey, PeerId, Relays,
    Service, Value,
};
use kuri_pub::methods::{self, GetArgs, PutArgs, PutResult};
use kuri_pub::{Code, Digest, Fault};
use kuri_pub_depot::{Depot, DepotService, Settings};
use kuri_pub_facade::Facade;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Longer than a dial that cannot get through takes to give up.
const PATIENCE: Duration = Duration::from_secs(30);

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// A node at `at` serving `service` as `pub` to the holder of `admits` alone.
async fn serving(service: impl Service, admits: PeerId, key: NodeKey, at: SocketAddr) -> Node {
    try_serving(service, admits, key, at)
        .await
        .expect("the node binds")
}

async fn try_serving(
    service: impl Service,
    admits: PeerId,
    key: NodeKey,
    at: SocketAddr,
) -> Result<Node, kuri_link::Error> {
    Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind_addr(at)
        .authorizer(Allowlist::new([admits]))
        .serve(kuri_pub::APP, service)
        .bind()
        .await
}

/// A client with `key` of `pub` on `node`, and the client's own node.
async fn client_of(node: &Node, key: NodeKey) -> (Node, Client) {
    let own = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind_addr(loopback())
        .bind()
        .await
        .expect("the client binds");
    let client = own
        .connect(node.bound_addr(), kuri_pub::APP)
        .await
        .expect("the client connects");
    (own, client)
}

/// A depot on `dir`, as `key`, for the facade with `facade`'s key.
///
/// A depot shut down a moment ago may still hold `dir`, and its address:
/// its node's shutdown returns before the task serving a stream has
/// dropped the depot, and the store and the socket are free only then. A depot's host restarting is a
/// new process, which never sees this; a test reopening the store in the
/// same process waits for it.
async fn depot_node(dir: &Path, facade: &NodeKey, key: NodeKey, at: SocketAddr) -> Node {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let depot = loop {
        match Depot::open(dir, Settings::default()) {
            Err(e)
                if e.kind() == std::io::ErrorKind::ResourceBusy
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(25)).await
            }
            opened => break opened.expect("the depot opens"),
        }
    };
    // Its port, too, is free only once the node shut down a moment ago has
    // let go of its socket.
    let service = DepotService(Arc::new(depot));
    loop {
        match try_serving(service.clone(), facade.public(), key.clone(), at).await {
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(25)).await
            }
            bound => break bound.expect("the node binds"),
        }
    }
}

/// A facade's node, the facade on it reaching the depot at `depot`, and a
/// client of the facade.
struct Front {
    facade: Facade,
    node: Node,
    client: Client,
    _client_node: Node,
}

async fn front(key: NodeKey, depot: Option<&Node>) -> Front {
    let client_key = NodeKey::generate();
    let facade = Facade::new();
    let node = serving(facade.clone(), client_key.public(), key, loopback()).await;
    if let Some(depot) = depot {
        let to_depot = node
            .connect(depot.bound_addr(), kuri_pub::APP)
            .await
            .expect("the facade reaches its depot");
        facade.reach(to_depot);
    }
    let (_client_node, client) = client_of(&node, client_key).await;
    Front {
        facade,
        node,
        client,
        _client_node,
    }
}

/// The contract's code in a fault that came through as the app's own.
fn code(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message),
        other => panic!("expected a depot's fault, got {other}"),
    }
}

fn empty() -> Value {
    Value::Map(Vec::new())
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_depot_every_method_answers_storage() {
    let front = front(NodeKey::generate(), None).await;
    for method in methods::CALLS {
        let fault = code(front.client.call(method, empty()).await.unwrap_err());
        assert_eq!(fault.code, Code::Storage, "{method}: {fault}");
    }
    for method in methods::OPENS {
        let fault = code(front.client.open(method, empty()).await.unwrap_err());
        assert_eq!(fault.code, Code::Storage, "{method}: {fault}");
    }
}

/// A depot that answers whatever it is asked, and counts what it was asked.
fn anything(asked: Arc<AtomicUsize>) -> Methods {
    let counted = asked.clone();
    Methods::new()
        .unary("secret", move |_caller, _args| {
            counted.fetch_add(1, Ordering::SeqCst);
            async { Ok(Value::Text("secret".into())) }
        })
        .duplex("tunnel", move |_caller, _args, _io| {
            asked.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        })
        .unary(methods::KINDS, |_caller, _args| async {
            Ok(Value::Array(Vec::new()))
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_contract_s_methods_reach_the_depot() {
    let facade_key = NodeKey::generate();
    let asked = Arc::new(AtomicUsize::new(0));
    let depot = serving(
        anything(asked.clone()),
        facade_key.public(),
        NodeKey::generate(),
        loopback(),
    )
    .await;
    let front = front(facade_key, Some(&depot)).await;

    for refused in [
        front.client.call("secret", empty()).await.map(drop),
        front.client.open("tunnel", empty()).await.map(drop),
    ] {
        match refused.unwrap_err() {
            CallError::Fault(f) => assert_eq!(f.code, FaultCode::NoSuchMethod, "{f}"),
            other => panic!("expected no such method, got {other}"),
        }
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the depot was asked");
    // A method of the contract goes through.
    let kinds = front.client.call(methods::KINDS, empty()).await.unwrap();
    assert_eq!(kinds, Value::Array(Vec::new()));
}

/// A depot whose methods fail each its own way.
fn failing() -> Methods {
    Methods::new()
        .unary(methods::KINDS, |_caller, _args| async {
            Err(AppError::Failed("conflict: stored sha256:00".into()))
        })
        .unary(methods::LIST, |_caller, _args| async {
            Err(AppError::BadArgs("not a map".into()))
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_depot_s_faults_pass_through_as_they_came() {
    let facade_key = NodeKey::generate();
    let depot = serving(
        failing(),
        facade_key.public(),
        NodeKey::generate(),
        loopback(),
    )
    .await;
    let front = front(facade_key, Some(&depot)).await;
    let fault = |e: CallError| match e {
        CallError::Fault(f) => f,
        other => panic!("expected a fault, got {other}"),
    };

    let app = fault(
        front
            .client
            .call(methods::KINDS, empty())
            .await
            .unwrap_err(),
    );
    assert_eq!(
        (app.code, app.message.as_str()),
        (FaultCode::App, "conflict: stored sha256:00")
    );
    let bad = fault(front.client.call(methods::LIST, empty()).await.unwrap_err());
    assert_eq!(
        (bad.code, bad.message.as_str()),
        (FaultCode::BadRequest, "not a map")
    );
    // The depot serves neither of these: it is older than the facade.
    let call = fault(
        front
            .client
            .call(methods::VERSIONS, empty())
            .await
            .unwrap_err(),
    );
    assert_eq!(
        (call.code, call.message.as_str()),
        (FaultCode::NoSuchMethod, methods::VERSIONS)
    );
    let open = fault(front.client.open(methods::GET, empty()).await.unwrap_err());
    assert_eq!(
        (open.code, open.message.as_str()),
        (FaultCode::NoSuchMethod, methods::GET)
    );
}

/// The facade turned away by its depot, which admits another key.
#[tokio::test(flavor = "multi_thread")]
async fn a_depot_that_refuses_the_facade_is_storage() {
    let dir = tempfile::tempdir().unwrap();
    let stranger = NodeKey::generate();
    let depot = depot_node(dir.path(), &stranger, NodeKey::generate(), loopback()).await;
    let front = front(NodeKey::generate(), None).await;
    // Kuri Link admits a caller request by request, not in the handshake.
    let to_depot = front
        .node
        .connect(depot.bound_addr(), kuri_pub::APP)
        .await
        .expect("the facade connects");
    front.facade.reach(to_depot);
    let fault = code(
        front
            .client
            .call(methods::KINDS, empty())
            .await
            .unwrap_err(),
    );
    assert_eq!(fault.code, Code::Storage, "{fault}");
}

/// The address `node` is bound at, to bind a restarted node at again.
fn bound(node: &Node) -> SocketAddr {
    *node
        .bound_addr()
        .addrs
        .first()
        .expect("bound to an address")
}

async fn kinds(client: &Client) -> Result<Value, CallError> {
    tokio::time::timeout(PATIENCE, client.call(methods::KINDS, empty()))
        .await
        .expect("an answer in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_depot_that_restarts_is_reached_again() {
    let dir = tempfile::tempdir().unwrap();
    let facade_key = NodeKey::generate();
    let depot_key = NodeKey::generate();
    let depot = depot_node(dir.path(), &facade_key, depot_key.clone(), loopback()).await;
    let at = bound(&depot);
    let front = front(facade_key.clone(), Some(&depot)).await;
    kinds(&front.client).await.expect("the depot answers");

    depot.shutdown().await;
    let fault = code(kinds(&front.client).await.unwrap_err());
    assert_eq!(fault.code, Code::Storage, "{fault}");

    // The same depot, key and store, at the same place.
    let _depot = depot_node(dir.path(), &facade_key, depot_key, at).await;
    kinds(&front.client)
        .await
        .expect("the facade dials its depot again");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_cut_off_at_the_client_leaves_no_temporary_file_at_the_depot() {
    let dir = tempfile::tempdir().unwrap();
    let facade_key = NodeKey::generate();
    let depot = depot_node(dir.path(), &facade_key, NodeKey::generate(), loopback()).await;
    let front = front(facade_key, Some(&depot)).await;
    let size = 8u64 << 20;
    let args = PutArgs {
        digest: Digest::sha256(&vec![0; size as usize]),
        size,
    };
    let mut io = front
        .client
        .open(methods::PUT, Value::serialized(&args).unwrap())
        .await
        .unwrap();
    io.send.write_all(&[0; 1 << 20]).await.unwrap();
    let tmp = dir.path().join("tmp");
    for _ in 0..200 {
        if std::fs::read_dir(&tmp).unwrap().next().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let Front {
        client,
        _client_node,
        ..
    } = front;
    drop(io);
    drop(client);
    _client_node.shutdown().await;
    for _ in 0..400 {
        if std::fs::read_dir(&tmp).unwrap().next().is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the depot still holds a temporary file");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_cut_off_at_the_depot_ends_early_and_resumes_from_there() {
    let dir = tempfile::tempdir().unwrap();
    // Well over what the streams and the facade's buffer hold in flight.
    let blob: Vec<u8> = (0..16u32 << 20).map(|i| (i % 251) as u8).collect();
    let digest = Digest::sha256(&blob);
    {
        let depot = Arc::new(Depot::open(dir.path(), Settings::default()).unwrap());
        let local = Client::in_process(DepotService(depot));
        let args = PutArgs {
            digest: digest.clone(),
            size: blob.len() as u64,
        };
        let mut io = local
            .open(methods::PUT, Value::serialized(&args).unwrap())
            .await
            .unwrap();
        io.send.write_all(&blob).await.unwrap();
        io.send.shutdown().await.unwrap();
        let mut answer = Vec::new();
        io.recv.read_to_end(&mut answer).await.unwrap();
        let result: PutResult = ciborium::from_reader(answer.as_slice()).unwrap();
        assert!(result.into_result().unwrap());
    }
    let facade_key = NodeKey::generate();
    let depot_key = NodeKey::generate();
    let depot = depot_node(dir.path(), &facade_key, depot_key.clone(), loopback()).await;
    let at = bound(&depot);
    let front = front(facade_key.clone(), Some(&depot)).await;
    let get = |offset: u64| {
        Value::serialized(&GetArgs {
            digest: digest.clone(),
            offset: Some(offset),
        })
        .unwrap()
    };

    let mut io = front.client.open(methods::GET, get(0)).await.unwrap();
    io.send.shutdown().await.unwrap();
    let mut got = vec![0; 1 << 20];
    io.recv.read_exact(&mut got).await.unwrap();
    depot.shutdown().await;
    let read = tokio::time::timeout(PATIENCE, io.recv.read_to_end(&mut got))
        .await
        .expect("the stream ends");
    // The end is early, not a failure: only the count of bytes, against the
    // file's size, shows it.
    read.expect("an early end, read as an end");
    assert!(got.len() < blob.len(), "all {} bytes came", got.len());

    let _depot = depot_node(dir.path(), &facade_key, depot_key, at).await;
    let offset = got.len() as u64;
    let mut io = tokio::time::timeout(PATIENCE, front.client.open(methods::GET, get(offset)))
        .await
        .expect("an answer in time")
        .expect("the depot is back");
    io.send.shutdown().await.unwrap();
    io.recv.read_to_end(&mut got).await.unwrap();
    assert_eq!(Digest::sha256(&got), digest, "the file assembled is whole");
}
