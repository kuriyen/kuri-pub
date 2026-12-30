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
  age, is said once, as account data. Every service reads it from the
  same place: the claims the gateway puts on each request. No service
  keeps its own list of adults.
- **What is not said is refused.** A claim that is missing reads as the
  narrowest it could be: not in the household, under age, not an owner.
  - So a gateway older than the household, or a device paired by hand
    for a name the household does not hold, gets nothing.
  - Hand setup is the exception, and stays as the core's tests run it. A
    gateway that setup has never given a household claims what each
    hand pairing says: its `--person`, `--role`, and `--owner` or
    `--minor` where given, and the narrowest for what is not. Whoever
    typed the pairing chose. Once setup has given a gateway a household,
    the household alone says.
- **An owner sets up; everyone else uses.** Every step below is a step of
  the setup page, or the same step in the native app. It is reached only
  by an owner, from the native app or the setup page; never from the app's
  own page or a preview page.
- **Code the builder can change holds no owner method.** A change kept
  after "Ask for a change" is code a model wrote, which its owner has
  looked at running and perhaps not read (`builder.md`). So the page, and anything else the builder may change,
  never carries a method that changes who sees what, brings content in or
  moves a channel. Those are reached only from code that ships with a
  release and that the builder cannot patch: the setup page, and the
  native app on an owner's device. If the builder is ever allowed to
  change the native app, the same rule takes its owner methods away.
  On a desktop two programs of one user can read each other's files, so a
  desktop program built from a change runs in a sandbox that cannot read
  other programs' data, or not under the same user on a machine that also
  has the setup page or the assistant's own program. In a browser the
  different origins do this, and on a phone the system does.
- **A secret is made where it is used and never shown.** Pairing tickets
  between machines, Kavita's admin key and each reader's key are made by
  the program that needs them, kept in its state, and never shown to a
  person or carried by a device.
  - The only ticket a person carries is the one that pairs a new device,
    shown as a QR code by a device already paired.
- **A step is one step.** Adding a service is one choice on the setup page.
  Setup then:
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
  - setup and the setup page;
  - kuri-dot;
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
    runs as its own system user. Otherwise all three share one user. Either
    way the drive is started with the file-side program's own folders to
    keep out (`keep_out`): its state, the depot's store, the folder for
    delivered mods. A root may hold them, no place may meet them, and they
    are shown to no one who picks a folder.
  - It is `kuri-pub-files`; what setup asks of it and how it runs the
    services is in `files.md`.

The install machine reads the books over the network, read-only, through a
share the file server already offers (NFS or SMB). Reading needs none of
what writing needs, so a share is enough. Kavita and the library mount it
read-only, at one path, and each Kavita library is a folder inside it.

**Which folder the share is.** At install, the installer also asks which
folder on the file server the share is, and checks the answer:
1. The file-side program writes a random mark there, in a file whose name
   starts with a dot, so Kavita never takes it for a book.
2. The install machine reads the mark back through the share.
3. The two are compared, and the mark is deleted.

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
   - These folders are written into the file-side program's configuration as
     the drive's roots, all that the home's owners may ever share from,
     whether or not they add the drive now. So adding it later is one step on
     the setup page, like any other service.
   - Before the owner types the SSH password, the installer shows the
     file server's host key fingerprint and asks the owner to confirm it.
     It keeps the key, and any later SSH session that meets another key
     is refused. Otherwise anyone else on the home's network could pose as
     the file server and be handed its password, which may be root's.
   - Nothing on the file server is changed before the plan is agreed.
2. **Where pub keeps its store:** the depot's store, and the folder PCs at
   home read delivered mods from.
3. **The owner's name** in the household.
4. **How the home is reached:**
   - The page's address at home.
   - Whether it is reached from outside as well. If it is, the domain:
     - the installer gets its certificates itself;
     - the relay answers there, served by the gateway itself ("The
       relay", below);
     - the preview page and the setup page each have their own address
       under it.
   - At home the setup page has its own address as well.
   - **Three host names.** The everyday page, the preview and the setup
     page each have a host name of their own, and no two of the three are
     the same, at home or from outside. Another port of one name is not
     enough: a browser sends a name's cookies to every port of it.
     Whatever serves or installs the pages checks this, and refuses
     otherwise. The installer does before it shows its plan, and setup
     does not start with a configuration that names two alike.

Applying it, in this order:
1. The gateway starts, and so do kuri-dot and setup. The installer drives
   setup through setup's own pairing until the end, so every step below
   that calls a service calls it as setup, and setup keeps that pairing
   afterwards.
2. Over SSH:
   - the installer puts the file-side program there, with its
     configuration, and makes a user for the depot and one for the drive,
     the second in the groups that have the home's folders;
   - it has the program make its folders and try in each what its services
     do there, and stops if any of that fails (`files.md`, "Setting it up").
     A trial says more than the kernel's version: what fails is as often
     the file system, or who may write. It shows the owner which folders the
     drive could only read, or not open;
   - it gives the program a back-end ticket the gateway just issued, and
     the program pairs with it;
   - it has the machine start the program at every boot (`files.md`,
     "Starting at boot");
   - it checks the share's mark.
3. Still over SSH, before the depot first starts, the installer publishes
   the page into the depot's store, from the release it was shipped with.
   The file-side program does this too, as the depot's own user; the store
   is not yet locked by a running depot.
4. The installer has setup add the service `pub`, which its CONFIG says runs
   on the file server. Setup asks the file-side program to start the depot,
   with a ticket of its own, and answers once it runs or cannot.
5. The follower is paired, for exactly the methods it calls, and fills
   the page's channels from the depot. So the page is there before anyone
   opens it.
6. Setup writes the first owner into kuri-dot, brings the gateway to that
   change, and starts serving the setup page (below, "The setup page").
7. The installer pairs the owner's first device. It shows, on its terminal
   or local page, the owner's choice of two tickets: a QR code the native
   app scans, paired as `app`, or a link a browser opens on the setup
   page's address, paired as `setup` ("Pairing a device", below).

The SSH session then ends, and its password is forgotten. From then on,
everything is done from the app, and the file server is reached only
through the file-side program's pairing.

The depot and kuri-dot are part of the first install, not services added
later: the page itself is kept in the depot, and the household in kuri-dot.

### The setup page

The household page, the services page and each service's own setup page
are one web app of their own, the setup page. The app's page, the one the
builder may change, holds none of them.

- Its source is in the Kuri app's repository, beside the other front ends,
  in a directory of its own, `setup/`. It is built by itself, from an
  upstream release and never from a patched tree.
- It ships in the installer's release, and setup serves those bytes and
  no others, on an origin of its own, separate from the app's page and
  from the preview.
- It is not kept in the depot and has no channel, so no channel move and
  no "Ask for a change" can reach it. Setup refuses to put it in the
  builder's apps: the manifest marks it as never patched.
- It is paired with a role of its own, `setup`, for its person. A newer
  setup page comes only with a newer release of the installer.

- Setup serves it with a policy of its own, so it can never be framed,
  it reaches nothing but its own origin, the home's relay and Nexus (next
  item), and a newer release is fetched at once: `Content-Security-Policy` with
  `frame-ancestors 'none'`, `default-src 'self'`, `script-src 'self'
  'wasm-unsafe-eval'` for Kuri Link's WebAssembly, `connect-src 'self'`
  and the relay, and nothing from any other site but Nexus's two hosts;
  and `Cache-Control: no-cache`. It shows folder names, series titles and
  what comes from Nexus as text, never as markup.
