# The depot contract

What a kuri-pub depot and its clients agree on: the values they exchange, the
manifest that describes a version, the methods of the Kuri Link app `pub`, and
the faults. The crate `kuri-pub` implements it; the server is `kuri-pub-depot`,
reached directly or through a `kuri-pub-facade`, which passes every request on
to it.

Both tables (methods, manifest keys) only grow once released. A reader of a
reply or a manifest ignores what it does not know; a depot keeps it.

[samples/pub/](../samples/pub/README.md) has the arguments and the replies of
every method below as bytes, and what a later depot may answer: a client in
another language is checked against them.

**Requests are checked, replies are read as written.** The depot enforces the
rules below on what it receives, and a client checks them when it builds a
request. In a reply, kinds, names, versions and channels are plain text and a
digest is read whatever its `alg`, so a client checks a value only when it is
about to use it. That is what makes loosening a rule an addition: a depot that
allows more still answers an older client, which reads the whole page and
skips what it cannot act on. Tightening a rule would break what is published.

**Arguments are a map, and a service refuses a field it does not know.** So do
the library, the drive, the assistant's app, the previewer and the builder. A
new field may be a guard, as `expect` is (§3), and a service that passed over
it would do just what the caller meant to prevent. What is refused has not
been done, so a client may ask again without the field. A method that has no
arguments, or can do without, takes an empty map or `null`.

## 1. Values shared by both tables

| Name | Encoding | Rule |
|---|---|---|
| `Digest` | map `{alg: text, hex: text}`, exactly these two keys | `alg` is `"sha256"` in the first release. Any other value is refused with `unsupported_alg`, not ignored. The second value is reserved for Fuchsia's Merkle root (§5). `hex` is lowercase, length fixed by `alg` (64). A malformed `hex` is `bad_name` in an argument and `bad_manifest` in a manifest. |
| kind | text | One segment `[a-z0-9][a-z0-9-]{0,63}`, optionally `.` and a second such segment (`app`, `mod.bg3`). Open: the depot never checks it against a list. |
| channel | text | One segment, as the first part of a kind. |
| name | text | 1–128 bytes, **segment rule** below. Unique within a kind, compared bytewise (NFC makes that what a person sees). |
| version | text | 1–64 bytes, segment rule. **Opaque**: the depot never orders versions. "Latest" is a channel, not a comparison. |
| time | uint | **Milliseconds** since the Unix epoch, UTC. |

A `uint` is a whole number of at most 64 bits. A client whose numbers are doubles, as a browser's are, holds one exactly up to 2^53: enough for any size, offset or time there is, and for a `seq`.

A key written `name?` is left out when there is nothing to say, and is not `null`. The one exception is `previous`, in the reply to `set_channel`: it is always there, and `null` for a channel that did not exist.

**Segment rule** (a name, a version, each segment of a path):
- non-empty and in Unicode NFC (not normalized for the caller; refused);
- no control character (`Cc`, which includes NUL);
- none of `/ \ : < > " | ? *`;
- does not end in `.` or a space (so not `.` or `..`);
- not a Windows device name, in any case, compared on the part before the first `.`: `CON PRN AUX NUL COM1–9 LPT1–9 COM¹ COM² COM³ LPT¹ LPT² LPT³ CONIN$ CONOUT$`.

Failures are `bad_name` for an argument and `bad_manifest` inside a manifest.

## 2. Manifest

A CBOR map with text keys. A reader ignores keys it does not know. The depot **keeps** them at every depth, so an older depot does not strip what a newer front end wrote.

