//! The drive's places as they are now: which there are, the folder of each,
//! opened, and every way the home's owners and setup change them
//! (docs/drive.md, "Places").
//!
//! **One change at a time.** The places and the library's folders are changed
//! under one lock, held from the first look at the folders until the new
//! lists are on the disk and in use. So of a place and a folder of the
//! library's that meet, whichever comes second is refused, however close
//! they come.
//!
//! **Requests never wait for a change.** Each takes the lists as they are and
//! holds them until it is done; a change puts new ones in their place, for
//! the next request, and then waits until the old ones are let go. So once it
//! is answered, nothing that only the old lists allowed is still being done.
//! A file on its way in or out holds no lists, since that may take hours. It
//! is told of each change instead, and ends if its person may no longer do it
//! ([`Right`]).

use std::collections::BTreeMap;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use kuri_pub::drive::{
    self, AddPlaceArgs, BrowseArgs, ChangePlaceArgs, Folder, FolderPage, Group, MAX_FOLDER,
    MAX_LIBRARY_FOLDERS, MAX_PLACES, Place as PlaceInfo, PlaceKind, PlaceMet, PlaceRule,
    RemovePlaceArgs, Root,
};
use kuri_pub::methods::FaultBody;
use kuri_pub::{Code, Fault};
use tokio::sync::{OnceCell, OwnedMutexGuard, watch};

use crate::asker::{self, Asker};
use crate::config::{self, Config};
use crate::folders::{self, Around, Found, Mounts, Why};
use crate::fs::{self, Place};
use crate::rules::{self, Rule};
use crate::service::{blocking, fault, storage};
use crate::state::{self, Kept, NotKept, Store};

/// How long a change waits for what was under way when it came: a disk that
/// does not answer holds up no one's next change for longer.
const PATIENCE: Duration = Duration::from_secs(10);

/// The longest text that says why a place is closed, in bytes, so that all the
/// places fit one answer.
const LONGEST_WHY: usize = 512;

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

/// The persons' own folders in a place, by person, and by whether they were
/// opened to be changed: each opened, checked and cleared once, by the first
/// request that needs it, while any other waits for it. A second clearing
/// could take away an upload the first request had just begun.
#[derive(Debug, Default)]
struct Homes {
    own: Mutex<BTreeMap<(String, bool), Own>>,
}

/// Kept last in what a change waits for, so that it goes when all before it
/// is gone, and whoever waits is told ([`let_go`]).
#[derive(Debug, Default)]
struct Held(watch::Sender<()>);

#[derive(Debug)]
enum Opened {
    /// One folder, the same for everyone.
    Shared(Arc<Place>),
    /// The folder that holds each person's own.
    Each(Homes),
}

/// A place's folder, opened and seen to be apart from the others: what is
/// served from then on, whatever its path leads to later.
#[derive(Debug)]
pub(crate) struct Open {
    opened: Opened,
    /// The folder, for telling others apart from it.
    folder: OwnedFd,
    /// Whether it was made ready to be changed, and is held for this drive.
    ready: bool,
    /// Whether its disk takes no change.
    only_read: bool,
    held: Held,
}

impl Open {
    /// Whether it does for `rule`, and is there still.
    fn does_for(&self, rule: &Rule) -> bool {
        (self.ready || rule.is_only_read()) && !fs::is_gone(&self.folder)
    }

    /// The folder `person` gets there, to be changed or only read.
    async fn place(self: &Arc<Self>, person: &str, change: bool) -> Result<Arc<Place>, Fault> {
        let homes = match &self.opened {
            Opened::Shared(place) => return Ok(place.clone()),
            Opened::Each(homes) => homes,
        };
        let cell = {
            let mut own = homes.own.lock().unwrap_or_else(PoisonError::into_inner);
            own.entry((person.to_owned(), change)).or_default().clone()
        };
        // One that fails, or is dropped, leaves the cell empty, for the next
        // to try.
        let place = cell
            .place
            .get_or_try_init(|| async {
                let mut opened = cell.opening.clone().lock_owned().await;
                if let Some(place) = opened.as_ref() {
                    return Ok(place.clone());
                }
                let (open, person) = (self.clone(), person.to_owned());
                blocking(move || {
                    let place = open.own_of(&person, change)?;
                    *opened = Some(place.clone());
                    Ok(place)
                })
                .await
            })
            .await?;
        Ok(place.clone())
    }

