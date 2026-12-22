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
//!
//! **Who reads what** is for the home's owners to say: [`RULES`],
//! [`SET_RULES`], [`UNRATED`] and [`RATE`] are theirs. They are answered for
//! the home and not for the person: they show every library and series there
//! is, whoever may read it. A person who asks for one and is not an owner is
//! refused with [`Code::ReadOnly`](crate::Code::ReadOnly).
//!
//! **Setting it up** is setup's, with [`CHECK`], [`FOLDERS`],
//! [`ADD_LIBRARY`] and [`FORGET`](crate::forget::FORGET). Until it is set
//! up, whatever a person asks to read is refused with
//! [`Code::NotReady`](crate::Code::NotReady).

use serde::{Deserialize, Deserializer, Serialize};

use crate::forget::FORGET;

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

/// Which libraries there are, who reads each and what a minor is kept from:
/// [`Empty`](crate::methods::Empty) → [`Rules`].
pub const RULES: &str = "rules";
/// Changes that, in what is said of it and in nothing else:
/// [`SetRulesArgs`] → [`Rules`], as they are then. Whoever reads the library
/// already has it with their next request.
pub const SET_RULES: &str = "set_rules";
/// One page of the series no one has rated yet, in every library: [`Paging`]
/// → [`SeriesPage`]. One that is rated is on no page after that, and those
/// behind it move up.
pub const UNRATED: &str = "unrated";
/// Gives a series an age rating, in place of any it had: [`RateArgs`] → ().
/// It stays, whatever the series' files say of themselves.
pub const RATE: &str = "rate";

/// Whether the library answers and is set up:
/// [`Empty`](crate::methods::Empty) → [`Checked`]. What the reading server
/// needs first the bridge does when it is asked this, and says what it could
/// not.
pub const CHECK: &str = "check";
/// The libraries there are, with their folders:
/// [`Empty`](crate::methods::Empty) → `Vec<LibraryFolders>`.
pub const FOLDERS: &str = "folders";
/// Makes a library of a folder in the books share: [`AddLibraryArgs`] →
/// [`LibraryFolders`]. Asked again with the same name and folder, it answers
/// with the library there is.
pub const ADD_LIBRARY: &str = "add_library";

/// Every call (one request, one reply).
pub const CALLS: [&str; 21] = [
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
    RULES,
    SET_RULES,
    UNRATED,
    RATE,
    CHECK,
    FOLDERS,
    ADD_LIBRARY,
    FORGET,
];

/// Every method opened as a stream.
pub const OPENS: [&str; 1] = [PAGE];

/// The most series one [`SERIES`] reply holds.
pub const MAX_PER_PAGE: u32 = 200;
/// How many series a [`SERIES`] reply holds when the request does not say.
pub const DEFAULT_PER_PAGE: u32 = 50;
/// The longest text [`SEARCH`] takes, in characters.
pub const MAX_QUERY: usize = 200;
/// The longest name [`ADD_LIBRARY`] gives a library, in characters.
pub const MAX_LIBRARY_NAME: usize = 100;
/// The longest path of a folder [`ADD_LIBRARY`] takes, in bytes.
pub const MAX_FOLDER: usize = 1024;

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

/// Who reads which library, and what a minor is kept from: the reply of
/// [`RULES`] and of [`SET_RULES`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// Every library the reading server has, and every one there is a rule
    /// for that it no longer has; by name.
    pub libraries: Vec<LibraryRule>,
    /// The highest age rating a minor may read: one of [`Rules::ratings`], or
    /// lower than all of them, and then they read nothing that is rated.
    pub minor_age_rating: i32,
    /// Whether a minor is shown a series that has no age rating.
    pub minor_unrated: bool,
    /// The age ratings there are, from the lowest.
    pub ratings: Vec<AgeRating>,
}

/// Who reads one library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryRule {
    /// The reading server's id; absent if it has no library by this name.
    /// Until it has one again, or `readers` is [`Readers::Nobody`], whoever
    /// is to read it is not made a reader of anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    /// Its name.
    pub name: String,
    /// Who reads it.
    pub readers: Readers,
}

