# The builder (proposed)

A person asks for a change to an app in their own words. An agent that acts for them writes it: the home's assistant, Tinker, which is a program of its own and no part of this repository. The builder is what stands between that agent and pub. It takes a changed source tree, builds and tests it offline, searches it for secrets, and offers what comes of it as a candidate. The person looks at the candidate, and an owner decides whether it stays.

**The builder runs no model.** It holds no login of a model's, keeps no conversation, and never sees the agent's files, tokens or network. The agent never sees the builder's machine: all that passes between them is a source tree, and words about how its build went. Nothing here is released; it is the shape proposed beside revision 2.4 of the contract.

## Who does what

| | The agent | The builder | An owner |
|---|---|---|---|
| Talks with the person | yes | no | |
| Writes the change | yes, where it runs | no | |
| Builds and tests it | no | yes, offline | |
| Searches for secrets | before it shows or sends anything | before it keeps anything | |
| Offers a candidate | no | yes | |
| Makes it the version in use, or takes it back | never | never | yes |

The agent has no method of `pub` at all. The builder has `put` and `offer` and, of the methods that change anything, no other: `access.rs` gives it neither `publish` nor `set_channel`.

## Where it runs, and who holds which key

On a machine that has the toolchains of the app it changes and can run the sandbox: not on the storage host and not on a facade, which keep no work trees. Which machine is configuration.

**Not where the agent can reach its keys.** What an owner decides is worth nothing if an agent can take the builder's key and offer in its name, or a key that publishes. Two programs of one user can read each other's files, so the builder runs as a user of its own, whose `state` nobody else may enter. Three things follow:
- **The agent's user must not be able to become another.** One that may use `sudo`, or that is in a group like `docker`, reads every file of the machine, and then the builder's own user keeps nothing from it. So where both are on one machine the agent has a user of its own too, with none of that.
- **The search for secrets needs the agent's user**, since only that one can read the logins it looks for. Where both are on one machine, the builder may run that one program as that user, and nothing else, and what it is shown that user may read and not write.
- **No key that may `publish`, `put` or `set_channel` is kept** on the machine the agent runs on, unless the agent's user cannot read it.

The builder is two Kuri Link nodes in one process, with two keys:
- **Its back end**, behind the home's gateway, serves one Kuri Link app for each app it may change, `pub-build:KIND:NAME` (below). The gateway pairs it as a back end (`pair back-end`), as it does a depot or a facade.
- **Its client**, a second node that is not behind the gateway, calls `pub` through it, paired as the service `builder`. A node behind a gateway puts a short idle timeout on every connection it makes, which a facade already had to avoid in the same way.

**The agent has a pairing of its own**, as an agent that acts for one person: the gateway then claims `{"agent": NAME, "for": PERSON, "role": "agent"}` of each of its requests, and no `person`. A person has one such pairing for each app their agent may change, or one that names several. It allows the builder's three methods and nothing else.

**Whom a candidate is for is what the pairing says, never an argument.** So one person's agent cannot hand a tree in for another, whatever it is told to do. A person's own devices are not taken for an agent: they hand in no tree.

**An agent changes the apps it was paired for and no other.** The builder serves each app in its configuration's `apps` under a name of that app's own (`kuri_pub::build::app_for`; neither a kind nor a name holds `:`) and answers there only about that app, and the gateway refuses an agent every name it was not paired for. An app whose name holds whitespace, or would make that name longer than Kuri Link's 200 bytes, cannot be served.

## The methods

On `pub-build:KIND:NAME`. `kuri_pub::build` is this section in code.

| Method | Args | What it does |
|---|---|---|
| `call base` | `{version?}` | `{version, manifest: Digest, source: Digest}`: what the version was built from. Without `version`, the version in use: the one the configured channel, `stable`, points at |
| `open source` | `{version?}` | server → client: that version's source tree, packed (contract.md §2.1). The client checks it against `source`, since a stream that broke ends as a whole one does |
| `open make` | `{base: version, asked: [text], agent?: text, tree: Digest, size: uint}` | client → server: the changed tree, packed, `size` bytes that hash to `tree`. Server → client: events, below |
| `call forget` | `{person, number: uint}` | setup's, and no agent's (setup.md): nothing comes of a tree still being worked on for that person. Answered once nothing more of theirs can reach the depot: an offer already under way is made first |

`version` may name a candidate only if it was made for the person the agent acts for. Anyone else's is `not_found`, as one that does not exist is.

`asked` is what the agent says the person asked for: everything that the tree holds, in their words and in order, up to 256 requests. **Nobody checks it against what the person said.** What an agent reads can talk it into another change than the one it was asked for, and then into other words for it. So whoever shows `asked` to someone who decides says that it is the agent's account, and shows beside it what the person said ("What the person said"). When a person goes on after a candidate ("the button is too small"), the agent either changes the same tree again, and names both requests, or fetches the candidate and starts from that. Either way the patch record (contract.md §2.1) says what the whole difference from its base is for.

