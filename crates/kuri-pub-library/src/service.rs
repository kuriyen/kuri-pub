//! The Kuri Link app `pub-library` ([`kuri_pub::library`]), answered from
//! Kavita as the caller's person.
//!
//! **Who.** The caller's person, and whether they are an adult, is what the
//! gateway says in the claims (a gateway pairs a device for a person), and
//! nothing else ([`Asker`]): never a request's arguments. A device paired for
//! no one, or for someone who is not of the household, is refused with
//! [`Code::NoPerson`]. A person with no key here is made a Kavita user first,
//! when the bridge has an admin's key; without one, or when Kavita already has
//! a user by that name, they are refused with [`Code::NoPerson`] too. A user
//! the bridge made is changed first when what the household or the rules say
//! of them has, and a request under way then begins again
//! ([`crate::people`]).
//!
//! **What they may read** is Kavita's to say, for every request: each is
//! made to Kavita as the person. A page is no exception, though its file may
//! be in the shared cache, fetched for someone else: the bridge asks Kavita
//! for the chapter, as the person, before it looks in the cache, and a
//! person Kavita does not show the chapter to is refused with
//! [`Code::NotFound`], whatever the cache holds.
//!
//! **A page** of a PDF is answered by the bridge from the PDF it fetched
//! ([`crate::pdf`]); a page of a comic archive is Kavita's own image. Both
//! are decided before the stream is accepted, so a refusal reaches the
//! caller as a fault, and the stream then carries only the image.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Person, Service, Value};
use kuri_pub::args::Args;
use kuri_pub::forget::FORGET;
use kuri_pub::library::{
    self, Chapter, ChapterArgs, Collection, ContinueArgs, Format, Found, Library, ListItem,
    PageArgs, Paging, Progress, ReadingList, ReadingListArgs, ReadingListPage, SearchArgs, Series,
    SeriesArgs, SeriesPage, SetProgressArgs, Volume, VolumesArgs, WantArgs, WantedArgs,
};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::cache::Cache;
use crate::config::Persons;
use crate::disk::Disk;
use crate::home::FIRST_LOOK;
use crate::kavita::{self, Kavita, Session};
use crate::pdf::{self, Image};
use crate::people::{self, People, Reading};
use crate::range::{self, Got, Want};
use crate::state::Files;

/// The largest PDF the bridge fetches: past it, a page is refused.
pub const MAX_PDF: u64 = 2 << 30;
/// The largest page image the bridge takes from Kavita.
pub const MAX_IMAGE: u64 = 64 << 20;

/// The bridge.
pub struct Bridge {
    pub(crate) kavita: Kavita,
    pub(crate) people: People,
    cache: Cache,
    width: u32,
    /// One fetch of a chapter's PDF at a time.
    fetching: FetchLocks,
    /// The books share, mounted read-only, if it is.
    pub(crate) disk: Option<Arc<Disk>>,
    /// Held while what an owner or setup said is done, one after another.
    pub(crate) deciding: Arc<Mutex<()>>,
    /// How long Kavita is left to look through a new library before it is
    /// asked to again.
    pub(crate) first_look: Duration,
    /// The libraries it is being asked to look through.
    pub(crate) looking: Arc<std::sync::Mutex<BTreeSet<i64>>>,
}

impl Bridge {
    /// A bridge to `kavita` for `persons` and no one else, keeping files in
    /// `cache` and drawing pages `width` pixels wide. It writes nothing down
    /// of who reads; [`Bridge::open`] does.
    pub fn new(kavita: Kavita, persons: Persons, cache: Cache, width: u32) -> Bridge {
        Bridge::of(People::new(kavita.clone(), persons), kavita, cache, width)
    }

    /// A bridge to `kavita` that goes on from what `files` hold: the persons
    /// it answers, the admin it makes and changes their users as, if it knows
    /// one, and who reads what.
    pub fn open(kavita: Kavita, files: Files, cache: Cache, width: u32) -> Result<Bridge, String> {
        let people = People::open(kavita.clone(), files)?;
        Ok(Bridge::of(people, kavita, cache, width))
    }

    fn of(people: People, kavita: Kavita, cache: Cache, width: u32) -> Bridge {
        Bridge {
            kavita,
            people,
            cache,
            width,
            fetching: FetchLocks::default(),
            disk: None,
            deciding: Arc::default(),
            first_look: FIRST_LOOK,
            looking: Arc::default(),
        }
    }

    /// As [`Bridge::of`] has it, but asking Kavita again after `wait`: for
    /// tests, which have less time.
    #[doc(hidden)]
    pub fn looking_after(mut self, wait: Duration) -> Bridge {
        self.first_look = wait;
        self
    }

    /// Lets the bridge read a PDF's pages from `disk`, the books share mounted
    /// read-only, where Kavita gives a person the file's path; and make
    /// libraries of the folders in it, where `disk` says whose paths setup
    /// gives ([`Disk::shared_as`]).
    pub fn reading_disk(mut self, disk: Disk) -> Bridge {
        self.disk = Some(Arc::new(disk));
        self
    }

    /// Who the bridge has a key for.
    pub fn readers(&self) -> Vec<Person> {
        self.people.names()
    }

