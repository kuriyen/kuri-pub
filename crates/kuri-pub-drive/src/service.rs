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
//! Which places there are is the home's owners' to say, and which folders are
//! the library's is setup's (`places.rs`). Nothing of either is looked at, nor
//! any argument, before it is known that the caller may ask.
//!
//! Every call on the disk runs off the async threads.

use std::io::SeekFrom;
use std::sync::Arc;

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Service, Value};
use kuri_pub::args::Args;
use kuri_pub::drive::{
    self, Entry, EntryPage, GetArgs, LibraryFoldersArgs, ListArgs, MeetsPlaceArgs, MoveArgs,
    PathArgs, Place as PlaceInfo, PutArgs, PutResult, RemoveArgs, Removed, RestoreArgs, TrashArgs,
    TrashPage,
};
use kuri_pub::forget::{FORGET, ForgetArgs};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, Fault};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::asker::{self, Asker};
use crate::config::Config;
use crate::fs;
use crate::places::{Lease, Open, Places, Right};

/// The size of the chunks a file is sent and taken in.
pub const CHUNK: usize = 64 * 1024;

/// The drive, serving the places its owners made.
#[derive(Debug)]
pub struct Drive {
    max_file: u64,
    places: Arc<Places>,
}

impl Drive {
    /// The drive for `config`, with the places kept in its state, which is
    /// held for this drive alone. A place whose folder cannot be served now is
    /// closed, and the others are served.
    pub fn new(config: Config) -> Result<Drive, String> {
        Ok(Drive {
            max_file: config.max_file,
            places: Arc::new(Places::open(config)?),
        })
    }

    /// What it has to say as it starts: what is wrong with the folders it was
    /// given, what it waits for, and a line for each place.
    pub fn says(&self) -> Vec<String> {
        self.places.says()
    }

    /// The place `id`, for the caller, if they may use `method` in it.
    async fn place(&self, caller: &Caller, id: &str, method: &str) -> Result<Lease, Fault> {
        self.places.lease(&Asker::of(caller)?, id, method).await
    }

    /// The places the caller may read.
    pub fn places(&self, caller: &Caller) -> Result<Vec<PlaceInfo>, Fault> {
        self.places.theirs(&Asker::of(caller)?)
    }

    /// One page of a folder's entries.
    pub async fn list(&self, caller: &Caller, args: ListArgs) -> Result<EntryPage, Fault> {
        let place = self.place(caller, &args.place, drive::LIST).await?;
        let limit = drive::limit(args.limit);
        place
            .run(move |place| place.list(&args.dir, args.after.as_deref(), limit))
            .await
    }

    /// One entry.
    pub async fn stat(&self, caller: &Caller, args: PathArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::STAT).await?;
        place.run(move |place| place.stat(&args.path)).await
    }

    /// Makes a folder.
    pub async fn mkdir(&self, caller: &Caller, args: PathArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::MKDIR).await?;
        place.run(move |place| place.mkdir(&args.path)).await
    }

    /// Moves or renames, within a place.
    pub async fn rename(&self, caller: &Caller, args: MoveArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::MOVE).await?;
        place
            .run(move |place| place.rename(&args.from, &args.to, &args.tag))
            .await
    }

    /// Moves to the trash.
    pub async fn remove(&self, caller: &Caller, args: RemoveArgs) -> Result<Removed, Fault> {
        let place = self.place(caller, &args.place, drive::REMOVE).await?;
        place
            .run(move |place| place.remove(&args.path, &args.tag))
            .await
            .map(|trashed| Removed { trashed })
    }

    /// One page of a place's trash.
    pub async fn trash(&self, caller: &Caller, args: TrashArgs) -> Result<TrashPage, Fault> {
        let place = self.place(caller, &args.place, drive::TRASH).await?;
        let limit = drive::limit(args.limit);
        place
            .run(move |place| place.trash(args.after.as_deref(), limit))
            .await
    }

    /// Puts back what was removed.
    pub async fn restore(&self, caller: &Caller, args: RestoreArgs) -> Result<Entry, Fault> {
        let place = self.place(caller, &args.place, drive::RESTORE).await?;
        place.run(move |place| place.restore(&args.trashed)).await
    }

    /// Opens a file for [`drive::GET`], from `offset`.
    pub async fn get(&self, caller: &Caller, args: GetArgs) -> Result<Get, Fault> {
        let asker = Asker::of(caller)?;
        let place = self.places.lease(&asker, &args.place, drive::GET).await?;
        let ((file, entry), open) = place
            .start(move |place| place.open_file(&args.path, args.tag.as_deref()))
            .await?;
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
            right: self.places.right(asker, args.place, drive::GET),
            _open: open,
        })
    }

    /// Starts a [`drive::PUT`]: refused now, before any byte, if it could
    /// never be kept.
    pub async fn put(&self, caller: &Caller, args: PutArgs) -> Result<Put, Fault> {
        let asker = Asker::of(caller)?;
        let place = self.places.lease(&asker, &args.place, drive::PUT).await?;
        if args.size > self.max_file {
            return Err(Fault::new(
                Code::TooLarge,
                format!(
                    "{} bytes; this drive takes files of at most {}",
                    args.size, self.max_file
                ),
            ));
        }
        let size = args.size;
        let (upload, open) = place
            .start(move |place| place.begin_put(&args.path, size, args.replace.as_deref()))
            .await?;
        Ok(Put {
            upload,
            size,
            right: self.places.right(asker, args.place, drive::PUT),
            _open: open,
        })
    }

    /// A method of the home's owners, answered to one alone.
    async fn owners(&self, caller: &Caller, method: &str, value: Value) -> Answer {
        asker::owner(caller).map_err(failed)?;
        let places = &self.places;
        match method {
            drive::ALL_PLACES => {
                let Empty {} = args(value)?;
                reply(places.all().await)
            }
            drive::ROOTS => {
                let Empty {} = args(value)?;
                reply(places.roots())
            }
            drive::BROWSE => reply(places.browse(args(value)?).await),
            drive::ADD_PLACE => reply(places.add(args(value)?).await),
            drive::CHANGE_PLACE => reply(places.change(args(value)?).await),
            drive::REMOVE_PLACE => reply(places.remove(args(value)?).await),
            _ => Err(AppError::NoSuchMethod(method.to_owned())),
        }
    }

    /// A method of the home's setup, answered to it alone.
    async fn setups(&self, caller: &Caller, method: &str, value: Value) -> Answer {
        asker::service(caller, method).map_err(failed)?;
        let places = &self.places;
        match method {
            drive::MEETS_PLACE => {
                let MeetsPlaceArgs { folder } = args(value)?;
                reply(places.meets(folder).await)
            }
            drive::LIBRARY_FOLDERS => {
                let LibraryFoldersArgs { folders } = args(value)?;
                reply(places.tell(folders).await)
            }
            FORGET => {
                let ForgetArgs { person, number } = args(value)?;
                reply(places.forget(person, number).await)
            }
            _ => Err(AppError::NoSuchMethod(method.to_owned())),
        }
    }
}

