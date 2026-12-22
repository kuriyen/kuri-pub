# pub's drive (proposed)

pub's drive is a home's files, browsed, fetched and added to from pub's
front anywhere a paired device reaches. The files stay where they are, as
ordinary files in ordinary folders on the machine that stores them: the
drive adds no store, no database and no copy. A PC at home keeps reading
the same folders over its network share, as it does today; the drive is how
everything else reaches them.

A server, the crate `kuri-pub-drive`, runs on the storage host, beside the
folders, and puts them behind the home's Kuri Link gateway as the app
`pub-drive`, registered with the gateway itself as the library's bridge
is. It answers each person as themselves, by what the gateway says of
each request, so no facade passes drive requests on: it would not carry
who is asking. No file is kept anywhere but the storage host.

Nothing here is released: it is the shape proposed before the code.

## What it is not

The drive is the open part: browsing, fetching, adding, moving and taking
away files, in the folders a home chose to share. Sharing links, a file's
earlier versions, rights finer than a folder, audit, and documents edited
together are not here; an organisation's layer adds them above this one,
through the same contract. Nor does it search inside files, make
thumbnails or play anything: books are read through pub's library, and
films and music will be played through their own app, from the same
folders.

## Places

> **Changing:** [setup.md](setup.md#the-drive). Places move out of the config
> file into the drive's state. An owner's device adds them one at a time,
> through owner methods, and a fresh drive shares nothing. What follows
> describes the config this replaces.

A home does not give the drive its disks. It names **places**: folders on
the storage host, each with who may see it and who may change it.

```toml
[[place]]
name = "Mine"                     # what the front shows
path = "/volume1/home/{person}"   # {person}: each person's own folder
write = "self"

[[place]]
name = "Family"
path = "/volume1/family"
read = ["ana", "bo", "di"]
write = ["ana", "bo"]

[[place]]
name = "Films"
path = "/volume1/films"
read = "adults"
kind = "video"                    # a hint for the front, below
```

- `read` and `write` are a list of persons, `adults`, `everyone`, or `self`
  for a place with `{person}`. Write takes in read. A place no one may read
  is refused at start. Who is an adult, and that a person named is still of
  the household, is said by the home's gateway on each request, below.
- A place with `{person}`, which must be the last name of its path, is a
  different folder for each person, made the first time they ask, and no
  one else's: its `read` and `write` can only be `self`.
- No place's folder is, holds or is inside another's, so each file is
  under one rule.
- `kind` (`files` by default, `books`, `video`, `music`, `games`; any
  other word is refused) tells the front which app opens what is inside.
  The drive itself treats every place alike.
- **Books stay with the library.** A minor's books are kept from them by
  their age rating, which only the library applies. A folder the library
  serves is therefore never in a place, whoever may read it: a place for
  adults alone would be one word in this file away from giving every book to
  a minor. The config's `library` lists those
  folders, `[]` if there is none, and the drive refuses to start with a
  place whose folder is, holds or is inside one of them, links resolved.
  Adults manage the library's files over the home's share. The paths are as
  the drive sees them: a second mount of a library folder (a bind mount, a
  share mounted back) is not seen as the same folder, so the drive's host,
  or its container, mounts the places and nothing else.

## Who

As the library's: a person is a name the gateway pairs devices for, and
the gateway tells the drive whose device is calling in each request's
claims. The drive believes nothing else, never a name in the arguments.

Who lives in the home, and who among them is an adult, is one list, the
household, kept at the gateway (Kuri Link 0.7.0 or later) and said on every
request a person's device makes: `household`, and `minor`. The drive has no
list of its own, so what the household says of a person holds from their
next request. What a request does not say is read as the narrowest: not of
the household, and under age.

- A device paired for no one, or for someone who is not of the household,
  is `no_person`, whatever place names them. A person removed loses the
  drive at once; their folder and its files stay where they are.
- Someone of the household no place names is someone all the same: `places`
  answers them with an empty list, and a place they name is `not_found`.
- `everyone` is every person of the household. `adults` are those of them it
  says are not minors.
- What a device may do for its person goes by the role it was paired with
  ([setup.md](setup.md), "What a device may use"). An `app` or `page` device
  may do all its person may. A `preview` device only looks: every change is
  `read_only`, and its `places` say `write: false`. A `setup` page only
  looks too, and only for an owner; for anyone else, and for a device whose
  role is not said, it is `no_person`. The gateway holds each device to the
  methods it was paired for already; the drive checks again, by the table
  every service of pub's sorts its methods in.
- A device paired before there were roles is a `preview`, and a role never
  changes: to add files from it, unpair it and pair it anew with
  `--role app`.
- By hand, a pairing says it: `kuri-link-gateway pair phone --person NAME`,
  with `--adult` or `--owner`; with neither, a new NAME is a minor. With
  `--nothing` in place of the apps it only says it, for a person whose
  devices are paired already. `kuri-link-gateway household` shows the list.

A config from before that lists the `adults` itself is refused at start.
Say each of them to the gateway, look at `household`, then take the line
out.

The drive runs as one user of the storage host, which owns the places'
folders or may write them, and nothing else. Every person's rights are the
drive's own checks above; the host's permissions only bound them.

## Paths

A path is relative to its place, `/`-separated, and each segment keeps the
depot's segment rule (contract.md §1): NFC, no control character, none of
`/ \ : < > " | ? *`, not ending in `.` or a space, not a Windows device
name. So every name the drive makes can be opened from Windows over the
share, and no path climbs out of its place.

On disk, a path is walked one name at a time from the place's folder, each
opened with `O_NOFOLLOW`, so no symbolic link is followed however the
folder changes meanwhile; so are a person's own folder and the drive's own
below. A link inside a place is listed as what it is and is not opened,
entered, moved or removed through the drive. A device, a pipe or a socket
is listed and never opened.

A name on disk that breaks the segment rule, which a PC may well have
made, is listed with `bad: true` and is found by its listed name by every
method, but no new name the drive makes may break it, and none may differ
only in case from a name already in its folder: a PC over the share could
open only one of the two. A name that is not UTF-8 is listed lossily,
`bad`, with an empty `tag`, and cannot be found: it is for the home's own
tools to rename. A path a request gives may hold no empty name, `.` or `..`,
and no NUL.

A folder `.kuri-drive` at the top of each place is the drive's own: its
temporary files in `tmp`, and its trash. It is never listed and no path
may name it, in any case (`.Kuri-Drive` too).

## The contract

In the crate `kuri-pub`, module `drive`. Values are CBOR, in the depot's
encoding subset; faults are kuri-pub's `code: detail`.

| Method | Kind | Args | Answers |
|---|---|---|---|
| `places` | call | none | `[{place, name, kind, write: bool}]` the person may read |
| `list` | call | `{place, dir, after?, limit?}` | `{items: [Entry], next?}`, bytewise order by name |
| `stat` | call | `{place, path}` | `Entry` |
| `get` | stream | `{place, path, offset?, tag?}` | the file's bytes from `offset`, then the end |
| `put` | stream | `{place, path, size, replace?: tag}` | client sends `size` bytes; server answers `{entry: Entry}` or `{error: {code, detail}}`, as the depot's `put` |
| `mkdir` | call | `{place, path}` | `Entry` |
| `move` | call | `{place, from, to, tag}` | `Entry` at `to` |
| `remove` | call | `{place, path, tag}` | `{trashed: text}`, the trash name |
| `trash` | call | `{place, after?, limit?}` | `{items: [{trashed, path, removed, dir, size}], next?}`, newest first |
| `restore` | call | `{place, trashed}` | `Entry` where it was |

`Entry` is `{name, dir: bool, size: uint, modified: time, tag: text, link?:
true, bad?: true}`.

- **`tag`** says which content a path holds: the file's size, its
  modification and change times in nanoseconds, its device and its inode,
  together, opaque to the caller. A change on disk, by the drive or by a
  PC over the share, gives a new tag, even one that sets the modification
  time back (`cp -p`, a PC's client), since no writer can set the change
  time. A folder's tag says the folder, not what is inside it: a folder
  moved or removed under a tag still that folder's takes along whatever it
  holds now, and a removal goes to the trash, so nothing in it is lost.
- **Nothing is replaced unseen.** `put` makes a new file and is
  `conflict` if the path is taken, unless `replace` names the tag the
  caller last saw, and then it is `conflict` if the file changed since.
  `move` and `remove` take the tag of what they act on, with the same
  rule, and `move` never replaces what is at `to`. So two devices, or a
  device and a PC, never overwrite each other without being told.
- **Nothing is lost.** A file a `put` replaces goes to the trash, never
  under: it is moved there first, checked once out of the way, and put
  back, the `put` refused, if it changed since its tag was taken; and if
  the new file then cannot take its place, the old one goes back too. A
  `remove` is checked the same way. So even a write in the instant between
  the last look and the move is kept.
- **`put`** writes into the place's `.kuri-drive/tmp`, on the same
  filesystem, checking the size as it goes; on the end it `fsync`s the
  file, renames it into place (`renameat2` with `RENAME_NOREPLACE`), and
  `fsync`s the folder. A `put` over the size it said is `size_mismatch`;
  one over `max_file_gib` is `too_large`, refused at the open. A dropped
  `put` leaves nothing in the place or in `tmp`. A new name already taken
  is refused at the open, before any byte. The file's folder is found
  again by its path when the bytes are in: one moved or removed meanwhile
  is not followed. Whatever an earlier run left half done in `tmp` or the
  trash is cleared when the drive opens the place. Resuming a `put` is a
  later addition, as for the depot.
- **`get`** sends the file from `offset` to its size when it was opened,
  holding its last chunk back until the file is seen to be what it was
  then. So a file that was changed or cut short while it was sent never
  comes whole.
- **A reader of `get` has to count.** Nothing in the stream says that it
  came short: when the file changed, the drive stops, and the stream ends
  there as a whole one ends, with no error. One cut short on the way may
  end so too. So a reader asks `stat` first, and holds what came against
  its `size`, less `offset`. If it is less, the file did not come, and what
  did come may be of two contents.
- **To go on**, a reader asks again with `offset` where the bytes stopped
  and the `tag` that `stat` gave: `conflict` if the file changed since, and
  then it begins anew, so a resumed fetch never joins two contents. An
  `offset` past the end is `bad_range`.
- **`remove`** moves the file or folder into the place's trash: a folder
  of its own there, named by the time, with the path it came from written
  beside it, so a path of any length can be removed. `restore` puts it back
  if that path is free and its folder there. Only those who may change a
  place see its trash. Emptying the trash is left to the home's own tools,
  or a later method with an age.
- `limit` defaults to 100 and is capped at 1000; `after` is the last name
  seen, compared bytewise, so a listing does not shift under changes. Two
  names listed alike (not UTF-8, so listed lossily) are never split across
  two pages.

Faults: the depot's `bad_name`, `bad_range`, `not_found`, `conflict`,
`size_mismatch`, `too_large`, `storage`, and the library's `no_person`. A
place the person may not read, and anything in it, is `not_found`, as a
series the library does not show; one they may read and not change refuses
every change, and its trash, with `read_only`. Arguments the drive cannot
read, a field it does not know included, are Kuri Link's own fault
`bad_request` (contract.md §4).

## Running it

```text
kuri-pub-drive CONFIG
```

CONFIG is TOML, the places above and:

```toml
state = "/var/lib/kuri-pub-drive"
library = ["/volume1/books"]  # the folders pub's library serves
max_file_gib = 64             # optional: the largest file put takes
```

As the library's bridge: its key and the gateway's address are in `state`,
and the first time it pairs once from a back-end ticket left there as
`gateway.ticket`. It runs read-write only on the places' folders, with no
other share mounted.

It runs on the machine that stores the folders, beside them. Every change
but making a folder stands on changing a name without replacing what is
there: by `renameat2`'s `RENAME_NOREPLACE` where the kernel has it (Linux
3.15 and later), and otherwise by linking the file under its new name,
which fails if the name is taken, then unlinking the old one; a folder,
which cannot be linked, is renamed once its new name is seen to be free,
and a rename never replaces a folder that is not empty. It checks each
place at start, and each person's own folder the first time it is
opened, and refuses a file system that can do neither (a FAT disk, an SMB
mount).

## Order of work

1. The contract module and its tests (paths, tags, the encoding). Done.
2. The server: places, `list`, `stat`, `get`, then `put`, `mkdir`, `move`,
   `remove`, `trash`, `restore`, each tested on a real directory, links
   and races included. Done.
3. On the storage host, beside the library's bridge.
4. The front: a Drive place beside Library.
