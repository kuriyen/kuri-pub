//! Candidates, as the people of a home see them: through a facade that says
//! who asks, as a depot elsewhere is reached, and straight at the depot, as
//! one behind the home's gateway is.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use kuri_link::{
    AuthRequest, Authorizer, BoxFuture, CallError, Caller, Client, Denied, FaultCode, Node,
    NodeKey, Origin as From, PeerId, Relays, Value,
};
use kuri_pub::methods::{
    self, DeliverArgs, GetArgs, HasArgs, KindCount, ListArgs, ListPage, ManifestArgs,
    ManifestReply, OfferArgs, OnBehalf, PublishArgs, PublishReply, PutArgs, SetChannelArgs,
    SetChannelReply, VersionsArgs, VersionsPage,
};
use kuri_pub::{
    Channel, Code, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, PatchRecord,
    Version,
};
use kuri_pub_depot::{Depot, DepotService, Settings};
use kuri_pub_facade::Facade;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Admits the keys it knows, each with its claims, as a gateway does.
struct Household(HashMap<PeerId, Value>);

impl Authorizer for Household {
    fn authorize<'a>(&'a self, req: AuthRequest<'a>) -> BoxFuture<'a, Result<Caller, Denied>> {
        let claims = self.0.get(&req.peer).cloned();
        Box::pin(async move {
            Ok(Caller {
                origin: From::Peer(req.peer),
                claims: claims.ok_or_else(|| Denied("a stranger".into()))?,
            })
        })
    }
}

fn claims(entries: &[(&str, Value)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
            .collect(),
    )
}

fn person(name: &str, owner: bool) -> Value {
    claims(&[
        ("person", Value::Text(name.into())),
        ("role", Value::Text("app".into())),
        ("household", Value::Bool(true)),
        ("owner", Value::Bool(owner)),
    ])
}

fn service(name: &str) -> Value {
    claims(&[
        ("service", Value::Text(name.into())),
        ("role", Value::Text("service".into())),
    ])
}

async fn node(key: NodeKey) -> Node {
    Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .bind()
        .await
        .unwrap()
}

/// Everyone who asks in these tests, each through a node of their own.
struct Home {
    /// Owns the home.
    ana: Who,
    /// Asked for the change.
    bo: Who,
    /// Lives there too.
    cy: Who,
    builder: Who,
    tools: Who,
    follower: Who,
    store: tempfile::TempDir,
    share: tempfile::TempDir,
    nodes: Vec<Node>,
}

struct Who(Client);

/// A home whose people reach the depot through a facade, or straight.
async fn home(through_facade: bool) -> Home {
    let (store, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    serve(through_facade, store, share).await
}

async fn serve(through_facade: bool, store: tempfile::TempDir, share: tempfile::TempDir) -> Home {
    let settings = Settings {
        share: Some(share.path().to_owned()),
        ..Settings::default()
    };
    let depot = Arc::new(Depot::open(store.path(), settings).unwrap());
    let everyone = [
        person("ana", true),
        person("bo", false),
        person("cy", false),
        service("builder"),
        service("tools"),
        service("follower"),
    ];
    let keys: Vec<NodeKey> = everyone.iter().map(|_| NodeKey::generate()).collect();
    let household = Household(
        keys.iter()
            .map(NodeKey::public)
            .zip(everyone.iter().cloned())
            .collect(),
    );
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let mut nodes = Vec::new();
    let front = if through_facade {
        let key = NodeKey::generate();
        let known = Household([(key.public(), service(methods::FACADE))].into());
        let depot_node = Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback)
            .authorizer(known)
            .serve(kuri_pub::APP, DepotService(depot))
            .bind()
            .await
            .unwrap();
        let facade = Facade::new();
        let facade_node = Node::builder()
            .secret_key(key)
            .relays(Relays::None)
            .bind_addr(loopback)
            .authorizer(household)
            .serve(kuri_pub::APP, facade.clone())
            .bind()
            .await
            .unwrap();
        facade.reach(
            facade_node
                .connect(depot_node.bound_addr(), kuri_pub::APP)
                .await
                .unwrap(),
        );
        nodes.push(depot_node);
        facade_node
    } else {
        Node::builder()
            .relays(Relays::None)
            .bind_addr(loopback)
            .authorizer(household)
            .serve(kuri_pub::APP, DepotService(depot))
            .bind()
            .await
            .unwrap()
    };
    let mut clients = Vec::new();
    for key in keys {
        let own = node(key).await;
        clients.push(Who(own
            .connect(front.bound_addr(), kuri_pub::APP)
            .await
            .unwrap()));
        nodes.push(own);
    }
    nodes.push(front);
    let mut clients = clients.into_iter();
    let mut next = || clients.next().unwrap();
    Home {
        ana: next(),
        bo: next(),
        cy: next(),
        builder: next(),
        tools: next(),
        follower: next(),
        store,
        share,
        nodes,
    }
}