/// What a call is answered.
type Answer = Result<Value, AppError>;

/// A file being sent.
#[derive(Debug)]
pub struct Get {
    file: std::fs::File,
    offset: u64,
    /// Its size and tag when it was opened.
    size: u64,
    tag: String,
    right: Right,
    /// The folder it is from, let go with it.
    _open: Arc<Open>,
}

impl Get {
    /// Sends the file from its offset to its size when it was opened, then
    /// the end. The last chunk is held back until the file is seen to be
    /// what it was when it was opened: a file changed meanwhile never comes
    /// whole, so a client that counts the bytes against the size never takes
    /// two contents for one. Counting matters: a stream cut short, through a
    /// facade or by a dropped connection, may end as if it were whole.
    ///
    /// It stops where it is, short of that, once its person may no longer
    /// read the place.
    pub async fn run(self, io: &mut Duplex) -> std::io::Result<()> {
        let Get { right, .. } = self;
        let sent = send(self.file, self.offset, self.size, self.tag, io);
        tokio::select! {
            biased;
            fault = right.ended() => Err(std::io::Error::other(fault)),
            sent = sent => sent,
        }
    }
}

async fn send(
    file: std::fs::File,
    offset: u64,
    size: u64,
    tag: String,
    io: &mut Duplex,
) -> std::io::Result<()> {
    let check = file.try_clone()?;
    let mut file = tokio::fs::File::from_std(file);
    file.seek(SeekFrom::Start(offset)).await?;
    let mut file = file.take(size - offset);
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
    if now != tag {
        return Err(std::io::Error::other("the file changed while it was sent"));
    }
    io.send.write_all(&held).await?;
    io.send.shutdown().await
}

/// A file being taken.
#[derive(Debug)]
pub struct Put {
    upload: fs::Upload,
    size: u64,
    right: Right,
    /// The folder it goes to, let go with it.
    _open: Arc<Open>,
}

impl Put {
    /// Takes the bytes, keeps them if they are as many as said, and answers
    /// one [`PutResult`]. However it ends short of that, the upload is
    /// dropped and leaves nothing. It ends, too, once its person may no longer
    /// change the place, whatever has come by then.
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
        let ended = self.right.clone().ended();
        tokio::select! {
            biased;
            fault = ended => return Err(fault),
            taken = self.take(io) => taken?,
        }
        // From here to the file's name in the place the lists are held, so a
        // change that ends its right comes before this or after all of it. The
        // bytes are on the disk by now: a change does not wait for those.
        let Put {
            upload,
            right,
            _open: open,
            ..
        } = self;
        #[cfg(test)]
        tests::stop_at(tests::Step::Taken);
        let lists = right.still()?;
        blocking(move || {
            let entry = upload.commit();
            #[cfg(test)]
            tests::stop_at(tests::Step::Kept);
            drop(lists);
            drop(open);
            entry
        })
        .await
    }

    /// Takes the bytes to the disk, all that were said and no more.
    async fn take(&mut self, io: &mut Duplex) -> Result<(), Fault> {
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
        file.sync_all().await.map_err(storage)
    }
}

