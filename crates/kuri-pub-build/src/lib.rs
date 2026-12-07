//! A kuri-pub builder (docs/builder.md): a person asks, in their own words,
//! for a change to a version; an agent in a confinement writes it; the
//! builder builds and tests it, publishes it as a candidate, and moves
//! `preview` to it. The person decides whether it stays.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod blobs;
pub mod candidate;
pub mod diff;
pub mod proc;
pub mod recipe;
pub mod sandbox;
pub mod work;