    /// What `run` finds, asked as the caller's Kavita user, who is made or
    /// changed first if need be. If what they may read changes before it is
    /// done, whatever it found is dropped and it is run again. So it is if
    /// there was a book among what a minor may read that only passes for rated
    /// ([`Bridge::unrate_pending`]): looked for after it is run, since one that
    /// was there then is there still.
    async fn answer<T, F>(
        &self,
        caller: &Caller,
        run: impl Fn(Arc<Session>) -> F,
    ) -> Result<T, Fault>
    where
        F: Future<Output = Result<T, Fault>>,
    {
        self.settled(caller, false, run).await
    }

    /// As [`Bridge::answer`], for what `run` writes in Kavita: a book that
    /// only passes for rated is looked for before it is run as well, so that
    /// nothing is written of one the caller is then not shown.
    async fn written<T, F>(
        &self,
        caller: &Caller,
        run: impl Fn(Arc<Session>) -> F,
    ) -> Result<T, Fault>
    where
        F: Future<Output = Result<T, Fault>>,
    {
        self.settled(caller, true, run).await
    }

    /// Whether what `reading` finds may be of a series whose rating was
    /// pending until now.
    async fn had_pending(&self, reading: &Reading) -> Result<bool, Fault> {
        if reading.adult {
            return Ok(false);
        }
        match self.unrate_pending(&reading.session).await {
            // It may have failed for that alone, and is asked anew.
            Err(_) if reading.has_moved() => Ok(true),
            pending => pending,
        }
    }

    async fn settled<T, F>(
        &self,
        caller: &Caller,
        writes: bool,
        run: impl Fn(Arc<Session>) -> F,
    ) -> Result<T, Fault>
    where
        F: Future<Output = Result<T, Fault>>,
    {
        let asked = self.people.asked(caller)?;
        for _ in 0..people::TRIES {
            let reading = self.people.reading(&asked).await?;
            if writes && self.had_pending(&reading).await? {
                continue;
            }
            let answer = run(reading.session.clone()).await;
            // A refusal may tell of a book as well: how many pages it has, or
            // that its file is broken.
            let tells = answer
                .as_ref()
                .err()
                .is_none_or(|e| !matches!(e.code, Code::NotFound | Code::NoPerson));
            let had_pending = tells && self.had_pending(&reading).await?;
            // The last thing looked at, so that nothing changes after it.
            if !reading.is_over() && !had_pending {
                return answer;
            }
        }
        Err(asked.unsettled())
    }

    /// The libraries the caller may read.
    pub async fn libraries(&self, caller: &Caller) -> Result<Vec<Library>, Fault> {
        self.answer(caller, |s| async move {
            let s = &*s;
            let found: Vec<KLibrary> = self
                .kavita
                .get(s, "Library/libraries", &[])
                .await
                .map_err(fault)?;
            Ok(found
                .into_iter()
                .map(|l| Library {
                    id: l.id,
                    name: l.name,
                })
                .collect())
        })
        .await
    }

