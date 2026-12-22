//! The drive as the Kuri Link app `pub-drive` (docs/drive.md).
//!
//! **Who.** The caller's person, and whether they are an adult, is what the
//! gateway says in the claims of the request, and nothing else ([`Asker`]):
//! a name in the arguments is never read. A device paired for no one, or for
//! someone who is not of the household, is refused with [`Code::NoPerson`].
//! A place the person may not read is [`Code::NotFound`], as one that does
//! not exist is; one they may read and not change refuses a change with
//! [`Code::ReadOnly`], and so does a device that is only for looking.
//!
//! Every call on the disk runs off the async threads.

use std::collections::BTreeMap;
use std::io::SeekFrom;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Service, Value};
use kuri_pub::access::{self, MethodKind};
use kuri_pub::args::Args;
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, ListArgs, MoveArgs, PathArgs, Place as PlaceInfo, PutArgs,
    PutResult, RemoveArgs, Removed, RestoreArgs, TrashArgs, TrashPage,
};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, Fault};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::OnceCell;

use crate::asker::{self, Asker};
use crate::config::{Config, Folder, PlaceRule};
use crate::folders;
use crate::fs::{self, Place};

/// The size of the chunks a file is sent and taken in.
pub const CHUNK: usize = 64 * 1024;

/// A person's own folder, opened by the first request that needs it.
type Own = Arc<OwnCell>;

#[derive(Debug, Default)]
struct OwnCell {
    place: OnceCell<Arc<Place>>,
    /// The folder once opened, checked and cleared, and the lock held while
    /// that is done. A request waits for the lock before it starts any
    /// blocking work, and its blocking work holds it to the end, so a
    /// request dropped midway leaves work that finishes and keeps the place
    /// here; the next request then takes the place and clears nothing, so
    /// a folder is cleared once, before any request uses it.
    opening: Arc<tokio::sync::Mutex<Option<Arc<Place>>>>,
}

/// A place's folder, opened when the drive started.
#[derive(Debug)]
enum Opened {
    /// One folder, the same for everyone.
    Shared(Arc<Place>),
    /// The folder that holds each person's own.
    PerPerson(Arc<OwnedFd>),
}

/// The drive, serving the places its config names.
#[derive(Debug)]
pub struct Drive {
    config: Config,
    /// Each place's folder, in the config's order. Opened once, so what was
    /// checked at the start is what is served.
    folders: Vec<Opened>,
    /// The persons' own folders, by place and person: each opened, checked
    /// and cleared once, by the first request that needs it, while any other
    /// waits for it. A second clearing could take away an upload the first
    /// request had just begun.
    own: Mutex<BTreeMap<(usize, String), Own>>,
}

