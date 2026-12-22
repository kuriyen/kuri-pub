//! The previewer between a real depot and a browser that is a socket: who
//! gets a link, what it opens, and what every answer says.

use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use kuri_link::{
    AuthRequest, Authorizer, BoxFuture, CallError, Caller, Client, Denied, FaultCode, Node,
    NodeKey, Origin as From, PeerId, Relays, Value,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::preview::{self, Look, LookArgs};
use kuri_pub::{
    Channel, Code, Digest, Fault, Kind, Manifest, ManifestBuilder, Name, Origin, PatchRecord,
    Version,
};
use kuri_pub_client::Pub;
use kuri_pub_depot::{Depot, DepotService, Settings as DepotSettings};
use kuri_pub_preview::files::Files;
use kuri_pub_preview::service::{Previewer, Settings};
use kuri_pub_preview::web;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const URL: &str = "https://preview.example";

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

/// The claims of a person's device; `ana` is the owner.
fn device(person: &str, role: &str) -> Value {
    let owner = Value::Bool(person == "ana");
    Value::Map(vec![
        (text("person"), text(person)),
        (text("role"), text(role)),
        (text("household"), Value::Bool(true)),
        (text("owner"), owner),
    ])
}

fn service(name: &str) -> Value {
    Value::Map(vec![
        (text("service"), text(name)),
        (text("role"), text("service")),
    ])
}

struct Known(HashMap<PeerId, Value>);

impl Authorizer for Known {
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

/// Serves `serve`'s app to clients with these claims, and connects each.
async fn serving<S: kuri_link::Service>(
    app: &str,
    serve: S,
    callers: &[Value],
) -> (Vec<Node>, Vec<Client>) {
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let keys: Vec<NodeKey> = callers.iter().map(|_| NodeKey::generate()).collect();
    let known = keys.iter().map(|k| k.public()).zip(callers.iter().cloned());
    let node = Node::builder()
        .relays(Relays::None)
        .bind_addr(loopback)
        .authorizer(Known(known.collect()))
        .serve(app, serve)
        .bind()
        .await
        .unwrap();
    let (mut nodes, mut clients) = (Vec::new(), Vec::new());
    for key in keys {
        let own = Node::builder()
            .secret_key(key)
            .relays(Relays::None)
            .bind_addr(loopback)
            .bind()
            .await
            .unwrap();
        clients.push(own.connect(node.bound_addr(), app).await.unwrap());
        nodes.push(own);
    }
    nodes.push(node);
    (nodes, clients)
}

struct Home {
    _dir: tempfile::TempDir,
    _nodes: Vec<Node>,
    files: std::path::PathBuf,
    previewer: Previewer,
    tools: Pub,
    owner: Pub,
    /// The previewer, as each of these reaches it.
    ana: Client,
    bo: Client,
    cy: Client,
    follower: Client,
    setup: Client,
    web: SocketAddr,
}

fn kind() -> Kind {
    Kind::new("app").unwrap()
}

fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

fn v(s: &str) -> Version {
    Version::new(s).unwrap()
}

async fn put(depot: &Pub, bytes: &[u8]) -> Digest {
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), bytes).unwrap();
    let digest = Digest::sha256(bytes);
    depot.put(&digest, file.path()).await.unwrap();
    digest
}

/// The builder's part: a candidate of page `on` for `person` with `files`.
async fn offer(
    builder: &Pub,
    base: &Manifest,
    version: &str,
    person: &str,
    files: &[(&str, &[u8])],
) {
    let source = put(builder, format!("source of {version}").as_bytes()).await;
    let diff = put(builder, b"a diff").await;
    let record = PatchRecord {
        intent: vec!["larger letters".into()],
        base: base.digest().clone(),
        diff,
        passed: true,
        log: None,
        agent: None,
        created: None,
    };
    let patch = put(builder, &record.encode().unwrap()).await;
    let mut m =
        ManifestBuilder::new(base.kind(), base.name(), &v(version)).origin(&Origin::Patch {
            base: base.digest().clone(),
            patch,
            source,
        });
    for (path, bytes) in files {
        m = m.file(path, &put(builder, bytes).await, bytes.len() as u64);
    }
    builder.offer(&m.build().unwrap(), person).await.unwrap();
}