    /// Opens `person`'s own folder, cleared if it is to be changed.
    fn own_of(&self, person: &str, change: bool) -> Result<Arc<Place>, fs::Error> {
        let place = Place::own_of(&self.folder, person, change)?;
        #[cfg(test)]
        let _in = tests::Opening::enter();
        let place = if change { place.ready()? } else { place };
        Ok(Arc::new(place))
    }
}

/// A place, and its folder, or why no one gets anything from it.
#[derive(Debug, Clone)]
struct Served {
    rule: Rule,
    open: Result<Arc<Open>, Fault>,
}

impl Served {
    /// Whether its folder is open, and is there still.
    fn is_served(&self) -> bool {
        (self.open.as_ref()).is_ok_and(|open| open.does_for(&self.rule))
    }

    /// As its owners see it.
    fn seen(&self) -> PlaceRule {
        let rule = self.rule.clone();
        PlaceRule {
            tag: rule.tag(),
            place: rule.place,
            name: rule.name,
            kind: rule.kind,
            root: rule.root,
            dir: rule.dir,
            each: rule.each,
            read: rule.read,
            write: rule.write,
            only_read: self.open.as_ref().is_ok_and(|open| open.only_read),
            closed: self.open.as_ref().err().map(|why| {
                let end = why.detail.floor_char_boundary(LONGEST_WHY);
                FaultBody {
                    code: why.code.as_str().to_owned(),
                    detail: why.detail[..end].to_owned(),
                }
            }),
        }
    }
}

/// The places, and the library's folders, as they are until the next change.
#[derive(Debug, Default)]
pub(crate) struct Lists {
    /// `None` until someone has said which they are.
    library: Option<Vec<PathBuf>>,
    places: Vec<Served>,
    held: Held,
}

impl Lists {
    fn new(library: Option<Vec<PathBuf>>, places: Vec<Served>) -> Lists {
        Lists {
            library,
            places,
            held: Held::default(),
        }
    }

    /// Refuses everything until it is known which folders are the library's.
    fn ready(&self) -> Result<&[PathBuf], Fault> {
        self.library.as_deref().ok_or_else(|| {
            Fault::new(
                Code::NotReady,
                "the drive has yet to be told which folders are the library's",
            )
        })
    }

    fn place(&self, id: &str) -> Option<&Served> {
        self.places.iter().find(|p| p.rule.place == id)
    }

    /// The place `id`, if `asker` may use `method` in it.
    fn allowed(&self, asker: &Asker, id: &str, method: &str) -> Result<&Served, Fault> {
        self.ready()?;
        let place = (self.place(id).filter(|p| p.rule.may_read(asker))).ok_or_else(no_place)?;
        let changes = asker::is_change(method);
        // Only those who may change a place see what was taken from it.
        if (changes || method == drive::TRASH) && !place.rule.may_write(asker) {
            return Err(Fault::new(
                Code::ReadOnly,
                format!(
                    "{} may read {:?} and not change it",
                    asker.person(),
                    place.rule.name
                ),
            ));
        }
        if changes && !asker.changes() {
            return Err(Fault::new(
                Code::ReadOnly,
                "this device was paired to look and not to change anything",
            ));
        }
        Ok(place)
    }
}

/// The same for a place there is not and one the caller may not read.
fn no_place() -> Fault {
    Fault::new(Code::NotFound, "no such place here")
}

/// A place that a request may use, and the lists that say so, held until the
/// request is done.
#[derive(Debug)]
pub(crate) struct Lease {
    place: Arc<Place>,
    open: Arc<Open>,
    lists: Arc<Lists>,
}

