#!/usr/bin/env bash
# Builds the front end for the web: its native library (crates/kuri-pub-ffi)
# for wasm32-unknown-unknown on the repository's toolchain, the library's glue
# as an ES module, then the Flutter app, with nothing fetched from a CDN at run
# time. The page ends up in front/build/web; serve that directory.
#
# Flutter draws its own text. For a character its bundled fonts lack it loads
# a fallback font, which by default comes from Google's font CDN; the page
# loads them from its own fonts/ instead (web/flutter_bootstrap.js). This
# script fetches the files the engine names, once, into FONT_CACHE, and copies
# them there: about 35 MB, split so that a browser loads only what it shows.
#
# wasm-bindgen (the CLI) must be the same version as the wasm-bindgen crate in
# Cargo.lock: cargo install wasm-bindgen-cli --version <that version>.
#
# With PUB_OFFLINE set, Dart packages come only from the pub cache, as in the
# builder's sandbox (tools/build-sandbox.sh); cargo reads CARGO_NET_OFFLINE
# itself. The fonts then come only from FONT_CACHE.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
target=${CARGO_TARGET_DIR:-$root/target}
fonts=${FONT_CACHE:-$target/flutter-fallback-fonts}

cargo build --release --locked -p kuri-pub-ffi --target wasm32-unknown-unknown \
  --manifest-path "$root/Cargo.toml" "$@"
wasm-bindgen --target web --no-typescript --out-dir "$here/web/pkg" \
  "$target/wasm32-unknown-unknown/release/kuri_pub_ffi.wasm"

cd "$here"
flutter pub get ${PUB_OFFLINE:+--offline}
# The packages were just got; without --no-pub the build gets them again, and
# asks pub.dev for advisories.
flutter build web --release --no-pub --no-web-resources-cdn --csp

# The fallback fonts this engine names, as paths under Google's /s/.
grep -o -E '"[a-z0-9]+/v[0-9]+/[^"]+\.woff2"' build/web/main.dart.js | tr -d '"' | sort -u \
  > build/fallback-fonts.txt
count=$(wc -l < build/fallback-fonts.txt)
if [ "$count" -lt 100 ]; then
  echo "found only $count fallback fonts in main.dart.js: has Flutter changed how it names them?" >&2
  exit 1
fi
while read -r font; do
  if [ ! -s "$fonts/$font" ]; then
    if [ -n "${PUB_OFFLINE:-}" ]; then
      echo "offline, and $fonts lacks $font: the prepared environment does not have" \
        "this font; a person adds it to the base and prepares from that" >&2
      exit 1
    fi
    mkdir -p "$(dirname "$fonts/$font")"
    curl --proto '=https' --tlsv1.2 -fsS -o "$fonts/$font.part" "https://fonts.gstatic.com/s/$font"
    mv "$fonts/$font.part" "$fonts/$font"
  fi
  mkdir -p "$(dirname "build/web/fonts/$font")"
  cp "$fonts/$font" "build/web/fonts/$font"
done < build/fallback-fonts.txt
echo "$count fallback fonts in build/web/fonts"
