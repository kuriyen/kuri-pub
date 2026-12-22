//! What a person said through the bridge, for as long as their assistant may
//! be at work on it: in memory, and in no file.
//!
//! The assistant's program has the words too, and says which message it is at
//! work on. What was said, and when, is told from here. So a program that lies
//! can name another message, but only one of the same person's that waited
//! with it, and it cannot put words into their mouth.

use std::collections::VecDeque;

use kuri_pub::tinker::Said;
use kuri_pub::told::Told;

/// How many messages of a person's are held at most. An assistant that lets
/// more of them wait works on the oldest without anyone here knowing its
/// words.
const MAX_HELD: usize = 64;

/// One person's, the oldest first, all of one log.
#[derive(Default)]
pub(crate) struct Words {
    log: String,
    held: VecDeque<Held>,
}

struct Held {
    /// What the assistant's program calls it.
    message: String,
    /// The log's newest event before it.
    since: u64,
    told: Told,
}

impl Words {
    /// Holds what was handed over just now, after the event `since` of `log`,
    /// and lets go of what the assistant is done with: it works on messages in
    /// the order in which it got them, so that is all but the one it is at
    /// work on and those that wait.
    pub fn hold(&mut self, log: &str, since: u64, told: Told, said: &Said) {
        if self.log != log {
            self.held.clear();
            self.log = log.to_owned();
        }
        self.held.push_back(Held {
            message: said.message.clone(),
            since,
            told,
        });
        let before = match (&said.turn, said.ahead) {
            (Some(_), _) => 0,
            (None, Some(ahead)) => usize::try_from(ahead).map_or(MAX_HELD, |n| n.saturating_add(1)),
            (None, None) => MAX_HELD,
        };
        let done = self.held.len().saturating_sub(before.min(MAX_HELD - 1) + 1);
        self.held.drain(..done);
    }

    /// The log, and its newest event before the oldest message held. What the
    /// assistant did with any of them came after it.
    pub fn since(&self) -> Option<(&str, u64)> {
        let oldest = self.held.front()?;
        Some((&self.log, oldest.since))
    }

    /// The words of `message`, which the assistant is at work on, so that all
    /// before it are done.
    pub fn told(&mut self, message: &str) -> Option<Told> {
        let at = self.held.iter().position(|held| held.message == message)?;
        self.held.drain(..at);
        self.held.front().map(|held| held.told.clone())
    }

    /// Lets go of all of it.
    pub fn forget(&mut self) {
        *self = Words::default();
    }
}

/// How many, and none of them.
impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Words({})", self.held.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Holds a message named `message`, whose words are the same.
    fn hold(words: &mut Words, log: &str, message: &str, turn: Option<&str>, ahead: Option<u64>) {
        let said = Said {
            message: message.into(),
            turn: turn.map(str::to_owned),
            ahead,
        };
        let told = Told {
            text: message.into(),
            at: 1,
            cut: false,
        };
        words.hold(log, 1, told, &said);
    }

    fn held(words: &Words) -> Vec<&str> {
        words.held.iter().map(|h| h.message.as_str()).collect()
    }

    #[test]
    fn what_the_assistant_is_done_with_is_let_go() {
        let mut words = Words::default();
        hold(&mut words, "L1", "a", Some("t1"), None);
        hold(&mut words, "L1", "b", None, Some(0));
        hold(&mut words, "L1", "c", None, Some(1));
        assert_eq!(held(&words), ["a", "b", "c"], "one at work, two wait");
        // By now it is at work on `b`, and `c` alone waits before this one.
        hold(&mut words, "L1", "d", None, Some(1));
        assert_eq!(held(&words), ["b", "c", "d"]);
        assert_eq!(words.told("a"), None);
        assert_eq!(words.told("c").unwrap().text, "c");
        assert_eq!(held(&words), ["c", "d"]);
        // Nothing was at work any more, so nothing waited.
        hold(&mut words, "L1", "e", Some("t5"), None);
        assert_eq!(held(&words), ["e"]);
        // The names of another log are other messages'.
        hold(&mut words, "L2", "f", None, Some(5));
        assert_eq!(held(&words), ["f"]);
        assert_eq!(words.since(), Some(("L2", 1)));
        words.forget();
        assert_eq!(words.told("f"), None);
        assert_eq!(words.since(), None);
    }

    #[test]
    fn there_is_a_most_that_is_held() {
        let mut words = Words::default();
        for (n, ahead) in [None, Some(u64::MAX), Some(1000)]
            .into_iter()
            .cycle()
            .take(3 * MAX_HELD)
            .enumerate()
        {
            hold(&mut words, "L1", &n.to_string(), None, ahead);
            assert!(words.held.len() <= MAX_HELD);
        }
        assert_eq!(held(&words).last(), Some(&"191"));
        assert_eq!(words.held.len(), MAX_HELD);
        assert_eq!(format!("{words:?}"), "Words(64)");
    }
}