impl Lease {
    /// Does `f` in the place, off the async threads. Were the request dropped
    /// meanwhile, `f` still runs to its end, and holds the lists until then.
    pub(crate) async fn run<T: Send + 'static>(
        self,
        f: impl FnOnce(&Place) -> Result<T, fs::Error> + Send + 'static,
    ) -> Result<T, Fault> {
        self.start(f).await.map(|(done, _)| done)
    }

    /// The same, for what goes on longer than the lists are held: what it
    /// gives holds the folder from then on.
    pub(crate) async fn start<T: Send + 'static>(
        self,
        f: impl FnOnce(&Place) -> Result<T, fs::Error> + Send + 'static,
    ) -> Result<(T, Arc<Open>), Fault> {
        blocking(move || {
            let Lease { place, open, lists } = self;
            let done = f(&place);
            drop(place);
            drop(lists);
            done.map(|done| (done, open))
        })
        .await
    }
}

/// What a file on its way in or out goes on by: that its person may still do
/// it, by the lists as they are at any time.
#[derive(Debug, Clone)]
pub(crate) struct Right {
    now: watch::Receiver<Arc<Lists>>,
    asker: Asker,
    place: String,
    method: &'static str,
}

impl Right {
    /// The lists as they are now, if they allow it still. While they are held,
    /// a change that no longer does is not answered.
    pub(crate) fn still(&self) -> Result<Arc<Lists>, Fault> {
        let lists = self.now.borrow().clone();
        lists.allowed(&self.asker, &self.place, self.method)?;
        Ok(lists)
    }

    /// Waits until they no longer do.
    pub(crate) async fn ended(mut self) -> Fault {
        loop {
            let lists = self.now.borrow_and_update().clone();
            if let Err(fault) = lists.allowed(&self.asker, &self.place, self.method) {
                return fault;
            }
            drop(lists);
            if self.now.changed().await.is_err() {
                // The drive is gone, and no change comes after it.
                std::future::pending::<()>().await;
            }
        }
    }
}

/// What a change is made on: the lists as they are on the disk.
#[derive(Debug)]
struct Keeper {
    store: Store,
    kept: Kept,
}

/// The drive's places.
#[derive(Debug)]
pub(crate) struct Places {
    config: Config,
    now: watch::Sender<Arc<Lists>>,
    /// Held for the whole of a change.
    changing: Arc<tokio::sync::Mutex<Keeper>>,
}

impl Places {
    /// The places kept in the config's state, each opened if it can be.
    pub(crate) fn open(config: Config) -> Result<Places, String> {
        let (store, kept) = Store::open(&config.state)?;
        let places = Places {
            config,
            now: watch::Sender::new(Arc::default()),
            changing: Arc::new(tokio::sync::Mutex::new(Keeper {
                store,
                kept: kept.clone(),
            })),
        };
        let lists = places.lists(&kept, &Lists::default());
        places.now.send_replace(Arc::new(lists));
        Ok(places)
    }

    fn current(&self) -> Arc<Lists> {
        self.now.borrow().clone()
    }

    /// The library's folders, as the config and setup say: both, since either
    /// keeps out what the other does not know of. `None` if neither said.
    fn library(&self, kept: &Kept) -> Option<Vec<PathBuf>> {
        let said = [&self.config.library, &kept.library];
        let mut all: Vec<PathBuf> = Vec::new();
        for folder in said.iter().copied().flatten().flatten() {
            if !all.contains(folder) {
                all.push(folder.clone());
            }
        }
        (said.iter().any(|said| said.is_some())).then_some(all)
    }

    /// What `kept` serves: each place `before` had open goes on with its
    /// folder, and any other is opened, if it is there and apart from all the
    /// rest.
    fn lists(&self, kept: &Kept, before: &Lists) -> Lists {
        let library = self.library(kept);
        let closed = Fault::new(Code::NotReady, "not opened yet");
        let mut places: Vec<Served> = (kept.places.iter())
            .map(|rule| {
                let open = before.place(&rule.place).and_then(|p| p.open.as_ref().ok());
                Served {
                    rule: rule.clone(),
                    open: (open.filter(|open| open.does_for(rule)))
                        .cloned()
                        .ok_or_else(|| closed.clone()),
                }
            })
            .collect();
        if let Some(library) = &library
            && places.iter().any(|p| p.open.is_err())
        {
            let mut around = self.around(library, &places);
            for place in places.iter_mut().filter(|p| p.open.is_err()) {
                place.open = match &mut around {
                    Ok(around) => self.serve(&place.rule, around),
                    Err(why) => Err(Fault::new(Code::NotApart, why.clone())),
                };
            }
        }
        Lists::new(library, places)
    }

