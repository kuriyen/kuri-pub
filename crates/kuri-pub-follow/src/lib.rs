//! A kuri-pub follower: a small resident client of `pub`, run next to a web
//! server, that keeps what the server serves at the version a channel
//! points at, so that a page built by the builder can be looked at on
//! `preview` before it is kept, and is live on `stable` once it is.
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
//! response header, `Cache-Control: no-cache` on every file (the page's
//! file names carry no digest), and `preview` on another host name than
//! `stable` (docs/builder.md, "When the app is a web page"). The README
//! shows them for Caddy.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(unix)]
pub mod config;
#[cfg(unix)]
pub mod follow;

/// What was last said about each thing a follower watches, so that a
/// failure that goes on is said once, not at every tick, and one that comes
/// back after a good tick is said again.
#[derive(Debug, Default)]
pub struct Said(std::collections::HashMap<usize, String>);

impl Said {
    /// What to say about `what` now that `line` is what there is to say,
    /// `None` meaning all is well and there is nothing new: the line if it
    /// is news.
    pub fn news(&mut self, what: usize, line: Option<String>) -> Option<String> {
        let Some(line) = line else {
            self.0.remove(&what);
            return None;
        };
        if self.0.get(&what) == Some(&line) {
            return None;
        }
        self.0.insert(what, line.clone());
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::Said;

    #[test]
    fn a_failure_is_said_once_and_again_after_a_good_tick() {
        let mut said = Said::default();
        let down = || Some("pub is out of reach".to_owned());
        assert_eq!(said.news(0, down()), down());
        assert_eq!(said.news(0, down()), None);
        assert_eq!(said.news(1, down()), down(), "another root's own");
        assert_eq!(said.news(0, None), None);
        assert_eq!(said.news(0, down()), down());
    }
}
