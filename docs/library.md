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

| Method | Args | Answers |
|---|---|---|
| `libraries` | none | `[{id, name}]`: the libraries the person may read |
| `series` | `{library?, collection?, page?, per_page?}` | `{items: [Series], more: bool}`: the series in a library, a collection, or all |
| `volumes` | `{series}` | `[{id, name, chapters: [Chapter]}]`: a series' volumes and their chapters, in reading order; `name` is empty for files in no volume |
| `page` | `{chapter, page}` | a stream: one page's image |
| `progress` | `{chapter}` | `{chapter, page}`: the page the person is on in a chapter, 0 in one not opened yet |
| `set_progress` | `{chapter, page}` | nothing: records that page |
| `continue` | `{series}` | `Chapter`: the one of a series the person reads next |
| `search` | `{query}`, 1 to 200 characters | `[{id, name, library, format}]`: the series whose names hold a text |
| `want_to_read` | `{page?, per_page?}` | `{items: [Series], more: bool}`: the series the person wants to read |
| `want` | `{series, want: bool}` | nothing: puts a series on that list, or takes it off |
| `wanted` | `{series}` | true or false: whether a series is on that list |
| `collections` | none | `[{id, title, count}]`: the collections the person may see |
| `reading_lists` | `{page?, per_page?}` | `{items: [{id, title, count}], more: bool}`: the person's reading lists |
| `reading_list` | `{list}` | `[{chapter, series, series_name, title, pages, format}]`: a reading list's chapters, in its order |

All are calls but `page`. `Series` is `{id, name, library, pages, format}`,
and `Chapter` is `{id, title, pages, format}`, whose `title` may be empty.

- An id, and what names another by it (`library`, `series`, `collection`,
  `chapter`, `list`), is a whole number of up to 64 bits.
- `format` is `images`, `pdf`, `epub` or `other`; a word that is new reads as
  `other`. Only `images` and `pdf` have pages to ask for with `page`.
- **Pages of a list** count from 1. `per_page` is 50 if left out, and at most
  200. `more` says whether another page follows.
- **`search` answers with 50 series at most, and does not say that there are
  more.** Who gets 50 asks for a longer text.
- **Pages of a chapter** count from 0. A chapter is read through when
  `set_progress` is given its number of `pages`, one past the last, and only
  then.
- **`page`** sends the image and closes: JPEG, PNG, WebP or GIF, told apart by
  its first bytes. The bridge has all of it before it accepts the stream, so
  whatever is wrong with the page is a fault on the open. But nothing says how
  many bytes there are, nor what they should hash to: an image cut short on
  the way shows only when it does not decode to its end, and the reader asks
  for it again.

**An owner's.** These are asked on the setup page, or in the native app, by
a person the household says is an owner (setup.md, "Kinds of method"). They
show the home's whole library, not what the owner themselves may read:

| Method | Args | Answers |
|---|---|---|
| `rules` | none | `Rules`: who reads each library, and what a minor is kept from |
| `set_rules` | `{libraries?, minor_age_rating?, minor_unrated?}` | `Rules`, as they are then: changes what is said, and nothing else |
| `unrated` | `{page?, per_page?}` | `{items: [Series], more: bool}`: the series no one has rated yet |
| `rate` | `{series, rating}` | nothing: gives the series that age rating |

- `Rules` is `{libraries, minor_age_rating, minor_unrated, ratings}`.
  `libraries` is `[{id?, name, readers}]`, and `readers` is `nobody`,
  `adults` or `everyone`; a word that is new reads as `other`. With
  `everyone`, a minor reads it too, up to `minor_age_rating`, and is shown a
  series with no age rating only if `minor_unrated` is true.
- A library with no `id` is one there is a rule for and that Kavita no longer
  has. Whoever is to read it and is new, or is to be given something else than
  before, is refused meanwhile, so that no one is given less than the rules
  say without being told: say `nobody` for it, or make it again.
- `set_rules` names a library by its `name`, as `[{name, readers}]`. Those it
  does not name stay as they are.
- `ratings` is `[{rating, title}]`, every age rating there is, from the
  lowest: `minor_age_rating` and `rate`'s `rating` are one of its numbers.
- A series that is rated leaves the pages of `unrated`, and those behind it
  move up: ask for the first page again rather than for the next.

**Setup's.** No device may ask these, only the home's setup, as itself:

