# pub's library

pub's library is a home's books, comics and scans, read from pub's front
anywhere a paired device reaches. Its core is [Kavita](https://www.kavitareader.com),
unmodified: Kavita scans the library's folders, groups files into series and
volumes, and keeps each reader's progress. A bridge, the crate
`kuri-pub-library`, puts it behind the home's Kuri Link gateway as the app
`pub-library`, and answers each person as their own Kavita user.

The bridge and Kavita are two programs that talk over HTTP. Nothing of Kavita
(GPL-3.0) is linked into, copied into or forked into kuri-pub, which stays
MIT OR Apache-2.0. Kavita's features are the library's ceiling: the front
reads what Kavita serves and keeps what Kavita keeps, and nothing Kavita does
not.

## The contract

`pub-library`'s methods and types are in the crate `kuri-pub`, module
`library`. Every request is answered as the caller's person:

| Method | Kind | Answers |
|---|---|---|
| `libraries` | call | the libraries the person may read |
| `series` | call | one page of the series in a library, a collection, or all, with whether more follow |
| `volumes` | call | a series' volumes and their chapters, in reading order |
| `page` | stream | one page's image |
| `progress` | call | the page the person is on in a chapter |
| `set_progress` | call | records that page |
| `continue` | call | the chapter of a series the person reads next |
| `search` | call | the series whose names hold a text |
| `want_to_read` | call | one page of the series the person wants to read |
| `want` | call | puts a series on that list, or takes it off |
| `wanted` | call | whether a series is on that list |
| `collections` | call | the collections the person may see |
| `reading_lists` | call | one page of the person's reading lists |
| `reading_list` | call | a reading list's chapters, in its order |

Faults are kuri-pub's (`code: detail`), and two are the library's own:

- `no_person`: the calling device is paired for no one, or for someone the
  bridge has no Kavita key for.
- `not_found`: no such book, or not the person's to read. The two are not told
  apart, as Kavita does not tell them apart.

## Who reads

A person is a name the home's gateway pairs devices for (`kuri-link-gateway
pair phone --person NAME`, Kuri Link 0.6.0 or later). The gateway tells the
bridge whose device is calling, in each request's claims, and the bridge
believes nothing else: never a name in a request's arguments.

Each person is also a Kavita user, with the role `Login`. The bridge calls
Kavita with that user's API key, so what a person may read is what Kavita
lets their user read, and their progress, collections and lists are their
user's.

**Made by the bridge.** Give the bridge one admin's Kavita API key, in
`admin` in its state, on a line of its own (`chmod 600`, as `persons`). Then
the first time a device paired for a person the bridge does not know asks
anything, the bridge makes that person a Kavita user, who may read every
library the admin may, gives them a key, adds them to `persons`, and answers.
Adding a reader is then only pairing their device: `pair phone --person
NAME`. To narrow what someone reads, change their user in Kavita's admin.

- Kavita 0.9.1.4 makes a user by invitation, and answers the invitation's
  link whether or not it sends an email; the bridge confirms the user with
  that link's token. It invites them at `NAME@kuri-pub-library.invalid`, a
  domain that is no one's, so no email reaches anyone, and the email stays
  that: it is how the bridge knows a user as one it made. Leave addresses
  in that domain to the bridge. Kavita logs the
  link, token and all, at its own level "critical"; the token is spent
  within the same second.
- The password is random and kept nowhere. The person never signs in to
  Kavita themselves; an admin who wants them to resets it there.
- A name Kavita already has, as a user or an invitation, is never taken
  over: it may be someone else's, or an admin. The device is refused with
  `no_person`, and that user's key goes into `persons` by hand.
- If any step fails once the invitation is sent, the bridge deletes the
  user again, so the next try starts clean; nothing is written to `persons`
  without a key. A user the bridge invited and never confirmed (it was
  stopped halfway) is deleted and made again the next time. The bridge
  deletes no user it did not make, and none it confirmed: that one may hold
  the person's progress, or be read through another bridge, so it is taken
  as any other name Kavita has, and so is one an admin renamed. An
  invitation Kavita refuses takes nothing away. One person is made at a
  time, and to the end, even if the device that asked has gone. Give one
  bridge per Kavita the admin key: two making persons at once could still
  cross each other.

**By hand.** The bridge reads `persons` when it starts, so change it by hand
only while the bridge is stopped. Without `admin`, put each person in
`persons` yourself: make
their user in Kavita's admin with the libraries they may read and the role
`Login`, and copy their API key (the user's settings, "API Key").

The keys are in `persons` in the bridge's state, one person a line:

```text
# name   Kavita API key
ana      0123abcd-…
bo       4567ef01-…
```

`persons` and `admin` are the most valuable secrets the bridge keeps. The
bridge starts only if each is its own user's and no one else may open it
(`chmod 600`), and only if it names someone or it has `admin`. It never
writes a key to a log, an error or a reply, and no device ever holds a Kavita
key, token or password.

### What a person sees of others' books

A series Kavita does not show the person is `not_found` to them, and so is
anything the bridge asks about it on their behalf (whether it is wanted,
putting it on the list). Kavita 0.9.1.4 answers such a series with 404, but
no release promises that, so the bridge counts a series as shown only if
Kavita answers with that very series: an empty answer, `null` or another
series is `not_found` too.

A reading list someone has promoted is listed to everyone, under its own
title and with its whole count. Its chapters are not: Kavita 0.9.1.4 gives
each reader only the chapters of libraries they may read, so a list of
books someone else may read comes to them empty, though its count says
how many it holds. A list's title and count are its owner's to choose, so
promote a list only if its title is fit for everyone in the home.

## Pages

Kavita gives a PDF whole or by range, and a home's scans run to hundreds of
MB, so the bridge answers a page of a PDF itself:

- **A page that is one JPEG** (what scans mostly are) is that JPEG as the PDF
  stores it: no decoding, no loss. A text object that shows no text, as a
  scanner's empty text layer, does not change that. In a file of 16 MiB or
  more not yet fetched, the bridge reads only what leads to that page, by
  range, as the person: the cross-reference, the page tree down to the page,
  the page's objects; a MB or so, at most 32 MiB. Only the page is kept.
- **Any other page is drawn** to a PNG at `page_width` pixels, from the file
  fetched once whole: a scan coded as JBIG2 or JPEG 2000, a JPEG in CMYK, a
  page with text. The renderer is [hayro](https://github.com/LaurenzV/hayro),
  pure Rust under MIT or Apache-2.0. So is a page of a file the range reader
  does not follow (encrypted, a hybrid cross-reference) or a Kavita that
  does not answer by range.

Kavita copies a PDF whole into its own cache the first time it is asked for
any of it, ranges included, and drops the copy after a while. The first page
of a book Kavita has not opened lately waits for that copy, as long as
reading the file from where the library is kept takes, whatever the bridge
asks for; after it, a page by range takes tens of milliseconds.

A page of a comic archive is Kavita's own image, passed on as the archive
holds it.

The PDFs and the drawn pages are kept in one cache under `cache_mib`; the
least recently read go first. **The cache is shared and never decides who may
read**: for every page, cached or not, the bridge first asks Kavita for the
chapter as the person, and refuses a person Kavita does not show it to.
What it keeps is named by what Kavita says the chapter's file is (its
library, series, volume, file name and pages), not by the chapter's id
alone: a rebuilt Kavita gives old ids to other books, and an old entry then
matches nothing. Still, when Kavita's database is replaced, clear the
bridge's `cache` too.

## Running it

```text
kuri-pub-library CONFIG
```

CONFIG is TOML and names no secret:

```toml
kavita = "http://127.0.0.1:5000"  # Kavita, on the same machine
state = "/var/lib/kuri-pub-library"
cache_mib = 4096                   # optional, default 4096
page_width = 1600                  # optional, default 1600
```

The bridge keeps its key, the gateway's address, `admin`, `persons` and the
cache in `state`. The first time, leave a back-end ticket from the gateway there as
`gateway.ticket` (`kuri-link-gateway pair back-end`): it pairs once, is
replaced by the gateway's address, and is removed.

Run Kavita on the home network only: bind its port to an address the router
does not forward. Kavita takes a person's API key in the address of a
request for a file, so over plain HTTP the key crosses the network in the
clear and lands in the access log of anything in between. Run the bridge on
Kavita's machine and point it at loopback (`http://127.0.0.1:…`), or reach
Kavita over https. The bridge follows no redirect. Reading from away goes through pub: pairing, the relay and
the bridge. The bridge is tested against Kavita 0.9.1.4, and says at each start
which Kavita it found; Kavita's API is not promised stable between its
releases, so pin Kavita's image and move it with the bridge. Before moving
it, check first the two things above that the bridge takes from Kavita on
trust: a series a person may not read is not answered as theirs, and a
promoted list gives them none of the chapters they may not read.