    /// A page of the series the caller may read.
    pub async fn series(&self, caller: &Caller, args: SeriesArgs) -> Result<SeriesPage, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let only = |field, id: Option<i64>| {
                id.map(|id| Statement {
                    comparison: 0,
                    field,
                    value: id.to_string(),
                })
            };
            let statements = [
                only(LIBRARIES_FIELD, args.library),
                only(COLLECTIONS_FIELD, args.collection),
            ]
            .into_iter()
            .flatten()
            .collect();
            series_page(
                &self.kavita,
                s,
                "Series/all-v2",
                statements,
                args.page,
                args.per_page,
            )
            .await
        })
        .await
    }

    /// One page of the series the caller wants to read.
    pub async fn want_to_read(&self, caller: &Caller, args: Paging) -> Result<SeriesPage, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            series_page(
                &self.kavita,
                s,
                "want-to-read/v2",
                Vec::new(),
                args.page,
                args.per_page,
            )
            .await
        })
        .await
    }

    /// Puts a series on what the caller wants to read, or takes it off. Kavita
    /// takes a series its user cannot see onto the list without a word, so
    /// the bridge asks for the series as the caller first.
    pub async fn want(&self, caller: &Caller, args: WantArgs) -> Result<(), Fault> {
        let args = &args;
        self.written(caller, |s| async move {
            let s = &*s;
            self.shown(s, args.series).await?;
            let path = if args.want {
                "want-to-read/add-series"
            } else {
                "want-to-read/remove-series"
            };
            let body = KSeriesIds {
                series_ids: vec![args.series],
            };
            self.kavita.post(s, path, &[], &body).await.map_err(fault)?;
            Ok(())
        })
        .await
    }

    /// Whether a series is on what the caller wants to read. Kavita keeps a
    /// series on the list after its user loses sight of it, so the bridge
    /// asks for the series as the caller first, as [`Self::want`] does.
    pub async fn wanted(&self, caller: &Caller, args: WantedArgs) -> Result<bool, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            self.shown(s, args.series).await?;
            self.kavita
                .get(s, "want-to-read", &[("seriesId", args.series.to_string())])
                .await
                .map_err(fault)
        })
        .await
    }

    /// Whether Kavita shows the session's user a series: not_found if not.
    async fn shown(&self, s: &Session, series: i64) -> Result<(), Fault> {
        self.series_shown(s, series).await.map(drop)
    }

    /// A series, if Kavita shows it to the session's user: not_found if not.
    /// Kavita 0.9.1.4 answers 404 for a series its user may not see, but no
    /// version promises that, so only an answer that is this very series
    /// counts as shown: an empty body, `null`, or another series is not.
    async fn series_shown(&self, s: &Session, series: i64) -> Result<KShown, Fault> {
        let body = self
            .kavita
            .get_body(s, &format!("Series/{series}"), &[])
            .await
            .map_err(fault)?;
        // Only an object naming this series. An empty answer, null, a list
        // (which serde would read into a struct by position) or an object
        // with another id or none is not shown; what is not JSON at all is
        // Kavita failing, as is an object naming its id twice, which a struct
        // refuses rather than read either way.
        if body.iter().all(u8::is_ascii_whitespace) {
            return Err(fault(kavita::Error::NotFound));
        }
        let what = |e: serde_json::Error| storage(format!("a series: {e}"));
        let value: serde_json::Value = serde_json::from_slice(&body).map_err(what)?;
        if !value.is_object() {
            return Err(fault(kavita::Error::NotFound));
        }
        let got: KShown = serde_json::from_slice(&body).map_err(what)?;
        if got.id == Some(series) {
            Ok(got)
        } else {
            Err(fault(kavita::Error::NotFound))
        }
    }

    /// The series whose names hold a text, as the caller may read them.
    pub async fn search(&self, caller: &Caller, args: SearchArgs) -> Result<Vec<Found>, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let query = args.query.trim();
            if query.is_empty() || query.chars().count() > library::MAX_QUERY {
                return Err(Fault::new(
                    Code::BadRange,
                    format!("search for 1 to {} characters", library::MAX_QUERY),
                ));
            }
            // Not Kavita's Search/search, which looks only in the libraries
            // marked to be searched and answers 400 when the person may read
            // none of those: the list of series, filtered on the name, holds
            // every library the person may read.
            let statements = vec![Statement {
                comparison: MATCHES,
                field: SERIES_NAME_FIELD,
                value: query.to_owned(),
            }];
            let found = series_page(
                &self.kavita,
                s,
                "Series/all-v2",
                statements,
                Some(1),
                Some(library::DEFAULT_PER_PAGE),
            )
            .await?;
            Ok(found
                .items
                .into_iter()
                .map(|f| Found {
                    id: f.id,
                    name: f.name,
                    library: f.library,
                    format: f.format,
                })
                .collect())
        })
        .await
    }

    /// The collections the caller may see.
    pub async fn collections(&self, caller: &Caller) -> Result<Vec<Collection>, Fault> {
        self.answer(caller, |s| async move {
            let s = &*s;
            let found: Vec<KCollection> =
                self.kavita.get(s, "Collection", &[]).await.map_err(fault)?;
            Ok(found
                .into_iter()
                .map(|c| Collection {
                    id: c.id,
                    title: c.title,
                    count: count(c.item_count),
                })
                .collect())
        })
        .await
    }

    /// One page of the caller's reading lists.
    pub async fn reading_lists(
        &self,
        caller: &Caller,
        args: Paging,
    ) -> Result<ReadingListPage, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let (page, per_page) = paging(args.page, args.per_page);
            let query = [
                ("PageNumber", page.to_string()),
                ("PageSize", per_page.to_string()),
                ("includePromoted", "true".to_owned()),
            ];
            let reply = self
                .kavita
                .post(s, "ReadingList/lists", &query, &serde_json::json!({}))
                .await
                .map_err(fault)?;
            let more = more_pages(&reply);
            let found: Vec<KReadingList> = reply
                .json()
                .await
                .map_err(|e| storage(format!("a list of reading lists: {}", e.without_url())))?;
            let items = found
                .into_iter()
                .map(|l| ReadingList {
                    id: l.id,
                    title: l.title,
                    count: count(l.item_count),
                })
                .collect();
            Ok(ReadingListPage { items, more })
        })
        .await
    }

    /// A reading list's chapters, in its order.
    pub async fn reading_list(
        &self,
        caller: &Caller,
        args: ReadingListArgs,
    ) -> Result<Vec<ListItem>, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let mut found: Vec<KListItem> = self
                .kavita
                .get(
                    s,
                    "ReadingList/items",
                    &[("readingListId", args.list.to_string())],
                )
                .await
                .map_err(fault)?;
            found.sort_by_key(|i| i.order);
            Ok(found
                .into_iter()
                .map(|i| ListItem {
                    chapter: i.chapter_id,
                    series: i.series_id,
                    series_name: i.series_name,
                    title: i.title,
                    pages: count(i.pages_total),
                    format: format_of(i.series_format),
                })
                .collect())
        })
        .await
    }

    /// A series' volumes and chapters, as the caller may read them.
    pub async fn volumes(&self, caller: &Caller, args: VolumesArgs) -> Result<Vec<Volume>, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let found: Vec<KVolume> = self
                .kavita
                .get(
                    s,
                    "Series/volumes",
                    &[("seriesId", args.series.to_string())],
                )
                .await
                .map_err(fault)?;
            Ok(found
                .into_iter()
                .map(|v| Volume {
                    id: v.id,
                    name: if is_placeholder_volume(v.min_number) {
                        String::new()
                    } else {
                        v.name
                    },
                    chapters: v.chapters.into_iter().map(chapter).collect(),
                })
                .collect())
        })
        .await
    }

    /// Where the caller is in a chapter.
    pub async fn progress(&self, caller: &Caller, args: ChapterArgs) -> Result<Progress, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let found: KProgress = self
                .kavita
                .get(
                    s,
                    "Reader/get-progress",
                    &[("chapterId", args.chapter.to_string())],
                )
                .await
                .map_err(fault)?;
            Ok(Progress {
                chapter: args.chapter,
                page: count(found.page_num),
            })
        })
        .await
    }

    /// Records where the caller is in a chapter.
    pub async fn set_progress(&self, caller: &Caller, args: SetProgressArgs) -> Result<(), Fault> {
        let args = &args;
        self.written(caller, |s| async move {
            let s = &*s;
            let info = self.chapter_info(s, args.chapter).await?;
            // Kavita counts pages read, so the chapter's own count is a place
            // too: read through.
            if args.page > count(info.pages) {
                return Err(past_the_end(args.page, info.pages));
            }
            let body = KSetProgress {
                volume_id: info.volume_id,
                chapter_id: args.chapter,
                page_num: args.page,
                series_id: info.series_id,
                library_id: info.library_id,
            };
            self.kavita
                .post(s, "Reader/progress", &[], &body)
                .await
                .map_err(fault)?;
            Ok(())
        })
        .await
    }

    /// The chapter of a series the caller reads next.
    pub async fn continue_at(&self, caller: &Caller, args: ContinueArgs) -> Result<Chapter, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let found: KChapter = self
                .kavita
                .get(
                    s,
                    "Reader/continue-point",
                    &[("seriesId", args.series.to_string())],
                )
                .await
                .map_err(fault)?;
            Ok(chapter(found))
        })
        .await
    }

    /// A page's image, for the caller. Kavita is asked for the chapter as
    /// the caller first, every time, cache or not.
    pub async fn page(&self, caller: &Caller, args: PageArgs) -> Result<Image, Fault> {
        let args = &args;
        self.answer(caller, |s| async move {
            let s = &*s;
            let info = self.chapter_info(s, args.chapter).await?;
            if args.page >= count(info.pages) {
                return Err(past_the_end(args.page, info.pages));
            }
            match format_of(info.series_format) {
                Format::Pdf => self.pdf_page(s, args.clone(), &info).await,
                Format::Images => {
                    let bytes = self
                        .kavita
                        .bytes(
                            s,
                            "Reader/image",
                            &[
                                ("chapterId", args.chapter.to_string()),
                                ("page", args.page.to_string()),
                            ],
                            MAX_IMAGE,
                        )
                        .await
                        .map_err(fault)?;
                    Ok(Image::Archived(bytes))
                }
                Format::Epub | Format::Other => Err(Fault::new(
                    Code::BadRange,
                    "this chapter is read as text, not as page images",
                )),
            }
        })
        .await
    }

    /// A page of a PDF chapter: from the cache, or drawn from the PDF,
    /// fetched first if need be. The caller is already known to Kavita to
    /// be allowed the chapter.
    async fn pdf_page(
        &self,
        s: &Session,
        args: PageArgs,
        info: &KChapterInfo,
    ) -> Result<Image, Fault> {
        let file = &info.file();
        let name = format!("page-{}-{file}-{}-{}", args.chapter, args.page, self.width);
        if let Some(file) = self.cache.get(&name) {
            let mut bytes = Vec::new();
            tokio::fs::File::from_std(file)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| storage(format!("reading the cache: {e}")))?;
            if let Some(image) = Image::sniff(bytes) {
                return Ok(image);
            }
        }
        // Not fetched whole yet: the page is read from disk, if the library
        // is mounted, or a page that is one JPEG by range, as the caller;
        // only that page is kept.
        if self
            .cache
            .get(&format!("pdf-{}-{file}", args.chapter))
            .is_none()
        {
            if let Some(disk) = self.disk.clone()
                && let Some(image) = self.page_from_disk(disk, &info.answer, &args).await?
            {
                if let Err(e) = self.cache.put_bytes(&name, image.bytes()) {
                    eprintln!("kuri-pub-library: keeping a page: {e}");
                }
                return Ok(image);
            }
            let source = Ranged {
                kavita: &self.kavita,
                session: s,
                chapter: args.chapter,
            };
            if let Some(jpeg) = range::page_jpeg(&source, args.page, range::BUDGET).await {
                let image = Image::Jpeg(jpeg);
                if let Err(e) = self.cache.put_bytes(&name, image.bytes()) {
                    eprintln!("kuri-pub-library: keeping a page: {e}");
                }
                return Ok(image);
            }
        }
        let pdf = self.pdf(s, args.chapter, file).await?;
        let (index, width) = (args.page, self.width);
        let image = tokio::task::spawn_blocking(move || pdf::page_image(&pdf, index, width))
            .await
            .map_err(|e| storage(format!("drawing the page: {e}")))?
            .map_err(|e| match e {
                pdf::Error::NoSuchPage { pages } => past_the_end(index, i64::from(pages)),
                e => storage(e.to_string()),
            })?;
        if let Err(e) = self.cache.put_bytes(&name, image.bytes()) {
            eprintln!("kuri-pub-library: keeping a page: {e}");
        }
        Ok(image)
    }

    /// Page `args.page` of a PDF chapter, read from the library's mount, if
    /// Kavita's answer for the chapter, just asked as the caller, gives its
    /// file and it can be read there whole and unchanged; `None` if not, and
    /// the caller reads through Kavita.
    async fn page_from_disk(
        &self,
        disk: Arc<Disk>,
        chapter: &serde_json::Value,
        args: &PageArgs,
    ) -> Result<Option<Image>, Fault> {
        let chapter = chapter.clone();
        let skip = |why: &dyn std::fmt::Display| {
            eprintln!(
                "kuri-pub-library: chapter {} not read from disk, {why}: through Kavita",
                args.chapter
            );
            Ok(None)
        };
        // Kavita said yes; an answer the bridge cannot use is no reason to
        // fail the page, which Kavita can still give.
        let Ok(chapter) = serde_json::from_value::<KFiles>(chapter) else {
            return skip(&"Kavita's answer names no file the bridge can use");
        };
        let [file] = chapter.files.as_slice() else {
            return skip(&"Kavita gives not one file for it");
        };
        if file.format != PDF_FORMAT {
            return skip(&"Kavita's file for it is not a PDF");
        }
        // Opening walks the mount, which may stall: off the runtime.
        let path = file.file_path.clone();
        let opened = {
            let disk = disk.clone();
            tokio::task::spawn_blocking(move || disk.file(&path)).await
        };
        let on = match opened {
            Ok(Ok(on)) => on,
            Ok(Err(e)) => return skip(&e),
            Err(e) => return skip(&e),
        };
        if on.size() != file.bytes {
            return skip(&"the file is not the size Kavita has for it");
        }
        let (index, width) = (args.page, self.width);
        let drawn = if on.size() < range::SMALLEST {
            // Small: read whole into memory, and drawn from there.
            let whole = on.clone();
            tokio::task::spawn_blocking(move || {
                let bytes = whole.read(0, whole.size()).map_err(|e| e.to_string())?;
                pdf::page_image_of(bytes.into(), index, width).map_err(|e| e.to_string())
            })
            .await
        } else {
            let Some(mini) = range::one_page(&on, index, range::BUDGET, 0).await else {
                return skip(&"the range reader does not follow the file");
            };
            tokio::task::spawn_blocking(move || {
                pdf::page_image_of(mini.into(), 0, width).map_err(|e| e.to_string())
            })
            .await
        };
        let image = match drawn {
            Ok(Ok(image)) => image,
            Ok(Err(e)) => return skip(&e),
            Err(e) => return skip(&e),
        };
        let path = file.file_path.clone();
        let still = tokio::task::spawn_blocking(move || disk.still(&path, &on)).await;
        if !matches!(still, Ok(true)) {
            return skip(&"the file changed while it was read");
        }
        Ok(Some(image))
    }

    /// A chapter's PDF from the cache, open; fetched as `s` if it is not
    /// there. `file` names the file Kavita now holds for the chapter.
    async fn pdf(&self, s: &Session, chapter: i64, file: &str) -> Result<std::fs::File, Fault> {
        let name = format!("pdf-{chapter}-{file}");
        if let Some(file) = self.cache.get(&name) {
            return Ok(file);
        }
        let held = self.fetching.hold(chapter);
        let _fetching = held.lock().lock().await;
        self.fetch(s, chapter, &name).await
    }

    /// How many chapters have a fetch lock now.
    #[doc(hidden)]
    pub fn fetch_locks(&self) -> usize {
        self.fetching.map.lock().expect("fetch locks").len()
    }

    /// Fetches a chapter's PDF into the cache as `name`, unless it is there
    /// already. Called with the chapter's fetch lock held.
    async fn fetch(&self, s: &Session, chapter: i64, name: &str) -> Result<std::fs::File, Fault> {
        if let Some(file) = self.cache.get(name) {
            return Ok(file);
        }
        let part = self.cache.part();
        let fetched = self
            .kavita
            .download(
                s,
                "Reader/pdf",
                &[("chapterId", chapter.to_string())],
                part.path(),
                MAX_PDF,
            )
            .await;
        // A failed or abandoned fetch drops `part`, and its file with it.
        fetched.map_err(fault)?;
        self.cache.put(name, part).map_err(|e| {
            // The path stays here; the caller hears only what failed.
            eprintln!("kuri-pub-library: keeping a PDF: {e}");
            storage("the bridge could not keep the book's file")
        })
    }

    /// What the bridge needs of a chapter, asked as the session's user:
    /// not_found for a chapter of a series it may not see.
    ///
    /// Not Kavita's `Reader/chapter-info`, which for a PDF first copies the
    /// whole file into Kavita's cache: minutes for a scan of gigabytes, on
    /// every chapter's first page, with the page itself read from disk in
    /// under a second. The chapter, its volume and its series are asked
    /// instead, each one lookup; the series as [`Self::shown`] asks it.
    async fn chapter_info(&self, s: &Session, chapter: i64) -> Result<KChapterInfo, Fault> {
        let answer: serde_json::Value = self
            .kavita
            .get(s, "Series/chapter", &[("chapterId", chapter.to_string())])
            .await
            .map_err(fault)?;
        let c: KChapterOf = serde_json::from_value(answer.clone())
            .map_err(|e| storage(format!("a chapter: {e}")))?;
        let v: KVolumeOf = self
            .kavita
            .get(s, "Series/volume", &[("volumeId", c.volume_id.to_string())])
            .await
            .map_err(fault)?;
        let series = self.series_shown(s, v.series_id).await?;
        let file_name = c
            .files
            .first()
            .and_then(|f| f.file_path.rsplit(['/', '\\']).next())
            .unwrap_or_default()
            .to_owned();
        Ok(KChapterInfo {
            volume_id: c.volume_id,
            series_id: v.series_id,
            library_id: series.library_id,
            pages: c.pages,
            series_format: series.format,
            series_name: series.name,
            file_name,
            volume_number: v.name,
            chapter_number: c.range,
            answer,
        })
    }
}

