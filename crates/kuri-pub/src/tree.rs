//! A source tree as a blob (contract §2.1): a POSIX tar (ustar,
//! uncompressed) written so that the same tree always gives the same bytes,
//! and so the same digest.
//!
//! - Entries are in bytewise order of their paths; a directory's path is
//!   compared without its trailing `/`, so it comes before what it holds.
//! - Regular files and directories only. A symbolic link, device or other
//!   special file is refused, never followed.
//! - Mode `0644`, or `0755` for a directory and for a file any of whose
//!   execute bits is set. Owner and group 0 with empty names, modification
//!   time 0.
//! - Paths follow the manifest's path rule ([`check_path`]) and must fit
//!   ustar's own fields; a tree that does not is refused, not encoded some
//!   other way. No two paths, files or directories, are the same once
//!   lowercased, so the tree unpacks where case is not told apart.
//! - The archive ends with two zero blocks and nothing after them.
//!
//! [`read`] accepts only what [`write`] writes, so a tree that reads is one
//! whose digest is its content's.
//!
//! **Nobody else writes the tree while it is read or made.** [`write`] lists
//! the tree, then opens each file by its path; [`read`] makes each entry by
//! its path. A link swapped in between, for a directory above an entry,
//! would be followed. So the builder packs a work tree only after every
//! process of the agent's and the recipe's has exited, and unpacks one
//! before the agent starts (builder.md). Within that, "never followed"
//! holds; as a second line, a file is opened without following a link at
//! its own name, and is written only if what was opened is a regular file
//! of the size listed.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::names::check_path;

const BLOCK: usize = 512;
const NAME: usize = 100;
const PREFIX: usize = 155;
/// The largest file ustar's 11 octal digits can say: 8 GiB less a byte.
pub const MAX_FILE: u64 = 0o777_7777_7777;

/// What went wrong making or reading a tree.
#[derive(Debug)]
pub enum TreeError {
    /// The tree holds something the form cannot say: a link, a special
    /// file, a path that breaks the rules or does not fit, a file too large.
    Refused(String),
    /// An archive that is not one [`write`] would write.
    NotCanonical(String),
    /// Reading or writing failed.
    Io(io::Error),
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TreeError::Refused(why) => write!(f, "tree refused: {why}"),
            TreeError::NotCanonical(why) => write!(f, "not a canonical source tree: {why}"),
            TreeError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TreeError {}

impl From<io::Error> for TreeError {
    fn from(e: io::Error) -> TreeError {
        TreeError::Io(e)
    }
}

fn refused(why: impl Into<String>) -> TreeError {
    TreeError::Refused(why.into())
}

fn not_canonical(why: impl Into<String>) -> TreeError {
    TreeError::NotCanonical(why.into())
}

/// One entry of a tree, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its path from the root, without a trailing `/`.
    pub path: String,
    /// A directory, or a file of this many bytes.
    pub kind: EntryKind,
    /// For a file, whether it is executable (mode `0755`).
    pub executable: bool,
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A directory.
    Dir,
    /// A regular file of this many bytes.
    File(u64),
}

/// The entries under `root`, in the order they are written. `skip` is asked
/// about each path before it is looked at, with whether it is a directory;
/// a skipped directory is not entered.
pub fn entries(root: &Path, skip: &dyn Fn(&str, bool) -> bool) -> Result<Vec<Entry>, TreeError> {
    let mut out = Vec::new();
    walk(root, "", skip, &mut out)?;
    out.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut folded = HashSet::new();
    for e in &out {
        if !folded.insert(e.path.to_lowercase()) {
            return Err(refused(format!(
                "{} differs from another path only in case",
                e.path
            )));
        }
    }
    Ok(out)
}