/// Who among those the library was given to reads one of its libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readers {
    /// No one: a library no rule names is no one's either.
    Nobody,
    /// Adults, and no minor.
    Adults,
    /// Minors too, up to the age rating they may read.
    Everyone,
    /// A word this contract does not know. No request may say it.
    #[serde(other)]
    Other,
}

/// An age rating of the reading server's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgeRating {
    /// Its number: a higher one is for older readers.
    pub rating: i32,
    /// What it is called.
    pub title: String,
}

/// What [`SET_RULES`] changes. What is left out stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetRulesArgs {
    /// Who reads each of these libraries from now on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub libraries: Vec<SetReaders>,
    /// The highest age rating a minor may read, one of [`Rules::ratings`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_age_rating: Option<i32>,
    /// Whether a minor is shown a series that has no age rating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor_unrated: Option<bool>,
}

/// Who is to read one library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetReaders {
    /// The library, by its name in [`Rules::libraries`].
    pub name: String,
    /// Who reads it.
    #[serde(deserialize_with = "known")]
    pub readers: Readers,
}

/// Readers a request asks for: a word nobody knows is no one to give a
/// library to, and passing it over would leave them who they were.
fn known<'de, D: Deserializer<'de>>(asked: D) -> Result<Readers, D::Error> {
    match Readers::deserialize(asked)? {
        Readers::Other => Err(serde::de::Error::custom(
            "readers is nobody, adults or everyone",
        )),
        readers => Ok(readers),
    }
}

/// Arguments of [`RATE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateArgs {
    /// Which series.
    pub series: i64,
    /// Its age rating from now on, one of [`Rules::ratings`].
    pub rating: i32,
}

/// What [`CHECK`] answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// Whether the library is set up. Until it is, no one reads.
    pub ready: bool,
    /// The reading server's version, if it answers and says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// What is in the way, of setting it up or of what it does once it is;
    /// absent if nothing is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<Need>,
}

/// Something the library needs, and does not get by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Need {
    /// What it is.
    pub what: Needed,
    /// The same for the owner, and what to do about it.
    pub detail: String,
}

/// What a library that is not set up may need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needed {
    /// The reading server does not answer. It may be starting: ask again.
    Server,
    /// The reading server has an admin the bridge does not know, and the
    /// bridge makes itself one only in a server that has none.
    Admin,
    /// A first library: [`ADD_LIBRARY`].
    Library,
    /// Something this contract does not know.
    #[serde(other)]
    Other,
}

/// Arguments of [`ADD_LIBRARY`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddLibraryArgs {
    /// What the library is called, 1 to [`MAX_LIBRARY_NAME`] characters.
    pub name: String,
    /// Its folder, by its path on the machine that stores the files, at most
    /// [`MAX_FOLDER`] bytes: the books share, or a folder in it.
    pub folder: String,
}

/// A library and its folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFolders {
    /// The reading server's id.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// Its folders in the books share, by their paths on the machine that
    /// stores the files.
    pub folders: Vec<String>,
    /// Its folders that are not in the books share, as far as the bridge
    /// knows, by their paths where the reading server runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elsewhere: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readers_nobody_knows_are_read_in_a_reply_and_refused_in_a_request() {
        let rule = |readers: &str| {
            let fields = [("name", "Comics"), ("readers", readers)];
            let fields = fields.map(|(k, v)| (k.into(), v.into()));
            ciborium::Value::Map(fields.into())
        };
        let asked = |readers| rule(readers).deserialized::<SetReaders>();
        let told = |readers| rule(readers).deserialized::<LibraryRule>().unwrap();
        assert_eq!(asked("adults").unwrap().readers, Readers::Adults);
        assert_eq!(told("adults").readers, Readers::Adults);
        assert_eq!(told("teens").readers, Readers::Other);
        for word in ["teens", "other"] {
            let refused = asked(word).unwrap_err().to_string();
            assert!(refused.contains("nobody, adults or everyone"), "{refused}");
        }
    }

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