fn fault(e: CallError) -> Fault {
    match e {
        CallError::Fault(f) if f.code == FaultCode::App => Fault::parse(&f.message),
        other => panic!("expected a depot's fault, got {other}"),
    }
}

impl Who {
    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        args: impl Serialize,
    ) -> Result<T, Fault> {
        let args = Value::serialized(&args).unwrap();
        let reply = self.0.call(method, args).await.map_err(fault)?;
        Ok(reply.deserialized().unwrap())
    }

    async fn put(&self, bytes: &[u8]) -> Digest {
        let digest = Digest::sha256(bytes);
        let args = PutArgs {
            digest: digest.clone(),
            size: bytes.len() as u64,
        };
        let args = Value::serialized(&args).unwrap();
        let mut io = self.0.open(methods::PUT, args).await.unwrap();
        // One that is stored already is answered before it is read.
        let _ = io.send.write_all(bytes).await;
        let _ = io.send.shutdown().await;
        io.recv.read_to_end(&mut Vec::new()).await.unwrap();
        digest
    }

    async fn get(&self, digest: &Digest) -> Result<Vec<u8>, Fault> {
        let args = GetArgs {
            digest: digest.clone(),
            offset: None,
        };
        let args = Value::serialized(&args).unwrap();
        let mut io = self.0.open(methods::GET, args).await.map_err(fault)?;
        let mut bytes = Vec::new();
        io.recv.read_to_end(&mut bytes).await.unwrap();
        Ok(bytes)
    }

    async fn has(&self, digest: &Digest) -> bool {
        let args = HasArgs {
            digests: vec![digest.clone()],
        };
        self.call::<Vec<bool>>(methods::HAS, args).await.unwrap()[0]
    }

    async fn publish(&self, m: &Manifest) -> Result<PublishReply, Fault> {
        let manifest = m.value().clone();
        self.call(methods::PUBLISH, PublishArgs { manifest }).await
    }

    async fn offer(&self, m: &Manifest, person: &str) -> Result<PublishReply, Fault> {
        let args = OfferArgs {
            manifest: m.value().clone(),
            person: person.into(),
        };
        self.call(methods::OFFER, args).await
    }

    async fn manifest(&self, version: &str) -> Result<ManifestReply, Fault> {
        let args = ManifestArgs {
            kind: kind(),
            name: name(),
            version: Some(Version::new(version).unwrap()),
            channel: None,
        };
        self.call(methods::MANIFEST, args).await
    }

    /// Each version they are shown, and whom it is held for.
    async fn versions(&self) -> Vec<(String, Option<String>)> {
        let args = VersionsArgs {
            kind: kind(),
            name: name(),
            after: None,
            limit: None,
        };
        let page: VersionsPage = self.call(methods::VERSIONS, args).await.unwrap();
        let items = page.items.into_iter();
        items.map(|v| (v.version, v.held_for)).collect()
    }

    async fn point(&self, version: &str) -> Result<SetChannelReply, Fault> {
        let args = SetChannelArgs {
            kind: kind(),
            name: name(),
            channel: Channel::new("stable").unwrap(),
            version: Version::new(version).unwrap(),
            expect: None,
        };
        self.call(methods::SET_CHANNEL, args).await
    }
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name() -> Name {
    Name::new("reader").unwrap()
}

fn manifest(version: &str, files: &[(&str, &[u8])], origin: &Origin) -> Manifest {
    let mut m =
        ManifestBuilder::new(&kind(), &name(), &Version::new(version).unwrap()).origin(origin);
    for (path, bytes) in files {
        m = m.file(path, &Digest::sha256(bytes), bytes.len() as u64);
    }
    m.build().unwrap()
}

/// Version `1`, everyone's: a file `engine` it shares with its candidates.
async fn base(home: &Home) -> Manifest {
    let source = home.tools.put(b"source of 1").await;
    home.tools.put(b"engine").await;
    home.tools.put(b"page of 1").await;
    let files: &[(&str, &[u8])] = &[("engine.wasm", b"engine"), ("page.js", b"page of 1")];
    let m = manifest("1", files, &Origin::Build { source });
    home.tools.publish(&m).await.unwrap();
    home.tools.point("1").await.unwrap();
    m
}

