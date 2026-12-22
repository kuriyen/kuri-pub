//! The methods of app `pub-library`, pub's library: their names, arguments
//! and results.
//!
//! The library is a reading server's, served through a bridge
//! (`kuri-pub-library`) that answers as the caller's person: every method
//! reads what that person may read and keeps what they keep (where they
//! are in a book), and a device paired for no one is refused with
//! [`Code::NoPerson`](crate::Code::NoPerson). A book the person may not
//! read is [`Code::NotFound`](crate::Code::NotFound), as one that does not
//! exist is.
//!
//! Ids are the reading server's, opaque to a client: it gets them from one
//! reply and passes them back in a later request, and keeps none across a
//! change of the server.
//!
//! Replies are read as written, as in [`crate::methods`]: a client skips
//! what it does not know, so a [`Format`] it has never seen is
//! [`Format::Other`].
//!
//! A page is bulk data, so it comes on a stream: [`PAGE`] is opened with
//! [`PageArgs`], and the bridge writes the page's image and closes. A page
//! of a PDF is a JPEG or a PNG; a page of a comic archive is the image as
//! the archive holds it (JPEG, PNG, WebP, GIF). Either is told apart by its
//! first bytes. A refusal (no such page, not the person's) is a fault on
//! the open, never a stream that ends early.

use serde::{Deserialize, Serialize};

/// The Kuri Link app the bridge serves.
pub const APP: &str = "pub-library";

/// The libraries the person may read: [`Empty`](crate::methods::Empty) →
/// `Vec<Library>`.
pub const LIBRARIES: &str = "libraries";
/// One page of the series in a library, or in all of them:
/// [`SeriesArgs`] → [`SeriesPage`].
pub const SERIES: &str = "series";
/// A series' volumes and their chapters: [`VolumesArgs`] → `Vec<Volume>`.
pub const VOLUMES: &str = "volumes";
/// Opens a stream that carries one page's image: [`PageArgs`].
pub const PAGE: &str = "page";
/// Where the person is in a chapter: [`ChapterArgs`] → [`Progress`].
pub const PROGRESS: &str = "progress";
/// Records where the person is in a chapter: [`SetProgressArgs`] → ().
pub const SET_PROGRESS: &str = "set_progress";
/// The chapter of a series the person reads next: [`ContinueArgs`] →
/// [`Chapter`].
pub const CONTINUE: &str = "continue";

/// The series whose names hold a text: [`SearchArgs`] → `Vec<Found>`.
pub const SEARCH: &str = "search";
/// One page of the series the person wants to read: [`Paging`] →
/// [`SeriesPage`].
pub const WANT_TO_READ: &str = "want_to_read";
/// Puts a series on what the person wants to read, or takes it off:
/// [`WantArgs`] → ().
pub const WANT: &str = "want";
/// Whether a series is on what the person wants to read: [`WantedArgs`] →
/// `bool`. A series the person may not read is not found, list or not.
pub const WANTED: &str = "wanted";
/// The collections the person may see: [`Empty`](crate::methods::Empty) →
/// `Vec<Collection>`. A collection's series are [`SERIES`] with
/// [`SeriesArgs::collection`].
pub const COLLECTIONS: &str = "collections";
/// One page of the person's reading lists: [`Paging`] →
/// [`ReadingListPage`].
pub const READING_LISTS: &str = "reading_lists";
/// A reading list's chapters, in its order: [`ReadingListArgs`] →
/// `Vec<ListItem>`, all in one reply, as the reading server gives them.
pub const READING_LIST: &str = "reading_list";

/// Every call (one request, one reply).
pub const CALLS: [&str; 13] = [
    LIBRARIES,
    SERIES,
    VOLUMES,
    PROGRESS,
    SET_PROGRESS,
    CONTINUE,
    SEARCH,
    WANT_TO_READ,
    WANT,
    WANTED,
    COLLECTIONS,
    READING_LISTS,
    READING_LIST,
];

/// Every method opened as a stream.
pub const OPENS: [&str; 1] = [PAGE];

/// The most series one [`SERIES`] reply holds.
pub const MAX_PER_PAGE: u32 = 200;
/// How many series a [`SERIES`] reply holds when the request does not say.
pub const DEFAULT_PER_PAGE: u32 = 50;
/// The longest text [`SEARCH`] takes, in characters.
pub const MAX_QUERY: usize = 200;

/// A library the person may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    /// The reading server's id.
    pub id: i64,
    /// Its name, as the home gave it.
    pub name: String,
}

/// Arguments of [`SERIES`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesArgs {
    /// Only this library's series; all the person may read if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<i64>,
    /// Only this collection's series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<i64>,
    /// Which page of the list, from 1; the first if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// How many series a page holds: [`DEFAULT_PER_PAGE`] if absent, at
    /// most [`MAX_PER_PAGE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
}

