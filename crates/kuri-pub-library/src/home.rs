//! What the home's owners decide of the library, and what its setup asks of
//! it (docs/library.md, "The contract"): who reads what, the age ratings,
//! the libraries and their folders, and whether it is all there.
//!
//! None of it is asked as a person. The bridge does it as the admin of
//! Kavita it knows, and makes itself one first if Kavita has none.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{AppError, Caller, Person};
use kuri_pub::access::{self, Method, MethodKind};
use kuri_pub::forget::ForgetArgs;
use kuri_pub::library::{
    AddLibraryArgs, AgeRating, Checked, LibraryFolders, LibraryRule, MAX_FOLDER, MAX_LIBRARY_NAME,
    MAX_PER_PAGE, Need, Needed, Paging, RateArgs, Readers, Rules, SeriesPage, SetRulesArgs,
};
use kuri_pub::{Code, Fault};

use crate::admin::{NoAdmin, REFUSED, UNKNOWN};
use crate::disk::{Skipped, is_plain};
use crate::kavita::{self, Kavita, Session, Shelf};
use crate::people::locked;
use crate::service::{Bridge, Statement, failed, series_page, storage};

/// How long [`Bridge::check`] waits for Kavita: whoever asks waits as well.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long Kavita is left to look through a new library before it is asked
/// again, the first time; twice as long after each. After three hours it
/// looks by itself.
pub(crate) const FIRST_LOOK: Duration = Duration::from_secs(15);
const LAST_LOOK: Duration = Duration::from_secs(3 * 60 * 60);

/// What a reader is told of a library that is not set up.
const NOT_READY: &str = "the library is not set up yet: an owner does that on the setup page";

impl Bridge {
    /// Refuses `method` to whoever may not call it, and a reader's to
    /// everyone until the library is set up. One the table does not have is no
    /// one's.
    pub(crate) fn admits(&self, caller: &Caller, method: &str) -> Result<(), AppError> {
        let Some(method) = Method::of(access::LIBRARY, method) else {
            return Err(AppError::NoSuchMethod(method.to_owned()));
        };
        let refused = |why: &str| Err(failed(Fault::new(Code::ReadOnly, why)));
        match method.kind {
            MethodKind::Read | MethodKind::Member if !self.ready() => {
                Err(failed(Fault::new(Code::NotReady, NOT_READY)))
            }
            MethodKind::Read | MethodKind::Member => Ok(()),
            MethodKind::Owner if !access::decides(&caller.claims) => {
                refused("this is an owner's to say, in the app or on the setup page")
            }
            MethodKind::Owner => Ok(()),
            MethodKind::Service | MethodKind::Agent => {
                let service = caller.service();
                if service.is_some_and(|service| method.serves(service.as_str())) {
                    return Ok(());
                }
                refused("a service of the home asks this, and no one else")
            }
        }
    }

    /// Whether anyone can read: someone does already, or anyone who asks can
    /// be made a reader of something.
    fn ready(&self) -> bool {
        self.people.anyone().is_some()
            || (self.people.admin.known().is_some() && self.people.rules.now().give_any())
    }

    /// Whether the library answers and is set up. An admin Kavita has none of
    /// is made first.
    pub async fn check(&self) -> Result<Checked, Fault> {
        let asked = tokio::time::timeout(PATIENCE, self.server()).await;
        let silent = |e: &str| (None, Some(need(Needed::Server, e)));
        let (server, needs) = match asked {
            Err(_) => silent("the library's server does not answer; it may be starting"),
            Ok(Err(NoAdmin::Kavita(e))) => silent(&e.to_string()),
            Ok(Err(no @ NoAdmin::State(_))) => return Err(no.into()),
            Ok(Err(NoAdmin::Unknown)) => (None, Some(need(Needed::Admin, UNKNOWN))),
            Ok(Err(NoAdmin::Refused)) => (None, Some(need(Needed::Admin, REFUSED))),
            Ok(Ok(version)) => (Some(version), None),
        };
        let without = || {
            let gives = self.people.rules.now().give_any();
            (!gives).then(|| {
                let first = "no library is given to anyone yet: pick a folder of the books share \
                             for one, or say who reads those there are";
                need(Needed::Library, first)
            })
        };
        Ok(Checked {
            ready: self.ready(),
            server,
            needs: needs.or_else(without),
        })
    }

