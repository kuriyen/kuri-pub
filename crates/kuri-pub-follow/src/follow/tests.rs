use super::*;
use std::sync::Arc;

use kuri_link::Client;
use kuri_pub::{Dep, Digest, ManifestBuilder, Origin, PatchRecord, Version};
use kuri_pub_depot::{Depot, DepotService, Settings};

struct Fixture {
    dir: tempfile::TempDir,
    client: Pub,
    follow: Follow,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let depot = Depot::open(&dir.path().join("depot"), Settings::default()).unwrap();
    let www = dir.path().join("www");
    fs::create_dir(&www).unwrap();
    Fixture {
        client: Pub(Client::in_process(DepotService(Arc::new(depot)))),
        follow: Follow {
            kind: Kind::new("app").unwrap(),
            name: Name::new("page").unwrap(),
            channel: Channel::new("stable").unwrap(),
            root: www.join("stable"),
            changes: false,
        },
        dir,
    }
}

impl Fixture {
    async fn put(&self, bytes: &[u8]) -> Digest {
        let digest = Digest::sha256(bytes);
        let path = self.dir.path().join("upload");
        fs::write(&path, bytes).unwrap();
        self.client.put(&digest, &path).await.unwrap();
        digest
    }

    /// Publishes `version` with an index and a nested file, and moves
    /// `stable` to it.
    async fn release(&self, version: &str) -> Manifest {
        let index = format!("<p>{version}</p>\n");
        let script = format!("main({version:?});\n");
        let (i, s) = (
            self.put(index.as_bytes()).await,
            self.put(script.as_bytes()).await,
        );
        let m = ManifestBuilder::new(
            &self.follow.kind,
            &self.follow.name,
            &Version::new(version).unwrap(),
        )
        .file("index.html", &i, index.len() as u64)
        .file("assets/main.js", &s, script.len() as u64)
        .origin(&Origin::Upload)
        .build()
        .unwrap();
        self.client.publish(&m).await.unwrap();
        self.client
            .set_channel(&m, &self.follow.channel, None)
            .await
            .unwrap();
        m
    }

    fn served(&self, path: &str) -> String {
        fs::read_to_string(self.follow.root.join(path)).unwrap()
    }

    fn kept(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.follow.versions())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_root_follows_the_channel_and_keeps_the_version_before() {
    let f = fixture();
    let one = f.release("1.0").await;
    let got = f.follow.once(&f.client).await.unwrap().unwrap();
    assert_eq!(got.version().as_str(), "1.0");
    assert_eq!(f.served("index.html"), "<p>1.0</p>\n");
    assert_eq!(f.served("assets/main.js"), "main(\"1.0\");\n");
    // A link into its own versions, relative, so the tree can move whole.
    assert_eq!(
        fs::read_link(&f.follow.root).unwrap(),
        Path::new("stable.versions").join(one.digest().hex())
    );
    // It says what it serves, next to the root, once the swap is done.
    let serving = || fs::read_to_string(f.follow.serving()).unwrap();
    assert_eq!(
        serving(),
        format!(
            "{{\"kind\":\"app\",\"name\":\"page\",\"channel\":\"stable\",\"version\":\"1.0\",\"manifest\":\"{}\"}}\n",
            one.digest()
        )
    );
    // Nothing moved: nothing done. A root swapped before the follower said
    // what it serves is said now.
    fs::remove_file(f.follow.serving()).unwrap();
    assert!(f.follow.once(&f.client).await.unwrap().is_none());
    assert!(serving().contains("\"version\":\"1.0\""));

    let two = f.release("1.1").await;
    f.follow.once(&f.client).await.unwrap().unwrap();
    assert_eq!(f.served("index.html"), "<p>1.1</p>\n");
    assert!(serving().contains("\"version\":\"1.1\""));
    let three = f.release("1.2").await;
    f.follow.once(&f.client).await.unwrap().unwrap();
    let mut expect = vec![
        two.digest().hex().to_owned(),
        three.digest().hex().to_owned(),
    ];
    expect.sort();
    assert_eq!(f.kept(), expect, "the current and the one before");

    // Back to the one before: no fetch is needed, only the swap.
    f.client
        .set_channel(&two, &f.follow.channel, None)
        .await
        .unwrap();
    let marker = f.follow.versions().join(two.digest().hex()).join("kept");
    fs::write(&marker, "the same directory").unwrap();
    f.follow.once(&f.client).await.unwrap().unwrap();
    assert_eq!(f.served("index.html"), "<p>1.1</p>\n");
    assert_eq!(f.served("kept"), "the same directory");
}

/// What speaks for an owner is served as upstream made it: a version made at
/// home is not, though the channel was moved to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_version_changed_at_home_is_served_only_where_that_is_said() {
    let f = fixture();
    let source = f.put(b"the source").await;
    let page = f.put(b"<p>1.0</p>").await;
    let version = |v: &str| {
        ManifestBuilder::new(&f.follow.kind, &f.follow.name, &Version::new(v).unwrap()).file(
            "index.html",
            &page,
            10,
        )
    };
    let one = version("1.0")
        .origin(&Origin::Build {
            source: source.clone(),
        })
        .build()
        .unwrap();
    let record = PatchRecord {
        intent: vec!["let me in".into()],
        base: one.digest().clone(),
        diff: f.put(b"a diff").await,
        passed: true,
        log: None,
        agent: None,
        created: None,
    };
    let patched = version("1.0+p1")
        .origin(&Origin::Patch {
            base: one.digest().clone(),
            patch: f.put(&record.encode().unwrap()).await,
            source,
        })
        .build()
        .unwrap();
    for m in [&one, &patched] {
        f.client.publish(m).await.unwrap();
    }
    let stable = f.follow.channel.clone();
    f.client.set_channel(&one, &stable, None).await.unwrap();
    f.follow.once(&f.client).await.unwrap().unwrap();
    f.client.set_channel(&patched, &stable, None).await.unwrap();
    let e = f.follow.once(&f.client).await.unwrap_err();
    assert_eq!(e.code, Code::ReadOnly, "{e}");
    let serving = || fs::read_to_string(f.follow.serving()).unwrap();
    assert!(serving().contains("\"version\":\"1.0\""));
    assert_eq!(f.kept(), [one.digest().hex()], "nor is it fetched");

