# `pub`

The depot's app, and a facade's in front of it, which answers alike
([contract.md](../../docs/contract.md), §3 and §4). Every method has arguments
and an answer; `get` answers with bytes, and `forget`, which is the setup's to
ask, with nothing, which is `null`: it has no sample of a reply.

**`get`** sends the file's bytes from `offset` to its end, and closes. There is
no head and no length, and a stream that broke may end as a whole one does. So
count what came against the `size` in the manifest, and take the digest of the
whole file: `get.stream.bin` is the file that `get.args.cbor` asks for by its
digest. If bytes are missing, ask again with `offset` where they stopped.

**`put`** sends exactly `size` bytes and closes its side. Then the service
answers with one CBOR value, a `put.reply` file, with no length before it, and
closes: read to the end of the stream, then decode. The answer may come before
all bytes are sent, when the depot has the file already
(`put.reply.present.cbor`) or refuses it (`put.reply.error.cbor`): read it even
if writing fails. A stream that ends without a value broke: ask `has`, and send
the file again if it is not there.

**Digests.** A manifest's is over its canonical form (contract.md, §2), keys
you do not know included. The one in `publish.reply.cbor` is of the manifest in
`publish.args.cbor`, and the one in every `manifest.reply` file is of the
manifest beside it.

| Sample | Shows |
|---|---|
| `manifest.reply.cbor` | a version asked for by its name |
| `manifest.reply.channel.cbor` | asked for by a channel, so with `seq`; its files come from a patch |
| `manifest.reply.list.cbor` | a list: no files, and the versions it names |
| `manifest.reply.full.cbor` | every key a manifest may have, a file of 5 GiB and the longest path |
| `manifest.reply.empty.cbor` | no files and nothing named |
| `versions.reply.cbor` | the second is a candidate, held for one person |
| `set_channel.args.cbor` | moves the channel if it is still at `seq` 3; `.first` if there is no such channel yet; `.whatever` wherever it is |
| `set_channel.reply.first.cbor` | a new channel: `previous` is there, and `null` |
| `offer.args.told.cbor` | with what the person had told their assistant; `offer.args.cbor` where that is not known |
| `told.reply.cbor`, `told.reply.cut.cbor` | what they had told it; more was said than is here when `cut` is there |
| `told.reply.none.cbor` | it is not known: say so, and show nothing in its place |
| `space.reply.unsaid.cbor` | the disk does not say how large it is: show only what the files take |
| `deliver.reply.again.cbor` | all of it was there already: nothing `copied` |
| `later.manifest.reply.keys.cbor` | a manifest with keys unknown to you at every depth. They count in its digest |
| `later.list.reply.names.cbor` | names that are refused in a request today. Read the page, and pass over what you cannot ask for |
| `later.versions.reply.alg.cbor` | a digest of an algorithm you do not have. Read the page, and refuse that digest when you are to use it |