/// A reply of [`SERIES`]: series in the server's order (by name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesPage {
    /// This page's series.
    pub items: Vec<Series>,
    /// Whether a next page has more.
    pub more: bool,
}

/// A series: one work, in one or more volumes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    /// The reading server's id.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// The library it is in.
    pub library: i64,
    /// Pages in all its volumes.
    pub pages: u32,
    /// How its files are read.
    pub format: Format,
}

/// How a series' or chapter's files are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Pages are images: a comic archive or a folder of images.
    Images,
    /// A PDF, read page by page as images.
    Pdf,
    /// An EPUB, read as text.
    Epub,
    /// A format this contract does not know.
    #[serde(other)]
    Other,
}

/// Arguments of [`VOLUMES`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumesArgs {
    /// Which series.
    pub series: i64,
}

/// A volume of a series, with its chapters in reading order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    /// The reading server's id.
    pub id: i64,
    /// Its name; empty for the files of a series that are in no volume.
    pub name: String,
    /// Its chapters, in reading order.
    pub chapters: Vec<Chapter>,
}

/// A chapter: the unit that is read, one file or part of one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// The reading server's id.
    pub id: i64,
    /// Its title; empty if it has none of its own.
    pub title: String,
    /// How many pages it has; a page is `0..pages`.
    pub pages: u32,
    /// How it is read.
    pub format: Format,
}

/// Arguments of [`PAGE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageArgs {
    /// Which chapter.
    pub chapter: i64,
    /// Which page, from 0; past the last is
    /// [`Code::BadRange`](crate::Code::BadRange).
    pub page: u32,
}

/// Arguments of [`PROGRESS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChapterArgs {
    /// Which chapter.
    pub chapter: i64,
}

/// Where the person is in a chapter: the reply of [`PROGRESS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// Which chapter.
    pub chapter: i64,
    /// The page they are on, from 0; 0 for a chapter not yet opened. The
    /// chapter's number of pages, one past its last page, when they have
    /// read it through.
    pub page: u32,
}

/// Arguments of [`SET_PROGRESS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProgressArgs {
    /// Which chapter.
    pub chapter: i64,
    /// The page they are on, as [`Progress::page`] says it. A chapter is
    /// read through when its number of pages is written, and only then, so a
    /// client writes that once the last page has been read.
    pub page: u32,
}

/// Arguments of [`CONTINUE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContinueArgs {
    /// Which series.
    pub series: i64,
}

/// What [`SEARCH`] looks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    /// Text a series' name holds, at most [`MAX_QUERY`] characters.
    pub query: String,
}

/// A series found by [`SEARCH`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// The series' id.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// The library it is in.
    pub library: i64,
    /// How its files are read.
    pub format: Format,
}

/// Which page of a list, for the lists that are not of one library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paging {
    /// Which page of the list, from 1; the first if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// How many a page holds: [`DEFAULT_PER_PAGE`] if absent, at most
    /// [`MAX_PER_PAGE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
}

/// What [`WANT`] does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WantArgs {
    /// The series.
    pub series: i64,
    /// On the list if true, off it if false.
    pub want: bool,
}

/// Which series [`WANTED`] asks about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WantedArgs {
    /// The series.
    pub series: i64,
}

/// A collection of series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    /// The reading server's id.
    pub id: i64,
    /// Its title.
    pub title: String,
    /// How many series it holds, as the reading server counts them.
    pub count: u32,
}

/// A reading list: chapters, of any series, in an order of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingList {
    /// The reading server's id.
    pub id: i64,
    /// Its title.
    pub title: String,
    /// How many chapters it holds.
    pub count: u32,
}

/// One page of reading lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingListPage {
    /// The lists on this page.
    pub items: Vec<ReadingList>,
    /// Whether a later page holds more.
    pub more: bool,
}

/// Which reading list [`READING_LIST`] reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadingListArgs {
    /// The list's id.
    pub list: i64,
}

/// A chapter on a reading list, with what is needed to open it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    /// The chapter's id, to read it by.
    pub chapter: i64,
    /// The series it is in.
    pub series: i64,
    /// That series' name.
    pub series_name: String,
    /// The chapter's title.
    pub title: String,
    /// Its pages.
    pub pages: u32,
    /// How its file is read.
    pub format: Format,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_this_contract_does_not_know_reads_as_other() {
        let read = |text: &str| -> Format {
            let mut bytes = Vec::new();
            ciborium::into_writer(&text, &mut bytes).unwrap();
            ciborium::from_reader(bytes.as_slice()).unwrap()
        };
        assert_eq!(read("pdf"), Format::Pdf);
        assert_eq!(read("audio"), Format::Other);
    }
}