impl Drive {
    /// The drive for `config`, its places' folders opened, seen to be apart
    /// from each other, from the library's and from the drive's own state,
    /// which must be there, and held for this drive alone.
    pub fn new(config: Config) -> Result<Drive, String> {
        let folders = (config.places.iter())
            .zip(folders::open(&config)?)
            .map(|(rule, folder)| {
                // Of one no one may change, nothing is written: it may be
                // mounted read-only, and be another drive's too.
                if !rule.is_only_read() {
                    folders::hold(&folder, "another drive is serving this folder")
                        .map_err(|e| format!("place {:?}: {e}", rule.name))?;
                }
                Ok(match &rule.folder {
                    Folder::PerPerson(_) => Opened::PerPerson(Arc::new(folder)),
                    Folder::Shared(_) if rule.is_only_read() => {
                        Opened::Shared(Arc::new(Place::of(folder)))
                    }
                    Folder::Shared(_) => Opened::Shared(Arc::new(
                        Place::of(folder)
                            .ready()
                            .map_err(|e| format!("place {:?}: {e}", rule.name))?,
                    )),
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Drive {
            config,
            folders,
            own: Mutex::default(),
        })
    }

    /// The place `name`, for the caller, if they may use `method` in it.
    async fn place(&self, caller: &Caller, name: &str, method: &str) -> Result<Arc<Place>, Fault> {
        let asker = Asker::of(caller)?;
        let not_found = || Fault::new(Code::NotFound, format!("no place {name:?} here"));
        let (i, rule) = self
            .config
            .places
            .iter()
            .enumerate()
            .find(|(_, p)| p.name == name)
            .ok_or_else(not_found)?;
        if !rule.may_read(&asker) {
            return Err(not_found());
        }
        let person = asker.person().to_owned();
        let changes = asker::is_change(method);
        // Only those who may change a place see what was taken from it.
        if (changes || method == drive::TRASH) && !rule.may_write(&asker) {
            return Err(Fault::new(
                Code::ReadOnly,
                format!("{person} may read {name:?} and not change it"),
            ));
        }
        if changes && !asker.changes() {
            return Err(Fault::new(
                Code::ReadOnly,
                "this device was paired to look and not to change anything",
            ));
        }
        match &self.folders[i] {
            Opened::Shared(place) => Ok(place.clone()),
            Opened::PerPerson(parent) => {
                let cell = self
                    .own
                    .lock()
                    .expect("not poisoned")
                    .entry((i, person.clone()))
                    .or_default()
                    .clone();
                // One that fails, or is dropped, leaves the cell empty, for
                // the next to try.
                let place = cell
                    .place
                    .get_or_try_init(|| async {
                        let mut opened = cell.opening.clone().lock_owned().await;
                        if let Some(place) = opened.as_ref() {
                            return Ok(place.clone());
                        }
                        let (parent, only_read) = (parent.clone(), rule.is_only_read());
                        blocking(move || {
                            let place = Place::own_of(&parent, &person, !only_read)?;
                            #[cfg(test)]
                            let _in = tests::Opening::enter();
                            let place = if only_read { place } else { place.ready()? };
                            let place = Arc::new(place);
                            *opened = Some(place.clone());
                            Ok(place)
                        })
                        .await
                    })
                    .await?;
                Ok(place.clone())
            }
        }
    }

    /// The places the caller may read.
    pub fn places(&self, caller: &Caller) -> Result<Vec<PlaceInfo>, Fault> {
        let asker = Asker::of(caller)?;
        Ok(self
            .config
            .places
            .iter()
            .filter(|p| p.may_read(&asker))
            .map(|p: &PlaceRule| PlaceInfo {
                place: p.name.clone(),
                name: p.name.clone(),
                kind: p.kind,
                write: asker.changes() && p.may_write(&asker),
                own: matches!(p.folder, Folder::PerPerson(_)),
            })
            .collect())
    }

    /// One page of a folder's entries.
    pub async fn list(&self, caller: &Caller, args: ListArgs) -> Result<EntryPage, Fault> {
        let place = self.place(caller, &args.place, drive::LIST).await?;
        let limit = drive::limit(args.limit);
        blocking(move || place.list(&args.dir, args.after.as_deref(), limit)).await
    }

    /// One entry.
    pub async fn stat(&self, caller: &Caller, args: PathArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::STAT).await?;
        blocking(move || place.stat(&args.path)).await
    }

    /// Makes a folder.
    pub async fn mkdir(&self, caller: &Caller, args: PathArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::MKDIR).await?;
        blocking(move || place.mkdir(&args.path)).await
    }

    /// Moves or renames, within a place.
    pub async fn rename(&self, caller: &Caller, args: MoveArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::MOVE).await?;
        blocking(move || place.rename(&args.from, &args.to, &args.tag)).await
    }

    /// Moves to the trash.
    pub async fn remove(&self, caller: &Caller, args: RemoveArgs) -> Result<Removed, Fault> {
        let place = self.place(caller, &args.place, drive::REMOVE).await?;
        blocking(move || place.remove(&args.path, &args.tag))
            .await
            .map(|trashed| Removed { trashed })
    }

    /// One page of a place's trash.
    pub async fn trash(&self, caller: &Caller, args: TrashArgs) -> Result<TrashPage, Fault> {
        let place = self.place(caller, &args.place, drive::TRASH).await?;
        let limit = drive::limit(args.limit);
        blocking(move || place.trash(args.after.as_deref(), limit)).await
    }

    /// Puts back what was removed.
    pub async fn restore(&self, caller: &Caller, args: RestoreArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::RESTORE).await?;
        blocking(move || place.restore(&args.trashed)).await
    }

    /// Opens a file for [`drive::GET`], from `offset`.
    pub async fn get(&self, caller: &Caller, args: GetArgs) -> Result<Get, Fault> {
        let place = self.place(caller, &args.place, drive::GET).await?;
        let (file, entry) =
            blocking(move || place.open_file(&args.path, args.tag.as_deref())).await?;
        let offset = args.offset.unwrap_or(0);
        if offset > entry.size {
            return Err(Fault::new(
                Code::BadRange,
                format!("offset {offset} is past the end, {}", entry.size),
            ));
        }
        Ok(Get {
            file,
            offset,
            size: entry.size,
            tag: entry.tag,
        })
    }

    /// Starts a [`drive::PUT`]: refused now, before any byte, if it could
    /// never be kept.
    pub async fn put(&self, caller: &Caller, args: PutArgs) -> Result<Put, Fault> {
        let place = self.place(caller, &args.place, drive::PUT).await?;
        if args.size > self.config.max_file {
            return Err(Fault::new(
                Code::TooLarge,
                format!(
                    "{} bytes; this drive takes files of at most {}",
                    args.size, self.config.max_file
                ),
            ));
        }
        let size = args.size;
        let upload =
            blocking(move || place.begin_put(&args.path, size, args.replace.as_deref())).await?;
        Ok(Put { upload, size })
    }
}