async fn home() -> Home {
    home_at(Some(URL)).await
}

/// A home whose previewer is at `url`; at its own loopback address for none.
async fn home_at(url: Option<&str>) -> Home {
    let dir = tempfile::tempdir().unwrap();
    let depot = Depot::open(&dir.path().join("depot"), DepotSettings::default()).unwrap();
    let callers = [
        service("previewer"),
        service("builder"),
        service("tools"),
        device("ana", "app"),
    ];
    let depot = DepotService(Arc::new(depot));
    let (mut nodes, clients) = serving(kuri_pub::APP, depot, &callers).await;
    let mut clients = clients.into_iter().map(Pub);
    let mut next = || clients.next().unwrap();
    let (reads, builder, tools, owner) = (next(), next(), next(), next());

    for page in ["page", "other"] {
        let source = put(&tools, b"source").await;
        let index = put(&tools, b"in use").await;
        let base = ManifestBuilder::new(&kind(), &name(page), &v("1.0"))
            .file("index.html", &index, 6)
            .origin(&Origin::Build { source })
            .build()
            .unwrap();
        tools.publish(&base).await.unwrap();
        let bos: &[(&str, &[u8])] = &[
            ("index.html", b"bo's page"),
            ("js/main app.js", b"bo()"),
            (".kuri/app.json", b"a candidate's own"),
        ];
        offer(&builder, &base, "1.0+p1", "bo", bos).await;
        offer(&builder, &base, "1.0+p2", "cy", &[("index.html", b"cy's")]).await;
        offer(&builder, &base, "1.0+p3", "bo", &[("a.txt", b"no page")]).await;
        let harm: &[(&str, &[u8])] = &[
            ("index.html", include_bytes!("browser/index.html")),
            ("tries.js", include_bytes!("browser/tries.js")),
            ("own.json", b"{\"mine\": \"read\"}"),
        ];
        offer(&builder, &base, "1.0+p4", "bo", harm).await;
    }

    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("left"), "by an earlier run").unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let web = listener.local_addr().unwrap();
    let settings = Settings {
        listen: web,
        url: url.map_or_else(|| format!("http://{web}"), str::to_owned),
        relay: "https://relay.example".into(),
        apps: vec![(kind(), name("page"))],
    };
    let previewer = Previewer::new(settings, Files::new(&files).unwrap());
    let callers = [
        device("ana", "setup"),
        device("bo", "page"),
        device("cy", "app"),
        service("follower"),
        service("setup"),
    ];
    let (more, clients) = serving(preview::APP, previewer.clone(), &callers).await;
    nodes.extend(more);
    let [ana, bo, cy, follower, setup] = clients.try_into().ok().unwrap();
    let out = look(&bo, "page", "1.0+p1").await.unwrap_err();
    assert_eq!(out.code, Code::Storage, "no depot yet");
    previewer.reach(reads);

    tokio::spawn(web::serve(previewer.clone(), listener));
    Home {
        _dir: dir,
        _nodes: nodes,
        files,
        previewer,
        tools,
        owner,
        ana,
        bo,
        cy,
        follower,
        setup,
        web,
    }
}

async fn look(client: &Client, page: &str, version: &str) -> Result<Look, Fault> {
    let args = LookArgs {
        kind: kind(),
        name: name(page),
        version: v(version),
    };
    look_with(client, Value::serialized(&args).unwrap()).await
}

async fn look_with(client: &Client, args: Value) -> Result<Look, Fault> {
    match client.call(preview::LOOK, args).await {
        Ok(reply) => Ok(reply.deserialized().unwrap()),
        Err(CallError::Fault(f)) if f.code == FaultCode::App => Err(Fault::parse(&f.message)),
        Err(other) => panic!("{other}"),
    }
}