/// One lock per chapter whose PDF is being fetched, so that it is fetched
/// once however many ask at once.
#[derive(Default)]
struct FetchLocks {
    map: std::sync::Mutex<BTreeMap<i64, Arc<Mutex<()>>>>,
}

impl FetchLocks {
    /// A hold on `chapter`'s lock, made if no one holds one.
    fn hold(&self, chapter: i64) -> Held<'_> {
        let mut map = self.map.lock().expect("fetch locks");
        let lock = map.entry(chapter).or_default().clone();
        Held {
            locks: self,
            chapter,
            lock: Some(lock),
        }
    }
}

/// A request's hold on a chapter's lock. Let go however the request ends,
/// finished or cancelled; the last to let go removes the lock.
struct Held<'a> {
    locks: &'a FetchLocks,
    chapter: i64,
    lock: Option<Arc<Mutex<()>>>,
}

impl Held<'_> {
    /// The chapter's lock.
    fn lock(&self) -> &Mutex<()> {
        self.lock.as_ref().expect("held until dropped")
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // Holds are taken and let go only under the map's lock, so when
        // this one goes and only the map's is left, no one else holds it.
        let mut map = self.locks.map.lock().expect("fetch locks");
        drop(self.lock.take());
        if map
            .get(&self.chapter)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            map.remove(&self.chapter);
        }
    }
}

