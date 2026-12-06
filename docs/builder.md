# The builder (proposed)

The builder changes a version at a person's request and rebuilds it. The
person talks to it from a front end, in their own words; an agent on the
build machine writes the change, builds and tests it, and publishes the
result as a candidate. The person looks at the candidate and decides whether
it stays. Nothing here is released; it is the shape proposed for the
contract's revision 2.3 (contract.md §2.1).

## Where it runs

On a machine at home that has the agent installed and the toolchains of the
app it changes: not on the storage host and not on a facade, which keep no
work trees. Which machine, and which agent, is configuration.

The builder is a back end behind the home's gateway, like a depot or a
facade, under its own Kuri Link app name, `pub-build`, so that the gateway
can let a device browse without letting it ask for changes. For the depot it
is an ordinary client of `pub`: it reads the base version's source with
`get` and publishes the candidate with `put` and `publish`.

**The agent is confined.** A request from a front end ends up as text an
agent acts on, so whoever holds a key the gateway admits to `pub-build` can
make the agent run commands. The builder therefore gives the agent a fresh
work tree holding only the base version's source, and nothing else of the
machine: no credentials, no other files, no network except what the agent
needs to reach its model. The recipe's build and test run in the same
confinement.

## The conversation

`open chat`

| Args | Client → server | Server → client |
|---|---|---|
| `{kind, name, version}` | CBOR messages `{say: text}` | CBOR events, below, then end-of-stream when the client ends its side |

Faults at accept: `bad_name`, `not_found`, `not_patchable` (the version's
origin is not `build` or `patch`), `busy` (the builder takes one
conversation at a time).

Events:
- `{say: text}`: the agent's words to the person.
- `{step: text}`: what the builder is doing (`writing`, `building`,
  `testing`, `publishing`), for a progress line.
- `{candidate: {version, manifest: Digest, patch: Digest, channel: text}}`:
  a candidate was published and the builder moved `channel` to it.
- `{failed: text}`: the build or the test failed; the conversation goes on.

The person may keep talking after a candidate ("the button is too small"):
each further change is another patch record and another candidate, whose
`base` is still the version the conversation opened, so one candidate holds
everything asked for so far.

## Candidates and the person's decision

- A candidate is an ordinary version: same kind and name, version
  `<base>+p<n>` with the first `n` not yet taken, `origin` `patch`
  (contract.md §2.1). Publishing it changes nothing anyone uses.
- The builder then moves one channel, `preview` by default, to it. That is
  the only channel it moves.
- **The person decides.** To keep a candidate, the front end moves the
  channel people use (`stable`) to it with `set_channel` on `pub`, passing
  `expect`. To drop it, it does nothing: the version and its patch stay in
  the depot, as every patch does, and `stable` stays where it was. Going
  back later is `set_channel` to an older version.
- Whatever serves an app (a page's web server, an installer) follows a
  channel, so `preview` can be looked at before `stable` moves.

## The recipe

`kuri-pub.build`, at the root of a source tree, in TOML:

```toml
build = "flutter build web --release"   # run at the root of the tree
test = "flutter test"                   # the acceptance test; exit 0 passes
out = "build/web"                       # its files become the version's files
```

Commands run in the confined work tree. `out` is a relative path inside the
tree; every file under it becomes a manifest file at its path below `out`.
