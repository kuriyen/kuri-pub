//! Reading one file out of a Baldur's Gate 3 package (`.pak`, Larian's
//! LSPK format, version 18, the one the game has used since its release).
//!
//! What is read is what LSLib's `PackageReader` reads, the reference
//! implementation the community's tools share:
//!
//! ```text
//! 0   "LSPK"                  4 bytes
//! 4   version                 u32, 18
//! 8   file list offset        u64
//! 16  file list size          u32
//! 20  flags                   u8, 0x04 = solid
//! 21  priority                u8
//! 22  MD5                     16 bytes
//! 38  parts                   u16
//!
//! at the file list offset:
//!     count                   u32
//!     compressed size         u32
//!     the entries, count × 272 bytes, compressed as one LZ4 block
//!
//! an entry:
//! 0   name                    256 bytes, UTF-8, ended by a NUL, `/` between segments
//! 256 offset, low             u32
//! 260 offset, high            u16
//! 262 part                    u8, 0 = this file
//! 263 flags                   u8, low nibble the method: 0 none, 1 zlib, 2 LZ4 block, 3 zstd
//! 264 size on disk            u32
//! 268 size uncompressed       u32
//! ```
//!
//! All little-endian. A solid package (one LZ4 stream for every file) or a
//! file stored in another part of a split package is refused rather than
//! read: mods are neither.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

const MAGIC: &[u8; 4] = b"LSPK";
const VERSION: u32 = 18;
const HEADER: usize = 40;
const ENTRY: usize = 272;
const NAME: usize = 256;
const SOLID: u8 = 0x04;

/// More entries than a mod's package holds (the largest hold a few tens of
/// thousands); a count above it is refused rather than allocated for, which
/// keeps the decompressed list under 36 MB.
const MAX_ENTRIES: u32 = 1 << 17;

/// What went wrong reading a package.
#[derive(Debug)]
pub enum PakError {
    /// Reading the bytes failed.
    Io(io::Error),
    /// Not a package of the version read here, or damaged.
    Format(String),
    /// A package this reader does not read: solid, or the file is in
    /// another part.
    Unsupported(String),
}

impl fmt::Display for PakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "reading the package: {e}"),
            Self::Format(why) => write!(f, "not a package read here: {why}"),
            Self::Unsupported(why) => write!(f, "a package not read here: {why}"),
        }
    }
}

impl std::error::Error for PakError {}

impl From<io::Error> for PakError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn format(why: impl Into<String>) -> PakError {
    PakError::Format(why.into())
}

/// A file in a package, as its entry describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The path inside the package, `/` between segments.
    pub name: String,
    offset: u64,
    part: u8,
    flags: u8,
    on_disk: u32,
    size: u32,
}

/// A package's file list.
#[derive(Debug)]
pub struct Pak<R> {
    file: R,
    entries: Vec<Entry>,
}

