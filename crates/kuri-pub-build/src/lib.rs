//! A kuri-pub builder (docs/builder.md): a person's agent hands in a changed
//! source tree; the builder builds and tests it offline, searches it for
//! secrets, and offers what comes of it as a candidate, which its person and
//! the home's owners can look at. An owner decides whether it stays.
//!
//! There is no model here, and nothing of the agent's: not its login, its
//! files or its network.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod blobs;
pub mod candidate;
pub mod check;
pub mod config;
pub mod diff;
pub mod job;
pub mod proc;
pub mod recipe;
pub mod sandbox;
pub mod service;
pub mod tidy;
