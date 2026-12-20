# Setting up a home (proposed)

pub is a product a household sets up itself. Nothing in it reaches a file, a
book or a device until the owner has chosen to let it, in the app, and no
step of a home's setup is a file someone writes on a server.

This document is the shape of that setup:
- the first install;
- the household it starts;
- the services added later;
- each service's own first steps.

It also lists every step the services take today by hand, so each one has
a home in the product, and none is quietly left to whoever installs it.

Hand setup stays, as the way the core is tested: every program still
takes its files and flags, as `README.md` and each service's document
describe. It is not how a home is set up, and a release is not done until
a fresh install reaches through the app what the hand setup reaches.

## The rules

- **Nothing is shared until it is chosen.**
  - A fresh home has an owner, the owner's devices, and pub's own store.
  - The drive shares no folder.
  - The library has no reader.
  - No device may use an app it was not paired for, and adding a service
    gives it to no one but the owners until the owner says who.
- **One household.** Who lives in the home, and who among them is under
  age, is said once. Every service reads it from the same place: the
  claims the gateway puts on each request. No service keeps its own list
  of adults.
- **What is not said is refused.** A claim that is missing reads as the
  narrowest it could be: not in the household, under age, not an owner.
  - So a gateway older than the household, or a device paired by hand
    for a name the household does not hold, gets nothing.
  - This is about requests that come through the gateway. A back end run
    by hand in its own listening mode, with its own file of peers, as the
    core's tests and `README.md` run them, takes that file as its
    authority: whoever wrote it chose.
- **An owner sets up; everyone else uses.** Every step below is a page in
  the app. It is reached only by an owner, from a device paired as an
  owner's or from the owner's own page; never from a preview page.
- **A secret is made where it is used and never shown.** Pairing tickets
  between machines, Kavita's admin key and each reader's key are made by
  the program that needs them, kept in its state, and never shown to a
  person or carried by a device.
  - The only ticket a person carries is the one that pairs a new device,
    shown as a QR code by a device already paired.
- **A step is one step.** Adding a service is one choice in the app. The
  installer then:
  - starts it;
  - gives it the folders it is allowed;
  - pairs it;
  - checks that it answers.

  None of that is a list of commands for a person.

## The machines

A home has one or two machines:
- **The install machine** runs containers:
  - the gateway and its relay;
  - the page's web server;
  - the follower;
  - setup;
  - Kavita and the library;
  - the tools service (below).
- **The file server** holds the files. It may be the install machine
  itself, or a NAS too old or too small for containers.
  - Two services change files, the drive and the depot. Both run on the
    file server, since a change made over NFS or SMB cannot be made
    safely.
  - They are started by the **file-side program**, one static binary. It
    runs each service as its own node, with its own key and its own
    pairing. Where the installer has root on the file server, each also
    runs as its own system user. Otherwise all three share one user, and
    the drive refuses any root that meets the file-side program's own
    folders: its state, the depot's store, the folder for delivered mods.

The install machine reads the books over the network, read-only, through a
share the file server already offers (NFS or SMB). Reading needs none of
what writing needs, so a share is enough. Kavita and the library mount it
read-only, at one path, and each Kavita library is a folder inside it.

**Which folder the share is.** At install, the installer also asks which
folder on the file server the share is, and checks the answer:
1. The file-side program writes a random mark there.
2. The install machine reads the mark back through the share.
3. The two are compared.

From then on, every library folder is known by its path on the file
server, which is where the drive knows its places too. So the two can be
compared at all.

When there is one machine, the file-side program runs on it too, the same
binary, so there is one path to test.

## The first install

The installer is the open edition's `zerg` command. It is one installer for
a company's services and for a home's, each with its own manifest; the
home's is `stack/home.yaml`.

`zerg install` runs as one process:
1. It asks its questions.
2. It shows the plan and waits for the owner to agree.
3. It applies the plan.

So an SSH password the owner types lives only in that process's memory,
and only until the plan is applied. `zerg setup`, `zerg plan` and
`zerg apply` stay as separate steps for a plan reviewed away from the
machine. Run that way, `apply` asks for the password again.

It asks what only a person can answer:

1. **Where the files are.**
   - On this machine: which folders.
   - On a file server:
     - its address;
     - an SSH account;
     - the share the install machine reads the books through, and which
       folder on the file server that share is.
   - Nothing on the file server is changed before the plan is agreed.
2. **Where pub keeps its store:** the depot's store, and the folder PCs at
   home read delivered mods from.
3. **The owner's name** in the household.
4. **How the home is reached:**
   - The page's address at home.
   - Whether it is reached from outside as well. If it is, the domain:
     - the installer gets its certificate itself;
     - the relay answers there;
     - the preview page has its own address under it.

