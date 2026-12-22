# kuri-pub's front end

The front end of kuri-pub's first milestone, a Flutter app: from Chrome, browse
the home's depot by kind, open a version, select versions or a list, and
deliver them to the depot's share, where a PC's mod manager reads them. It
builds for the web first; the same code is meant for the other platforms
Flutter builds for, each loading `crates/kuri-pub-ffi` as its native library.

A page cannot send UDP, so it reaches the depot only through the home's relay.
It pairs with a **browser ticket** from the home's gateway (one with a
temporary key the relay carries while the ticket is live), then binds its node
to the relay. Pair first, then connect: a relay that carries only paired keys
refuses a node bound to it earlier. The ticket travels after the `#` of the
page's address, which a browser never sends to the page's server, and the page
removes it from the address bar and the history as soon as it has read it.

A page that should only browse, such as a candidate being looked at
(docs/preview.md), pairs with a ticket limited to the contract's read-only
methods (§3). With the gateway of Kuri Link 0.7 or later:

```sh
kuri-link-gateway pair browser --role preview --app pub/kinds --app pub/list --app pub/versions \
  --app pub/manifest --app pub/has --app pub/get
```

When the page's server says what app the page is, the page offers asking
for a change to it, under **Settings** in the top bar. The server answers
`/.kuri/app.json` with `{"kind": …, "name": …, "channel": …}`: the name the
depot keeps the page under, and the channel the server serves. The server
serves this file itself, outside the version's files, so no version can
change which app or channel it claims. Without the file, there is no
Settings.

**No builder answers this conversation any more**: it is Tinker's, a program
of its own (docs/builder.md), and this half of the page is to be replaced
when it speaks to that. Until then the server gives no `/.kuri/app.json`, or
Settings offers what nothing answers. As the page has it now:

What the person types goes to `chat` on the Kuri Link app
`pub-build:KIND:NAME`, with the kind and name the server reports, behind the
same gateway (`lib/builder.dart`), opened on that channel. The builder's words, steps and
failures come back on the same stream. When a change is made, the builder
moves the channel to it. The page waits until its server serves the new
version (`/.kuri/serving.json`, which the follower writes after it swaps),
then reloads into it and opens Settings again: the person sees the new
page, not a version to keep. What was said is kept in the origin's local
storage, the last 200 lines, so it is still there after the reload. **Undo**, in Settings
after a change, asks the builder to move the channel back to the version
the change replaced, as the builder reported the move (`previous` and
`seq`): `undo` on that same name, since the page's pairing may not move
channels itself. The builder does it only from
the position the change left it at, and only for its own last move: a
move made since, by anyone, is not undone. It is kept with the app and
channel it was made to, and offered only there. A page paired read-only
is refused both by the gateway.

The page keeps its key and the home's address in the origin's local storage
(through `shared_preferences`), so a reload reconnects without a ticket;
clearing the site's data means pairing again.

The depot is spoken to in CBOR from Dart (`lib/depot.dart`), as
[the contract](../docs/contract.md) writes it down: Kuri Link's Dart package
carries the calls, and its bindings are the only generated API the library
can hold.

Needs Kuri Link 0.4.0: browser tickets, and the Dart bindings built for the
web.

## The patch tab

Next to the depot's own view, **Patch** shows what the depot holds for each
game as a shelf of covers: the game is a kind's second segment (`mod.bg3` and
`bin.bg3` are Baldur's Gate 3), `app` kinds are Apps. Each game's shelf has
Lists, Mods and Patches (`bin.*`). A name is shown at its `stable` channel's
version, or else its last published. A list shows its members in its order,
which is the load order, and delivers either BG3 Mod Manager's archive of
it (kind `bg3mm`, same name and version, made at home by kuri-pub-bg3mm) or
each member.

Where each came from is in its manifest's `meta`, which the depot does not
read:

| Key | Meaning |
|---|---|
| `source.url` | The page it came from, for people. Not `source`, which the contract keeps for an origin type. |
| `nexus.game` | Nexus's name for the game, as in its addresses (`baldursgate3`). |
| `nexus.mod` | The mod's id on Nexus. |
| `nexus.file` | Optional: the id of the Nexus file this version was made from, decimal. |

**The Nexus API key is the person's own**, typed into the tab (Nexus key)
and kept in this origin's local storage. It is sent to `api.nexusmods.com`,
in the `apikey` header, and nowhere else: never to the depot, into a
manifest, or to a log. Nexus's API answers any origin, so no server of ours
stands between. Local storage is readable by any script this origin runs,
so the key is as safe as the page's scripts are: the policy below lets
only the page's own files run, and nothing the page loads from elsewhere
is run. Encrypting it would not help, since the same scripts could
decrypt it. To take it away, use **Forget the key** in the tab (Nexus
key), or revoke it on Nexus.

A free account's key is enough: with it, the tab shows each
mod's picture and summary and checks for updates. Without a key, Nexus is
never asked, and each item links to its files on Nexus.

**Check for update** reads the mod's files on Nexus. Where the version
records `nexus.file`, a main file with a greater id is newer (Nexus's ids
only grow), and that is certain. Without it only the version texts can be
compared: different texts are shown as a possible update, and the tab says
it is unsure.

Downloading stays a click on Nexus's own page (**Download on Nexus**): only
Premium gets download links from the API. The person then picks the
downloaded `.zip` (**Publish the download…**), and the page publishes it as
a new version: each file the current version has is taken from the archive
by its path, or by the end of its path where the archive keeps it in a
folder; the meta is the current version's, with `nexus.file` set to the file
picked on Nexus, and dropped when the archive came from elsewhere. Only what
the depot lacks is uploaded (`has`, `put`, `publish`). The lists that named
the version replaced can then be published again naming the new one, their
channels moved from where they were (`set_channel` with `expect`). A `.7z`
or `.rar` is not read in the page, and a page paired without `has`, `put`
and `publish` cannot publish: either way the tab says so, and gives the
`kuri-pub-upload` command that does it from home.

