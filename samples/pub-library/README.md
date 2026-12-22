# `pub-library`

The home's books, as the caller's person may read them
([library.md](../../docs/library.md), "The contract").

`set_progress`, `want`, `rate` and `forget` answer nothing, which is `null`:
they have no sample of a reply. `rules`, `set_rules`, `unrated` and `rate` are
an owner's to ask, from the setup page or the native app. `check`, `folders`,
`add_library` and `forget` are the setup's, and no device's.

**`page`** sends the image, and closes. There is no head and no length, and
nothing says how many bytes there should have been. A page that cannot be read
is an error on the open. After that, only the image itself shows a stream that
broke: if it does not decode to its end, ask again.

| Sample | Shows |
|---|---|
| `series.args.cbor` | everything the person may read; `.library` and `.collection` what is in one |
| `progress.reply.unopened.cbor` | a chapter not opened yet: `page` is 0 |
| `progress.reply.read.cbor`, `set_progress.args.read.cbor` | read through: `page` is the chapter's number of pages, one past the last |
| `rules.reply.cbor` | what an owner is shown: who reads each library, what a minor is kept from, and the age ratings there are |
| `rules.reply.gone.cbor` | a library Kavita no longer has: it has no `id` |
| `set_rules.args.one.cbor` | changes one library, and leaves everything else as it is |
| `check.reply.cbor` | set up, and nothing is in the way: no `needs` |
| `check.reply.server.cbor`, `check.reply.admin.cbor`, `check.reply.library.cbor` | not set up, and why: Kavita does not answer yet, has an admin the library does not know, or has no library yet |