- An owner looks for mods on it with their own Nexus key, so
  `connect-src` names `https://api.nexusmods.com` and
  `https://staticdelivery.nexusmods.com`, and `img-src` the second. The key
  is not on the everyday page, which a change can reach. Both hosts go from
  the policy once a service in the home asks Nexus instead of the page.
- `style-src` is `'self'` and the hashes that the page's own `index.html`
  names in its `style-src`, and nothing else from there. The framework the
  page is built with writes a few inline styles, an empty one among them,
  and which ones changes with it. Under a list kept by setup, a page of a
  newer release would draw only in part.
- Its key is taken only from its own origin ("Pairing a device", below).

Here an owner reaches the setup steps from a browser. The native app on an
owner's device reaches the same methods with its `app` role.

**How it is opened.** The app's page or the native app opens it in the
system's browser, or as another program, and never in a web view of its
own. Whoever holds a web view can read what it shows and act in it, so in
one, an app the assistant has changed could act on the setup page for the
person.

**What a link to it may carry.** The name of what it is opened for,
`?app=KIND/NAME`: an app, or a mod, a patch or a list. That is a hint only:
it decides what the page opens first, and does nothing. The page shows which
one it is about. It takes no words to say and no answer from a link, since
anything can open one: what is said, and what is agreed to, the person says
on the page itself. The link that pairs a browser is another one, and
carries its ticket ("Pairing a device", below).

## The household

Who lives in the home, who among them is under age and who is an owner is
account data. It lives in the open account layer, kuri-dot, where every
person, like every other dot, is an account. kuri-dot runs on the install
machine. Only setup may write the household: kuri-dot takes writes to the
household's log from one pairing, setup's, and from nothing else. (kuri-dot
also carries chat, whose writes come from the members themselves; that is
not the household.)

kuri-dot comes first: the household is built in it from the start, and the
gateway's copy is filled from it, never the other way round.

The household in kuri-dot is a numbered log of changes:
- a person added or removed, `minor`, `owner`;
- what someone is called;
- an agent of someone's added or removed;
- a device paired or removed, with its role;
- a service given to a person or taken back, a service added or removed.

Every change goes one way, through setup:
1. An owner asks for it on a setup step.
2. Setup writes it to kuri-dot, which gives it the next number.
3. Setup brings the gateway to that number: the scopes of the devices, and
   then its copy of the household. That order matters after the gateway has
   started again, since the household is what lets it serve devices at
   all: none is served with more than it now has.
4. Setup asks each service the change concerns to `forget` whoever it
   took away (below), and keeps asking until each has answered. Of pub's it
   asks the builder first, then the depot, then the previewer, each once the
   one before has answered: what the builder is about to offer has to be in
   the depot before that drops what is held, and what the previewer shows
   comes from there.
5. Only when the gateway has answered with that number, and every `forget`
   has been answered, is the change shown to the owner as done. Until then
   the setup step shows it as waiting.

Setup keeps the steps it still owes in its own state, so a restart of
setup, of the gateway or of the machine resumes them. For one person and
one service it applies changes in order: a grant that follows a `forget`
still owed waits until that `forget` has been answered, so a late
`forget` never takes away what a later change gave back. Each `forget`
carries the number of the last change that took the service from that
person, and a service that has answered that number for that person, or a
later one, answers again without doing anything: one that setup gave up
waiting for may still arrive.

**A `forget` that cannot be done.** The depot takes nothing off the disk
while one of its versions does not read, whoever's it is: it cannot know
what that one needs. It answers `storage`, and names the version by its
manifest, a digest. Setup goes on asking, so the owner sees the change as
waiting, for as long as it takes, with those words beside it, and the
previewer, which is asked after the depot, has not been asked yet. The
person already has no way in: the gateway took their scopes back before
any service was asked. What is left to do is by hand on the machine with
the files: put `store` back from a backup, or that one blob. Then the next
time setup asks, it is done.

A service the home no longer runs is not asked, and holds up no change. If
it is run again, it is first asked to `forget` whoever lost it meanwhile.

The gateway keeps its copy, with its number, on disk. When it starts, it
serves no person's device at all until setup has connected and brought it
up to kuri-dot's newest number. So a change the owner was told is done is
never undone by a restart, and a removal written to kuri-dot but not yet
to the gateway is never outrun by the device it removed. Requests from
services, whose claims name no person, are served at once, so setup itself
is never shut out. Once caught up, a request never waits on kuri-dot, and
a person the copy does not hold gets the narrowest claims.

A name once used is never given again: kuri-dot refuses it, and the
gateway refuses it as well. So a new person can never inherit what an old
one left behind.

**Two programs work the household out from the one log**, kuri-dot and setup.
Most of all they both work out which devices are left after a change that
names none, such as a person's removal. So after each change it writes or
reads, and at every start, setup asks kuri-dot for the household as it has it
at the same number, and compares the devices and the tickets: whose each is,
its role, and an agent's name. Which of the two is wrong it cannot know. So
as long as they differ, or kuri-dot does not say:
- no one is given anything more, neither what a device may use nor what the
  gateway's claims say of a person;
- a device or a ticket that is not the same in both may use nothing, or is
  withdrawn;
- what was taken from someone is still taken, everywhere;
- no change is shown as done, no service is asked to `forget`, and none is
  started or stopped.

Setup says on its page and in its own log which devices those are, and asks
again until they agree.

A name is 1 to 64 of `a-z`, `0-9` and `-`, and does not begin with `-`.
Setup writes no change that calls anyone or anything otherwise. And every
name, key, app and address that goes into a command for the gateway has to be
one word of it, wherever it comes from. One that is not, with a blank, a
line's end or a `=` in it, or a hyphen first, is refused and never changed to
fit: the gateway would take it for something else that setup said.

