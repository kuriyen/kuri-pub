//! The drive in a home that has a library, by the real programs:
//! `kuri-pub-setup`, Kuri Link's gateway and `kuri-pub-drive`. The household's
//! log is a stand-in, and so is the library, whose own server is no program of
//! ours: it says which folders it has, and takes another.
//!
//! `KURI_LINK_GATEWAY` names the gateway's program (`tests/gateway.rs`).
//! `kuri-pub-drive` is another crate's: it is taken from beside setup's own
//! program, or from where `KURI_PUB_DRIVE` says. So is `kuri-pub-files`, which
//! runs the drive in the second test, and `KURI_PUB_FILES`.
//!
//! ```text
//! cargo build -p kuri-pub-drive -p kuri-pub-files
//! KURI_LINK_GATEWAY=…/kuri-link-gateway cargo test -p kuri-pub-setup --test drive -- --ignored
//! ```

#![cfg(target_os = "linux")]

mod dot;
mod programs;

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Service, Value, from_value, to_value};
use kuri_pub::drive::{self, Place, PlaceRule};
use kuri_pub::library::{self, AddLibraryArgs, LibraryFolders};
use kuri_pub::setup::{self, Household, Issued, Made, ServiceItem};
use kuri_pub_setup::gateway::{self, Control, Socket};
use serde::de::DeserializeOwned;
use serde_json::json;

use dot::Served;
use programs::{Phone, Program, Setup, append, behind, soon};

/// The library: by name, the folder of each.
#[derive(Clone, Default)]
struct Library(Arc<Mutex<BTreeMap<String, String>>>);

impl Service for Library {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        args: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            let setups = caller.service().is_some_and(|s| s.as_str() == "setup");
            assert!(setups, "{method} is setup's alone");
            let mut libraries = self.0.lock().unwrap();
            let one = |(name, folder): (&String, &String)| LibraryFolders {
                id: 1,
                name: name.clone(),
                folders: vec![folder.clone()],
                elsewhere: Vec::new(),
            };
            match method.as_str() {
                library::FOLDERS => to_value(&libraries.iter().map(one).collect::<Vec<_>>()),
                library::ADD_LIBRARY => {
                    let AddLibraryArgs { name, folder } = from_value(args)?;
                    let made = one((&name, &folder));
                    libraries.insert(name, folder);
                    to_value(&made)
                }
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }
}

/// The drive's program with its state in `dir`, over the folder `files`. It is
/// paired as its documents say, with a ticket left in its state.
async fn the_drive(gateway: &Socket, dir: &Path, files: &Path) -> Program {
    let program = std::env::var_os("KURI_PUB_DRIVE").map(PathBuf::from);
    let beside = Path::new(env!("CARGO_BIN_EXE_kuri-pub-setup")).with_file_name("kuri-pub-drive");
    let program = program.unwrap_or(beside);
    assert!(program.exists(), "build kuri-pub-drive first");
    if !dir.exists() {
        DirBuilder::new().mode(0o700).create(dir).unwrap();
        let ticket = gateway::issue_back_end(gateway).await.unwrap();
        fs::write(dir.join("gateway.ticket"), ticket.to_string()).unwrap();
    }
    let config = dir.with_extension("toml");
    let text = format!("state = {dir:?}\nroots = [{files:?}]\n");
    fs::write(&config, text).unwrap();
    let mut command = Command::new(program);
    let said = append(&dir.with_extension("said"));
    command.arg(config).stdin(Stdio::null()).stderr(said);
    Program::start(&mut command)
}

/// What the drive answers `phone`; a refusal is `<code>: <detail>`.
async fn drive<R: DeserializeOwned>(
    phone: &Phone,
    method: &str,
    args: serde_json::Value,
) -> Result<R, String> {
    let drive = phone.app(drive::APP).await?;
    let answer = drive.call_typed(method, &args).await;
    answer.map_err(|e| e.to_string())
}

