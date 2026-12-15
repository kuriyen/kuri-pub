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

/// The libraries the person may read: () → `Vec<Library>`.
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
/// Records where the person is in a chapter: [`Progress`] → ().
pub const SET_PROGRESS: &str = "set_progress";
/// The chapter of a series the person reads next: [`ContinueArgs`] →
/// [`Chapter`].
pub const CONTINUE: &str = "continue";

/// Every call (one request, one reply).
pub const CALLS: [&str; 6] = [LIBRARIES, SERIES, VOLUMES, PROGRESS, SET_PROGRESS, CONTINUE];

/// Every method opened as a stream.
pub const OPENS: [&str; 1] = [PAGE];

/// The most series one [`SERIES`] reply holds.
pub const MAX_PER_PAGE: u32 = 200;
/// How many series a [`SERIES`] reply holds when the request does not say.
pub const DEFAULT_PER_PAGE: u32 = 50;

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
pub struct SeriesArgs {
    /// Only this library's series; all the person may read if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<i64>,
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
pub struct PageArgs {
    /// Which chapter.
    pub chapter: i64,
    /// Which page, from 0; past the last is
    /// [`Code::BadRange`](crate::Code::BadRange).
    pub page: u32,
}

/// Arguments of [`PROGRESS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterArgs {
    /// Which chapter.
    pub chapter: i64,
}

/// Where the person is in a chapter: the reply of [`PROGRESS`] and the
/// argument of [`SET_PROGRESS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    /// Which chapter.
    pub chapter: i64,
    /// The page they are on, from 0; 0 for a chapter not yet opened.
    pub page: u32,
}

/// Arguments of [`CONTINUE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContinueArgs {
    /// Which series.
    pub series: i64,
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
