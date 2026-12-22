//! The methods of app `pub-drive`, pub's drive: their names, arguments and
//! results (docs/drive.md).
//!
//! The drive is a home's files, in the folders the home names as places,
//! served by a server (`kuri-pub-drive`) on the machine that stores them. It
//! answers as the caller's person, whom the gateway names: a device paired
//! for no one is refused with [`Code::NoPerson`](crate::Code::NoPerson). A
//! place the person may not read, and anything in it, is
//! [`Code::NotFound`](crate::Code::NotFound), as what does not exist is; one
//! they may read and not change refuses a change with
//! [`Code::ReadOnly`](crate::Code::ReadOnly).
//!
//! A path is relative to its place, `/`-separated, each segment by the
//! depot's segment rule ([`check_path`]); the folder at the top of a place
//! is the empty path. Nothing is replaced unseen: a change names the
//! [`Entry::tag`] of what it changes, and is
//! [`Code::Conflict`](crate::Code::Conflict) if that changed since.
//!
//! A file's bytes are bulk data, so they come on streams, as the depot's
//! do: [`GET`] is opened with [`GetArgs`] and the server writes the bytes
//! and closes; [`PUT`] is opened with [`PutArgs`], the client writes
//! exactly `size` bytes and closes its side, and the server answers one
//! [`PutResult`]. A refusal known before any byte moves is a fault on the
//! open.
//!
//! **Which folders are places** is for the home's owners to say, from the app
//! or the setup page: [`ALL_PLACES`], [`ROOTS`], [`BROWSE`], [`ADD_PLACE`],
//! [`CHANGE_PLACE`] and [`REMOVE_PLACE`] answer them alone, and refuse anyone
//! else of the household with [`Code::ReadOnly`](crate::Code::ReadOnly)
//! whatever the arguments are. A fresh drive has no place and shares
//! nothing.
//!
//! **Which folders are the library's** is for setup to say, with
//! [`LIBRARY_FOLDERS`]. No place meets one of them, whoever reads it: that is
//! [`Code::NotApart`](crate::Code::NotApart). A drive that was never told
//! refuses everything else with [`Code::NotReady`](crate::Code::NotReady).
//!
//! Replies are read as written, as in [`crate::methods`]: a client skips
//! what it does not know, so a [`PlaceKind`] it has never seen is
//! [`PlaceKind::Other`], and a [`Group`] [`Group::Other`].

use serde::{Deserialize, Deserializer, Serialize};
use unicode_normalization::is_nfc;

use crate::methods::FaultBody;
use crate::names::{MAX_NAME, MAX_PATH, check_segment};
use crate::{Code, Fault};

/// The Kuri Link app the drive serves.
pub const APP: &str = "pub-drive";

/// The places the person may read: [`Empty`](crate::methods::Empty) →
/// `Vec<Place>`.
pub const PLACES: &str = "places";
/// One page of a folder's entries: [`ListArgs`] → [`EntryPage`].
pub const LIST: &str = "list";
/// One entry: [`PathArgs`] → [`Entry`].
pub const STAT: &str = "stat";
/// Opens a stream that carries a file's bytes: [`GetArgs`]. A file that was
/// changed or cut short meanwhile comes short, and the stream ends as any
/// other does, so its reader counts the bytes against [`Entry::size`].
pub const GET: &str = "get";
/// Opens a stream that takes a file's bytes: [`PutArgs`], answered by one
/// [`PutResult`].
pub const PUT: &str = "put";
/// Makes a folder: [`PathArgs`] → [`Entry`].
pub const MKDIR: &str = "mkdir";
/// Moves or renames within a place: [`MoveArgs`] → [`Entry`] at `to`.
pub const MOVE: &str = "move";
/// Moves a file or folder to its place's trash: [`RemoveArgs`] →
/// [`Removed`].
pub const REMOVE: &str = "remove";
/// One page of a place's trash, newest first: [`TrashArgs`] →
/// [`TrashPage`].
pub const TRASH: &str = "trash";
/// Puts back what was removed, where it was: [`RestoreArgs`] → [`Entry`].
pub const RESTORE: &str = "restore";