| Method | Args | Answers |
|---|---|---|
| `check` | none | `{ready, server?, needs?}`: whether the library answers and is set up |
| `folders` | none | `[{id, name, folders, elsewhere?}]`: every library there is, with its folders |
| `add_library` | `{name, folder}` | `{id, name, folders, elsewhere?}`: the library it made of that folder, for adults to read until an owner says otherwise |
| `forget` | `{person, number}` | nothing: the person no longer has the library |

- `ready` says that the library answers its readers; `server` is Kavita's
  version, there when Kavita answers and says it. `needs` is what is in the
  way, `{what, detail}`: `what` is `server` (Kavita does not answer yet: ask
  again), `admin` (Kavita has an admin the bridge does not know) or `library`
  (there is none yet), and a word that is new reads as `other`; `detail` is
  for the owner to read.
- `folder` and `folders` are paths on the machine that stores the files, as
  the drive is told them (drive.md). A library's folders that are not in the
  books share are in `elsewhere`, by their paths in Kavita.
- `add_library` asked again with the same `name` and `folder` answers with
  the library there is, so a caller that did not hear the answer asks again.

Faults are kuri-pub's (`code: detail`, contract.md §4):

- `no_person`: the calling device is paired for no one, for someone who is
  not of the household, or for someone the bridge has no Kavita key for.
- `not_ready`: the library is not set up yet. Until it is, whatever a reader
  asks is refused with this; only the owner's methods and setup's answer, and
  these too are refused with it when they need Kavita's admin and there is
  none the bridge knows.
- `read_only`: an owner's method asked by anyone else, or from the app's own
  page; or one of setup's asked by a device.
- `not_found`: no such book, or not the person's to read. The two are not told
  apart, as Kavita does not tell them apart. From an owner's method or one of
  setup's: no such library, series or folder.
- `bad_range`: a page past a chapter's last, a page of a chapter that is read
  as text, or a `query` of no characters or too many; an age rating there is
  none of.
- `bad_name`: a name no library can have, a folder that is not a whole path of
  plain names, or a library named twice in one `set_rules`.
- `conflict`: `add_library` would take a name another library has.
- `not_apart`: its folder is, holds or is inside another library's.
- `storage`: Kavita does not answer, or not as it should; or the bridge
  cannot keep what it was told.

Arguments the bridge cannot read, a field it does not know included, are Kuri
Link's own fault `bad_request`.

## Who reads

