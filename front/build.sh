#!/usr/bin/env bash
# Builds the front end for the web: its native library (crates/kuri-pub-ffi)
# for wasm32-unknown-unknown on the repository's toolchain, the library's glue
# as an ES module, then the Flutter app, with nothing fetched from a CDN at run
# time. The page ends up in front/build/web; serve that directory.
#
# wasm-bindgen (the CLI) must be the same version as the wasm-bindgen crate in
# Cargo.lock: cargo install wasm-bindgen-cli --version <that version>.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
target=${CARGO_TARGET_DIR:-$root/target}

cargo build --release --locked -p kuri-pub-ffi --target wasm32-unknown-unknown \
  --manifest-path "$root/Cargo.toml" "$@"
wasm-bindgen --target web --no-typescript --out-dir "$here/web/pkg" \
  "$target/wasm32-unknown-unknown/release/kuri_pub_ffi.wasm"

cd "$here"
flutter pub get
flutter build web --release --no-web-resources-cdn --csp