/// Every place, as an owner sees it, in the order they were added: () →
/// `Vec<`[`PlaceRule`]`>`.
pub const ALL_PLACES: &str = "all_places";
/// The folders the drive may make places in: () → `Vec<`[`Root`]`>`.
pub const ROOTS: &str = "roots";
/// One page of the folders in a folder of a root, to pick one: [`BrowseArgs`]
/// → [`FolderPage`].
pub const BROWSE: &str = "browse";
/// Makes a place of a folder: [`AddPlaceArgs`] → [`PlaceRule`].
pub const ADD_PLACE: &str = "add_place";
/// Changes a place's name, its kind, or who reads and changes it:
/// [`ChangePlaceArgs`] → [`PlaceRule`].
pub const CHANGE_PLACE: &str = "change_place";
/// Stops sharing a place; its folder and all that is in it stay:
/// [`RemovePlaceArgs`], and nothing in reply.
pub const REMOVE_PLACE: &str = "remove_place";

/// Which places a folder meets: [`MeetsPlaceArgs`] → `Vec<`[`PlaceMet`]`>`,
/// empty if none. Setup asks it before a folder is given to the library.
pub const MEETS_PLACE: &str = "meets_place";
/// Tells the drive all of the library's folders, in place of those it was
/// told before: [`LibraryFoldersArgs`], and nothing in reply. Refused whole,
/// and those from before kept, if one of them meets a place.
pub const LIBRARY_FOLDERS: &str = "library_folders";

/// The methods that are calls.
pub const CALLS: [&str; 17] = [
    PLACES,
    LIST,
    STAT,
    MKDIR,
    MOVE,
    REMOVE,
    TRASH,
    RESTORE,
    ALL_PLACES,
    ROOTS,
    BROWSE,
    ADD_PLACE,
    CHANGE_PLACE,
    REMOVE_PLACE,
    MEETS_PLACE,
    LIBRARY_FOLDERS,
    crate::forget::FORGET,
];
/// The methods that open a stream.
pub const OPENS: [&str; 2] = [GET, PUT];

/// How many entries a page holds when the request does not say.
pub const DEFAULT_LIMIT: u32 = 100;
/// The most entries a page holds, whatever the request says.
pub const MAX_LIMIT: u32 = 1000;

/// The most places a drive has.
pub const MAX_PLACES: usize = 100;
/// The most persons one [`Who`] names.
pub const MAX_PERSONS: usize = 50;
/// The most folders [`LIBRARY_FOLDERS`] tells.
pub const MAX_LIBRARY_FOLDERS: usize = 100;
/// The longest path a [`Root`] or a folder of the library's has, in bytes.
/// What is below a root is at most [`MAX_PATH`] more.
pub const MAX_FOLDER: usize = 1024;

/// The name of the drive's own folder at the top of every place: its
/// temporary files and its trash. Never listed, and no path names it.
pub const OWN_FOLDER: &str = ".kuri-drive";

/// A place the person may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The id a request names it by: opaque, the same when its name changes,
    /// and never given to another place.
    pub place: String,
    /// What the front shows.
    pub name: String,
    /// Which app opens what is inside.
    pub kind: PlaceKind,
    /// Whether the person may change it.
    pub write: bool,
    /// Whether what is inside is the person's own, and each other person's
    /// is another folder: [`PlaceRule::each`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub own: bool,
}

/// Which persons read a place, or change it: a group, and any others by
/// name. The home's owners are in every group but [`Group::Nobody`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Who {
    /// The group.
    pub group: Group,
    /// Persons besides, while they are of the household; at most
    /// [`MAX_PERSONS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub persons: Vec<String>,
}

impl From<Group> for Who {
    fn from(group: Group) -> Who {
        Who {
            group,
            persons: Vec::new(),
        }
    }
}

