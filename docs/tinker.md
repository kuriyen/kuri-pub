# Talking with the assistant (proposed)

A home's assistant, Tinker, is a program of its own and no part of this repository. It keeps a conversation with one person, changes apps when they ask (builder.md), and runs on a machine of the home. A phone or a browser cannot reach it there. The bridge, `kuri-pub-tinker`, is the program that lets them: it serves the conversation as the Kuri Link app `pub-tinker`.

**The bridge writes no word of it down.** The conversation is the assistant's, and so is what may be done without asking. The bridge keeps which account's assistant is whose ("Linking"), says whose conversation a device may reach, and carries it. What a person says through it, it remembers until the assistant is done with it ("What the bridge remembers"), in memory and in no file.

## Who reaches which conversation

- **Their own, and no other.** Whose a device is, the home's gateway says in its claims. No argument names a person or a conversation, so none can name someone else's.
- **An owner.** The assistant works with its person's files and logins, and what it says may be anything it read.
- **In the native app or on the setup page.** Never in a page the assistant can change, the preview included: code it wrote could otherwise give it orders in the person's name, or read what it says. All of a person's methods are owner methods (setup.md, "Kinds of method").
- **For at most a minute after they no longer may.** Who asks is known when a stream is opened, so `follow` ends by itself after 60 seconds, and the device opens the next one from where it was. A person removed, or made an owner no longer, gets no next one, and their link is forgotten.

## The methods

On `pub-tinker`. `kuri_pub::tinker` is this section in code.

| Method | Args | What it does |
|---|---|---|
| `open follow` | `{log?: text, since?: uint}` | server → client: what the assistant says and does, as it happens, below |
| `call say` | `{log, text}` | `{message, turn?, ahead?}`: the person's words, at most 32 KiB. `turn` when the assistant works on them now, `ahead` when they wait behind that many others |
| `call answer` | `{log, question, allow: bool}` | whether the assistant may do what it asked about |
| `call stop` | `{log, turn}` | ends the turn that runs; the event `ended` says when it is over |
| `call link` | `{}` | asks for the person's assistant, and says how that stands ("Linking") |
| `call linking` | `{}` | how that question stands |
| `call stop_linking` | `{}` | takes it back if it waits still, and says how it stands then |
| `call forget` | `{person, number}` | setup's, and no device's (setup.md): drops the person's link and the question they asked |
| `call told` | `{person, agent}` | the builder's, and no device's (builder.md, "What the person said"): `{told?: {text, at, cut?}}`, what the person said through the bridge that the assistant is at work on now, and when they said it. Absent when it is at work on nothing, on something said elsewhere or before the bridge started, or on something it began by itself, and when `agent`, which hands a change in, is not the name the assistant is paired under |

`follow` answers with a CBOR sequence (RFC 8742) of maps of one key, at most 64 KiB each:

- `{welcome: {log, last, missed, account?}}`, first. `log` names the numbering of the events; events up to `last` are history, and after it news. `account` is the name of the account whose assistant this is, to show it.
- `{event: {n, at, kind, …}}`: something happened. `n` rises by one, `at` is in milliseconds since 1970-01-01 UTC.
- `{still: true}`: nothing did for 15 seconds, and the stream is not broken.

**Coming back.** A reader keeps `log` and the newest `n`, and opens the next `follow` with them as `log` and `since`. If the welcome names another `log`, or says a `missed` other than 0, it forgets what it has and takes what comes as new.

What comes then, and to a reader without `log` and `since`, is everything that is still kept: the last events, and before them whatever is not over yet, however old it is (the turn that runs, a message that waits, a question nobody answered). So a reader that forgets loses nothing it still has to act on. The assistant's own program, asked for what came `since`, leaves the older of these out; where some of what came since is gone, the bridge asks it for everything instead.

**An answer is to a question that was read.** A question and a turn are named within one log: an assistant that began anew gives the same names to others. So `answer` and `stop` say the `log` their event came in, which a reader keeps with the question it shows and does not take from the newest welcome. If the assistant is in another log by now, they are refused with `not_found` and it hears nothing of them.

**And words go to the conversation they were written in.** So `say` names its `log` too. A device can become another person's while a page of the first one's is open, and what is typed there is not for the second one's assistant.

| `kind` | Says | |
|---|---|---|
| `queued` | `message`, `text` | a message waits for the running turn to end |
| `turn` | `turn`, `message?`, `text` | the assistant began to work on a message, or, without `message`, by itself |
| `remark` | `turn`, `text` | something it wrote on the way |
| `doing` | `turn`, `tool`, `detail` | a tool it uses, and what for |
| `question` | `question`, `turn`, `tool`, `detail` | it may not do this until the person allows it, and waits |
| `refused` | `turn`, `tool`, `detail`, `why` | it was refused this without the person being asked, by its own checks or a rule, and goes on without it |
| `answered` | `question`, `answer` | the question waits no longer: `allow`, `deny`, or `gone` when its turn ended first or the assistant took it back |
| `ended` | `turn`, `how`, `text`, `why?` | the turn is over: `done`, `stopped` or `failed` |
| `down` | `error`, `why` | the conversation stopped running; with `not_linked`, the link was taken back, and the messages that waited are dropped |
| `up` | | it runs again |
| `notice` | `text` | something the person should know, from the assistant's program and not from the assistant |

An event with `cut: true` holds only the beginning of a text. **When a question is cut, tell the person that they do not see all of it before they answer.** A reader passes over an item, a `kind` and a field it does not know: the bridge hands on what a newer assistant says as it is.

A text the assistant or anyone else wrote is shown as text. It is never run, and never becomes a link by itself.

## What the bridge remembers