| Key | Type | Required | Meaning |
|---|---|---|---|
| `format` | uint | yes | `1`. Raised only if a change cannot be expressed by adding a key; the depot refuses a format it does not know. |
| `kind` | text | yes | as §1 |
| `name` | text | yes | as §1 |
| `version` | text | yes | as §1 |
| `files` | array of `{path: text, digest: Digest, size: uint}` | yes, may be empty | `path`: relative, `/`-separated, each segment by the segment rule, ≤ 1024 bytes. Unique after lowercasing, and no path is a directory prefix of another after lowercasing (`a` with `A/b`). Lowercasing is Unicode's full mapping, an approximation of NTFS's own upcase table that differs on a few characters (`ß`/`ẞ`, final `ς`). May be empty. Empty with a non-empty `deps`, the manifest is a **list**, whatever its `kind`: `deliver` (§3) delivers the versions its `deps` name in its place. Empty with no `deps`, it delivers nothing. |
| `meta` | map text → text | no | Per-kind facts the depot does not interpret. Keys NFC. Open. |
| `target` | `{os: text, arch: text}` | no | Rust's `std::env::consts::{OS, ARCH}` spellings. Absent means any. |
| `deps` | array of `{kind, name, req: text}` | no | In a manifest with files, recorded only, and `req` is opaque. In a list (no files, some `deps`; see `files`), each `req` must be one published version of its `kind` and `name`, exactly, never a range: `deliver` (§3) reports `not_found` for a `req` that is not. |
| `origin` | map with `type: text` | no | Where the files came from: `"upload"`, `"build"` or `"patch"`, as §2.1 defines them (revision 2.3, proposed). `"source"` and `"upstream"` stay reserved; the depot refuses a type it does not know. |
| `created` | time | no | The publisher's claim. The depot's own time is `published` in the index. |

**Encoding subset.** Text map keys only; no floats, no tags, no indefinite lengths, no duplicate keys; simple values only `false`, `true` and `null`. Anything else is `bad_manifest`.

**Identity of a version.** `(kind, name, version)` names it. Its content is the manifest's digest, taken over the manifest re-encoded deterministically (RFC 8949 §4.2.1: shortest integers and lengths, map keys sorted bytewise by their encoding), unknown keys included. That canonical form is what the depot stores, as a blob like any other. A retry must resend **the same manifest**: a new `created` is a new manifest, and gets `conflict`.

**Limits.** The manifest as received and as encoded is ≤ 256 KiB, so it fits a Kuri Link frame (1 MiB) with the call envelope. It is also what bounds the number of files: an entry takes at least 103 bytes, so a manifest holds at most about 2,500 files, and about 2,000 with typical paths.

### 2.1 Origins: builds and patches (revision 2.3, proposed)

A version built at home records what it was built from, so that it can be
patched and rebuilt, and a patched version records the patch. Everything an
origin names, directly or through its patch record, is a blob in the same
store, and `publish` checks all of it as it checks files: present, or
`missing_blobs`. The depot does not read a source tree or a diff. It does
read a patch record, which is small, to check what it names (below).

| `type` | Further keys | Meaning |
|---|---|---|
| `"upload"` | — | Uploaded as is. The default when `origin` is absent. |
| `"build"` | `source: Digest` | The files were built from the source tree in blob `source`. |
| `"patch"` | `base: Digest`, `patch: Digest`, `source: Digest` | Built from `source`, which is the source of the version whose manifest digest is `base`, changed by the patch record in blob `patch`. |

- A version whose origin is `build` or `patch` can be patched; others
  cannot, since there is no source to change.
- For `patch`, `base` must be the manifest digest of a published version of
  the same `kind` and `name` whose own origin is `build` or `patch`;
  otherwise `publish` answers `bad_manifest`.
  So every patched version leads back, one `base` at a time, to a build.
- For `patch`, the depot decodes the patch record (at most 256 KiB, the
  manifest's encoding subset, in its canonical form, so that one record
  has one digest) and checks that its `format` is known, that
  its `base` equals the origin's `base`, and that the blobs it names
  (`diff`, and `test.log` when present) are in the store. A record that
  fails is `bad_manifest`; a missing blob is `missing_blobs`. So everything
  a published version leads to can be reached from the index, which is what
  a later collection (§5) walks.
- **A source tree** is a POSIX tar (ustar, uncompressed) of the tree,
  written so that the same tree always gives the same bytes, and so the
  same digest. Another implementation that follows this list gives the
  same bytes as `kuri_pub::tree`:
  - **Entries.** Every regular file and every directory under the root,
    empty directories included; not the root itself. A symbolic link,
    device or other special file in the tree is refused, never followed.
    At the root a recipe, `kuri-pub.build`, says how to build the tree
    (builder.md).
  - **Paths.** Relative to the root, `/` between segments, following the
    manifest's path rule; no two of them, files or directories, the same
    once lowercased. A directory's name is its path with a `/` after it.
  - **Order.** Bytewise order of paths, a directory's compared without
    its `/`, so a directory comes before what it holds.
  - **Name and prefix.** A name of at most 100 bytes goes whole in the
    name field, the prefix field empty. A longer one is split at the last
    `/` (for a directory, not its own) that leaves a non-empty prefix of
    at most 155 bytes and a name of at most 100; the `/` itself is in
    neither field. A name with no such split is refused when the tree is
    made, not encoded some other way.
  - **Header fields.** Text fields are padded with NUL to their width.
    Numeric fields are octal, zero-padded to their width less one byte,
    then a NUL: mode `0000755` for a directory and for a file any of whose
    execute bits is set, `0000644` for any other file; owner and group
    `0000000`; size in 11 digits, 0 for a directory; modification time
    `00000000000`; device major and minor `0000000`. Type `0` for a file,
    `5` for a directory. Link name, owner name and group name empty. Magic
    `ustar` and a NUL, version `00`. Every byte not named is zero.
  - **Checksum.** The sum of the header's 512 bytes, unsigned, taken with
    the checksum field as 8 spaces; written as 6 octal digits, a NUL and a
    space.
  - **Content.** A file's bytes follow its header, padded with zero bytes
    to a multiple of 512. The archive ends with two zero blocks of 512
    bytes, and nothing after them.

  The tree is read back only in this form: an archive that differs from
  it in any byte is refused, not repaired.