The gateway's claims say all of it, on every request:

```json
{"person": "bo",  "household": true, "minor": true,  "owner": false, "role": "app"}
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
- **No agent is for a minor.** They have none of their own, talk with none in
  chat or share a calendar or a note with one, and no program acts for them.
  No owner can let them.
- `owner` is the **person's**: whether the owner made them one.
- `role` is the **device's**, from its pairing (below). It never changes:
  what a device may use follows its role and its person.
- `service` names a back end's client pairing, as its manifest names it.
- A back end believes these claims and nothing else, and reads a missing
  one as the narrowest it could be.

### Kinds of method

Each service's manifest sorts its methods into four kinds:

- **Read** methods show what the service holds to whoever was given it.
- **Member** methods let whoever was given it use it: a reader's progress,
  a file put into a place they may change. All of chat's are member
  methods, and the calendars' and the notes', those that only read included:
  what people say to each other, have on and note is for their own app and
  its page, and never for a preview.
- **Owner** methods change who sees what, add what can be seen, or show
  what only an owner may see:
  - the household, and everything setup shows of it: its persons, who is
    under age, their devices, the services and who has each;
  - giving a service to a person or taking it back, adding or removing a
    service;
  - everything about the drive's places, browsing their roots included;
  - the library's folders, what minors read, and the ratings;
  - everything that puts new content into pub or moves a channel: `put`,
    `publish`, `set_channel`, `deliver`, and the tools that call them;
  - "Ask for a change": the assistant's own methods, which are Tinker's to
    list, and pairing it to act for a person;
  - the builder's configuration: the build machine, and which apps it may
    change.
- **Service** methods are steps one service takes for another: `forget`,
  each service's `check`, the drive's `meets_place` and
  `library_folders`, the library's making of a Kavita library, every
  method of the file-side program, and kuri-dot's methods on the
  household. Setup is the service most of them name.
- **Agent** methods are what a program that acts for a person does for
  them, with a pairing of its own: the builder's `base`, `source` and
  `make`. No device and no service may use them.

Every kind also names the services that may call each of its methods.

### What a device may use

A device is paired with a role, never with every app:

| Role | Device | read and member | owner | service |
|---|---|---|---|---|
| app | the native app on a person's phone or computer | of the services the person was given | if its person is an owner | never |
| setup | the setup page, for its person | read only, of every service, if its person is an owner; and `look_ticket` of setup's | if its person is an owner | never |
| page | the app's web page, for its person | of the services the person was given | never | never |
| preview | the preview page | read only, of the services the person was given | never | never |
| service | a back end's client | the methods its manifest says it calls, each of them naming it | the same | the same |
| agent | a program acting for one person: the assistant, or an agent of their own | those of chat, calendars and notes, if it is an agent of their own | never | never; only the agent methods of the apps it may change |

Setup itself is not a service anyone is given. Two of its methods are for
anyone in the home, whatever they were given, and the rest are owner
methods:
- `apps` tells a device which apps it may use, so the everyday page knows
  which tabs to draw. Only the setup page of someone who is no owner may not
  ask.
- `look_ticket` gives a person a ticket for a preview of their own, so they
  can look at what was made for them. Their native app and their setup page
  may ask. The app's page may not, since code a change can reach is to pair
  nothing, nor may a preview, a service or an agent.

An owner is given every service the home runs, as long as they are an
owner, on every device, by role. A service an owner gave a person by name,
themselves included, is theirs whether or not they are an owner.

A setup page whose person is not an owner may use nothing but
`look_ticket`.

The gateway's scope checks this first, and each back end checks it again
against the claims, so a device paired too widely by hand is still
refused. The gateway knows only app and method names, as now. Setup turns
a role and a person into the names, as `--app` rules, and widens and
narrows them by the same rule whenever the person or the services change.

**The app's page holds no owner method.** It is the one thing "Ask for a
change" rewrites, and a page holding owner methods could:
- move another app's channel, a native app's included, since `pub` is one
  app to the gateway and a channel move names its app only in its
  arguments;
- carry what it reads as its person, a book or a file, into a
  conversation, and so into a page every household device runs once it is
  kept.

So "Ask for a change" and the channel moves live on the setup page and in
the native app. An app's Settings links to them, opened for that app: the
conversation is held where no candidate can reach it.

The household page lets an owner:
- add a person;
- say whether they are under age, and what they are called;
- give an adult an agent of their own, or take it away;
- pair one of their devices, with a role (below);
- see each person's devices;
- remove a device or a person;
- make another adult an owner, or stop them being one;
- give a service to a person, or take it back.

**Pairing a device** is a change like any other. Setup writes the ticket
it asked the gateway for into kuri-dot, for a person and a role. The ticket
itself allows nothing. When a
device has redeemed it, setup learns so through the gateway's control
socket and writes the device into kuri-dot, so the household page lists it
and every later change reaches it. Only then does setup give the device
what its role and person have, so one that kuri-dot does not hold can use
nothing. Removing a person, or a role they may
no longer use, first withdraws their tickets not yet redeemed. A ticket
is for one role, good for ten minutes and for one device:
- `app`: a QR code the native app scans. The relay never takes an `app`
  key on a connection a browser makes, one that carries an origin.
- `setup`: a link opened in a browser on the setup page's address. The
  relay takes a `setup` key only on a connection whose origin is the
  setup page's, so the ticket opened anywhere else pairs nothing.
- `page` and `preview`: a link opened on that page's address, as now.

An owner's tickets pair any of these. A ticket for a `preview` is the one
thing a person can also ask for themselves (`look_ticket`, "Its methods",
below), since pressing "Look at it" is to be all it takes.
- It pairs a device of their own, which only reads, and only what they were
  given: nothing they could not read already.
- At most one such ticket is out for each device that asks. Asked again
  within five minutes, setup answers with the same one, and writes nothing.
  After that it withdraws it and issues another, so that whoever is given one
  has some minutes left to use it.
- The preview page keeps its key, and pairs with it again each time. That is
  one device in the household, not one for each look.
- The household lists it as the person's, like any other device. Unpairing a
  phone or a setup page withdraws a ticket it may just have asked for. It
  does not unpair the previews it paired earlier, so after losing a phone,
  an owner looks through what else its person has.

**Making someone an owner, or not**, is one change. Their devices keep
their roles; setup widens or narrows their scopes in the same change, so
nothing waits for anyone to pair again. A person who stops being an owner
keeps only the services given to them by name, and setup asks every other
service they held as an owner to `forget` them.

**Removing a person:**
1. Unpairs their devices.
2. Setup asks each service to `forget` them.
   - The library removes the Kavita user it made for them, confirmed or
     not, since the owner asked.
   - The drive drops them from every place's list, and keeps their
     folder's files.
3. Their name stays used.

Taking a service back from a person narrows their devices, and setup asks
the service to `forget` them as well.

What is an owner method is the service's to say. In pub, `put`, `publish`,
`set_channel` and `deliver` name the tools as a service that may call them,
and `put` the builder as well. The builder publishes nothing and moves no
channel: `offer`, a service method, names it alone. The follower, the builder and the tools are given
`pub`'s read methods by name.

Adding a service widens no member. It is for the owners only until an
owner gives it to someone on the household page. The owners' devices are
widened to it, by role, since an owner added it.

**By hand.** Since Kuri Link's next release, the gateway refuses to pair a
device with no `--app` unless `--all-apps` is given, so "every app" is
never a default. A device paired by hand also names its role with
`--role`, and gets `preview`, the narrowest, if it does not. That is how
the core's tools are paired: `kuri-pub-upload`, for one, is paired as an
owner's `app`.

## The setup service

The crate `kuri-pub-setup` is setup as a program, `kuri-pub-setup CONFIG`.
It runs on the gateway's machine, as the gateway's user, since it reaches
the gateway through the control socket in the gateway's own directory.
CONFIG is a TOML file: that directory, one for setup's own files, the apps
the builder may change, the services that run where the files are, and the
addresses of the pages (the crate's `config` module describes each key). Who
lives in the home, and what each may use, is never in it.

It is two nodes, each with its own key: a back end behind the gateway that
serves `pub-setup`, and a client, the service `setup`, that calls kuri-dot,
the services and the file-side program. It has the gateway issue the ticket of each itself, at
every start, so no one ever carries one to it.

### How it keeps everyone in step

- **The log first, to its end.** The gateway is told nothing until setup
  has read the household's log up to its newest change, and is then
  brought straight to that one. Brought to an older one on the way, a
  gateway that has just started would serve a device removed since.
- **What is to be true, not what changed.** Each time, the gateway is told
  all that each device may use, and the whole household. Saying it twice
  does no harm, and an answer that was lost costs nothing.
- **The gateway is asked, and not believed to be where it was.**
  - Setup asks every two seconds where its copy stands. A gateway that has
    started again is given the household again.
  - Whose a device is, the gateway says, each time setup is about to say
    what it may use. A phone that redeems a ticket made for someone else
    is theirs from then on, before the household holds it as theirs. So a
    device the gateway holds as anything but what the household says may
    use nothing.
  - While a ticket is out, setup asks every second whether it was
    redeemed, and by which device. A device that was another person's is
    removed and paired, two changes.
- **An answer that did not come says nothing.** A change whose write
  kuri-dot did not answer may have been made. Setup writes it again after
  the same number, which kuri-dot answers with the number it has. If it
  still cannot tell, the owner is told so, and the gateway is told nothing
  until the log can say.
- **pub's programs forget one after another.** Someone is given `pub`, and
  the builder and the previewer keep something of them as well. So when they
  lose `pub`, setup asks the builder first, then the depot, then the
  previewer, each once the one before has answered, and counts the `forget`
  as answered when all have. One the home does not run is left out. Until
  then they are kept from all three, though they were given one of the
  others by name.
- **The drive is told before it is used.** No device may use it, nor a
  library added after it, before the drive knows the library's folders ("The
  drive", below).
- **Nothing is shown as done before setup has it on disk.**

What setup keeps is one file: the household up to some change, which
services have yet to forget whom, how far the gateway has been brought, the
tickets and keys of the services it has started, the library's folders as it
last said them, and which libraries it was asked to make and has not answered
for.
It is written whole beside the one before, brought to the disk, and then
takes its name, so a crash at any point leaves one of the two. It is no
one's only copy. If it is lost, setup reads the log from its start and asks
for each `forget` once more, and a service that has answered one answers it
again without doing anything.

### Starting what runs where the files are

CONFIG's `files` names the services that the file-side program runs in this
home: `pub` for the depot, and `drive`. Setup starts and stops those through it
(`files.md`), and pairs them. Every other service is started by hand, and in
a home without that program all are.

**What is to run follows from the log, and what runs from the program.**
Setup asks it how its services stand, does the one next thing that brings
them to what the log says, and asks again. When all stand so, it looks once
a minute. So it does not matter where setup, that machine or the gateway
stopped: there is nothing else to go on from.

- **Added, then started.** `add_service` goes into the log before the service
  is started.
  - What an owner asked for while that machine is off has to be kept, and the
    log is where the household is kept.
  - Started first, a service would run after a crash with nothing to say that
    anyone asked for it, and nothing would stop it.
  - So one that cannot start is in the log for a moment. While the owner
    waits for the answer, setup takes it out again and refuses with
    `not_started`, in the service's own words. That it cannot start is what
    the program says, and not that the program did not answer.
- **Started** is: the gateway issues a back end's ticket, setup keeps its name,
  and calls `start` with it. The service counts as running once `services`
  says that it is paired and up, and the gateway knows its key.
- **Removed** is: the devices are narrowed, the key is unpaired at the
  gateway, and only then `stop` is called, since the key goes with it.
- **A ticket's name is kept before the ticket is given away.** If the answer
  to `start` is lost, and the service too, only the gateway can still say
  which key redeemed it. That key would hold the service's app for ever.
- **That machine is off**: the change waits, `household` says for what, and
  everything else goes on.
- **Only a service's own key is unpaired.** The program says which that is,
  and whoever has its machine could name another. So one that serves
  something else at the gateway stays.

### Its methods

`pub-setup` is a Kuri Link app (`kuri_pub::setup` is this in code, and
`samples/pub-setup` has every question and answer as it is on the wire). Every
method but the first two is an owner method, `household` too, since who lives
in the home and what they have are for its owners to see.
Arguments are read as every service of pub's reads them (`contract.md`): one
that setup does not know is refused, with `bad_name`, and nothing is done.

| Method | Args | What it does |
|---|---|---|
| `apps` | none | which apps the calling device may use; a read method |
| `look_ticket` | none | a ticket for a preview of the caller's own, and the link that opens the page with it; a member method |
| `household` | none | everyone, with their devices, their agents, their tickets and what they were given; the services, which the home has, which run, which can be given, and what the library needs before it is of use; the pages' addresses; how far the changes are done, and what each other one waits for |
| `add_person` | `{person, minor?, owner?}` | adds someone: under age and no owner, unless it says otherwise |
| `remove_person` | `{person}` | removes them, and all that was theirs |
| `set_minor` | `{person, minor}` | says whether they are under age |
| `set_owner` | `{person, owner}` | makes them an owner, or no longer one |
| `set_display` | `{name, display?}` | says what a person or an agent is called; nothing, and their name is |
| `add_agent` | `{person, agent}` | gives an adult an agent of their own, which talks in chat, and has a calendar and notes, as itself |
| `remove_agent` | `{agent}` | removes it, and unpairs its programs |
| `add_service`, `remove_service` | `{service}` | the home runs a service, or stops running it; one that runs where the files are is started or stopped |
| `give`, `take_back` | `{person, service}` | gives someone a service, or takes it back; one that owners alone use is not given |
| `add_library` | `{name, folder}` | has the library make a library of a folder, which the drive keeps out from then on ("The library", below); answers with it, as the library does |
| `pair` | `{person, role, agent?, origin?}` | a ticket for one device, and for a page the link that opens it |
| `withdraw` | `{ticket}` | a ticket not yet redeemed can no longer be |
| `unpair` | `{device}` | removes a device |

- **Who is answered.** A person the claims say is an owner, on a device
  paired as `app` or `setup`. The household is then asked as well, at the
  moment the change is made, whether they still are one.
- **`apps` is for every device of a person**, and answers with that
  device's own and no one else's: `{"apps": ["pub", "pub-drive"]}`, the
  names of the Kuri Link apps of which it may use anything, for its role
  and its person. `pub-setup` is among them only for a device that may use
  its owner methods. A device that has nothing yet is answered with
  an empty list. One the household does not hold, or holds as something
  else than the claims say, is refused with `no_person`; one that was
  removed does not get past the gateway. A later answer may have more
  fields, so whoever reads it takes no notice of those it does not know.
  The list says what to draw. What a device may do, the gateway and each
  service still decide at every request.
- **`look_ticket` is for the `app` and `setup` devices of anyone**, owner or
  not, and answers as `pair` does: a ticket of role `preview`, for the
  caller's own person, good on the preview page's address alone. It is a
  member method and not a read one, since it writes a ticket into the
  household. It is `not_found` in a home that does not run the previewer,
  which comes with the builder, or has no address for the preview page, and
  `no_person` to any other device. Setup looks the asking device up in the
  household when its turn comes, so one that was removed meanwhile is given
  nothing.
- **What a change answers** is `{number, done}`, as soon as it is done, or
  a few seconds after the log holds it if it is not done by then. That is
  no failure: `household` says which service it waits for, and why.
  `add_service` may take up to a minute, as the service is started first.
- **A refusal** is `<code>: <detail>`. kuri-dot's own are passed on, as
  `name_used`, `no_change`, `last_owner`, `minor_owner` and `minor_agent`.
  Setup adds `not_owner`; `gateway`, when the gateway refused or could not be
  asked, and nothing was changed; `unanswered`, when the log did not
  answer, and the change may have been made or not; and `storage`, as
  kuri-dot does, when this request changed nothing, because the log could
  not be read or its disk failed; and `not_started`, when a service could
  not start and was not added. Asking again is safe after any of them.
  `add_library` answers with the library's and the drive's refusals as well,
  and with `not_ready` when one of the two could not be asked and nothing was
  changed.
- **An agent** is paired with the role `agent` and a name of its own, for
  the person it acts for. What it may use follows from what that person was
  given, as a device's does. There are two kinds:
  - **One of the household's**, which `add_agent` gave an adult. It has an
    account in chat, and only a program of its own person's can be paired by
    its name.
  - **A program that only acts for people**, such as the assistant. It has any
    other name, which may be the same for everyone, and no account in chat.

  So that neither can pass for the other, a person or an agent is not added
  under a name that such a program is paired by, and no program is paired by
  the name of a person, or of anyone who left. Either is `name_used`; someone
  else's agent is `not_found`. The name is free again once no program has it.

  Programs go with what they are for: an agent's when it is removed, and a
  person's when they are, or when they are made a minor. A minor has neither
  kind: `add_agent` and `pair` answer `minor_agent`, whatever name was asked
  for, and so does `set_minor` for someone who still has an agent of their
  own.

**From its own machine.** `kuri-pub-setup CONFIG METHOD [ARGS]` asks the
setup that runs with CONFIG for a method, with ARGS as JSON, through a
socket in setup's directory that only setup's own user can open. It asks as
no person, and no owner has to be there yet. This is how the installer
writes the first owner and pairs their first device, and the way back in
for an owner who has lost every device.

### What it needs of the others

- **kuri-dot**, on the app `dot`, its methods for the service `setup`
  alone:
  - `household.read {after}` answers `{newest, entries}`, the entries
    after a number, `{number, change}`, oldest first and as many as fit;
  - `household.write {after, change}` answers `{number}`. After a number
    that is no longer the newest it refuses with `moved`, unless the same
    change is what was written there;
  - `household.state` answers `{number, household}`, the household after the
    newest change. Setup reads its `devices` and `tickets`: by key and by
    name, each with its `person`, its `role`, and for an agent `agent`.

  Setup reads every change kuri-dot can write, and stops at one it does not
  know. It has a method for each but two. `set_account` is a text that kuri-dot
  keeps and does not read yet. `set_agents` let a minor reach agents, and is
  only in the logs of homes from before no one could. It changes nothing now.
  Should a log have a program paired for a minor all the same, the program may
  use nothing, and setup unpairs it as soon as it has read the log.

  Its `issue_ticket` has to take the role `agent` with the agent's name: one
  of the household's for its own person, or any name that no one in the
  household has or had, the same for several people. With one that does not
  yet, setup can pair no agent.
- **Every service**, on each of its apps, `forget {person, number}`, for
  the service `setup` alone. Chat's is `chat.forget`. Until a service has it, a
  change that takes it from someone waits for that service, though their
  devices have lost it. Calendars and notes have none and are not asked:
  kuri-dot asks the household each time who has them. Whoever is given one
  back has theirs as it was, and a note they shared stays with whom they
  shared it with.
- **The file-side program**, in a home that has one, its three methods for the
  service `setup` alone. Setup's own pairing has them in no other home.
- **The gateway** must let setup say what a device may use before it is
  given the household again, and pair agents: Kuri Link 0.8.0 or later.

### Trying a home

`examples/dot.rs` of the crate stands in for kuri-dot's log, to try a home on
one machine, "Ask for a change" included. It forgets the household when it
stops, and the home with it: begin again with an empty `D`. It has no chat.
kuri-dot itself takes its place with the same directory, `kuri-dot "$D/dot"`,
and keeps both.

From this repository, with Kuri Link's `kuri-link-gateway` installed, each of
the three programs that stay in a terminal of its own:

```sh
cargo build -p kuri-pub-setup --bins --examples
export D=$HOME/try-a-home
mkdir -m 700 "$D" "$D/dot"

