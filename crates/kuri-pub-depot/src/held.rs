//! The blobs that belong to candidates alone.
//!
//! A candidate shares most of its files with the version it was made from,
//! which everyone may read, and may share one with a version of quite
//! another app. So what is held is not every blob of a candidate but those
//! that no other version leads to. The depot works this out when a candidate
//! is offered and when it starts, and takes a blob off the list as soon as a
//! version everyone may read leads to it, or it is off the disk.

use std::collections::{HashMap, HashSet};

use kuri_pub::Digest;

use crate::asker::Asker;

/// The blobs held, each with the persons whose candidates lead to it.
#[derive(Debug, Default)]
pub(crate) struct Held {
    blobs: HashMap<Digest, HashSet<String>>,
}

impl Held {
    /// Whether `asker` may be told of `digest`.
    pub fn readable(&self, digest: &Digest, asker: &Asker) -> bool {
        self.blobs
            .get(digest)
            .is_none_or(|persons| persons.iter().any(|p| asker.reads(Some(p))))
    }

    /// Holds `blobs` for `person`.
    pub fn hold(&mut self, blobs: impl IntoIterator<Item = Digest>, person: &str) {
        for digest in blobs {
            self.blobs
                .entry(digest)
                .or_default()
                .insert(person.to_owned());
        }
    }

    /// A version everyone may read leads to `blobs`.
    pub fn open<'a>(&mut self, blobs: impl IntoIterator<Item = &'a Digest>) {
        for digest in blobs {
            self.blobs.remove(digest);
        }
    }

    /// No candidate of `person`'s leads to `blobs` any more.
    pub fn let_go<'a>(&mut self, blobs: impl IntoIterator<Item = &'a Digest>, person: &str) {
        for digest in blobs {
            if let Some(persons) = self.blobs.get_mut(digest) {
                persons.remove(person);
                if persons.is_empty() {
                    self.blobs.remove(digest);
                }
            }
        }
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.blobs.is_empty()
    }
}