- **A patch record** is a CBOR map, encoded as a manifest is (§2, the
  encoding subset and the canonical form), stored as a blob:

  | Key | Type | Required | Meaning |
  |---|---|---|---|
  | `format` | uint | yes | `1`. |
  | `intent` | array of text, at least one | yes | What the person asked for, in their words, one item for each thing they said, in order, as whoever made the patch says. An agent's account is checked by nobody (builder.md), and is shown as the agent's. **Cumulative**: a record whose diff holds every change asked for so far holds every request so far, since the intent is what carries a patch to a new upstream when the diff no longer applies. |
  | `base` | Digest | yes | The manifest digest of the version it changes; the same as the origin's `base`. |
  | `diff` | Digest | yes | A blob holding a unified diff from the base's source tree to the new one, paths relative to the root (`a/` and `b/` prefixes). |
  | `test` | `{passed: bool, log?: Digest}` | yes | The recipe's acceptance test on the new tree; `log` is its output. |
  | `agent` | text | no | What wrote the diff, for people. |
  | `created` | time | no | When the patch was made. |

  A reader ignores keys it does not know. A patch record carries no
  signature, for the reason §5 gives for manifests.

## 3. Methods of app `pub`

Every caller reaching the depot has been admitted by the home's gateway. The depot makes one distinction among them: who may read a candidate (§3.1). A facade may stand between the gateway and the depot: it answers each method by asking the depot the same thing and returns the answer, faults included, so a client cannot tell the two apart, except as §4 says of `storage` and the `open` notes say of a broken stream. Read and write can be granted apart without changing this contract: Kuri Link's `AuthRequest` carries the method. A read-only grant is `kinds`, `list`, `versions`, `manifest`, `has`, `space`, `get`.

### `call`

| Method | Args | Returns | Faults |
|---|---|---|---|
| `kinds` | `{}` | `[{kind, names: uint}]`, bytewise order | — |
| `list` | `{kind, after?: name, limit?: uint}` | `{items: [{name, versions: uint, channels: {channel → {version, seq}}}], next?: name}`, bytewise order | `bad_name` |
| `versions` | `{kind, name, after?: version, limit?: uint}` | `{items: [{version, manifest: Digest, published: time, held_for?: person}], next?: version}`, publish order; `held_for` on a candidate alone (§3.1) | `bad_name`, `not_found` |
| `manifest` | `{kind, name, version}` **or** `{kind, name, channel}` | `{version, digest: Digest, manifest, seq?: uint}`; `seq` present when asked by channel | `bad_name`, `not_found` |
| `has` | `{digests: [Digest]}` (≤ 1024) | `[bool]`, same order | `unsupported_alg`, `too_large` |
| `space` | `{}` | `{blobs: uint, disk?: {total: uint, free: uint}}`, bytes | — |
| `publish` | `{manifest}` | `{digest: Digest, created: bool}` | `bad_manifest`, `missing_blobs`, `conflict`, `too_large`, `unsupported_alg`, `digest_mismatch` |
| `offer` | `{manifest, person: text, told?: Told}` | as `publish` | as `publish`, `bad_name` (person), `read_only` |
| `told` | `{kind, name, version}` | `{told?: Told}`, a `Told` being `{text, at: time, cut?: bool}`, `text` at most 32 KiB (§3.1) | `bad_name`, `not_found`, `read_only` |
| `forget` | `{person, number: uint}` | null; drops what is held for that person (§3.1) | `bad_name` (person), `read_only` |
| `set_channel` | `{kind, name, channel, version, expect?: uint}` | `{previous: version or null, seq: uint}` | `bad_name`, `not_found` (version), `channel_moved`, `read_only` |
| `deliver` | `{manifests: [Digest] (1 to 1024), layout?: "tree" or "flat"}` | `{items: [{kind, name, version, manifest: Digest, dir: text, files: uint, copied: uint, bytes: uint}]}`, in the order reached | `bad_name`, `not_found`, `conflict`, `too_large`, `digest_mismatch`, `no_share` |

