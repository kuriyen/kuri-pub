use super::*;
use kuri_pub::{Dep, Kind, Name};
use std::io::Read;
use std::sync::Mutex;

const RECIPE_TEXT: &str = "build = \"b\"\ntest = \"t\"\nout = \"out\"\n";
const SECRET: &[u8] = b"sk-secret-of-bo";

fn v(s: &str) -> Version {
    Version::new(s).unwrap()
}

/// What a tree holds: a path and its bytes.
type Files<'a> = &'a [(&'a str, &'a [u8])];

/// Packs a tree of `files`, and the recipe unless `files` say otherwise.
fn pack(files: Files) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(RECIPE), RECIPE_TEXT).unwrap();
    for (path, bytes) in files {
        fs::write(dir.path().join(path), bytes).unwrap();
    }
    packed(dir.path())
}

fn packed(dir: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    tree::write(dir, &|_, _| false, &mut out).unwrap();
    out
}

/// A build that does what a closure does to its tree, after making the page
/// the output as a real one would.
struct Fake<F: Fn(&Path) + Send + Sync + 'static> {
    passed: bool,
    log: &'static [u8],
    then: F,
}

impl<F: Fn(&Path) + Send + Sync + 'static> Sandbox for Fake<F> {
    fn build(&self, tree: &Path) -> Result<Built, String> {
        fs::create_dir_all(tree.join("out")).unwrap();
        fs::copy(tree.join("page.txt"), tree.join("out/index.txt")).unwrap();
        (self.then)(tree);
        Ok(Built {
            passed: self.passed,
            log: self.log.to_vec(),
        })
    }
}

fn building(then: impl Fn(&Path) + Send + Sync + 'static) -> impl Sandbox {
    Fake {
        passed: true,
        log: b"built\n",
        then,
    }
}

/// Finds [`SECRET`], and keeps the names of what it was shown.
#[derive(Default)]
struct Search(Mutex<Vec<String>>);

impl Check for Search {
    fn holds(&self, person: &str, paths: &[&Path]) -> Result<Vec<String>, String> {
        assert_eq!(person, "bo");
        fn walk(at: &Path, found: &mut Vec<String>) {
            if at.is_dir() {
                for entry in fs::read_dir(at).unwrap() {
                    walk(&entry.unwrap().path(), found);
                }
            } else if fs::read(at)
                .unwrap()
                .windows(SECRET.len())
                .any(|w| w == SECRET)
            {
                let name = at.file_name().unwrap().to_string_lossy();
                found.push(format!("the login in {name}"));
            }
        }
        let mut found = Vec::new();
        for path in paths {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            self.0.lock().unwrap().push(name);
            walk(path, &mut found);
        }
        Ok(found)
    }
}

struct Bench {
    dir: tempfile::TempDir,
    blobs: Blobs,
    base: Manifest,
    base_tree: Vec<u8>,
    /// What Bo told his assistant.
    told: Option<String>,
}

impl Bench {
    fn new() -> Bench {
        Bench::on(pack(&[("page.txt", b"old\n")]), true)
    }

