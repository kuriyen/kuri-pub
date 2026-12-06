#!/usr/bin/env bash
# The builder's build environment: a source tree built with no network, in a
# sandbox that sees only the tree, the toolchains, and caches prepared for it
# (docs/builder.md, "The agent's confinement").
#
#   tools/build-sandbox.sh prepare ENV TREE [CMD...]
#   tools/build-sandbox.sh build   ENV TREE [CMD...]
#
# CMD defaults to the recipe's build and test (kuri-pub.build), so prepare
# also fetches what the test needs.
#
# prepare builds TREE once with the network on, and keeps in ENV what that
# fetched and compiled: the cargo and pub caches, the fallback fonts, the
# target directory, and what Flutter wrote into its own SDK. It also records
# where the toolchains are on this machine, found from PATH and from the
# tree's rust-toolchain.toml, so nothing here names a machine or a path.
#
# build runs with no network. Everything prepare kept is a read-only lower
# layer under a throwaway upper one, so a build changes none of it and two
# builds do not see each other. The paths inside are the same as in prepare,
# so what prepare compiled is found again: a page whose dependencies have not
# changed builds in well under a minute. A dependency prepare never fetched
# makes the build fail, saying what it could not find; prepare again to add
# it.
#
# Needs bubblewrap 0.10 or later (overlays) and unprivileged user namespaces.
set -euo pipefail

usage() {
  echo "usage: $0 prepare|build ENV TREE [CMD...]" >&2
  exit 2
}
[ $# -ge 3 ] || usage
mode=$1
env_dir=$2
tree=$(cd "$3" && pwd)
shift 3
[ $# -gt 0 ] || set -- bash -c 'bash front/build.sh && cd front && flutter test --no-pub'

case $mode in
  prepare)
    mkdir -p "$env_dir"
    env_dir=$(cd "$env_dir" && pwd)
    flutter=$(command -v flutter) || { echo "no flutter on PATH" >&2; exit 1; }
    wasm_bindgen=$(command -v wasm-bindgen) || { echo "no wasm-bindgen on PATH" >&2; exit 1; }
    # rustup picks the tree's toolchain from its rust-toolchain.toml.
    rust=$(cd "$tree" && rustc --print sysroot)
    {
      echo "flutter_sdk=$(dirname "$(dirname "$(readlink -f "$flutter")")")"
      echo "rust_sysroot=$rust"
      echo "wasm_bindgen=$(readlink -f "$wasm_bindgen")"
    } > "$env_dir/toolchains"
    mkdir -p "$env_dir"/{flutter-upper,flutter-work,cargo,pub-cache,fonts,target}
    ;;
  build)
    env_dir=$(cd "$env_dir" && pwd)
    [ -f "$env_dir/toolchains" ] || { echo "$env_dir is not prepared" >&2; exit 1; }
    ;;
  *) usage ;;
esac

flutter_sdk=$(sed -n 's/^flutter_sdk=//p' "$env_dir/toolchains")
rust_sysroot=$(sed -n 's/^rust_sysroot=//p' "$env_dir/toolchains")
wasm_bindgen=$(sed -n 's/^wasm_bindgen=//p' "$env_dir/toolchains")

common=(
  --die-with-parent --new-session
  --unshare-user --unshare-ipc --unshare-pid --unshare-uts --unshare-cgroup-try
  --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib
  --symlink usr/lib64 /lib64 --symlink usr/sbin /sbin
  --ro-bind-try /etc/alternatives /etc/alternatives
  --ro-bind /etc/passwd /etc/passwd --ro-bind /etc/group /etc/group
  --ro-bind-try /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /home --dir /home/builder
  --ro-bind "$rust_sysroot" /opt/rust
  --ro-bind "$wasm_bindgen" /opt/tools/wasm-bindgen
  --bind "$tree" /work --chdir /work
  --setenv HOME /home/builder
  --setenv PATH /opt/rust/bin:/opt/flutter/bin:/opt/tools:/usr/bin
  --setenv CARGO_HOME /opt/cargo-home --setenv PUB_CACHE /opt/pub-cache
  --setenv FONT_CACHE /opt/fonts --setenv CARGO_TARGET_DIR /opt/target
  --setenv FLUTTER_SUPPRESS_ANALYTICS true --setenv CI true
)

if [ "$mode" = prepare ]; then
  exec env -i bwrap "${common[@]}" \
    --share-net --ro-bind-try /etc/resolv.conf /etc/resolv.conf \
    --overlay-src "$flutter_sdk" \
    --overlay "$env_dir/flutter-upper" "$env_dir/flutter-work" /opt/flutter \
    --bind "$env_dir/cargo" /opt/cargo-home --bind "$env_dir/pub-cache" /opt/pub-cache \
    --bind "$env_dir/fonts" /opt/fonts --bind "$env_dir/target" /opt/target \
    "$@"
fi
exec env -i bwrap "${common[@]}" \
  --unshare-net --setenv CARGO_NET_OFFLINE true --setenv PUB_OFFLINE 1 \
  --overlay-src "$flutter_sdk" --overlay-src "$env_dir/flutter-upper" --tmp-overlay /opt/flutter \
  --overlay-src "$env_dir/cargo" --tmp-overlay /opt/cargo-home \
  --overlay-src "$env_dir/pub-cache" --tmp-overlay /opt/pub-cache \
  --ro-bind "$env_dir/fonts" /opt/fonts \
  --overlay-src "$env_dir/target" --tmp-overlay /opt/target \
  "$@"