/// A file being sent.
#[derive(Debug)]
pub struct Get {
    file: std::fs::File,
    offset: u64,
    /// Its size and tag when it was opened.
    size: u64,
    tag: String,
}

impl Get {
    /// Sends the file from its offset to its size when it was opened, then
    /// the end. The last chunk is held back until the file is seen to be
    /// what it was when it was opened: a file changed meanwhile never comes
    /// whole, so a client that counts the bytes against the size never takes
    /// two contents for one. Counting matters: a stream cut short, through a
    /// facade or by a dropped connection, may end as if it were whole.
    pub async fn run(self, io: &mut Duplex) -> std::io::Result<()> {
        let check = self.file.try_clone()?;
        let mut file = tokio::fs::File::from_std(self.file);
        file.seek(SeekFrom::Start(self.offset)).await?;
        let mut file = file.take(self.size - self.offset);
        let mut buf = vec![0u8; CHUNK];
        let mut held: Vec<u8> = Vec::with_capacity(CHUNK);
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            if !held.is_empty() {
                io.send.write_all(&held).await?;
            }
            held.clear();
            held.extend_from_slice(&buf[..n]);
        }
        let now = tokio::task::spawn_blocking(move || fs::tag_of(&check))
            .await
            .map_err(std::io::Error::other)?
            .map_err(std::io::Error::other)?;
        if now != self.tag {
            return Err(std::io::Error::other("the file changed while it was sent"));
        }
        io.send.write_all(&held).await?;
        io.send.shutdown().await
    }
}

/// A file being taken.
#[derive(Debug)]
pub struct Put {
    upload: fs::Upload,
    size: u64,
}

impl Put {
    /// Takes the bytes, keeps them if they are as many as said, and answers
    /// one [`PutResult`]. However it ends short of that, the upload is
    /// dropped and leaves nothing.
    pub async fn run(self, io: &mut Duplex) -> std::io::Result<()> {
        let result = match self.receive(io).await {
            Ok(entry) => PutResult::Kept { entry },
            Err(fault) => fault.into(),
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(&result, &mut bytes).map_err(std::io::Error::other)?;
        io.send.write_all(&bytes).await?;
        io.send.shutdown().await
    }

    async fn receive(mut self, io: &mut Duplex) -> Result<Entry, Fault> {
        let copy = self.upload.file().try_clone().map_err(storage)?;
        let mut file = tokio::fs::File::from_std(copy);
        let mut buf = vec![0u8; CHUNK];
        let mut got = 0u64;
        loop {
            let n = io
                .recv
                .read(&mut buf)
                .await
                .map_err(|e| Fault::new(Code::Storage, format!("reading the upload: {e}")))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > self.size {
                return Err(Fault::new(
                    Code::SizeMismatch,
                    format!("more than the {} bytes announced", self.size),
                ));
            }
            file.write_all(&buf[..n]).await.map_err(storage)?;
        }
        if got != self.size {
            return Err(Fault::new(
                Code::SizeMismatch,
                format!("{got} bytes, {} announced", self.size),
            ));
        }
        file.flush().await.map_err(storage)?;
        drop(file);
        let upload = self.upload;
        blocking(move || upload.commit()).await
    }
}

fn storage(e: impl std::fmt::Display) -> Fault {
    Fault::new(Code::Storage, e.to_string())
}

/// The drive's error as the caller is told it.
fn fault(e: fs::Error) -> Fault {
    let code = match &e {
        fs::Error::NotFound => Code::NotFound,
        fs::Error::BadName(_) => Code::BadName,
        fs::Error::Conflict(_) => Code::Conflict,
        fs::Error::SizeMismatch => Code::SizeMismatch,
        fs::Error::Storage(_) => Code::Storage,
    };
    Fault::new(code, e.to_string())
}

/// Runs `f` off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, fs::Error> + Send + 'static,
) -> Result<T, Fault> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(storage)?
        .map_err(fault)
}

fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

fn args<T: Args>(value: Value) -> Result<T, AppError> {
    kuri_pub::args::read(value).map_err(|e| AppError::BadArgs(e.to_string()))
}

fn reply<T: Serialize>(value: Result<T, Fault>) -> Result<Value, AppError> {
    kuri_link::to_value(&value.map_err(failed)?)
}