fn walk(
    dir: &Path,
    at: &str,
    skip: &dyn Fn(&str, bool) -> bool,
    out: &mut Vec<Entry>,
) -> Result<(), TreeError> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| refused(format!("{at}/{name:?} is not UTF-8")))?;
        let path = if at.is_empty() {
            name.to_owned()
        } else {
            format!("{at}/{name}")
        };
        // Never follows a link: the type is the entry's own.
        let meta = fs::symlink_metadata(item.path())?;
        let ty = meta.file_type();
        if skip(&path, ty.is_dir()) {
            continue;
        }
        check_path(&path).map_err(refused)?;
        if ty.is_dir() {
            fits(&format!("{path}/"))?;
            out.push(Entry {
                path: path.clone(),
                kind: EntryKind::Dir,
                executable: true,
            });
            walk(&item.path(), &path, skip, out)?;
        } else if ty.is_file() {
            fits(&path)?;
            if meta.len() > MAX_FILE {
                return Err(refused(format!(
                    "{path} is {} bytes, over ustar's {MAX_FILE}",
                    meta.len()
                )));
            }
            out.push(Entry {
                path,
                kind: EntryKind::File(meta.len()),
                executable: executable(&meta),
            });
        } else {
            return Err(refused(format!(
                "{path} is a symbolic link or a special file"
            )));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn executable(meta: &fs::Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &fs::Metadata) -> bool {
    false
}

/// Splits a ustar name into its prefix and name fields, or says it does not
/// fit. The split is at the last `/` that leaves both parts within their
/// fields, so a name that fits is always split the same way.
fn split(name: &str) -> Option<(&str, &str)> {
    if name.len() <= NAME {
        return Some(("", name));
    }
    // The prefix may not end the name: a directory's trailing `/` stays.
    let body = name.strip_suffix('/').unwrap_or(name);
    body.rmatch_indices('/')
        .map(|(i, _)| i)
        .find(|&i| i <= PREFIX && name.len() - i - 1 <= NAME && i > 0)
        .map(|i| (&name[..i], &name[i + 1..]))
}

fn fits(name: &str) -> Result<(), TreeError> {
    split(name).map(|_| ()).ok_or_else(|| {
        refused(format!(
            "{name} does not fit ustar's fields (a name of at most {NAME} bytes after a prefix of at most {PREFIX})"
        ))
    })
}

fn octal(field: &mut [u8], n: u64) {
    let digits = field.len() - 1;
    let s = format!("{n:0digits$o}");
    field[..digits].copy_from_slice(s.as_bytes());
    field[digits] = 0;
}

/// The header block of `entry`, or `None` if its path does not fit ustar's
/// fields.
fn header(entry: &Entry) -> Option<[u8; BLOCK]> {
    let mut h = [0u8; BLOCK];
    let name = match entry.kind {
        EntryKind::Dir => format!("{}/", entry.path),
        EntryKind::File(_) => entry.path.clone(),
    };
    let (prefix, name) = split(&name)?;
    h[..name.len()].copy_from_slice(name.as_bytes());
    let mode = if entry.executable { 0o755 } else { 0o644 };
    octal(&mut h[100..108], mode);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    let size = match entry.kind {
        EntryKind::Dir => 0,
        EntryKind::File(size) => size,
    };
    octal(&mut h[124..136], size);
    octal(&mut h[136..148], 0);
    h[156] = match entry.kind {
        EntryKind::Dir => b'5',
        EntryKind::File(_) => b'0',
    };
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    octal(&mut h[329..337], 0);
    octal(&mut h[337..345], 0);
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    // The checksum is taken with its own field as spaces.
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    octal(&mut h[148..155], u64::from(sum));
    h[155] = b' ';
    Some(h)
}

/// Writes the tree under `root` to `out` as a canonical ustar, and returns
/// its entries. A file that changes size while it is read is refused.
pub fn write(
    root: &Path,
    skip: &dyn Fn(&str, bool) -> bool,
    out: &mut dyn Write,
) -> Result<Vec<Entry>, TreeError> {
    let entries = entries(root, skip)?;
    write_entries(root, &entries, out)?;
    Ok(entries)
}

/// Writes `entries`, as [`entries`] listed them under `root`.
fn write_entries(root: &Path, entries: &[Entry], out: &mut dyn Write) -> Result<(), TreeError> {
    for e in entries {
        let h = header(e).ok_or_else(|| refused(format!("{} does not fit ustar", e.path)))?;
        out.write_all(&h)?;
        if let EntryKind::File(size) = e.kind {
            let mut file = open_listed(&root.join(&e.path)).map_err(|err| {
                if is_link_refused(&err) {
                    refused(format!(
                        "{} became a symbolic link after it was listed",
                        e.path
                    ))
                } else {
                    TreeError::Io(err)
                }
            })?;
            let opened = file.metadata()?;
            if !opened.is_file() || opened.len() != size {
                return Err(refused(format!("{} changed while it was read", e.path)));
            }
            let copied = io::copy(&mut (&mut file).take(size), out)?;
            let mut more = [0u8; 1];
            if copied != size || file.read(&mut more)? != 0 {
                return Err(refused(format!("{} changed while it was read", e.path)));
            }
            out.write_all(&[0u8; BLOCK][..pad(size)])?;
        }
    }
    out.write_all(&[0u8; 2 * BLOCK])?;
    Ok(())
}

/// Opens a listed file for reading, refusing a link at its name, and
/// without waiting on a pipe put there since it was listed.
#[cfg(unix)]
fn open_listed(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_listed(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

/// Whether opening failed because the name is a link (`O_NOFOLLOW`).
#[cfg(unix)]
fn is_link_refused(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
fn is_link_refused(_: &io::Error) -> bool {
    false
}

fn pad(size: u64) -> usize {
    (BLOCK - (size % BLOCK as u64) as usize) % BLOCK
}

/// Reads a canonical ustar and makes its tree under `dest`, which must be an
/// empty directory. Anything [`write`] would not have written is refused
/// before it is made: so a tree read here is the tree whose digest the blob
/// has.
pub fn read(input: &mut dyn Read, dest: &Path) -> Result<Vec<Entry>, TreeError> {
    if fs::read_dir(dest)?.next().is_some() {
        return Err(refused(format!("{} is not empty", dest.display())));
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut dirs = HashSet::new();
    let mut folded = HashSet::new();
    loop {
        let mut h = [0u8; BLOCK];
        input.read_exact(&mut h)?;
        if h == [0u8; BLOCK] {
            input.read_exact(&mut h)?;
            if h != [0u8; BLOCK] {
                return Err(not_canonical("one zero block where the end needs two"));
            }
            let mut more = [0u8; 1];
            if input.read(&mut more)? != 0 {
                return Err(not_canonical("bytes after the end"));
            }
            return Ok(entries);
        }
        let entry = parse(&h)?;
        if let Some(last) = entries.last()
            && last.path.as_bytes() >= entry.path.as_bytes()
        {
            return Err(not_canonical(format!(
                "{} comes after {}, out of order or twice",
                entry.path, last.path
            )));
        }
        if let Some((parent, _)) = entry.path.rsplit_once('/')
            && !dirs.contains(parent)
        {
            return Err(not_canonical(format!(
                "{} is in a directory the tree does not have",
                entry.path
            )));
        }
        if !folded.insert(entry.path.to_lowercase()) {
            return Err(not_canonical(format!(
                "{} differs from another path only in case",
                entry.path
            )));
        }
        let at = dest.join(&entry.path);
        match entry.kind {
            EntryKind::Dir => {
                fs::create_dir(&at)?;
                dirs.insert(entry.path.clone());
            }
            EntryKind::File(size) => {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&at)?;
                let copied = io::copy(&mut input.take(size), &mut file)?;
                if copied != size {
                    return Err(not_canonical(format!("{} is cut short", entry.path)));
                }
                let mut padding = vec![0u8; pad(size)];
                input.read_exact(&mut padding)?;
                if padding.iter().any(|&b| b != 0) {
                    return Err(not_canonical(format!(
                        "the padding after {} is not zero",
                        entry.path
                    )));
                }
                #[cfg(unix)]
                if entry.executable {
                    fs::set_permissions(&at, fs::Permissions::from_mode(0o755))?;
                }
            }
        }
        entries.push(entry);
    }
}

/// Reads a header, and accepts it only if [`header`] would write exactly
/// these bytes for the entry it describes.
fn parse(h: &[u8; BLOCK]) -> Result<Entry, TreeError> {
    let text = |field: &[u8], what: &str| {
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        std::str::from_utf8(&field[..end])
            .map(str::to_owned)
            .map_err(|_| not_canonical(format!("the {what} field is not UTF-8")))
    };
    let name = text(&h[..NAME], "name")?;
    let prefix = text(&h[345..345 + PREFIX], "prefix")?;
    let full = if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    };
    let size_field = text(&h[124..135], "size")?;
    let size = u64::from_str_radix(&size_field, 8)
        .map_err(|_| not_canonical(format!("size {size_field:?} is not octal")))?;
    let mode_field = text(&h[100..107], "mode")?;
    let (kind, path) = match h[156] {
        b'5' => match full.strip_suffix('/') {
            Some(path) => (EntryKind::Dir, path.to_owned()),
            None => return Err(not_canonical(format!("directory {full} has no trailing /"))),
        },
        b'0' => (EntryKind::File(size), full.clone()),
        other => {
            return Err(not_canonical(format!(
                "{full} has type {:?}, not a file or a directory",
                other as char
            )));
        }
    };
    check_path(&path).map_err(not_canonical)?;
    // A directory is always 0755, so one that says otherwise is refused below.
    let entry = Entry {
        path,
        kind,
        executable: matches!(kind, EntryKind::Dir) || mode_field == "0000755",
    };
    // A path that cannot be split is not one this form gives, whatever the
    // fields hold: refused, never a panic.
    if header(&entry).is_none_or(|canonical| canonical != *h) {
        return Err(not_canonical(format!(
            "the header of {} is not the one this tree's form gives it",
            entry.path
        )));
    }
    Ok(entry)
}

#[cfg(all(test, unix))]
mod tests;
