# The media front: a library beside the patch tab

**Status:** the library tab and the reader read the home's library, app
`pub-library` (docs/library.md), where the page's pairing includes it; how
is in "Reading the home's library" below. Elsewhere they show a sample
(`lib/sample_library.dart`), and say why. The depot's kinds for books, in
"What the front needs from the depot", are a proposal only, and none is
built: the home's library is a library server behind a bridge, and a kind
is made only if the bridge comes to need a place to keep what it derives.

The page so far keeps a home's game mods: the patch tab, and the depot's
own view. This adds a library of books, so that the same page replaces a
separate book server. The library in mind is of classical books in Chinese,
Manchu and Mongolian: almost all **scanned PDFs**, some folders of page
images; many works in several volumes (冊); titles in CJK; many read right
to left. Its design follows from that: the page shows images of pages, never
reflowed text, and the order pages turn in belongs to the work.

## The places

The page has three places: **Library**, **Patch** and **Depot**.

- On a screen 600 px wide or more they stand in a rail at the left; on a
  phone, in a bar at the bottom, where a thumb reaches them. A rail rather
  than tabs along the top: pages of a book are taller than wide, and a
  desktop screen is the other way round, so its height is the scarce part.
- The top bar keeps what it has: the depot's status, Settings (asking for a
  change to the page), and the theme.
- The page opens where this browser last was. The first time, it opens on
  the library, or on the depot where there is no library.
- Each place is built when first visited and kept as it was left: its
  scroll, its collection, its search. Changing between rail and bar (a
  window narrowed past 600 px) keeps them too.
- **The reader is not a place.** It covers the whole page, without the rail
  or the bar, and Back returns to where it was opened from.
- The patch tab and the depot are unchanged. The depot's view lists every
  kind, books included, and delivers any of them to the share as before:
  that is how a PDF reaches a PC to be read or printed elsewhere.

## The library

**The shelf.** A search field, the collections, a row of what is being
read, and the works as covers.

- **Collections** are a tree (`史部 › 正史`), from each work's
  `book.collection`. On a wide screen (840 px and more) the tree stands in a
  column of its own, each collection with how many works it holds, those
  within it included. On a phone it is a row of chips: the collection shown,
  with `‹` to go up, then those within it.
- **Reading** lists the works any device has read, the latest first, each at
  the place it was read last: volume, page of pages, a bar, and, when it was
  another device, its name ("On Phone"). Tapping one opens the reader there.
  It is shown only on the whole library with no search, where it is the
  first thing wanted.
- **Covers**: each work's first volume's cover page (`book.cover`, page 1 if
  unsaid), its title, how many volumes (`6 冊`) and its author. Three across
  at least, even on a phone. A work in many volumes is one cover; its
  volumes are not shown on their own.
- **Search** takes words and finds the works that hold all of them, anywhere
  in title, author, edition or collection. A character is matched whatever
  form of it was typed: simplified, traditional or a variant (书目 finds
  書目, 淸 finds 清). Titles come from many sources in either form, so
  without this half the library could not be found.

**A work's page**: its cover, title, author, edition, collection,
languages, and which way its pages turn. Then one button to read: **Read**,
or **Go on: 第三冊, p. 11** where this device was. Where another device read
further since, a second button offers its place (**Phone: 第五冊, p. 2**).
Then its volumes, in order, each with its pages and this device's page in
it; tapping one opens it.

## The reader

The pages of one volume, as large as the screen allows.

- **Chrome.** At the top: back, the title and volume, a menu of the volumes,
  the direction, and one or two pages. At the bottom: a slider over the
  volume's pages, which fills from the side the book starts on (from the
  right in a book read right to left), and the page shown, `12–13 / 24`.
  It is there when the reader opens, goes on the first turn, and comes back
  with a tap in the middle third of the screen.
- **Turning.** A tap on the left or right third of the screen, or the arrow
  key on that side, turns toward that side: in a book read right to left,
  the left turns on. Page Down and Space turn on, Page Up back; Home and End
  go to the first and last page. A swipe follows the finger, and in a book
  read right to left the next page comes in from the left.
- **Past a volume's end** is the next volume's first page; before its start,
  the previous volume's last. A work read through is one motion.
- **Two pages** side by side on a screen wider than tall and at least 840 px
  wide, and one otherwise; the person can choose either for a work, on this
  device. In a book read right to left the earlier page is on the right.
- **Which two.** A thread-bound book is printed one block per folio, folded
  with the text outward: each folio is two pages, with the centre strip of
  the block (版心) on the fold. Scanned a page at a time, page 1 is the front
  of folio 1, page 2 its back. Two ways of pairing are each right for
  something:
  - as the book falls open, page 1 alone and then 2 with 3 (the back of one
    folio facing the front of the next) — `book.pair` `2`, the default;
  - as the block was cut, 1 with 2 (both halves of one folio, the centre
    strip between them) — `book.pair` `1`, for reading a page whose text
    runs across the fold, or comparing editions block by block.
- **A scan of openings** (`book.scan` `opening`: each image already two
  facing pages) is never paired again, and the reader does not offer it.
