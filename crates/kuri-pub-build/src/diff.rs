//! The diff a patch record names (contract §2.1): from the base's source
//! tree to the candidate's, in git's extended unified format, paths
//! relative to the root with `a/` and `b/` prefixes.
//!
//! - One section per file that differs, in bytewise order of paths, each
//!   starting `diff --git a/<path> b/<path>`.
//! - An added file is `new file mode`, from `/dev/null`; a removed one
//!   `deleted file mode`, to `/dev/null`; an executable bit that changed is
//!   `old mode` and `new mode`.
//! - Text is diffed by lines with three lines of context. A file that is
//!   not UTF-8 or holds a NUL is binary: named, `Binary files … differ`,
//!   and not carried. The source tree holds every byte; the diff is for
//!   people and for carrying the change to another base.
//! - Directories are not named: a file names its own.
//!
//! The same two trees always give the same bytes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use kuri_pub::tree::{self, Entry, EntryKind, TreeError};
use similar::TextDiff;

const CONTEXT: usize = 3;

/// The files of a tree: path to whether it is executable.
fn files(root: &Path) -> Result<BTreeMap<String, bool>, TreeError> {
    Ok(tree::entries(root, &|_, _| false)?
        .into_iter()
        .filter_map(
            |Entry {
                 path,
                 kind,
                 executable,
             }| match kind {
                EntryKind::File(_) => Some((path, executable)),
                EntryKind::Dir => None,
            },
        )
        .collect())
}

fn mode(executable: bool) -> &'static str {
    if executable { "100755" } else { "100644" }
}

fn text(bytes: &[u8]) -> Option<&str> {
    if bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// The diff from the tree under `a` to the tree under `b`. Neither may be
/// written while it is read (`kuri_pub::tree`).
pub fn diff_trees(a: &Path, b: &Path) -> Result<Vec<u8>, TreeError> {
    let old = files(a)?;
    let new = files(b)?;
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort_by(|x, y| x.as_bytes().cmp(y.as_bytes()));
    paths.dedup();
    let mut out = String::new();
    for path in paths {
        let before = match old.get(path) {
            Some(&x) => Some((fs::read(a.join(path))?, x)),
            None => None,
        };
        let after = match new.get(path) {
            Some(&x) => Some((fs::read(b.join(path))?, x)),
            None => None,
        };
        section(&mut out, path, before.as_ref(), after.as_ref());
    }
    Ok(out.into_bytes())
}

type Side = (Vec<u8>, bool);

fn section(out: &mut String, path: &str, before: Option<&Side>, after: Option<&Side>) {
    if let (Some(x), Some(y)) = (before, after)
        && x == y
    {
        return;
    }
    let mut head = format!("diff --git a/{path} b/{path}\n");
    match (before, after) {
        (None, Some((_, x))) => writeln!(head, "new file mode {}", mode(*x)).unwrap(),
        (Some((_, x)), None) => writeln!(head, "deleted file mode {}", mode(*x)).unwrap(),
        (Some((_, x)), Some((_, y))) if x != y => {
            writeln!(head, "old mode {}\nnew mode {}", mode(*x), mode(*y)).unwrap()
        }
        _ => {}
    }
    let empty: &[u8] = &[];
    let old = before.map_or(empty, |(b, _)| b.as_slice());
    let new = after.map_or(empty, |(b, _)| b.as_slice());
    out.push_str(&head);
    if old == new {
        // Only the mode changed.
        return;
    }
    let from = if before.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let to = if after.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    match (text(old), text(new)) {
        (Some(old), Some(new)) => {
            writeln!(out, "--- {from}\n+++ {to}").unwrap();
            let diff = TextDiff::from_lines(old, new);
            for hunk in diff.unified_diff().context_radius(CONTEXT).iter_hunks() {
                write!(out, "{hunk}").unwrap();
            }
        }
        _ => writeln!(out, "Binary files {from} and {to} differ").unwrap(),
    }
}

#[cfg(all(test, unix))]
mod tests;