impl<R: Read + Seek> Pak<R> {
    /// Reads the header and the file list of the package in `file`.
    pub fn open(mut file: R) -> Result<Self, PakError> {
        let mut head = [0u8; HEADER];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut head).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => format("shorter than a header"),
            _ => PakError::Io(e),
        })?;
        if &head[0..4] != MAGIC {
            return Err(format("it does not start with LSPK"));
        }
        let version = u32_at(&head, 4);
        if version != VERSION {
            return Err(PakError::Unsupported(format!(
                "version {version}, where {VERSION} is read"
            )));
        }
        let list_at = u64::from_le_bytes(head[8..16].try_into().unwrap());
        if head[20] & SOLID != 0 {
            return Err(PakError::Unsupported("a solid package".into()));
        }

        file.seek(SeekFrom::Start(list_at))?;
        let mut counts = [0u8; 8];
        file.read_exact(&mut counts)
            .map_err(|_| format("the file list is past the end"))?;
        let count = u32_at(&counts, 0);
        let packed = u32_at(&counts, 4);
        if count > MAX_ENTRIES {
            return Err(format(format!("{count} files listed")));
        }
        let size = count as usize * ENTRY;
        // LZ4 cannot shrink a block below 1/255 of its size, so a larger
        // compressed list than the list itself can need is damage too.
        if packed as usize > size + size / 255 + 16 {
            return Err(format("the file list is larger than its entries"));
        }
        let mut list = vec![0u8; packed as usize];
        file.read_exact(&mut list)
            .map_err(|_| format("the file list is cut short"))?;
        let list = lz4_flex::block::decompress(&list, size)
            .map_err(|e| format(format!("the file list does not decompress: {e}")))?;
        if list.len() != size {
            return Err(format("the file list has the wrong size"));
        }

        let entries = list
            .chunks_exact(ENTRY)
            .filter_map(|e| {
                let end = e[..NAME].iter().position(|&b| b == 0).unwrap_or(NAME);
                let name = std::str::from_utf8(&e[..end]).ok()?.to_owned();
                Some(Entry {
                    name,
                    offset: u64::from(u32_at(e, 256)) | u64::from(u16_at(e, 260)) << 32,
                    part: e[262],
                    flags: e[263],
                    on_disk: u32_at(e, 264),
                    size: u32_at(e, 268),
                })
            })
            .collect();
        Ok(Self { file, entries })
    }

    /// The files the package holds, in the order its list gives them. An
    /// entry whose name is not UTF-8 is left out.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The contents of `entry`, refused when they would be larger than
    /// `limit` bytes.
    pub fn read(&mut self, entry: &Entry, limit: usize) -> Result<Vec<u8>, PakError> {
        if entry.part != 0 {
            return Err(PakError::Unsupported(format!(
                "{} is in part {} of a split package",
                entry.name, entry.part
            )));
        }
        let too_large = || format(format!("{} is larger than {limit} bytes", entry.name));
        let method = entry.flags & 0x0f;
        // Uncompressed, the size is the size on disk; LSLib writes 0 as the
        // uncompressed size then.
        let size = if method == 0 {
            entry.on_disk
        } else {
            entry.size
        } as usize;
        // Compression may grow a file a little, never to twice its size.
        let on_disk_limit = limit.saturating_mul(2).saturating_add(64);
        if size > limit || entry.on_disk as usize > on_disk_limit {
            return Err(too_large());
        }
        self.file.seek(SeekFrom::Start(entry.offset))?;
        let mut raw = vec![0u8; entry.on_disk as usize];
        self.file
            .read_exact(&mut raw)
            .map_err(|_| format(format!("{} is cut short", entry.name)))?;
        let bad = |e: &dyn fmt::Display| format(format!("{} does not decompress: {e}", entry.name));
        let data = match method {
            0 => raw,
            1 => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&raw, size)
                .map_err(|e| bad(&e))?,
            2 => lz4_flex::block::decompress(&raw, size).map_err(|e| bad(&e))?,
            3 => {
                let mut out = Vec::with_capacity(size);
                ruzstd::decoding::StreamingDecoder::new(raw.as_slice())
                    .map_err(|e| bad(&e))?
                    .take(size as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| bad(&e))?;
                out
            }
            other => {
                return Err(PakError::Unsupported(format!(
                    "{} is compressed by method {other}",
                    entry.name
                )));
            }
        };
        if data.len() != size {
            return Err(format(format!(
                "{} is {} bytes where its entry says {size}",
                entry.name,
                data.len()
            )));
        }
        Ok(data)
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}

/// Writing packages, for tests here and of the programs that read them:
/// the same layout, read back by [`Pak`]. Not for making mods.
#[doc(hidden)]
pub mod write {
    use super::*;