    /// What a new place has to be apart from: what is never shared, and the
    /// places that are open.
    fn around(&self, library: &[PathBuf], places: &[Served]) -> Result<Around, String> {
        let mut around = Around::new(Mounts::now()?);
        around.keep(&self.config.state, Why::State)?;
        for path in &self.config.keep_out {
            around.keep(path, Why::KeptOut)?;
        }
        for path in library {
            around.keep(path, Why::Library)?;
        }
        count_in(&mut around, places)?;
        Ok(around)
    }

    /// Opens the folder of `rule`, once it is seen to be apart from all that
    /// is `around`, and counts it in there.
    fn serve(&self, rule: &Rule, around: &mut Around) -> Result<Arc<Open>, Fault> {
        let folder = self.folder(&rule.root, &rule.dir)?;
        let found = Found::of(&folder, &around.mounts).map_err(storage)?;
        around
            .apart(&found)
            .map_err(|why| Fault::new(Code::NotApart, why))?;
        let only_read = takes_no_change(&folder, &found)?;
        let ready = !rule.is_only_read();
        if ready {
            if let Some(why) = &only_read {
                return Err(Fault::new(Code::ReadOnly, why.clone()));
            }
            // Of one no one may change, nothing is written: it may be another
            // drive's too.
            let busy = "another drive is serving this folder, or this one has yet to let it go";
            folders::hold(&folder, busy).map_err(storage)?;
        }
        let opened = if rule.each {
            Opened::Each(Homes::default())
        } else {
            let place = Place::of(rustix::io::dup(&folder).map_err(storage)?);
            let place = if ready { place.ready() } else { Ok(place) };
            Opened::Shared(Arc::new(place.map_err(fault)?))
        };
        around.add(rule, found);
        Ok(Arc::new(Open {
            opened,
            folder,
            ready,
            only_read: only_read.is_some(),
            held: Held::default(),
        }))
    }