    fn on(base_tree: Vec<u8>, extras: bool) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let blobs = Blobs::new(&dir.path().join("blobs")).unwrap();
        let mut base = ManifestBuilder::new(
            &Kind::new("app").unwrap(),
            &Name::new("page").unwrap(),
            &v("1.0"),
        )
        .file("index.txt", &Digest::sha256(b"old\n"), 4)
        .origin(&Origin::Build {
            source: Digest::sha256(&base_tree),
        });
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
        Bench {
            blobs,
            base: base.build().unwrap(),
            base_tree,
            told: None,
            dir,
        }
    }

    fn try_run(
        &self,
        tree: &[u8],
        asked: &[&str],
        sandbox: &dyn Sandbox,
        check: &dyn Check,
    ) -> Result<Outcome, JobError> {
        let root = self.dir.path();
        let work = tempfile::tempdir_in(root).unwrap();
        let (base_source, handed) = (root.join("base.tar"), root.join("handed.tar"));
        fs::write(&base_source, &self.base_tree).unwrap();
        fs::write(&handed, tree).unwrap();
        let job = Job {
            base: self.base.clone(),
            base_source,
            tree: handed,
            person: "bo".into(),
            told: self.told.clone(),
            asked: asked.iter().map(|s| (*s).to_owned()).collect(),
            agent: Some("tinker".into()),
            version: v("1.0+p1"),
        };
        let mut steps = Vec::new();
        let outcome = job.run(work.path(), &self.blobs, sandbox, check, &mut |s| {
            steps.push(s.to_owned())
        });
        assert_eq!(steps.first().map(String::as_str), Some("checking"));
        outcome
    }

    fn run(&self, tree: &[u8], sandbox: &dyn Sandbox) -> Outcome {
        self.try_run(tree, &["larger letters"], sandbox, &Search::default())
            .unwrap()
    }

    fn blob(&self, d: &Digest) -> Vec<u8> {
        let mut out = Vec::new();
        self.blobs.open(d).unwrap().read_to_end(&mut out).unwrap();
        out
    }

    /// Whether any blob kept holds the secret.
    fn keeps_the_secret(&self) -> bool {
        fs::read_dir(self.dir.path().join("blobs"))
            .unwrap()
            .any(|e| {
                let bytes = fs::read(e.unwrap().path()).unwrap();
                bytes.windows(SECRET.len()).any(|w| w == SECRET)
            })
    }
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
fn a_changed_tree_becomes_a_candidate() {
    let b = Bench::new();
    let tree = pack(&[("page.txt", b"new\n")]);
    let search = Search::default();
    let o = b.try_run(&tree, &["one", "two"], &building(|_| {}), &search);
    let m = made(o.unwrap());
    let manifest = &m.manifest;
    assert_eq!(manifest.version().as_str(), "1.0+p1");
    assert_eq!(manifest.files().len(), 1);
    assert_eq!(manifest.files()[0].path, "index.txt");
    assert_eq!(b.blob(&manifest.files()[0].digest), b"new\n");
    assert_eq!(manifest.meta()["title"], "Page");
    assert_eq!(manifest.target().unwrap().os, "linux");
    assert_eq!(manifest.deps(), b.base.deps());
    let Some(Origin::Patch {
        base,
        patch,
        source,
    }) = manifest.origin()
    else {
        panic!("{:?}", manifest.origin());
    };
    assert_eq!(base, b.base.digest());
    // The source is the tree as it was handed in, and nothing the build
    // wrote.
    assert_eq!(b.blob(source), tree);
    let record = PatchRecord::decode(&b.blob(patch)).unwrap();
    assert_eq!(record.intent, ["one", "two"]);
    assert_eq!(&record.base, b.base.digest());
    assert!(record.passed);
    assert_eq!(record.agent.as_deref(), Some("tinker"));
    assert_eq!(b.blob(record.log.as_ref().unwrap()), b"built\n");
    let diff = String::from_utf8(b.blob(&record.diff)).unwrap();
    assert!(diff.contains("-old\n+new\n"), "{diff}");
    // Every blob the manifest leads to is said, and held.
    let files = manifest.files().iter().map(|f| &f.digest);
    let named = files
        .chain(manifest.origin().unwrap().blobs())
        .chain(record.blobs());
    for d in named {
        assert!(m.blobs.contains(d) && b.blobs.path(d).exists(), "{d}");
    }
    // Everything that leaves was searched.
    assert_eq!(
        *search.0.lock().unwrap(),
        ["work", "asked", "told", "log", "out"],
        "in this order"
    );
}

#[test]
fn what_the_base_lacks_the_candidate_lacks() {
    let b = Bench::on(pack(&[("page.txt", b"old\n")]), false);
    let m = made(b.run(&pack(&[("page.txt", b"x\n")]), &building(|_| {})));
    let m = m.manifest;
    // Not there at all, which an empty one is not: they read the same.
    for key in ["deps", "meta", "target"] {
        let named = m.bytes().windows(key.len()).any(|w| w == key.as_bytes());
        assert!(!named, "{key}");
    }
}

#[test]
fn the_bases_own_source_is_no_candidate() {
    let b = Bench::new();
    let sandbox = building(|_| panic!("nothing to build"));
    let o = b.run(&b.base_tree, &sandbox);
    assert!(matches!(o, Outcome::Unchanged), "{o:?}");
}

#[test]
fn a_tree_the_contract_cannot_say_is_refused() {
    let b = Bench::new();
    let mut broken = pack(&[("page.txt", b"new\n")]);
    broken.truncate(broken.len() - 512);
    let sandbox = building(|_| panic!("not built"));
    let why = failed(b.run(&broken, &sandbox));
    assert!(why.starts_with("the changed tree: "), "{why}");
    let why = failed(b.run(&[b'x'; 2048], &sandbox));
    assert!(why.starts_with("the changed tree: "), "{why}");
}