## Downloading an app to this device

A version of an app (kind `app`, or `app.` and a second segment, such as
`app.android`) shows its `meta` facts and, for each file, **Download**, in
the depot's view and in the patch tab's Apps. The page fetches the file's
blob over `get` (the contract, §3) through the same pairing, into one buffer
the size its manifest lists, hashing it as it comes. A stream that ends or
breaks short is asked again from where it stopped (`offset`); one that
brings nothing more while the file is short, or bytes that do not hash to
the manifest's digest, end the download with the reason shown, and nothing
is saved. A checked file is handed to the browser as a download under the
last segment of its path; an `.apk` is named as an Android package, so a
phone offers to install it. A file is held whole before it is saved, so
files over 512 MiB are delivered to the share instead (`lib/download.dart`).

## The library

**Library**, beside **Patch** and **Depot**, is a library of books and a
reader for them: shelves, collections, reading lists, search, a work's
volumes or chapters, pages turned in the work's direction, two at a time on
a wide screen, and where the person is in each. Where the page's pairing
includes app `pub-library`, it reads the home's library through that bridge
([docs/library.md](../docs/library.md)), and where the person is is kept
per person there. Elsewhere it shows a sample made up in the page
(`lib/sample_library.dart`), with positions kept in memory, and says why.
[docs/media-front.md](../docs/media-front.md) is its design.

## Build

```sh
cargo install wasm-bindgen-cli --version 0.2.129   # once: the version in Cargo.lock
app/build.sh
```

`build.sh` builds `kuri-pub-ffi` for `wasm32-unknown-unknown`, writes its glue
with `wasm-bindgen --target web` into `web/pkg`, and runs
`flutter build web --no-web-resources-cdn --csp`. Serve `app/build/web` from
an origin of its own, with a policy like the harness's:

```
default-src 'none'; script-src 'self' 'wasm-unsafe-eval';
style-src 'self' <Flutter's two style hashes, as in harness.mjs>;
img-src 'self' https://staticdelivery.nexusmods.com;
connect-src 'self' <the home's relay> https://api.nexusmods.com
  https://staticdelivery.nexusmods.com;
base-uri 'self'; form-action 'none'; frame-ancestors 'none'
```

The two Nexus hosts are for the patch tab (below): its API, and the image
host its covers come from. A cover is fetched first; where the image host
sends no CORS headers, the browser's own image element draws it, which is
what `img-src` is for. Without them the tab still works, with initials for
covers and no checks.

No `'unsafe-eval'`, no `'unsafe-inline'`, and no cross-origin isolation
headers are needed.

## Run it end to end

`harness.mjs` starts on loopback an `iroh-relay` that asks a
`kuri-link-gateway` whom to carry, a depot behind the gateway with a share,
and a publisher on the home network that publishes two mods, a second version
and a list (`cargo run --example publish`). It serves the page under that
policy and drives headless Chrome over the DevTools protocol through the
page's hooks (`window.kuriPub`, the steps a person takes): a damaged ticket is
reported, pair by a browser ticket, browse by kind, deliver a version in a
tree and a list flat, deliver again (nothing written), reload (reconnects
without a ticket). It then reads the share and checks every file. Any page
error, a policy violation included, fails the run. An app named in Chinese
checks that fallback fonts come from the page's own origin.

```sh
cargo build -p kuri-pub-depot --bins --examples
CHROME=/path/to/chrome-headless-shell \
KURI_LINK_BIN=/path/to/kuri-link/target/debug \
IROH_RELAY=$(command -v iroh-relay) \
  node app/harness.mjs
```

`KURI_LINK_BIN` holds `kuri-link-gateway`. Node 22 or later. `SHOT=file.png`
saves what the page shows after the second delivery.

## Fonts

Flutter draws its own text, and for a character its bundled fonts lack (CJK,
symbols, emoji) it loads a fallback font, by default from Google's font CDN.
This page loads them from its own `fonts/` instead
(`web/flutter_bootstrap.js` sets `fontFallbackBaseUrl`), so it talks to no
one but its origin and the home's relay. `build.sh` fetches the files the
engine names (725, about 24 MB) once into `FONT_CACHE` and copies them in;
they are split, so a browser loads only the few it shows. The harness names
an app in Chinese and checks that its font came from this origin: WenKai
whole, or a Noto fallback from `fonts/` if WenKai is not in yet.

The page's own face is wabisabi's WenKai (`lib/wabisabi/README.md`). Its
Latin cut, 220 KB, comes with the first frame; the whole font, 15 MB, is
fetched after it. Until then a Chinese character is drawn in the Noto
fallback above, and once WenKai is in, text is laid out again in it.

The fallback fonts are Google's Noto and Roboto, under the SIL Open Font License; whoever
hosts a build in public hosts them too, and the license goes with them.

## Publishing

```sh
kuri-pub-upload STATE mod.bg3 "Better Camera" 1.0 path/to/mod/
kuri-pub-upload STATE mod.bg3 Evening 1 \
  --dep mod.bg3 "Better Camera" 1.0 --dep mod.bg3 Tweaks 3 --channel stable
```

The first run pairs with a ticket from `kuri-link-gateway pair phone` (on the
home network), with an `--app` for each method it calls, left in STATE as
`home.ticket`, and keeps the home's address there; see the top-level README.
