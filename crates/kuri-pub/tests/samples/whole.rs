//! That nothing is left out of `samples/`: no method, no fault, no app, and
//! no file that nobody makes.
//!
//! A method is a constant of the contract, sorted in the tables of
//! `kuri_pub::access`, and a service that has one the tables do not is found
//! by reading its source. So a method added anywhere fails here until it has
//! its samples.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ciborium::Value;
use kuri_pub::fault::CODES;
use kuri_pub::forget::FORGET;
use kuri_pub::told::TOLD;
use kuri_pub::{Code, Fault, cbor};

use crate::folder::{App, Folder};
use crate::{APPS, samples};

/// The apps with no samples, and why.
const LEFT_OUT: [(&str, &str); 2] = [
    (
        "pub-build",
        "no page speaks it: a person's agent does, in this repository's own code",
    ),
    (
        "pub-files",
        "no page speaks it: setup does, in this repository's own code",
    ),
];

/// The crates that serve those.
const LEFT_OUT_CRATES: [&str; 2] = ["kuri-pub-build", "kuri-pub-files"];

/// The faults only an app left out answers with.
const LEFT_OUT_CODES: [Code; 1] = [Code::NotPatchable];

fn crates() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Every Rust file under `dir`, with what it holds, its unit tests left out.
fn sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap();
                found.push((path, code.to_owned()));
            }
        }
    }
    assert!(!found.is_empty(), "{}", dir.display());
    found
}

/// The crate a file is of.
fn crate_of(path: &Path) -> String {
    let inside = path.strip_prefix(crates()).unwrap();
    let first = inside.components().next().unwrap();
    first.as_os_str().to_str().unwrap().to_owned()
}

/// Every `pub const NAME: &str = "text"` of a module.
fn texts(module: &str) -> Vec<(&str, &str)> {
    module
        .split("pub const ")
        .skip(1)
        .filter_map(|rest| {
            let (name, rest) = rest.split_once(": &str =")?;
            let whole = name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
            whole.then_some((name, rest.split('"').nth(1)?))
        })
        .collect()
}

/// The words a line of code has in quotes: names, as a method's is, and not
/// text for people.
fn words(line: &str) -> Vec<&str> {
    if line.trim_start().starts_with("//") {
        return Vec::new();
    }
    let quoted = line.split('"').skip(1).step_by(2);
    let word = |w: &&str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    quoted.filter(word).collect()
}

/// The part of `code` from `start` to the first `end` after it.
fn part<'a>(code: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = &code[code.find(start)?..];
    Some(&from[..from.find(end).expect("it ends")])
}

/// What a sample's name says it is of: the method, and `args`, `reply`,
/// `event` or `stream`. Not for what is no method's.
fn of_method(file: &str) -> Option<(&str, &str)> {
    let file = file.strip_prefix("later.").unwrap_or(file);
    let mut parts = file.split('.');
    let (method, what) = (parts.next()?, parts.next()?);
    (method != "faults").then_some((method, what))
}

#[test]
fn every_method_has_its_samples() {
    for app in APPS {
        let folder = Folder::of(app);
        let has = |file: String| folder.files().contains_key(&file);
        for method in app.methods.iter().map(|m| m.name) {
            let what = format!("{} {method}", app.name);
            assert!(
                has(format!("{method}.args.cbor")),
                "{what}: a sample of what it is asked"
            );
            let answers =
                has(format!("{method}.reply.cbor")) || has(format!("{method}.stream.bin"));
            assert_eq!(
                answers,
                !app.no_reply.contains(&method),
                "{what}: a sample of what it answers, or it is in no_reply"
            );
        }
        let named: BTreeSet<&str> = app.methods.iter().map(|m| m.name).collect();
        for (method, _) in folder.files().keys().filter_map(|f| of_method(f)) {
            assert!(named.contains(method), "{}: no method {method}", app.name);
        }
        for method in app.no_reply {
            assert!(named.contains(method), "{}: no method {method}", app.name);
        }
    }
}