async fn forget(client: &Client, person: &str, number: u64) -> Result<(), Fault> {
    let person = person.into();
    let args = Value::serialized(&ForgetArgs { person, number }).unwrap();
    match client.call(FORGET, args).await {
        Ok(_) => Ok(()),
        Err(CallError::Fault(f)) if f.code == FaultCode::App => Err(Fault::parse(&f.message)),
        Err(other) => panic!("{other}"),
    }
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        let mut found = self.headers.iter().filter(|(k, _)| k == name);
        let (_, value) = found.next().unwrap_or_else(|| panic!("no {name}"));
        assert!(found.next().is_none(), "{name} twice");
        value
    }
}

impl Home {
    /// One request, as `METHOD PATH`, with these header lines and body.
    async fn raw(&self, line: &str, headers: &[&str], body: &str) -> Answer {
        let mut stream = TcpStream::connect(self.web).await.unwrap();
        let mut request = format!("{line} HTTP/1.1\r\nConnection: close\r\n");
        for header in headers {
            request += &format!("{header}\r\n");
        }
        request += &format!("Content-Length: {}\r\n\r\n{body}", body.len());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(answer[..end].to_vec()).unwrap();
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap();
        Answer {
            status: status.parse().unwrap(),
            headers: lines
                .map(|l| l.split_once(": ").unwrap())
                .map(|(k, v)| (k.to_lowercase(), v.to_owned()))
                .collect(),
            body: answer[end + 4..].to_vec(),
        }
    }

    async fn get(&self, path: &str, session: &str) -> Answer {
        let cookie = format!("Cookie: other=1; {session}");
        let headers = ["Host: preview.example", cookie.as_str()];
        self.raw(&format!("GET {path}"), &headers, "").await
    }

    async fn open(&self, link: &str) -> Answer {
        let headers = ["Host: preview.example", "Origin: https://preview.example"];
        self.raw("POST /.kuri/open", &headers, link).await
    }

    /// Looks as `client` and opens the link: the session's cookie.
    async fn session(&self, client: &Client, version: &str) -> String {
        let link = secret(&look(client, "page", version).await.unwrap());
        let opened = self.open(&link).await;
        assert_eq!(opened.status, 200);
        let cookie = opened.header("set-cookie");
        cookie.split(';').next().unwrap().to_owned()
    }
}