> **Changing:** [setup.md](setup.md#the-library). Every step is an owner
> method of the bridge, in the app, not a file written by hand:
> - Kavita's admin, `[readers]`, the books' mount and series ratings.
> - A Kavita user is made only for a household person the library was given
>   to.
> - A person the owner removes is forgotten, their user deleted even if
>   confirmed.

A person is a name the home's gateway pairs devices for (`kuri-link-gateway
pair phone --role app --app pub-library --person NAME`, Kuri Link 0.7.0 or
later; `--app` once more for each other app the device may use). The gateway
tells the bridge whose device is calling, in each request's claims, and the bridge
believes nothing else: never a name in a request's arguments.

Who lives in the home, and who among them is an adult, is one list, the
household, kept at the gateway and said on every request: `household`, and
`minor`. The bridge has no list of its own. What a request does not say is
read as the narrowest: not of the household, and under age. Someone who is
not of the household is refused with `no_person`, even with a key in
`persons`, so a person removed loses the library with their next request.

By hand, a pairing says it: `kuri-link-gateway pair phone --person NAME`,
with `--adult` or `--owner`; with neither, a new NAME is a minor. With
`--nothing` in place of the apps it only says it, for a person whose devices
are paired already. `kuri-link-gateway household` shows the list.

Each person is also a Kavita user, with the role `Login`. The bridge calls
Kavita with that user's API key, so what a person may read is what Kavita
lets their user read, and their progress, collections and lists are their
user's.

**Made by the bridge.** Give the bridge one admin's Kavita API key, in
`admin` in its state, on a line of its own (`chmod 600`, as `persons`). Then
the first time a device paired for a person the bridge does not know asks
anything, the bridge makes that person a Kavita user, gives them a key,
adds them to `persons`, and answers. Adding a reader is then only pairing
their device, as above.

What a person made may read is said in `library.toml`, and the bridge
starts with an admin key only if it is:

```toml
[readers]
# The libraries, by their names in Kavita, an adult's user may read.
adult_libraries = ["Comics", "Books", "Children"]
# The libraries a minor's user may read: each one an adult's too.
minor_libraries = ["Children"]
# The highest age rating a minor's user may read, as Kavita numbers them
# (2 Early Childhood, 3 Everyone, 5 Everyone 10+, 8 Teen, 12 R18+), and
# whether series with no rating are shown to them.
minor_age_rating = 2
minor_include_unknowns = true
```

- Anyone the household does not say is an adult is made a minor, and the
  bridge starts only if every minor library is an adult one too, so what is
  not said gives less, never more: a library only minors were given would go
  to anyone nothing is said of, and to no adult.
- A config from before that lists the `adults` itself is refused at start.
  Say each of them to the gateway, look at `household`, then take the line
  out.
- Another way to split: give minors the same libraries as adults, hide
  unrated series from them (`minor_include_unknowns = false`), and in
  Kavita rate each series meant for children at or under
  `minor_age_rating`. No file moves; a series is a child's by its rating.
- An adult gets the adult libraries and no age limit. A minor gets the
  minor libraries and Kavita's own age limit as well, so two gates keep
  them, not one. The limit holds only where series carry a rating: a
  series Kavita has no rating for is shown to a minor when
  `minor_include_unknowns` is true and hidden when it is false. A library
  whose series are all unrated is therefore kept from minors by the
  library lists alone, unless unrated series are hidden, which may leave a
  minor nothing to read.
- A library named that Kavita has not stops the bridge at start, naming
  it; one that goes later makes no one until it is back or the list is
  changed. Nobody is ever given less than the lists say without being told.
- The bridge reads `[readers]` when it starts: restart it after changing
  the lists.

- Kavita 0.9.1.4 makes a user by invitation, and answers the invitation's
  link whether or not it sends an email; the bridge confirms the user with
  that link's token. It invites them at `NAME@kuri-pub-library.invalid`, a
  domain that is no one's, so no email reaches anyone, and the email stays
  that: it is how the bridge knows a user as one it made. Leave addresses
  in that domain to the bridge. Kavita logs the
  link, token and all, at its own level "critical"; the token is spent
  within the same second. The exception: if the bridge cannot take back an
  invitation after a failed step, that user stays invited, and the token in
  Kavita's log stays good, until the next try for that person deletes the
  invitation as left over.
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

**Kept in step.** A user the bridge made reads what the household and the
lists say now, not what they said when the user was made:

- When someone turns from a minor to an adult or back, or the lists or the
  age limit change, the bridge changes their user in Kavita, as the admin,
  before it answers their next request, and asks Kavita whether the change
  was kept. Their progress, their lists and their key stay as they are.
- If that cannot be done the person is refused until it is: with
  `no_person` when someone has to act first (Kavita has no library of a
  name listed, or does not take the admin key), with `storage` when Kavita
  failed or cannot be reached.
- What each user was last given is kept in `given` in the bridge's state. A
  user is taken out of it before they are changed, and is in it again once
  Kavita has kept the change, so a bridge that stops in between asks Kavita
  when it starts again. While `given` cannot be written, no one in it is
  changed, and who needs a change is refused with `storage`.
  What an admin changes for them in Kavita meanwhile stands, until what the
  household or the lists give them is something else; then they are given
  that, and only that. To give everyone what the lists say again, as after
  putting back a backup of Kavita, stop the bridge, delete `given` and start
  it.
- To say yourself what one of these users may read, whatever the household
  says, give them another email in Kavita: the bridge then takes them as
  made by hand.
- An admin of Kavita reads everything whatever they are given, and the
  bridge takes that role from no one. Someone with it is answered as an
  adult, and refused if they are under age.
- Without `admin` the bridge can change no one. An adult reads what they were
  last given; a minor is answered only if `given` says it was a minor's.
  So put the key back before the lists or anyone's age change.

**By hand.** The bridge reads `persons` when it starts, so change it by hand
only while the bridge is stopped. What a user made by hand may read is said
in Kavita alone: the bridge never changes them, and the household's word on
their age does not reach them. Without `admin`, put each person in
`persons` yourself: make
their user in Kavita's admin with the libraries they may read and the role
`Login`, and copy their API key (the user's settings, "API Key").

The keys are in `persons` in the bridge's state, one person a line:

```text
# name   Kavita API key
ana      0123abcd-…
bo       4567ef01-…
```

`persons` and `admin` are the most valuable secrets the bridge keeps, and
`admin` weighs the most: `persons` lets one read what each person may, but
the admin key is all of Kavita, every user and every library, so a bridge
broken into with it gives away the whole library server. The
bridge starts only if each is its own user's and no one else may open it
(`chmod 600`), and only if it names someone or it has `admin`. It never
writes a key to a log, an error or a reply, and no device ever holds a Kavita
key, token or password.

### Moving over an installation from before

One that lists the `adults` in `[readers]` moves over in this order. Until
the last step everything works as it did.

1. Bring the gateway to Kuri Link 0.7.0 or later. Copy its directory first:
   an older gateway does not start on what a newer one has written.
2. Say who lives in the home, each person once, with `--adult` or `--owner`
   for those who are:

   ```text
   kuri-link-gateway pair phone --nothing --person ana --adult
   kuri-link-gateway pair phone --nothing --person bo
   kuri-link-gateway household
   ```

   Saying it is all the first two are for. Each also prints a ticket, which
   no device needs: withdraw it (`kuri-link-gateway withdraw NAME`, with the
   ticket's name) or let it expire. Check the names against `household`
   before going on: by hand, someone said to be an adult cannot be made a
   minor again. Someone left out is refused by the library from the last
   step on.
3. Stop the bridge, take the line `adults` out of `[readers]`, and start the
   new one, with the admin key in `admin`. It keeps `persons` as it is.

A user the bridge made before is looked at when their person first asks, and
given what the lists say if they have anything else. What an admin gave them
by hand in Kavita is lost then, so give it again afterwards, or change their
email first, as above.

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
any of it, ranges included, and drops the copy after a while (unless the
bridge reads from disk, below). The first page
of a book Kavita has not opened lately waits for that copy, as long as
reading the file from where the library is kept takes, whatever the bridge
asks for; after it, a page by range takes tens of milliseconds.

A page of a comic archive is Kavita's own image, passed on as the archive
holds it.

### Reading from disk

With the library mounted read-only on the bridge's host, and `[disk]` in
the config, the bridge reads a PDF's page from the file itself, and Kavita
copies nothing: the first page of a cold 5 GB scan is there in well under a
second, not after the copy. What a person may read is still Kavita's to say,
on every request:

- For each page not in the cache, the bridge asks Kavita where the
  chapter's file is (`Series/chapter`), as the person, with their own key.
  Kavita says no to someone who may not read the library, and the bridge
  says no with it; there is no way round. No note is kept of whose a path
  is: the next page asks again. The admin key is never used for a path.
- If Kavita cannot answer that question, because it is unreachable or
  answers with a server error, the page fails with that error. It is not
  read through Kavita's whole-file path instead. This is on purpose: the
  bridge reads nothing for a person without Kavita's yes, and a fallback
  taken on a failure would be a way round a refusal that arrives as one.
  The device asks again, as for any page that failed.
- The path is untrusted. It must start with Kavita's root (`disk.kavita`)
  and go on in plain names, as Kavita gave it: no `.`, `..` or empty name,
  nothing made normal. The bridge opens it from the mount's
  directory handle one name at a time, following no symbolic link, even
  one that stays inside, and takes only a regular file of the size Kavita
  has for it.
- A file under 16 MiB is read whole into memory; a bigger one by range,
  only what leads to the page, as above, and a page that is not one JPEG is
  drawn from that page alone. Nothing read is kept; only the page is, as
  any page. The file is never mapped into memory.
- The file's size, times and identity are noted when it is opened and
  checked when the page is done, and the path is followed again to see it
  still leads to that file. A file written to or replaced in between, a
  directory on the way swapped for another, or a file the bridge cannot
  read as above, is read through Kavita instead, and the log says why.
- Access to a page already kept is decided as for any page: Kavita is
  asked for the chapter as the person first. Such a page needs no path.

The bridge starts only if the mount is read-only, and reads no file from a
file system mounted writable under it. Mount the library into
the bridge's container with `:ro`; the bridge still listens on no port, and
runs as a user of its own on a read-only root.

The cost: a bridge broken into could read every file under the mount, not
only what each person's key reaches through Kavita.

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

[disk]                             # optional: the library, read-only
kavita = "/media"                  # where Kavita has it
mount = "/library"                 # where the bridge has it
```

The bridge keeps its key, the gateway's address, `admin`, `persons`, `given`
and the cache in `state`. The first time, leave a back-end ticket from the gateway there as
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
