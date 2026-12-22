# `pub-drive`

The home's files, in the places its people may read
([drive.md](../../docs/drive.md), "The contract").

Every method answers with something; `get` answers with bytes.

**`get`** sends the file's bytes from `offset` to its end, and closes. There is
no head and no length, and a file that was changed or cut short while it was
sent ends as a whole one does, with bytes missing and no error. So ask `stat`
first, and count what came against its `size`, less `offset`. If it is less,
ask again with `offset` where the bytes stopped and the `tag` that `stat` gave
(`get.args.resumed.cbor`): if the file changed since, that is `conflict`, and
you begin anew.

**`put`** sends exactly `size` bytes and closes its side. Then the service
answers with one CBOR value, a `put.reply` file, with no length before it, and
closes: read to the end of the stream, then decode. It may answer before all
bytes are sent, when it refuses them: read the answer even if writing fails. A
stream that ends without a value broke, and you do not know whether the file
was kept: ask `stat`.

- `tag` is text to give back as it came, and nothing to read.
- `link` and `bad` are there only when they are true. In `list.reply.cbor`, one
  entry is a link, one has a name that no new file may have, and one a name
  that is not UTF-8: its `tag` is empty, and no request can name it.
- The path of a place's top is empty, and so is the name `stat` gives for it
  (`stat.reply.top.cbor`).
- `kind` of a place is one of `files`, `books`, `video`, `music`, `games` and
  `other`; read a word you do not know as `other`.
- In the trash, `removed` is a time, in milliseconds since 1970-01-01 UTC, and
  so is an entry's `modified`.