    /// Kavita's version, as its admin is told it.
    async fn server(&self) -> Result<String, NoAdmin> {
        let admin = self.people.admin.session().await?;
        Ok(self.kavita.version(&admin).await?)
    }

    /// Who reads each library, and what a minor is kept from.
    pub async fn rules(&self) -> Result<Rules, Fault> {
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        Ok(self.rules_of(&shelves, self.age_ratings(&admin).await?))
    }

    /// The rules as an owner is shown them, of the libraries and the ratings
    /// there are.
    fn rules_of(&self, shelves: &[Shelf], ratings: Vec<AgeRating>) -> Rules {
        let rules = self.people.rules.now();
        let there = |name: &str| shelves.iter().any(|shelf| shelf.name == name);
        let mut libraries: Vec<LibraryRule> = shelves
            .iter()
            .map(|shelf| LibraryRule {
                id: Some(shelf.id),
                name: shelf.name.clone(),
                readers: (rules.libraries.get(&shelf.name).copied()).unwrap_or(Readers::Nobody),
            })
            .collect();
        // One that is gone matters while someone is to read it.
        let gone = (rules.libraries.iter())
            .filter(|(name, readers)| **readers != Readers::Nobody && !there(name))
            .map(|(name, readers)| LibraryRule {
                id: None,
                name: name.clone(),
                readers: *readers,
            });
        libraries.extend(gone);
        libraries.sort_by(|a, b| a.name.cmp(&b.name));
        Rules {
            libraries,
            minor_age_rating: rules.minor_age_rating,
            minor_unrated: rules.minor_unrated,
            ratings,
        }
    }

    /// The age ratings a series can be given.
    async fn age_ratings(&self, admin: &Session) -> Result<Vec<AgeRating>, Fault> {
        let ratings = self.kavita.ratings(admin).await.map_err(as_admin)?;
        let ratings = ratings.into_iter().map(|r| AgeRating {
            rating: r.value,
            title: r.title,
        });
        Ok(ratings.collect())
    }

    /// Changes what `args` say of the rules, and nothing else of them.
    pub async fn set_rules(&self, args: SetRulesArgs) -> Result<Rules, Fault> {
        let _deciding = self.deciding.lock().await;
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        let now = self.rules_of(&shelves, self.age_ratings(&admin).await?);
        for (n, asked) in args.libraries.iter().enumerate() {
            let name = &asked.name;
            if args.libraries[..n]
                .iter()
                .any(|before| before.name == *name)
            {
                return Err(Fault::new(
                    Code::BadName,
                    format!("{name:?} is named twice"),
                ));
            }
            if !now.libraries.iter().any(|known| known.name == *name) {
                return Err(no_library(name));
            }
        }
        if let Some(rating) = args.minor_age_rating {
            is_rating(&now.ratings, rating)?;
        }
        self.decide(|rules| {
            for asked in args.libraries {
                rules.libraries.insert(asked.name, asked.readers);
            }
            if let Some(rating) = args.minor_age_rating {
                rules.minor_age_rating = rating;
            }
            if let Some(shown) = args.minor_unrated {
                rules.minor_unrated = shown;
            }
        })?;
        // Kavita is not asked again: whatever it said, they are changed.
        Ok(self.rules_of(&shelves, now.ratings))
    }

    /// Changes the rules, and lets every request under way know of it.
    fn decide(&self, change: impl FnOnce(&mut crate::rules::Rules)) -> Result<(), Fault> {
        let changed = self.people.rules.change(change).map_err(|e| {
            eprintln!("kuri-pub-library: {e}");
            storage("the library cannot write in its state")
        })?;
        if changed {
            self.people.rules_changed();
        }
        Ok(())
    }

    /// One page of the series no one has rated, whoever may read them.
    pub async fn unrated(&self, args: Paging) -> Result<SeriesPage, Fault> {
        let admin = self.people.admin.session().await?;
        let of = vec![Statement::rated(&kavita::UNRATED)];
        series_page(
            &self.kavita,
            &admin,
            "Series/all-v2",
            of,
            args.page,
            args.per_page,
        )
        .await
        .map_err(|e| match e.code {
            // Whose key it is, the page does not know.
            Code::NoPerson => NoAdmin::Refused.into(),
            _ => e,
        })
    }