- The Faults column leaves out what any method may answer, an `open` too: what §4 says of arguments that cannot be read, and `storage`.
- In the Returns column, `kind`, `name`, `version` and `channel` are text read as written, and a `Digest` is read whatever its `alg` (see the top of this document).
- `after` is a cursor: the `next` of the previous page, passed back as given. The depot compares it bytewise and checks no rule on it.
- `limit` defaults to 100 and is capped at 1000. Paging is by the last key seen, so a list does not shift under concurrent publishes.
- `publish` checks that every file's blob is present **and** has the size the manifest claims. The same canonical digest as the stored version succeeds with `created: false`. A different one is `conflict`, whose detail names the stored digest (`conflict: stored sha256:<hex>`). A version is never deleted or replaced; a candidate, which is not everyone's yet, goes with its person (§3.1).
- `missing_blobs` is a fallback. A client calls `has` first and uploads what is missing. The fault's detail is for people.
- `space` is for whoever is about to upload, and for a page that shows how full the depot is. `blobs` is what the blobs in the store hold, manifests and candidates included. `disk` is the disk the store is on: how large it is, and what the depot can still write to it, without what the system keeps for its administrator. It is absent where the disk does not say. None of the room is kept for whoever asked: others may write to the disk too. A client adds up what `has` reports missing and does not begin if that is more than `free`; it uploads as before if it is told `no such method` or is not let in, as by a home from before `space`. The first answer after a start may take a while, since the depot then counts what it holds.
- `seq` starts at 1 for each channel and grows by one on every move, a rollback included. A client refuses a reply whose `seq` is below one it has seen for that channel.
- `deliver` copies published versions out of the store into the depot's **share**, a directory other machines on the network read directly (a NAS's SMB share that a PC's mod manager points at). It is how a browser, which reaches home only through the relay, gets large files onto a PC: it sends only *what* to deliver.
  - Each digest names a published manifest, as `versions` or `manifest` reported it. A manifest with no files and some `deps` is a **list**: its members are delivered in its place, each `dep` naming a version of its `kind` and `name` exactly by `req`. A list may name lists; each manifest is delivered once; at most 1024 manifests in all (`too_large`). A non-list manifest's `deps` are not followed.
  - `layout` `tree` (the default) puts a version's paths under `<kind>/<name>/<version>/`; `flat` puts them straight under `<kind>/`, for a program that only reads the top of its folder (MO2's download directory, a game's mod folder). Every part is a checked name, so the path is valid on Windows and stays inside the share.
  - Everything is checked before anything is written: the manifests, that no two files land on one path, that the share holds nothing else where a file goes (`conflict`, naming the place), and that the store has every blob. Each file is then copied to a temporary file inside the share while hashed, checked, `fsync`ed and linked into place, which never replaces anything. A file already there with the same content is left alone and not counted in `copied`, so delivering again is harmless and finishes an interrupted delivery. A delivery as a whole is not atomic: one that fails partway keeps the files placed so far.
  - No symbolic link inside the share is followed. A depot started without a share answers `no_share`.
- `expect` is the `seq` the caller last saw, `0` for "the channel does not exist yet". When given and different from the channel's current `seq`, the move is refused with `channel_moved`. Rolling back is `set_channel` to an older version.

### `open`

| Method | Args | Stream | Faults at accept |
|---|---|---|---|
| `get` | `{digest, offset?: uint}` | Server → client: the blob's bytes from `offset` to the end, then end-of-stream. Client → server: nothing. | `not_found`, `bad_range` (offset > size), `unsupported_alg` |
| `put` | `{digest, size}` | Client → server: exactly `size` bytes, then end-of-stream. Server → client: one CBOR result, `{stored: bool}` or `{error: {code, detail}}`, then end-of-stream. | `unsupported_alg`, `too_large` |

