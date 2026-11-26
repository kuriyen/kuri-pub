# kuri-pub in a browser

The page of kuri-pub's first milestone: from Chrome, browse the home's depot by
kind, open a version, select versions or a list, and deliver them to the
depot's share, where a PC's mod manager reads them.

A page cannot send UDP, so it reaches the depot only through the home's relay.
It pairs with a **browser ticket** from the home's gateway (one with a
temporary key the relay carries while the ticket is live), then binds its node
to the relay. Pair first, then connect: a relay that carries only paired keys
refuses a node bound to it earlier. The ticket travels after the `#` of the
page's address, which a browser never sends to the page's server, and the page
removes it from the address bar and the history as soon as it has read it.

The page keeps its key and the home's address in `localStorage`, so a reload
reconnects without a ticket; clearing the site's data means pairing again.

Needs Kuri Link 0.4.0: browser tickets and the WebAssembly build.

## Build

```sh
cargo build --release -p kuri-pub-web --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir crates/kuri-pub-web/www/pkg \
  target/wasm32-unknown-unknown/release/kuri_pub_web.wasm
```

`wasm-bindgen` (the CLI) must be the version this crate pins in `Cargo.toml`.
Serve `www/` from an origin of its own, with a policy like the harness's:
scripts and WebAssembly from the page's origin only, and connections to the
home's relay only.

## Run it end to end

`harness.mjs` starts on loopback an `iroh-relay` that asks a
`kuri-link-gateway` whom to carry, a depot behind the gateway with a share,
and a publisher on the home network that publishes two mods, a second version
and a list (`cargo run --example publish`). It serves the page under a strict
Content-Security-Policy and drives headless Chrome over the DevTools protocol:
pair by a browser ticket, browse by kind, deliver a version in a tree and a
list flat, deliver again (nothing written), reload (reconnects without a
ticket). It then reads the share and checks every file.

```sh
cargo build -p kuri-pub-depot --bins --examples
CHROME=/path/to/chrome-headless-shell \
KURI_LINK_BIN=/path/to/kuri-link/target/debug \
IROH_RELAY=$(command -v iroh-relay) \
  node crates/kuri-pub-web/harness.mjs
```

`KURI_LINK_BIN` holds `kuri-link-gateway`. Node 22 or later.

## Publishing

```sh
cargo run --example publish -- --key publisher.key --ticket KURI-LINK:… \
  mod.bg3 "Better Camera" 1.0 path/to/mod/
cargo run --example publish -- --key publisher.key --home publisher.home \
  mod.bg3 Evening 1 --dep mod.bg3 "Better Camera" 1.0 --dep mod.bg3 Tweaks 3
```

The first run pairs with a ticket from `kuri-link-gateway pair phone` (on the
home network) and keeps the home's address in `publisher.home`.