fn item(setup: &Setup, service: &str) -> ServiceItem {
    let household: Household = setup.ask(setup::HOUSEHOLD, json!({})).unwrap();
    let mut services = household.services.into_iter();
    services.find(|item| item.service == service).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY, and kuri-pub-drive"]
async fn no_place_of_the_drive_meets_a_folder_of_the_librarys() {
    let whole = tokio::time::timeout(Duration::from_secs(300), books_and_photos());
    whole.await.expect("within five minutes");
}

/// The folders of a home, in `scratch`.
fn folders(scratch: &Path) -> PathBuf {
    let files = scratch.join("files");
    for dir in ["books/comics", "books/novels", "photos"] {
        fs::create_dir_all(files.join(dir)).unwrap();
    }
    files
}

/// Has `setup` run, with ana an owner and her phone paired.
async fn begun(setup: &mut Setup) -> Phone {
    setup.start();
    soon("setup answers on its machine", async || {
        setup.ask::<Household>(setup::HOUSEHOLD, json!({})).is_ok()
    })
    .await;
    let ana = json!({"person": "ana", "minor": false, "owner": true});
    let _: Made = setup.ask(setup::ADD_PERSON, ana).unwrap();
    let args = json!({"person": "ana", "role": "app"});
    let issued: Issued = setup.ask(setup::PAIR, args).unwrap();
    let mut phone = Phone::new().await;
    phone.redeem(&issued).await;
    soon("ana's phone reaches setup", async || {
        let household = phone.asks::<Household>(setup::HOUSEHOLD, json!({}));
        household.await.is_ok()
    })
    .await;
    phone
}

async fn books_and_photos() {
    let scratch = tempfile::tempdir().unwrap();
    let files = folders(scratch.path());
    let at = |dir: &str| files.join(dir).to_str().unwrap().to_owned();
    let dir = scratch.path().join("gateway");
    let _gateway = programs::gateway(&dir);
    let control = Socket::of(&dir);
    let _log = behind(&control, "dot", Served::default()).await;
    let books = Library::default();
    let comics = ("Comics".to_owned(), at("books/comics"));
    books.0.lock().unwrap().extend([comics]);
    let _library = behind(&control, library::APP, books.clone()).await;
    let mut setup = Setup::of(scratch.path(), &dir, "");
    let phone = begun(&mut setup).await;
    phone
        .make(setup::ADD_SERVICE, json!({"service": "library"}))
        .await;

    // Added before it runs, no one is let in, and why is said.
    let service = json!({"service": "drive"});
    let made: Made = phone.ask(setup::ADD_SERVICE, service).await;
    assert!(!made.done);
    let waits = item(&setup, "drive");
    assert!(waits.added && !waits.runs, "{waits:?}");
    assert!(waits.why.unwrap().starts_with("the drive: "));
    let refused = drive::<Vec<Place>>(&phone, drive::PLACES, json!({})).await;
    assert!(refused.is_err());

    let state = scratch.path().join("drive");
    let running = the_drive(&control, &state, &files).await;
    soon("the drive was told", async || item(&setup, "drive").runs).await;
    soon("ana's phone uses it", async || {
        let places = drive::<Vec<Place>>(&phone, drive::PLACES, json!({})).await;
        places.is_ok_and(|places| places.is_empty())
    })
    .await;

    // What the library had before the drive came is kept out.
    let share = async |name: &str, dir: &str| {
        let root = files.to_str().unwrap();
        let args = json!({"root": root, "dir": dir, "name": name});
        drive::<PlaceRule>(&phone, drive::ADD_PLACE, args).await
    };
    let refused = share("Books", "books").await.unwrap_err();
    assert!(refused.contains("not_apart"), "{refused}");
    share("Photos", "photos").await.unwrap();

    // What the drive shares is no library's, and a new one's is kept out.
    let new = |name: &str, dir: &str| json!({"name": name, "folder": at(dir)});
    let refused = phone
        .asks::<LibraryFolders>(setup::ADD_LIBRARY, new("Pictures", "photos"))
        .await
        .unwrap_err();
    assert!(refused.contains("not_apart"), "{refused}");
    assert!(refused.contains("as \"Photos\""), "{refused}");
    let made: LibraryFolders = phone
        .ask(setup::ADD_LIBRARY, new("Novels", "books/novels"))
        .await;
    assert_eq!(made.folders, [at("books/novels")]);
    let has: Vec<String> = books.0.lock().unwrap().keys().cloned().collect();
    assert_eq!(has, ["Comics", "Novels"]);
    let refused = share("Novels", "books/novels").await.unwrap_err();
    assert!(refused.contains("not_apart"), "{refused}");

    // Started again, with setup away, it keeps what it was told.
    setup.stop();
    drop(running);
    let _running = the_drive(&control, &state, &files).await;
    soon("ana's phone uses it again", async || {
        let places = drive::<Vec<Place>>(&phone, drive::PLACES, json!({})).await;
        places.is_ok_and(|places| places.len() == 1)
    })
    .await;
    let refused = share("Comics", "books/comics").await.unwrap_err();
    assert!(refused.contains("not_apart"), "{refused}");
}

/// The program where the files are, with its state, its file and itself in
/// `dir`, as it is installed. It runs the drive, over the folder `files`.
async fn where_the_files_are(gateway: &Socket, dir: &Path, files: &Path) -> Program {
    let program = std::env::var_os("KURI_PUB_FILES").map(PathBuf::from);
    let beside = Path::new(env!("CARGO_BIN_EXE_kuri-pub-setup")).with_file_name("kuri-pub-files");
    let program = program.unwrap_or(beside);
    assert!(program.exists(), "build kuri-pub-files first");
    let mut own = DirBuilder::new();
    own.recursive(true).mode(0o700);
    own.create(dir.join("state/own")).unwrap();
    // On the disk of the folders, or the drive could not tell them apart.
    let installed = dir.join("kuri-pub-files");
    fs::copy(program, &installed).unwrap();
    let state = dir.join("state");
    let text = format!("state = {state:?}\n[drive]\nroots = [{files:?}]\n");
    let config = dir.join("files.toml");
    fs::write(&config, text).unwrap();
    let ticket = gateway::issue_back_end(gateway).await.unwrap();
    fs::write(state.join("own/gateway.ticket"), ticket.to_string()).unwrap();
    let mut command = Command::new(installed);
    let said = append(&dir.join("said"));
    command.arg(config).stdin(Stdio::null()).stderr(said);
    Program::start(&mut command)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Kuri Link's gateway program, named by KURI_LINK_GATEWAY, and kuri-pub-files"]
async fn the_drive_runs_where_the_files_are() {
    let whole = tokio::time::timeout(Duration::from_secs(300), added_in_the_app());
    whole.await.expect("within five minutes");
}

async fn added_in_the_app() {
    let scratch = tempfile::tempdir().unwrap();
    let files = folders(scratch.path());
    let at = |dir: &str| files.join(dir).to_str().unwrap().to_owned();
    let dir = scratch.path().join("gateway");
    let _gateway = programs::gateway(&dir);
    let control = Socket::of(&dir);
    let _log = behind(&control, "dot", Served::default()).await;
    let books = Library::default();
    let comics = ("Comics".to_owned(), at("books/comics"));
    books.0.lock().unwrap().extend([comics]);
    let _library = behind(&control, library::APP, books).await;
    // In a root, which is no place's to share.
    let _there = where_the_files_are(&control, &files.join("pub"), &files).await;
    let mut setup = Setup::of(scratch.path(), &dir, "files = [\"drive\"]");
    let phone = begun(&mut setup).await;
    soon("the program there is behind the gateway", async || {
        let status = control.ask(&gateway::Command::new("status")).await;
        status.is_ok_and(|status| status.contains("  pub-files served by "))
    })
    .await;
    let library = json!({"service": "library"});
    phone.make(setup::ADD_SERVICE, library).await;

    // An owner adds it, and that is all there is to do for it.
    let service = json!({"service": "drive"});
    phone.make(setup::ADD_SERVICE, service.clone()).await;
    let runs = item(&setup, "drive");
    assert!(runs.added && runs.runs, "{runs:?}");
    let uses = async |places: usize| {
        let shown = drive::<Vec<Place>>(&phone, drive::PLACES, json!({})).await;
        shown.is_ok_and(|shown| shown.len() == places)
    };
    soon("ana's phone uses it", async || uses(0).await).await;
    let share = async |name: &str, dir: &str| {
        let root = files.to_str().unwrap();
        let args = json!({"root": root, "dir": dir, "name": name});
        drive::<PlaceRule>(&phone, drive::ADD_PLACE, args).await
    };
    for (name, dir) in [("Books", "books"), ("State", "pub/state")] {
        let refused = share(name, dir).await.unwrap_err();
        assert!(refused.contains("not_apart"), "{name}: {refused}");
    }
    share("Photos", "photos").await.unwrap();

    // Removed, no one has it; added again, it is as it was left, and knows the
    // library's folders before anyone uses it.
    phone.make(setup::REMOVE_SERVICE, service.clone()).await;
    assert!(!uses(1).await && !item(&setup, "drive").added);
    phone.make(setup::ADD_SERVICE, service).await;
    soon("ana's phone uses it again", async || uses(1).await).await;
    let refused = share("Comics", "books/comics").await.unwrap_err();
    assert!(refused.contains("not_apart"), "{refused}");
}
