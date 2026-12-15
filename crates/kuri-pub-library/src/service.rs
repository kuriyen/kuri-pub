//! The Kuri Link app `pub-library` ([`kuri_pub::library`]), answered from
//! Kavita as the caller's person.
//!
//! **Who.** The caller's person is what the gateway says in the claims
//! (a gateway pairs a device for a person), and nothing else: never a
//! request's arguments. A device
//! paired for no one, or for a person with no key here, is refused with
//! [`Code::NoPerson`].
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

use std::collections::BTreeMap;
use std::sync::Arc;

use kuri_link::{AppError, BoxFuture, Caller, Duplex, OpenHandler, Person, Service, Value};
use kuri_pub::library::{
    self, Chapter, ChapterArgs, ContinueArgs, Format, Library, PageArgs, Progress, Series,
    SeriesArgs, SeriesPage, Volume, VolumesArgs,
};
use kuri_pub::{Code, Fault};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::cache::Cache;
use crate::config::Persons;
use crate::kavita::{self, Kavita, Session};
use crate::pdf::{self, Image};

/// The largest PDF the bridge fetches: past it, a page is refused.
pub const MAX_PDF: u64 = 2 << 30;
/// The largest page image the bridge takes from Kavita.
pub const MAX_IMAGE: u64 = 64 << 20;

/// The bridge.
pub struct Bridge {
    kavita: Kavita,
    sessions: BTreeMap<Person, Session>,
    cache: Cache,
    width: u32,
    /// One fetch of a chapter's PDF at a time.
    fetching: FetchLocks,
}

impl Bridge {
    /// A bridge to `kavita` for `persons`, keeping files in `cache` and
    /// drawing pages `width` pixels wide.
    pub fn new(kavita: Kavita, persons: Persons, cache: Cache, width: u32) -> Bridge {
        let sessions = persons
            .into_iter()
            .map(|(person, key)| (person, Session::new(key)))
            .collect();
        Bridge {
            kavita,
            sessions,
            cache,
            width,
            fetching: FetchLocks::default(),
        }
    }

    /// The session of the caller's person.
    fn session(&self, caller: &Caller) -> Result<&Session, Fault> {
        let person = caller.person().ok_or_else(|| {
            Fault::new(
                Code::NoPerson,
                "this device is no one's: pair it for a person to read the library",
            )
        })?;
        self.sessions.get(&person).ok_or_else(|| {
            Fault::new(
                Code::NoPerson,
                format!("{person} has no place in the library"),
            )
        })
    }

    /// The libraries the caller may read.
    pub async fn libraries(&self, caller: &Caller) -> Result<Vec<Library>, Fault> {
        let s = self.session(caller)?;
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
    }

    /// A page of the series the caller may read.
    pub async fn series(&self, caller: &Caller, args: SeriesArgs) -> Result<SeriesPage, Fault> {
        let s = self.session(caller)?;
        let page = args.page.unwrap_or(1).max(1);
        let per_page = args
            .per_page
            .unwrap_or(library::DEFAULT_PER_PAGE)
            .clamp(1, library::MAX_PER_PAGE);
        let statements: Vec<Statement> = args
            .library
            .map(|id| Statement {
                comparison: 0,
                field: LIBRARIES_FIELD,
                value: id.to_string(),
            })
            .into_iter()
            .collect();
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
        let reply = self
            .kavita
            .post(s, "Series/all-v2", &query, &filter)
            .await
            .map_err(fault)?;
        let more = reply
            .headers()
            .get("Pagination")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| serde_json::from_str::<Pagination>(v).ok())
            .is_some_and(|p| p.current_page < p.total_pages);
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

    /// A series' volumes and chapters, as the caller may read them.
    pub async fn volumes(&self, caller: &Caller, args: VolumesArgs) -> Result<Vec<Volume>, Fault> {
        let s = self.session(caller)?;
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
    }

    /// Where the caller is in a chapter.
    pub async fn progress(&self, caller: &Caller, args: ChapterArgs) -> Result<Progress, Fault> {
        let s = self.session(caller)?;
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
    }