- **Zoom and pan**: pinch, or the mouse wheel; while zoomed, a drag pans the
  page and does not turn it, and a turn starts the next page whole. `0`
  undoes the zoom.
- **Direction on this device.** A work whose meta has the direction wrong,
  or a mixed book, can be turned round here; that stays with the work on
  this device. The fix for every device is a new version with the meta right,
  which costs no upload: its files are the ones the depot holds.
- **Loading** (with the depot): the view's pages first, then the next two
  and the one before; thumbnails for the slider later. A page is fetched by
  its digest, so a browser keeps it for good.

## Reading progress

A **position** is a volume, a page, a time and a device. Each device keeps
its own as it reads, and opening a work goes to where *this* device was. A
later position on another device is offered, never taken: reading on the
phone in bed does not move the desktop's place in the same book, but the
desktop says where the phone got to.

The device's name is what it is called beside the others ("Phone", "This
browser"). The page asks for one the first time it saves a position for the
depot, and keeps it with its key.

Written as it reads, locally at once and to the depot at most every ten
seconds and on leaving the reader. In the prototype positions live in memory,
with one from a phone made up.

## Reading the home's library

The home's library answers each person with what they may read and where
they are (docs/library.md). The front reads it through
`lib/library_client.dart`, and `lib/home_library.dart` puts it on the shelf:

- **A series is a work.** The shelf asks for 50 series at a time, and
  **More** under the covers asks for the next 50.
- **The shelves are the library's own**, in the column beside the covers,
  or as chips on a phone: all books; **Want to read**; the collections,
  each with how many series it holds; and the reading lists. A shelf of
  series is read a page at a time, as all books are. A reading list shows
  its chapters in its order, and a tap opens one in the reader, at the page
  the person is on in it.
- **Want to read** is also a choice on a work's page: **Want to read**
  puts it there, **Wanted** takes it off. A work's page asks the library
  about that work as it opens, and offers no choice if no answer comes.
- **A search** asks the library, once typing has rested, for the series
  whose names hold the words: every series, not only those read so far.
  What it finds stands in place of the shelf until the field is empty. A
  move of the cursor asks nothing again, and an answer that comes after
  newer words is dropped, as is a shelf's page that comes after another
  shelf was chosen.
- **A series' chapters are the reader's volumes**, in reading order, each
  called by its volume's name and its own title. They are asked for when a
  work's page opens, not for the shelf. Past a chapter's end is the next
  chapter, as past a volume's end is the next volume. A chapter with no
  pages is turned past.
- **A cover** is a board with the title on it, and so is a thumbnail: the
  contract has no picture of a series yet, and only the reader fetches
  pages.
- **Where the person goes on** is the library's: every opening of a work
  asks it for the chapter the person reads next, and their page in it, and
  **Go on** opens there. Pages are turned as before, and the page they rest
  on is written back once the turning has stopped for three seconds, at
  once when the reader moves to another chapter, and on leaving the reader.
  Progress is the person's, on every device they read on.
- **A chapter is read through** once its last page has been on the screen,
  alone or facing the one before it, by a turn or by two pages shown at
  once. The library counts pages read, not
  the page a reader is on, so the front then writes the chapter's number of
  pages, and keeps writing it after a turn back. A chapter the library
  says is read through opens at its first page.
- **Pages** are fetched as they are shown, and the two after those shown
  are fetched ahead. The last 24 are kept, so a turn back costs nothing.
- **A chapter that is not images** (EPUB, or a form the front does not
  know) is said to be one: it cannot be read here yet, and no progress is
  written for it.
- **Refusals** are said in words: a device paired for no one; a book not
  found, or not the person's; and anything else as the library out of
  reach. Where the first listing fails, or the page's pairing does not
  include the library, the shelf shows the sample, under why.

The library keeps the direction pages turn in as a person's preference,
not a series' own, so pages turn left to right here, and a person turns a
work round on a device as for any other.

## What a library server does, and what this keeps

This page takes over from a self-hosted book and comic server. What such a
server does, as its users see it, against what a reader of this library
needs:

| A library server | Here |
|---|---|
| Libraries of a type (comics, manga, books), scanned from folders | Collections, a tree, from each work's meta; one kind of book. The import is a tool on the depot's side. |
| Series, volumes and chapters | A work and its volumes, in order. No chapters: a scan has pages, not a table of contents. |
| "On deck", continue reading | Reading: where the person goes on, from the library; by device in the sample. |
| Progress per user account | Per person: each person paired is a user of the library server, and the bridge asks for and writes that user's progress. The sample keeps its positions per device, in memory. |
| An image reader: right to left, two pages, zoom | The reader, with pairing as the book is bound and a direction per work. |
| A reflowing EPUB reader, its fonts and themes | Left out: there is no text to reflow in a scan. |
| A continuous vertical strip (webtoon) | Left out for now. |
| Metadata and covers fetched from the internet | Left out: the meta is the import's, the cover a page of the scan. |
| Ratings, reviews, reading statistics, syncing to outside trackers | Left out. |
| User accounts, roles, age ratings | Left out (see the questions below). |
| Reading lists | Later, as a list of works, the way a load order is a list of mods. |
| Download | `deliver` puts a volume's or a work's files on the share, already. |
| OPDS for e-readers | Left out for now. |

