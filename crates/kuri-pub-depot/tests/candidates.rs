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
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::{
    self, DeliverArgs, GetArgs, HasArgs, KindCount, ListArgs, ListPage, ManifestArgs,
    ManifestReply, OfferArgs, OnBehalf, PublishArgs, PublishReply, PutArgs, SetChannelArgs,
    SetChannelReply, VersionsArgs, VersionsPage,
};
use kuri_pub::tinker::MAX_TEXT;
use kuri_pub::told::{OfVersion, TOLD, Told, ToldReply};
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
    device(name, "app", owner)
}

fn device(name: &str, role: &str, owner: bool) -> Value {
    claims(&[
        ("person", Value::Text(name.into())),
        ("role", Value::Text(role.into())),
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
    /// Her browser, on the page that a change changes.
    anas_page: Who,
    /// Asked for the change.
    bo: Who,
    /// Lives there too.
    cy: Who,
    builder: Who,
    tools: Who,
    follower: Who,
    setup: Who,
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
        device("ana", "page", true),
        person("bo", false),
        person("cy", false),
        service("builder"),
        service("tools"),
        service("follower"),
        service("setup"),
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
        anas_page: next(),
        bo: next(),
        cy: next(),
        builder: next(),
        tools: next(),
        follower: next(),
        setup: next(),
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
        self.offer_told(m, person, None).await
    }

    async fn offer_told(
        &self,
        m: &Manifest,
        person: &str,
        told: Option<Told>,
    ) -> Result<PublishReply, Fault> {
        let args = OfferArgs {
            manifest: m.value().clone(),
            person: person.into(),
            told,
        };
        self.call(methods::OFFER, args).await
    }

    /// What was told for `version`.
    async fn told(&self, version: &str) -> Result<Option<Told>, Fault> {
        let args = OfVersion {
            kind: kind(),
            name: name(),
            version: Version::new(version).unwrap(),
        };
        let reply = self.call::<ToldReply>(TOLD, args).await;
        reply.map(|reply| reply.told)
    }

    async fn forget(&self, person: &str, number: u64) -> Result<(), Fault> {
        let person = person.into();
        self.call(FORGET, &ForgetArgs { person, number }).await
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
        for who in [&home.ana, &home.anas_page, &home.bo, &home.builder] {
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

        // The person it was made for does not keep it, nor does the builder,
        // nor the page an owner has open: a change may have written that.
        for who in [&home.bo, &home.builder, &home.anas_page] {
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
async fn a_candidate_never_brings_a_name() {
    let home = home(true).await;
    let one = base(&home).await;
    // A change to the reader that calls itself the writer.
    let (m, _) = candidate(&home, one.digest(), "1+p1").await;
    let writer = Name::new("writer").unwrap();
    let writers = ManifestBuilder::new(&kind(), &writer, &Version::new("1").unwrap())
        .origin(m.origin().unwrap())
        .file("page.js", &Digest::sha256(b"page of 1+p1"), 12)
        .build()
        .unwrap();
    let e = home.builder.offer(&writers, "bo").await.unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    for who in [&home.ana, &home.bo, &home.cy] {
        let kinds: Vec<KindCount> = who.call(methods::KINDS, methods::Empty {}).await.unwrap();
        assert_eq!((kinds.len(), kinds[0].names), (1, 1));
        let list = ListArgs {
            kind: kind(),
            after: None,
            limit: None,
        };
        let page: ListPage = who.call(methods::LIST, list).await.unwrap();
        assert_eq!(page.items.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_versions_passes_over_a_candidate_and_none_starts_after_it() {
    let home = home(true).await;
    let one = base(&home).await;
    let (m, _) = candidate(&home, one.digest(), "1+p1").await;
    home.builder.offer(&m, "bo").await.unwrap();
    let page: &[u8] = b"page of 1+p1";
    assert!(!home.cy.has(&Digest::sha256(page)).await);
    let two = manifest("2", &[("page.js", page)], &Origin::Upload);
    home.tools.publish(&two).await.unwrap();
    // It leads to the candidate's page too, which is everyone's from then on.
    assert!(home.cy.has(&Digest::sha256(page)).await);

    let everyones = [("1".to_owned(), None), ("2".to_owned(), None)];
    assert_eq!(home.cy.versions().await, everyones);
    let after = || VersionsArgs {
        kind: kind(),
        name: name(),
        after: Some("1+p1".into()),
        limit: None,
    };
    let next: VersionsPage = home.bo.call(methods::VERSIONS, after()).await.unwrap();
    assert_eq!(next.items.len(), 1);
    let e = home
        .cy
        .call::<VersionsPage>(methods::VERSIONS, after())
        .await;
    assert_eq!(e.unwrap_err().code, Code::NotFound);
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
    let (everyones, _) = candidate(&home, one.digest(), "1+p0").await;
    home.tools.publish(&everyones).await.unwrap();
    let refused = [
        home.builder.offer(&m, "cy").await,
        home.tools.publish(&m).await,
        home.builder.offer(&everyones, "bo").await,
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

/// What was made at home says so, whatever the builder makes of it: kept, it
/// must not pass for a version from upstream.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_says_that_it_is_a_change() {
    let home = home(true).await;
    let one = base(&home).await;
    let source = home.builder.put(b"a source").await;
    for origin in [Origin::Upload, Origin::Build { source }] {
        let m = manifest("9", &[("page.js", b"page")], &origin);
        let e = home.builder.offer(&m, "bo").await.unwrap_err();
        assert_eq!(e.code, Code::BadManifest, "{e}");
        assert!(e.detail.contains("a candidate is a patch"), "{e}");
    }
    let e = home.builder.offer(&one, "bo").await.unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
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
    // Nor is more said for whom it is, or how, than a depot reads.
    let mut more = asked.clone();
    more.as_map_mut()
        .unwrap()
        .push(("read_only".into(), true.into()));
    let refused = home.tools.0.call(methods::ON_BEHALF, more).await;
    match refused.unwrap_err() {
        CallError::Fault(f) => {
            assert_eq!(f.code, FaultCode::BadRequest);
            assert!(f.message.contains("read_only"), "{}", f.message);
        }
        other => panic!("{other}"),
    }
    // And a facade passes on no request that says so itself.
    let home = self::home(true).await;
    match home.cy.0.call(methods::ON_BEHALF, asked).await.unwrap_err() {
        CallError::Fault(f) => assert_eq!(f.code, FaultCode::NoSuchMethod),
        other => panic!("{other}"),
    }
}

/// They said it to their assistant, and to no one else.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_person_told_their_assistant_is_for_who_decides_until_they_have() {
    for through_facade in [true, false] {
        let home = home(through_facade).await;
        let one = base(&home).await;
        let (m, _) = candidate(&home, one.digest(), "1+p1").await;
        let told = |bytes: usize| Told {
            text: "x".repeat(bytes),
            at: 7,
            cut: true,
        };
        let e = home.builder.offer_told(&m, "bo", Some(told(MAX_TEXT + 1)));
        assert_eq!(e.await.unwrap_err().code, Code::TooLarge);
        let said = told(MAX_TEXT);
        let offered = home.builder.offer_told(&m, "bo", Some(said.clone()));
        assert!(offered.await.unwrap().created);

        assert_eq!(home.ana.told("1+p1").await, Ok(Some(said)));
        assert_eq!(home.ana.told("1").await, Ok(None));
        let e = home.ana.told("1+p9").await.unwrap_err();
        assert_eq!(e.code, Code::NotFound);
        // Not from the page a change may have written, not to the one who
        // said it, and to the rest in the same words, there or not.
        for who in [
            &home.anas_page,
            &home.bo,
            &home.cy,
            &home.builder,
            &home.tools,
            &home.follower,
        ] {
            let refused = who.told("1+p1").await.unwrap_err();
            assert_eq!(refused.code, Code::ReadOnly);
            assert_eq!(refused, who.told("1+p9").await.unwrap_err());
        }

        home.ana.point("1+p1").await.unwrap();
        assert_eq!(home.ana.told("1+p1").await, Ok(None));
        home.ana.point("1").await.unwrap();
        assert_eq!(home.ana.told("1+p1").await, Ok(None));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_held_for_a_person_goes_when_setup_says_they_have_no_pub() {
    for through_facade in [true, false] {
        let home = home(through_facade).await;
        let one = base(&home).await;
        let (bos, own) = candidate(&home, one.digest(), "1+p1").await;
        let (cys, cys_own) = candidate(&home, one.digest(), "1+p2").await;
        let said = Told {
            text: "larger, please".into(),
            at: 7,
            cut: false,
        };
        let offered = home.builder.offer_told(&bos, "bo", Some(said));
        assert!(offered.await.unwrap().created);
        home.builder.offer(&cys, "cy").await.unwrap();

        // Nobody else's to say, and refused in the same words whoever is
        // named.
        for who in [
            &home.ana,
            &home.anas_page,
            &home.bo,
            &home.builder,
            &home.tools,
            &home.follower,
        ] {
            let refused = who.forget("bo", 5).await.unwrap_err();
            assert_eq!(refused.code, Code::ReadOnly);
            assert_eq!(refused, who.forget("no-one", 5).await.unwrap_err());
        }
        let e = home.setup.forget("Bo!", 5).await.unwrap_err();
        assert_eq!(e.code, Code::BadName);
        assert_eq!(home.ana.versions().await.len(), 3);

        home.setup.forget("bo", 5).await.unwrap();
        let left = [
            ("1".to_owned(), None),
            ("1+p2".to_owned(), Some("cy".to_owned())),
        ];
        assert_eq!(home.ana.versions().await, left);
        for who in [&home.ana, &home.bo, &home.builder] {
            assert_eq!(who.manifest("1+p1").await.unwrap_err().code, Code::NotFound);
            for blob in &own {
                assert!(!who.has(blob).await);
                assert_eq!(who.get(blob).await.unwrap_err().code, Code::NotFound);
            }
        }
        for gone in [
            home.ana.told("1+p1").await.unwrap_err(),
            home.ana.point("1+p1").await.unwrap_err(),
        ] {
            assert_eq!(gone.code, Code::NotFound);
        }
        for blob in &cys_own {
            assert!(home.cy.get(blob).await.is_ok());
        }
        assert_eq!(
            home.bo.get(&Digest::sha256(b"engine")).await.unwrap(),
            b"engine"
        );
    }
}

/// As every method refuses it (depot.rs): these two are the builder's alone
/// and an owner's, so what anyone else says with them is not read.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_and_a_question_with_a_field_nobody_knows_are_refused() {
    let home = home(true).await;
    let more = Value::Map(vec![("also_for".into(), "cy".into())]);
    for (who, method, code) in [
        (&home.builder, methods::OFFER, Code::BadManifest),
        (&home.ana, TOLD, Code::BadName),
    ] {
        let refused = who.0.call(method, more.clone()).await;
        let f = fault(refused.unwrap_err());
        assert_eq!(f.code, code, "{f}");
        assert!(f.detail.contains("also_for"), "{f}");
    }
}
