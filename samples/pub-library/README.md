# `pub-library`

The home's books, as the caller's person may read them
([library.md](../../docs/library.md)).

| Method | Arguments | Answers |
|---|---|---|
| `libraries` | none | `[{id, name}]` |
| `series` | `{library?, collection?, page?, per_page?}` | `{items: [Series], more}` |
| `volumes` | `{series}` | `[{id, name, chapters: [Chapter]}]`, in reading order; `name` is empty for files in no volume |
| `page` | `{chapter, page}` | a stream: one page's image |
| `progress` | `{chapter}` | `{chapter, page}`; `page` is 0 for a chapter not opened yet |
| `set_progress` | `{chapter, page}` | nothing |
| `continue` | `{series}` | the `Chapter` to read next |
| `search` | `{query}`, 1 to 200 characters | `[{id, name, library, format}]` |
| `want_to_read` | `{page?, per_page?}` | `{items: [Series], more}` |
| `want` | `{series, want}`: on the list if `want` is true, off it if false | nothing |
| `wanted` | `{series}` | true or false |
| `collections` | none | `[{id, title, count}]`; `series` with `collection` gives what is in one |
| `reading_lists` | `{page?, per_page?}` | `{items: [{id, title, count}], more}` |
| `reading_list` | `{list}` | `[{chapter, series, series_name, title, pages, format}]`, in the list's order |

- `Series` is `{id, name, library, pages, format}`, and `Chapter` is
  `{id, title, pages, format}`; `title` may be empty.
- `format` is `images`, `pdf`, `epub` or `other`; read a word you do not know
  as `other`. Only `images` and `pdf` have pages to ask for with `page`.
- An id is a whole number of up to 64 bits.
- In a list, `page` counts from 1 and `per_page` is 50 if left out, at most
  200. `more` says whether another page follows.
- In a chapter, `page` counts from 0. A chapter is read through when
  `set_progress` is given its number of `pages`, one past the last
  (`set_progress.args.read.cbor`).

`libraries` and `collections` take no arguments, so they have no sample of
them: send `null`. `set_progress` and `want` answer nothing, which is `null`
too.

**`page`** sends the image, and closes: JPEG, PNG, WebP or GIF, told apart by
its first bytes. There is no head and no length, and nothing says how many
bytes there should have been. A page that cannot be read is an error on the
open. After that, only the image itself shows a stream that broke: if it does
not decode to its end, ask again.
