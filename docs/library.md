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
  Only a `minor_age_rating` from [before](#moving-over-an-installation-from-before)
  may be lower than all of them, and then a minor reads nothing that is rated.
- A series that is rated leaves the pages of `unrated`, and those behind it
  move up: ask for the first page again rather than for the next.

**Setup's.** No device may ask these, only the home's setup, as itself:

| Method | Args | Answers |
|---|---|---|
| `check` | none | `{ready, server?, needs?}`: whether the library answers and is set up |
| `folders` | none | `[{id, name, folders, elsewhere?}]`: every library there is, with its folders |
| `add_library` | `{name, folder}` | `{id, name, folders, elsewhere?}`: the library it made of that folder, for adults to read until an owner says otherwise |
| `forget` | `{person, number}` | nothing: the person no longer has the library ([below](#someone-who-no-longer-has-it)) |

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

**Made by the bridge.** The first time a device paired for a person the
bridge does not know asks anything, the bridge makes that person a Kavita
user, as [Kavita's admin](#kavitas-admin), gives them a key, adds them to
`persons` in its state, and answers. Adding a reader is then only pairing
their device, as above.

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
  deletes no user it did not make, and to make one it deletes none it
  confirmed: that one may hold
  the person's progress, or be read through another bridge, so it is taken
  as any other name Kavita has, and so is one an admin renamed. (It deletes
  that one too when the person [no longer has the
  library](#someone-who-no-longer-has-it).) So if the bridge was stopped after
  it confirmed someone and before it kept their key, or its state was lost,
  they are refused with `no_person` until an owner takes the library from them
  and gives it back, which makes them anew, or until their key is put into
  `persons` by hand, which keeps their progress. An
  invitation Kavita refuses takes nothing away. One person is made at a
  time, and to the end, even if the device that asked has gone. Give one
  bridge per Kavita the admin key: two making persons at once could still
  cross each other.

### What each reads

An owner says it, with `rules` and `set_rules`, and the bridge keeps it in
`rules` in its state:

- **For each library, who reads it**: no one, adults, or everyone. One that
  no rule names is no one's. A library everyone reads is an adult's too, so
  what is not said of a person gives them less, never more.
- **The highest age rating a minor reads.** Kavita numbers them from 2,
  Early Childhood, to 14, and 2 is what it is until an owner says otherwise.
- **Whether a minor is shown a series with no age rating.** Until an owner
  says so they are not: a series is a child's once it is rated as one.

An adult gets the adults' libraries and no age limit. Anyone else, and
anyone the household does not say is an adult, gets the libraries everyone
reads, and Kavita's own age limit as well, so two gates keep them, not one.
So a home may give minors every library and rate what is meant for them, or
keep children's books in a library of their own. No file moves for the first.

Kavita reads an age rating from the files where they carry one. `unrated`
lists the series that have none, and `rate` gives one, in Kavita, locked, so
that it stays whatever the files say later.

**"Rating Pending" is no rating, so the bridge takes it away.** A file may say
of itself that its rating is pending. Kavita 0.9.1.4 counts that as a rating,
lower than every other, and by itself would show such a series to a minor
whatever their limit, also when series with no rating are hidden from them.
So the bridge changes what Kavita has:

- Before a minor is given any answer, the bridge asks Kavita, as that minor,
  whether it shows them such a series. If it does, the bridge gives each of
  them the rating Kavita has for "unknown", as its admin, and locks it, so
  that it stays when Kavita reads the files again. Then it looks for the
  answer anew. It is asked each time, since Kavita may find new files at any
  time.
- From then on it is a series that no one has rated: shown to a minor only if
  an owner says those are, and in `unrated` until an owner rates it. One an
  owner has rated is never changed.
- The files are not touched. A rating that a file is given later is not read
  either, because of the lock: rate the series with `rate`.
- While it cannot be changed, a minor who would be shown such a series is
  refused: with `not_ready` if the bridge knows no admin of Kavita's, with
  `storage` if Kavita failed.
- What only adults may read stays as it is until a minor may read it too;
  `unrated` lists it meanwhile.

While Kavita has no library of a name someone is to read, their user is
neither made nor changed, and they are refused: nobody is ever given less than
the rules say without being told. The bridge names it in its log when it
starts, and `rules` shows it with no `id`.

**Kept in step.** A user the bridge made reads what the household and the
rules say now, not what they said when the user was made:

- When someone turns from a minor to an adult or back, or an owner changes
  the rules, the bridge changes their user in Kavita, as the admin,
  before it answers their next request, and asks Kavita whether the change
  was kept. Their progress, their lists and their key stay as they are.
- A request that is under way when that happens is not answered with what it
  had: it begins again. So once `set_rules` has answered, nothing is answered
  by the rules from before. An image that was on its way already goes on to
  its end.
- If the user cannot be changed the person is refused until they are: with
  `no_person` when someone has to act first (Kavita has no library of a
  name in the rules, or does not take the admin key), with `storage` when
  Kavita failed or cannot be reached.
- What each user was last given is kept in `given` in the bridge's state. A
  user is taken out of it before they are changed, and is in it again once
  Kavita has kept the change, so a bridge that stops in between asks Kavita
  when it starts again. While `given` cannot be written, no one in it is
  changed, and who needs a change is refused with `storage`.
  What an admin changes for them in Kavita meanwhile stands, until what the
  household or the rules give them is something else; then they are given
  that, and only that. To give everyone what the rules say again, as after
  putting back a backup of Kavita, or after making a library there again by
  hand, stop the bridge, delete `given` and start it.
- To say yourself what one of these users may read, whatever the household
  says, give them another email in Kavita: the bridge then takes them as
  made by hand.
- An admin of Kavita reads everything whatever they are given, and the
  bridge takes that role from no one. Someone with it is answered as an
  adult, and refused if they are under age.
- Without an admin the bridge can change no one. An adult reads what they were
  last given; a minor is answered only if `given` says it was a minor's.
  So put the key back before the rules or anyone's age change.

**By hand.** The bridge reads `persons` when it starts, so change it by hand
only while the bridge is stopped. What a user made by hand may read is said
in Kavita alone: the bridge never changes them, and neither the rules nor the
household's word on their age reaches them. To add one, make
their user in Kavita's admin with the libraries they may read and the role
`Login`, copy their API key (the user's settings, "API Key"), and put it in
`persons`.

The keys are in `persons` in the bridge's state, one person a line:

```text
# name   Kavita API key
ana      0123abcd-…
bo       4567ef01-…
```

### Kavita's admin

The bridge makes users, changes them, rates series and makes libraries as an
admin of Kavita, and that is the bridge's own:

- **A Kavita that has just been put up has no admin**, and makes one of
  whoever asks first. The bridge asks when it starts, and again until Kavita
  answers. It makes `pub.library`, a name no person can have, with a password
  it makes, and then a key in that admin's name. So put Kavita up where no
  one else reaches it before the bridge does: on loopback, or on a network
  of the two containers.
- The password, in `admin-password`, and the key, in `admin`, stay in the
  bridge's state. No one is told either; no device and no other program needs
  one. Each is written down before the next step needs it, and each step
  looks first at what is there, so a bridge stopped anywhere goes on from
  there. If others may look into the state and the bridge cannot close it to
  them, it makes no admin.
- **A Kavita that has an admin the bridge does not know** is not taken over.
  `check` says `admin` is needed, and an owner's method is refused with
  `not_ready`, and both say what to do: give the bridge a fresh Kavita of its
  own, or put an API key of that admin's in `admin`, on a line of its own
  (`chmod 600`). The second is found with the next `check`, without a
  restart.

`persons`, `admin` and `admin-password` are the most valuable secrets the
bridge keeps, and the last two weigh the most: `persons` lets one read what
each person may, but the admin is all of Kavita, every user and every library,
so a bridge broken into with it gives away the whole library server. The
bridge closes its state to everyone else (0700), and starts only if each of
them is its own user's and no one else may open it (0600). It never
writes one to a log, an error or a reply, and no device ever holds a Kavita
key, token or password.

### What Kavita sends out of the home

Kavita sends its makers statistics each day, unless told not to. Those of
0.9.1.4 hold no name of a person or a book. They hold a number that stands for
the installation, the version, the system it runs on, how many libraries,
series and files there are, how each library is set, and of each user, under a
number: their roles, age limit and language, when they last signed in and
read, and how much they have read in all.

**The bridge turns them off**, in a Kavita whose admin it made (above), as soon
as it has. A new Kavita sends its first ones at an hour of the day that it
picks by chance, so as a rule none have been sent by then.

- **Its makers hear of that**: as they are turned off, Kavita sends the number
  of the installation, to say that nothing more comes, and again whenever
  someone saves Kavita's settings while they are off. The bridge cannot keep
  it from that, and saves them only this once.
- **It is done once**, and `statistics` in the bridge's state says that it was.
  An owner who wants to send them turns them on in Kavita's own settings, and
  the bridge leaves them on.
- A Kavita that had an admin before the bridge came is someone's, and stays set
  as they set it.
- If Kavita does not take it, the bridge says so in its log and tries again at
  its next start.

Kavita also asks GitHub whether there is a newer version of it. That is not
turned off, and says nothing of the home but its address.

### Someone who no longer has it

`forget` drops a person: setup asks for it when they leave the household, or
when the library is taken back from them (setup.md, "The household").

- Their key goes from `persons`, and what the bridge knows of them from
  `given`. Then their user is deleted in Kavita, with their progress, their
  lists and their bookmarks, and Kavita is asked whether they are gone. It is
  the user with the bridge's email for that person, whatever they are called
  now, and confirmed or not: here a user someone confirmed goes too, since an
  owner asked.
- **`number`** is the household's change that took the library from them. The
  bridge keeps the newest it has done for each person, in `forgotten`, for
  good, and answers that number or an earlier one without doing anything. So
  setup may ask again when it did not hear the answer, and a person who was
  given the library back since is not dropped by a change from before that.
- It answers when all of it is done and written down. Whatever stops it in
  between, the person's key is gone first, so no one is answered as them; and
  asked again, it goes on.
- A request of theirs that is under way at that moment is refused with
  `no_person`, and makes no user after it, wherever it is. One that comes
  later is the gateway's word that they have the library again, and is
  answered as someone new's: so setup takes the library from their devices
  first.
- A user made by hand is an admin's to keep. The bridge drops the key it had,
  and leaves the user in Kavita.
- With no admin the bridge cannot delete a user it made. It drops nothing
  then, and says `not_ready`.

### Moving over an installation from before

One that has `[readers]` in `library.toml` goes on running as it is: at its
first start the new bridge reads the lists into its rules, once, and says so
in its log. From then on an owner's word is what counts, and nothing
`[readers]` says is read any more. Every start says that until it is taken
out. An `adult_libraries` name becomes a library adults read,
a `minor_libraries` name one that everyone reads, and `minor_include_unknowns`
whether a minor is shown what has no rating.

It is moved and not honoured beside the rules, because two places that say who
reads what would sooner or later say two things, and the one an owner sees in
the app has to be the one that holds.

A list of `adults` in it says nothing any more, and does not keep the bridge
from starting. But whoever it named is a minor until the household says
otherwise, so do these in order; until the last step everything works as it
did:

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
3. Stop the bridge and start the new one, with the admin key in `admin` where
   it was. It keeps `persons` as it is.

A user the bridge made before is looked at when their person first asks, and
given what the rules say if they have anything else. What an admin gave them
by hand in Kavita is lost then, so give it again afterwards, or change their
email first, as above.

### What a person sees of others' books

A series Kavita does not show the person is `not_found` to them, and so is
anything the bridge asks about it on their behalf (whether it is wanted,
putting it on the list). Kavita 0.9.1.4 answers such a series with 404, but
no release promises that, so the bridge counts a series as shown only if
Kavita answers with that very series: an empty answer, `null` or another
series is `not_found` too.

A reading list or a collection that someone has promoted, by hand in Kavita,
is listed to others under its own title and with its whole count. What is in
it is not: Kavita 0.9.1.4 gives each reader only the chapters and series they
may read, so a list of books someone else may read comes to them empty,
though its count says how many it holds. Kavita keeps only some of them from
a minor, by the ratings of what is in them, and none by its library. The
title and the count are its owner's to choose, so promote one only if its
title is fit for everyone in the home. Those Kavita makes of what the files
say are not promoted.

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
bridge's `cache` too; and when a Kavita that has no one in it takes its place,
`admin`, `persons` and `given` as well, whose keys it does not know.

## Libraries and their folders

Setup makes them, with `add_library`, after it has asked the drive about the
folder (setup.md, "The library"). The bridge sees to its own part:

- The folder is in the books share, by its path on the machine that stores
  the files. The bridge looks for it on its own mount of the share, one name
  at a time and following no symbolic link, and asks Kavita whether it is
  there where Kavita runs. Kavita 0.9.1.4 itself takes any path, also one
  where there is nothing.
- It is no other library's folder, holds none and is inside none, and no
  other library has the name. Kavita takes a second library of the same files
  without a word, and then whoever may read one of the two reads them.
- A new library is adults' to read, whatever was said of an earlier one of
  its name: an adult who read that one reads this one, and a minor does not.
  An owner opens it to everyone, or closes it.
- It is a library of Kavita's kind for books, in which comics, scans, PDFs and
  EPUBs are read alike. What the files say of themselves is read, their age
  rating too. Kavita asks no one outside the home about them.
- Kavita looks through a new library at once. If it is looking through another
  at that moment it puts the new one off by three hours, so the bridge asks it
  again until it has looked. An empty folder is looked at again by Kavita's
  own timetable, once there is something in it.

No method takes a library away: until one does, `set_rules` closes it to
everyone, and an admin deletes it in Kavita.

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

[disk]                             # optional: the books share, read-only
kavita = "/media"                  # where Kavita has it
mount = "/library"                 # where the bridge has it
share = "/volume1/books"           # where the machine that stores it has it
```

Without `[disk]` every PDF is read through Kavita. Without its `share` the
bridge cannot tell which folder setup means, and `add_library` is refused with
`not_ready`.

What the bridge keeps is in `state`, which it makes if it is not there and
closes to everyone else:

| Name | What it is |
|---|---|
| `backend.key`, `gateway` | its own key, and the gateway's address |
| `admin`, `admin-password` | Kavita's admin ([above](#kavitas-admin)) |
| `persons` | each person's Kavita key |
| `rules` | who reads what, as an owner said |
| `given` | what each user the bridge made was last given |
| `forgotten` | the newest `forget` it has done for each person |
| `statistics` | there once it has turned off Kavita's statistics |
| `cache` | PDFs and drawn pages: the only one that may go |

The first time, leave a back-end ticket from the gateway there as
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