    /// Takes "Rating Pending" from every series `reader` is shown with it, so
    /// that it is one no one has rated, and shown to minors only if an owner
    /// says those are. Whether there was any. What Kavita finds in the files
    /// later may bring new ones, so this is asked for each answer to a minor, as
    /// the minor: what they cannot see needs no hurry.
    pub(crate) async fn unrate_pending(&self, reader: &Arc<Session>) -> Result<bool, Fault> {
        if pending(&self.kavita, reader).await?.is_empty() {
            return Ok(false);
        }
        let admin = self.people.admin.session().await?;
        let (kavita, people) = (self.kavita.clone(), self.people.clone());
        let reader = reader.clone();
        self.to_its_end(async move {
            // Another request may have done it while this one waited its turn.
            let mut found = pending(&kavita, &reader).await?;
            if found.is_empty() {
                return Ok(());
            }
            let _rating = people.rating();
            let mut done = BTreeSet::new();
            while !found.is_empty() {
                let before = done.len();
                for series in found {
                    if done.insert(series) {
                        match kavita.unrate(&admin, series).await {
                            Ok(()) | Err(kavita::Error::NotFound) => {}
                            Err(e) => return Err(as_admin(e)),
                        }
                    }
                }
                if done.len() == before {
                    return Err(storage("Kavita goes on saying that a rating is pending"));
                }
                found = pending(&kavita, &reader).await?;
            }
            Ok(())
        })
        .await?;
        Ok(true)
    }

    /// Does `change`, which gives series another age rating: one at a time,
    /// and each on a task of its own, so that a caller that gives up does not
    /// leave Kavita to make it when no one hears of it.
    async fn to_its_end(
        &self,
        change: impl Future<Output = Result<(), Fault>> + Send + 'static,
    ) -> Result<(), Fault> {
        let deciding = self.deciding.clone();
        tokio::spawn(async move {
            let _deciding = deciding.lock().await;
            change.await
        })
        .await
        .map_err(|e| storage(format!("a change of age rating: {e}")))?
    }

    /// Gives a series an age rating.
    pub async fn rate(&self, args: RateArgs) -> Result<(), Fault> {
        let admin = self.people.admin.session().await?;
        is_rating(&self.age_ratings(&admin).await?, args.rating)?;
        let kavita = self.kavita.clone();
        let people = self.people.clone();
        self.to_its_end(async move {
            let _rating = people.rating();
            let rated = kavita.rate(&admin, args.series, args.rating).await;
            rated.map_err(|e| match e {
                kavita::Error::NotFound => Fault::new(Code::NotFound, "no such series here"),
                e => as_admin(e),
            })
        })
        .await
    }

    /// Every library there is, with its folders.
    pub async fn folders(&self) -> Result<Vec<LibraryFolders>, Fault> {
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        Ok(shelves.iter().map(|shelf| self.folders_of(shelf)).collect())
    }

    /// A library's folders, each where setup knows it if it is in the share.
    fn folders_of(&self, shelf: &Shelf) -> LibraryFolders {
        let mut of = LibraryFolders {
            id: shelf.id,
            name: shelf.name.clone(),
            folders: Vec::new(),
            elsewhere: Vec::new(),
        };
        for folder in &shelf.folders {
            match self.disk.as_ref().and_then(|disk| disk.on_share(folder)) {
                Some(at) => of.folders.push(at),
                None => of.elsewhere.push(folder.clone()),
            }
        }
        of
    }