#[test]
fn every_name_in_a_module_is_a_methods_or_known_not_to_be() {
    for app in APPS {
        // Two are asked of more than one app, and have modules of their own.
        let own = app.methods.iter().map(|m| m.name);
        let named: BTreeSet<&str> = own.filter(|m| ![FORGET, TOLD].contains(m)).collect();
        let (others, methods): (Vec<_>, Vec<_>) = texts(app.module)
            .into_iter()
            .partition(|(constant, _)| app.not_methods.contains(constant));
        let methods: BTreeSet<&str> = methods.into_iter().map(|(_, text)| text).collect();
        assert_eq!(
            methods, named,
            "{}: a method belongs in kuri_pub::access, a name that is none in not_methods",
            app.name
        );
        assert_eq!(others.len(), app.not_methods.len(), "{}", app.name);
    }
}

#[test]
fn every_app_has_a_folder_or_is_left_out() {
    let mut contract = BTreeSet::new();
    for (_, code) in sources(&crates().join("kuri-pub/src")) {
        let of = |(name, text): &(&str, &str)| (*name == "APP").then(|| (*text).to_owned());
        contract.extend(texts(&code).iter().filter_map(of));
    }
    let known: BTreeSet<String> = APPS
        .iter()
        .map(|app| app.name)
        .chain(LEFT_OUT.map(|(app, _)| app))
        .map(str::to_owned)
        .collect();
    assert_eq!(contract, known);
}

/// A service answers a method by the constant that names it, so that none
/// is there which the tests above do not see.
#[test]
fn every_service_names_its_methods_by_the_contract() {
    let mut serving = BTreeSet::new();
    for (path, code) in sources(&crates()) {
        let inside = path.strip_prefix(crates()).unwrap();
        if inside
            .components()
            .nth(1)
            .is_none_or(|c| c.as_os_str() != "src")
        {
            continue;
        }
        let Some(service) = part(&code, "\nimpl Service for ", "\n}\n") else {
            continue;
        };
        serving.insert(crate_of(&path));
        let answers = [
            Some(service),
            // The depot answers in functions of its own.
            part(&code, "    pub fn call(\n", "\n    }\n"),
            part(&code, "    pub fn accept(\n", "\n    }\n"),
        ];
        for line in answers.into_iter().flatten().flat_map(str::lines) {
            assert_eq!(
                words(line),
                Vec::<&str>::new(),
                "{}: a method is a constant of the contract's",
                path.display()
            );
        }
    }
    let known: BTreeSet<String> = APPS
        .iter()
        .flat_map(|app| app.served_by)
        .copied()
        .chain(LEFT_OUT_CRATES)
        // Its contract is its own yet, and has no samples.
        .chain(["kuri-pub-setup"])
        .map(str::to_owned)
        .collect();
    assert_eq!(serving, known, "each is served_by of an app, or left out");
}

/// A service reads what it is asked with [`kuri_pub::args`], which refuses a
/// field it does not know: nothing else in it makes a type of a value.
#[test]
fn every_service_reads_its_arguments_in_one_way() {
    let served_by = APPS.iter().flat_map(|app| app.served_by).copied();
    for service in served_by.chain(LEFT_OUT_CRATES) {
        for (path, code) in sources(&crates().join(service).join("src")) {
            for other in [".deserialized", "kuri_link::from_value"] {
                assert!(!code.contains(other), "{}: {other}", path.display());
            }
        }
    }
}

/// The codes of `app`'s own faults in its samples.
fn codes(app: &App) -> Vec<Code> {
    let folder = Folder::of(app);
    let faults = cbor::decode(&folder.files()["faults.cbor"]).unwrap();
    let faults: Vec<kuri_link::Fault> = faults.deserialized().unwrap();
    faults
        .iter()
        .filter(|f| f.code == kuri_link::FaultCode::App)
        .map(|f| Fault::parse(&f.message).code)
        .collect()
}