/// Reads who is to read a place, or change it, as an owner says it: as
/// strictly as the arguments it is in ([`crate::args`]), where a reader of a
/// reply passes over a field it does not know. One that says who is left out
/// must not be dropped without a word.
fn asked<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Who>, D::Error> {
    #[derive(Deserialize)]
    #[serde(remote = "Who", deny_unknown_fields)]
    struct Strict {
        group: Group,
        #[serde(default)]
        persons: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Asked(#[serde(with = "Strict")] Who);
    Ok(Option::<Asked>::deserialize(from)?.map(|Asked(who)| who))
}

/// A group of the household. Who is in it is what the household says on each
/// request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    /// No one at all, owners included: for who changes a place that is only
    /// read. It takes no persons, and a place is not read by nobody.
    Nobody,
    /// The home's owners.
    Owners,
    /// The owners, and everyone the household says is an adult.
    Adults,
    /// Everyone of the household.
    Everyone,
    /// A group this version of the contract does not know.
    #[serde(other)]
    Other,
}

/// A place as the home's owners see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceRule {
    /// Its id, [`Place::place`].
    pub place: String,
    /// Its name; no other place's differs from it only in case.
    pub name: String,
    /// Which app opens what is inside.
    pub kind: PlaceKind,
    /// The [`Root`] its folder is in.
    pub root: String,
    /// Its folder, from the root; empty for the root itself.
    pub dir: String,
    /// Whether it is each person's own: a folder for each, by their name, in
    /// this one, made when they first ask. `read` and `write` then say who
    /// has one, and no one reaches another's, an owner's device neither.
    #[serde(default, skip_serializing_if = "is_false")]
    pub each: bool,
    /// Who reads it, besides those who change it.
    pub read: Who,
    /// Who changes it.
    pub write: Who,
    /// Whether the disk its folder is on takes no change from the drive, so
    /// that `write` can only be [`Group::Nobody`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub only_read: bool,
    /// Why no one gets anything from it now, if that is so: its folder is not
    /// there, or is not apart from another any more. The drive tries again
    /// at each request for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<FaultBody>,
    /// Which state of it this is, opaque: passed back to name what a change
    /// acts on.
    pub tag: String,
}

/// A folder the drive was given when it was installed: places are made of it
/// and of the folders in it, and of no other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
    /// Its path on the machine that stores the files, by which a request
    /// names it.
    pub root: String,
}

/// What [`BROWSE`] shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowseArgs {
    /// The [`Root`].
    pub root: String,
    /// The folder, from the root; empty for the root itself.
    pub dir: String,
    /// The last name of the previous page, compared bytewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How many folders; [`DEFAULT_LIMIT`] if absent, at most [`MAX_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// One page of a folder's folders, in bytewise order of their names. Files
/// are left out, and links, which the drive does not follow. So are the
/// folders no place may be: the library's, and those the drive and the
/// programs beside it keep to themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderPage {
    /// Whether the folder that was asked for can be made a place.
    pub free: bool,
    /// The place it is or is inside, if one: nothing in it can be made a
    /// place, so `items` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// This page's folders.
    pub items: Vec<Folder>,
    /// The name to pass as `after` for the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// A folder in a root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// Its name in its folder, as it is on disk.
    pub name: String,
    /// Whether it can be made a place. One that cannot may hold others that
    /// can.
    pub free: bool,
    /// The place it is, if one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// A name that is not UTF-8, shown as well as it can be: it cannot be
    /// browsed or made a place by it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bad: bool,
}

/// What [`ADD_PLACE`] adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPlaceArgs {
    /// The [`Root`].
    pub root: String,
    /// The folder, from the root, which is there; empty for the root itself.
    pub dir: String,
    /// The place's name ([`check_place_name`]).
    pub name: String,
    /// Which app opens what is inside; [`PlaceKind::Files`] if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PlaceKind>,
    /// Whether it is to be each person's own, in this folder
    /// ([`PlaceRule::each`]). That never changes afterwards.
    #[serde(default, skip_serializing_if = "is_false")]
    pub each: bool,
    /// Who reads it; the owners if absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "asked"
    )]
    pub read: Option<Who>,
    /// Who changes it. If absent the owners, or nobody if its disk takes no
    /// change ([`PlaceRule::only_read`]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "asked"
    )]
    pub write: Option<Who>,
}

