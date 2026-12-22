# `pub-library`

The home's books, as the caller's person may read them
([library.md](../../docs/library.md), "The contract").

`set_progress` and `want` answer nothing, which is `null`: they have no sample
of a reply.

**`page`** sends the image, and closes. There is no head and no length, and
nothing says how many bytes there should have been. A page that cannot be read
is an error on the open. After that, only the image itself shows a stream that
broke: if it does not decode to its end, ask again.

| Sample | Shows |
|---|---|
| `series.args.cbor` | everything the person may read; `.library` and `.collection` what is in one |
| `progress.reply.unopened.cbor` | a chapter not opened yet: `page` is 0 |
| `progress.reply.read.cbor`, `set_progress.args.read.cbor` | read through: `page` is the chapter's number of pages, one past the last |