#[test]
fn every_fault_a_service_answers_with_has_a_sample() {
    let mut all = LEFT_OUT_CODES.to_vec();
    for app in APPS {
        let sampled = codes(app);
        for served_by in app.served_by {
            for (path, code) in sources(&crates().join(served_by).join("src")) {
                let used = code.split("Code::").skip(1).map(|rest| {
                    let end = rest.find(|c: char| !c.is_alphanumeric());
                    &rest[..end.unwrap_or(rest.len())]
                });
                for used in used {
                    let Some(code) = CODES.iter().find(|c| format!("{c:?}") == used) else {
                        continue;
                    };
                    assert!(
                        sampled.contains(code),
                        "{}: {code} is in {} and not in its faults",
                        app.name,
                        path.display()
                    );
                }
            }
        }
        all.extend(sampled);
    }
    for code in CODES {
        assert!(all.contains(&code), "{code}: which app answers with it?");
    }
}

/// Everything in `samples/` is made by a test or is a note, and nothing a
/// test makes is missing.
#[test]
fn every_file_is_known() {
    let mut known: BTreeSet<PathBuf> = [".gitattributes", "README.md"].map(PathBuf::from).into();
    for app in APPS {
        known.insert(Path::new(app.name).join("README.md"));
        let made = Folder::of(app);
        known.extend(made.files().keys().map(|f| Path::new(app.name).join(f)));
    }
    let mut kept = BTreeSet::new();
    let mut dirs = vec![samples()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                kept.insert(path.strip_prefix(samples()).unwrap().to_owned());
            }
        }
    }
    let strays: Vec<_> = kept.difference(&known).collect();
    assert!(strays.is_empty(), "no test makes these: {strays:?}");
    // While they are being written, some are not there yet.
    if std::env::var_os("KURI_PUB_BLESS").is_none() {
        let missing: Vec<_> = known.difference(&kept).collect();
        assert!(missing.is_empty(), "bless these: {missing:?}");
    }
}

/// The names of the fields in `value`, those of a map whose keys are the
/// publisher's or a depot's own left out.
fn fields(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|v| fields(v, found)),
        Value::Map(entries) => {
            for (key, value) in entries {
                let key = key.as_text().unwrap();
                found.insert(key.to_owned());
                match (key, value) {
                    ("meta", _) => {}
                    ("channels", Value::Map(named)) => {
                        named.iter().for_each(|(_, v)| fields(v, found));
                    }
                    _ => fields(value, found),
                }
            }
        }
        _ => {}
    }
}

/// A stranger finds every method and every field of a sample in the app's
/// document or in the note beside the samples, and in the note the methods
/// that answer nothing. The note names no sample that is not there.
#[test]
fn every_name_in_a_sample_is_in_the_documents() {
    for app in APPS {
        let note = samples().join(app.name).join("README.md");
        let note = std::fs::read_to_string(&note).unwrap_or_else(|e| {
            panic!("{}: {e}", note.display());
        });
        let words = |text: &str| -> BTreeSet<String> {
            let apart = |c: char| !(c.is_ascii_alphanumeric() || c == '_');
            text.split(apart).map(str::to_owned).collect()
        };
        let documents = words(&(app.document.to_owned() + &note));
        let mut names: BTreeSet<String> = app.methods.iter().map(|m| m.name.to_owned()).collect();
        let folder = Folder::of(app);
        for (file, bytes) in folder.files() {
            // A fault is Kuri Link's, and the note above the folders says
            // what is in one.
            let own = !file.starts_with("later.") && of_method(file).is_some();
            if own && file.ends_with(".cbor") {
                fields(&cbor::decode(bytes).unwrap(), &mut names);
            }
        }
        let missing: Vec<_> = names.difference(&documents).collect();
        assert!(
            missing.is_empty(),
            "{}: {missing:?} in no document",
            app.name
        );
        let is_sample = |s: &&str| s.ends_with(".cbor") || s.ends_with(".bin");
        for file in note.split('`').skip(1).step_by(2).filter(is_sample) {
            assert!(
                folder.files().contains_key(file),
                "{}: the note speaks of {file}, which is not there",
                app.name
            );
        }
        for method in app.no_reply {
            assert!(
                note.contains(&format!("`{method}`")),
                "{}: {method}",
                app.name
            );
        }
    }
}