/// What [`CHANGE_PLACE`] changes. What is absent stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePlaceArgs {
    /// The place.
    pub place: String,
    /// Its tag, as last seen: [`Code::Conflict`](crate::Code::Conflict) if
    /// it changed since.
    pub tag: String,
    /// Its new name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its new kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PlaceKind>,
    /// Who reads it from now on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "asked"
    )]
    pub read: Option<Who>,
    /// Who changes it from now on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "asked"
    )]
    pub write: Option<Who>,
}

/// What [`REMOVE_PLACE`] removes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovePlaceArgs {
    /// The place.
    pub place: String,
    /// Its tag, as last seen: [`Code::Conflict`](crate::Code::Conflict) if
    /// it changed since.
    pub tag: String,
}

/// What [`MEETS_PLACE`] asks about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeetsPlaceArgs {
    /// A folder, by its path on the machine that stores the files.
    pub folder: String,
}

/// A place a folder meets: the folder is the place's, holds it or is inside
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceMet {
    /// Its id.
    pub place: String,
    /// Its name.
    pub name: String,
}

/// What [`LIBRARY_FOLDERS`] tells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryFoldersArgs {
    /// Every folder the library serves, by its path on the machine that
    /// stores the files; empty if there is no library. At most
    /// [`MAX_LIBRARY_FOLDERS`].
    pub folders: Vec<String>,
}

/// What a place holds, for the front to choose the app that opens it. The
/// drive itself treats every place alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    /// Any files.
    Files,
    /// Books, read through pub's library.
    Books,
    /// Films and other video.
    Video,
    /// Music.
    Music,
    /// Games.
    Games,
    /// A kind this version of the contract does not know.
    #[serde(other)]
    Other,
}

/// A file, folder or link in a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its name in its folder, as it is on disk.
    pub name: String,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its size in bytes; 0 for a folder.
    pub size: u64,
    /// When its content last changed, in milliseconds since the Unix epoch.
    pub modified: u64,
    /// Which content it holds: a different tag is different content.
    /// Opaque; passed back to name what a change acts on.
    pub tag: String,
    /// A symbolic link: listed, never opened, entered, moved or removed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub link: bool,
    /// A name on disk that breaks the segment rule, made by something other
    /// than the drive: it can be fetched and moved by this name, and no new
    /// name may be like it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bad: bool,
}

/// One page of a folder's entries, in bytewise order of their names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryPage {
    /// This page's entries.
    pub items: Vec<Entry>,
    /// The name to pass as `after` for the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// What [`LIST`] lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// The place.
    pub place: String,
    /// The folder, from the top of the place; empty for the top.
    pub dir: String,
    /// The last name of the previous page, compared bytewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How many entries; [`DEFAULT_LIMIT`] if absent, at most [`MAX_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// A path in a place, for [`STAT`] and [`MKDIR`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathArgs {
    /// The place.
    pub place: String,
    /// The path, from the top of the place.
    pub path: String,
}

/// What [`GET`] sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetArgs {
    /// The place.
    pub place: String,
    /// The file.
    pub path: String,
    /// Where to start, for a fetch resumed; the start if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// The tag the caller last saw: given, the open is
    /// [`Code::Conflict`](crate::Code::Conflict) if the file changed since,
    /// so a resumed fetch never joins two contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// What [`PUT`] takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutArgs {
    /// The place.
    pub place: String,
    /// The file to make, or to replace.
    pub path: String,
    /// The bytes the client sends.
    pub size: u64,
    /// The tag of the file to replace. Absent, the path must be free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace: Option<String>,
}

