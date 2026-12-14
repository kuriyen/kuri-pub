# The builder (proposed)

The builder changes a version at a person's request and rebuilds it. The
person talks to it from a front end, in their own words; an agent on the
build machine writes the change, and the builder builds it, tests it, and
publishes the result as a candidate. The person looks at the candidate and
decides whether it stays. Nothing here is released; it is the shape proposed
for the contract's revision 2.3 (contract.md §2.1).

## Where it runs, and who holds which key

On a machine at home that has the agent installed and the toolchains of the
app it changes: not on the storage host and not on a facade, which keep no
work trees. Which machine, and which agent, is configuration.

The builder is two Kuri Link nodes in one process, with two keys:
- **Its back end**, behind the home's gateway, serves one Kuri Link app
  for each app whose pages may ask, `pub-build:KIND:NAME` (below). The
  gateway pairs it as a back end (`pair back-end`), as it does a depot or a
  facade.
- **Its client**, a second node that is not behind the gateway, pairs with
  the gateway as a device and calls `pub` through it: `get` for the base's
  source, then `put`, `publish` and `set_channel` for the candidate. A node
  behind a gateway puts a short idle timeout on every connection it makes,
  which a facade already had to avoid in the same way.

**The agent holds no Kuri Link key.** It never talks to the depot or the
gateway: it reads and writes files in its work tree and nothing else. Every
`put`, `publish` and `set_channel` is the builder process's own.

**Allowing browsing without allowing changes** is the gateway's: it grants
a device some apps and methods and not others (`pair … --app APP[/METHOD]`).

**A page changes its own app and no other.** The builder serves each app in
its configuration's `apps` under a name of that app's own,
`pub-build:KIND:NAME` (`kuri_pub::chat::app_for`; neither a kind nor a name
holds `:`), and answers there only about that app: a `chat` or `undo` about
another is refused as bad arguments. A page is paired for its own app's
name, so the gateway refuses it every other. An app whose name holds
whitespace, or would make that name longer than Kuri Link's 200 bytes,
cannot be served. `unbound = true` also serves `pub-build`, which answers
for any app: it is for pages paired before per-app names, until their
pairings name their app, and is off unless set.

## The agent's confinement

A request from a front end ends up as text the agent acts on, so whoever
can talk to the builder can make the agent run commands. The builder
therefore gives the agent:
- a fresh work tree holding only the base version's source tree;
- no credentials but its model's;
- no network but its model's API;
- nothing else of the machine's files.

The model's account may carry connectors of its own, to mail, files or a
forge; since only the model's API is reachable, they stay out of reach too.
The way out lets through at most 32 connections at a time; past that a new
one is closed, so the agent cannot tie up the builder's threads.

**The model's credentials stay home.** The agent must read them to work,
and it can write the tree: one copy, from a prompt injected through the
tree or a mistake of the model's, would put a token into the source blob,
the diff, the build's log, or the candidate's files, which a web server
serves on `preview`. So the builder takes every token-like string from the
credentials (in JSON, each string value of 16 bytes or more with no white
space) and searches for them in the agent's words before they are said, and
in the packed tree, the build's log and each output file before they are
kept. A hit fails the attempt and keeps nothing of it; words that hold one
are replaced with a line saying so. This finds a token copied as it is, not
one encoded or split: it guards against an accident and a plain copy, not
against an agent that hides what it does.

