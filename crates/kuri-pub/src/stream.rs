//! A CBOR sequence (RFC 8742) as a service answers with one: items back to
//! back, each a map inside the manifest's subset, each at most [`MAX_ITEM`]
//! bytes encoded. [`crate::build`] and [`crate::tinker`] say what theirs hold.
//!
//! A broken item ends the stream: there is no way to refuse one and go on, so
//! reading fails with a [`StreamError`] and the reader stops.

use std::fmt;

use ciborium::Value;

use crate::cbor;

/// The largest item, encoded.
pub const MAX_ITEM: usize = 64 * 1024;

/// Why a stream cannot be read on, or an item not be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamError(pub String);

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "stream: {}", self.0)
    }
}

impl std::error::Error for StreamError {}

fn err(why: impl Into<String>) -> StreamError {
    StreamError(why.into())
}

/// The item that is a map of `entries`.
pub(crate) fn item(entries: &[(&str, Value)]) -> Result<Vec<u8>, StreamError> {
    let map = Value::Map(
        entries
            .iter()
            .map(|(k, v)| (Value::Text((*k).to_owned()), v.clone()))
            .collect(),
    );
    let bytes = cbor::encode(&map).map_err(err)?;
    if bytes.len() > MAX_ITEM {
        return Err(err(format!(
            "an item of {} bytes, over {MAX_ITEM}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// Cuts a received byte stream into items. Feed it what arrives with
/// [`Items::push`]; take whole items with [`Items::take_item`].
#[derive(Debug, Default)]
pub struct Items {
    buf: Vec<u8>,
}

impl Items {
    /// An empty reader.
    pub fn new() -> Items {
        Items::default()
    }

    /// Adds bytes as they arrive.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole item, `None` if more bytes are needed, or an error if
    /// what arrived is not an item or is longer than [`MAX_ITEM`].
    pub fn take_item(&mut self) -> Result<Option<Value>, StreamError> {
        // Look no further than one item may reach, so a length that claims
        // more than that is refused rather than waited for.
        let window = &self.buf[..self.buf.len().min(MAX_ITEM)];
        match cbor::decode_first(window).map_err(err)? {
            Some((value, used)) => {
                self.buf.drain(..used);
                Ok(Some(value))
            }
            None if window.len() == MAX_ITEM => {
                Err(err(format!("an item longer than {MAX_ITEM} bytes")))
            }
            None => Ok(None),
        }
    }

    /// Whether bytes of an unfinished item are held: at the end of the
    /// stream, that item was cut short.
    pub fn is_partial(&self) -> bool {
        !self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests;