# The gateway, with the home's relay.
kuri-link-gateway --dir "$D/gateway" --serve-relay 127.0.0.1:3340 --relay http://localhost:3340

# The household's log.
kuri-link-gateway --dir "$D/gateway" pair back-end > "$D/dot/gateway.ticket"
target/debug/examples/dot "$D/dot"

# Setup.
cat > "$D/setup.toml" <<'END'
state = "setup"
gateway = "gateway"
apps = ["app/kuri-pub"]

[pages]
setup = ["http://setup.localhost:8093"]
page = ["http://pub.localhost:8091"]
preview = ["http://preview.localhost:8092"]
END
target/debug/kuri-pub-setup "$D/setup.toml"
```

Then the household: what the home runs, its first owner, and the browser they
set the rest up from. `pair` answers with a link, good once and for ten
minutes, that opens the setup page.

```sh
ask() { target/debug/kuri-pub-setup "$D/setup.toml" "$@"; }
for s in pub builder previewer tinker; do ask add_service "{\"service\": \"$s\"}"; done
ask add_person '{"person": "ana", "minor": false, "owner": true}'
ask pair '{"person": "ana", "role": "setup"}'
ask household
```

Setup says who may use what of a service, and starts it only if CONFIG names
it in `files` and `kuri-pub-files` is paired (`files.md`, "Setting it up"). The
README says how each is run and paired by hand. The bridge's own configuration names
no person (`tinker.md`, "Running it"): each owner links their assistant on
the setup page. Two of its keys are easily missed: without `answered_at`, the
site where people answer, no page has a button that opens it, and `agent` is
the name the assistant is paired under, for each person it makes changes for:

```sh
ask pair '{"person": "ana", "role": "agent", "agent": "tinker"}'
```

Nor does setup serve the pages: they are built from the Kuri app, and a web
server has them at the addresses under `[pages]`. The first one under
`preview` is where a ticket to look is good, so it is the previewer's own
`url`.

## Adding a service

**Chat comes by itself.** As soon as a household runs any service, kuri-dot has
chat for its owners and for those who were given the service `chat`, and for
no one else; before that, for everyone. So setup writes `chat` into the log
itself, as soon as it sees that the home's kuri-dot serves the app and that
the log never said anything of it, and never writes another service before
it. That way no order of the first steps, nor a log from before setup was
there, leaves chat off for everyone, or on for someone who was not given it.
An owner may take it out of the home like any other service, and then it stays
out until they add it again.

**So do calendars and notes**, the services `calendar` and `note`, which a
newer kuri-dot serves in the same way. Each is a service of its own, since
kuri-dot asks the household for each by its name. If an owner adds one of
kuri-dot's before setup has, the others are written first, chat too. In a home
that begins to run them, its owners have them at once, on the devices they
have, and everyone else once an owner gives them. An app that shows calendars
learns from `calendar.people` who it is that looks, and needs no chat for it.

The services page lists those the home can run, and those it runs:
- the library;
- the drive;
- chat, calendars and notes, which kuri-dot serves beside the household;
- the tools;
- "Ask for a change" (the assistant and the builder).

Choosing one asks only what that service must know, then setup:

1. **Starts it.**
   - For the library and the tools, a container on the install machine.
   - For the depot and the drive, setup asks the file-side program to start
     it ("Starting what runs where the files are", above). Setup is the only
     service allowed to call the program's methods.
2. **Pairs it**, with a ticket setup has the gateway issue there and then.
   On the file server, setup hands the ticket to the file-side program in
   the same call. Each service is its own node, so removing one unpairs only
   it. No ticket is copied by hand, and none is kept for later.
3. **Gives it its folders.** Each service gets only the folders the owner
   picked, and read-only where it only reads.
   - The library gets the books share, mounted read-only.
   - The drive has the folders it may make places of, as its roots, from
     the file-side program's configuration, which the installer wrote and
     setup cannot change. It walks every path from a root's handle, so it
     reaches nothing outside them, on a NAS without mount namespaces too.
4. **Widens the owners' devices to it**, by role.
5. **Calls it**, as setup, through `check`, the service method each
   service has for being checked, and shows the service as running only
   once it answers. The library alone has it so far: `household` says what it
   needs, in its own words, and setup asks it again every minute, and at once
   when it was made a library. Who may use the library is the same whatever it
   answers.

A service starts with no setup of its own done. Until its own setup step
has been through, it answers only its owner and service methods, and says
so to a member who asks.

A drive answers only `library_folders` and `forget` until it has been told
the library's folders once. Setup tells it, through that service method,
each time it starts the drive and before it calls `check`, so a drive added
after the library knows the library's folders before it answers anyone. The
drive keeps what it is told, so one that starts again by itself, as after a
power failure, keeps them out too. When setup tells it, and what waits until
then, is under "The drive".

Removing a service narrows the devices back, unpairs it, and stops it. It
leaves the files it served where they are.

## The library

Added from the services page, then set up on its own page.

1. **Kavita.** Setup runs a fresh one, bound to the install machine
   only.
   - The library makes its first admin itself, with a password it makes,
     and keeps that password and the admin key in its own state.
   - No other program holds either.

   A Kavita already running is left for later (below).
2. **The books.** The owner picks folders inside the books share, an
   owner step. It is setup's, not the library's, because the check
   spans two services:
   1. Setup asks the drive whether the folder, known by its path on the
      file server, meets any place. A folder that meets one is refused
      until that place is removed.
   2. Setup then tells the drive the folder is the library's, so no
      place may meet it from then on.
   3. Only then does setup ask the library to make a Kavita library for
      it, named as the owner names it.

   Making a Kavita library is a service method of the library, which
   only setup may call, since only setup has checked the folder. What an
   owner calls is setup's `add_library`.
   - If the library does not answer, it may have made it, or be about to.
     Setup has kept on disk that it asked, asks again until there is an
     answer, and has the drive keep the folder out meanwhile. The owner is
     told `unanswered`, and may ask again.
   - In a home without the drive there is no place to meet, and only the
     library is asked.
3. **What minors read**, an owner method of the library:
   - for each library, whether minors may read it at all;
   - the highest age rating a minor may read;
   - whether a series with no rating counts as too high. It does by
     default.
4. **Ratings.** The library page lists the series with no age rating, and
   the owner rates them there, through an owner method. Each rating is
   written through Kavita's API. Until a series is rated, minors do not
   see it, unless its files say "Rating Pending": Kavita counts that as the
   lowest rating there is, so the page lists such a series too. No one needs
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

What is left to do by hand, until setup does it: run Kavita, and start the
library with its config, whose `[disk]` says where the books share is for
Kavita, for the library and on the file server. The rest is in the library's
own state, and its owner and service methods write it (`library.md`).

## The drive

Added from the services page. Its places are the drive's own state, not its
config. The owner changes them through the drive's owner methods, added to
its contract. `roots` and `browse` are owner methods too, since they show
folders no place shares:

| Method | Who may call it | What it does |
|---|---|---|
| `all_places` | owners | every place, with its folder, who reads and who changes |
| `roots` | owners | the folders the drive was given when added |
| `browse` | owners | the folders inside a root, to pick one |
| `add_place` | owners | a folder, a name, who reads, who changes; starts as the owners' only |
| `change_place` | owners | its name, or who reads and changes |
| `remove_place` | owners | stops sharing it; the files stay |
| `meets_place` | setup, a service method | whether a folder meets any place |
| `library_folders` | setup, a service method | the library's folders, as setup has checked them |
| `forget` | setup, a service method | a person removed from the household, or from the drive |

A fresh drive has no place. Each person's own folder is a place the owner
adds once, like any other: "each person's own, in this folder".

**The library's folders.** No place may meet the library's folders, whoever
reads it, since only the library keeps a book from a minor. The drive is
where both kinds of folder are compared. It finds each by its path on the
file server and compares the folders themselves, since one folder may have
several paths (`drive.md`, "How folders are told apart"):
- A new place that meets a library folder is refused.
- A library folder that meets a place is refused before the library ever
  serves it (library, step 2).
- The drive holds both lists and makes both checks under one lock, so a
  place added while setup is adding a library folder cannot slip between
  `meets_place` and `library_folders`: `library_folders` checks again,
  and refuses a folder that a place now meets.

**When setup tells it.** Setup asks the library which folders it has, by its
`folders`, and tells the drive all of them, and that there are none if the
home has no library or one that is not set up yet:
- when the drive or the library is added or removed, and when setup has
  started the drive;
- at its own start, and every minute, since either may have been started by
  hand since, or a library deleted in Kavita. A drive that knows them already
  does nothing;
- when an owner adds a library of a folder.

**What waits for it.** No device may use the drive before it was told since it
was added, and none may use a library that was added since the drive was last
told. That holds also when either comes back to the home. A drive that was
away still has its places, and one of them may share what is the library's by
now. Until then the change that added it is not done, `household` says that it
waits for the service to `start`, and `why`: the drive or the library does not
answer, or a place is in the way.

What is used already is used on. If the drive can no longer be told, it has
what it was told before, and `household` says why beside it. If the library
does not answer, its folders are what it said last; if it never said, the drive
waits.

**A place in the way** of a library that is added is stopped being shared, on
the drive's page. If it is the drive that comes back with one, no one can reach
that page: remove the library from the home, stop sharing the place, and add
the library again. Neither loses a file or a setting by that.

A folder that is only where the library's own server runs, which the library
lists as `elsewhere`, has no path on the file server. The drive cannot be told
of it, and it is for whoever runs that server to keep it apart.

## The relay

**The gateway serves the relay itself**, with `--serve-relay`, behind a TLS
proxy, which the pages need. The installer starts it so, and never beside a
relay of another kind.

Setup binds every page it pairs to that page's origin, and a relay carries
such a key only if it sees each connection's `Origin`. The gateway's own
does. A separate `iroh-relay` that asks the gateway with `--relay-access`
does not pass the origin on, and the gateway has it carry no such key. In
that home the native app works and no page ever connects.

So the installer checks it before it says the home is ready, from where a
browser would come. It asks for a ticket for the setup page, whose temporary
key is bound to the page's origin as the page itself will be, and connects
with that key to the relay's public address:
- with the setup page's `Origin`, the relay must carry it;
- with another, it must not.

Then it withdraws the ticket. If the first is refused, it says that the
relay is not the gateway's own, and stops.

## The page, the relay and the follower

Setup writes what the page is served with:
- its headers, and the relay its policy names;
- `/.kuri/app.json`, what the server says of this home (below);
- the follower's channels.

The owner never writes web server configuration.

**`/.kuri/app.json`.** The everyday page's server answers it itself, outside
the version's files, so no version of the page can say it differently:

```json
{
  "kind": "app", "name": "kuri-pub", "channel": "stable",
  "setup": "https://setup.example",
  "elsewhere": {"chat": "https://chat.example"}
}
```

- `kind`, `name` and `channel` are what the page is: the name the depot
  keeps it under, and the channel the server serves.
- `setup` is the setup page's address.
- `elsewhere` has, by app, the address of each other program of this home
  that the page may only open, and never contain: in the system's browser
  or as another program, never in a frame or a web view of its own. Setup
  writes only names the home has, so one it does not run is not there.
- An address is there only as `https://`, or as `http://localhost` in a
  test. Setup writes no other.

