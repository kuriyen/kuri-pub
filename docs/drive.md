# pub's drive

pub's drive is a home's files, browsed, fetched and added to from anywhere a
paired device reaches. The files stay where they are, as ordinary files in
ordinary folders on the machine that stores them: the drive adds no store,
no database and no copy. A PC at home keeps reading the same folders over
its network share, as it does today; the drive is how everything else
reaches them.

A server, the crate `kuri-pub-drive`, runs on the machine that stores the
files, beside the folders, and puts them behind the home's Kuri Link gateway
as the app `pub-drive`, registered with the gateway itself as the library's
bridge is. It answers each person as themselves, by what the gateway says of
each request, so no facade passes drive requests on: it would not carry who
is asking.

[Setting it up](#setting-it-up) goes step by step. The rest says what the
drive promises, and to whom.

## What it does not do

The drive is the open part: browsing, fetching, adding, moving and taking
away files, in the folders the home's owners chose to share. Sharing links,
a file's earlier versions, rights finer than a folder, audit, and documents
edited together are not here; an organisation's layer adds them above this
one, through the same contract. Nor does it search inside files, make
thumbnails or play anything: books are read through pub's library, and
films and music will be played through their own app, from the same
folders.

Know these too before you rely on it:

- The page in this repository, `app/`, has no screen for the drive. Its
  screens are in pub's app, which has a repository of its own. What is here
  is the server and its contract, for a program to call.
- It is no backup. The trash is on the same disk as the files.
- The trash is emptied by hand ([The trash](#the-trash)). Until then what
  was removed or replaced takes up its room.
- An upload broken off begins again from its start. A fetch goes on from
  where it stopped.
- Whoever may change a place can fill its disk: only the size of one file
  is capped. An upload that stops sending keeps what it sent until its
  connection closes.
- It changes nothing on a network share, on a FAT disk, or on a disk
  mounted inside a place ([What a place is on](#what-a-place-is-on)).

## Setting it up

In a home that has setup, none of this is done by hand: the program that runs
pub's services where the files are runs the drive too, and an owner adds it
from the setup page ([files.md](files.md)). What follows is for a drive that
runs by itself.

You need:

- the machine that stores the files. It runs Linux 3.10 or later, with
  `/proc`; the drive runs on it and not on one that only mounts its folders
  over the network;
- a Kuri Link gateway, 0.7.0 or later, that this machine reaches
  ([its docs](https://github.com/kuriyen/kuri-link) say how to run one).

The names and paths below are examples.

1. **Build it**, with the Rust that `rust-toolchain.toml` names, which
   `rustup` fetches by itself, and a C compiler:

   ```text
   cargo build --release --locked -p kuri-pub-drive
   ```

   The program is `target/release/kuri-pub-drive`; copy it to
   `/usr/local/bin`. For a storage box with another processor, or an older
   system, build one that needs nothing of the box's own libraries. For a
   32-bit ARM box, with clang:

   ```text
   export CC_armv7_unknown_linux_musleabihf=clang
   export CFLAGS_armv7_unknown_linux_musleabihf=--target=armv7-unknown-linux-musleabihf
   export AR_armv7_unknown_linux_musleabihf=ar
   export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=rust-lld
   cargo build --release --locked -p kuri-pub-drive --target armv7-unknown-linux-musleabihf
   ```

2. **Give it a user of its own**, never root, and let that user into the
   folders it is to serve. It must be able to read them, and to change those
   that are changed through it. A group that everyone at home is in does
   both, and keeps what the drive makes open to the PCs on the share, and
   theirs to it:

   ```text
   useradd --system --home-dir /var/lib/kuri-pub-drive --shell /usr/sbin/nologin kuri-pub-drive
   install -d -m 700 -o kuri-pub-drive -g kuri-pub-drive /var/lib/kuri-pub-drive

   groupadd family
   usermod --append --groups family kuri-pub-drive
   chgrp -R family /srv/family
   find /srv/family -type d -exec chmod 2770 {} +
   find /srv/family -type f -exec chmod 660 {} +
   ```

3. **Say where it may share from**, in `/etc/kuri-pub-drive.toml`:

   ```toml
   # Where the drive keeps its key, the gateway's address, and the places.
   state = "/var/lib/kuri-pub-drive"
   # The folders it may make places in. The home's owners pick from what is in
   # them, in the app, and nothing outside them is ever shared.
   roots = ["/srv"]
   # Folders in the roots that no place may meet and no one is shown.
   keep_out = ["/srv/depot"]
   # The folders pub's library serves, or [] if there is no library.
   library = ["/srv/books"]
   ```

   `state` and `roots` must be said. The drive shares nothing for being
   given a root: what is shared, and with whom, the owners say later
   ([Places](#places)).

   In `keep_out`, list what other programs on this machine keep to
   themselves inside a root: the gateway's directory, a depot's store, the
   library bridge's `state`. The drive knows by itself only of its own
   `state`.

   `library` is for a home that has no setup ([setup.md](setup.md)). With
   one, leave it out: setup tells the drive, and until then the drive
   answers nobody else. What is said here and what setup tells are both
   kept out.

   `max_file_gib` is the largest file a `put` takes: 64 if it is not said.

4. **Pair it with the gateway.** On the gateway's machine, as the user that
   runs the gateway:

   ```text
   kuri-link-gateway pair back-end
   ```

   It prints a ticket, good once and for ten minutes. On the drive's
   machine, put it in `gateway.ticket` in `state`, where only the drive's
   user can read it (paste it, then Enter and Ctrl-D):

   ```text
   install -m 600 -o kuri-pub-drive -g kuri-pub-drive /dev/stdin /var/lib/kuri-pub-drive/gateway.ticket
   ```

5. **Start it**, once by hand, to see what it says:

   ```text
   sudo -u kuri-pub-drive kuri-pub-drive /etc/kuri-pub-drive.toml
   ```

   ```text
   serving pub-drive as 3f1c7a09d2 through the gateway 9a04be61f7
   no place yet: an owner of the home adds them, in the app
   registered with the gateway: devices paired with it reach the drive
   ```

   It pairs, removes the ticket, and finds the gateway by itself from then
   on. This first time it may say, before the last line, that the gateway
   refused it: it had asked before it was paired. If it does not start, it
   says why, and if a folder it was given is not there, it says so. Then
   have the system start it, after the disks are mounted. With systemd, in
   `/etc/systemd/system/kuri-pub-drive.service`:

   ```ini
   [Unit]
   Description=pub's drive
   RequiresMountsFor=/srv
   Wants=network-online.target
   After=network-online.target

   [Service]
   User=kuri-pub-drive
   ExecStart=/usr/local/bin/kuri-pub-drive /etc/kuri-pub-drive.toml
   Restart=on-failure
   RestartSec=5s

   [Install]
   WantedBy=multi-user.target
   ```

   ```text
   systemctl enable --now kuri-pub-drive
   ```

6. **Let people in.** Each device is paired for a person and with a role, on
   the gateway's machine:

   ```text
   kuri-link-gateway pair phone --role app --app pub-drive --person di --owner
   kuri-link-gateway pair phone --role app --app pub-drive --person ana --adult
   kuri-link-gateway pair phone --role app --app pub-drive --person bo
   kuri-link-gateway household
   ```

   `di` is an owner of the home, who says what is shared; `ana` is an adult,
   and `bo`, of whom nothing else is said, under age. Add `--app` once more
   for each other app the device may use. For a device already paired,
   `kuri-link-gateway scope KEY` with every `--app` it is to have, the
   drive's among them, gives it those; `kuri-link-gateway status` shows the
   keys. [Who](#who) says what each person and device gets.

7. **Share a folder.** From here on nothing is done on this machine. On an
   owner's device, pick a folder in one of the roots and give it a name. It
   is the owners' alone until you say who reads it and who changes it.

Start the drive again after changing its config.

### Moving over an installation from before

A drive whose config lists its places, or the `adults`, moves over in this
order. Until the last step everything works as it did.

1. Bring the gateway to Kuri Link 0.7.0 or later. Copy its directory first:
   an older gateway does not start on what a newer one has written.
2. Say who lives in the home, each person once, with `--adult` or `--owner`
   for those who are. At least one is an owner:

   ```text
   kuri-link-gateway pair phone --nothing --person di --owner
   kuri-link-gateway pair phone --nothing --person ana --adult
   kuri-link-gateway pair phone --nothing --person bo
   kuri-link-gateway household
   ```

   Saying it is all the first three are for. Each also prints a ticket, which
   no device needs: withdraw it (`kuri-link-gateway withdraw NAME`, with the
   ticket's name) or let it expire. Check the names against `household`
   before going on: by hand, someone said to be an adult cannot be made a
   minor again. Someone left out is refused by the drive from the last step
   on. If the library's bridge has moved over already, this is done.
3. Write down the places. Then stop the drive, take the line `adults` and
   every `[[place]]` out of its config, add `roots`, which are folders that
   hold those of the places, and `library` if it is not there, and start the
   new one.
4. As an owner, add each place again, with the folder it had and who reads
   and changes it. One whose path ended in `{person}` is now each person's
   own, in the folder before that. Until then no one sees any of them.

The files stay as they are, and so does the trash in each folder. Two things
change:

- A device paired before there were roles is a `preview`, which only looks,
  and a role never changes. To add files from it, unpair it
  (`kuri-link-gateway unpair KEY`) and pair it anew with `--role app`.
- Adding a place is refused, and says why, if its folder meets another or
  the drive cannot tell whether it does, and one on a network share or a FAT
  disk is only read.

## Places

A home does not give the drive its disks. It names **places**: folders on
this machine, each with who may read it and who may change it. The home's
owners add them, one at a time, from the app or the setup page, and nothing
on this machine is edited for it. A fresh drive has none and shares nothing.

A place is a folder in one of the roots, and:

- **a name**, which the front shows. It may change; the folder does not.
- **who reads it and who changes it**: the owners, the adults or everyone,
  and any others by name. Whoever changes a place reads it. A new one is
  the owners' alone until they say otherwise. Who is an owner or an adult,
  and that a person named is still of the household, is said by the home's
  gateway on each request, below.
- **nobody**, for who changes it, makes a place that is only read, by the
  owners too: the drive puts nothing of its own there, so the drive's user
  needs no right to write it, and its disk may be mounted read-only.
- **each person's own, in this folder**, for a place that is added once and
  is another folder for each person: `/srv/home` holds `/srv/home/ana` and
  `/srv/home/bo`, each made the first time they ask, and no one else's, not
  even an owner's to look into. Who reads and who changes it says who has
  one.
- **what is in it** (`files`, `books`, `video`, `music` or `games`), which
  tells the front which app opens it. The drive itself treats every place
  alike.

Three things hold whoever asks:

- **Each file is under one rule.** No place's folder is, holds or is inside
  another's.
- **What is not to be shared is not to be picked**: the drive's own `state`,
  where its key is, and whatever `keep_out` lists. Neither is shown when an
  owner looks for a folder.
- **Books stay with the library.** A minor's books are kept from them by
  their age rating, which only the library applies. A folder the library
  serves is therefore never in a place, whoever may read it: a place for
  adults alone would be one tap away from giving every book to a minor.
  Setup tells the drive which folders those are, before the library serves
  them, and is refused one that a place has; the drive refuses a place that
  is, holds or is inside one. Adults manage the library's files over the
  home's share.

When a person leaves the home, or the drive is taken from them, their next
request is refused, and setup has the drive take them out of every place's
list. Their own folder and all files stay where they are.

**A name used again gets the folder that was left.** A person's own folder is
found by their name alone, so whoever has that name next has all that is in
it, its trash too. Setup gives no name a second time ([setup.md](setup.md),
"The household"). Where people are paired by hand, and someone new is to have
the name of one who left, an owner first has the old folder moved out of the
place, on this machine, and the drive started again: until then it goes on
serving the folder it has open. Only then is the new person paired.

```text
mv /srv/home/ana /srv/ana-before
```

One drive at a time changes a folder: a second, given a folder of the
first's, is refused.

### How folders are told apart

When a place is added, when the library is given a folder, and as the drive
starts, it opens the folders and goes by those themselves, not by their
paths: a link to a library folder is that folder, and so is a mount of it, or
of a part of a disk that holds it, wherever it is mounted (a container's
volumes are such mounts), or one mounted somewhere inside a place. From then
on it serves the folder it opened, whatever its path leads to later. So:

- The drive must see the library's folders and those in `keep_out`, though
  it needs no right to read what is in them. In a container, mount them too,
  read-only. While one is not there nothing can be told apart from it: no
  place is added, and as the drive starts all are closed.
- Start it once the disks are mounted, and again after mounting something
  inside a place or a folder of the library's: it does not see that by
  itself.
- Where it cannot tell whether two folders meet, the second is refused.
  Three kinds of mount show files that are somewhere else as well and do not
  say where:
  - a union of disks (mergerfs, overlayfs). Two folders of one union are told
    apart by their paths on it, so give the roots, `library`, `keep_out` and
    `state` all as folders of the union, or all as folders of the disks
    under it;
  - a network share, which may be this machine's own. Give the folder as it
    is on the disk;
  - the root of a chroot, which the kernel does not list among the mounts.
    Mount that folder on itself before the chroot is entered
    (`mount --bind DIR DIR`).
- It does not see that a file in a place is a copy of a book, or a hard link
  to one.

A place whose folder is not there, or no longer apart from the rest, does not
keep the drive from starting. It is **closed**: the others are served, the
owners see why, and it is served again by itself once that is put right.

### What a place is on

A place that is changed is on a file system of this machine's own disks, and
one that keeps files apart from each other: ext4, XFS, Btrfs, ZFS and the
like. Over a network share (NFS, SMB, a virtual machine's shared folder) the
drive would learn late or never that a PC changed a file, and FAT and exFAT
keep too little of a file to tell. The drive refuses to change anything on
those, by name. A place that is only read may be on them, and one added
there, or on a disk mounted read-only, is that by itself.

A disk mounted inside a place is only read as well, since nothing can be
renamed from one file system to another: every change there is refused,
`storage`. To change what is on it, mount it elsewhere and make it a place of
its own.

## Who

A person is a name the gateway pairs devices for, and the gateway tells the
drive whose device is calling in each request's claims. The drive believes
nothing else, never a name in the arguments.

Who lives in the home, and who among them is an adult, is one list, the
household, kept at the gateway (Kuri Link 0.7.0 or later) and said on every
request a person's device makes: `household`, and `minor`. The drive has no
list of its own, so what the household says of a person holds from their
next request. What a request does not say is read as the narrowest: not of
the household, and under age.

- A device paired for no one, or for someone who is not of the household,
  is `no_person`, whatever place names them. A person removed loses the
  drive from their next request on; their folder and its files stay where
  they are. A file on its way in or out just then goes by what the gateway
  said as it began, so it comes to its end. It is ended there only if the
  place let them in by name, once setup has the drive `forget` them.
- Someone of the household no place names is someone all the same: `places`
  answers them with an empty list, and a place they name is `not_found`.
- `everyone` is every person of the household. `adults` are the owners, and
  those of the others it says are not minors.
- **Owners** say what is shared, from a device paired as `app` or `setup`.
  An owner on any other device is told `read_only`, as anyone else is: the
  everyday page is code that the home's own assistant may change, so nothing
  that could widen what is shared is done from there.
- What a device may do for its person goes by the role it was paired with
  ([setup.md](setup.md), "What a device may use"). An `app` or `page` device
  may do all its person may. A `preview` device only looks: every change is
  `read_only`, and its `places` say `write: false`. A `setup` page only
  looks too, and only for an owner; for anyone else, and for a device whose
  role is not said, it is `no_person`. The gateway holds each device to the
  methods it was paired for already; the drive checks again, by the table
  every service of pub's sorts its methods in.
- By hand, a pairing says it: `kuri-link-gateway pair phone --person NAME`,
  with `--adult` or `--owner`; with neither, a new NAME is a minor. With
  `--nothing` in place of the apps it only says it, for a person whose
  devices are paired already. `kuri-link-gateway household` shows the list.

A config from before that lists the `adults` itself is refused at start
([Moving over](#moving-over-an-installation-from-before)).

Other services of the home ask nothing of the drive but what setup does,
[below](#the-owners-and-setups-methods), and none is answered as a person.

The drive runs as one user of this machine, which owns the places' folders
or may write them, and nothing else. Every person's rights are the drive's
own checks above; the machine's permissions only bound them.

**Who may open what the drive makes, over the share,** is said by the folder
it is made in, and not by the drive's umask: a new folder has its folder's
permissions, a new file the same without execute, and both its group if the
folder hands that on (setgid). A file replaced keeps the permissions and the
group it had. A person's own folder is made for the drive's user, and its
group to read (0750); to let the person's own account in on the share, make
the folder yourself before they first ask. Where access lists (ACLs) are
used, a new file has the one that the place's top folder hands on, as it was
when the drive first served the place, and not one that only a folder further
down does: the drive makes it in its own folder at the top first.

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
and no NUL. A name longer than the disk holds, 255 bytes on most, is
`bad_name`.

A folder `.kuri-drive` at the top of each place that is changed is the
drive's own: its temporary files in `tmp`, and its trash. It is never listed
and no path may name it, in any case (`.Kuri-Drive` too). A PC sees it over
the share, and only the drive's user can open it; Samba hides it with
`veto files = /.kuri-drive/`.

## The contract

In the crate `kuri-pub`, module `drive`. Values are CBOR, in the depot's
encoding subset; faults are kuri-pub's `code: detail`.

| Method | Kind | Args | Answers |
|---|---|---|---|
| `places` | call | none | `[{place, name, kind, write: bool, own?: true}]` the person may read |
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
true, bad?: true}`. A `place` is an id: it stays the same when the place's
name changes, and is never given to another. `own` says that what is inside
is the person's own, each other person's being another folder.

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
  device and a PC, never overwrite each other without being told. Of
  devices that change one name at the same moment, one does what it asked
  and each of the others is told `conflict`.
- **Nothing is lost.** A file a `put` replaces goes to the trash, never
  under: it is moved there first, checked once out of the way, and put
  back, the `put` refused, if it changed since its tag was taken; and if
  the new file then cannot take its place, the old one goes back too. A
  `remove` is checked the same way. So even a write in the instant between
  the last look and the move is kept: under its name, or in the trash if
  another file has taken that meanwhile.
- **`put`** writes into the place's `.kuri-drive/tmp`, on the same
  filesystem, checking the size as it goes; on the end it `fsync`s the
  file, renames it into place, and `fsync`s the folder. A `put` over the
  size it said is `size_mismatch`; one over `max_file_gib` is `too_large`,
  refused at the open, and so is one the disk has no room for now,
  `storage`. That room is not kept for it: if the disk fills up meanwhile,
  it ends with `storage`. A new name already taken is refused at the open,
  too, before any byte. A `put` that ends early, however it does, leaves
  nothing in the place or in `tmp`, and is begun again from its start:
  resuming one is a later addition, as for the depot. The file's folder is
  found again by its path when the bytes are in: one moved or removed
  meanwhile is not followed. Whatever an earlier run left half done in
  `tmp` or the trash is cleared when the drive opens the place.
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
  place see its trash.
- `limit` defaults to 100 and is capped at 1000, and at 500 for `trash`,
  whose items hold whole paths; `after` is the last name seen, compared
  bytewise, so a listing does not shift under changes. Two names listed alike
  (not UTF-8, so listed lossily) are never split across two pages. `next` is
  there while there may be more, so a page is the last when it has none.

Faults: the depot's `bad_name`, `bad_range`, `not_found`, `conflict`,
`size_mismatch`, `too_large`, `storage`, and the library's `no_person`. A
place the person may not read, and anything in it, is `not_found`, as a
series the library does not show; one they may read and not change refuses
every change, and its trash, with `read_only`. Arguments the drive cannot
read, a field it does not know included, are Kuri Link's own fault
`bad_request` (contract.md §4).

### The owners' and setup's methods

Which folders are places is the owners' to say, from the app or the setup
page. Which are the library's is setup's. All of these are calls.

| Method | Who | Args | Answers |
|---|---|---|---|
| `all_places` | an owner | none | `[PlaceRule]`, in the order added |
| `roots` | an owner | none | `[{root}]`, the folders the drive was given |
| `browse` | an owner | `{root, dir, after?, limit?}` | `{free: bool, place?, items: [Folder], next?}`, bytewise order by name |
| `add_place` | an owner | `{root, dir, name, kind?, each?: true, read?: Who, write?: Who}` | `PlaceRule` |
| `change_place` | an owner | `{place, tag, name?, kind?, read?: Who, write?: Who}` | `PlaceRule` |
| `remove_place` | an owner | `{place, tag}` | nothing |
| `meets_place` | setup | `{folder}` | `[{place, name}]`, those it meets |
| `library_folders` | setup | `{folders: [text]}` | nothing |
| `forget` | setup | `{person, number}` | nothing |

`PlaceRule` is `{place, name, kind, root, dir, each?: true, read: Who, write:
Who, only_read?: true, closed?: {code, detail}, tag}`, `Folder` is `{name,
free: bool, place?, bad?: true}`, and `Who` is `{group, persons?: [text]}`,
where `group` is `nobody`, `owners`, `adults` or `everyone`.

- **An owner** here is one on a device paired as `app` or `setup`. Anyone
  else of the household is refused with `read_only`, an owner on the everyday
  page too, before the arguments are looked at: so it says nothing of what
  is there. A device of no one of the household is `no_person`, as
  everywhere. The last three answer a service of the home that is named
  `setup`, and refuse anything else with `read_only`.
- **Who.** An owner of the home is in every group but `nobody`: they could
  let themselves in anyway, and this way a place is never one that nobody
  reads. `persons` are let in besides the group: a list alone is `owners`
  and those persons. `nobody`, for `write` alone, is a place that is only
  read, by owners too. Who changes a place reads it, whatever `read` says.
- **`add_place`** makes a place of a folder that is there: one of the roots,
  or one below it. What it does not say is the narrowest: `read` and `write`
  are the owners' alone, or `write` is nobody's where the disk takes no
  change (`only_read`). With `each` it is each person's own: a folder for
  each in this one, made when they first ask, for those `read` and `write`
  name. No one reaches another's, not even an owner. A place never becomes
  one or stops being one, nor changes its folder: remove it and add another.
- **`change_place`** changes what it names and leaves the rest. It and
  `remove_place` take the place's `tag` as last seen, and are `conflict` if
  it changed since, so of two owners who change one place at once, one is
  told.
- **`remove_place`** stops sharing the folder. Nothing in it is touched:
  its files stay, and so does its trash, which is there again if the folder
  is made a place again.
- **`browse`** goes into one folder at a time, from a root, and follows no
  link. It shows folders alone, never a file, and leaves out those no place
  may be: the library's, those the drive and the programs beside it keep to
  themselves, and any `.kuri-drive`. `free` says whether a folder can be made
  a place as it is: it is not in one, holds none, and holds nothing that is
  left out. It does not look inside a place: then `items` is empty and
  `place` says which, since nothing in there can be picked, and the folder
  may hold what is each person's own.
- **`library_folders`** replaces all it was told before, or, if one of them
  meets a place, is refused whole and changes nothing. Both checks are made
  under one lock with `add_place`'s, so of a place and a library folder that
  meet, whichever comes second is refused. The drive keeps the folders it was
  told, so it needs telling again only when they change.
- **`forget`** takes the person out of every place's `persons`, so that a
  person given the drive again starts from nothing but what everyone has.
  Their own folder and every file stay, for whoever has that name next
  ([Places](#places)). `number` is the change that took the drive from them:
  asked again with the same or an earlier one, it answers and does nothing.
- **A change takes effect for the next request**, and is on the disk before
  it is answered. What was under way under the old rules is finished first,
  but for a `get` or a `put`, which may go on for hours: one whose person may
  no longer do it is ended there. The `get` comes short, as when its file
  changed, and the `put` answers `not_found`, or `read_only` if they may
  still read the place, and leaves nothing. Any other goes on as if nothing
  had changed.

A drive has at most 100 places, and 50 persons in one list. Names are 1 to
128 bytes, with no control character and no space at either end, and no two
places' are the same but for case.

Their faults, besides those above:

- `not_ready`: the drive has not been told the library's folders yet. It
  refuses everything but `library_folders` and `forget` until then, from
  everyone, since it cannot know which folders to keep out.
- `not_apart`: the folder is, holds or is inside another place's, one of the
  library's or one of those no place may be, or the drive
  [cannot tell](#how-folders-are-told-apart). The detail says which.
- `not_found`: no such root, folder or place.
- `conflict`: the place changed since its `tag` was seen.
- `bad_name`: the name breaks the rule above or is another place's; a list
  names someone who can be no person; or a `group` or a `kind` is none the
  drive knows, as one of a later version. Nothing is changed then.
- `read_only`: also a `write` other than nobody's where the disk takes no
  change.
- `too_large`: more places, persons or folders than there may be.
- `storage`: the disk failed, or does not let the drive's user into the
  folder.

A place whose folder is not there when the drive needs it, or no longer
apart from the others, is `closed`: `all_places` says why, and it is served
again by itself once that is put right. To whoever may read it, it is still
in `places`, and everything in it is `storage` meanwhile.

## On the disk

**A name is given only if it is free**, which every change but making a
folder stands on: by `renameat2`'s `RENAME_NOREPLACE` where the kernel and
the file system have it (Linux 3.15 and later), and otherwise by linking the
file under its new name, which fails if the name is taken, and then ending
the old one. What a PC saves under the old name in between is seen, and goes
back to it. A folder, which cannot be linked, is renamed once its new name
is seen to be free, and a rename never replaces a folder that is not empty.
The drive finds out which it is as it starts, and for each person's own
folder the first time it is opened, and refuses a file system that can do
neither. Where it links, its user must own a file, or be able to read and
write it, to move it (`fs.protected_hardlinks`).

**One change at a time.** The drive makes one change in a place at a time,
and looks at nothing in the middle of one. A PC writing over the share waits
for none of this:

- For an instant while a file is replaced, between the old one's move to the
  trash and the new one's into its place, a PC finds no file by that name. If
  the power fails just then, the old file may be found in the trash, and
  nothing by its name.
- A file's times move with the kernel's clock, by steps of up to 10 ms. A PC
  that writes a file twice in one step, leaving its size, gives both the same
  tag. On a disk that keeps whole seconds only (ext3, or an ext4 made with
  small inodes, as on some older boxes) the step is a second. What the drive
  then replaces or removes is still in the trash, with the last of what was
  written.

### The trash

What was removed or replaced is in `.kuri-drive/trash` at the top of its
place, and nothing takes it away from there by itself. So a removal frees no
room. It takes a little, and on a disk with not a byte left nothing can be
removed through the drive.

Empty it on this machine, as the drive's user or as root; the drive may be
running. This is what was removed from `/srv/family` more than 30 days ago:

```text
find /srv/family/.kuri-drive/trash -mindepth 1 -maxdepth 1 -mtime +30 -exec rm -rf {} +
```

A place that is each person's own has a trash in each person's folder:
`/srv/home/*/.kuri-drive/trash`.

### What the drive keeps

In its `state`, which is the drive's user's alone (0700):

| File | What |
|---|---|
| `backend.key` | its key: whoever has it can pass for the drive |
| `gateway` | where the gateway is |
| `gateway.ticket` | the ticket it is paired with, gone once it is |
| `places.json` | the places, who reads and who changes each, the library's folders as setup told them, and whom it was asked to forget |

`places.json` is one file, 0600, written whole for each change: to a new file
beside it, brought to the disk, and only then given its name. A change is
answered after that, so a drive killed at any moment, or one whose power
fails, comes back with the list before the change or the one after, whole.
Should the disk fail between the name and the answer, the change is made and
answered with `storage`, which says that it may not last.

A `places.json` that is damaged stops the drive from starting: starting with
none would forget which folders are the library's. So does one that a later
version of the drive wrote and that says something this one does not know, a
group it has not heard of or who of a group is left out: read without that, a
place could be shown to more people than its owners said. Put back a copy, or
move it away to begin with no place, and add them again. The files stay where
they are either way, and each folder keeps its trash. A `state` other users
can write is refused too, since whoever writes there says who reads what.
