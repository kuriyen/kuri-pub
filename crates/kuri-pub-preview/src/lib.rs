//! The previewer: shows a person a candidate for a web page of pub's before
//! an owner keeps it, and shows it to no one else (docs/preview.md).
//!
//! A candidate is code a model wrote and nobody has read, held for the one
//! person it was made for. A web server cannot tell who opens an address, so
//! this one does not try. A device of the person's asks for a link through
//! the home's gateway ([`service`]), whose claims say whose device it is.
//! The link works once, and gives one browser a session ([`session`]) that
//! shows that candidate and nothing else ([`web`]).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod config;
pub mod files;
pub mod service;
pub mod session;
pub mod web;