**Events** are a CBOR sequence (RFC 8742): items back to back, each a map of one key inside the manifest's encoding subset (contract.md §2), at most 64 KiB encoded. A reader passes over an item whose key it does not know.
- `{step: text}`: what is being done: `waiting` for the tree before it, `checking`, `building` (the recipe's build and then its test, in one sandbox run), `offering`. The step under way is said again every 15 seconds, so a long build is not taken for a connection that broke.
- `{made: {version, manifest: Digest}}`: the candidate is in the depot.
- `{unchanged: true}`: the tree is the base's own source.
- `{failed: text}`: why nothing came of it, at most 16 KiB: the end of a failed build's output, what the tree may not hold, or a secret found, by its name and place and never its value.

The last event is one of the last three. A stream that ends without one broke.

**A tree handed in is worked through to its end** whether or not the agent stays to hear of it, so a broken connection does not throw a long build away; the candidate is then found in `versions`. The builder builds one tree at a time, in the order they came, and works on one tree of each person's at a time (`busy`). It keeps nothing between requests: a tree is unpacked in a directory of its own, which is removed when its work ends, and whatever a stopped builder left there is removed when it starts.

### The agent's two commands

`kuri-pub-tree`, in the client crate, is these methods as an agent runs them in its sandbox:

```text
kuri-pub-tree PAIRING pair
kuri-pub-tree PAIRING fetch KIND/NAME DIR [VERSION]
kuri-pub-tree PAIRING make KIND/NAME DIR [--agent NAME] --asked TEXT...
```

PAIRING is the directory that holds the agent's pairing: a path, never the key itself, so the key is in no command line and no log of one. Whoever runs the agent runs `pair` once, outside the sandbox, with the gateway's ticket in PAIRING as `home.ticket`. After that nothing writes there, and the sandbox may have it read only. `fetch` notes the base beside the tree, in `DIR.base`, and `make` reads it there; a `.git` in the tree is left out. `make` ends with `candidate VERSION DIGEST` and exits 0, or says why there is none and exits 1.

`tinker/SOUL.md` is what the assistant is told about this app, those commands included.

The agent can read its pairing, and text it reads may talk it into using it otherwise. What it could do then is what the pairing allows: read the source of the versions its person may read, and offer them candidates.

## Candidates and the decision

- A candidate is held for its person (contract.md §3.1): they and the owners can read it, and no one else, until an owner points a channel at it.
- Its `origin` is `patch` (contract.md §2.1), and its version `<base>+p<n>` with the first `n` not yet taken for that base, whoever the others are for. Versions stack as written: patching `1.0+p2` gives `1.0+p2+p1`. Should the result pass the 64 bytes a version may hold, `make` is refused with `not_patchable`, saying why.
- **The builder moves no channel**, so there is no channel of candidates to follow. Whoever shows a person their candidate names the exact version.
- **An owner keeps it** by pointing `stable` at it with `set_channel`, passing `expect`, from the setup page or the native app. From then on it is everyone's. Dropping it is doing nothing: it stays held. Going back later is `set_channel` to an older version.

### When the app is a web page

A candidate page is code a model wrote and no person has read, so it is served as an untrusted page:
1. **It is served from another origin** (another host name) than `stable`, so it shares no storage with the page in use and cannot read that page's key.
2. **It is shown to its person and the owners only.** A web server that follows channels cannot do this, since it does not know who asks, and no channel points at a candidate. The previewer does it, by a link the person's own device asks for (preview.md).
3. **The preview pairs on its own, read-only**: the methods contract.md §3 lists as a read-only grant, and no access to the builder.
4. **Keeping a candidate happens on the setup page or in the native app**, never on the candidate or on the page it would replace.
5. **The page's Content Security Policy comes from the server, as a response header**, not from a `<meta>` inside the page, which is part of what the agent can change. The header limits `connect-src` to the home's relay. Once a candidate is kept it holds the page's key, and this header is what still stands between that key and anywhere else.

## What the person said

`asked` is the agent's own account, so it proves nothing about itself. The person's own words are where they said them: on their way to the assistant they pass the bridge (tinker.md, "What the bridge remembers"), which remembers them. When a change is handed in, the builder asks the bridge `told`: what this person said to the agent that hands it in, and that it is at work on now. The words go to the depot with the candidate (contract.md §3.1), and the setup page shows them to the owner who decides, above the agent's account.

- **They show an account that was bent, and not one that was forged.** What an agent read can have talked it into another change and into other words for it; that changes nothing of what the bridge remembers. But the bridge and the model are one user (tinker.md, "Running it"), so a model that set out to could speak in the bridge's place. And which message is at work, the assistant's program says: it can name another that the same person said and that was not finished. An owner decides by the diff and the candidate, with these words beside them.
- **It is one message, the one the assistant works on.** A change that holds several requests has the others in `asked` alone, and in the conversation.
- **They can be missing**, and an owner is told so: when there is no bridge, when the person has no assistant there, when they said it in another place than the bridge or before it started, when the assistant began by itself, and when the change came from another agent of theirs: which one hands it in is what the gateway says, by the name it is paired under. The change is made all the same, since whoever decides sees the diff and the candidate too.
- **They are the person's, said to their assistant and to no one else.** So they are searched for secrets as the tree is, are kept beside the candidate and not in the patch record, which everyone may read once a candidate is kept, and are dropped when it is, from the depot's disk as well.

The builder's pairing needs `pub-tinker/told` for it, beside `pub`.

## How a tree becomes a candidate

In this order, which is what keeps the machine's files and the agent's secrets out of it (`kuri_pub_build::job`):

1. **The tree is unpacked where nothing runs.** The archive is read only in the contract's one form, which has no links, no special files and no path that leaves the tree. Its bytes, as they came, are the candidate's source.
2. **The recipe is the base's.** A tree that changes `kuri-pub.build` is refused. The agent writes the tree the recipe is in, and could otherwise make the test `true`; then a candidate that passed would have passed only the agent's own test. A person changes the recipe in a base version. **The tests themselves are in the tree**, and the agent can take one out or make it weaker, as whoever changes a program sometimes must. `passed` says that the base's command found nothing wrong with this tree and its tests, and the diff says what became of them.
3. **The tree, what was asked and what its person said are searched for secrets**, before anything is run or kept.
4. **It is unpacked again and built there**, offline and confined, and then tested. What the build writes never reaches the source.
5. **The build's log and its output are searched**, once every process of the sandbox has exited. Nothing in the tree runs while it is read: a process still running could swap a directory for a link to the machine's own files.
6. **The files under the recipe's `out` become the candidate's**, no link followed, at most 1 GiB in all.

### The search for secrets

The agent has its person's secrets to hand, a login or a token. One copy, from text that talked it into it or a mistake of the model's, would put one into the source, the diff, the log, or files that a web server gives to browsers. The builder does not know those secrets, and must not. So the search is a program that whoever runs the agent provides, named by `[check]` in the configuration: `PROGRAM ACCOUNT PATH...`, which exits 0 when it found nothing, 1 when it found something, naming each find on a line, and any other way when it could not look. It has the builder's environment, which is where it is told what else it must know, such as where the agent keeps its keys. ACCOUNT is the one in which that person's agent runs, which `[check.accounts]` names for each person: the household and the machine need not call them the same, and a search in another's account would find nothing and say so. A search not made stops the candidate, as a find does, and none is made for a person who is not named there. A builder with no `[check]` does not start.

It finds a secret copied as it is, in the forms the program knows. It does not find one that was meant to be hidden. What stands in the way of that is that the build has no network, and that a candidate is shown only to its person and the owners.

### The sandbox

`tools/build-sandbox.sh` runs a build with no network, none of the machine's files, and no account of its own beyond the tree's. The dependencies come from caches prepared beforehand: `prepare` builds a tree once with the network on and keeps what it fetched and compiled; `build` runs a tree with no network on top of it, every kept layer read-only under a throwaway one. A build that needs something the caches lack fails, and says what was missing; it does not fetch it.

`prepare` runs only on a tree a person has reviewed, a published base version, never on a candidate: it is the one place a tree's own code runs with the network on, and what it keeps is under every later build. When a candidate needs a dependency the caches lack, a person decides whether the app should have it, adds it to the base, and prepares from that. The builder only ever calls `build`.

Nothing of the agent's is in it: not its home, its token, or its way out.

## The recipe

`kuri-pub.build`, at the root of a source tree, in TOML:

```toml
build = "bash app/build.sh"                  # run at the root of the tree
test = "cd app && flutter test --no-pub"     # the acceptance test; exit 0 passes
out = "app/build/web"                        # its files become the version's files
```

That is the Kuri app's in short; its own, which also runs the tests of the packages it is made of, is at the root of [its repository](https://github.com/kuriyen/kuri-app).

Commands run at the root of the tree, offline, each given to `bash -c`: the builder runs `build`, and `test` only if `build` succeeded, each on lines of its own, as `(build) && (test)`. `out` is a relative path inside the tree; every file under it becomes a manifest file at its path below `out`.

A changed tree packs to at most 512 MiB, the most a version's source may take when the builder fetches it.

## Faults of the builder

As in contract.md §4, a fault is Kuri Link's `App` with `<code>: <detail>`. `bad_name`, `not_found`, `too_large` and `storage` mean what they mean there. Its own:
- `not_patchable`: the version's origin is neither `build` nor `patch`, or the next candidate's version would pass 64 bytes.
- `busy`: a tree of the same person's is being worked on.
- `no_person`: the caller is not an agent that acts for someone.

All of them are said before the tree is sent. After that, what went wrong is an event.