- `get` resumes by asking again with a later `offset`. The client checks the digest over the whole file it assembled. The server reads in fixed chunks.
- `put` streams into a temporary file in the store's own directory while hashing, with a fixed 64 KiB buffer. On end-of-stream it checks size and digest, `fsync`s the file, renames it into place, and `fsync`s the directory. On a mismatch the temporary file is removed and the result is `digest_mismatch` or `size_mismatch`. A blob already present is answered `{stored: false}` at once and the server stops reading; a client reads the result before treating a write error as the outcome. A dropped `put` leaves no partial blob. Resuming a `put` is not supported yet.
- Size cap per blob: a depot setting, default 64 GiB (`too_large`).
- Through a facade, a stream that fails on one side ends early on the other instead of failing. A `put` then fails its size or digest check at the depot. A `get` reply carries no length, and a stream cut short ends as any other does, so its client learns that it is short in one of two ways only: it holds fewer bytes than the `size` its manifest lists for the file, or, where it knows no size, the digest over what came does not match. It then asks again with `offset` where it stopped; an answer with no bytes at all says the file it holds is whole, and wrong.

### 3.1 Candidates (revision 2.4, proposed)

A **candidate** is a version made for one person, who asked for a change. It is recorded with `offer`, and it is held: only that person and the home's owners may read it, until an owner keeps it. The home's builder reads every candidate, since it makes them, and so does its previewer, which shows each to its person and the owners (preview.md).

- **Who asks** is what the gateway's claims say (setup.md, "The household"): `person`, and `owner` with `household` for an owner; `service` for the builder and the previewer. A claim that is missing is read as the narrowest it could be. Nothing in the arguments says who asks.
- **To anyone else a candidate does not exist.** `kinds`, `list` and `versions` leave it out, counts included. `manifest`, `get`, and `versions` paging after it answer `not_found`, in the words they use for what was never published. `has` answers `false`.
- **What is held** is the manifest and every blob that candidates alone lead to: files, source, patch record, diff and log. A blob that a version everyone may read leads to as well, of whatever name, is everyone's. A blob put but not yet offered is not held: whoever knows its digest can read it, and only the one who put it does.
- **Keeping it** is pointing a channel at it with `set_channel`, which for a candidate is an owner's alone, from a device whose role is `app` or `setup` (`read_only` to the person it is for, to the builder, and to an owner's `page`: a change may have written that). From then on it is a version like any other, and stays one if the channel moves back. So a channel never points at a candidate.
- **`offer`** is the builder's alone (`read_only` to anyone else). Its `person` is a name as the gateway has it, 1 to 64 of `a-z`, `0-9` and `-` (`bad_name`). It checks what `publish` checks, and that the manifest's origin is a `patch` (`bad_manifest`): what a home makes says so, and once an owner keeps it, it cannot pass for a version from upstream. The patch's `base` must be a version everyone may read or a candidate of the same person, since a patched version carries its base's source. The same manifest for the same person again answers `created: false`; any other use of a version already taken is `conflict`. A depot from before candidates has no `offer`, so it never takes one for a version everyone may read.
- **What its person said** (`told`; revision 2.5, proposed) is what they had told their assistant when the change was handed in, as the builder learned it from the bridge they speak through (builder.md, "What the person said", which says what that is worth). `offer` brings it, and a text over 32 KiB is `too_large`. The method `told` gives it to an owner on a device whose role is `app` or `setup`, and to nobody else (`read_only`, whether the version exists or not): it was said to an assistant, and to no one in the home. It is dropped when the candidate is kept, and is then in no file of the depot's; a copy made of them before still has it. It is absent where it was never known. A reader who gets no `told` says that it is not known, and does not show the patch record's `intent` in its place.
- `publish` refuses a version that a candidate has (`conflict`), and a patch whose `base` is a candidate (`bad_manifest`).
- `deliver` refuses a candidate, whoever asks (`not_found`): the share is read by everyone who reaches it.
- **When its person no longer has pub** (`forget`; revision 2.6, proposed) their candidates go. Setup asks this, and nobody else may (`read_only`); setup.md, "The household", says when, and what `number` is.
  - The candidates held for that person are versions no longer, all in one step, and what was told for each goes with them. A candidate an owner had kept is everyone's, and stays.
  - Every blob that only these led to is taken off the disk: files, source, patch record, diff and log. One that another version leads to, or another person's candidate, stays. If that fails partway, `forget` answers `storage`, what is left is still held, and asking again finishes it.
  - A number answered for that person, or an earlier one, is answered again and takes nothing: they may have been given pub back since, and have asked for another change. The number of a version that went may be given again. So the person's name and the number asked with stay in the depot's index, and nothing else of them does.
  - A blob that someone put and has not yet named in a version may go too, if it is one of these. `publish` or `offer` then says `missing_blobs`, and the client puts it again.
  - Setup asks the builder first, and the depot once it has answered. What the builder had under way for that person is then in the depot, and goes with the rest, or never comes.