/// The one answer a [`PUT`] stream gives after the client's bytes, shaped
/// as the depot's ([`crate::methods::PutResult`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PutResult {
    /// Kept: the file, as it now is.
    Kept {
        /// Its entry.
        entry: Entry,
    },
    /// Not kept; nothing of it is left in the place.
    Error {
        /// Why.
        error: FaultBody,
    },
}

impl From<Fault> for PutResult {
    fn from(f: Fault) -> PutResult {
        PutResult::Error {
            error: FaultBody {
                code: f.code.as_str().to_owned(),
                detail: f.detail,
            },
        }
    }
}

impl PutResult {
    /// The entry, or the fault.
    pub fn into_result(self) -> Result<Entry, Fault> {
        match self {
            PutResult::Kept { entry } => Ok(entry),
            PutResult::Error { error } => Err(Fault::new(Code::parse(&error.code), error.detail)),
        }
    }
}

/// What [`MOVE`] moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveArgs {
    /// The place; a move never leaves it.
    pub place: String,
    /// What to move.
    pub from: String,
    /// Where to; must be free.
    pub to: String,
    /// The tag of what is at `from`.
    pub tag: String,
}

/// What [`REMOVE`] removes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveArgs {
    /// The place.
    pub place: String,
    /// The file or folder.
    pub path: String,
    /// Its tag.
    pub tag: String,
}

/// What [`REMOVE`] answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// Its name in the trash, for [`RESTORE`].
    pub trashed: String,
}

/// What [`TRASH`] lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrashArgs {
    /// The place.
    pub place: String,
    /// The last trash name of the previous page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How many; [`DEFAULT_LIMIT`] if absent, at most [`MAX_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Something in a place's trash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trashed {
    /// Its name in the trash.
    pub trashed: String,
    /// Where it was, from the top of the place.
    pub path: String,
    /// When it was removed, in milliseconds since the Unix epoch.
    pub removed: u64,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its size in bytes; 0 for a folder.
    pub size: u64,
}

/// One page of a place's trash, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashPage {
    /// This page's.
    pub items: Vec<Trashed>,
    /// The trash name to pass as `after` for the next page; absent on the
    /// last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// What [`RESTORE`] puts back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreArgs {
    /// The place.
    pub place: String,
    /// Its name in the trash.
    pub trashed: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Checks a path in a place: `/`-separated, each segment by the depot's
/// segment rule, at most [`MAX_PATH`] bytes, never naming [`OWN_FOLDER`]
/// at its top. The empty path, the top of the place, passes only if `top`
/// says it may.
///
/// This is the rule for a name the drive is asked to make or to find by
/// a name it made. An entry listed `bad` is found by its name as listed,
/// which the server checks against what is on disk instead.
pub fn check_path(path: &str, top: bool) -> Result<(), String> {
    if path.is_empty() {
        return if top {
            Ok(())
        } else {
            Err("the top of a place is not a file".into())
        };
    }
    if path.len() > MAX_PATH {
        return Err(format!("path {path:?} is over {MAX_PATH} bytes"));
    }
    let mut segments = path.split('/');
    if segments
        .clone()
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(OWN_FOLDER))
    {
        return Err(format!("{OWN_FOLDER} is the drive's own"));
    }
    segments.try_for_each(|segment| {
        check_segment(segment).map_err(|why| format!("path {path:?}: segment {segment:?} {why}"))
    })
}

/// Checks a place's name, on which the front puts no other rule: 1 to
/// [`MAX_NAME`] bytes of UTF-8 in NFC, no control character, and no space at
/// either end. That no other place has it is the server's to say.
pub fn check_place_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a place's name is empty".into());
    }
    if name.len() > MAX_NAME {
        return Err(format!("name {name:?} is over {MAX_NAME} bytes"));
    }
    if !is_nfc(name) {
        return Err(format!("name {name:?} is not in Unicode NFC"));
    }
    if name.chars().any(char::is_control) {
        return Err(format!("name {name:?} has a control character"));
    }
    if name.trim() != name {
        return Err(format!("name {name:?} starts or ends in a space"));
    }
    Ok(())
}

