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

A page that should only browse, such as a candidate served on `preview`
(docs/builder.md), pairs with a ticket limited to the contract's read-only
methods (§3). With Kuri Link 0.5.0's gateway:

```sh
kuri-link-gateway pair browser --app pub/kinds --app pub/list --app pub/versions \
  --app pub/manifest --app pub/has --app pub/get
```

When the page's server says what app the page is, the page offers asking
for a change to it, under **Settings** in the top bar. The server answers
`/.kuri/app.json` with `{"kind": …, "name": …, "channel": …}`: the name the
depot keeps the page under, and the channel the server serves. The server
serves this file itself, outside the version's files, so no version can
change which app or channel it claims. Without the file, there is no
Settings.

What the person types goes to `chat` on the Kuri Link app `pub-build`,
behind the same gateway (`lib/builder.dart`; docs/builder.md, "The
conversation"), opened on that channel. The builder's words, steps and
failures come back on the same stream. When a change is made, the builder
moves the channel to it. The page waits until its server serves the new
version (`/.kuri/serving.json`, which the follower writes after it swaps),
then reloads into it and opens Settings again: the person sees the new
page, not a version to keep. What was said is kept in the origin's local
storage, the last 200 lines, so it is still there after the reload. **Undo**, in Settings
after a change, moves the channel back to the version the change replaced,
as the builder reported the move (`previous` and `seq`), and only from the
position the change left it at (`set_channel` with `expect`): a move made
since, by anyone, is not undone. It is kept with the app and channel it
was made to, and offered only there. A page paired read-only is refused both by the gateway.

The page keeps its key and the home's address in the origin's local storage
(through `shared_preferences`), so a reload reconnects without a ticket;
clearing the site's data means pairing again.

The depot is spoken to in CBOR from Dart (`lib/depot.dart`), as
[the contract](../docs/contract.md) writes it down: Kuri Link's Dart package
carries the calls, and its bindings are the only generated API the library
can hold.

Needs Kuri Link 0.4.0: browser tickets, and the Dart bindings built for the
web.

## Build

```sh
cargo install wasm-bindgen-cli --version 0.2.129   # once: the version in Cargo.lock
front/build.sh
```

`build.sh` builds `kuri-pub-ffi` for `wasm32-unknown-unknown`, writes its glue
with `wasm-bindgen --target web` into `web/pkg`, and runs
`flutter build web --no-web-resources-cdn --csp`. Serve `front/build/web` from
an origin of its own, with a policy like the harness's:

```
default-src 'none'; script-src 'self' 'wasm-unsafe-eval';
style-src 'self' <Flutter's two style hashes, as in harness.mjs>;
img-src 'self'; connect-src 'self' <the home's relay>; base-uri 'self';
form-action 'none'; frame-ancestors 'none'
```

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
  node front/harness.mjs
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
an app in Chinese and checks that its font came from `fonts/`.

The fonts are Google's Noto and Roboto, under the SIL Open Font License; whoever
hosts a build in public hosts them too, and the license goes with them.

## Publishing

```sh
cargo run --example publish -- --key publisher.key --ticket KURI-LINK:… \
  mod.bg3 "Better Camera" 1.0 path/to/mod/
cargo run --example publish -- --key publisher.key --home publisher.home \
  mod.bg3 Evening 1 --dep mod.bg3 "Better Camera" 1.0 --dep mod.bg3 Tweaks 3
```

The first run pairs with a ticket from `kuri-link-gateway pair phone` (on the
home network) and keeps the home's address in `publisher.home`.