When an assistant hands a change in, whoever decides on it is shown what the person said (builder.md, "What the person said"). The assistant is not the one to say that, and neither is its program, which has the words but also runs the model. The bridge had them first, on their way from the person's own device. So it remembers what it hands over, by the name that the assistant's program gives the message, and when `told` is asked, it asks the program only **which** message it is at work on. The words and the time are the bridge's own.

- **A program that lies can name another message, and no other words.** What it can name is what the same person said through the bridge and the assistant had not finished: one of theirs, waiting or at work.
- **For as long as the assistant may be at work on it.** It takes messages in the order in which it got them. So a message is let go once the assistant has begun a later one, as the bridge learns with the next message and with the next `told`. The last one stays until then, and at most 64 of a person's are held, 2 MiB. All of a person's go when they are forgotten, and everything goes when the bridge stops.
- **What it does not know, it does not say.** What was said before the bridge started, in the assistant's own app, or in an assistant that began anew since, is not known here, and `told` has nothing. It never passes on the program's words in place of them.

## Linking

An owner has an assistant here once the account it belongs to agreed. They ask on the setup page or in the native app, and answer in the app of their account. Nothing served here can give that answer: not the setup page, and not a page the assistant changed.

`link`, `linking` and `stop_linking` answer alike, with how the last question stands:

| `state` | Says | |
|---|---|---|
| `none` | | nobody was asked, or the question was taken back, or the bridge began anew since |
| `asked` | `until`, `in`, perhaps `open` | it waits, until that many milliseconds since 1970-01-01 UTC, for an answer in the app called `in`; `open` is the address where that app shows it, on the site the bridge's configuration names and on no other |
| `linked` | `account` | they agreed: `follow` has the conversation now |
| `ended` | `how`, `why` | it is over without that; `why` is a sentence for the person |

`how` is `refused`, `expired`, `taken` when another link is in the way, as when the account's assistant is another person's here or this person's is another account's, `no_assistant` when the account has none, `unreachable` when nobody could be asked, and else `failed`. A reader takes a `state` or a `how` it does not know as one more way of not being linked.

- **The question is the bridge's to hold.** Who answers on the phone they asked with leaves the page to do so, and its connection ends. So a question outlasts the page, and is over when it is answered, when it lapses, or with `stop_linking`. A page that comes back asks `linking`. While it shows a question it asks every few seconds.
- **`link` asks nobody twice.** While a question of that person waits, it answers with that one, from whichever of their devices.
- **An account is one person's.** One that agrees to be another's is theirs from then on, and the first has none.
- **`linked` is of the past.** An account can take its assistant back at any time: `follow` then answers `not_linked`, and the page offers to link again. A page asks `linking` once when it learns of that, to show a question that waits, and does not take `linked` for a reason to follow again at once.

A bridge whose conversations are written in its configuration has none of the three, and says there is no such method.

### Faults

As in contract.md §4:
- `no_person`: the device is no one's, or it is no device. `read_only`: its person is no owner, or it is a page.
- `not_linked`: this person has no assistant here, or no longer. `no_conversation`: they have one, or may have, and its program does not run now. It may come back, and the link stands.
- `busy`: too many messages wait, or eight devices follow already. `not_found`: that question or turn is over, or the conversation is another one by now.
- `bad_name`: the message says nothing, a `log`, a `question` or a `turn` is empty or over 256 bytes, or the arguments are not the method's (contract.md §4). `too_large`: the message is over 32 KiB.
- `storage`: the assistant's program did not answer as it should. After a `say`, look at the conversation before saying it again: it may have been taken.

## Running it

```text
kuri-pub-tinker CONFIG
```

It runs on the machine the assistant runs on, as the same user, since the assistant's program answers only that user, on a socket in a directory nobody else may enter (mode 700). CONFIG is a TOML file:

```toml
state = "/var/lib/kuri-pub-tinker"      # its key, where the gateway is, and the links

[linking]
app = "pub"                             # what the assistant knows this app as
at = "/run/user/1000/tinker/pub/id"     # the directory of its program's sockets
answered_in = "home"                    # what the app is called in which people answer
answered_at = "https://home.example"    # and its site, if it is on the web
agent = "tinker"                        # what the assistant is paired as, to hand changes in
```

It names no person: each owner links their own. In the directory are `link.sock`, where links are asked for, and for each account that is linked one named by its number, such as `17.sock`. The program there says which account it is for; unless that is the one the person linked, the bridge shows its conversation to no one. Which is whose, the bridge keeps in `state` as `links.json`.

An assistant's program that was started for one account gives no links. Its conversation is written down instead, in place of `[linking]`, one for each person:

```toml
[[conversation]]
person = "ana"                          # as the household names them
account = "ana"                         # whose assistant it is
app = "pub"
at = "/run/user/1000/tinker/pub.sock"   # where its program answers
agent = "tinker"                        # what it is paired as
```

One conversation is one person's, and one socket one conversation's. Again the program at the socket says whose assistant it is, by the account's name.

- **`answered_at` is where a page may send people to answer.** The assistant's program says where a question opens, and a person takes what a button opens for their account's own app. So an address elsewhere is not passed on, and without `answered_at` none is: a page then says what the app is called and no more.
- **`agent` is the NAME in the gateway's `pair agent NAME`**, the same for everyone whose assistant this is. A person can have other agents that hand changes in. What they said to this one is given for its changes alone, and without `agent` for none.

**One user is one trust.** The bridge, the assistant's program and the model it runs are the same user here, so a model that set out to could read and write what the other two have: the bridge's key, which account is whose, and what the bridge remembers. Until the bridge is a user of its own, its word on what a person said stands against an account that was bent, and not against a model that set out to forge one.

The first time, leave a ticket from the gateway's `pair back-end` in `state` as `gateway.ticket`. It calls nothing through the gateway, so it needs no other pairing.