    /// The folder `dir` below the root `root`, opened to read.
    fn folder(&self, root: &str, dir: &str) -> Result<OwnedFd, Fault> {
        let gone = |what: &str| Fault::new(Code::NotFound, format!("{what} is not there"));
        if !self.config.roots.iter().any(|r| r == root) {
            return Err(Fault::new(
                Code::NotFound,
                format!("{root:?} is none of the drive's roots"),
            ));
        }
        let top = folders::open(Path::new(root), true).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => gone(root),
            _ => storage(format!("{root}: {e}")),
        })?;
        fs::below(&top, dir).map_err(|e| match e {
            fs::Error::NotFound => gone(&format!("the folder {dir:?} in {root}")),
            e => fault(e),
        })
    }

    /// Makes `kept` the lists there are: on the disk, then in use. Refused,
    /// and nothing changed, if the place `opens` cannot be opened.
    fn settle(&self, keeper: &mut Keeper, kept: Kept, opens: Option<&str>) -> Result<(), Fault> {
        let lists = self.lists(&kept, &self.current());
        if let Some(place) = opens.and_then(|id| lists.place(id))
            && let Err(why) = &place.open
        {
            return Err(why.clone());
        }
        let file = self.config.kept(state::FILE);
        let written = keeper.store.write(&kept);
        if let Err(NotKept::Before(e)) = &written {
            return Err(storage(format!("{}: {e}", file.display())));
        }
        keeper.kept = kept;
        self.now.send_replace(Arc::new(lists));
        if let Err(NotKept::Unsure(e)) = written {
            return Err(storage(format!(
                "this is changed, and may be as before after a power failure: {}: {e}",
                file.display()
            )));
        }
        Ok(())
    }

    /// Opens whatever is closed and can be opened now.
    fn look_again(&self, keeper: &Keeper) {
        let now = self.current();
        if now.places.iter().all(Served::is_served) {
            return;
        }
        let lists = self.lists(&keeper.kept, &now);
        // Left as it is if nothing came of it: whoever puts new lists there
        // waits for the old ones to be let go.
        let mut both = lists.places.iter().zip(&now.places);
        if both.any(|(new, old)| match (&new.open, &old.open) {
            (Ok(new), Ok(old)) => !Arc::ptr_eq(new, old),
            (new, old) => new.as_ref().err() != old.as_ref().err(),
        }) {
            self.now.send_replace(Arc::new(lists));
        }
    }

    /// Runs `f`, which may change the lists, with no other change beside it,
    /// off the async threads and to its end, whatever becomes of the request.
    /// Then waits for what was being done by the lists there were before.
    async fn alone<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Places, &mut Keeper) -> Result<T, Fault> + Send + 'static,
    ) -> Result<T, Fault> {
        let mut keeper = self.changing.clone().lock_owned().await;
        let before = self.current();
        let places = self.clone();
        let work = move || {
            let done = f(&places, &mut keeper);
            (done, keeper)
        };
        let (done, _keeper): (_, OwnedMutexGuard<Keeper>) =
            tokio::task::spawn_blocking(work).await.map_err(storage)?;
        let gone = self.gone(before);
        let all = async {
            for held in gone {
                let_go(held).await;
            }
        };
        let _ = tokio::time::timeout(PATIENCE, all).await;
        done
    }

    /// What was in use by the lists `before` and is to be let go, if there are
    /// others now: those lists, and the folders of the places that are none
    /// any more. The files on their way in or out of one end by themselves.
    fn gone(&self, before: Arc<Lists>) -> Vec<watch::Receiver<()>> {
        let now = self.current();
        if Arc::ptr_eq(&before, &now) {
            return Vec::new();
        }
        let removed = (before.places.iter()).filter(|p| now.place(&p.rule.place).is_none());
        let folders = removed.filter_map(|p| p.open.as_ref().ok());
        std::iter::once(&before.held)
            .chain(folders.map(|open| &open.held))
            .map(|held| held.0.subscribe())
            .collect()
    }

    /// The place `id`, for `asker` to do `method` in.
    pub(crate) async fn lease(
        self: &Arc<Self>,
        asker: &Asker,
        id: &str,
        method: &str,
    ) -> Result<Lease, Fault> {
        let mut lists = self.current();
        let served = lists.allowed(asker, id, method)?.clone();
        if !working(move || Ok(served.is_served())).await? {
            drop(lists);
            self.alone(|places, keeper| {
                places.look_again(keeper);
                Ok(())
            })
            .await?;
            lists = self.current();
        }
        let served = lists.allowed(asker, id, method)?;
        let Ok(open) = served.open.clone() else {
            // Why is for its owners: it may name folders the caller is not to
            // know of.
            return Err(storage(format!(
                "{:?} cannot be reached now; an owner of the home sees why",
                served.rule.name
            )));
        };
        let change = !served.rule.is_only_read();
        let place = open.place(asker.person(), change).await?;
        Ok(Lease { place, open, lists })
    }

    /// What `asker` goes on by in the place `id`.
    pub(crate) fn right(&self, asker: Asker, id: String, method: &'static str) -> Right {
        Right {
            now: self.now.subscribe(),
            asker,
            place: id,
            method,
        }
    }

    /// The places `asker` may read.
    pub(crate) fn theirs(&self, asker: &Asker) -> Result<Vec<PlaceInfo>, Fault> {
        let lists = self.current();
        lists.ready()?;
        let places = lists.places.iter().map(|p| &p.rule);
        Ok(places
            .filter(|rule| rule.may_read(asker))
            .map(|rule| PlaceInfo {
                place: rule.place.clone(),
                name: rule.name.clone(),
                kind: rule.kind,
                write: asker.changes() && rule.may_write(asker),
                own: rule.each,
            })
            .collect())
    }

    /// Every place, those that were closed looked at again.
    pub(crate) async fn all(self: &Arc<Self>) -> Result<Vec<PlaceRule>, Fault> {
        self.current().ready()?;
        self.alone(|places, keeper| {
            places.look_again(keeper);
            Ok(places.current().places.iter().map(Served::seen).collect())
        })
        .await
    }

    /// The folders places may be made in.
    pub(crate) fn roots(&self) -> Result<Vec<Root>, Fault> {
        self.current().ready()?;
        let roots = self.config.roots.iter();
        Ok(roots.map(|root| Root { root: root.clone() }).collect())
    }

    /// One page of the folders in one, and which of them can be a place.
    pub(crate) async fn browse(self: &Arc<Self>, args: BrowseArgs) -> Result<FolderPage, Fault> {
        let (places, lists) = (self.clone(), self.current());
        working(move || {
            let around = places
                .around(lists.ready()?, &lists.places)
                .map_err(|why| Fault::new(Code::NotApart, why))?;
            let folder = places.folder(&args.root, &args.dir)?;
            let here = Found::of(&folder, &around.mounts).map_err(storage)?;
            if around.hides(&here) {
                return Err(Fault::new(
                    Code::NotFound,
                    format!("the folder {:?} in {} is not there", args.dir, args.root),
                ));
            }
            let mut page = FolderPage {
                free: around.apart(&here).is_ok(),
                place: around.place(&here).map(str::to_owned),
                items: Vec::new(),
                next: None,
            };
            if page.place.is_some() {
                return Ok(page);
            }
            let limit = drive::limit(args.limit);
            let mut after = args.after;
            loop {
                let found = fs::folders_in(&folder, after.as_deref(), limit).map_err(fault)?;
                for (name, st) in found.items {
                    let Some(st) = st else {
                        page.items.push(Folder {
                            name,
                            free: false,
                            place: None,
                            bad: true,
                        });
                        continue;
                    };
                    let child = here.child(&name, &st, &around.mounts);
                    if !around.hides(&child) {
                        page.items.push(Folder {
                            free: around.apart(&child).is_ok(),
                            place: around.place(&child).map(str::to_owned),
                            name,
                            bad: false,
                        });
                    }
                }
                page.next = found.next;
                if !page.items.is_empty() || page.next.is_none() {
                    return Ok(page);
                }
                // None of them to be shown: the page is of what follows.
                after = page.next.take();
            }
        })
        .await
    }

    /// Makes a place of a folder.
    pub(crate) async fn add(self: &Arc<Self>, args: AddPlaceArgs) -> Result<PlaceRule, Fault> {
        self.current().ready()?;
        self.alone(move |places, keeper| {
            let mut kept = keeper.kept.clone();
            if kept.places.len() >= MAX_PLACES {
                return Err(Fault::new(
                    Code::TooLarge,
                    format!("a drive has at most {MAX_PLACES} places"),
                ));
            }
            named(&kept, &args.name, None)?;
            let read = rules::checked(args.read.unwrap_or_else(state::owners), true)?;
            let write = match args.write {
                Some(write) => rules::checked(write, false)?,
                None => {
                    let folder = places.folder(&args.root, &args.dir)?;
                    let mounts = Mounts::now().map_err(storage)?;
                    let found = Found::of(&folder, &mounts).map_err(storage)?;
                    match takes_no_change(&folder, &found)? {
                        Some(_) => Group::Nobody.into(),
                        None => state::owners(),
                    }
                }
            };
            kept.changes += 1;
            let rule = Rule {
                place: fs::random_hex().map_err(fault)?,
                changed: kept.changes,
                name: args.name,
                kind: of_a_kind(args.kind.unwrap_or(PlaceKind::Files))?,
                root: args.root,
                dir: args.dir,
                each: args.each,
                read,
                write,
            };
            let id = rule.place.clone();
            kept.places.push(rule);
            places.settle(keeper, kept, Some(&id))?;
            places.seen(&id)
        })
        .await
    }

    /// Changes what a place is called, what it holds, or who reads and changes
    /// it.
    pub(crate) async fn change(
        self: &Arc<Self>,
        args: ChangePlaceArgs,
    ) -> Result<PlaceRule, Fault> {
        self.current().ready()?;
        self.alone(move |places, keeper| {
            let mut kept = keeper.kept.clone();
            let i = seen_as(&kept, &args.place, &args.tag)?;
            if let Some(name) = args.name {
                named(&kept, &name, Some(&args.place))?;
                kept.places[i].name = name;
            }
            kept.changes += 1;
            let rule = &mut kept.places[i];
            rule.changed = kept.changes;
            if let Some(kind) = args.kind {
                rule.kind = of_a_kind(kind)?;
            }
            if let Some(read) = args.read {
                rule.read = rules::checked(read, true)?;
            }
            if let Some(write) = args.write {
                rule.write = rules::checked(write, false)?;
            }
            // One that is closed may be changed too, and stays closed. One
            // that is not is never closed by its own change.
            let served = places.current();
            let was_open = served.place(&args.place).is_some_and(|p| p.open.is_ok());
            drop(served);
            places.settle(keeper, kept, was_open.then_some(&*args.place))?;
            places.seen(&args.place)
        })
        .await
    }

    /// Stops sharing a place.
    pub(crate) async fn remove(self: &Arc<Self>, args: RemovePlaceArgs) -> Result<(), Fault> {
        self.current().ready()?;
        self.alone(move |places, keeper| {
            let mut kept = keeper.kept.clone();
            let i = seen_as(&kept, &args.place, &args.tag)?;
            kept.places.remove(i);
            places.settle(keeper, kept, None)
        })
        .await
    }

    /// The places that the folder at `path` meets.
    pub(crate) async fn meets(self: &Arc<Self>, path: String) -> Result<Vec<PlaceMet>, Fault> {
        self.current().ready()?;
        self.alone(move |places, keeper| {
            places.look_again(keeper);
            places.met(Path::new(&path))
        })
        .await
    }

    fn met(&self, path: &Path) -> Result<Vec<PlaceMet>, Fault> {
        let not_apart = |why| Fault::new(Code::NotApart, format!("{}: {why}", path.display()));
        config::absolute(path, "a folder").map_err(|why| Fault::new(Code::BadName, why))?;
        let mut around = Around::new(Mounts::now().map_err(storage)?);
        count_in(&mut around, &self.current().places).map_err(not_apart)?;
        let found = folders::open(path, false)
            .and_then(|fd| Found::of(&fd, &around.mounts))
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Fault::new(
                    Code::NotFound,
                    format!("the folder {} is not there", path.display()),
                ),
                _ => storage(format!("{}: {e}", path.display())),
            })?;
        around.places_met(&found).map_err(not_apart)
    }

    /// Takes `folders` for all of the library's from now on.
    pub(crate) async fn tell(self: &Arc<Self>, folders: Vec<String>) -> Result<(), Fault> {
        if folders.len() > MAX_LIBRARY_FOLDERS {
            return Err(Fault::new(
                Code::TooLarge,
                format!(
                    "{} folders of the library's, over {MAX_LIBRARY_FOLDERS}",
                    folders.len()
                ),
            ));
        }
        if let Some(long) = folders.iter().find(|folder| folder.len() > MAX_FOLDER) {
            return Err(Fault::new(
                Code::BadName,
                format!("a path of {} bytes, over {MAX_FOLDER}", long.len()),
            ));
        }
        self.alone(move |places, keeper| {
            places.look_again(keeper);
            for folder in &folders {
                if let Some(met) = places.met(Path::new(folder))?.first() {
                    return Err(Fault::new(
                        Code::NotApart,
                        format!(
                            "{folder} is, holds or is inside the place {:?}: it can be the \
                             library's once that is removed",
                            met.name
                        ),
                    ));
                }
            }
            let library = Some(folders.into_iter().map(PathBuf::from).collect());
            // Setup tells them each time it starts the drive.
            if keeper.kept.library == library {
                return Ok(());
            }
            let mut kept = keeper.kept.clone();
            kept.library = library;
            places.settle(keeper, kept, None)
        })
        .await
    }

    /// Drops `person` from every list, for the change `number`.
    pub(crate) async fn forget(self: &Arc<Self>, person: String, number: u64) -> Result<(), Fault> {
        kuri_link::Person::new(person.as_str())
            .map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        self.alone(move |places, keeper| {
            let mut kept = keeper.kept.clone();
            if state::forget(&mut kept, &person, number) {
                places.settle(keeper, kept, None)?;
            }
            Ok(())
        })
        .await
    }

    fn seen(&self, id: &str) -> Result<PlaceRule, Fault> {
        self.current()
            .place(id)
            .map(Served::seen)
            .ok_or_else(no_place)
    }

    /// What the drive says of itself as it starts: what is wrong with the
    /// folders it was given, what it waits for, and a line for each place.
    pub(crate) fn says(&self) -> Vec<String> {
        let mut says = Vec::new();
        for root in &self.config.roots {
            if let Err(e) = folders::open(Path::new(root), true) {
                says.push(format!("the root {root}: {e}"));
            }
        }
        let lists = self.current();
        let library = match lists.ready() {
            Ok(library) => library,
            Err(why) => {
                says.push(format!("no one is answered yet: {}", why.detail));
                return says;
            }
        };
        if let Err(why) = self.around(library, &lists.places) {
            says.push(format!("no place can be added, or opened: {why}"));
        }
        if lists.places.is_empty() {
            says.push("no place yet: an owner of the home adds them, in the app".into());
        }
        for place in &lists.places {
            let at = Path::new(&place.rule.root).join(&place.rule.dir);
            let each = if place.rule.each { "/<person>" } else { "" };
            let why = match &place.open {
                Ok(_) => String::new(),
                Err(why) => format!(": closed: {}", why.detail),
            };
            let name = &place.rule.name;
            says.push(format!("place {name:?}, {}{each}{why}", at.display()));
        }
        says
    }
}