The setup page gains channel moves, for every app pub keeps:
- put back an earlier version;
- keep a candidate.

The app's Settings keeps only links to these and to "Ask for a change",
opened for that app on the setup page or in the native app.

The tools that do this from a shell (`kuri-pub-channel`, `kuri-pub-show`)
stay as the way back when the page itself is broken.

The front's other "run this in a shell" steps become methods of the
**tools** service, reached from the setup page or the native app:
- unpacking an upload;
- making the BG3 Mod Manager archive.

Both bring new content into pub, so both are owner methods, like the `put`
and `publish` they call.

The tools service is a container on the install machine. It runs the
code the tools run from a shell today, and it calls `pub` as a service.
The depot stays what `contract.md` says it is: pure Rust, bounded in
memory, blind to what a kind holds.

## The builder

"Ask for a change" is two programs. The assistant, Tinker, talks with the
person and writes the change; it has its own setup, its own login to a
model, and its own page, none of which is this document's. The builder
builds what the assistant hands in, and runs no model (`builder.md`).

The builder needs a machine that can run its sandbox, which a standard
container cannot. So it is added later than the rest, and its page asks
for:
- **The build machine**, and an SSH account on it, typed once.
  - Before the password is typed, setup shows the build machine's host
    key fingerprint for the owner to confirm, and keeps it, as the
    installer does for the file server.
  - Setup checks the machine can run the sandbox, and installs the
    toolchains.
  - It then makes a key of its own and puts it in that account's
    `authorized_keys` with a forced command and `restrict`, so the key
    gets no terminal, no forwarding and no agent. The key can do one
    thing: run the sandbox's `prepare` on a base from a release. Setup
    keeps the key and forgets the password.
  - Setup also installs, beside the forced command, the public key
    releases are signed with. The forced command takes a release's signed
    manifest and its base on standard input, checks the signature against
    that key and the base's bytes against the digest the manifest
    records, and refuses anything else.
    So whoever holds the SSH key cannot hand it a base of their own, and
    a later release needs nothing new on the build machine.
  - The forced command has one other verb, `remove`: it stops the
    builder, deletes its state, and then removes its own key from
    `authorized_keys`. Removing the builder calls it.
  - So setup prepares the sandbox again whenever a release's base adds
    dependencies.
  - A release's base is a tree people reviewed when it was released,
    which is what `prepare` asks for. The builder itself still only ever
    calls `build`.
