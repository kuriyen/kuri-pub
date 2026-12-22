//! A home to try the drive in: its folders, its owner, and the devices and
//! the service that ask.

// Each test program takes what it needs of this.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use kuri_link::{AppError, Caller, Duplex, NodeKey, Origin, Service, Value};
use kuri_pub::drive::{
    self, AddPlaceArgs, ChangePlaceArgs, Group, PlaceKind, PlaceRule, PutResult, RemovePlaceArgs,
    Who,
};
use kuri_pub_drive::config::Config;
use kuri_pub_drive::service::Drive;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinHandle;

/// A caller of whom the gateway says `claims`.
pub fn claiming(claims: &[(&str, Value)]) -> Caller {
    Caller {
        origin: Origin::Peer(NodeKey::generate().public()),
        claims: Value::Map(
            claims
                .iter()
                .map(|(k, v)| (Value::Text((*k).into()), v.clone()))
                .collect(),
        ),
    }
}

/// `person`'s device, as the gateway says it: whether they are of the
/// household, and whether they are under age.
pub fn device(person: &str, household: bool, minor: bool) -> Caller {
    claiming(&[
        ("person", Value::Text(person.into())),
        ("role", Value::Text("app".into())),
        ("household", Value::Bool(household)),
        ("minor", Value::Bool(minor)),
        ("owner", Value::Bool(false)),
    ])
}

/// A caller the gateway says is `person`'s, or no one's. In this household
/// ana is the adult; everyone else is under age.
pub fn caller(person: Option<&str>) -> Caller {
    match person {
        Some(name) => device(name, true, name != "ana"),
        None => claiming(&[("role", Value::Text("preview".into()))]),
    }
}

/// A device of di's, the home's owner, paired as `role`.
pub fn di(role: &str) -> Caller {
    claiming(&[
        ("person", Value::Text("di".into())),
        ("role", Value::Text(role.into())),
        ("household", Value::Bool(true)),
        ("minor", Value::Bool(false)),
        ("owner", Value::Bool(true)),
    ])
}

/// The home's setup, or another service.
pub fn service(name: &str) -> Caller {
    claiming(&[
        ("service", Value::Text(name.into())),
        ("role", Value::Text("service".into())),
    ])
}

pub fn who(group: Group, persons: &[&str]) -> Who {
    Who {
        group,
        persons: persons.iter().map(|p| (*p).to_owned()).collect(),
    }
}

pub struct Setup {
    pub drive: Arc<Drive>,
    pub root: tempfile::TempDir,
    /// Each place's id, by its name: the tests name a place by its name, and
    /// the drive by its id.
    pub ids: BTreeMap<String, String>,
}

/// The config of a drive whose one root is `root`, and whose state is the
/// folder `state` there. If `library`, it says itself that the library's
/// folder is `books`.
pub fn config(root: &Path, state: &str, library: bool) -> Config {
    let r = root.display();
    let library = if library {
        format!("library = [\"{r}/books\"]\n")
    } else {
        String::new()
    };
    Config::parse(&format!(
        "state = \"{r}/{state}\"\nroots = [\"{r}\"]\nmax_file_gib = 1\n{library}"
    ))
    .unwrap()
}

