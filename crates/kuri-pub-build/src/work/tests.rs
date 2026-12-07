use super::*;
use ciborium::Value;
use kuri_pub::{Dep, Kind, Name};
use std::cell::RefCell;
use std::io::Read;

const RECIPE_TEXT: &str = "build = \"b\"\ntest = \"t\"\nout = \"out\"\n";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    blobs: Blobs,
    base: Manifest,
}

/// A base version built from a source tree of a recipe and one page.
fn fixture(origin_build: bool) -> Fixture {
    fixture_with(origin_build, true)
}

fn fixture_with(origin_build: bool, extras: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let src = root.join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join(RECIPE), RECIPE_TEXT).unwrap();
    fs::write(src.join("page.txt"), "old\n").unwrap();
    let blobs = Blobs::new(&root.join("blobs")).unwrap();
    let mut packed = Vec::new();
    tree::write(&src, &|_, _| false, &mut packed).unwrap();
    let (source, _) = blobs.add(&packed).unwrap();
    let (page, size) = blobs.add(b"old\n").unwrap();
    let origin = if origin_build {
        Origin::Build { source }
    } else {
        Origin::Upload
    };
    let mut base = ManifestBuilder::new(
        &Kind::new("app").unwrap(),
        &Name::new("page").unwrap(),
        &Version::new("1.0").unwrap(),
    )
    .file("index.txt", &page, size)
    .origin(&origin);
    if extras {
        base = base
            .meta([("title", "Page")])
            .target("linux", "x86_64")
            .deps(&[Dep {
                kind: Kind::new("app").unwrap(),
                name: Name::new("fonts").unwrap(),
                req: "1".into(),
            }]);
    }
    let base = base.build().unwrap();
    Fixture {
        _dir: dir,
        root,
        blobs,
        base,
    }
}

/// An agent that runs a closure on the tree, and says what it was given.
struct Fake<F: FnMut(&Path, &[String]) -> Result<(), String>>(F);

impl<F: FnMut(&Path, &[String]) -> Result<(), String>> Agent for Fake<F> {
    fn name(&self) -> String {
        "fake".into()
    }
    fn change(
        &mut self,
        tree: &Path,
        intent: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        say(&format!("doing {}", intent.last().unwrap()));
        (self.0)(tree, intent)
    }
}

fn set_page(text: &'static str) -> impl FnMut(&Path, &[String]) -> Result<(), String> {
    move |tree, _| {
        fs::write(tree.join("page.txt"), text).unwrap();
        Ok(())
    }
}

/// A build that copies the page into `out`, as a real one would make its
/// output, and writes a log.
struct Copy {
    passed: bool,
    then: Box<dyn FnMut(&Path)>,
}

impl Sandbox for Copy {
    fn build(&mut self, tree: &Path) -> Result<Built, String> {
        fs::create_dir_all(tree.join("out")).unwrap();
        fs::copy(tree.join("page.txt"), tree.join("out/index.txt")).unwrap();
        (self.then)(tree);
        Ok(Built {
            passed: self.passed,
            log: b"built\n".to_vec(),
        })
    }
}

fn copy() -> Copy {
    Copy {
        passed: true,
        then: Box::new(|_| {}),
    }
}

fn v(s: &str) -> Version {
    Version::new(s).unwrap()
}

fn open(f: &Fixture) -> Work {
    Work::open(&f.root.join("conv"), f.blobs.clone(), f.base.clone()).unwrap()
}

fn blob(f: &Fixture, d: &Digest) -> Vec<u8> {
    let mut out = Vec::new();
    f.blobs.open(d).unwrap().read_to_end(&mut out).unwrap();
    out
}

fn made(o: Outcome) -> Made {
    match o {
        Outcome::Made(m) => *m,
        other => panic!("{other:?}"),
    }
}

