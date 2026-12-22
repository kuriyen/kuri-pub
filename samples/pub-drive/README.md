# `pub-drive`

The home's files, in the places its people may read, and how its owners say
which folders those are ([drive.md](../../docs/drive.md), "The contract").

`get` answers with bytes. `remove_place`, `library_folders` and `forget` answer
nothing, which is `null`: they have no sample of a reply. `meets_place`,
`library_folders` and `forget` are the setup's to ask, and no device's.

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

- A place is asked for by its `place`, an id that stays when its `name`
  changes. `own` is there when what is inside is the person's own, and another
  person sees other files under the same id.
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

**The owners' methods**, `all_places`, `roots`, `browse`, `add_place`,
`change_place` and `remove_place`, answer an owner on a device paired as `app`
or `setup`. Everyone else of the household, and an owner on a `page`, is refused
with `read_only`: do not show them the screen.

- Who reads a place and who changes it is a `group` and, where they are there,
  `persons` besides. A `group` you do not know
  (`later.all_places.reply.group.cbor`) is not to be sent back: leave out of
  `change_place` whatever is not to change.
- `each`, `only_read` and `closed` are there only when they are so. A `closed`
  place gives nobody anything now, and its `detail` says why to the owner.
- Before `browse` there is `roots`: start at one of them with an empty `dir`,
  and go down by adding `/` and a `name`. A folder with a `place` is one
  already, and has nothing to go into (`browse.reply.place.cbor`). One that is
  not `free` and has none may hold some that are.
- `change_place` and `remove_place` want the `tag` the place had when it was
  shown, and are refused with `conflict` if another owner changed it since.
  Read `all_places` again then, and let the person look.