/// A home's folders, and a drive in it that has no place yet.
pub fn fresh(library: bool) -> Setup {
    let root = tempfile::tempdir().unwrap();
    for dir in ["home", "family", "films", "books/kids"] {
        std::fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    std::fs::write(root.path().join("films/film.mkv"), b"0123456789").unwrap();
    std::fs::write(root.path().join("books/kids/book.pdf"), b"a book").unwrap();
    Setup {
        drive: Arc::new(Drive::new(config(root.path(), "state", library)).unwrap()),
        root,
        ids: BTreeMap::new(),
    }
}

/// A drive with each person's own folder, a family folder everyone reads
/// and ana and bo change, and films only adults read.
pub async fn setup() -> Setup {
    let mut s = fresh(true);
    let mine = AddPlaceArgs {
        each: true,
        read: Some(Group::Everyone.into()),
        write: Some(Group::Everyone.into()),
        ..place("Mine", "home")
    };
    let family = AddPlaceArgs {
        read: Some(Group::Everyone.into()),
        write: Some(who(Group::Owners, &["ana", "bo"])),
        ..place("Family", "family")
    };
    let films = AddPlaceArgs {
        kind: Some(PlaceKind::Video),
        read: Some(Group::Adults.into()),
        write: Some(Group::Nobody.into()),
        ..place("Films", "films")
    };
    for args in [mine, family, films] {
        s.add(args).await.unwrap();
    }
    s
}

/// What adds a place of the folder `dir`, of the home's one root.
pub fn place(name: &str, dir: &str) -> AddPlaceArgs {
    AddPlaceArgs {
        root: String::new(),
        dir: dir.into(),
        name: name.into(),
        kind: None,
        each: false,
        read: None,
        write: None,
    }
}

impl Setup {
    /// The home's one root.
    pub fn at(&self) -> String {
        self.root.path().display().to_string()
    }

    /// The path of `dir`, in the root; empty for the root itself.
    pub fn path(&self, dir: &str) -> String {
        if dir.is_empty() {
            return self.at();
        }
        format!("{}/{dir}", self.at())
    }

    /// Adds a place as the home's owner, in the home's root if none is said.
    pub async fn add(&mut self, mut args: AddPlaceArgs) -> Result<PlaceRule, String> {
        if args.root.is_empty() {
            args.root = self.at();
        }
        let added: PlaceRule = call_as(self, di("app"), drive::ADD_PLACE, args).await?;
        self.ids.insert(added.name.clone(), added.place.clone());
        Ok(added)
    }

    /// The place `name`, as its owner sees it now.
    pub async fn rule(&self, name: &str) -> PlaceRule {
        let all: Vec<PlaceRule> = call_as(self, di("app"), drive::ALL_PLACES, ())
            .await
            .unwrap();
        let found = all.into_iter().find(|p| p.name == name);
        found.unwrap_or_else(|| panic!("no place {name}"))
    }

    /// The drive stopped and started again.
    pub fn again(self, library: bool) -> Setup {
        let Setup { drive, root, ids } = self;
        assert_eq!(Arc::strong_count(&drive), 1, "something runs still");
        drop(drive);
        Setup {
            drive: Arc::new(Drive::new(config(root.path(), "state", library)).unwrap()),
            root,
            ids,
        }
    }

    /// `args`, a place's name in them turned into its id.
    pub fn by_id(&self, args: impl Serialize) -> Value {
        let mut args = kuri_link::to_value(&args).unwrap();
        if let Value::Map(entries) = &mut args {
            for (key, value) in entries {
                if let (Value::Text(key), Value::Text(name)) = (&key, &*value)
                    && key == "place"
                    && let Some(id) = self.ids.get(name)
                {
                    *value = Value::Text(id.clone());
                }
            }
        }
        args
    }
}

/// Waits for `f`, and no longer than anything here takes: a fault that would
/// hold a test up for ever fails it instead.
pub async fn within<T>(f: impl Future<Output = T>) -> T {
    let limit = std::time::Duration::from_secs(60);
    tokio::time::timeout(limit, f).await.expect("it ends")
}

pub async fn call<T: DeserializeOwned>(
    s: &Setup,
    who: Option<&str>,
    method: &str,
    args: impl Serialize,
) -> Result<T, String> {
    call_as(s, caller(who), method, args).await
}

pub async fn call_as<T: DeserializeOwned>(
    s: &Setup,
    who: Caller,
    method: &str,
    args: impl Serialize,
) -> Result<T, String> {
    let asked = s.drive.clone().call(who, method.into(), s.by_id(args));
    match within(asked).await {
        Ok(value) => Ok(kuri_link::from_value(value).unwrap()),
        Err(AppError::Failed(detail)) => Err(detail),
        Err(e) => panic!("{method}: {e}"),
    }
}

/// A stream to the drive that is under way.
pub struct Stream {
    pub from: Box<dyn AsyncRead + Send + Unpin>,
    pub to: Box<dyn AsyncWrite + Send + Unpin>,
    pub server: JoinHandle<()>,
}

impl Stream {
    /// All that comes back from now on, and the end of it.
    pub async fn rest(mut self) -> Vec<u8> {
        within(async {
            let mut got = Vec::new();
            self.from.read_to_end(&mut got).await.unwrap();
            self.server.await.unwrap();
            got
        })
        .await
    }
}

/// Opens a stream, through which little fits at once, so that one side
/// waits for the other.
pub async fn start(
    s: &Setup,
    who: Caller,
    method: &str,
    args: impl Serialize,
) -> Result<Stream, String> {
    let asked = (s.drive.clone()).accept_open(who, method.into(), s.by_id(args));
    let run = match within(asked).await {
        Ok(run) => run,
        Err(AppError::Failed(detail)) => return Err(detail),
        Err(e) => panic!("{method}: {e}"),
    };
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (recv, send) = tokio::io::split(ours);
    let (from, to) = tokio::io::split(theirs);
    let server = tokio::spawn(run(Duplex {
        send: Box::new(send),
        recv: Box::new(recv),
    }));
    Ok(Stream {
        from: Box::new(from),
        to: Box::new(to),
        server,
    })
}

/// Opens a stream, writes `send` and closes our side, and reads all that
/// comes back.
pub async fn open(
    s: &Setup,
    who: Option<&str>,
    method: &str,
    args: impl Serialize,
    send: &[u8],
) -> Result<Vec<u8>, String> {
    let mut stream = start(s, caller(who), method, args).await?;
    within(stream.to.write_all(send)).await.unwrap();
    within(stream.to.shutdown()).await.unwrap();
    Ok(stream.rest().await)
}

/// What a put is answered, from its bytes.
pub fn answered(got: &[u8]) -> Result<drive::Entry, String> {
    let result: PutResult = ciborium::from_reader(got).unwrap();
    result.into_result().map_err(|f| f.to_string())
}

pub fn code(detail: &str) -> &str {
    detail.split(':').next().unwrap()
}

/// Every place, as the home's owner sees it now.
pub async fn all(s: &Setup) -> Vec<PlaceRule> {
    call_as(s, di("app"), drive::ALL_PLACES, ()).await.unwrap()
}

/// Changes nothing of the place `name`, as it is now.
pub async fn same(s: &Setup, name: &str) -> ChangePlaceArgs {
    let now = s.rule(name).await;
    ChangePlaceArgs {
        place: now.place,
        tag: now.tag,
        name: None,
        kind: None,
        read: None,
        write: None,
    }
}

/// Changes a place as the home's owner.
pub async fn change(s: &Setup, args: ChangePlaceArgs) -> Result<PlaceRule, String> {
    call_as(s, di("app"), drive::CHANGE_PLACE, args).await
}

/// Removes the place `name` as the home's owner, as it is now.
pub async fn remove(s: &Setup, name: &str) -> Result<(), String> {
    let now = s.rule(name).await;
    let args = RemovePlaceArgs {
        place: now.place,
        tag: now.tag,
    };
    call_as(s, di("app"), drive::REMOVE_PLACE, args).await
}