Applying it, in this order:
1. The gateway starts.
2. Over SSH:
   - the installer checks the file server's kernel against the calls the
     file-side program needs, and refuses one that lacks them;
   - it puts the program there;
   - it gives the program a back-end ticket the gateway just issued, and
     the program pairs with it;
   - it checks the share's mark.
3. Through that pairing, the installer asks the file-side program to start
   the depot, with a second ticket of its own.
4. Still over SSH, before anything is served, the installer publishes the
   page into the depot's store, from the release it was shipped with.
   The depot's own tool does this on the file server, as the core's
   tests do.
5. The follower is paired, for exactly the methods it calls, and fills
   the page's channels from the depot. So the page is there before anyone
   opens it.
6. Setup starts.
7. The installer pairs the owner's first device. It shows a QR code on
   its terminal or local page, which the app scans, and pairs the device
   with the owner's role.

The SSH session then ends, and its password is forgotten. From then on,
everything is done from the app, and the file server is reached only
through the file-side program's pairing.

The depot is part of the first install, not a service added later: the
page itself is kept in it.

## The household

The gateway already pairs each device for a person, and tells each back end
whose device is calling. The household is kept beside the persons, in the
gateway, and the gateway's claims say all of it, every time.

For a person's device:

```json
{"person": "bo",  "household": true, "minor": true,  "owner": false, "role": "member"}
{"person": "ana", "household": true, "minor": false, "owner": true,  "role": "page"}
```

For a service:

```json
{"service": "setup", "role": "service"}
```

- `household` is true for a person the owner added. A device paired by
  hand for any other name carries `false`.
- `minor` is set by the owner, and a person is a minor until the owner says
  otherwise. So a person added in a hurry is kept from adult books, not
  given them.
- `owner` is the **person's**: whether the owner made them one.
- `role` is the **device's**, from its pairing (below).
- `service` names a back end's client pairing, as its manifest names it.
- A back end believes these claims and nothing else, and reads a missing
  one as the narrowest it could be.

**An owner method is allowed** in two cases:
- for a person who is an owner, from a device whose role is `owner` or
  `page`;
- for a service that the method's own service names as allowed to call it.

Nothing else passes:
- no preview page, whoever's it is;
- no member;
- no other service.

The gateway's scope checks the same thing first. So a device paired too
widely by hand is still refused by the back end.

The household page lets an owner:
- add a person;
- say whether they are under age;
- pair one of their devices, with a role (a QR code, good for ten minutes,
  for one device);
- see each person's devices;
- remove a device or a person;
- make another adult an owner, or stop them being one;
- give a service to a person, or take it back.

Making someone an owner changes their person's `owner`, and setup widens
or narrows their devices' scopes to match, by role, through the gateway's
control socket. A preview page stays a preview page. Nothing waits for
anyone to pair again.

**Removing a person:**
1. Unpairs their devices.
2. Setup asks each service to forget them. Each service has an owner
   method for this, `forget`, which setup may call.
   - The library removes the Kavita user it made for them, confirmed or
     not, since the owner asked.
   - The drive drops them from every place's list, and keeps their
     folder's files.
3. The gateway keeps the name as used, and never gives it to someone else.
   So a new person can never inherit what an old one left behind.

Taking a service back from a person narrows their devices, and setup asks
the service to `forget` them as well.

### What a device may use

A device is paired with a role, never with every app:

| Role | Device | May use |
|---|---|---|
| owner | an owner's phone or computer | everything, the setup pages and every service's owner methods included |
| member | anyone in the household | the member methods of the services the owner gave that person |
| page | the web page, for its person | as a member, and also the owner methods if its person is an owner; the `stable` channel only |
| preview | the preview page | the read methods of the services its person was given; nothing that changes anything |
| service | a back end's client | the methods its manifest says it calls, each of them allowed by the service it calls |

The gateway knows only app and method names, as now. Setup turns a role
into the names. Each service's manifest lists four things:
- its **read** methods;
- its other **member** methods;
- its **owner** methods, and which services may call each;
- what it **calls**.

Setup pairs each device with exactly the names its role and its person
come to, as `--app` rules, and widens and narrows them by the same rule
when anything changes.

What is an owner's method is the service's to say, and in pub:
- every change to what the page or the depot holds: `put`, `publish`,
  `set_channel`, `deliver`; the builder may call these;
- every request to the builder: `chat`, `undo`.

So no member can change the page another person's device runs.

Adding a service widens no member. It is for the owners only until an
owner gives it to someone on the household page. The owners' devices are
widened to it, by role, since an owner added it.