/// Kavita's filter field for "in this library".
const LIBRARIES_FIELD: i32 = 19;
/// Kavita's filter field for "in this collection".
const COLLECTIONS_FIELD: i32 = 7;
/// Kavita's filter field for a series' names.
const SERIES_NAME_FIELD: i32 = 1;
/// Kavita's filter field for a series' age rating.
const AGE_RATING_FIELD: i32 = 4;
/// Kavita's comparison "holds this text": the only one it takes on a name.
const MATCHES: i32 = 7;
/// Kavita's comparison "is one of these", which a comma parts.
const ONE_OF: i32 = 5;

/// One page of a list of series from Kavita's filtered lists.
pub(crate) async fn series_page(
    kavita: &Kavita,
    s: &Session,
    path: &str,
    statements: Vec<Statement>,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<SeriesPage, Fault> {
    let (page, per_page) = paging(page, per_page);
    let filter = Filter {
        statements,
        combination: 1,
        limit_to: 0,
        sort_options: SortOptions {
            sort_field: 1,
            is_ascending: true,
        },
    };
    let query = [
        ("PageNumber", page.to_string()),
        ("PageSize", per_page.to_string()),
    ];
    let reply = kavita.post(s, path, &query, &filter).await.map_err(fault)?;
    let more = more_pages(&reply);
    let found: Vec<KSeries> = reply
        .json()
        .await
        .map_err(|e| storage(format!("a list of series: {}", e.without_url())))?;
    let items = found
        .into_iter()
        .map(|s| Series {
            id: s.id,
            name: s.name,
            library: s.library_id,
            pages: count(s.pages),
            format: format_of(s.format),
        })
        .collect();
    Ok(SeriesPage { items, more })
}

/// A request's page and page size, made sane.
fn paging(page: Option<u32>, per_page: Option<u32>) -> (u32, u32) {
    (
        page.unwrap_or(1).max(1),
        per_page
            .unwrap_or(library::DEFAULT_PER_PAGE)
            .clamp(1, library::MAX_PER_PAGE),
    )
}

/// Whether Kavita's `Pagination` header says a later page holds more.
fn more_pages(reply: &reqwest::Response) -> bool {
    reply
        .headers()
        .get("Pagination")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| serde_json::from_str::<Pagination>(v).ok())
        .is_some_and(|p| p.current_page < p.total_pages)
}

