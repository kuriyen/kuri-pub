//! pub's library: a Kuri Link back end in front of an unmodified Kavita
//! server, answering each person as their own Kavita user (docs/library.md).

pub mod asker;
pub mod cache;
pub mod config;
pub mod disk;
pub mod kavita;
pub mod pdf;
mod people;
pub mod range;
pub mod service;
