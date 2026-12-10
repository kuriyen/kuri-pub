//! The archive BG3 Mod Manager imports a load order and its mods from
//! ("Import Order & Mods from Archive"), in the form its own "Export Order
//! to Archive" writes: a zip holding, at its top, the order as
//! `<name>.json` and each mod's package under its own file name.
//!
//! BG3 Mod Manager copies every `.pak` in the archive into the game's
//! `Mods` folder and adds each `.json` as a load order named after the
//! file. An order is `{"Order": [{"UUID": …, "Name": …}, …]}`, first loaded
//! first; a mod is matched by UUID alone, the name is for people.
//!
//! The zip here stores its files as they are (packages are compressed
//! already) and dates every file 1980-01-01, so the same order and packages
//! always give the same bytes. BG3 Mod Manager reads an archive into one
//! array, so one over 2 GiB is refused rather than written.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use crate::Module;

/// The largest archive written: BG3 Mod Manager reads an archive whole
/// into one array, which .NET caps just under 2 GiB.
pub const MAX_ARCHIVE: u64 = (2 << 30) - (1 << 20);

/// The most files a zip without its 64-bit extension holds.
const MAX_FILES: usize = 0xffff;

/// A load order as BG3 Mod Manager writes one, indented as it indents.
pub fn order_json(modules: &[Module]) -> String {
    let mut out = String::from("{\n  \"Order\": [");
    for (i, m) in modules.iter().enumerate() {
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        out.push_str("    {\n      \"UUID\": ");
        json_string(&mut out, &m.uuid);
        out.push_str(",\n      \"Name\": ");
        json_string(&mut out, &m.name);
        out.push_str("\n    }");
    }
    out.push_str(if modules.is_empty() {
        "]\n}"
    } else {
        "\n  ]\n}"
    });
    out
}

fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `name` as a file name Windows accepts: each character it forbids, and
/// each control character, becomes `_`, and trailing dots and spaces go.
pub fn file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let s = s.trim_end_matches(['.', ' ']);
    if s.is_empty() {
        return "_".into();
    }
    // Windows reserves its devices' names, with any extension after them.
    let stem = s
        .split('.')
        .next()
        .unwrap_or(s)
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    {
        return format!("_{s}");
    }
    s.into()
}