/// Kavita's volume number for chapters that are in no volume, and for
/// specials: not a volume to show.
fn is_placeholder_volume(number: f64) -> bool {
    number.abs() == 100_000.0
}

/// Kavita's chapter number for "none".
const NO_NUMBER: &str = "-100000";

fn chapter(c: KChapter) -> Chapter {
    let title = [c.title.as_str(), c.range.as_str(), c.number.as_str()]
        .into_iter()
        .find(|t| !t.is_empty() && *t != NO_NUMBER)
        .unwrap_or("")
        .to_owned();
    let format = c
        .files
        .first()
        .map(|f| format_of(f.format))
        .unwrap_or(Format::Other);
    Chapter {
        id: c.id,
        title,
        pages: count(c.pages),
        format,
    }
}

/// Kavita's `MangaFormat`.
fn format_of(format: i32) -> Format {
    match format {
        0 | 1 => Format::Images,
        3 => Format::Epub,
        4 => Format::Pdf,
        _ => Format::Other,
    }
}

fn count(n: i64) -> u32 {
    u32::try_from(n.max(0)).unwrap_or(u32::MAX)
}

fn past_the_end(page: u32, pages: i64) -> Fault {
    Fault::new(
        Code::BadRange,
        format!("page {page} is past the last; the chapter has {pages}"),
    )
}

