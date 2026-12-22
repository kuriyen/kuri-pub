//! The method of app `pub-preview`, which shows a person a candidate for a
//! web page before an owner keeps it (docs/preview.md).
//!
//! A web server does not know who opens an address. So a device asks here,
//! through the home's gateway, whose claims say whose it is, and gets a link
//! that opens that one candidate in one browser. The link is the device's
//! to open, and says nothing of who asked.

use serde::{Deserialize, Serialize};

use crate::{Kind, Name, Version};

/// The Kuri Link app the previewer serves.
pub const APP: &str = "pub-preview";

/// Asks for a link to a candidate: [`LookArgs`] → [`Look`].
/// [`Code::NotFound`](crate::Code::NotFound) where the version is no
/// candidate the person may read.
pub const LOOK: &str = "look";

/// What to look at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookArgs {
    /// The page's kind.
    pub kind: Kind,
    /// Its name.
    pub name: Name,
    /// The candidate.
    pub version: Version,
}

/// A link to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// The address to open in a browser. It works once.
    pub url: String,
    /// For how many seconds from now it does.
    pub secs: u64,
}
