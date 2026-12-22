//! The drive's own program behind Kuri Link's own gateway, as in a home: from
//! a fresh drive to a folder the household shares, through what each person's
//! device and setup are answered.
//!
//! The gateway's program is no dependency, so this runs only where one is
//! named:
//!
//! ```text
//! KURI_LINK_GATEWAY=/path/to/kuri-link-gateway \
//!     cargo test -p kuri-pub-drive --test gateway -- --ignored
//! ```

mod home;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use home::{answered, code, place};
use kuri_link::{CallError, Client, Node, Relays, Ticket};
use kuri_pub::drive::{
    self, AddPlaceArgs, BrowseArgs, ChangePlaceArgs, Entry, EntryPage, FolderPage, Group,
    LibraryFoldersArgs, ListArgs, Place, PlaceRule, PutArgs, RemovePlaceArgs,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A running program, killed when it is dropped.
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Home {
    root: PathBuf,
    _gateway: Program,
}

impl Home {
    /// A home's folders, and its gateway in one of them.
    fn new(root: &Path) -> Home {
        for dir in ["files/family", "files/photos", "files/books/kids"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let mut gateway = Command::new(program())
            .arg("--dir")
            .arg(root.join("g"))
            .args(["--bind", "127.0.0.1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the gateway starts");
        let mut line = String::new();
        BufReader::new(gateway.stdout.take().unwrap())
            .read_line(&mut line)
            .expect("the gateway says it serves");
        Home {
            root: root.to_owned(),
            _gateway: Program(gateway),
        }
    }

    /// The path of `dir` among the files.
    fn at(&self, dir: &str) -> String {
        self.root.join("files").join(dir).display().to_string()
    }

    /// What the gateway answers the command `words`.
    fn gateway(&self, words: &str) -> String {
        let done = Command::new(program())
            .arg("--dir")
            .arg(self.root.join("g"))
            .args(words.split(' '))
            .output()
            .unwrap();
        let said = String::from_utf8(done.stderr).unwrap();
        assert!(done.status.success(), "{words}: {said}");
        String::from_utf8(done.stdout).unwrap()
    }

    /// The drive's program, once it is registered with the gateway, and all it
    /// said until then.
    fn drive(&self) -> (Program, String) {
        let config = self.root.join("drive.toml");
        let state = self.root.join("d");
        let text = format!(
            "state = {state:?}\nroots = [{:?}]\n",
            self.root.join("files")
        );
        std::fs::write(&config, text).unwrap();
        let mut drive = Command::new(env!("CARGO_BIN_EXE_kuri-pub-drive"))
            .arg(&config)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(drive.stderr.take().unwrap()).lines();
        let mut said = String::new();
        let drive = Program(drive);
        while !said.contains("registered with the gateway:") {
            let line = lines.next().unwrap_or_else(|| panic!("it ended: {said}"));
            said.push_str(&line.unwrap());
            said.push('\n');
        }
        // Read to its end, or a full pipe would stop it.
        std::thread::spawn(move || lines.for_each(drop));
        (drive, said)
    }

    /// A device, or a service, paired by the command `words`, and its way to
    /// the drive.
    async fn paired(&self, words: &str) -> Device {
        let ticket: Ticket = self.gateway(words).trim().parse().unwrap();
        let node = Node::builder().relays(Relays::None).bind().await.unwrap();
        let home = node.pair(&ticket).await.unwrap();
        let client = node.connect(home, drive::APP).await.unwrap();
        Device {
            client,
            _node: node,
        }
    }

    async fn device(&self, person: &str, role: &str) -> Device {
        self.paired(&format!(
            "pair phone --app pub-drive --role {role} --person {person}"
        ))
        .await
    }
}

fn program() -> std::ffi::OsString {
    std::env::var_os("KURI_LINK_GATEWAY").expect("KURI_LINK_GATEWAY is set")
}

struct Device {
    client: Client,
    _node: Node,
}

impl Device {
    async fn ask<T: DeserializeOwned>(
        &self,
        method: &str,
        args: impl Serialize,
    ) -> Result<T, String> {
        match self.client.call_typed(method, &args).await {
            Ok(value) => Ok(value),
            Err(CallError::Fault(fault)) => Err(fault.message),
            Err(e) => panic!("{method}: {e}"),
        }
    }

    async fn places(&self) -> Vec<String> {
        let places: Vec<Place> = self.ask(drive::PLACES, ()).await.unwrap();
        places.into_iter().map(|p| p.name).collect()
    }

    async fn list(&self, place: &str) -> Result<Vec<String>, String> {
        let args = ListArgs {
            place: place.into(),
            dir: String::new(),
            after: None,
            limit: None,
        };
        let page: EntryPage = self.ask(drive::LIST, args).await?;
        Ok(page.items.into_iter().map(|e| e.name).collect())
    }

    async fn put(&self, place: &str, path: &str, bytes: &[u8]) -> Result<Entry, String> {
        let args = PutArgs {
            place: place.into(),
            path: path.into(),
            size: bytes.len() as u64,
            replace: None,
        };
        let args = kuri_link::to_value(&args).unwrap();
        let mut io = match self.client.open(drive::PUT, args).await {
            Ok(io) => io,
            Err(CallError::Fault(fault)) => return Err(fault.message),
            Err(e) => panic!("put: {e}"),
        };
        io.send.write_all(bytes).await.unwrap();
        io.send.shutdown().await.unwrap();
        let mut got = Vec::new();
        io.recv.read_to_end(&mut got).await.unwrap();
        answered(&got)
    }

    async fn add(&self, home: &Home, name: &str, dir: &str) -> Result<PlaceRule, String> {
        let args = AddPlaceArgs {
            root: home.root.join("files").display().to_string(),
            ..place(name, dir)
        };
        self.ask(drive::ADD_PLACE, args).await
    }

    async fn all(&self) -> Vec<PlaceRule> {
        self.ask(drive::ALL_PLACES, ()).await.unwrap()
    }

    async fn library(&self, folders: Vec<String>) -> Result<(), String> {
        let args = LibraryFoldersArgs { folders };
        self.ask(drive::LIBRARY_FOLDERS, args).await
    }
}

fn refused<T: std::fmt::Debug>(done: Result<T, String>, with: &str) {
    let e = done.unwrap_err();
    assert_eq!(code(&e), with, "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Kuri Link's gateway program, in KURI_LINK_GATEWAY"]
async fn a_home_goes_from_a_fresh_drive_to_a_folder_it_shares() {
    let all = everything();
    let done = tokio::time::timeout(Duration::from_secs(300), all).await;
    done.expect("it is done within its time");
}

async fn everything() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::new(dir.path());

    // The drive is paired as its docs say, with a ticket left in its state.
    std::fs::create_dir(home.root.join("d")).unwrap();
    std::fs::set_permissions(
        home.root.join("d"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(home.root.join("d/gateway.ticket"))
        .unwrap()
        .write_all(home.gateway("pair back-end").as_bytes())
        .unwrap();
    let (drive, said) = home.drive();
    assert!(said.contains("no one is answered yet"), "{said}");

    home.gateway("pair phone --nothing --person di --owner");
    home.gateway("pair phone --nothing --person ana --adult");
    let di = home.device("di", "app").await;
    let di_page = home.device("di", "page").await;
    let ana = home.device("ana", "app").await;
    let bo = home.device("bo", "app").await;
    let setup = home.paired("pair service setup --app pub-drive").await;

    // Nothing for anyone until setup has said which folders are the
    // library's. There is no library yet.
    refused(di.ask::<Vec<Place>>(drive::PLACES, ()).await, "not_ready");
    setup.library(Vec::new()).await.unwrap();
    assert!(di.places().await.is_empty());

    // An owner's device picks a folder under a root, and makes it a place.
    let look = BrowseArgs {
        root: home.root.join("files").display().to_string(),
        dir: String::new(),
        after: None,
        limit: None,
    };
    let page: FolderPage = di.ask(drive::BROWSE, look.clone()).await.unwrap();
    let names: Vec<&str> = page.items.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["books", "family", "photos"]);
    assert!(page.items.iter().all(|f| f.free));
    for other in [&di_page, &ana, &bo] {
        let e = other.ask::<FolderPage>(drive::BROWSE, look.clone()).await;
        refused(e, "read_only");
        refused(other.add(&home, "Mine", "photos").await, "read_only");
    }
    let family = di.add(&home, "Family", "family").await.unwrap();
    assert_eq!(di_page.places().await, ["Family"]);
    assert!(
        ana.places().await.is_empty(),
        "it is the owners' until then"
    );

    // Opened to the household: everyone reads, adults change.
    let open = ChangePlaceArgs {
        place: family.place.clone(),
        tag: family.tag,
        name: None,
        kind: None,
        read: Some(Group::Everyone.into()),
        write: Some(Group::Adults.into()),
    };
    let family: PlaceRule = di.ask(drive::CHANGE_PLACE, open).await.unwrap();
    let id = &family.place;
    let film = vec![7; 3 << 20];
    assert_eq!(ana.put(id, "film.mkv", &film).await.unwrap().size, 3 << 20);
    assert_eq!(ana.list(id).await.unwrap(), ["film.mkv"]);
    assert_eq!(std::fs::read(home.at("family/film.mkv")).unwrap(), film);

    // A minor sees what they may: this one to read, and not one of adults.
    let photos = di.add(&home, "Photos", "photos").await.unwrap();
    let adults = ChangePlaceArgs {
        place: photos.place.clone(),
        tag: photos.tag,
        name: None,
        kind: None,
        read: Some(Group::Adults.into()),
        write: None,
    };
    let photos: PlaceRule = di.ask(drive::CHANGE_PLACE, adults).await.unwrap();
    assert_eq!(ana.places().await, ["Family", "Photos"]);
    assert_eq!(bo.places().await, ["Family"]);
    assert_eq!(bo.list(id).await.unwrap(), ["film.mkv"]);
    refused(bo.put(id, "his.txt", b"x").await, "read_only");
    refused(bo.list(&photos.place).await, "not_found");

    // A folder is the library's or a place, whichever is said first.
    refused(setup.library(vec![home.at("family")]).await, "not_apart");
    setup.library(vec![home.at("books")]).await.unwrap();
    refused(di.add(&home, "Books", "books").await, "not_apart");
    refused(di.add(&home, "Kids", "books/kids").await, "not_apart");
    refused(di.library(Vec::new()).await, "read_only");
    let page: FolderPage = di.ask(drive::BROWSE, look).await.unwrap();
    assert!(page.items.iter().all(|f| f.name != "books"));

    killed_while_it_changes(&home, drive, &di).await;

    // What was there is there, and whoever is forgotten is not let in.
    let (_drive, _) = home.drive();
    let di = home.device("di", "app").await;
    let now = di.all().await;
    let family = now.iter().find(|p| p.place == *id).unwrap().clone();
    assert_eq!(ana_again(&home).await.list(id).await.unwrap(), ["film.mkv"]);
    let only = ChangePlaceArgs {
        place: id.clone(),
        tag: family.tag,
        name: None,
        kind: None,
        read: Some(home::who(Group::Owners, &["ana"])),
        write: Some(Group::Owners.into()),
    };
    di.ask::<PlaceRule>(drive::CHANGE_PLACE, only)
        .await
        .unwrap();
    let ana = ana_again(&home).await;
    assert_eq!(ana.list(id).await.unwrap(), ["film.mkv"]);
    let setup = home.paired("pair service setup --app pub-drive").await;
    let gone = ForgetArgs {
        person: "ana".into(),
        number: 1,
    };
    setup.ask::<()>(FORGET, gone).await.unwrap();
    refused(ana.list(id).await, "not_found");
    assert!(Path::new(&home.at("family/film.mkv")).exists());
}

/// Another of ana's devices.
async fn ana_again(home: &Home) -> Device {
    home.device("ana", "app").await
}

/// Kills the drive with SIGKILL while an owner adds and removes a place, over
/// and over: it comes back with the list as it was before the change it was
/// at, or after it.
async fn killed_while_it_changes(home: &Home, drive: Program, di: &Device) {
    let mut drive = Some(drive);
    let mut again = None;
    std::fs::create_dir(home.at("new")).unwrap();
    for round in 0..8u64 {
        let di = again.as_ref().unwrap_or(di);
        let had = di.all().await;
        let running = drive.take().unwrap();
        let killer = tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(3 + round * 7));
            // Dropped, it is killed.
            drop(running);
        });
        // The last list it answered, and the one it was asked to make.
        let (mut before, mut n) = (had, 0);
        let after = loop {
            n += 1;
            let new = before.iter().find(|p| p.dir == "new").cloned();
            let asked = async {
                match &new {
                    None => {
                        let args = AddPlaceArgs {
                            root: home.root.join("files").display().to_string(),
                            ..place(&format!("New {round} {n}"), "new")
                        };
                        let args = kuri_link::to_value(&args).unwrap();
                        let added = di.client.call(drive::ADD_PLACE, args).await.ok()?;
                        let mut now = before.clone();
                        now.push(kuri_link::from_value(added).unwrap());
                        Some(now)
                    }
                    Some(new) => {
                        let args = RemovePlaceArgs {
                            place: new.place.clone(),
                            tag: new.tag.clone(),
                        };
                        let args = kuri_link::to_value(&args).unwrap();
                        di.client.call(drive::REMOVE_PLACE, args).await.ok()?;
                        Some(before.iter().filter(|p| p.dir != "new").cloned().collect())
                    }
                }
            };
            // Of a change that is not answered, what it would have made.
            let after: Vec<PlaceRule> = match &new {
                None => {
                    let mut now = before.clone();
                    now.push(PlaceRule {
                        name: format!("New {round} {n}"),
                        ..before[0].clone()
                    });
                    now
                }
                Some(_) => before.iter().filter(|p| p.dir != "new").cloned().collect(),
            };
            match tokio::time::timeout(Duration::from_secs(5), asked).await {
                Ok(Some(now)) => before = now,
                // Killed: no answer, or none in time.
                Ok(None) | Err(_) => break after,
            }
        };
        killer.await.unwrap();

        let (started, said) = home.drive();
        assert!(!said.contains("closed"), "{said}");
        drive = Some(started);
        let next = home.device("di", "app").await;
        let names = |places: &[PlaceRule]| -> Vec<String> {
            places.iter().map(|p| p.name.clone()).collect()
        };
        let now = next.all().await;
        let now = names(&now);
        assert!(
            now == names(&before) || now == names(&after),
            "round {round}: {:?}, then {now:?}",
            names(&before)
        );
        again = Some(next);
    }
}