- **Which apps** may be changed. The builder starts with none and still
  answers, so it can be checked before it is turned on for an app on the
  setup page. Turning it on or off for an app is an owner step there,
  never in the app's own Settings. Only a web page may be one of them:
  setup refuses the setup page and every native app, since both hold
  owner methods.

Its two pairings come from setup:
- the one it serves through;
- the one it calls others with, as the service `builder`: `pub`, and the
  bridge, for what the person said to the assistant. What it may use of them
  is what names it in the contract's tables (`kuri_pub::access`), as for
  every service.

So does the assistant's: for each person an owner lets it act for, a
pairing as an agent for that person, which allows the builder's methods for
the apps turned on and nothing else. Taking an app or a person away takes
it from the pairing in the same change.

That pairing has one name for everyone, `tinker`: what `pair` takes as
`agent` is the `agent` in the bridge's configuration (`tinker.md`, "Running
it"). The builder asks the bridge for a person's words by the name of the
agent that hands their change in. So under another name, or with none in the
configuration, an owner is shown the change without those words.

The builder also needs the assistant's program that finds its secrets,
which setup installs beside it. Without one the builder does not start.

With the builder, setup adds the **previewer** (`preview.md`), which shows
a person their candidates on the preview's address. It runs on the install
machine, beside the web server, and has two pairings: one it serves
`pub-preview` through, and one as the service `previewer`, which reads
versions from `pub`. The web server sends the preview's address to it, and
to nothing else.