/// `name` as Windows compares file names: each character in upper case
/// where that is one character, as NTFS's table of upper cases maps it
/// (so `ς` and `σ` are both `Σ`, and `ß` stays `ß`). Two names with the
/// same result are one file in a Windows folder.
pub fn windows_case(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// What a file in the archive holds.
pub enum Content<'a> {
    Bytes(&'a [u8]),
    File(&'a Path),
}

/// Writes a zip of `files`, each `(name, content)`, to `out`, and returns
/// its size. Names are as given, `/` between segments, UTF-8.
pub fn write_zip<W: Write>(out: W, files: &[(&str, Content<'_>)]) -> io::Result<u64> {
    let too_large = |why: String| io::Error::new(io::ErrorKind::InvalidInput, why);
    if files.len() > MAX_FILES {
        return Err(too_large(format!("{} files in one archive", files.len())));
    }

    // Each file's CRC and size first: a stored zip names both before the
    // file's bytes.
    let mut sums = Vec::with_capacity(files.len());
    let mut total = 22u64;
    for (name, content) in files {
        let (crc, size) = match content {
            Content::Bytes(b) => (crc32fast::hash(b), b.len() as u64),
            Content::File(p) => crc_of(p)?,
        };
        total += 30 + 46 + 2 * name.len() as u64 + size;
        if name.len() > 0xffff {
            return Err(too_large(format!("a name of {} bytes", name.len())));
        }
        sums.push((crc, size));
    }
    if total > MAX_ARCHIVE {
        return Err(too_large(format!(
            "the archive would be {total} bytes, more than the {MAX_ARCHIVE} BG3 Mod Manager reads"
        )));
    }

    let mut out = Counting(out, 0);
    let mut central = Vec::new();
    for ((name, content), &(crc, size)) in files.iter().zip(&sums) {
        let at = out.1 as u32;
        let size32 = size as u32;
        let mut head = Vec::with_capacity(30 + name.len());
        put32(&mut head, 0x0403_4b50);
        common(&mut head, crc, size32, name);
        put16(&mut head, 0); // extra
        head.extend_from_slice(name.as_bytes());
        out.write_all(&head)?;
        match content {
            Content::Bytes(b) => out.write_all(b)?,
            Content::File(p) => {
                // What is copied is summed again: a file changed since its
                // CRC was taken would make an entry no reader accepts.
                let mut summed = Summing(&mut out, crc32fast::Hasher::new());
                let mut file = File::open(p)?;
                let copied = io::copy(&mut (&mut file).take(size), &mut summed)?;
                let grew = file.read(&mut [0u8; 1])? != 0;
                if copied != size || grew || summed.1.finalize() != crc {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("{} changed while it was archived", p.display()),
                    ));
                }
            }
        }

        put32(&mut central, 0x0201_4b50);
        put16(&mut central, 20); // made by: 2.0, MS-DOS attributes
        common(&mut central, crc, size32, name);
        put16(&mut central, 0); // extra
        put16(&mut central, 0); // comment
        put16(&mut central, 0); // disk
        put16(&mut central, 0); // internal attributes
        put32(&mut central, 0); // external attributes
        put32(&mut central, at);
        central.extend_from_slice(name.as_bytes());
    }
    let central_at = out.1 as u32;
    out.write_all(&central)?;
    let mut end = Vec::with_capacity(22);
    put32(&mut end, 0x0605_4b50);
    put16(&mut end, 0);
    put16(&mut end, 0);
    put16(&mut end, files.len() as u16);
    put16(&mut end, files.len() as u16);
    put32(&mut end, central.len() as u32);
    put32(&mut end, central_at);
    put16(&mut end, 0);
    out.write_all(&end)?;
    out.flush()?;
    Ok(out.1)
}

/// The fields a local header and a central one share, from "version
/// needed" to the name's length.
fn common(b: &mut Vec<u8>, crc: u32, size: u32, name: &str) {
    put16(b, 20); // needed: 2.0
    put16(b, 0x0800); // the name is UTF-8
    put16(b, 0); // stored
    put16(b, 0); // 00:00:00
    put16(b, 0x0021); // 1980-01-01
    put32(b, crc);
    put32(b, size);
    put32(b, size);
    put16(b, name.len() as u16);
}

fn put16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn put32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn crc_of(path: &Path) -> io::Result<(u32, u64)> {
    let mut file = File::open(path)?;
    let mut hash = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((hash.finalize(), size));
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
}

struct Summing<W>(W, crc32fast::Hasher);

impl<W: Write> Write for Summing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

struct Counting<W>(W, u64);

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1 += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(uuid: &str, name: &str) -> Module {
        Module {
            uuid: uuid.into(),
            folder: name.into(),
            name: name.into(),
            version64: None,
        }
    }

    #[test]
    fn an_order_as_bg3_mod_manager_writes_it() {
        let json = order_json(&[
            module("u-1", "Better \"Camera\""),
            module("u-2", "Tweaks\\2"),
        ]);
        assert_eq!(
            json,
            "{\n  \"Order\": [\n    {\n      \"UUID\": \"u-1\",\n      \"Name\": \"Better \\\"Camera\\\"\"\n    },\n    {\n      \"UUID\": \"u-2\",\n      \"Name\": \"Tweaks\\\\2\"\n    }\n  ]\n}"
        );
        assert_eq!(order_json(&[]), "{\n  \"Order\": []\n}");
        let mut s = String::new();
        json_string(&mut s, "a\u{1}b");
        assert_eq!(s, "\"a\\u0001b\"");
    }

    #[test]
    fn names_windows_accepts() {
        assert_eq!(file_name("Evening"), "Evening");
        assert_eq!(file_name("a/b:c*?\"<>|\\d"), "a_b_c_______d");
        assert_eq!(file_name("tab\there. ."), "tab_here");
        assert_eq!(file_name(".."), "_");
        assert_eq!(file_name("夜 晚"), "夜 晚");
        assert_eq!(file_name("CON"), "_CON");
        assert_eq!(file_name("con.backup"), "_con.backup");
        assert_eq!(file_name("Com3"), "_Com3");
        assert_eq!(file_name("LPT¹"), "_LPT¹");
        assert_eq!(file_name("COM0"), "COM0");
        assert_eq!(file_name("Console"), "Console");
    }

    #[test]
    fn names_as_windows_compares_them() {
        assert_eq!(windows_case("é.pak"), windows_case("É.PAK"));
        assert_eq!(windows_case("ς.pak"), windows_case("σ.pak"));
        assert_eq!(windows_case("straße.pak"), "STRAßE.PAK");
        assert_ne!(windows_case("straße.pak"), windows_case("strasse.pak"));
    }

    /// The zip's own structure, read back field by field.
    #[test]
    fn a_zip_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let pak = dir.path().join("x.pak");
        std::fs::write(&pak, b"pak bytes").unwrap();
        let json = b"{}".to_vec();
        let mut zip = Vec::new();
        let size = write_zip(
            &mut zip,
            &[
                ("Evening.json", Content::Bytes(&json)),
                ("夜.pak", Content::File(&pak)),
            ],
        )
        .unwrap();
        assert_eq!(size, zip.len() as u64);

        let u16_at = |at: usize| u16::from_le_bytes(zip[at..at + 2].try_into().unwrap());
        let u32_at = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap());
        let end = zip.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50);
        assert_eq!(u16_at(end + 10), 2);
        let mut at = u32_at(end + 16) as usize;
        let mut read = Vec::new();
        for _ in 0..2 {
            assert_eq!(u32_at(at), 0x0201_4b50);
            assert_eq!(u16_at(at + 8), 0x0800);
            let (crc, size) = (u32_at(at + 16), u32_at(at + 20) as usize);
            let name_len = u16_at(at + 28) as usize;
            let name = std::str::from_utf8(&zip[at + 46..at + 46 + name_len])
                .unwrap()
                .to_owned();
            let local = u32_at(at + 42) as usize;
            assert_eq!(u32_at(local), 0x0403_4b50);
            assert_eq!(u32_at(local + 14), crc);
            let data_at = local + 30 + u16_at(local + 26) as usize;
            let data = zip[data_at..data_at + size].to_vec();
            assert_eq!(crc32fast::hash(&data), crc);
            read.push((name, data));
            at += 46 + name_len;
        }
        assert_eq!(
            read,
            [
                ("Evening.json".to_owned(), b"{}".to_vec()),
                ("夜.pak".to_owned(), b"pak bytes".to_vec())
            ]
        );

        // The same files give the same bytes.
        let mut again = Vec::new();
        write_zip(
            &mut again,
            &[
                ("Evening.json", Content::Bytes(&json)),
                ("夜.pak", Content::File(&pak)),
            ],
        )
        .unwrap();
        assert_eq!(again, zip);
    }
}