/// Counts the folders of the `places` that are open in.
fn count_in(around: &mut Around, places: &[Served]) -> Result<(), String> {
    for place in places {
        if let Ok(open) = &place.open
            && !fs::is_gone(&open.folder)
        {
            let found = Found::of(&open.folder, &around.mounts).map_err(|e| {
                format!(
                    "where the folder of {:?} is cannot be seen: {e}",
                    place.rule.name
                )
            })?;
            around.add(&place.rule, found);
        }
    }
    Ok(())
}

/// Why nothing in `folder` can be changed safely, if so.
fn takes_no_change(folder: &OwnedFd, found: &Found) -> Result<Option<String>, Fault> {
    if let Some(kind) = found.never_changed() {
        return Ok(Some(format!(
            "it is on {kind}, where no change can be made safely: the drive changes files only on \
             the machine that stores them, on a file system of its own disks"
        )));
    }
    Ok(folders::mounted_read_only(folder)
        .map_err(storage)?
        .then(|| "its disk is mounted read-only".to_owned()))
}

/// Refuses `name` if no place may have it, or one but `except` does.
fn named(kept: &Kept, name: &str, except: Option<&str>) -> Result<(), Fault> {
    rules::check_name(name)?;
    let folded = name.to_lowercase();
    let mut others = kept.places.iter().filter(|p| Some(&*p.place) != except);
    match others.find(|p| p.name.to_lowercase() == folded) {
        None => Ok(()),
        Some(other) => Err(Fault::new(
            Code::BadName,
            format!("there is a place {:?} already", other.name),
        )),
    }
}

fn of_a_kind(kind: PlaceKind) -> Result<PlaceKind, Fault> {
    match kind {
        PlaceKind::Other => Err(Fault::new(Code::BadName, "this drive knows no such kind")),
        kind => Ok(kind),
    }
}

/// Which place is `id`, if it is still as it was when it had `tag`.
fn seen_as(kept: &Kept, id: &str, tag: &str) -> Result<usize, Fault> {
    let i = kept.places.iter().position(|p| p.place == id);
    let i = i.ok_or_else(no_place)?;
    if kept.places[i].tag() != tag {
        return Err(Fault::new(
            Code::Conflict,
            "the place changed since it was last seen",
        ));
    }
    Ok(i)
}

/// Waits until what `held` is kept in is gone.
async fn let_go(mut held: watch::Receiver<()>) {
    while held.changed().await.is_ok() {}
}

/// Runs `f` off the async threads.
async fn working<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Fault> + Send + 'static,
) -> Result<T, Fault> {
    tokio::task::spawn_blocking(f).await.map_err(storage)?
}

#[cfg(test)]
mod tests;
