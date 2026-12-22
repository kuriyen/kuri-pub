//! `pub-library`, the home's books (docs/library.md).

use ciborium::Value;
use kuri_link::AppError;
use kuri_pub::library::{
    self, Chapter, ChapterArgs, Collection, ContinueArgs, DEFAULT_PER_PAGE, Format, Found, Library,
    ListItem, MAX_PER_PAGE, MAX_QUERY, PageArgs, Paging, Progress, ReadingList, ReadingListArgs,
    ReadingListPage, SearchArgs, Series, SeriesArgs, SeriesPage, SetProgressArgs, Volume,
    VolumesArgs, WantArgs, WantedArgs,
};
use kuri_pub::methods::Empty;
use kuri_pub::{Code, access};

use crate::folder::{self, App, Folder};

pub const APP: App = App {
    name: library::APP,
    methods: access::LIBRARY,
    no_reply: &[library::SET_PROGRESS, library::WANT],
    module: include_str!("../../src/library.rs"),
    not_methods: &["APP"],
    document: include_str!("../../../../docs/library.md"),
    served_by: &["kuri-pub-library"],
    make,
};

/// An id past 32 bits.
const FAR: i64 = 4_294_967_297;

/// The smallest picture there is: a GIF of one pixel.
const PAGE: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00\
    \x21\xf9\x04\x01\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";

fn series(id: i64, name: &str, pages: u32, format: Format) -> Series {
    Series {
        id,
        name: name.into(),
        library: 1,
        pages,
        format,
    }
}

fn chapter(id: i64, title: &str, pages: u32, format: Format) -> Chapter {
    Chapter {
        id,
        title: title.into(),
        pages,
        format,
    }
}

fn make(f: &mut Folder) {
    shelves(f);
    reading(f);
    lists(f);
    f.faults(
        &[
            (
                Code::BadRange,
                "page 212 is past the last; the chapter has 212",
            ),
            (
                Code::NotFound,
                "no such book here, or not this person's to read",
            ),
            (Code::Storage, "the library's server does not answer"),
            (
                Code::NoPerson,
                "this device is no one's: pair it for a person to read the library",
            ),
        ],
        // What it says of arguments of another shape.
        Some(AppError::BadArgs(folder::unknown_field::<VolumesArgs>())),
    );
}

fn shelves(f: &mut Folder) {
    let shelf = |id, name: &str| Library {
        id,
        name: name.into(),
    };
    f.args(library::LIBRARIES, "", &Empty {});
    f.reply(
        library::LIBRARIES,
        "",
        &vec![shelf(1, "書房"), shelf(FAR, "Comics")],
    );
    f.reply(library::LIBRARIES, "empty", &Vec::<Library>::new());

    f.args(library::SERIES, "", &SeriesArgs::default());
    let of_library = SeriesArgs {
        library: Some(FAR),
        page: Some(2),
        per_page: Some(MAX_PER_PAGE),
        ..SeriesArgs::default()
    };
    f.args(library::SERIES, "library", &of_library);
    let of_collection = SeriesArgs {
        collection: Some(3),
        ..SeriesArgs::default()
    };
    f.args(library::SERIES, "collection", &of_collection);
    let all = SeriesPage {
        items: vec![
            series(7, "史記", 4_210, Format::Pdf),
            series(FAR, "Sandman", 1_928, Format::Images),
            series(9, "紅樓夢", 0, Format::Epub),
            series(10, "Tapes", 0, Format::Other),
        ],
        more: false,
    };
    f.reply(library::SERIES, "", &all);
    pages_of_series(f, library::SERIES);
    // A kind of book a later version reads and this one does not.
    let read = f.later("series.reply.format", &all, |v| {
        let first = folder::at(v, "items");
        *folder::at(first, "format") = Value::Text("audio".into());
    });
    assert_eq!(read.items[0].format, Format::Other);

    let query = |query: &str| {
        assert!(query.chars().count() <= MAX_QUERY);
        SearchArgs {
            query: query.into(),
        }
    };
    f.args(library::SEARCH, "", &query("史"));
    f.args(library::SEARCH, "longest", &query(&"史".repeat(MAX_QUERY)));
    let found = Found {
        id: 7,
        name: "史記".into(),
        library: 1,
        format: Format::Pdf,
    };
    f.reply(library::SEARCH, "", &vec![found]);
    f.reply(library::SEARCH, "empty", &Vec::<Found>::new());
}