pub(crate) fn storage(e: impl std::fmt::Display) -> Fault {
    Fault::new(Code::Storage, e.to_string())
}

/// The drive's error as the caller is told it.
pub(crate) fn fault(e: fs::Error) -> Fault {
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
pub(crate) async fn blocking<T: Send + 'static>(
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
                drive::ALL_PLACES
                | drive::ROOTS
                | drive::BROWSE
                | drive::ADD_PLACE
                | drive::CHANGE_PLACE
                | drive::REMOVE_PLACE => self.owners(&caller, &method, value).await,
                drive::MEETS_PLACE | drive::LIBRARY_FOLDERS | FORGET => {
                    self.setups(&caller, &method, value).await
                }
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
        drive::CALLS
            .iter()
            .chain(drive::OPENS.iter())
            .map(|m| (*m).to_owned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use kuri_link::{NodeKey, Origin};
    use kuri_pub::drive::{AddPlaceArgs, ChangePlaceArgs, Group};

    use super::*;
    use crate::stop::{self, stop};

    /// Where a put can be made to stop.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Step {
        /// All of it has come, and it is still to be asked whether its person
        /// may go on.
        Taken,
        /// It has its name, and no one has been told so yet.
        Kept,
    }

    /// Where the next put stops.
    static STOP: Mutex<Option<(Step, stop::Stop)>> = Mutex::new(None);

    pub(super) fn stop_at(step: Step) {
        let stop = STOP.lock().unwrap().take_if(|(at, _)| *at == step);
        if let Some((_, stop)) = stop {
            stop.here();
        }
    }

    fn bo() -> Caller {
        let text = |t: &str| Value::Text(t.into());
        Caller {
            origin: Origin::Peer(NodeKey::generate().public()),
            claims: Value::Map(vec![
                (text("person"), text("bo")),
                (text("role"), text("app")),
                (text("household"), Value::Bool(true)),
            ]),
        }
    }

    /// Whether a file is kept is settled one way or the other before the
    /// change that ends its person's right is answered. The one test here
    /// whose puts go to their end: whichever is at a step first stops there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_put_is_kept_before_its_right_ends_or_not_at_all() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("family")).unwrap();
        let r = root.path().display().to_string();
        let config = format!("state = \"{r}/state\"\nroots = [\"{r}\"]\nlibrary = []\n");
        let drive = Arc::new(Drive::new(Config::parse(&config).unwrap()).unwrap());
        let mut family = drive
            .places
            .add(AddPlaceArgs {
                root: r,
                dir: "family".into(),
                name: "Family".into(),
                kind: None,
                each: false,
                read: Some(Group::Everyone.into()),
                write: None,
            })
            .await
            .unwrap();

        for (step, kept) in [(Step::Kept, true), (Step::Taken, false)] {
            let who_writes = |tag: String, who: Group| ChangePlaceArgs {
                place: family.place.clone(),
                tag,
                name: None,
                kind: None,
                read: None,
                write: Some(who.into()),
            };
            let open = who_writes(family.tag.clone(), Group::Everyone);
            let closed = |tag| who_writes(tag, Group::Owners);
            let opened = drive.places.change(open).await.unwrap();

            let (stop, mut held) = stop();
            *STOP.lock().unwrap() = Some((step, stop));
            let args = PutArgs {
                place: family.place.clone(),
                path: format!("kept {kept}"),
                size: 4,
                replace: None,
            };
            let put = drive.put(&bo(), args).await.unwrap();
            let (ours, theirs) = tokio::io::duplex(1 << 10);
            let (recv, send) = tokio::io::split(ours);
            let (mut from, mut to) = tokio::io::split(theirs);
            let put = tokio::spawn(async move {
                let (send, recv) = (Box::new(send), Box::new(recv));
                put.run(&mut Duplex { send, recv }).await
            });
            to.write_all(b"four").await.unwrap();
            to.shutdown().await.unwrap();
            held.reached().await;

            let mut change = {
                let (drive, args) = (drive.clone(), closed(opened.tag));
                tokio::spawn(async move { drive.places.change(args).await })
            };
            // One that may be kept holds the change up until it is, however
            // long that is given: the wait only gives a fault room to show.
            // The other does not, and is refused once it goes on.
            let given = Duration::from_millis(if kept { 200 } else { 60_000 });
            let early = tokio::time::timeout(given, &mut change).await;
            assert_eq!(early.is_err(), kept, "whether it was held up");
            held.let_go();
            family = match early {
                Ok(done) => done.unwrap().unwrap(),
                Err(_) => change.await.unwrap().unwrap(),
            };
            let file = root.path().join("family").join(format!("kept {kept}"));
            assert_eq!(file.exists(), kept, "as the change is answered");
            put.await.unwrap().unwrap();
            let mut got = Vec::new();
            from.read_to_end(&mut got).await.unwrap();
            let result: PutResult = ciborium::from_reader(got.as_slice()).unwrap();
            match result.into_result() {
                Ok(_) => assert!(kept),
                Err(fault) => assert_eq!((kept, fault.code), (false, Code::ReadOnly)),
            }
            assert_eq!(file.exists(), kept);
        }
    }
}