**By hand.** Since Kuri Link's next release, the gateway refuses to pair a
device with no `--app` unless `--all-apps` is given, so "every app" is
never a default. A device paired by hand also names its role
(`--role owner`, or one of the others), and gets `member` if it does not.
That is how the core's tools are paired: `kuri-pub-upload`, for one, is
paired as an owner's.

## Adding a service

The services page lists those the home can run, and those it runs:
- the library;
- the drive;
- the tools;
- "Ask for a change" (the builder).

Choosing one asks only what that service must know, then setup:

1. **Starts it.**
   - For the library and the tools, a container on the install machine.
   - For the drive, setup asks the file-side program to start it, through
     the program's pairing. Setup is the only service allowed to call the
     program's methods.
2. **Pairs it**, with a ticket setup has the gateway issue there and then.
   On the file server, setup hands the ticket to the file-side program
   through the same pairing. Each service is its own node, so removing one
   unpairs only it. No ticket is copied by hand, and none is kept for
   later.
3. **Gives it its folders.** Each service gets only the folders the owner
   picked, and read-only where it only reads.
   - The library gets the books share, mounted read-only.
   - The drive gets the folders it may make places of, as its roots. It
     walks every path from a root's handle, so it reaches nothing outside
     them, on a NAS without mount namespaces too.
4. **Widens the owners' devices to it**, by role.
5. **Calls it**, as setup, through the method each service has for being
   checked, and shows the service as running only once it answers.

A service starts with no setup of its own done. It answers, but only to its
owner methods, until its own page has been through, and says so to a
member who asks.

Removing a service stops it, unpairs it, and narrows the devices back. It
leaves the files it served where they are.

## The library

Added from the services page, then set up on its own page.

1. **Kavita.** Setup runs a fresh one, bound to the install machine
   only.
   - The library makes its first admin itself, with a password it makes,
     and keeps that password and the admin key in its own state.
   - No other program holds either.

   A Kavita already running is left for later (below).
2. **The books.** The owner picks folders inside the books share. This step
   is setup's, not the library's, because the check spans two services:
   1. Setup asks the drive whether the folder, known by its path on the
      file server, meets any place. A folder that meets one is refused
      until that place is removed.
   2. Setup then tells the drive the folder is the library's, so no
      place may meet it from then on.
   3. Only then does setup ask the library to make a Kavita library for
      it, named as the owner names it.

   The library makes a Kavita library only when setup asks, since only
   setup has checked it.
3. **What minors read**, an owner method of the library:
   - for each library, whether minors may read it at all;
   - the highest age rating a minor may read;
   - whether a series with no rating counts as too high. It does by
     default.
4. **Ratings.** The library page lists the series with no age rating, and
   the owner rates them there. Each rating is written through Kavita's
   API. Until a series is rated, minors do not see it. No one needs
   Kavita's own pages.
5. **Who reads.** The owners, and whoever an owner gives the library to on
   the household page. That grant is the gateway's scope, set by setup:
   a device not given the library never reaches it.
   - A person's Kavita user is made the first time one of their devices
     asks, as now, and only if the claims say `household`.
   - A grant taken back is a `forget`.

**Changes reach readers already made.** The library keeps, for each person,
what it last gave their user: adult or minor, the libraries, the rating
limit. When a person's claims or the owner's rules differ from that, the
library changes the user before it answers. This is how a minor made an
adult, or a library closed to minors, takes effect.

This replaces what is set up by hand today:
- `library.toml`'s `[readers]`;
- the `admin` file;
- the `[disk]` mount;
- Kavita's own admin pages.

The bridge keeps its state as it does now; its owner methods write it.

## The drive

Added from the services page. Its places are the drive's own state, not its
config. The owner changes them through the drive's owner methods, added to
its contract:

| Method | Who may call it | What it does |
|---|---|---|
| `roots` | owners | the folders the drive was given when added |
| `browse` | owners | the folders inside a root, to pick one |
| `add_place` | owners | a folder, a name, who reads, who changes; starts as the owners' only |
| `change_place` | owners | its name, or who reads and changes |
| `remove_place` | owners | stops sharing it; the files stay |
| `meets_place` | setup | whether a folder meets any place |
| `library_folders` | setup | the library's folders, as setup has checked them |
| `forget` | setup | a person removed from the household, or from the drive |

A fresh drive has no place. Each person's own folder is a place the owner
adds once, like any other: "each person's own, in this folder".

**The library's folders.** No place may meet the library's folders, whoever
reads it, since only the library keeps a book from a minor. The drive is
where both kinds of folder are compared, by their paths on the file
server:
- A new place that meets a library folder is refused.
- A library folder that meets a place is refused before the library ever
  serves it (library, step 2).

## The page, the relay and the follower

Setup writes what the page is served with:
- its headers, and the relay its policy names;
- `/.kuri/app.json`;
- the follower's channels.

