# Looking at a candidate (proposed)

A candidate for a web page is code a model wrote and nobody has read (builder.md, "Candidates and the decision"). Its person should see it running before an owner keeps it, and no one else at home should. The previewer, `kuri-pub-preview`, is the program that shows it.

## Who asks

A web server does not know who opens an address, so the previewer does not ask the browser. **A device of the person's asks, through the home's gateway**, which says in its claims whose device it is:

On the Kuri Link app `pub-preview` (`kuri_pub::preview` is this in code):

| Method | Args | What it does |
|---|---|---|
| `call look` | `{kind, name, version}` | `{url, secs}`: a link that opens this candidate in a browser, once, within `secs` seconds |
| `call forget` | `{person, number}` | setup's, and no device's (setup.md): ends the person's links and sessions, and those that show an owner a candidate made for that person |

- `look` is a read method (setup.md, "Kinds of method"): any device whose person was given the service may call it, the setup page's of an owner included.
- `not_found`: the version is not a candidate made for this person, and they are not an owner. Someone else's candidate is refused in the words used for one that does not exist. A version an owner has kept is no candidate any more, and is seen where it is in use.
- `no_person`: the device is no one's. `bad_manifest`: the version has no `index.html`. `storage`: the depot is out of reach. `bad_name`: a name or a version that cannot be one, or arguments that are not the method's (contract.md §4). `read_only`: anyone but setup asked to `forget`.

The previewer reads candidates from the depot as the service `previewer`, which may read every one and change nothing (contract.md §3.1). So it is the previewer that keeps each to its person and the owners.

## From a link to the page

1. The link is `https://PREVIEW/.kuri/open#SECRET`. What stands after the `#` goes to no server, so the secret is in no log, and a program that fetches links to show what is behind them does not use it up.
2. The page there says what it is about to show, a version an assistant made and nobody checked, and has one button. Pressing it sends the secret, once, and the browser gets a session: a cookie no script can read, only for this host and only over TLS.
   The candidate needs the home to have anything to show, so a browser that looks for the first time also pairs. Whoever hands the person the link may put a browser ticket of role `preview` after it, `#SECRET.TICKET`: the page sends SECRET alone, and passes TICKET on to the candidate after the `#`, as any page is given one.
3. The session shows that one candidate, for an hour from then. A second candidate, opened in the same browser, takes its place.

Links and sessions are kept in memory: restarting the previewer ends them all. A person removed from the household gets no new link at once, and the sessions they had end when setup has the previewer `forget` them. If that is late, they end within the hour.

A link is for whoever opens it first. A person can hand theirs to someone else, as they could show them the screen.

## What a candidate can do

It is served on a host name of its own, so it shares nothing in the browser with the page in use or the setup page. Every answer carries, as headers, which the agent cannot change:

- a Content Security Policy: it runs its own files and connects to them and to the home's relay, and to nothing else. It may send no form, and no page may frame it;
- `Cache-Control: no-store`, and no service worker may be registered. Either would leave code of one candidate in the browser to answer for the next.

It has no `/.kuri/app.json`, so it offers no changes to itself. To show what pub holds it pairs as any page does, with a ticket of role `preview`: read only. The browser keeps that pairing for the preview's address, so the next candidate has it too, and one ticket is enough.

**What this does not stop:** a page can always send its own tab to another address, and what it puts in that address leaves the home. So a candidate that means harm can give away what its read-only pairing lets it read, as long as it is open. An owner who looks at someone else's candidate lends it their own reading rights if they pair it. Shown inside a frame of the setup page, whose policy would name the one address the frame may go to, a candidate could not do that either; that waits for the setup page.

All candidates have one address, and so one store in the browser, the key of the read-only pairing in it. One that means harm can read what an earlier one left there, and leave something for the next to find.

## Running it

```text
kuri-pub-preview CONFIG
```

CONFIG is a TOML file: where it keeps its own files, the address it listens on, its `url`, the home's relay, and which pages it shows (the crate's `config` module describes each). It speaks plain HTTP, for a web server that holds the certificate and passes the `Host` header on as it came. With Caddy:

```text
preview.example {
	reverse_proxy 127.0.0.1:8090
}
```

The first time, leave two tickets in its `state`: `gateway.ticket` from the gateway's `pair back-end`, for the app `pub-preview`, and `home.ticket` from pairing the service `previewer` for `pub/versions`, `pub/manifest` and `pub/get`.

**The host name of the preview should exist only once this program answers there.** A server that followed a channel in its place would show it to anyone.