It adds as well the **bridge** (`tinker.md`), through which an owner talks
with the assistant on the setup page and in the native app. It runs beside
the assistant, as its user, and has one pairing, which it serves `pub-tinker`
through. All its methods but `forget` are owner methods, so no page a change
can reach has them, nor has a preview, an agent or anyone who is no owner. So
`tinker` is no one's to give: `give` refuses it, and it is asked to forget
whoever stops being an owner, with the link to their assistant.

The builder, the previewer and the bridge are three services in the
household, `builder`, `previewer` and `tinker`, since each is a program that
can be removed by itself. For an owner they are one choice, "Ask for a
change".

## Every hand step, and where it goes

| Today, by hand | In the product |
|---|---|
| `kuri-link-gateway pair phone --person NAME` | household page: add a person, pair a device with a role |
| `pair phone` with no `--app`, every app | refused; a role's methods |
| `pair back-end`, the ticket copied to the back end's state | setup pairs each service it adds |
| Kavita installed | library page, step 1 |
| the library's config: its `state`, `kavita` and `[disk]` | setup starts it with its folders and Kavita's address |
| the drive's config: its `state` and `keep_out` | the file-side program works them out |
| its `roots`, and its user | first install, in the file-side program's configuration |
| its `library` | setup tells it |
| Kavita's and the bridge's mounts | setup: the books share, read-only |
| the depot's start script, `--bind`, `--peers`, `--share` | first install: the file-side program starts it, paired through the gateway |
| the web server's headers and `app.json` | setup, from the manifest |
| the follower's `follow.toml` and ticket | first install |
| the builder's configuration, its sandbox, its two tickets, and the assistant's | the builder's page |
| the front's "run this in a shell" (upload, channel, BG3MM archive) | owner methods of the tools service, and channel moves on the setup page |