**The work tree has one writer at a time.** The builder unpacks the base's
source tree into the work tree before the agent starts, and packs the
candidate's tree only after every process of the agent's and the recipe's
has exited (the confinement's processes are gone with it). Packing reads
the tree by its paths, as the builder process, which can see the machine's
files; a process still running in the tree could swap a directory for a
link to them, and their contents would leave home in the source blob. So
nothing in the tree runs while it is read, and `kuri_pub::tree` relies on
it.

The recipe's build and test run in the same confinement, **offline**: the
dependencies they need come from caches prepared on the machine beforehand
and mounted read-only (a package cache, a crate registry's cache, the
toolchains). A build that needs something the caches lack fails, and says
what was missing; it does not fetch it. `tools/build-sandbox.sh` is that
environment: `prepare` builds a tree once with the network on and keeps
what it fetched and compiled; `build` runs a tree with no network on top of
it, every kept layer read-only under a throwaway one.

`prepare` runs only on a tree a person has reviewed, a published base
version, never on a candidate: it is the one place a tree's own code runs
with the network on, and what it keeps is under every later build. When a
candidate needs a dependency the caches lack, the build fails and says
which; a person decides whether the app should have it, adds it to the
base, and prepares from that. The builder only ever calls `build`.

## The conversation

`open chat` on the app's builder name, `pub-build:KIND:NAME`

| Args | Client → server | Server → client |
|---|---|---|
| `{kind, name, channel}` or `{kind, name, version}` | messages `{say: text}` | events, below, then end-of-stream after the client's side ends |

Faults at accept: `bad_name` (also for both or neither of `channel` and
`version`), `not_found`, `not_patchable`, `busy`.

**On a channel, or on a version.** An app that offers the conversation in
its settings opens it on the channel it follows. The version that channel
points to is the base, and each result moves that same channel, passing
the position the builder last saw as `expect`. If someone else moved it
meanwhile, the result is published but the channel stays where they put
it, and the person gets `failed` with `channel_moved`. A front end that
opens on a version gets the older behaviour: each result moves the
builder's own channel, `preview`, and the person decides (below).

**Framing.** Each direction is a CBOR sequence (RFC 8742): items back to
back, each a map inside the manifest's encoding subset (contract.md §2),
each at most 64 KiB encoded. A `say` holds at most 16 KiB of text; the
builder cuts longer words of the agent's into several. A reader ignores
keys it does not know, and an item none of whose keys it knows; so items
can be added without breaking an older reader. An event with more than one
key the reader knows is refused, and so is any item that breaks these
rules: the stream cannot refuse one item and go on, so the reader stops
there, and the conversation ends. `kuri_pub::chat` is this section in code.

Events (one key each):
- `{say: text}`: the agent's words to the person.
- `{step: text}`: what the builder is doing, for a progress line:
  `writing` (the agent), `building` (the recipe's build and then its test,
  in one sandbox run), `publishing`; or `unchanged`, when the agent changed
  nothing and there is no candidate to make. A reader shows a step it does
  not know as it is.
- `{candidate: {version, manifest: Digest, patch: Digest, channel: text,
  previous?: text, seq?: uint}}`: a candidate was published, and the builder
  moved `channel` to it, from `previous` (absent if the channel was new),
  leaving it at position `seq`. Taking the change back is `set_channel` to
  `previous` with `expect: seq`, which a move made since refuses.
- `{failed: text}`: the build or the test failed; the conversation goes on.

**One conversation, one growing patch.** The person may keep talking after
a candidate ("the button is too small"). Each further change is another
patch record and another candidate whose `base` is still the version the
conversation opened. Its diff holds every change so far, and its `intent`
every request so far, one item each (contract.md §2.1).

**When the stream ends.** Through a relay and a facade a broken stream
arrives as an ordinary end, so the builder cannot tell "the person is done"
from "the tab died", and treats both alike: it takes no more words, carries
each request it already received through, in order, to its candidate or
its failure, publishing each candidate and moving `preview` to it, and
closes the conversation. A conversation is not
resumed. A person who opens the page again finds the result where any
front end would: `preview`, and `versions` of the app.

## Candidates and the person's decision

- A candidate is an ordinary version: same kind and name, `origin` `patch`
  (contract.md §2.1), version `<base>+p<n>` with the first `n` not yet
  taken for that base. Versions stack as written: patching `1.0+p2` gives
  `1.0+p2+p1`. Should the result pass the 64 bytes a version may hold, the
  builder refuses the conversation at accept with `not_patchable`, saying
  why; there is no other rule.
- Publishing a candidate changes nothing anyone uses. The builder then
  moves one channel, `preview` by default, to it, and no other.
- **The person decides.** To keep a candidate, the front end moves the
  channel people use (`stable`) to it with `set_channel` on `pub`, passing
  `expect`. To drop it, it does nothing: the version and its patch stay in
  the depot, as every patch does, and `stable` stays where it was. Going
  back later is `set_channel` to an older version. This applies to a
  conversation opened on a version. One opened on a channel, as this
  repository's front end now opens it from its settings, has no such step:
  the result moves the channel the app follows, and Undo moves it back
  (Undo, below).
- Whatever serves an app (a page's web server, an installer) follows a
  channel, so `preview` can be looked at before `stable` moves.

### When the app is a web page

A candidate page is code a model wrote and no person has read, so it is
served as an untrusted page:
1. **`preview` is served from another origin** (another host name) than
   `stable`, so it shares no storage with the page in use and cannot read
   that page's key.
2. **The preview page pairs on its own, read-only**: the methods contract.md
   §3 lists as a read-only grant, and no access to the builder. (This needs
   the gateway's per-app grants, above.)
3. **Keeping a candidate, and the conversation, happen on the page in
   use**, never on the candidate.
4. **The page's Content Security Policy comes from the server, as a
   response header**, not from a `<meta>` inside the page, which is part of
   what the agent can change. The header limits `connect-src` to the
   home's relay. Once a candidate is kept it holds the page's key, and this
   header is what still stands between that key and anywhere else.

## Undo

A page whose pairing may not move channels takes a change back through the
builder: `undo`, a call on the app's builder name, with the move named whole,
`{kind, name, channel, from, to, expect}`: the channel moved from `to` to
`from`, which left it at `expect`. The builder moves it back only if

- that was its own last move of that channel, which it keeps on disk with
  the version it replaced and the position after (a page undoes after it
  has reloaded, and the builder may have restarted in between); and
- the channel still stands at `expect` (`set_channel` with `expect`), so a
  move made since, by anyone, is not undone.

It answers as `set_channel` does, and forgets the move: a move is undone
once. It never moves a channel to a version that was not on it just
before its own move, so `undo` gives a page no way to move a channel that
it could not already move by asking for a change.

`undo` is not held back by a conversation under way, as a second `chat` is
(`busy`). An Undo in the middle of one moves the channel back at once; the
conversation's next move then finds the channel no longer where it left
it, and is refused (`channel_moved`) rather than made over the Undo.

## The recipe

`kuri-pub.build`, at the root of a source tree, in TOML:

```toml
build = "bash app/build.sh"                  # run at the root of the tree
test = "cd app && flutter test --no-pub"     # the acceptance test; exit 0 passes
out = "app/build/web"                        # its files become the version's files
```

This repository's own, for its page.

Commands run in the confined work tree, offline, each given to `bash -c`:
the builder runs `build`, and `test` only if `build` succeeded, each on
lines of its own, as `(build) && (test)`. `out` is a relative path
inside the tree; every file under it becomes a manifest file at its path
below `out`.

The recipe is the base's: a change that touches `kuri-pub.build` fails, and
says so. The agent writes the tree the recipe is in, and could otherwise
make the test `true`; then a candidate that passed would have passed only
the agent's own test. A person changes the recipe in a base version.

A changed tree packs to at most 512 MiB, the most a version's source may
take when the builder fetches it.

## Faults of the builder

As in contract.md §4, a fault is Kuri Link's `App` with `<code>: <detail>`.
`bad_name` and `not_found` mean what they mean there, about the version the
conversation opens. Its own:
- `not_patchable`: the version's origin is neither `build` nor `patch`, or
  the next candidate's version would pass 64 bytes.
- `busy`: the builder holds one conversation at a time.
- From `undo`: `not_found`, the move named is not the builder's last move
  of that channel; and `channel_moved`, the channel moved since.
