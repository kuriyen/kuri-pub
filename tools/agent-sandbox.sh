#!/usr/bin/env bash
# The agent's confinement (docs/builder.md, "The agent's confinement"):
#
#   tools/agent-sandbox.sh TREE IO PROXY AGENT CREDENTIALS -- CMD...
#
# CMD runs with TREE at /work, the only place it can write that outlives
# it, and IO at /run/io, where the builder leaves the prompt and the agent
# leaves its answer. It sees /usr, the certificate store and nothing else
# of the machine: no home, no keys, no other tree. AGENT, the agent's
# program, is at /opt/agent/agent, and CREDENTIALS, its model's and nothing
# else, at /home/agent/.claude/.credentials.json, both read-only.
#
# It has no network. PROXY is a Unix socket, served by the builder, that
# lets through only the model's API; socat inside makes it the HTTPS proxy
# at 127.0.0.1:3128. So the model account's connectors (mail, files, a
# forge) stay out of reach whatever the account carries.
#
# Every process in it dies with it (--die-with-parent, its own PID
# namespace), so when this returns nothing of the agent's writes TREE: the
# builder packs TREE only then (kuri_pub::tree).
set -euo pipefail

usage() {
  echo "usage: $0 TREE IO PROXY AGENT CREDENTIALS -- CMD..." >&2
  exit 2
}
[ $# -ge 7 ] && [ "$6" = -- ] || usage
tree=$(readlink -f "$1")
io=$(readlink -f "$2")
proxy=$(readlink -f "$3")
agent=$(readlink -f "$4")
credentials=$(readlink -f "$5")
shift 6
[ -d "$tree" ] && [ -d "$io" ] && [ -S "$proxy" ] && [ -f "$agent" ] && [ -f "$credentials" ] || usage
case "$io/" in "$tree"/*) echo "IO is inside TREE" >&2; exit 1 ;; esac
case "$tree/" in "$io"/*) echo "TREE is inside IO" >&2; exit 1 ;; esac

# An account and a group of the agent's own, and none of the host's.
exec 3< <(echo "agent:x:$(id -u):$(id -g):agent:/home/agent:/bin/sh")
exec 4< <(echo "agent:x:$(id -g):")

exec env -i bwrap \
  --die-with-parent --new-session --unshare-all \
  --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib \
  --symlink usr/lib64 /lib64 --symlink usr/sbin /sbin \
  --ro-bind-try /etc/alternatives /etc/alternatives \
  --ro-bind-data 3 /etc/passwd --ro-bind-data 4 /etc/group \
  --ro-bind-try /etc/ssl /etc/ssl --ro-bind-try /etc/ca-certificates /etc/ca-certificates \
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /home --dir /home/agent/.claude \
  --ro-bind "$credentials" /home/agent/.claude/.credentials.json \
  --ro-bind "$agent" /opt/agent/agent \
  --ro-bind "$proxy" /run/proxy.sock \
  --bind "$io" /run/io \
  --bind "$tree" /work --chdir /work \
  --setenv HOME /home/agent --setenv PATH /opt/agent:/usr/bin \
  --setenv HTTPS_PROXY http://127.0.0.1:3128 --setenv HTTP_PROXY http://127.0.0.1:3128 \
  --setenv CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC 1 --setenv DISABLE_AUTOUPDATER 1 \
  bash -c '
    socat TCP-LISTEN:3128,bind=127.0.0.1,fork,reuseaddr UNIX-CONNECT:/run/proxy.sock &
    # Ready once it listens; a proxy that never comes up fails the run.
    ready=no
    for _ in $(seq 50); do
      if (exec 9<>/dev/tcp/127.0.0.1/3128) 2>/dev/null; then ready=yes; break; fi
      sleep 0.1
    done
    [ "$ready" = yes ] || { echo "agent-sandbox: the way out did not come up" >&2; exit 1; }
    "$@"
  ' agent-sandbox "$@"