#[test]
fn how_it_is_built_and_tested_stays_the_bases() {
    let b = Bench::new();
    let sandbox = || building(|_| panic!("not built"));
    let weaker = RECIPE_TEXT.replace("\"t\"", "\"true\"");
    let why = failed(b.run(&pack(&[(RECIPE, weaker.as_bytes())]), &sandbox()));
    assert!(why.contains("touches"), "{why}");
    // Taken away, or a directory in its place.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("page.txt"), "new\n").unwrap();
    let why = failed(b.run(&packed(dir.path()), &sandbox()));
    assert!(why.contains("touches"), "{why}");
    fs::create_dir(dir.path().join(RECIPE)).unwrap();
    let in_place = packed(dir.path());
    let why = failed(b.run(&in_place, &sandbox()));
    assert!(why.contains("touches"), "{why}");
    // A base with no recipe to read has none to keep to: the tree's fault
    // all the same, not the builder's.
    let why = failed(Bench::on(in_place, true).run(
        &{
            fs::write(dir.path().join("page.txt"), "newer\n").unwrap();
            packed(dir.path())
        },
        &sandbox(),
    ));
    assert!(why.contains("cannot be read"), "{why}");
}

#[test]
fn what_fails_in_the_build_says_why() {
    let b = Bench::new();
    let tree = pack(&[("page.txt", b"new\n")]);
    let failing = Fake {
        passed: false,
        log: b"error: no such widget\n",
        then: |_: &Path| {},
    };
    let why = failed(b.run(&tree, &failing));
    assert!(why.ends_with("error: no such widget\n"), "{why}");
    // A link in the output, no output, and a link in its place.
    let linking =
        building(|t| std::os::unix::fs::symlink("/etc/passwd", t.join("out/pw")).unwrap());
    let why = failed(b.run(&tree, &linking));
    assert!(why.contains("the build's output"), "{why}");
    let none = building(|t| fs::remove_dir_all(t.join("out")).unwrap());
    let why = failed(b.run(&tree, &none));
    assert!(why.contains("no directory at out"), "{why}");
    let outside = b.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "the machine's\n").unwrap();
    let through = building(move |t| {
        fs::remove_dir_all(t.join("out")).unwrap();
        std::os::unix::fs::symlink(&outside, t.join("out")).unwrap();
    });
    let why = failed(b.run(&tree, &through));
    assert!(why.contains("no directory at out"), "{why}");
    let read = b.blobs.path(&Digest::sha256(b"the machine's\n"));
    assert!(!read.exists(), "nothing outside the tree is read");
}

#[test]
fn a_secret_leaves_by_no_way() {
    let secret = std::str::from_utf8(SECRET).unwrap();
    let clean = pack(&[("page.txt", b"new\n")]);
    let sources = [
        (pack(&[("page.txt", b"new\n"), ("notes", SECRET)]), "a"),
        (clean.clone(), secret),
    ];
    for (tree, asked) in sources {
        let b = Bench::new();
        let sandbox = building(|_| panic!("not built"));
        let o = b.try_run(&tree, &["x", asked], &sandbox, &Search::default());
        let why = failed(o.unwrap());
        assert!(why.contains("the login in"), "{why}");
        assert!(!why.contains(secret) && !b.keeps_the_secret(), "{why}");
    }
    // Bo himself said it in passing, and an owner reads what he said.
    let mut b = Bench::new();
    b.told = Some(format!("it is {secret}, make it larger"));
    let why = failed(b.run(&clean, &building(|_| panic!("not built"))));
    assert!(why.contains("the login in told"), "{why}");
    // In the log of a build that passed, or one that failed and would show
    // it; and in what the build made.
    for passed in [true, false] {
        let b = Bench::new();
        let says = Fake {
            passed,
            log: SECRET,
            then: |_: &Path| {},
        };
        let why = failed(b.run(&clean, &says));
        assert!(why.contains("the build's log"), "{why}");
        assert!(!why.contains(secret) && !b.keeps_the_secret(), "{why}");
    }
    let b = Bench::new();
    let writes = building(|t| fs::write(t.join("out/key"), SECRET).unwrap());
    let why = failed(b.run(&clean, &writes));
    assert!(why.contains("the build's output"), "{why}");
    assert!(!b.keeps_the_secret());
}

#[test]
fn a_search_not_made_makes_no_candidate() {
    struct Broken;
    impl Check for Broken {
        fn holds(&self, _: &str, _: &[&Path]) -> Result<Vec<String>, String> {
            Err("out of reach".into())
        }
    }
    let b = Bench::new();
    let tree = pack(&[("page.txt", b"new\n")]);
    let sandbox = building(|_| panic!("not built"));
    let e = b.try_run(&tree, &["x"], &sandbox, &Broken).unwrap_err();
    assert!(e.to_string().contains("out of reach"));
}

#[test]
fn a_long_log_is_cut_to_its_end() {
    let log: Vec<u8> = (0..LOG_TAIL * 2).map(|i| b'a' + (i % 26) as u8).collect();
    let t = tail(&log);
    assert_eq!(t.len(), LOG_TAIL);
    assert!(log.ends_with(t.as_bytes()));
}
