//! pub's setup: what a home's owner changes, brought to the gateway and to
//! each service, in order. See `docs/setup.md`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod apart;
pub mod catalog;
pub mod config;
pub mod files;
pub mod folders;
pub mod forgets;
pub mod gateway;
pub mod grants;
pub mod household;
pub mod link;
pub mod local;
pub mod log;
pub mod page;
pub mod program;
pub mod runner;
pub mod service;
pub mod state;
