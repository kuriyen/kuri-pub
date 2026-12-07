//! A kuri-pub follower (P10 point 7 in zerg-docs' `architecture/kuri-pub.md`):
//! a small resident client of `pub`, run next to a web server, that keeps
//! what the server serves at the version a channel points at.
//!
//! For each channel it follows, its `root` is a symbolic link the web
//! server serves through, into `<root>.versions/<digest>`, one directory
//! per version, named by its manifest's digest. When the channel moves, the
//! follower fetches the new version's files into `<digest>.part`, checks
//! each against its digest and size, renames the directory into place, and
//! only then swaps the link, with a rename: the server never serves half a
//! version. It keeps the version before as well, so going back is one more
//! swap, and removes the rest.
//!
//! What the server adds is the server's: the Content Security Policy as a
//! response header, `Cache-Control: no-cache` on the page's service worker,
//! and `preview` on another host name than `stable` (docs/builder.md, "When
//! the app is a web page"). The README shows them for Caddy.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(unix)]
pub mod config;
#[cfg(unix)]
pub mod follow;