/// A candidate on `base`, whose own blobs all say `version`, and those
/// blobs, its manifest among them.
async fn candidate(home: &Home, base: &Digest, version: &str) -> (Manifest, Vec<Digest>) {
    let put = async |what: &str| {
        home.builder
            .put(format!("{what} {version}").as_bytes())
            .await
    };
    let (source, diff, log) = (
        put("source of").await,
        put("diff of").await,
        put("log of").await,
    );
    let page = format!("page of {version}");
    let page_digest = put("page of").await;
    let record = PatchRecord {
        intent: vec!["larger letters".into()],
        base: base.clone(),
        diff: diff.clone(),
        passed: true,
        log: Some(log.clone()),
        agent: None,
        created: None,
    };
    let patch = home.builder.put(&record.encode().unwrap()).await;
    let m = manifest(
        version,
        &[("engine.wasm", b"engine"), ("page.js", page.as_bytes())],
        &Origin::Patch {
            base: base.clone(),
            patch: patch.clone(),
            source: source.clone(),
        },
    );
    let own = vec![source, diff, log, page_digest, patch, m.digest().clone()];
    (m, own)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_is_its_persons_and_the_owners_until_it_is_kept() {
    for through_facade in [true, false] {
        let home = home(through_facade).await;
        let one = base(&home).await;
        let (m, own) = candidate(&home, one.digest(), "1+p1").await;
        assert!(home.builder.offer(&m, "bo").await.unwrap().created);

        let kept = ("1".to_owned(), None);
        let held = ("1+p1".to_owned(), Some("bo".to_owned()));
        for who in [&home.ana, &home.bo, &home.builder] {
            assert_eq!(who.versions().await, [kept.clone(), held.clone()]);
            assert_eq!(who.manifest("1+p1").await.unwrap().version, "1+p1");
            for blob in &own {
                assert!(who.has(blob).await);
                assert_eq!(Digest::sha256(&who.get(blob).await.unwrap()), *blob);
            }
        }
        for who in [&home.cy, &home.tools, &home.follower] {
            assert_eq!(who.versions().await, std::slice::from_ref(&kept));
            // Refused in the very words that refuse what does not exist.
            let e = who.manifest("1+p1").await.unwrap_err();
            let absent = who.manifest("1+p9").await.unwrap_err();
            assert_eq!(
                e.to_string().replace("1+p1", "?"),
                absent.to_string().replace("1+p9", "?")
            );
            for blob in &own {
                assert!(!who.has(blob).await);
                assert_eq!(who.get(blob).await.unwrap_err().code, Code::NotFound);
            }
            // What it shares with the version everyone uses stays theirs.
            let engine = Digest::sha256(b"engine");
            assert!(who.has(&engine).await);
            assert_eq!(who.get(&engine).await.unwrap(), b"engine");
        }

        // The person it was made for does not keep it, nor does the builder.
        for who in [&home.bo, &home.builder] {
            assert_eq!(who.point("1+p1").await.unwrap_err().code, Code::ReadOnly);
        }
        for who in [&home.cy, &home.tools] {
            assert_eq!(who.point("1+p1").await.unwrap_err().code, Code::NotFound);
        }
        // An owner does, and then it is everyone's, for good.
        home.ana.point("1+p1").await.unwrap();
        home.ana.point("1").await.unwrap();
        for who in [&home.cy, &home.bo, &home.follower] {
            assert_eq!(
                who.versions().await,
                [kept.clone(), ("1+p1".to_owned(), None)]
            );
            for blob in &own {
                assert!(who.has(blob).await && who.get(blob).await.is_ok());
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_held_is_held_after_a_restart() {
    let home = home(false).await;
    let one = base(&home).await;
    let (first, first_own) = candidate(&home, one.digest(), "1+p1").await;
    let (second, second_own) = candidate(&home, one.digest(), "1+p2").await;
    home.builder.offer(&first, "bo").await.unwrap();
    home.builder.offer(&second, "cy").await.unwrap();
    home.ana.point("1+p1").await.unwrap();

    let Home {
        store,
        share,
        nodes,
        ..
    } = home;
    for node in nodes {
        node.shutdown().await;
    }
    let home = loop {
        // The store is free once the last task that held it has gone.
        match Depot::open(store.path(), Settings::default()) {
            Ok(depot) => {
                drop(depot);
                break serve(false, store, share).await;
            }
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ResourceBusy, "{e}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    };
    for blob in &first_own {
        assert!(home.bo.has(blob).await && home.cy.has(blob).await);
    }
    for blob in &second_own {
        assert!(!home.bo.has(blob).await && home.cy.has(blob).await);
    }
    assert!(home.bo.has(&Digest::sha256(b"engine")).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_with_nothing_but_candidates_is_not_there_for_others() {
    let home = home(true).await;
    home.builder.put(b"page").await;
    let m = manifest("1", &[("page.js", b"page")], &Origin::Upload);
    home.builder.offer(&m, "bo").await.unwrap();
    let list = || ListArgs {
        kind: kind(),
        after: None,
        limit: None,
    };
    for (who, names) in [(&home.bo, 1), (&home.ana, 1), (&home.cy, 0)] {
        let kinds: Vec<KindCount> = who.call(methods::KINDS, methods::Empty {}).await.unwrap();
        assert_eq!(kinds.len(), names);
        let page: ListPage = who.call(methods::LIST, list()).await.unwrap();
        assert_eq!(page.items.len(), names);
    }
    let e = home.cy.manifest("1").await.unwrap_err();
    assert_eq!(e.to_string(), "not_found: app reader");
    // A page of versions passes over a candidate, and none starts after it.
    base_after(&home).await;
    assert_eq!(home.cy.versions().await, [("2".to_owned(), None)]);
    let after = VersionsArgs {
        kind: kind(),
        name: name(),
        after: Some("1".into()),
        limit: None,
    };
    let e = home.cy.call::<VersionsPage>(methods::VERSIONS, after).await;
    assert_eq!(e.unwrap_err().code, Code::NotFound);
}

async fn base_after(home: &Home) {
    let m = manifest("2", &[("page.js", b"page")], &Origin::Upload);
    home.tools.publish(&m).await.unwrap();
    // It leads to the candidate's page too, which is everyone's from then on.
    assert!(home.cy.has(&Digest::sha256(b"page")).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn offers_are_the_builders_and_keep_to_one_person() {
    let home = home(true).await;
    let one = base(&home).await;
    let (m, _) = candidate(&home, one.digest(), "1+p1").await;
    for who in [&home.ana, &home.bo, &home.tools] {
        assert_eq!(who.offer(&m, "bo").await.unwrap_err().code, Code::ReadOnly);
    }
    let e = home.builder.offer(&m, "Bo Li").await.unwrap_err();
    assert_eq!(e.code, Code::BadName);
    assert!(home.builder.offer(&m, "bo").await.unwrap().created);
    // Offered again it is the same one; for another person it is refused,
    // and so is a version of that name for everyone.
    assert!(!home.builder.offer(&m, "bo").await.unwrap().created);
    let refused = [
        home.builder.offer(&m, "cy").await,
        home.tools.publish(&m).await,
        home.builder.offer(&one, "bo").await,
    ];
    for refused in refused {
        assert_eq!(refused.unwrap_err().code, Code::Conflict);
    }

    // A change to bo's candidate is bo's alone: it carries bo's source.
    let (next, _) = candidate(&home, m.digest(), "1+p2").await;
    let e = home.builder.offer(&next, "cy").await.unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    let e = home.tools.publish(&next).await.unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    home.builder.offer(&next, "bo").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_is_not_delivered() {
    let home = home(true).await;
    let one = base(&home).await;
    let (m, _) = candidate(&home, one.digest(), "1+p1").await;
    home.builder.offer(&m, "bo").await.unwrap();
    let args = DeliverArgs {
        manifests: vec![m.digest().clone()],
        layout: None,
    };
    let e = home.ana.call::<Value>(methods::DELIVER, args).await;
    assert_eq!(e.unwrap_err().code, Code::NotFound);
    assert!(!home.share.path().join("app").exists());
}

/// Only the facade's word is taken for who asks. Anyone else who says they
/// ask for an owner is answered as someone unknown.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_is_not_the_facade_speaks_for_no_one() {
    let home = home(false).await;
    let one = base(&home).await;
    let (m, own) = candidate(&home, one.digest(), "1+p1").await;
    home.builder.offer(&m, "bo").await.unwrap();
    let says = |method: &str, args: Value| {
        Value::serialized(&OnBehalf {
            claims: person("ana", true),
            method: method.into(),
            args,
        })
        .unwrap()
    };
    let args = VersionsArgs {
        kind: kind(),
        name: name(),
        after: None,
        limit: None,
    };
    let asked = says(methods::VERSIONS, Value::serialized(&args).unwrap());
    let get = GetArgs {
        digest: own[0].clone(),
        offset: None,
    };
    let get = says(methods::GET, Value::serialized(&get).unwrap());
    for who in [&home.cy, &home.bo, &home.tools] {
        let page: VersionsPage = who
            .call(methods::ON_BEHALF, asked.clone())
            .await
            .expect("answered");
        assert_eq!(page.items.len(), 1);
        let refused = who.0.open(methods::ON_BEHALF, get.clone()).await;
        assert_eq!(fault(refused.unwrap_err()).code, Code::NotFound);
    }
    // And a facade passes on no request that says so itself.
    let home = self::home(true).await;
    match home.cy.0.call(methods::ON_BEHALF, asked).await.unwrap_err() {
        CallError::Fault(f) => assert_eq!(f.code, FaultCode::NoSuchMethod),
        other => panic!("{other}"),
    }
}