**Through a facade.** The depot does not see the gateway's claims, so the facade passes them on: it asks for each method as `on_behalf`, `{claims, method, args}`, by `call` or `open` as the method itself is asked. The depot believes the claims only from the peer it paired as the service `facade`. From any other peer it answers the method as for someone unknown, who reads no candidate. A facade does not answer `on_behalf` itself. Where the depot has no such method, being older, the facade asks for the method alone. These three are arguments like any others, so a facade that says more is refused by a depot that does not know it.

## 4. Faults

Kuri Link gives an application one fault, `App`, with a text message. kuri-pub's message is always `<code>: <detail>`. `code` comes from the list below, is snake_case and stable; `detail` is for people. The contract crate exports the codes as an enum with an `Unknown(String)` arm and a parser.

**Arguments a service cannot read** are a mistake of the client's, and asking the same again does not help: a field is missing, is of another type, or is one the service does not know. There are two answers to them:

- `bad_name`, from the depot, the assistant's app, the previewer, the builder, setup and the program that runs services where the files are. The depot's `publish` and `offer` say `bad_manifest` instead, and any of its methods `unsupported_alg` where a digest has another `alg` (§1).
- Kuri Link's own fault `bad_request`, from the library and the drive, and from the depot to `on_behalf`. Its message is for people as it stands, with no code of ours in it.

`bad_name`, `bad_manifest`, `bad_range`, `not_found`, `conflict`, `missing_blobs`, `digest_mismatch`, `size_mismatch`, `channel_moved`, `too_large`, `unsupported_alg`, `storage`, `no_share`.

The builder's apps (`pub-build:KIND:NAME`, one per app) have codes of their own, `not_patchable` and `busy`, and answer `no_person`; builder.md says what they mean. The library's and the drive's apps (`pub-library`, `pub-drive`) add `no_person`, and they and the depot (§3.1) `read_only`; both add `not_apart` and `not_ready` too; library.md and drive.md say what they mean there. The builder's and the previewer's (`pub-preview`) answer `read_only` to whoever asks them to `forget` and is not setup. The assistant's app (`pub-tinker`) adds `not_linked` and `no_conversation`; tinker.md says what they mean. Setup's app (`pub-setup`) adds `not_owner`, `unanswered`, `gateway` and `not_started`, and passes on the household's own `name_used`, `no_change`, `last_owner`, `minor_owner` and `minor_agent`; setup.md says what they mean. The crate's enum has them all, so one parser reads every app's faults.

`storage` says that the depot could not read or write its own disk. A facade answers it too while it cannot reach its depot, or when the depot turns the facade away: for the client, the depot's storage is out of reach.

## 5. Not in this contract

- **Signatures.** When they come, they sign index entries `(kind, name, version) → digest` and channel pointers with their `seq`, as TUF's targets metadata does. A manifest never carries its own signature, since its digest would have to cover itself.
- **A second `alg`.** Reserved for Fuchsia's Merkle root: an SHA-256 tree over 8 KiB chunks. It lets `get` verify each chunk as it arrives, and lets the depot appear as a package repository to a Fuchsia resolver.
- **An inbox**: not decided. **Patch stacks across a new upstream** (`origin` type `upstream`): not decided; §2.1 covers one patch on a build.
- **Delivering to this device** (the bytes over `get` into the browser's machine, for small files and away from home): `get` already serves it; a resumable download helper is a client matter.
- **Delete / garbage collection**: nothing is removed yet.

## 6. Store layout (not part of the wire)

```
store/blobs/sha256/ab/abcdef…     content, read-only once renamed
store/tmp/                         put in progress; emptied at start
store/index/log                    append-only: length-prefixed CBOR records with a checksum, fsynced per append
store/index/snapshot               the compacted log; written to a temporary file, synced, renamed
```

On start the depot loads the snapshot, replays the log, and cuts off a torn last record. All of this is pure Rust; there is no C to cross-compile for armv7.
