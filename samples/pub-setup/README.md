# `pub-setup`

By which an owner sets the home up: who lives in it, their devices, and what
each may use ([setup.md](../../docs/setup.md), "Its methods").

Every method has arguments and a reply, and there is no stream. `apps`,
`household` and `look_ticket` ask for nothing. All but `apps` and `look_ticket`
are for owners alone, on the setup page or in the native app; on any other
device the gateway refuses them before setup hears of it.

**Who lives in the home** is in `household.reply.cbor`: an owner, an adult and
a minor, by `person`, the name everything goes by. So a list of people to pick
from, for a place of the drive say, is `persons`. A name is never given to
another person, not even after its own was removed. Show `display` if someone
has one: it is what people call them, in any script, and two may be called the
same. It is text someone typed, so never put it into a page as markup.

**An agent** is a program that talks in the home's chat as itself. It is one
adult's, in their `agents`, and has a name and perhaps a `display` as people
do. `add_agent` makes one, and `pair` with its name then answers with a ticket
for its program. A program with any other name only acts for the person, as the
assistant does, and is in no one's `agents`. A minor has neither, and there is
no leave an owner could give them: `add_agent` and `pair` for an agent answer
`minor_agent`. When someone is made a minor, the programs that acted for them
are gone from their `devices`. While someone has `agents` of their own,
`set_minor` is refused with `minor_agent`: remove those first.

**A device** has a `role`, one of `app`, `setup`, `page`, `preview` and
`agent`, and with the last the name of the `agent`. Show one of another role as one you
do not know (`later.household.reply.role.cbor`). One with `paired` false can
use nothing: the gateway does not hold it as what it is here.

**A ticket** in `tickets` was issued and not redeemed yet. What is there is its
name, by which `withdraw` takes it back, and which pairs nothing. The ticket
itself is only in the answer to `pair` and `look_ticket`, once, and with it
`link`, for a page: open the one or show the other as a QR code, and write
neither down nor send it anywhere. Whoever has it can use it, until `expires`.

**A device just paired** may use nothing for a second or two. The gateway has
let it in, and setup, which asks every second who has come, has yet to say what
it may use. Until then every app refuses it as it refuses a stranger, `apps`
and an owner's `household` too. So after pairing, wait and ask again, once a
second for half a minute at most. If it is refused still, setup or the
household's log does not answer: say that the home has not let this device in
yet, and go on asking now and then. The pairing holds, and no other ticket is
needed: it is let in once both answer again.

**A service** is one the home has if `added` is true. `given` says whether it
can be given to someone. One that cannot is for owners alone, who all have it.
An owner has every service of the home; what is in their `services` they would
keep if they stopped being one.

`runs` is false for one that is not added, and for one that was added and does
not run, as far as setup knows. `why` then has the reason, if there is one to
show: what the service last said, perhaps in several lines. Setup goes on
trying to start it.

The drive, and the library in a home that has the drive, do not run for anyone
before setup has told the drive which folders are the library's. So either may
be added and not `runs`, with `start` in `waiting`, though its program runs:
`why` says what is in the way. The drive may also have a `why` while it `runs`:
people use it, and it could not be told of the folders there are now.

`add_service` may take most of a minute, as the service is started before it is
answered. One that cannot start is refused with `not_started` and what it said,
and is not added. If the machine it is to run on does not answer, it is added
and waits.

`needs` is what the library needs before anyone can read, as it said last, for an
owner to see to: `what`, and `detail` in words to show. `library`: none was made
yet, or none is given to anyone, so offer `add_library`, or the library's own
rules. `server`: its reading server does not answer, perhaps because it is
starting. `admin`: that server has an admin of its own, and `detail` says what to
do. Show `detail` for any other. It is asked again within a minute at most, and at
once after `add_library`. A library that does not answer setup is added and not
`runs`, with `why`, and nothing in `waiting`.

**A library** of a folder with books is made with `add_library`: what it is
called, and the folder as its path on the machine with the files. It is
answered with what the library made: its `id` there, its `name`, its `folders`,
and `elsewhere` for those it knows only by where its own server runs.
`not_apart` means that the drive shares
that folder, one inside it or one that holds it, and says which place that is:
it has to be removed first. After `unanswered` the library may have made it;
setup goes on asking, and asking again for the same one is safe.
It may take a minute or two.

**A change** is answered with its `number`, and with `done`. One that is not
`done` is no failure: it is made, and waits. `household` says for what, in
`waiting`: a `service`, what it has yet `to` do, and `why` it has not, once it
was asked. `to` is `forget`, and then `person` says whom, or `start` or `stop`.
Show one that says something else as one you do not know
(`later.household.reply.to.cbor`). Every change up to the `done` of `household`
is done. Ask for `household` again to see it move.

`trouble` is a sentence for people, and there only while something keeps setup
from going on.

| Sample | Shows |
|---|---|
| `apps.reply.none.cbor` | the calling device may use nothing yet |
| `household.reply.cbor` | a device of each role, two tickets that are out, a service that is not added, one that does not run though it is, and one that has yet to forget someone |
| `household.reply.first.cbor` | before the first owner. `preview` has no address: this home has no preview page |
| `household.reply.trouble.cbor` | setup cannot go on, and says why |
| `household.reply.needs.cbor` | the library runs and has nothing to read yet |
| `add_person.args.owner.cbor` | an owner is an adult. Left out, `minor` is true and `owner` false |
| `pair.args.page.cbor`, `pair.reply.page.cbor` | for a page: `origin` is one of its addresses in `pages`, the first of them if it is left out, and the answer has the `link` |
| `set_display.args.none.cbor` | called by their name again: `display` is left out |
| `pair.args.agent.cbor` | for the assistant, which acts for the person |
| `pair.args.agent.own.cbor` | for the person's own agent, which `add_agent` added |
| `add_library.reply.cbor` | the library as its own app shows it to an owner |
| `take_back.reply.waits.cbor` | the service has not forgotten the person yet |
| `add_service.reply.waits.cbor` | the machine it runs on is off |