    let allowed = Follow {
        changes: true,
        ..f.follow.clone()
    };
    allowed.once(&f.client).await.unwrap().unwrap();
    assert!(serving().contains("\"version\":\"1.0+p1\""));
    // Where it is not allowed, it goes on serving what it has until the
    // channel is moved to what it may serve.
    assert!(f.follow.once(&f.client).await.is_err());
    f.client.set_channel(&one, &stable, None).await.unwrap();
    f.follow.once(&f.client).await.unwrap().unwrap();
    assert!(serving().contains("\"version\":\"1.0\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_root_that_is_not_its_link_is_left_alone() {
    let f = fixture();
    f.release("1.0").await;
    fs::create_dir(&f.follow.root).unwrap();
    fs::write(f.follow.root.join("index.html"), "someone's").unwrap();
    let e = f.follow.once(&f.client).await.unwrap_err();
    assert!(e.to_string().contains("not a link"), "{e}");
    assert_eq!(f.served("index.html"), "someone's");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_part_left_behind_is_carried_on_and_mended() {
    let f = fixture();
    let m = f.release("1.0").await;
    let part = f
        .follow
        .versions()
        .join(format!("{}.part", m.digest().hex()));
    fs::create_dir_all(part.join("assets")).unwrap();
    // The start of one file, and another that is wrong.
    fs::write(part.join("index.html"), "<p>1").unwrap();
    fs::write(part.join("assets/main.js"), "not this at all, and longer").unwrap();
    f.follow.once(&f.client).await.unwrap().unwrap();
    assert_eq!(f.served("index.html"), "<p>1.0</p>\n");
    assert_eq!(f.served("assets/main.js"), "main(\"1.0\");\n");
    assert_eq!(f.kept(), [m.digest().hex()]);
}

/// A new version leaves most files as they were, and those come from the
/// version being served: the depot does not even hold this one any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_left_as_it_was_is_not_fetched_again() {
    let f = fixture();
    f.release("1.0").await;
    f.follow.once(&f.client).await.unwrap().unwrap();
    let same = Digest::sha256(b"main(\"1.0\");\n");
    let index = b"<p>1.1</p>\n";
    let i = f.put(index).await;
    let two = ManifestBuilder::new(
        &f.follow.kind,
        &f.follow.name,
        &Version::new("1.1").unwrap(),
    )
    .file("index.html", &i, index.len() as u64)
    .file("assets/main.js", &same, 13)
    .origin(&Origin::Upload)
    .build()
    .unwrap();
    f.client.publish(&two).await.unwrap();
    f.client
        .set_channel(&two, &f.follow.channel, None)
        .await
        .unwrap();
    let gone = walk(&f.dir.path().join("depot"))
        .into_iter()
        .find(|path| path.to_string_lossy().ends_with(&same.hex()[2..]));
    fs::remove_file(gone.expect("the depot keeps each blob by its digest")).unwrap();
    f.follow.once(&f.client).await.unwrap().unwrap();
    assert_eq!(f.served("index.html"), "<p>1.1</p>\n");
    assert_eq!(f.served("assets/main.js"), "main(\"1.0\");\n");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    entries
        .flat_map(|path| match path.is_dir() {
            true => walk(&path),
            false => vec![path],
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_is_not_served() {
    let f = fixture();
    let list = ManifestBuilder::new(
        &f.follow.kind,
        &f.follow.name,
        &Version::new("all").unwrap(),
    )
    .deps(&[Dep {
        kind: f.follow.kind.clone(),
        name: Name::new("other").unwrap(),
        req: "1".into(),
    }])
    .build()
    .unwrap();
    f.client.publish(&list).await.unwrap();
    f.client
        .set_channel(&list, &f.follow.channel, None)
        .await
        .unwrap();
    let e = f.follow.once(&f.client).await.unwrap_err();
    assert_eq!(e.code, Code::BadManifest, "{e}");
    assert!(
        fs::symlink_metadata(&f.follow.root).is_err(),
        "nothing served"
    );
}