## What the front needs from the depot

Proposals, none built: the home's library is read through its bridge
instead (docs/library.md), and these stay a proposal for the day the bridge
needs somewhere of its own to keep what it derives. The front reads only what
is here, and the prototype reads its sample through the same
`Work.fromManifests` the depot's manifests would go through.

### Kinds

- **`book`, one volume.** Its files are the scan as it is kept today: one
  PDF, or page images in reading order (`0001.jpg`, …). A version is one
  scan of it; a better scan is a new version, and `stable` names the one
  read. `deliver` puts its files on the share as for any kind.
- **`book`, a work in volumes.** A list, as a load order is: no files, and
  `deps` naming its volumes in reading order, each by its exact version.
  `deliver` on it delivers every volume. Its name is the work's key, the
  volumes' names their own.
- **`book-pages`, the pages to show.** Same name and version as the `book`
  volume it is made from, as `bg3mm` is for a list: `p/0001.webp`, … the
  pages at reading size (about 2400 px on the long side), and `t/0001.webp`,
  … thumbnails (about 240 px). Made at import, on a machine with the tools:
  from a PDF of scans, each page's own image taken out where it is a JPEG,
  rendered where it is not.
  Made at import rather than rendered on request because the depot runs on
  32-bit ARM, which should not render PDFs while someone waits; because
  pages kept as files are content-addressed, so a browser keeps each one for
  good; and because then reading needs no new method.
- **`book-index`, the catalogue.** Name `library`, channel `stable`, one
  file, `index.cbor`: an entry per work with the meta below, its volumes'
  names, versions and pages, its cover thumbnail's digest, and a folded
  search key. Made again at every import. The front reads it with one
  `manifest` and one `get`. Reading the library through `list` and a
  `manifest` per name is a call per volume, thousands of them; and the depot
  does not read meta, and should not start to.

The patch tab files kinds under a game by their second segment and shows the
rest under Other, so it would show the library's kinds there. It has to leave
them alone once they come: a change on the front's side, made with them.

### Meta keys

On a `book` volume; on a work's list for what is the work's. A key the list
gives overrides the volume's. All text, as meta is.

| Key | Meaning |
|---|---|
| `book.title` | The work's title, as shown. A name is at most 128 bytes (about 42 CJK characters) and unique within the kind, and two collections may hold the same title, so the name is a short stable key and the title is here. |
| `book.volume` | This volume's name within its work: `第一冊`, `卷一至卷三`. |
| `book.pages` | How many pages, decimal: for the slider and the shelf, without reading `book-pages`. |
| `book.cover` | The page shown as the cover, from 1; `1` if unsaid. A scan often starts with a board or a colour card. |
| `book.author` | The statement of who made it, as written: `陳壽 撰　裴松之 注`. |
| `book.edition` | What kind of copy: `刻本`, `抄本`, a reign or a date. |
| `book.collection` | Where it is shelved, `/` between levels: `史部/正史`. One tree for the library; a collection per source is as good as any. |
| `book.direction` | `rtl` or `ltr`: the order pages turn in. `ltr` if unsaid. Set per work, not per collection or language: books in Manchu or Mongolian script, and those in two or three scripts at once, differ. |
| `book.scan` | `leaf`, an image per page (unsaid), or `opening`, an image per opening. |
| `book.pair` | `2`, pair pages as the book falls open (unsaid), or `1`, as the block was cut. |
| `book.lang` | BCP 47 tags, `,` between: `lzh`, `mnc`, `mn-Mong`. |
| `book.source.id` | The source's own number for it, where it has one (a library's record number in a file name). |
| `source.url` | Where it came from, for people; the key the patch tab already reads. |

### Calls

- **Reading** needs nothing new: `manifest` by channel for `book-index` and
  `book-pages`, and `get` for each page by its digest.
- **Search** folds characters with OpenCC's tables (Apache-2.0), in Rust:
  into the catalogue's search keys when it is made, and the query through
  the front's native library, so that both sides fold alike. The prototype
  has a table of its own, enough for its sample.
- **Progress** needs a small place that can be changed, and the depot has
  none: versions are never replaced, and a channel names a version. A
  proposal, in app `pub` or an app of its own: `note_get {scope, key}`,
  `note_list {scope, prefix}`, and `note_set {scope, key, value, expect?}`,
  a value of at most 4 KiB, with a `seq` as a channel has. Scope `read`,
  key `<device>/<work>`, value the position. A page paired read-only may
  still be granted `note_set`, since reading is all it does.

## Questions that are not technical

Answered on 2026-12-14:

1. **Reading away from home**: yes. Pages come through the home's relay
   wherever the page is paired.
2. **Who reads**: more than one person. Progress, and what each may see,
   are per person: each paired key names its person, and the library keeps
   the rest per person.
3. **Books that are not scans**: what the home's library server reads, and
   nothing beyond it. That includes EPUB; the reader here says an EPUB
   chapter cannot be read here yet.