    /// A package holding `files`, each stored by `method` (0 to 3).
    pub fn pak(files: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut out = vec![0u8; HEADER];
        let mut list = Vec::new();
        for (name, data, method) in files {
            let stored = match method {
                0 => data.to_vec(),
                1 => miniz_oxide::deflate::compress_to_vec_zlib(data, 6),
                2 => lz4_flex::block::compress(data),
                3 => ruzstd::encoding::compress_to_vec(
                    *data,
                    ruzstd::encoding::CompressionLevel::Fastest,
                ),
                _ => unreachable!(),
            };
            let mut e = [0u8; ENTRY];
            e[..name.len()].copy_from_slice(name.as_bytes());
            let at = out.len() as u64;
            e[256..260].copy_from_slice(&(at as u32).to_le_bytes());
            e[260..262].copy_from_slice(&((at >> 32) as u16).to_le_bytes());
            e[263] = *method | if *method == 0 { 0 } else { 0x20 };
            e[264..268].copy_from_slice(&(stored.len() as u32).to_le_bytes());
            let size = if *method == 0 { 0 } else { data.len() as u32 };
            e[268..272].copy_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&stored);
            list.extend_from_slice(&e);
        }
        let at = out.len() as u64;
        let packed = lz4_flex::block::compress(&list);
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
        out[0..4].copy_from_slice(MAGIC);
        out[4..8].copy_from_slice(&VERSION.to_le_bytes());
        out[8..16].copy_from_slice(&at.to_le_bytes());
        let list_size = (out.len() as u64 - at) as u32;
        out[16..20].copy_from_slice(&list_size.to_le_bytes());
        out[38..40].copy_from_slice(&1u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::write::pak;
    use super::*;
    use std::io::Cursor;

    #[test]
    fn each_method_reads_back() {
        let text = b"<save>the same text, the same text, the same text</save>".repeat(20);
        let bytes = pak(&[
            ("a/none.txt", &text, 0),
            ("a/zlib.txt", &text, 1),
            ("a/lz4.txt", &text, 2),
            ("a/zstd.txt", &text, 3),
            ("empty", b"", 0),
        ]);
        let mut p = Pak::open(Cursor::new(bytes)).unwrap();
        let names: Vec<_> = p.entries().iter().map(|e| e.name.clone()).collect();
        assert_eq!(
            names,
            [
                "a/none.txt",
                "a/zlib.txt",
                "a/lz4.txt",
                "a/zstd.txt",
                "empty"
            ]
        );
        for e in p.entries().to_vec() {
            let want: &[u8] = if e.name == "empty" { b"" } else { &text };
            assert_eq!(p.read(&e, 1 << 20).unwrap(), want, "{}", e.name);
        }
    }

    #[test]
    fn what_is_refused() {
        let good = pak(&[("x", b"hello", 2)]);

        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(matches!(
            Pak::open(Cursor::new(bad)),
            Err(PakError::Format(_))
        ));

        let mut v16 = good.clone();
        v16[4] = 16;
        assert!(matches!(
            Pak::open(Cursor::new(v16)),
            Err(PakError::Unsupported(_))
        ));

        let mut solid = good.clone();
        solid[20] = SOLID;
        assert!(matches!(
            Pak::open(Cursor::new(solid)),
            Err(PakError::Unsupported(_))
        ));

        assert!(matches!(
            Pak::open(Cursor::new(&good[..20])),
            Err(PakError::Format(_))
        ));
        assert!(matches!(
            Pak::open(Cursor::new(&good[..good.len() - 3])),
            Err(PakError::Format(_))
        ));

        let mut huge = good.clone();
        let at = u64::from_le_bytes(huge[8..16].try_into().unwrap()) as usize;
        huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            Pak::open(Cursor::new(huge)),
            Err(PakError::Format(_))
        ));

        let mut p = Pak::open(Cursor::new(good)).unwrap();
        let e = p.entries()[0].clone();
        assert_eq!(p.read(&e, usize::MAX).unwrap(), b"hello");
        assert!(matches!(p.read(&e, 4), Err(PakError::Format(_))));
        let mut split = e.clone();
        split.part = 1;
        assert!(matches!(
            p.read(&split, 1 << 20),
            Err(PakError::Unsupported(_))
        ));
        let mut odd = e;
        odd.flags = 7;
        assert!(matches!(
            p.read(&odd, 1 << 20),
            Err(PakError::Unsupported(_))
        ));
    }
}