impl Service for Drive {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        value: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            match method.as_str() {
                drive::PLACES => {
                    let Empty {} = args(value)?;
                    reply(self.places(&caller))
                }
                drive::LIST => reply(self.list(&caller, args(value)?).await),
                drive::STAT => reply(self.stat(&caller, args(value)?).await),
                drive::MKDIR => reply(self.mkdir(&caller, args(value)?).await),
                drive::MOVE => reply(self.rename(&caller, args(value)?).await),
                drive::REMOVE => reply(self.remove(&caller, args(value)?).await),
                drive::TRASH => reply(self.trash(&caller, args(value)?).await),
                drive::RESTORE => reply(self.restore(&caller, args(value)?).await),
                _ => Err(AppError::NoSuchMethod(method)),
            }
        })
    }

    fn accept_open(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        value: Value,
    ) -> BoxFuture<'static, Result<OpenHandler, AppError>> {
        Box::pin(async move {
            let run: OpenHandler = match method.as_str() {
                drive::GET => {
                    let get = self.get(&caller, args(value)?).await.map_err(failed)?;
                    Box::new(move |mut io: Duplex| {
                        Box::pin(async move {
                            let _ = get.run(&mut io).await;
                        })
                    })
                }
                drive::PUT => {
                    let put = self.put(&caller, args(value)?).await.map_err(failed)?;
                    Box::new(move |mut io: Duplex| {
                        Box::pin(async move {
                            let _ = put.run(&mut io).await;
                        })
                    })
                }
                _ => return Err(AppError::NoSuchMethod(method)),
            };
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        // The owners' and setup's are refused as not there until they are.
        access::DRIVE
            .iter()
            .filter(|m| matches!(m.kind, MethodKind::Read | MethodKind::Member))
            .map(|m| m.name.to_owned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex};

    use kuri_link::{Caller, NodeKey, Origin, Value};
    use kuri_pub::drive::ListArgs;

    use super::Drive;
    use crate::config::Config;

    /// How many openings are clearing a folder now, the most at once, and
    /// how many have in all.
    static NOW: AtomicUsize = AtomicUsize::new(0);
    static MOST: AtomicUsize = AtomicUsize::new(0);
    static ALL: AtomicUsize = AtomicUsize::new(0);
    /// Barriers the next opening waits at before it clears: one to say it
    /// is there, one to be let go.
    static HOLD: Mutex<Option<(Arc<Barrier>, Arc<Barrier>)>> = Mutex::new(None);

    pub(super) struct Opening;

    impl Opening {
        pub(super) fn enter() -> Opening {
            let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(now, Ordering::SeqCst);
            ALL.fetch_add(1, Ordering::SeqCst);
            let hold = HOLD.lock().unwrap().take();
            if let Some((there, go)) = hold {
                there.wait();
                go.wait();
            }
            Opening
        }
    }

    impl Drop for Opening {
        fn drop(&mut self) {
            NOW.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn caller(person: &str) -> Caller {
        Caller {
            origin: Origin::Peer(NodeKey::generate().public()),
            claims: Value::Map(vec![
                (Value::Text("person".into()), Value::Text(person.into())),
                (Value::Text("role".into()), Value::Text("app".into())),
                (Value::Text("household".into()), Value::Bool(true)),
            ]),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_open_dropped_midway_is_not_cleared_over() {
        let root = tempfile::tempdir().unwrap();
        for dir in ["home", "state"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let r = root.path().display();
        let config = Config::parse(&format!(
            "state = \"{r}/state\"\nlibrary = []\n\
             [[place]]\nname = \"Mine\"\npath = \"{r}/home/{{person}}\"\nwrite = \"self\"\n"
        ))
        .unwrap();
        let drive = Arc::new(Drive::new(config).unwrap());
        let list = |drive: Arc<Drive>| async move {
            drive
                .list(
                    &caller("dee"),
                    ListArgs {
                        place: "Mine".into(),
                        dir: String::new(),
                        after: None,
                        limit: None,
                    },
                )
                .await
        };

        let (there, go) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        *HOLD.lock().unwrap() = Some((there.clone(), go.clone()));
        // The first request reaches the clearing and is dropped there; its
        // blocking work stays, held.
        let first = tokio::spawn(list(drive.clone()));
        tokio::task::spawn_blocking(move || there.wait())
            .await
            .unwrap();
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());

        // The next request asks for the folder while the first's clearing
        // has not finished. It waits for it, then takes the place the first
        // opened, and clears nothing: a clearing after it had begun to use
        // the folder would remove what it was writing.
        let next = tokio::spawn(list(drive.clone()));
        // However long it is given, it is not served before the first's
        // clearing ends. The wait only gives a fault room to show; a correct
        // drive passes whatever its length.
        // The first is let go before the check fails, or the test would hang
        // on its held thread instead of failing.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let early = next.is_finished();
        tokio::task::spawn_blocking(move || go.wait())
            .await
            .unwrap();
        assert!(
            !early,
            "the next request was served before the clearing ended"
        );
        next.await.unwrap().expect("the next request is served");
        list(drive.clone()).await.expect("and the one after");
        assert_eq!(MOST.load(Ordering::SeqCst), 1, "two clearings overlapped");
        assert_eq!(
            ALL.load(Ordering::SeqCst),
            1,
            "the folder was cleared again"
        );
    }
}
