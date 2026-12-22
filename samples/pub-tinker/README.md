# `pub-tinker`

The conversation with the home's assistant ([tinker.md](../../docs/tinker.md)).

`answer` and `stop` answer nothing, which is `null`: they have no sample of a
reply. `follow` without arguments is an empty map, and `null` is refused.

**`follow`** is a stream of CBOR items back to back, with no lengths and
nothing between them (a CBOR sequence, RFC 8742). Decode one item, and the next
begins at the byte after it. The bytes come in pieces that have nothing to do
with where an item ends, so keep what is left of one for the next. An item has
at most 64 KiB. `follow.stream.bin` is a whole stream, and each
`follow.event` file is one item.

Each item is a map of one key, `welcome`, `event` or `still`. Pass over an item
with another key (`later.follow.item.cbor`), an event of another `kind`
(`later.follow.event.kind.cbor`) and a field you do not know
(`later.follow.event.turn.cbor`).

**The end.** Every stream ends, after a minute at the latest, and its end does
not say why. So an end is no error, and a break needs nothing else: open the
next stream with the `log` and the newest `n` you have, and if there is nothing
to come back to, the error on that open says so. A stream that ends within an
item was cut there: throw the piece away, as the item comes again. One on which
nothing came for well over 15 seconds is broken too, since the service says
`still` that often.

| Sample | Shows |
|---|---|
| `follow.args.cbor` | the first time: everything that is kept |
| `follow.args.back.cbor` | coming back, with the `log` and the newest `n` you have |
| `follow.event.welcome.missed.cbor` | some of what came since is gone: forget what you have, and take what comes as new |
| `follow.event.question.cut.cbor` | a question of which only the beginning is here: say so before the person answers |
| `follow.event.turn.alone.cbor` | the assistant began by itself: no `message` |
| `follow.event.ended.failed.cbor` | `why` is there when a turn failed |
| `say.reply.cbor`, `say.reply.waits.cbor` | the assistant works on it now: `turn`; or it waits: `ahead` |