pub(crate) fn storage(detail: impl Into<String>) -> Fault {
    Fault::new(Code::Storage, detail)
}

/// A Kavita error as the caller is told it. Nothing in it holds a key.
pub(crate) fn fault(e: kavita::Error) -> Fault {
    match e {
        kavita::Error::NotFound => Fault::new(
            Code::NotFound,
            "no such book here, or not this person's to read",
        ),
        kavita::Error::Refused => Fault::new(Code::NoPerson, e.to_string()),
        e => storage(e.to_string()),
    }
}

pub(crate) fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

fn args<T: Args>(value: Value) -> Result<T, AppError> {
    kuri_pub::args::read(value).map_err(|e| AppError::BadArgs(e.to_string()))
}

fn reply<T: Serialize>(value: Result<T, Fault>) -> Result<Value, AppError> {
    kuri_link::to_value(&value.map_err(failed)?)
}

impl Service for Bridge {
    fn call(
        self: Arc<Self>,
        caller: Caller,
        method: String,
        value: Value,
    ) -> BoxFuture<'static, Result<Value, AppError>> {
        Box::pin(async move {
            self.admits(&caller, &method)?;
            match method.as_str() {
                library::LIBRARIES => {
                    let Empty {} = args(value)?;
                    reply(self.libraries(&caller).await)
                }
                library::SERIES => reply(self.series(&caller, args(value)?).await),
                library::VOLUMES => reply(self.volumes(&caller, args(value)?).await),
                library::PROGRESS => reply(self.progress(&caller, args(value)?).await),
                library::SET_PROGRESS => reply(self.set_progress(&caller, args(value)?).await),
                library::CONTINUE => reply(self.continue_at(&caller, args(value)?).await),
                library::SEARCH => reply(self.search(&caller, args(value)?).await),
                library::WANT_TO_READ => reply(self.want_to_read(&caller, args(value)?).await),
                library::WANT => reply(self.want(&caller, args(value)?).await),
                library::WANTED => reply(self.wanted(&caller, args(value)?).await),
                library::COLLECTIONS => {
                    let Empty {} = args(value)?;
                    reply(self.collections(&caller).await)
                }
                library::READING_LISTS => reply(self.reading_lists(&caller, args(value)?).await),
                library::READING_LIST => reply(self.reading_list(&caller, args(value)?).await),
                library::RULES => {
                    let Empty {} = args(value)?;
                    reply(self.rules().await)
                }
                library::SET_RULES => reply(self.set_rules(args(value)?).await),
                library::UNRATED => reply(self.unrated(args(value)?).await),
                library::RATE => reply(self.rate(args(value)?).await),
                library::CHECK => {
                    let Empty {} = args(value)?;
                    reply(self.check().await)
                }
                library::FOLDERS => {
                    let Empty {} = args(value)?;
                    reply(self.folders().await)
                }
                library::ADD_LIBRARY => reply(self.add_library(args(value)?).await),
                FORGET => reply(self.forget(args(value)?).await),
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
            if method != library::PAGE {
                return Err(AppError::NoSuchMethod(method));
            }
            self.admits(&caller, &method)?;
            let image = self.page(&caller, args(value)?).await.map_err(failed)?;
            let run: OpenHandler = Box::new(move |mut io: Duplex| {
                Box::pin(async move {
                    if io.send.write_all(image.bytes()).await.is_ok() {
                        let _ = io.send.shutdown().await;
                    }
                })
            });
            Ok(run)
        })
    }

    fn method_names(&self) -> Vec<String> {
        library::CALLS
            .iter()
            .chain(library::OPENS.iter())
            .map(|m| (*m).to_owned())
            .collect()
    }
}

// What the bridge reads from Kavita and sends it; the rest of each reply is
// left unread.

