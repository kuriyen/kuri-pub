//! The program that runs pub's services on the machine that has the files
//! (docs/files.md), as the home's setup asks over the Kuri Link app
//! `pub-files`.
//!
//! - [`config`]: what the installer wrote, which says what can be run;
//! - [`keeper`]: the processes, each started again when it ends;
//! - [`child`]: what such a process does;
//! - [`mark`]: which folder a share is;
//! - [`service`]: what setup may ask.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod child;
pub mod config;
mod folder;
pub mod keeper;
pub mod mark;
pub mod service;