    /// Makes a library of a folder in the books share, for adults to read.
    pub async fn add_library(&self, args: AddLibraryArgs) -> Result<LibraryFolders, Fault> {
        let AddLibraryArgs { name, folder } = args;
        let length = name.chars().count();
        let odd = name.trim() != name || name.chars().any(char::is_control);
        if odd || !(1..=MAX_LIBRARY_NAME).contains(&length) {
            return Err(Fault::new(
                Code::BadName,
                format!(
                    "a library's name is 1 to {MAX_LIBRARY_NAME} characters, with no space \
                     around it"
                ),
            ));
        }
        if folder.len() > MAX_FOLDER || !is_plain(&folder) {
            return Err(Fault::new(
                Code::BadName,
                "a folder is a whole path of plain names, on the machine that stores the files",
            ));
        }
        let at = self.in_the_share(folder.clone()).await?;

        let _deciding = self.deciding.lock().await;
        let admin = self.people.admin.session().await?;
        let shelves = self.kavita.shelves(&admin).await.map_err(as_admin)?;
        let is_there = |shelf: &Shelf| shelf.folders.iter().any(|f| Path::new(f) == Path::new(&at));
        if let Some(shelf) = shelves.iter().find(|shelf| shelf.name == name) {
            if !is_there(shelf) {
                return Err(Fault::new(
                    Code::Conflict,
                    format!("there is a library named {name:?} already, of another folder"),
                ));
            }
            // Asked before, and perhaps not answered.
            self.first_readers(&name)?;
            if !shelf.scanned() {
                self.has_it_scanned(admin, shelf.id);
            }
            return Ok(self.folders_of(shelf));
        }
        // Kavita makes a second library of the same files without a word, and
        // whoever may read one of the two reads them.
        if let Some(met) = shelves.iter().find(|shelf| meets(shelf, &at)) {
            return Err(Fault::new(
                Code::NotApart,
                format!(
                    "{folder:?} is, holds or is inside a folder of the library {:?}",
                    met.name
                ),
            ));
        }
        if !(self.kavita.has_folder(&admin, &at).await).map_err(as_admin)? {
            return Err(storage(format!(
                "the library's server does not see {folder:?}, which is in the books share"
            )));
        }
        // What was said of another library that had this name is not said of
        // this one, and who was given that one was not given this.
        self.people.is_gone(&name).await?;
        self.decide(|rules| {
            rules.libraries.remove(&name);
        })?;
        let id = (self.kavita.make_shelf(&admin, &name, &at).await).map_err(as_admin)?;
        eprintln!("kuri-pub-library: made the library {name:?}");
        self.first_readers(&name)?;
        self.has_it_scanned(admin, id);
        Ok(LibraryFolders {
            id,
            name,
            folders: vec![folder],
            elsewhere: Vec::new(),
        })
    }

    /// Sees to it that Kavita looks through library `id`, however long that
    /// takes, and whether or not anyone waits for it: once at a time, however
    /// often the library is asked for.
    fn has_it_scanned(&self, admin: Arc<Session>, id: i64) {
        if !locked(&self.looking).insert(id) {
            return;
        }
        let (kavita, first) = (self.kavita.clone(), self.first_look);
        let looking = self.looking.clone();
        tokio::spawn(async move {
            until_scanned(kavita, admin, id, first).await;
            locked(&looking).remove(&id);
        });
    }

    /// Gives the library `name` to adults, if no one said yet who reads it.
    fn first_readers(&self, name: &str) -> Result<(), Fault> {
        self.decide(|rules| {
            let readers = rules.libraries.entry(name.to_owned());
            readers.or_insert(Readers::Adults);
        })
    }

    /// Where Kavita has `folder`, a folder that is there and in the books
    /// share.
    async fn in_the_share(&self, folder: String) -> Result<String, Fault> {
        let Some(disk) = self.disk.clone().filter(|disk| disk.is_shared()) else {
            return Err(Fault::new(
                Code::NotReady,
                "the library was not given the books share",
            ));
        };
        let looked = folder.clone();
        // The mount may stall: off the runtime.
        let found = tokio::task::spawn_blocking(move || disk.folder(&looked)).await;
        let found = found.map_err(|e| storage(format!("looking for a folder: {e}")))?;
        found.map_err(|e| {
            let why = match e {
                Skipped::Outside => "is not in the books share".to_owned(),
                e => format!("is not a folder of the books share: {e}"),
            };
            Fault::new(Code::NotFound, format!("{folder:?} {why}"))
        })
    }

    /// Drops all the bridge has of someone who no longer has the library, and
    /// their user in Kavita.
    pub async fn forget(&self, args: ForgetArgs) -> Result<(), Fault> {
        let person =
            Person::new(args.person).map_err(|e| Fault::new(Code::BadName, e.to_string()))?;
        self.people.forget(person, args.number).await
    }