/// A field Kavita may leave out or send as `null`, either read as empty.
fn or_empty<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct KLibrary {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KSeries {
    id: i64,
    name: String,
    library_id: i64,
    #[serde(default)]
    pages: i64,
    #[serde(default)]
    format: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KVolume {
    id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    name: String,
    #[serde(default)]
    min_number: f64,
    #[serde(default, deserialize_with = "or_empty")]
    chapters: Vec<KChapter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KChapter {
    id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    title: String,
    #[serde(default, deserialize_with = "or_empty")]
    range: String,
    #[serde(default, deserialize_with = "or_empty")]
    number: String,
    #[serde(default)]
    pages: i64,
    #[serde(default, deserialize_with = "or_empty")]
    files: Vec<KFile>,
}

#[derive(Deserialize)]
struct KFile {
    #[serde(default)]
    format: i32,
}

/// A chapter as the bridge knows it, from [`Bridge::chapter_info`].
struct KChapterInfo {
    volume_id: i64,
    series_id: i64,
    library_id: i64,
    pages: i64,
    series_format: i32,
    series_name: String,
    file_name: String,
    volume_number: String,
    chapter_number: String,
    /// Kavita's whole answer for the chapter, which names its file.
    answer: serde_json::Value,
}

/// What Kavita's `Series/chapter` gives that the bridge reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KChapterOf {
    volume_id: i64,
    #[serde(default)]
    pages: i64,
    #[serde(default, deserialize_with = "or_empty")]
    range: String,
    #[serde(default, deserialize_with = "or_empty")]
    files: Vec<KFileOf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KFileOf {
    #[serde(default, deserialize_with = "or_empty")]
    file_path: String,
}

/// What Kavita's `Series/volume` gives that the bridge reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KVolumeOf {
    series_id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    name: String,
}

/// A series as [`Bridge::series_shown`] reads it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KShown {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    library_id: i64,
    #[serde(default)]
    format: i32,
    #[serde(default, deserialize_with = "or_empty")]
    name: String,
}

impl KChapterInfo {
    /// A name for the file Kavita holds for the chapter now, kept in the
    /// names of what the cache derives from it. A chapter's id names
    /// another book once Kavita's database is rebuilt, but not with the
    /// same library, series, volume, file name and pages; nor is a file
    /// replaced in place with the same pages and name often. FNV-1a, so the
    /// name is the same in every build.
    fn file(&self) -> String {
        let text = format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
            self.library_id,
            self.series_id,
            self.volume_id,
            self.pages,
            self.series_format,
            self.series_name,
            self.file_name,
            self.volume_number,
            self.chapter_number,
        );
        let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        format!("{hash:016x}")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KCollection {
    id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    title: String,
    #[serde(default)]
    item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KReadingList {
    id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    title: String,
    #[serde(default)]
    item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KListItem {
    #[serde(default)]
    order: i64,
    chapter_id: i64,
    series_id: i64,
    #[serde(default, deserialize_with = "or_empty")]
    series_name: String,
    #[serde(default, deserialize_with = "or_empty")]
    title: String,
    #[serde(default)]
    pages_total: i64,
    #[serde(default)]
    series_format: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KSeriesIds {
    series_ids: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KProgress {
    #[serde(default)]
    page_num: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KSetProgress {
    volume_id: i64,
    chapter_id: i64,
    page_num: u32,
    series_id: i64,
    library_id: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Filter {
    statements: Vec<Statement>,
    combination: i32,
    limit_to: i32,
    sort_options: SortOptions,
}

#[derive(Serialize)]
pub(crate) struct Statement {
    comparison: i32,
    field: i32,
    value: String,
}

impl Statement {
    /// The series whose age rating is one of `ratings`.
    pub(crate) fn rated(ratings: &[i32]) -> Statement {
        Statement {
            comparison: ONE_OF,
            field: AGE_RATING_FIELD,
            value: ratings
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SortOptions {
    sort_field: i32,
    is_ascending: bool,
}

/// Kavita's `MangaFormat` for a PDF.
const PDF_FORMAT: i32 = 4;

/// What Kavita gives of a chapter's files.
#[derive(Deserialize)]
struct KFiles {
    #[serde(default)]
    files: Vec<KDiskFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KDiskFile {
    file_path: String,
    bytes: u64,
    format: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    current_page: u32,
    total_pages: u32,
}

/// A chapter's PDF in Kavita, read by range as one person.
struct Ranged<'a> {
    kavita: &'a Kavita,
    session: &'a Session,
    chapter: i64,
}

impl range::Source for Ranged<'_> {
    async fn read(&self, want: Want) -> Option<Got> {
        self.kavita
            .range(
                self.session,
                "Reader/pdf",
                &[("chapterId", self.chapter.to_string())],
                want,
            )
            .await
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// What was found is dropped if what the person may read changed while it
    /// was looked for, however shortly before the end; but not for ever.
    #[tokio::test]
    async fn an_answer_that_changed_on_the_way_is_looked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path(), 1).unwrap();
        let nowhere = Kavita::new("http://127.0.0.1:1").unwrap();
        let persons = crate::config::parse_persons("ana ANA-KEY\n").unwrap();
        let bridge = Bridge::new(nowhere, persons, cache, 1);
        bridge.people.left_alone("ana");
        let text = |s: &str| Value::Text(s.into());
        let ana = Caller {
            origin: kuri_link::Origin::InProcess,
            claims: Value::Map(vec![
                (text("person"), text("ana")),
                (text("household"), Value::Bool(true)),
                (text("minor"), Value::Bool(false)),
            ]),
        };
        for (changes, answer) in [(0, Ok(1)), (2, Ok(3)), (u32::MAX, Err(Code::Storage))] {
            let runs = Cell::new(0);
            let found = bridge.answer(&ana, |_| async {
                runs.set(runs.get() + 1);
                if runs.get() <= changes {
                    bridge.people.rules_changed();
                }
                Ok(runs.get())
            });
            assert_eq!(found.await.map_err(|e| e.code), answer);
        }
    }
}
