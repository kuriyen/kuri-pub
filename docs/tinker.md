# Talking with the assistant (proposed)

A home's assistant, Tinker, is a program of its own and no part of this repository. It keeps a conversation with one person, changes apps when they ask (builder.md), and runs on a machine of the home. A phone or a browser cannot reach it there. The bridge, `kuri-pub-tinker`, is the program that lets them: it serves the conversation as the Kuri Link app `pub-tinker`.

**The bridge keeps nothing.** The conversation is the assistant's, and so is what may be done without asking. The bridge says whose conversation a device may reach, and carries it.

## Who reaches which conversation

- **Their own, and no other.** Whose a device is, the home's gateway says in its claims. No argument names a person or a conversation, so none can name someone else's.
- **An owner.** The assistant works with its person's files and logins, and what it says may be anything it read.
- **In the native app or on the setup page.** Never in a page the assistant can change, the preview included: code it wrote could otherwise give it orders in the person's name, or read what it says. All four methods are owner methods (setup.md, "Kinds of method").
- **For at most a minute after they no longer may.** Who asks is known when a stream is opened, so `follow` ends by itself after 60 seconds, and the device opens the next one from where it was. A person removed, or made an owner no longer, gets no next one.

## The methods

On `pub-tinker`. `kuri_pub::tinker` is this section in code.

| Method | Args | What it does |
|---|---|---|
| `open follow` | `{log?: text, since?: uint}` | server → client: what the assistant says and does, as it happens, below |
| `call say` | `{text}` | `{message, turn?, ahead?}`: the person's words, at most 32 KiB. `turn` when the assistant works on them now, `ahead` when they wait behind that many others |
| `call answer` | `{log, question, allow: bool}` | whether the assistant may do what it asked about |
| `call stop` | `{log, turn}` | ends the turn that runs; the event `ended` says when it is over |

`follow` answers with a CBOR sequence (RFC 8742) of maps of one key, at most 64 KiB each:

- `{welcome: {log, last, missed}}`, first. `log` names the numbering of the events; events up to `last` are history, and after it news.
- `{event: {n, at, kind, …}}`: something happened. `n` rises by one, `at` is in milliseconds since 1970-01-01 UTC.
- `{still: true}`: nothing did for 15 seconds, and the stream is not broken.

**Coming back.** A reader keeps `log` and the newest `n`, and opens the next `follow` with them as `log` and `since`. If the welcome names another `log`, or says a `missed` other than 0, it forgets what it has and takes what comes as new.

What comes then, and to a reader without `log` and `since`, is everything that is still kept: the last events, and before them whatever is not over yet, however old it is (the turn that runs, a message that waits, a question nobody answered). So a reader that forgets loses nothing it still has to act on. The assistant's own program, asked for what came `since`, leaves the older of these out; where some of what came since is gone, the bridge asks it for everything instead.

**An answer is to a question that was read.** A question and a turn are named within one log: an assistant that began anew gives the same names to others. So `answer` and `stop` say the `log` their event came in, which a reader keeps with the question it shows and does not take from the newest welcome. If the assistant is in another log by now, they are refused with `not_found` and it hears nothing of them.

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
| `down` | `error`, `why` | the conversation stopped running |
| `up` | | it runs again |
| `notice` | `text` | something the person should know, from the assistant's program and not from the assistant |

An event with `cut: true` holds only the beginning of a text. **When a question is cut, tell the person that they do not see all of it before they answer.** A reader passes over an item, a `kind` and a field it does not know: the bridge hands on what a newer assistant says as it is.

A text the assistant or anyone else wrote is shown as text. It is never run, and never becomes a link by itself.

### Faults

As in contract.md §4:
- `no_person`: the device is no one's, or it is no device. `read_only`: its person is no owner, or it is a page.
- `not_linked`: this person has no assistant here. `no_conversation`: it has one, which does not run now, and may come back.
- `busy`: too many messages wait, or eight devices follow already. `not_found`: that question or turn is over.
- `bad_name`: the message says nothing. `too_large`: it is over 32 KiB.
- `storage`: the assistant's program did not answer as it should. After a `say`, look at the conversation before saying it again: it may have been taken.

## Running it

```text
kuri-pub-tinker CONFIG
```

It runs on the machine the assistant runs on, as the same user, since the assistant's program answers only that user, on a socket in a directory nobody else may enter (mode 700). CONFIG is a TOML file:

```toml
state = "/var/lib/kuri-pub-tinker"            # its key, and where the gateway is

[[conversation]]
person = "ana"                                # as the household names them
account = "ana"                               # whose assistant it is
app = "pub"                                   # what the assistant knows this app as
at = "/run/user/1000/tinker/pub.sock"         # where its program answers
```

One conversation is one person's, and one socket one conversation's. The program at the socket says whose assistant it is; unless that is `account`, the bridge shows its conversation to no one.

The first time, leave a ticket from the gateway's `pair back-end` in `state` as `gateway.ticket`. It calls nothing through the gateway, so it needs no other pairing.