/// A page of series that is not the last, and one with nothing on it.
fn pages_of_series(f: &mut Folder, method: &str) {
    let first = SeriesPage {
        items: vec![series(7, "史記", 4_210, Format::Pdf)],
        more: true,
    };
    f.reply(method, "more", &first);
    let none = SeriesPage {
        items: vec![],
        more: false,
    };
    f.reply(method, "empty", &none);
}

fn reading(f: &mut Folder) {
    f.args(library::VOLUMES, "", &VolumesArgs { series: 7 });
    let volumes = vec![
        Volume {
            id: 70,
            name: "本紀".into(),
            chapters: vec![
                chapter(700, "五帝本紀", 212, Format::Pdf),
                chapter(701, "", 96, Format::Images),
            ],
        },
        // The files of a series that are in no volume.
        Volume {
            id: 71,
            name: String::new(),
            chapters: vec![
                chapter(FAR, "Appendix", 0, Format::Epub),
                chapter(703, "Tape", 0, Format::Other),
            ],
        },
    ];
    f.reply(library::VOLUMES, "", &volumes);

    f.args(library::CONTINUE, "", &ContinueArgs { series: 7 });
    let next = chapter(700, "五帝本紀", 212, Format::Pdf);
    f.reply(library::CONTINUE, "", &next);

    let page = |page| PageArgs { chapter: 700, page };
    f.args(library::PAGE, "", &page(0));
    f.args(library::PAGE, "last", &page(next.pages - 1));
    f.stream(library::PAGE, PAGE);

    let at = |page| Progress { chapter: 700, page };
    let set = |page| SetProgressArgs { chapter: 700, page };
    f.args(library::PROGRESS, "", &ChapterArgs { chapter: 700 });
    f.reply(library::PROGRESS, "", &at(41));
    f.reply(library::PROGRESS, "unopened", &at(0));
    // One past the last page: read through.
    f.reply(library::PROGRESS, "read", &at(next.pages));
    f.args(library::SET_PROGRESS, "", &set(41));
    f.args(library::SET_PROGRESS, "read", &set(next.pages));
}

fn lists(f: &mut Folder) {
    let second = Paging {
        page: Some(2),
        per_page: Some(DEFAULT_PER_PAGE),
    };
    for method in [library::WANT_TO_READ, library::READING_LISTS] {
        f.args(method, "", &Paging::default());
        f.args(method, "page", &second);
    }
    let wanted = SeriesPage {
        items: vec![series(FAR, "Sandman", 1_928, Format::Images)],
        more: false,
    };
    f.reply(library::WANT_TO_READ, "", &wanted);
    pages_of_series(f, library::WANT_TO_READ);

    let want = |want| WantArgs { series: 7, want };
    f.args(library::WANT, "", &want(true));
    f.args(library::WANT, "off", &want(false));
    f.args(library::WANTED, "", &WantedArgs { series: 7 });
    f.reply(library::WANTED, "", &true);
    f.reply(library::WANTED, "no", &false);

    let collection = Collection {
        id: 3,
        title: "正史".into(),
        count: 24,
    };
    f.args(library::COLLECTIONS, "", &Empty {});
    f.reply(library::COLLECTIONS, "", &vec![collection]);
    f.reply(library::COLLECTIONS, "empty", &Vec::<Collection>::new());

    let list = |id, title: &str, count| ReadingList {
        id,
        title: title.into(),
        count,
    };
    let page = |items, more| ReadingListPage { items, more };
    let all = page(vec![list(5, "睡前", 2), list(FAR, "To lend", 0)], false);
    f.reply(library::READING_LISTS, "", &all);
    f.reply(
        library::READING_LISTS,
        "more",
        &page(vec![list(5, "睡前", 2)], true),
    );
    f.reply(library::READING_LISTS, "empty", &page(vec![], false));

    f.args(library::READING_LIST, "", &ReadingListArgs { list: 5 });
    let item = |chapter, series, name: &str, title: &str, pages, format| ListItem {
        chapter,
        series,
        series_name: name.into(),
        title: title.into(),
        pages,
        format,
    };
    let items = vec![
        item(700, 7, "史記", "五帝本紀", 212, Format::Pdf),
        item(FAR, FAR, "Sandman", "", 24, Format::Images),
    ];
    f.reply(library::READING_LIST, "", &items);
    // Someone else's list of books this person may not read.
    f.reply(library::READING_LIST, "empty", &Vec::<ListItem>::new());
}
