//! The agent's credentials, kept out of everything that leaves the builder.
//!
//! The agent must read its model's credentials to work, and it can also
//! write the tree it changes: one `cp`, from a prompt injected through the
//! tree or from a mistake of the model's, would put a token into the
//! source blob, the patch's diff, a build's log, or the candidate's files,
//! which a web server then serves on `preview`. So each of those is
//! searched for the credentials' secrets before it is kept, and the
//! agent's words before they are said; a hit fails the attempt and keeps
//! nothing of it.
//!
//! This finds a token copied as it is. It does not find one encoded,
//! split or reversed: it guards against an accident and a plain copy, not
//! against an agent that hides what it does.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use memchr::memmem::Finder;

/// The shortest string taken for a secret: shorter ones are names and
/// scopes, which a page may well contain.
pub const MIN_SECRET: usize = 16;

/// The secrets of one credentials file.
#[derive(Debug, Clone, Default)]
pub struct Secrets(Vec<Vec<u8>>);

impl Secrets {
    /// The secrets in a credentials file's bytes: in JSON, every string
    /// value of [`MIN_SECRET`] bytes or more with no white space in it; in
    /// anything else, every such word.
    pub fn from_credentials(bytes: &[u8]) -> Secrets {
        let mut found = Vec::new();
        match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(value) => strings(&value, &mut found),
            Err(_) => found.extend(
                String::from_utf8_lossy(bytes)
                    .split_whitespace()
                    .map(str::to_owned),
            ),
        }
        let mut secrets: Vec<Vec<u8>> = found
            .into_iter()
            .filter(|s| s.len() >= MIN_SECRET && !s.contains(char::is_whitespace))
            .map(String::into_bytes)
            .collect();
        secrets.sort();
        secrets.dedup();
        Secrets(secrets)
    }

    /// The secrets of the credentials file at `path`.
    pub fn read(path: &Path) -> io::Result<Secrets> {
        Ok(Secrets::from_credentials(&fs::read(path)?))
    }

    /// Whether there are none to look for.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `bytes` hold any of them.
    pub fn found_in(&self, bytes: &[u8]) -> bool {
        self.0.iter().any(|s| Finder::new(s).find(bytes).is_some())
    }

    /// Whether what `from` reads holds any of them, read a piece at a time;
    /// a secret across two pieces is found too.
    pub fn found_in_reader(&self, from: &mut dyn Read) -> io::Result<bool> {
        let Some(longest) = self.0.iter().map(Vec::len).max() else {
            return Ok(false);
        };
        let mut window: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                return Ok(false);
            }
            window.extend_from_slice(&buf[..n]);
            if self.found_in(&window) {
                return Ok(true);
            }
            // Keep what a secret that begins here and ends in the next
            // piece would need.
            let keep = window.len().min(longest - 1);
            window.drain(..window.len() - keep);
        }
    }

    /// Whether the file at `path` holds any of them.
    pub fn found_in_file(&self, path: &Path) -> io::Result<bool> {
        self.found_in_reader(&mut fs::File::open(path)?)
    }
}

fn strings(value: &serde_json::Value, found: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => found.push(s.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|v| strings(v, found)),
        serde_json::Value::Object(map) => map.values().for_each(|v| strings(v, found)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped as Claude Code's `.credentials.json`; the tokens are made up.
    const CREDENTIALS: &str = r#"{"claudeAiOauth":{"accessToken":"sk-test-access-0123456789abcdef","refreshToken":"sk-test-refresh-0123456789abcdef","expiresAt":1765000000000,"scopes":["user:inference","user:profile"],"subscriptionType":"max"}}"#;

    #[test]
    fn the_tokens_are_the_secrets_and_nothing_else() {
        let s = Secrets::from_credentials(CREDENTIALS.as_bytes());
        assert_eq!(
            s.0,
            [
                b"sk-test-access-0123456789abcdef".to_vec(),
                b"sk-test-refresh-0123456789abcdef".to_vec()
            ]
        );
        assert!(s.found_in(b"const t = 'sk-test-refresh-0123456789abcdef';"));
        assert!(!s.found_in(b"user:inference max sk-test-access"));
        // A key in a file of its own, not JSON.
        let key = Secrets::from_credentials(b"sk-test-key-0123456789abcdef\n");
        assert!(key.found_in(b"x sk-test-key-0123456789abcdef y"));
        assert!(Secrets::from_credentials(b"{}").is_empty());
    }

    #[test]
    fn a_secret_across_two_pieces_is_found() {
        let s = Secrets::from_credentials(CREDENTIALS.as_bytes());
        let mut text = vec![b'.'; (64 << 10) - 10];
        text.extend_from_slice(b"sk-test-access-0123456789abcdef");
        text.extend(vec![b'.'; 100]);
        assert!(s.found_in_reader(&mut &text[..]).unwrap());
        let clean = vec![b'.'; 200 << 10];
        assert!(!s.found_in_reader(&mut &clean[..]).unwrap());
    }
}
