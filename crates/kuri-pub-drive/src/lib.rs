//! pub's drive: a home's files, in the places its owners made, served as the
//! Kuri Link app `pub-drive` (docs/drive.md).

pub mod asker;
pub mod config;
mod folders;
pub mod fs;
pub mod look;
mod places;
mod rules;
pub mod service;
mod state;
#[cfg(test)]
mod stop;
