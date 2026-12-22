# Samples

What this repository's services are asked and what they answer: one value a
file, as its bytes are on the wire. They are for whoever writes a client in
another language. Copy the folder, and let your tests read every answer in it
and make every question. With it and the documents below you need none of the
Rust code.

| Folder and Kuri Link app | What it is | What the values mean |
|---|---|---|
| [`pub`](pub) | the depot: versions, channels, files | [contract.md](../docs/contract.md) |
| [`pub-library`](pub-library) | books | [library.md](../docs/library.md) |
| [`pub-drive`](pub-drive) | the home's files | [drive.md](../docs/drive.md) |
| [`pub-tinker`](pub-tinker) | the conversation with the assistant | [tinker.md](../docs/tinker.md) |
| [`pub-preview`](pub-preview) | a candidate, shown to its person | [preview.md](../docs/preview.md) |
| [`pub-setup`](pub-setup) | who lives in the home, and what each may use | [setup.md](../docs/setup.md) |

`pub-build`, which asks for a change to an app, and `pub-files`, which runs the
services where the files are, have no samples: no page speaks them.

## The files

A method is written without its app's name. `CASE` names one of several
samples of the same thing; the plain one has none.

| File | Holds |
|---|---|
| `METHOD.args.cbor`, `METHOD.args.CASE.cbor` | the arguments of a call, or of an open |
| `METHOD.reply.cbor`, `METHOD.reply.CASE.cbor` | the answer to a call. Of a method that takes a stream, a `put`: the one value that ends it |
| `METHOD.stream.bin` | all the bytes of a stream, as they are |
| `METHOD.event.KIND.cbor`, `METHOD.event.KIND.CASE.cbor` | one item of a stream of events |
| `faults.cbor` | a list of every error the app answers with |
| `later.….cbor` | what a newer service may answer: see "The rule" |

The arguments, a reply and an error are what stands inside Kuri Link's own
frames, as `args`, `ok` and `err`: the frames are
[Kuri Link's](https://github.com/kuriyen/kuri-link) contract and are not here.
Arguments that ask for nothing are an empty map, and `null` does as well.

**Compare values, not bytes.** The order of a map's keys is not part of the
contract. A field that is not there is part of it: an optional one is left
out, not written as `null`. The one exception is `previous` in the reply of
`pub`'s `set_channel`, which is always there and may be `null`.

**Numbers** are whole, and some are past 32 bits: sizes, ids and offsets. A
language whose numbers are doubles holds them exactly up to 2^53, which is
enough for a size or a time.

**Names** are UTF-8, and their limits are in bytes: the longest name in a
sample has 128 bytes and 44 characters. What the services make up themselves,
a digest apart, is not to be taken apart: a `tag`, a `next`, a trash name, an
id.

**Errors.** Each in `faults.cbor` is a map `{code, message}`, Kuri Link's own.
Under the code `app` the message is this repository's, `CODE: DETAIL`
(contract.md, §4): split it at the first `: `, act on the code, and show the
detail to people. Under any other code the message is for people as it stands.
The details in the samples are examples: another release may word them anew.
The last one is Kuri Link's `no_such_method`, which every service answers to a
method it does not have. Kuri Link's codes that no service of ours gives, as a
gateway's `denied`, are in its own documents.

**No stream here begins with a head.** When an open is accepted, the bytes
follow at once, with nothing before them that says how many come. The note in
each folder says how its streams end, and how to tell an end from a break.

## The rule

**The answering side only ever adds.** A service may come to answer with a
field more, a kind of event more, an error code more, or a new word where
there is one of a few. It takes nothing away, and gives no field another type
or meaning. So a client passes over a field and an event it does not know,
treats a code it does not know as a failure like any other, and reads a word
it does not know as "something else". The `later.` files hold just such
answers. A client that fails on one of them breaks at the next release.

**The asking side is checked.** A service refuses what it does not know: a
method (`no_such_method`), a layout (`bad_name`), a digest's algorithm
(`unsupported_alg`), and a field in the arguments, which it answers as any
arguments it cannot read (contract.md, §4). So nothing you ask for is dropped
without a word, by an older service either: it refuses the call, and has done
nothing.

## Copying them

Take them from a tag, or from a commit where there is no tag yet, and write
down beside your copy where they are from:

- the repository, `https://github.com/kuriyen/kuri-pub`;
- the tag;
- the digest of the folder, the SHA-256 of the list of its files' own:

  ```sh
  (cd samples && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum)
  ```

  On a Mac, `shasum -a 256` in the place of `sha256sum`, twice.

Let a test work the digest out again, so that a file changed by hand is
found, and never repair a copy: take the next tag, and see what your tests say
of it. Copy `.gitattributes` too. Without it, git on Windows may change bytes
that look like the end of a line.

## Changing them

They are made by `crates/kuri-pub/tests/samples`, from the types the services
themselves use, and never by hand. `cargo test -p kuri-pub --test samples`
compares, and fails on a difference, on a method without a sample and on a
file that no test makes. After a change that is meant, write them again:

```sh
KURI_PUB_BLESS=1 cargo test -p kuri-pub --test samples
```

Then read what changed as a client will have to. A field more is no work for
it; anything else in an answer breaks it, by the rule above.