fn secret(look: &Look) -> String {
    let link = look.url.strip_prefix("https://preview.example/.kuri/open#");
    link.unwrap_or_else(|| panic!("{}", look.url)).to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_is_for_the_person_it_was_made_for_and_the_owners() {
    let h = home().await;
    assert_eq!(look(&h.bo, "page", "1.0+p1").await.unwrap().secs, 120);
    look(&h.ana, "page", "1.0+p1").await.unwrap();
    look(&h.cy, "page", "1.0+p2").await.unwrap();
    // Someone else's is refused as one that does not exist is.
    let not = async |client, page: &str, version: &str| {
        let fault = look(client, page, version).await.unwrap_err();
        assert_eq!(fault.code, Code::NotFound, "{page} {version}: {fault}");
        fault.detail.replace(version, "V")
    };
    let absent = not(&h.cy, "page", "9.9").await;
    assert_eq!(not(&h.cy, "page", "1.0+p1").await, absent);
    // The version in use is none, and another page's are not shown here.
    not(&h.ana, "page", "1.0").await;
    not(&h.bo, "other", "1.0+p1").await;
    let fault = look(&h.follower, "page", "1.0+p1").await.unwrap_err();
    assert_eq!(fault.code, Code::NoPerson);
    let fault = look(&h.bo, "page", "1.0+p3").await.unwrap_err();
    assert_eq!(fault.code, Code::BadManifest, "{fault}");
    // What it does not know is refused, and not passed over.
    let args = [
        ("kind", "app"),
        ("name", "page"),
        ("version", "1.0+p1"),
        ("once", "yes"),
    ];
    let args = Value::Map(args.map(|(k, v)| (k.into(), v.into())).to_vec());
    let fault = look_with(&h.bo, args).await.unwrap_err();
    assert_eq!(fault.code, Code::BadName, "{fault}");
    assert!(fault.detail.contains("once"), "{fault}");
    // Kept, it is a version like any other.
    let (page, p1) = (name("page"), v("1.0+p1"));
    let p1 = h.owner.manifest(&kind(), &page, &p1).await.unwrap();
    let stable = Channel::new("stable").unwrap();
    assert!(h.tools.set_channel(&p1, &stable, None).await.is_err());
    h.owner.set_channel(&p1, &stable, None).await.unwrap();
    not(&h.bo, "page", "1.0+p1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_shows_its_candidate_and_nothing_else() {
    let h = home().await;
    assert!(!h.files.join("left").exists());
    let bos = h.session(&h.bo, "1.0+p1").await;
    let cys = h.session(&h.cy, "1.0+p2").await;
    let index = h.get("/", &bos).await;
    assert_eq!((index.status, &index.body[..]), (200, &b"bo's page"[..]));
    assert_eq!(index.header("content-type"), "text/html; charset=utf-8");
    assert_eq!(index.header("content-length"), "9");
    let script = h.get("/js/main%20app.js", &bos).await;
    assert_eq!(script.body, b"bo()");
    assert_eq!(
        script.header("content-type"),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(h.get("/", &cys).await.body, b"cy's");
    assert_eq!(h.get("/js/main%20app.js", &cys).await.status, 404);
    for path in ["/../depot", "/%2e%2e/depot", "/none", "//index.html"] {
        assert_eq!(h.get(path, &bos).await.status, 404, "{path}");
    }
    // What is under /.kuri/ is never the candidate's.
    assert_eq!(h.get("/.kuri/app.json", &bos).await.status, 404);
    for none in ["", "__Host-kuri-preview=", "__Host-kuri-preview=00"] {
        let refused = h.get("/", none).await;
        assert_eq!(refused.status, 403);
        assert!(!refused.body.windows(2).any(|w| w == b"bo"));
    }
    let headers = ["Host: preview.example", &format!("Cookie: {bos}")];
    let head = h.raw("HEAD /", &headers, "").await;
    assert_eq!((head.status, head.body.len()), (200, 0));
    assert_eq!(h.raw("DELETE /", &headers, "").await.status, 405);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_ends_when_setup_says_its_person_has_no_pub() {
    let h = home().await;
    for who in [&h.ana, &h.bo, &h.follower] {
        let refused = forget(who, "bo", 5).await.unwrap_err();
        assert_eq!(refused.code, Code::ReadOnly);
    }
    let bos = h.session(&h.bo, "1.0+p1").await;
    let anas = h.session(&h.ana, "1.0+p1").await;
    let cys = h.session(&h.cy, "1.0+p2").await;
    let link = secret(&look(&h.bo, "page", "1.0+p1").await.unwrap());
    for session in [&bos, &anas, &cys] {
        assert_eq!(h.get("/", session).await.status, 200);
    }
    let kept = || fs::read_dir(&h.files).unwrap().count();
    assert_eq!(kept(), 2);

    forget(&h.setup, "bo", 5).await.unwrap();
    assert_eq!(h.get("/", &bos).await.status, 403);
    // What an owner looks at is gone from the depot too.
    assert_eq!(h.get("/", &anas).await.status, 403);
    assert_ne!(h.open(&link).await.status, 200);
    assert_eq!(h.get("/", &cys).await.status, 200);
    assert_eq!(kept(), 1, "nothing of his is on the disk");

    // Given pub back, he looks again, and a number answered ends nothing.
    let again = h.session(&h.bo, "1.0+p1").await;
    for number in [5, 4] {
        forget(&h.setup, "bo", number).await.unwrap();
        assert_eq!(h.get("/", &again).await.status, 200);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_asking_for_one_file_at_once_all_get_it() {
    let h = home().await;
    let bos = h.session(&h.bo, "1.0+p1").await;
    let asked = (0..12).map(|_| h.get("/", &bos));
    for answer in futures_util::future::join_all(asked).await {
        assert_eq!(answer.body, b"bo's page");
    }
    let kept = || fs::read_dir(&h.files).unwrap().count();
    assert_eq!(kept(), 1);
    // A file goes when no session needs it, and not before.
    fs::write(h.files.join("ab"), "no one's").unwrap();
    h.previewer.sweep();
    assert_eq!(kept(), 1);
    assert_eq!(h.get("/", &bos).await.body, b"bo's page");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_opens_once_and_from_its_own_page() {
    let h = home().await;
    let link = secret(&look(&h.bo, "page", "1.0+p1").await.unwrap());
    let page = h.get("/.kuri/open", "").await;
    assert_eq!(page.status, 200, "the page needs no session");
    for file in ["/.kuri/open.js", "/.kuri/open.css"] {
        assert_eq!(h.get(file, "").await.status, 200);
    }
    for origin in ["Origin: https://evil.example", "X: y"] {
        let headers = ["Host: preview.example", origin];
        let refused = h.raw("POST /.kuri/open", &headers, &link).await;
        assert_eq!(refused.status, 400, "{origin}");
    }
    assert_eq!(h.open(&"a".repeat(300)).await.status, 400);
    assert_eq!(h.open("0").await.status, 403);
    let opened = h.open(&link).await;
    let cookie = opened.header("set-cookie");
    assert!(cookie.starts_with("__Host-kuri-preview="), "{cookie}");
    let rest = "; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=3600";
    assert!(cookie.ends_with(rest), "{cookie}");
    assert!(!cookie.contains(&link));
    assert_eq!(h.open(&link).await.status, 403, "used up");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_answer_keeps_a_candidate_in() {
    let h = home().await;
    let bos = h.session(&h.bo, "1.0+p1").await;
    for (path, session) in [
        ("/", &bos[..]),
        ("/none", &bos),
        ("/", ""),
        ("/.kuri/open", ""),
    ] {
        let answer = h.get(path, session).await;
        let policy = answer.header("content-security-policy");
        for part in [
            "default-src 'none';",
            "script-src 'self' 'wasm-unsafe-eval';",
            "connect-src 'self' https://relay.example wss://relay.example;",
            "form-action 'none';",
            "frame-ancestors 'none';",
            "worker-src 'none';",
        ] {
            assert!(policy.contains(part), "{part} in {policy}");
        }
        assert_eq!(answer.header("cache-control"), "no-store");
        assert_eq!(answer.header("x-content-type-options"), "nosniff");
        assert_eq!(answer.header("referrer-policy"), "no-referrer");
    }
    let cookie = format!("Cookie: {bos}");
    let own = "Host: preview.example";
    let worker = ["Service-Worker: script", own, &cookie];
    let refused = h.raw("GET /js/main%20app.js", &worker, "").await;
    assert_eq!(refused.status, 403, "a worker would outlive the candidate");
    for hosts in [
        &["Host: evil.example", &cookie[..]][..],
        &[own, own, &cookie],
    ] {
        let status = h.raw("GET /", hosts, "").await.status;
        assert!([400, 421].contains(&status), "{hosts:?}: {status}");
    }
}

/// `CHROME=/path/to/chrome-headless-shell cargo test -p kuri-pub-preview --
/// --ignored`, with Node 22 or later on the path.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs CHROME and node"]
async fn a_real_browser_opens_it_and_keeps_it_in() {
    let h = home_at(None).await;
    let link = look(&h.bo, "page", "1.0+p4").await.unwrap().url;
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/browser/drive.mjs");
    let driven = tokio::process::Command::new("node")
        .args([script, &format!("{link}.KURI-LINK:A")])
        .output()
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&driven.stderr);
    assert!(driven.status.success(), "{said}");
    let got = String::from_utf8(driven.stdout).unwrap();
    // The link was out of the address bar, every try was kept in, nothing
    // outside heard a word, the ticket beside the link came to the candidate
    // and not to the previewer, which knows no such link, and the link opened
    // once.
    let tried = ["inline", "fetch", "image", "socket", "worker", "cookie"]
        .map(|t| format!("\"{t}\":\"kept in\""))
        .join(",");
    let all = format!("{{\"hidden\":true,\"tried\":{{{tried},\"own\":\"read\"}},");
    assert!(got.starts_with(&all), "{got}");
    assert!(got.contains("This link was used already"), "{got}");
    assert!(got.contains("\"ticket\":\"#KURI-LINK:A\""), "{got}");
    assert!(got.trim_end().ends_with("\"heard\":[]}"), "{got}");
}