## What this changes, by repository

- **kuri-dot:** the household as account data, a numbered log only setup
  writes: persons, `minor` and `owner`, devices with their roles, agents
  with their names, and which services each person has; names never given
  twice.
- **Kuri Link:**
  - pairing names what it grants (on a branch);
  - a numbered copy of the household on disk, brought up to date by setup
    through the control socket, with every claim said every time;
  - a device's role, `app`, `setup`, `page`, `preview`, `service` or
    `agent`,
    `--role` by hand, `preview` when none is named;
  - the relay takes a `setup` key only from the setup page's origin;
  - a service's name in its claims;
  - the control socket widens and narrows a paired device; a device's
    role never changes;
  - the relay takes an `app` key only from a connection without a
    browser's origin;
  - the gateway holds every person to the narrowest claims after a start,
    until setup has brought its copy up to date;
  - a name once used is never given again.
- **pub:**
  - every service reads the household, the role and the service name,
    and refuses what is not said;
  - each service lists its methods by the four kinds in its manifest, and
    gets its owner and service methods, `forget` among them;
  - the library keeps its users in step and rates series;
  - the drive's places move into its state, and the drive compares them
    with the library's folders;
  - each service starts unconfigured;
  - `pub` checks the role on its changes;
  - the tools service;
  - the setup service;
  - the file-side program;
  - `stack/home.yaml`.
- **The Kuri app:**
  - the setup page, in `setup/`, as an app of its own that the builder
    never patches, built by itself from an upstream release;
  - it is opened in the system's browser or as another program, with no
    more than the name of what it is opened for in the link;
  - the everyday page draws a tab for each app setup says its device may
    use, and only opens what `elsewhere` lists.
- **The open edition's installer:**
  - `install` in one process, and `apply`;
  - a second manifest;
  - a program put on another machine over SSH, after the owner confirms
    its host key, paired there, and started there at every boot;
  - a host name for each of the three pages, checked before the plan is
    shown;
  - the share's mark;
  - the page published before it is served;
  - the setup page shipped in the release, served on its own address with
    its headers, and replaced only by a newer release;
  - kuri-dot and setup started first, and the installer acting as setup;
  - the first owner written through setup before the first device is
    paired;
  - pairing the first device at the end.

## Open questions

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