The owner never writes web server configuration.

Settings gains channel moves, as owner methods:
- put back an earlier version;
- keep a preview.

The tools that do this from a shell (`kuri-pub-channel`, `kuri-pub-show`)
stay as the way back when the page itself is broken.

The front's other "run this in a shell" steps become owner methods of the
**tools** service:
- unpacking an upload;
- making the BG3 Mod Manager archive.

The tools service is a container on the install machine. It runs the
code the tools run from a shell today, and it calls `pub` as a service.
The depot stays what `contract.md` says it is: pure Rust, bounded in
memory, blind to what a kind holds.

## The builder

"Ask for a change" builds on a machine that can run its sandbox, which a
standard container cannot. So the builder is added later than the rest, and
its page asks for:
- **The build machine**, and an SSH account on it, typed once.
  - Setup checks the machine can run the sandbox, and installs the
    toolchains.
  - It then makes a key of its own and puts it in that account's
    `authorized_keys` with a forced command. The key can do one thing:
    run the sandbox's `prepare` on a base from a release. Setup keeps the
    key and forgets the password.
  - So setup prepares the sandbox again whenever a release's base adds
    dependencies.
  - A release's base is a tree people reviewed when it was released,
    which is what `prepare` asks for. The builder itself still only ever
    calls `build`.
- **The model's key**, typed once, kept in the builder's state. The
  hosts the agent may reach follow from the provider chosen.
- **Which apps** may be changed. The builder starts with none and still
  answers, so it can be checked before an app turns it on in its
  Settings.

Its two pairings come from setup:
- the one it serves through;
- the one it calls `pub` with, as the service `builder`.

## Every hand step, and where it goes

| Today, by hand | In the product |
|---|---|
| `kuri-link-gateway pair phone --person NAME` | household page: add a person, pair a device with a role |
| `pair phone` with no `--app`, every app | refused; a role's methods |
| `pair back-end`, the ticket copied to the back end's state | setup pairs each service it adds |
| the library's `admin` file, `persons` by hand | library page, step 1; `persons` stays the bridge's |
| `library.toml` `[readers]`, `adults` | the household's `minor`; library page, step 3 |
| a Kavita user made for any paired person | only for a household person the library was given to |
| Kavita installed, its admin, libraries and ratings | library page, steps 1 to 4 |
| a reader's Kavita user never changed after it is made | the library keeps its users in step with the household |
| the drive's `[[place]]`s and `adults` | drive owner methods; the household |
| Kavita's and the bridge's mounts | setup: the books share, read-only |
| the depot's start script, `--bind`, `--peers`, `--share` | first install: the file-side program starts it, paired through the gateway |
| the web server's headers and `app.json` | setup, from the manifest |
| the follower's `follow.toml` and ticket | first install |
| the builder's `builder.toml`, its sandbox, its model key, two tickets | the builder's page |
| the front's "run this in a shell" (upload, channel, BG3MM archive) | owner methods of the tools service, and channel moves in Settings |

## What this changes, by repository

- **Kuri Link:**
  - pairing names what it grants (on a branch);
  - the household beside the persons, with every claim said every time;
  - a device's role, `--role` by hand;
  - a service's name in its claims;
  - the control socket widens, narrows and re-roles a paired device;
  - a name once used is never given again.
- **pub:**
  - every service reads the household, the role and the service name,
    and refuses what is not said;
  - each service lists its methods by kind in its manifest, and gets its
    owner methods, `forget` among them;
  - the library keeps its users in step and rates series;
  - the drive's places move into its state, and the drive compares them
    with the library's folders;
  - each service starts unconfigured;
  - `pub` checks the role on its changes;
  - the tools service;
  - the setup service and its pages;
  - the file-side program;
  - `stack/home.yaml`.
- **The open edition's installer:**
  - `install` in one process, and `apply`;
  - a second manifest;
  - a program put on another machine over SSH and paired there;
  - the share's mark;
  - the page published before it is served;
  - pairing the first device at the end.

## Open questions

- **Where the household lives.** In the gateway, as proposed, since the
  gateway already names persons and every request passes it. The cost is
  a Kuri Link release for every new field.
- **A Kavita already running.** Using one needs, at least:
  - its address, reached only over loopback or HTTPS, as `library.md`
    requires;
  - its own library folders, mapped to paths on the file server and sent
    to the drive like any other;
  - a way to link one of its users, with that user's progress, to a
    household person. Kavita's API may not let an admin take over a
    user's key without that user's password.

  Until then setup always runs its own Kavita.
- **A board in the home.** A board that runs pub's API facade pairs as a
  service. How its facade reaches a depot that is paired only through the
  gateway is the board's own design, not this one's.
