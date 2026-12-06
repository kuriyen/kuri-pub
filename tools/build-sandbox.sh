#!/usr/bin/env bash
# The builder's build environment: a source tree built with no network, in a
# sandbox that sees only the tree, the toolchains, and caches prepared for it
# (docs/builder.md, "The agent's confinement").
#
#   tools/build-sandbox.sh prepare ENV TREE [CMD...]
#   tools/build-sandbox.sh build   ENV TREE [CMD...]
#
# CMD defaults to the recipe's build and then its test, read from
# TREE/kuri-pub.build, so prepare also fetches what the test needs.
#
# TREE may be written by an agent, so nothing from it runs outside the
# sandbox: the recipe is read as data, and the Rust toolchain is named by
# the `channel` of TREE's rust-toolchain.toml, checked and looked up from
# outside the tree, never by running rustup inside it. ENV and TREE must not
# contain each other, or a build could write the prepared layers through
# /work. A build marks every file of TREE as just changed, so cargo rebuilds
# the tree's own crates rather than trusting older artifacts; a source tree
# from the depot has every time set to 0.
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
# makes the build fail, saying what it could not find.
#
# **prepare runs only on a tree a person has reviewed**: a published base
# version, never a candidate. It is the one place where a tree's own code
# (build scripts, proc macros, front/build.sh) runs with the network on,
# and what it leaves in ENV is under every later build. When a candidate
# needs a dependency the caches lack, a person decides whether it should
# have it, adds it to the base, and prepares from that. The builder process
# only ever calls `build`.
#
# A build's new artifacts live in a throwaway overlay in memory, so a
# large tree needs the memory to match.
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
tree=$(readlink -f "$3")
[ -d "$tree" ] || usage
shift 3
# Reads a TOML file of the tree as data and prints what KIND needs from it:
# the recipe's commands, or the toolchain's channel. Not a link, not a FIFO
# or device, at most 64 KiB, opened, checked, read and parsed in one process,
# so a tree can neither point the reader at something endless nor have
# bytes dropped on the way to the parser.
read_toml() {
  python3 -I -c '
import os, re, stat, sys, tomllib
path, kind = sys.argv[1], sys.argv[2]
try:
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
except OSError as e:
    sys.exit(path + ": " + e.strerror + " (a link is not followed)")
st = os.fstat(fd)
if not stat.S_ISREG(st.st_mode) or st.st_size > 65536:
    sys.exit(path + ": not a regular file of at most 64 KiB")
data = b""
while len(data) <= 65536 and (chunk := os.read(fd, 65537)):
    data += chunk
if len(data) > 65536:
    sys.exit(path + ": grew past 64 KiB while read")
try:
    doc = tomllib.loads(data.decode("utf-8"))
except (UnicodeDecodeError, tomllib.TOMLDecodeError) as e:
    sys.exit(path + ": " + str(e))
if kind == "recipe":
    for key in ("build", "test"):
        if not isinstance(doc.get(key), str) or not doc[key] or "\0" in doc[key]:
            sys.exit(path + ": " + key + " must be a non-empty string without NUL")
    # Each on lines of its own, so a command ending in a comment ends there.
    print("(\n" + doc["build"] + "\n) && (\n" + doc["test"] + "\n)")
else:
    # By channel only: a `path` would have rustup run a program from the
    # tree, on the host, outside the sandbox.
    t = doc.get("toolchain", {})
    c = t.get("channel")
    if "path" in t or not isinstance(c, str) or not re.fullmatch(r"[0-9A-Za-z.\-]{1,64}", c):
        sys.exit(path + ": a toolchain channel, and no path, is needed")
    print(c)
' "$1" "$2"
}

if [ $# -eq 0 ]; then
  # The recipe is TOML; read it as data with Python's own parser.
  recipe=$(read_toml "$tree/kuri-pub.build" recipe)
  set -- bash -c "$recipe"
fi

# Resolved whether or not each part exists yet, so a missing parent cannot
# hide where ENV will be made.
env_real=$(realpath -m "$env_dir")
case "$env_real/" in
  "$tree"/*) echo "ENV is inside TREE" >&2; exit 1 ;;
esac
case "$tree/" in
  "$env_real"/*) echo "TREE is inside ENV" >&2; exit 1 ;;
esac

case $mode in
  prepare)
    mkdir -p "$env_dir"
    env_dir=$(cd "$env_dir" && pwd)
    flutter=$(command -v flutter) || { echo "no flutter on PATH" >&2; exit 1; }
    wasm_bindgen=$(command -v wasm-bindgen) || { echo "no wasm-bindgen on PATH" >&2; exit 1; }
    # The toolchain the tree names, by channel only: a `path` there would
    # have rustup run a program from the tree, here, outside the sandbox.
    channel=$(read_toml "$tree/rust-toolchain.toml" toolchain)
    rust=$(cd / && rustc "+$channel" --print sysroot)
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
  --ro-bind-data 3 /etc/passwd --ro-bind-data 4 /etc/group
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

# An account and a group of the builder's own, and none of the host's.
exec 3< <(echo "builder:x:$(id -u):$(id -g):builder:/home/builder:/bin/sh")
exec 4< <(echo "builder:x:$(id -g):")
# Every file just changed, so cargo does not take a source file older than a
# prepared artifact for one already built.
set -- bash -c 'find /work -type f -exec touch -c {} + && exec "$@"' sandbox "$@"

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