/// A request's page size, made sane.
pub fn limit(asked: Option<u32>) -> u32 {
    asked.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round<T: Serialize + for<'de> Deserialize<'de>>(value: &T) -> T {
        let mut bytes = Vec::new();
        ciborium::into_writer(value, &mut bytes).unwrap();
        ciborium::from_reader(bytes.as_slice()).unwrap()
    }

    #[test]
    fn paths_keep_the_segment_rule_and_stay_out_of_the_drives_own_folder() {
        for good in [
            "a",
            "a/b.txt",
            "照片/2026/海.jpg",
            ".hidden",
            "a/.kuri-drive",
        ] {
            assert_eq!(check_path(good, false), Ok(()), "{good}");
        }
        for bad in [
            "/a",
            "a/",
            "a//b",
            "../a",
            "a/..",
            "a\\b",
            "con",
            "a/b.",
            "a/b ",
            ".kuri-drive",
            ".kuri-drive/tmp/x",
            ".Kuri-Drive",
            ".KURI-DRIVE/trash",
            "a\u{0}b",
        ] {
            assert!(check_path(bad, true).is_err(), "{bad:?}");
        }
        let at_most = format!("{}aaaa", "aaaaaaaaa/".repeat(102));
        assert_eq!(at_most.len(), MAX_PATH);
        assert_eq!(check_path(&at_most, false), Ok(()));
        assert!(
            check_path(&format!("{at_most}a"), false).is_err(),
            "too long"
        );
    }

    #[test]
    fn only_a_folder_may_be_the_top_of_a_place() {
        assert_eq!(check_path("", true), Ok(()));
        assert!(check_path("", false).is_err());
    }

    #[test]
    fn a_page_holds_one_to_the_most() {
        assert_eq!(limit(None), DEFAULT_LIMIT);
        assert_eq!(limit(Some(0)), 1);
        assert_eq!(limit(Some(5)), 5);
        assert_eq!(limit(Some(1_000_000)), MAX_LIMIT);
    }

    #[test]
    fn a_kind_this_contract_does_not_know_reads_as_other() {
        let read = |text: &str| -> PlaceKind {
            let mut bytes = Vec::new();
            ciborium::into_writer(&text, &mut bytes).unwrap();
            ciborium::from_reader(bytes.as_slice()).unwrap()
        };
        assert_eq!(read("books"), PlaceKind::Books);
        assert_eq!(read("photos"), PlaceKind::Other);
    }

    /// The keys `value` is written with, in order.
    fn keys(value: &impl Serialize) -> Vec<String> {
        let mut bytes = Vec::new();
        ciborium::into_writer(value, &mut bytes).unwrap();
        let map: ciborium::Value = ciborium::from_reader(bytes.as_slice()).unwrap();
        let keys = map.as_map().unwrap().iter();
        keys.map(|(k, _)| k.as_text().unwrap().to_owned()).collect()
    }

    fn who(group: Group, persons: &[&str]) -> Who {
        Who {
            group,
            persons: persons.iter().map(|p| (*p).to_owned()).collect(),
        }
    }

    #[test]
    fn a_place_as_its_owners_see_it_leaves_out_what_is_not_so() {
        let family = PlaceRule {
            place: "5f0c9a1be2d34478".into(),
            name: "Family".into(),
            kind: PlaceKind::Files,
            root: "/srv".into(),
            dir: "family".into(),
            each: false,
            read: Group::Everyone.into(),
            write: who(Group::Adults, &["bo"]),
            only_read: false,
            closed: None,
            tag: "3".into(),
        };
        assert_eq!(round(&family), family);
        let plain = [
            "place", "name", "kind", "root", "dir", "read", "write", "tag",
        ];
        assert_eq!(keys(&family), plain);
        assert_eq!(keys(&family.read), ["group"]);
        assert_eq!(keys(&family.write), ["group", "persons"]);
        let gone = PlaceRule {
            each: true,
            only_read: true,
            closed: Some(FaultBody {
                code: Code::NotFound.as_str().into(),
                detail: "its folder is not there".into(),
            }),
            ..family
        };
        assert_eq!(round(&gone), gone);
        assert_eq!(keys(&gone).len(), 11);
    }

    #[test]
    fn a_page_of_folders_says_which_can_be_places() {
        let folder = |name: &str, free, place: Option<&str>| Folder {
            name: name.into(),
            free,
            place: place.map(str::to_owned),
            bad: false,
        };
        let page = FolderPage {
            free: false,
            place: None,
            items: vec![
                folder("family", false, Some("5f0c9a1be2d34478")),
                folder("photos", true, None),
                Folder {
                    bad: true,
                    ..folder("caf\u{fffd}", false, None)
                },
            ],
            next: Some("photos".into()),
        };
        assert_eq!(round(&page), page);
        assert_eq!(keys(&page), ["free", "items", "next"]);
        assert_eq!(keys(&page.items[0]), ["name", "free", "place"]);
        assert_eq!(keys(&page.items[1]), ["name", "free"]);
    }

    /// What a request may leave out may be left out, and says then what the
    /// field's documentation does.
    #[test]
    fn what_owners_and_setup_ask_round_trips() {
        let least = AddPlaceArgs {
            root: "/srv".into(),
            dir: "photos/2026".into(),
            name: "Photos".into(),
            kind: None,
            each: false,
            read: None,
            write: None,
        };
        assert_eq!(round(&least), least);
        assert_eq!(keys(&least), ["root", "dir", "name"]);
        let all = AddPlaceArgs {
            kind: Some(PlaceKind::Video),
            each: true,
            read: Some(Group::Owners.into()),
            write: Some(Group::Nobody.into()),
            ..least
        };
        assert_eq!(round(&all), all);

        let open = ChangePlaceArgs {
            place: "5f0c9a1be2d34478".into(),
            tag: "3".into(),
            name: None,
            kind: None,
            read: Some(Group::Everyone.into()),
            write: None,
        };
        assert_eq!(round(&open), open);
        assert_eq!(keys(&open), ["place", "tag", "read"]);

        let away = RemovePlaceArgs {
            place: "5f0c9a1be2d34478".into(),
            tag: "4".into(),
        };
        assert_eq!(round(&away), away);
        let first = BrowseArgs {
            root: "/srv".into(),
            dir: String::new(),
            after: None,
            limit: None,
        };
        assert_eq!(round(&first), first);
        assert_eq!(keys(&first), ["root", "dir"]);
        let root = Root {
            root: "/srv".into(),
        };
        assert_eq!(round(&root), root);

        let meets = MeetsPlaceArgs {
            folder: "/srv/books".into(),
        };
        assert_eq!(round(&meets), meets);
        let met = PlaceMet {
            place: "5f0c9a1be2d34478".into(),
            name: "Family".into(),
        };
        assert_eq!(round(&met), met);
        let told = LibraryFoldersArgs {
            folders: vec!["/srv/books".into()],
        };
        assert_eq!(round(&told), told);
    }

    /// A guard of a later version, as one that says who is left out, is not
    /// dropped without a word from what is asked.
    #[test]
    fn who_is_asked_for_is_read_whole_or_refused() {
        let map = |entries: &[(&str, ciborium::Value)]| {
            let entries = entries.iter().map(|(k, v)| ((*k).into(), v.clone()));
            ciborium::Value::Map(entries.collect())
        };
        let but = ("but", ciborium::Value::Array(vec!["bo".into()]));
        let everyone = map(&[("group", "everyone".into())]);
        let most = map(&[("group", "everyone".into()), but]);
        for (who, taken) in [(everyone, true), (most.clone(), false)] {
            for field in ["read", "write"] {
                let add = map(&[
                    ("root", "/srv".into()),
                    ("dir", "family".into()),
                    ("name", "Family".into()),
                    (field, who.clone()),
                ]);
                let added = crate::args::read::<AddPlaceArgs>(add);
                assert_eq!(added.is_ok(), taken, "{field}: {added:?}");
                let change = map(&[
                    ("place", "5f0c9a1be2d34478".into()),
                    ("tag", "3".into()),
                    (field, who.clone()),
                ]);
                let changed = crate::args::read::<ChangePlaceArgs>(change);
                assert_eq!(changed.is_ok(), taken, "{field}: {changed:?}");
            }
        }
        let answered = most.deserialized::<Who>().unwrap();
        assert_eq!(answered, Group::Everyone.into());
    }

    #[test]
    fn a_group_this_contract_does_not_know_reads_as_other() {
        let later = ciborium::Value::Map(vec![
            ("group".into(), "guests".into()),
            ("until".into(), 5.into()),
        ]);
        assert_eq!(
            later.deserialized::<Who>().unwrap(),
            Who::from(Group::Other)
        );
    }

    /// An answer is one frame of Kuri Link's, of a mebibyte at most.
    #[test]
    fn all_the_places_there_can_be_fit_one_answer() {
        let most = || Who {
            group: Group::Everyone,
            persons: vec!["p".repeat(64); MAX_PERSONS],
        };
        let place = PlaceRule {
            place: "0".repeat(16),
            name: "n".repeat(MAX_NAME),
            kind: PlaceKind::Files,
            root: "r".repeat(MAX_FOLDER),
            dir: "d".repeat(MAX_PATH),
            each: true,
            read: most(),
            write: most(),
            only_read: true,
            closed: Some(FaultBody {
                code: "c".repeat(32),
                detail: "w".repeat(512),
            }),
            tag: "0".repeat(20),
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(&vec![place; MAX_PLACES], &mut bytes).unwrap();
        assert!(bytes.len() < 1 << 20, "{}", bytes.len());
    }

    #[test]
    fn a_places_name_is_one_a_person_can_read_and_find() {
        for good in [
            "Films",
            "家",
            "Ana & Bo: 2026?",
            "a/b",
            &"n".repeat(MAX_NAME),
        ] {
            assert_eq!(check_place_name(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            " ",
            "Films ",
            " Films",
            "Fi\nlms",
            "cafe\u{301}",
            &"n".repeat(MAX_NAME + 1),
        ] {
            assert!(check_place_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_entry_leaves_out_what_is_not_so() {
        let plain = Entry {
            name: "a.txt".into(),
            dir: false,
            size: 3,
            modified: 1,
            tag: "t".into(),
            link: false,
            bad: false,
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(&plain, &mut bytes).unwrap();
        let map: ciborium::Value = ciborium::from_reader(bytes.as_slice()).unwrap();
        let keys: Vec<String> = map
            .as_map()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_text().unwrap().to_owned())
            .collect();
        assert_eq!(keys, ["name", "dir", "size", "modified", "tag"]);
        assert_eq!(round(&plain), plain);
        let odd = Entry {
            link: true,
            bad: true,
            ..plain
        };
        assert_eq!(round(&odd), odd);
    }

    #[test]
    fn a_put_answers_an_entry_or_an_error() {
        let error = PutResult::from(Fault::new(Code::Conflict, "taken"));
        assert_eq!(round(&error), error);
        assert_eq!(
            round(&error).into_result(),
            Err(Fault::new(Code::Conflict, "taken"))
        );
        let entry = Entry {
            name: "a.txt".into(),
            dir: false,
            size: 3,
            modified: 1,
            tag: "t".into(),
            link: false,
            bad: false,
        };
        let kept = PutResult::Kept {
            entry: entry.clone(),
        };
        assert_eq!(round(&kept).into_result(), Ok(entry));
        let args = PutArgs {
            place: "mine".into(),
            path: "a.txt".into(),
            size: 3,
            replace: None,
        };
        assert_eq!(round(&args), args);
    }
}