    /// Records where the caller is in a chapter.
    pub async fn set_progress(&self, caller: &Caller, args: Progress) -> Result<(), Fault> {
        let s = self.session(caller)?;
        let info = self.chapter_info(s, args.chapter).await?;
        if args.page >= count(info.pages).max(1) {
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
    }

    /// The chapter of a series the caller reads next.
    pub async fn continue_at(&self, caller: &Caller, args: ContinueArgs) -> Result<Chapter, Fault> {
        let s = self.session(caller)?;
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
    }

    /// A page's image, for the caller. Kavita is asked for the chapter as
    /// the caller first, every time, cache or not.
    pub async fn page(&self, caller: &Caller, args: PageArgs) -> Result<Image, Fault> {
        let s = self.session(caller)?;
        let info = self.chapter_info(s, args.chapter).await?;
        if args.page >= count(info.pages) {
            return Err(past_the_end(args.page, info.pages));
        }
        match format_of(info.series_format) {
            Format::Pdf => self.pdf_page(s, args, &info.file()).await,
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
    }

    /// A page of a PDF chapter: from the cache, or drawn from the PDF,
    /// fetched first if need be. The caller is already known to Kavita to
    /// be allowed the chapter.
    async fn pdf_page(&self, s: &Session, args: PageArgs, file: &str) -> Result<Image, Fault> {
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
                &part,
                MAX_PDF,
            )
            .await;
        if let Err(e) = fetched {
            let _ = std::fs::remove_file(&part);
            return Err(fault(e));
        }
        self.cache.put(name, &part).map_err(|e| {
            // The path stays here; the caller hears only what failed.
            eprintln!("kuri-pub-library: keeping a PDF: {e}");
            let _ = std::fs::remove_file(&part);
            storage("the bridge could not keep the book's file")
        })
    }

    /// Kavita's version, asked as any one person; logged if it is not the
    /// one the bridge is tested with.
    pub async fn check_version(&self) -> Result<String, Fault> {
        let Some(s) = self.sessions.values().next() else {
            return Err(Fault::new(Code::NoPerson, "no person has a key"));
        };
        let version = self.kavita.version(s).await.map_err(fault)?;
        if version != kavita::TESTED_VERSION {
            eprintln!(
                "kuri-pub-library: Kavita is {version}; the bridge is tested with {}",
                kavita::TESTED_VERSION
            );
        }
        Ok(version)
    }

    async fn chapter_info(&self, s: &Session, chapter: i64) -> Result<KChapterInfo, Fault> {
        self.kavita
            .get(
                s,
                "Reader/chapter-info",
                &[("chapterId", chapter.to_string())],
            )
            .await
            .map_err(fault)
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

fn storage(detail: impl Into<String>) -> Fault {
    Fault::new(Code::Storage, detail)
}

/// A Kavita error as the caller is told it. Nothing in it holds a key.
fn fault(e: kavita::Error) -> Fault {
    match e {
        kavita::Error::NotFound => Fault::new(
            Code::NotFound,
            "no such book here, or not this person's to read",
        ),
        kavita::Error::Refused => Fault::new(Code::NoPerson, e.to_string()),
        e => storage(e.to_string()),
    }
}

fn failed(f: Fault) -> AppError {
    AppError::Failed(f.to_string())
}

fn args<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, AppError> {
    kuri_link::from_value(value)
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
            match method.as_str() {
                library::LIBRARIES => reply(self.libraries(&caller).await),
                library::SERIES => {
                    let a = if value == Value::Null {
                        SeriesArgs::default()
                    } else {
                        args(value)?
                    };
                    reply(self.series(&caller, a).await)
                }
                library::VOLUMES => reply(self.volumes(&caller, args(value)?).await),
                library::PROGRESS => reply(self.progress(&caller, args(value)?).await),
                library::SET_PROGRESS => reply(self.set_progress(&caller, args(value)?).await),
                library::CONTINUE => reply(self.continue_at(&caller, args(value)?).await),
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KChapterInfo {
    volume_id: i64,
    series_id: i64,
    library_id: i64,
    #[serde(default)]
    pages: i64,
    #[serde(default)]
    series_format: i32,
    #[serde(default, deserialize_with = "or_empty")]
    series_name: String,
    #[serde(default, deserialize_with = "or_empty")]
    file_name: String,
    #[serde(default, deserialize_with = "or_empty")]
    volume_number: String,
    #[serde(default, deserialize_with = "or_empty")]
    chapter_number: String,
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
struct Statement {
    comparison: i32,
    field: i32,
    value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SortOptions {
    sort_field: i32,
    is_ascending: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    current_page: u32,
    total_pages: u32,
}