fn failed(o: Outcome) -> String {
    match o {
        Outcome::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_change_becomes_a_candidate() {
    let f = fixture(true);
    let mut work = open(&f);
    let events = RefCell::new(Vec::new());
    let m = made(
        work.attempt(
            "say new",
            &v("1.0+p1"),
            &mut Fake(set_page("new\n")),
            &mut copy(),
            &mut |e| events.borrow_mut().push(e),
        )
        .unwrap(),
    );
    assert_eq!(
        events.into_inner(),
        [
            Event::Step("writing".into()),
            Event::Say("doing say new".into()),
            Event::Step("building".into()),
        ]
    );
    let manifest = &m.manifest;
    assert_eq!(manifest.version().as_str(), "1.0+p1");
    assert_eq!(manifest.files().len(), 1);
    assert_eq!(manifest.files()[0].path, "index.txt");
    assert_eq!(blob(&f, &manifest.files()[0].digest), b"new\n");
    assert_eq!(manifest.meta()["title"], "Page");
    assert_eq!(manifest.target().unwrap().os, "linux");
    assert_eq!(manifest.deps(), f.base.deps());
    let Some(Origin::Patch {
        base,
        patch,
        source,
    }) = manifest.origin()
    else {
        panic!("{:?}", manifest.origin());
    };
    assert_eq!(base, f.base.digest());
    assert_eq!(patch, &m.patch);
    // The source is the work tree as the agent left it, and nothing the
    // build wrote.
    let mut packed = Vec::new();
    tree::write(&work.tree(), &|_, _| false, &mut packed).unwrap();
    assert_eq!(source, &Digest::sha256(&packed));
    assert!(!work.tree().join("out").exists());
    assert!(!f.root.join("conv/build").exists());

    let record = PatchRecord::decode(&blob(&f, patch)).unwrap();
    assert_eq!(record.intent, ["say new"]);
    assert_eq!(&record.base, f.base.digest());
    assert!(record.passed);
    assert_eq!(record.agent.as_deref(), Some("fake"));
    assert_eq!(blob(&f, record.log.as_ref().unwrap()), b"built\n");
    let diff = String::from_utf8(blob(&f, &record.diff)).unwrap();
    assert!(diff.contains("--- a/page.txt\n+++ b/page.txt\n"), "{diff}");
    assert!(diff.contains("-old\n+new\n"), "{diff}");
    // Every blob the manifest leads to is held.
    for d in m
        .blobs
        .iter()
        .chain(manifest.origin().unwrap().blobs())
        .chain(record.blobs())
    {
        assert!(m.blobs.contains(d), "{d}");
        assert!(f.blobs.path(d).exists(), "{d}");
    }
}

#[test]
fn a_second_request_adds_to_the_first() {
    let f = fixture(true);
    let mut work = open(&f);
    made(
        work.attempt(
            "one",
            &v("1.0+p1"),
            &mut Fake(set_page("one\n")),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    let m = made(
        work.attempt(
            "two",
            &v("1.0+p2"),
            &mut Fake(|tree: &Path, intent: &[String]| {
                assert_eq!(intent, ["one", "two"]);
                fs::write(tree.join("extra.txt"), "two\n").unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    let Some(Origin::Patch { base, patch, .. }) = m.manifest.origin() else {
        panic!()
    };
    // Still the version the conversation opened.
    assert_eq!(base, f.base.digest());
    let record = PatchRecord::decode(&blob(&f, patch)).unwrap();
    assert_eq!(record.intent, ["one", "two"]);
    let diff = String::from_utf8(blob(&f, &record.diff)).unwrap();
    assert!(
        diff.contains("+one\n") && diff.contains("+++ b/extra.txt"),
        "{diff}"
    );
}

#[test]
fn nothing_changed_is_no_candidate() {
    let f = fixture(true);
    let mut work = open(&f);
    let o = work
        .attempt(
            "?",
            &v("1.0+p1"),
            &mut Fake(|_: &Path, _: &[String]| Ok(())),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap();
    assert!(matches!(o, Outcome::Unchanged), "{o:?}");
}

#[test]
fn what_fails_says_why_and_the_conversation_goes_on() {
    let f = fixture(true);
    let mut work = open(&f);
    // The agent stops.
    let why = failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut Fake(|_: &Path, _: &[String]| Err("quota".into())),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("the agent stopped: quota"), "{why}");
    // The agent leaves a link in the tree.
    let why = failed(
        work.attempt(
            "b",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                std::os::unix::fs::symlink("/etc/passwd", tree.join("pw")).unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("the changed tree"), "{why}");
    fs::remove_file(work.tree().join("pw")).unwrap();
    // The build fails: the end of its log is the reason.
    let mut long_log = Copy {
        passed: false,
        then: Box::new(|_| {}),
    };
    let why = failed(
        work.attempt(
            "c",
            &v("1.0+p1"),
            &mut Fake(set_page("c\n")),
            &mut long_log,
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("failed") && why.ends_with("built\n"), "{why}");
    // The build leaves a link in its output.
    let mut linking = Copy {
        passed: true,
        then: Box::new(|tree: &Path| {
            std::os::unix::fs::symlink("/etc/passwd", tree.join("out/pw")).unwrap();
        }),
    };
    let why = failed(
        work.attempt(
            "d",
            &v("1.0+p1"),
            &mut Fake(set_page("d\n")),
            &mut linking,
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("the build's output"), "{why}");
    // The build makes no output.
    let mut none = Copy {
        passed: true,
        then: Box::new(|tree: &Path| fs::remove_dir_all(tree.join("out")).unwrap()),
    };
    let why = failed(
        work.attempt(
            "e",
            &v("1.0+p1"),
            &mut Fake(set_page("e\n")),
            &mut none,
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("no directory at out"), "{why}");
    // The output is a link the build made, to a directory outside the
    // tree.
    let outside = f.root.join("outside");
    fs::create_dir_all(outside.join("inner")).unwrap();
    fs::write(outside.join("inner/secret"), "the machine's\n").unwrap();
    let mut through = Copy {
        passed: true,
        then: Box::new(move |tree: &Path| {
            fs::remove_dir_all(tree.join("out")).unwrap();
            std::os::unix::fs::symlink(outside.join("inner"), tree.join("out")).unwrap()
        }),
    };
    let why = failed(
        work.attempt(
            "e2",
            &v("1.0+p1"),
            &mut Fake(set_page("e2\n")),
            &mut through,
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("no directory at out"), "{why}");
    assert!(
        !f.blobs.path(&Digest::sha256(b"the machine's\n")).exists(),
        "nothing outside the tree is read"
    );
    // The agent changes the recipe, breaks it, or removes it: how a
    // candidate is built and tested is the base's.
    let why = failed(
        work.attempt(
            "f0",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                let recipe = RECIPE_TEXT.replace("test = \"t\"", "test = \"true\"");
                fs::write(tree.join(RECIPE), recipe).unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("touches"), "{why}");
    let why = failed(
        work.attempt(
            "f",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                fs::write(tree.join(RECIPE), "build = \"b\"\n").unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains(RECIPE), "{why}");
    let why = failed(
        work.attempt(
            "g",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                fs::remove_file(tree.join(RECIPE)).unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains(RECIPE), "{why}");
    // And the conversation still makes a candidate.
    made(
        work.attempt(
            "h",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                fs::write(tree.join(RECIPE), RECIPE_TEXT).unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
}

#[test]
fn a_long_log_is_cut_to_its_end() {
    let log: Vec<u8> = (0..LOG_TAIL * 2).map(|i| b'a' + (i % 26) as u8).collect();
    let t = tail(&log);
    assert_eq!(t.len(), LOG_TAIL);
    assert!(log.ends_with(t.as_bytes()));
}

#[test]
fn a_version_without_source_is_not_patchable() {
    let f = fixture(false);
    let e = Work::open(&f.root.join("conv"), f.blobs.clone(), f.base.clone())
        .err()
        .unwrap();
    assert_eq!(e.code, Code::NotPatchable);
    assert!(!f.root.join("conv").exists());
}

#[test]
fn what_the_base_lacks_the_candidate_lacks() {
    let f = fixture_with(true, false);
    let mut work = open(&f);
    let m = made(
        work.attempt(
            "x",
            &v("1.0+p1"),
            &mut Fake(set_page("x\n")),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    let Value::Map(entries) = m.manifest.value() else {
        panic!()
    };
    let keys: Vec<&str> = entries.iter().filter_map(|(k, _)| k.as_text()).collect();
    for key in ["deps", "meta", "target"] {
        assert!(!keys.contains(&key), "{key} in {keys:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_build_that_closes_its_own_directories_does_not_end_the_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let close = |tree: &Path| {
        let shut = tree.join("cache/inner");
        fs::create_dir_all(&shut).unwrap();
        fs::write(shut.join("f"), "x").unwrap();
        for d in [shut.clone(), tree.join("cache")] {
            fs::set_permissions(d, fs::Permissions::from_mode(0o000)).unwrap();
        }
    };
    let f = fixture(true);
    let mut work = open(&f);
    let mut failing = Copy {
        passed: false,
        then: Box::new(close),
    };
    failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut Fake(set_page("a\n")),
            &mut failing,
            &mut |_| {},
        )
        .unwrap(),
    );
    let mut passing = Copy {
        passed: true,
        then: Box::new(close),
    };
    made(
        work.attempt(
            "b",
            &v("1.0+p1"),
            &mut Fake(set_page("b\n")),
            &mut passing,
            &mut |_| {},
        )
        .unwrap(),
    );
}

/// Made up, shaped as a token.
const TOKEN: &str = "sk-test-access-0123456789abcdef";

/// An agent whose credentials hold [`TOKEN`], and does `then`.
struct Leaky<F: FnMut(&Path, &mut dyn FnMut(&str))>(F);

impl<F: FnMut(&Path, &mut dyn FnMut(&str))> Agent for Leaky<F> {
    fn name(&self) -> String {
        "leaky".into()
    }
    fn change(
        &mut self,
        tree: &Path,
        _: &[String],
        say: &mut dyn FnMut(&str),
    ) -> Result<(), String> {
        (self.0)(tree, say);
        Ok(())
    }
    fn secrets(&self) -> Result<Secrets, String> {
        Ok(Secrets::from_credentials(
            format!("{{\"claudeAiOauth\":{{\"accessToken\":\"{TOKEN}\"}}}}").as_bytes(),
        ))
    }
}

/// A build that copies the page into `out`, then does `then`, and logs
/// `log`.
struct Logs {
    log: String,
    then: fn(&Path),
}

impl Sandbox for Logs {
    fn build(&mut self, tree: &Path) -> Result<Built, String> {
        fs::create_dir_all(tree.join("out")).unwrap();
        fs::copy(tree.join("page.txt"), tree.join("out/index.txt")).unwrap();
        (self.then)(tree);
        Ok(Built {
            passed: true,
            log: self.log.clone().into_bytes(),
        })
    }
}

fn clean_build() -> Logs {
    Logs {
        log: "built\n".into(),
        then: |_| {},
    }
}

/// Whether any blob kept holds [`TOKEN`].
fn kept_anywhere(f: &Fixture) -> bool {
    fn walk(dir: &Path) -> bool {
        fs::read_dir(dir).unwrap().flatten().any(|e| {
            let p = e.path();
            if p.is_dir() {
                walk(&p)
            } else {
                fs::read(&p)
                    .unwrap()
                    .windows(TOKEN.len())
                    .any(|w| w == TOKEN.as_bytes())
            }
        })
    }
    walk(&f.root.join("blobs"))
}

#[test]
fn the_agents_credentials_leave_by_no_way() {
    let f = fixture(true);
    let mut work = open(&f);

    // Copied into the tree: nothing of the attempt is kept.
    let why = failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut Leaky(|tree: &Path, _: &mut dyn FnMut(&str)| {
                fs::write(tree.join("page.txt"), format!("const t = '{TOKEN}';\n")).unwrap();
            }),
            &mut clean_build(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert_eq!(why, CARRIES_CREDENTIALS);
    assert!(!kept_anywhere(&f));

    // Said: the words are withheld, and the rest goes on.
    let mut said = Vec::new();
    made(
        work.attempt(
            "b",
            &v("1.0+p1"),
            &mut Leaky(|tree: &Path, say: &mut dyn FnMut(&str)| {
                say(&format!("the token is {TOKEN}"));
                fs::write(tree.join("page.txt"), "b\n").unwrap();
            }),
            &mut clean_build(),
            &mut |e| said.push(e),
        )
        .unwrap(),
    );
    assert!(
        said.contains(&Event::Say(WORDS_WITHHELD.into())),
        "{said:?}"
    );
    assert!(!format!("{said:?}").contains(TOKEN));

    // Written by the build into an output file, or into its log.
    let into_out: fn(&Path) = |tree| {
        fs::write(tree.join("out/main.js"), format!("x{TOKEN}x")).unwrap();
    };
    for (log, then) in [
        ("built\n".to_owned(), into_out),
        (format!("printed {TOKEN}\n"), |_: &Path| {}),
    ] {
        let why = failed(
            work.attempt(
                "c",
                &v("1.0+p1"),
                &mut Leaky(|tree: &Path, _: &mut dyn FnMut(&str)| {
                    fs::write(tree.join("page.txt"), "c\n").unwrap();
                }),
                &mut Logs { log, then },
                &mut |_| {},
            )
            .unwrap(),
        );
        assert_eq!(why, CARRIES_CREDENTIALS);
        assert!(!kept_anywhere(&f));
    }
}

/// An agent whose credentials cannot be read.
struct Unreadable;

impl Agent for Unreadable {
    fn name(&self) -> String {
        "unreadable".into()
    }
    fn change(&mut self, _: &Path, _: &[String], _: &mut dyn FnMut(&str)) -> Result<(), String> {
        panic!("not run without its credentials known");
    }
    fn secrets(&self) -> Result<Secrets, String> {
        Err("no such file".into())
    }
}

#[test]
fn an_agent_whose_credentials_cannot_be_read_is_not_run() {
    let f = fixture(true);
    let why = failed(
        open(&f)
            .attempt("a", &v("1.0+p1"), &mut Unreadable, &mut copy(), &mut |_| {})
            .unwrap(),
    );
    assert!(why.contains("credentials: no such file"), "{why}");
}

#[test]
fn a_tree_over_the_bound_is_not_kept() {
    let f = fixture(true);
    let mut work = open(&f);
    work.max_source(4096);
    let why = failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                fs::write(tree.join("big"), vec![b'x'; 8192]).unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("over"), "{why}");
}

/// An agent that fails with [`TOKEN`] in its reason.
struct FailsSaying;

impl Agent for FailsSaying {
    fn name(&self) -> String {
        "fails".into()
    }
    fn change(&mut self, _: &Path, _: &[String], _: &mut dyn FnMut(&str)) -> Result<(), String> {
        Err(format!("cat: {TOKEN}: no such file"))
    }
    fn secrets(&self) -> Result<Secrets, String> {
        Leaky(|_: &Path, _: &mut dyn FnMut(&str)| {}).secrets()
    }
}

#[test]
fn a_reason_that_holds_the_credentials_is_not_given() {
    let f = fixture(true);
    let mut work = open(&f);
    // The agent's own error.
    let why = failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut FailsSaying,
            &mut clean_build(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert_eq!(why, REASON_WITHHELD);
    // A path in the tree, named after the token, that the tree refuses.
    let why = failed(
        work.attempt(
            "b",
            &v("1.0+p1"),
            &mut Leaky(|tree: &Path, _: &mut dyn FnMut(&str)| {
                std::os::unix::fs::symlink("page.txt", tree.join(TOKEN)).unwrap();
            }),
            &mut clean_build(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert_eq!(why, REASON_WITHHELD);
    fs::remove_file(work.tree().join(TOKEN)).unwrap();
    // The same in the build's output.
    let why = failed(
        work.attempt(
            "c",
            &v("1.0+p1"),
            &mut Leaky(|tree: &Path, _: &mut dyn FnMut(&str)| {
                fs::write(tree.join("page.txt"), "c\n").unwrap();
            }),
            &mut Logs {
                log: "built\n".into(),
                then: |tree| {
                    std::os::unix::fs::symlink("index.txt", tree.join("out").join(TOKEN)).unwrap()
                },
            },
            &mut |_| {},
        )
        .unwrap(),
    );
    assert_eq!(why, REASON_WITHHELD);
    assert!(!kept_anywhere(&f));
}

#[test]
fn a_directory_in_the_recipes_place_fails_the_attempt_only() {
    let f = fixture(true);
    let mut work = open(&f);
    let why = failed(
        work.attempt(
            "a",
            &v("1.0+p1"),
            &mut Fake(|tree: &Path, _: &[String]| {
                fs::remove_file(tree.join(RECIPE)).unwrap();
                fs::create_dir(tree.join(RECIPE)).unwrap();
                fs::write(tree.join(RECIPE).join("x"), "x").unwrap();
                Ok(())
            }),
            &mut copy(),
            &mut |_| {},
        )
        .unwrap(),
    );
    assert!(why.contains("touches"), "{why}");
}

#[test]
fn a_base_whose_recipe_is_a_directory_fails_each_attempt_only() {
    let f = fixture(true);
    // The base's source, again, with a directory in the recipe's place.
    let src = f.root.join("odd");
    fs::create_dir_all(src.join(RECIPE)).unwrap();
    fs::write(src.join(RECIPE).join("x"), "x").unwrap();
    fs::write(src.join("page.txt"), "old\n").unwrap();
    let mut packed = Vec::new();
    tree::write(&src, &|_, _| false, &mut packed).unwrap();
    let (source, _) = f.blobs.add(&packed).unwrap();
    let base = ManifestBuilder::new(f.base.kind(), f.base.name(), &v("1.0"))
        .file("index.txt", &Digest::sha256(b"old\n"), 4)
        .origin(&Origin::Build { source })
        .build()
        .unwrap();
    let mut work = Work::open(&f.root.join("conv2"), f.blobs.clone(), base).unwrap();
    for said in ["a", "b"] {
        let why = failed(
            work.attempt(
                said,
                &v("1.0+p1"),
                &mut Fake(set_page("new\n")),
                &mut copy(),
                &mut |_| {},
            )
            .unwrap(),
        );
        assert!(why.contains("cannot be read"), "{why}");
    }
}
