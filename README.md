# kuri-pub — "pub" is short for patch hub

The home's own version repository. It keeps every version of what a home
installs — apps and game mods first, dependencies and libraries later — along
with the patches made to them, and serves them to the home's devices over
[Kuri Link](https://github.com/kuriyen/kuri-link).

kuri-pub is part of [Kuriyen](https://github.com/kuriyen).

> **Status:** the contract is written ([docs/contract.md](docs/contract.md)) and
> implemented by the crate `kuri-pub`. The depot that serves it is the crate
> `kuri-pub-depot`, a library and a binary, which also delivers versions into
> a share (`--share DIR`). The crate `kuri-pub-facade` serves the same
> contract from a host that keeps no files, by passing every request on to a
> depot. The front end is the Kuri app, in
> [a repository of its own](https://github.com/kuriyen/kuri-app); what a
> client in another language needs from here is in [samples/](samples).

## Running a depot

```text
kuri-pub-depot --store DIR [--max-blob BYTES] [--share DIR]
               [--port PORT | --bind ADDR] [--port-mapping]
               [--peers FILE] [--key FILE] [--relay URL]... [--local-discovery]
               [--pair]
kuri-pub-depot --store DIR [--share DIR] --gateway FILE
               [--gateway-ticket TICKET | --gateway-ticket-file PATH] [--key FILE]
               [--local-discovery]
```

`DIR` holds the blobs and the index, and is created if it is new. Listening,
the depot prints a one-line pairing ticket for one device at every start while
no device is paired, and once one is, only when given `--pair`: a ticket is a
way in for whoever holds it. Behind a home's Kuri Link gateway, the gateway
pairs the devices instead. Keep `--key` (and `--peers` when listening) so the
depot is the same node after a restart.
The first time behind a gateway, pass a back-end ticket from it: on the
command line, or in a file with `--gateway-ticket-file`, which the depot
removes once it has paired, so that one fixed command line serves every start.
`--local-discovery` announces the depot by mDNS on the local network; it is
off unless given, since the announcement shows everyone there the depot's key
and addresses. One depot at a time may open a store: a second one is refused.

`--share DIR` is where `deliver` copies versions, such as a directory in the
NAS's own network share that a PC's mod manager points at. It must exist. What
the depot creates there takes the permissions of the share's top directory: a
directory its mode, a file the same without execute. So on a share that every
account may write to (a mod manager writes its own notes beside the archives it
finds), what was delivered is writable by every account as well, while the
depot's store and index keep the umask it runs with. One depot at a time may
open a share.

Its memory does not grow with what it stores or serves: uploads stream through
a fixed buffer into a temporary file in the store, downloads are read a fixed
chunk at a time, and the index in memory holds names and digests only. It runs
on 32-bit ARM.

Not yet:
- **Reads wait for a publish's sync.** The index takes one lock, and a publish
  or channel move holds it while the log is synced, so every read of the index
  waits for that sync.
- **No idle timeout and no quota on uploads.** A `put` that stops sending
  holds its temporary file until its connection closes, and nothing caps the
  total a store may hold; only one blob's size is capped (`--max-blob`).

## Running a facade

```text
kuri-pub-facade --depot FILE [--depot-ticket-file PATH]
                --gateway FILE [--gateway-ticket-file PATH] --key FILE
```

A facade puts the depot's door on another host: one that runs the home's
apps, while the files stay on the host with the disks. It serves `pub` behind
the home's gateway and passes every request on to a depot that listens on the
local network, answering what the depot answers, faults included. It keeps no
files of its own, only its key (`--key`) and two addresses, the gateway's and
the depot's, each in the file its flag names.

Both addresses come from tickets, each used once. The first time, put a
back-end ticket from the gateway and a pairing ticket the depot printed into
the two ticket files: the facade pairs with each, keeps the address, and
removes the ticket. So one fixed command line serves every start and names no
host.

Run the depot listening, with `--peers` and `--key`, so that it still knows the
facade after a restart and needs no gateway of its own; once the facade has
paired, the depot prints no more tickets. Give it `--bind` with its address on
the local network rather than letting it listen on every interface: a storage
host often has an overlay network's interface too, a VPN's, and a depot
listening there opens its door on that network as well.

Large files reach a PC from the depot's host directly: `deliver` copies into
its share, which the PC reads. `get` and `put` pass through the facade as
streams, through a fixed buffer each. While the depot is out of reach, the
facade answers `storage` and dials it again.

## Running a builder (proposed)

```text
kuri-pub-build CONFIG
```

A builder takes a changed source tree from an agent that acts for a person,
builds and tests it offline, and offers the result to that person as a
candidate ([docs/builder.md](docs/builder.md)). It runs no model. It runs
on a machine with the app's toolchains, and is two nodes: a back end behind
the gateway that serves `pub-build:KIND:NAME` for each app in CONFIG's
`apps`, and a client, paired as the service `builder`, that calls `pub`
through the gateway. CONFIG, a TOML file, names the build sandbox, the
program that searches for the agent's secrets, and a `state` directory; the
crate's `config` module describes every key. The builder keeps its two keys
and both of the gateway's addresses in `state`. The first time, leave a
back-end ticket there as `gateway.ticket` and one for the service `builder`
as `home.ticket`: each pairs once and is removed. The service's pairing is
for `--app pub --app pub-tinker/told`: without the second, an owner who
decides on a change is told that what its person said is not known.

The agent fetches a source and hands a tree in with `kuri-pub-tree`, which
has a pairing of its own; docs/builder.md, "The agent's two commands", says
how.

## Running the library (proposed)

```text
kuri-pub-library CONFIG
```

pub's library is the home's books and scans, read from the front anywhere a
paired device reaches ([docs/library.md](docs/library.md)). Its core is an
unmodified [Kavita](https://www.kavitareader.com) on the home network; the
crate `kuri-pub-library` serves it behind the gateway as `pub-library`,
answering each person, as the gateway pairs devices for them, as their own
Kavita user. It answers a page of a PDF itself, from the file it fetched
once, so a reader away from home waits for one page and not for the book.

## Running the drive (proposed)

```text
kuri-pub-drive CONFIG
```

pub's drive is the home's files, browsed, fetched and added to from the
front anywhere a paired device reaches ([docs/drive.md](docs/drive.md)).
They stay where they are, in the folders a PC at home reads over its share.
The home's owners pick in the app which folders it serves, each with who may
read and who may change it; the config names only the roots they pick below.
The crate `kuri-pub-drive` serves them behind the gateway as `pub-drive`.
Nothing is replaced without being seen first, and nothing removed or replaced
is lost: it goes to the place's trash.

## Running the services where the files are (proposed)

```text
kuri-pub-files CONFIG
```

On the machine that has the files, this one program runs the services that
change them, the depot and the drive, each as a process of its own, and starts
and stops them as the home's setup asks through the gateway
([docs/files.md](docs/files.md)). CONFIG, a TOML file, says which services
there are, which folders each has and which user it runs as; setup can change
none of that. It also says how the machine starts it at boot, with systemd or
without, and puts a newer version of itself in its place, going back by itself
if that one does not come up.

## Running setup (proposed)

```text
kuri-pub-setup CONFIG
kuri-pub-setup CONFIG METHOD [ARGS]
```

pub's setup is where a home's owners say who lives there, whose each device
is, and who may use which service ([docs/setup.md](docs/setup.md)). The
crate `kuri-pub-setup` writes every change into the household's log, which
kuri-dot keeps, brings the home's gateway to it, and has each service forget
whoever lost it. A change is shown as done once all of that is, and one that
was interrupted is finished after a restart. Owners reach it from their own
devices, behind the gateway, as `pub-setup`. It runs beside the gateway, as
the same user, and needs one of Kuri Link 0.8.0 or later. CONFIG, a TOML
file, names its own directory, the gateway's, and the addresses of the
pages, each page at a host name of its own; the crate's `config` module
describes every key.

The second form asks the setup that is running, from its own machine. In a
new home no one has a device to ask from yet, so its first owner and their
first phone are added this way. `pair` prints a ticket, which the phone
scans once it is drawn as a QR code:

```text
kuri-pub-setup setup.toml add_person '{"person": "ana", "minor": false, "owner": true}'
kuri-pub-setup setup.toml pair '{"person": "ana", "role": "app"}'
```

[Trying a home](docs/setup.md#trying-a-home) brings one up on one machine,
with a stand-in for that log.

## Running a follower (proposed)

```text
kuri-pub-follow CONFIG
```

A follower keeps what a web server serves at the version a channel points
at, for an app whose files are a page. It runs next to the server, as a
client of `pub` paired with the gateway as a device. CONFIG, a TOML file,
names the app, a `state` directory, and a `root` for each channel it
follows; the crate's `config` module describes every key. The first time,
leave a device ticket in `state` as `home.ticket`.

Each `root` is a symbolic link, made by the follower, into
`<root>.versions/<digest>`, one directory for each version. A new version
is fetched beside the one being served, every file checked against its
digest, and the link swapped with a rename, so the server never serves
half a version. The version before is kept as well; the rest are removed.
A `root` that is a directory of someone else's is left alone, with a
complaint, until it is moved away.

A `root` serves a version that this home changed (docs/builder.md) only
where the file says `changes = true` for it. Say it for the page people
change, and never for one that speaks for an owner, such as the
assistant's: without it the root stays where it is, with a complaint,
though someone moves the channel to such a version. The file is on the
server and part of no app's source, so no change to an app can say it.

Say it only once every browser that shows the page is paired for the role
`page` (docs/setup.md), which holds no method of an owner. A browser paired
before there were roles may still have `put`, `publish` or `set_channel`,
and a page that was changed can do whatever its pairing may: publish a
version as a person would, and point the channel at it.

After each swap the follower writes
`<root>.json`, `{kind, name, channel, version, manifest}`: what the root
serves from then on. A page whose channel was moved waits until this says
the new version before it reloads, since the depot moves first and the
follower a little after.

What a page from a builder needs from its server is the server's to give
(docs/builder.md, "When the app is a web page"): the Content Security
Policy as a response header, and `Cache-Control: no-cache` on every file,
so that a reload gets the version the link points at now. The page registers no service worker, but Flutter
names its files without a digest (`main.dart.js` in every version), so a
browser left to guess would mix an old file into a new version; with
`no-cache` it asks each time, and an unchanged file costs a 304. The CSP
header is the policy of the
`<meta>` in the Kuri app's `app/web/index.html`, with `connect-src` narrowed to the
home's relay and Nexus's two hosts (the patch tab's API and covers; the
Kuri app's `app/README.md`, "Build"): a browser applies both, so the agent's changes
to the `<meta>` can only narrow it further. With Caddy, for example, where
`RELAY` is the relay's host name and `STYLE` the `sha256-` sources of the
`<meta>`'s `style-src`, every one of them:

```text
(page) {
	header Content-Security-Policy "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' STYLE; img-src 'self' https://staticdelivery.nexusmods.com; connect-src 'self' https://RELAY wss://RELAY https://api.nexusmods.com https://staticdelivery.nexusmods.com; base-uri 'self'; form-action 'none'; frame-ancestors 'none'"
	header Cache-Control no-cache
	file_server
}
page.example {
	# Outside the version's files, so no version can change them: what app
	# the page is, and what the follower serves now (the Kuri app's app/README.md).
	handle /.kuri/app.json {
		header Content-Type application/json
		respond `{"kind":"app","name":"kuri-pub","channel":"stable","setup":"https://setup.example"}`
	}
	handle /.kuri/serving.json {
		root * /srv/pub
		rewrite * /stable.json
		file_server
	}
	root * /srv/pub/stable
	import page
}
```

`setup` is where an owner asks for a change and decides what stays: a page of
its own, from the repository of the front ends, whose README says how it is
served. Without it the page offers no way there.

**The page, the setup page and the previewer below need three different host
names.** A browser keeps apart what different origins hold, and nothing else
does here: on one name, a page that a change made could use the setup page's
key, and choose for the owner.

**The home's relay must be the gateway's own.** A page is paired for the
address it is served from (`pair browser --origin`), and only a relay that
sees where a connection comes from carries such a pairing: the one the
gateway serves with `--serve-relay`. A separate `iroh-relay` that asks the
gateway (`--relay-access`) never does, so there the page pairs and then
never connects.

A candidate is on no channel, so no follower serves one. A person looks at
theirs through the previewer, which gives their own device a link that opens
it once ([docs/preview.md](docs/preview.md)):

```text
kuri-pub-preview CONFIG
```

An owner talks with the home's assistant, which makes such changes, in the
native app or on the setup page, through a bridge that runs beside it
([docs/tinker.md](docs/tinker.md)):

```text
kuri-pub-tinker CONFIG
```

To see what a version is, and for a builder's change what was asked and
the diff:

```text
kuri-pub-show STATE KIND NAME VERSION
```

## Uploading

```text
kuri-pub-upload STATE KIND NAME VERSION [DIR]
    [--dep KIND NAME VERSION]... [--meta KEY VALUE]... [--channel CHANNEL]
```

Publishes every file under DIR as a version, uploading only what the depot
lacks, or, with no DIR and some `--dep`, a list; `--channel` then moves a
channel to it. It prints what it did as one line of JSON (the manifest's
digest, whether it is new, the channel's move), for a person or another
program. STATE is as for `kuri-pub-channel`. If what is to be uploaded
does not fit on the disk of the depot's store, it stops before the
first file. A program that should only upload can be paired for no
more: `kuri-link-gateway pair phone --app pub/has --app pub/space --app
pub/put --app pub/publish` (and `pub/manifest`, `pub/set_channel` for
`--channel`).

How much room there is, and what the depot holds, in bytes
(`{"blobs":…,"disk":{"free":…,"total":…}}`):

```text
kuri-pub-space STATE
```

## Baldur's Gate 3 mods for BG3 Mod Manager

```text
kuri-pub-bg3mm STATE NAME VERSION
```

Mods are kind `mod.bg3`, each version holding the mod's `.pak` files, and
a list of them (a version with no files and some deps) is a load order:
its members in order, first loaded first. `kuri-pub-bg3mm` turns version
VERSION of NAME, a list or one mod, into the archive BG3 Mod Manager
imports ("File, Import Order & Mods from Archive"): a zip of the order,
`NAME.json`, and every package, as BG3 Mod Manager's own "Export Order to
Archive" writes it. It reads each package's `Mods/<folder>/meta.lsx` for
the module's UUID, which is what the game and BG3 Mod Manager know a mod
by; a package with none is an override and goes in the archive outside the
order. The archive is published as kind `bg3mm`, same name and version, so
`deliver` puts it on the share like any other version. STATE is as for
`kuri-pub-channel`. The crate `kuri-pub-bg3` holds the package reader and
the archive writer.

## The way back

A change that breaks the page also breaks its Undo, the page's way to
move `stable` back. `kuri-pub-channel` does it from a home machine instead:

```text
kuri-pub-channel STATE KIND NAME CHANNEL                         # where it points, and the versions
kuri-pub-channel STATE KIND NAME CHANNEL VERSION                 # move it there
kuri-pub-channel STATE KIND NAME CHANNEL VERSION --from VERSION  # only if it points there
```

STATE is a directory of its own, paired once from a device ticket left
there as `home.ticket`, like a follower's. It moves the channel only if
nobody moved it since it looked. With `--from`, a command written while
the channel was at one version leaves it alone once someone has moved it
on: the patch tab's from-home plans are written that way.

## A client in another language

[samples/](samples/README.md) holds what the services are asked and what they
answer, one value a file, as the bytes are on the wire. Copy the folder and
check your own reading and writing against it.

Before contributing, read [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in this work,
as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
