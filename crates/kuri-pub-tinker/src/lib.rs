//! The bridge between an owner's devices and the assistant that acts for
//! them (docs/tinker.md).
//!
//! The assistant's conversation is kept by a program of its own on the same
//! machine, which any program of the same user can reach by a socket
//! ([`host`]). A phone cannot, so this serves the conversation as the Kuri
//! Link app `pub-tinker` ([`service`]): to the owner it belongs to, by what
//! the home's gateway says of who asks, and to no one else. Which assistant
//! is whose, the account it belongs to agrees to first ([`links`]).

#![forbid(unsafe_code)]
#![warn(missing_docs)]
// The assistant's socket is a Unix one; elsewhere there is nothing to serve.
#![cfg(unix)]

pub mod config;
pub mod host;
pub mod links;
pub mod service;
mod words;