    /// Finds the admin to act as, and makes them if Kavita has none, however
    /// long Kavita takes to answer; logs which it was. Then sees to it that
    /// Kavita sends no statistics (`Admin::quiet`).
    pub fn finding_admin(&self) -> impl Future<Output = ()> + Send + 'static {
        let admin = self.people.admin.clone();
        async move {
            let mut wait = Duration::from_secs(1);
            loop {
                let found = async {
                    admin.session().await?;
                    admin.quiet().await
                };
                match found.await {
                    Ok(()) => return,
                    Err(NoAdmin::Kavita(e)) => {
                        eprintln!("kuri-pub-library: asking Kavita as its admin: {e}");
                    }
                    Err(NoAdmin::State(e)) => {
                        return eprintln!("kuri-pub-library: Kavita's admin: {e}");
                    }
                    Err(NoAdmin::Unknown) => return eprintln!("kuri-pub-library: {UNKNOWN}"),
                    Err(NoAdmin::Refused) => return eprintln!("kuri-pub-library: {REFUSED}"),
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(60));
            }
        }
    }

    /// Kavita's version, asked as whoever the bridge knows, if anyone; logged
    /// if it is not the one the bridge is tested with.
    pub async fn check_version(&self) -> Result<Option<String>, Fault> {
        let Some(anyone) = self.people.admin.known().or(self.people.anyone()) else {
            return Ok(None);
        };
        let version = self.kavita.version(&anyone).await.map_err(as_admin)?;
        if version != kavita::TESTED_VERSION {
            eprintln!(
                "kuri-pub-library: Kavita is {version}; the bridge is tested with {}",
                kavita::TESTED_VERSION
            );
        }
        Ok(Some(version))
    }

    /// The libraries someone is to read and Kavita does not have, asked as its
    /// admin; none if the bridge knows no admin.
    pub async fn missing(&self) -> Result<Vec<String>, Fault> {
        if self.people.admin.known().is_none() {
            return Ok(Vec::new());
        }
        let all = self.rules().await?.libraries;
        Ok(all
            .into_iter()
            .filter(|library| library.id.is_none())
            .map(|library| library.name)
            .collect())
    }
}

/// Asks Kavita to look through library `id` until it has. Kavita looks
/// through a new library by itself, unless it is at another at that moment:
/// then it puts it off by three hours, and says nothing.
async fn until_scanned(kavita: Kavita, admin: Arc<Session>, id: i64, first: Duration) {
    let mut wait = first;
    while wait < LAST_LOOK {
        tokio::time::sleep(wait).await;
        wait *= 2;
        let Ok(shelves) = kavita.shelves(&admin).await else {
            continue;
        };
        match shelves.iter().find(|shelf| shelf.id == id) {
            Some(shelf) if !shelf.scanned() => {
                if let Err(e) = kavita.scan(&admin, id).await {
                    eprintln!("kuri-pub-library: having a new library looked through: {e}");
                }
            }
            _ => return,
        }
    }
}

/// Whether a folder of `shelf`'s is `at`, holds it or is inside it, all of
/// them where Kavita runs.
fn meets(shelf: &Shelf, at: &str) -> bool {
    let at = Path::new(at);
    let folders = shelf.folders.iter().map(Path::new);
    folders
        .into_iter()
        .any(|f| f.starts_with(at) || at.starts_with(f))
}

fn need(what: Needed, detail: &str) -> Need {
    Need {
        what,
        detail: detail.to_owned(),
    }
}

/// Series `reader` is shown with "Rating Pending", as many as Kavita lists at
/// once.
async fn pending(kavita: &Kavita, reader: &Session) -> Result<Vec<i64>, Fault> {
    let of = vec![Statement::rated(&[kavita::PENDING])];
    let most = Some(MAX_PER_PAGE);
    let found = series_page(kavita, reader, "Series/all-v2", of, None, most).await?;
    Ok(found.items.iter().map(|series| series.id).collect())
}

/// What went wrong when Kavita was asked as its admin, as the caller is told
/// it.
fn as_admin(e: kavita::Error) -> Fault {
    NoAdmin::from(e).into()
}

fn no_library(name: &str) -> Fault {
    Fault::new(
        Code::NotFound,
        format!("there is no library named {name:?}"),
    )
}

/// Refuses a number that is no age rating a series can be given.
fn is_rating(ratings: &[AgeRating], rating: i32) -> Result<(), Fault> {
    if ratings.iter().any(|r| r.rating == rating) {
        return Ok(());
    }
    Err(Fault::new(
        Code::BadRange,
        format!("{rating} is no age rating"),
    ))
}
