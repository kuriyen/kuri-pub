//! Baldur's Gate 3 mods, kind `mod.bg3` in a depot: what a mod's package
//! says about itself.
//!
//! A mod is a package (`.pak`) holding `Mods/<folder>/meta.lsx`, which
//! declares the module: its UUID, folder, name and version. The game, and
//! BG3 Mod Manager, know a mod by that UUID alone, so a load order is a list
//! of UUIDs. [`module_of`] reads it from a package.

pub mod archive;
pub mod meta;
pub mod pak;

use std::fmt;
use std::io::{Read, Seek};

pub use meta::Module;
use pak::{Pak, PakError};

/// The most a `meta.lsx` may be; real ones are a few kilobytes.
const META_LIMIT: usize = 1 << 20;

/// Why a package's module could not be read.
#[derive(Debug)]
pub enum Error {
    Pak(PakError),
    Meta(meta::MetaError),
    /// `meta.lsx` is not UTF-8.
    NotText,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pak(e) => e.fmt(f),
            Self::Meta(e) => e.fmt(f),
            Self::NotText => f.write_str("meta.lsx is not UTF-8 text"),
        }
    }
}

impl std::error::Error for Error {}

impl From<PakError> for Error {
    fn from(e: PakError) -> Self {
        Self::Pak(e)
    }
}

/// The module the package in `file` declares, or `None` for a package with
/// no `meta.lsx`, which the game loads as an override of its own files
/// rather than as a module, and a load order does not name.
///
/// `pak_name` is the package's file name. A package holding several
/// `Mods/<folder>/meta.lsx` declares the first, unless a later one's folder
/// is part of the package's name: BG3 Mod Manager's rule, kept so that both
/// read the same module.
pub fn module_of<R: Read + Seek>(file: R, pak_name: &str) -> Result<Option<Module>, Error> {
    let mut pak = Pak::open(file)?;
    let mut chosen: Option<pak::Entry> = None;
    for e in pak.entries() {
        let Some(folder) = meta_folder(&e.name) else {
            continue;
        };
        if chosen.is_none() {
            chosen = Some(e.clone());
        } else if pak_name.contains(folder) {
            chosen = Some(e.clone());
            break;
        }
    }
    let Some(entry) = chosen else {
        return Ok(None);
    };
    let bytes = pak.read(&entry, META_LIMIT)?;
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .map_err(|_| Error::NotText)?;
    meta::parse(text).map(Some).map_err(Error::Meta)
}

/// The folder of `name` when it is a module's `Mods/<folder>/meta.lsx`,
/// compared without regard to case as BG3 Mod Manager compares it.
fn meta_folder(name: &str) -> Option<&str> {
    let mut parts = name.split('/');
    let (mods, folder, file) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none()
        && mods.eq_ignore_ascii_case("Mods")
        && !folder.is_empty()
        && file.eq_ignore_ascii_case("meta.lsx"))
    .then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pak::write::pak;
    use std::io::Cursor;

    fn meta(uuid: &str, folder: &str) -> String {
        format!(
            r#"<save><node id="ModuleInfo"><attribute id="Folder" value="{folder}"/>
            <attribute id="Name" value="{folder} mod"/><attribute id="UUID" value="{uuid}"/>
            <attribute id="Version64" value="36028797018963968"/></node></save>"#
        )
    }

    #[test]
    fn a_mod_declares_its_module() {
        let m = meta("u-1", "Camera");
        let bytes = pak(&[
            ("Public/Camera/Stats/x.txt", b"stats", 2),
            ("Mods/Camera/meta.lsx", m.as_bytes(), 2),
        ]);
        let got = module_of(Cursor::new(bytes), "Camera.pak")
            .unwrap()
            .unwrap();
        assert_eq!(
            (got.uuid.as_str(), got.folder.as_str(), got.name.as_str()),
            ("u-1", "Camera", "Camera mod")
        );
        assert_eq!(got.version().as_deref(), Some("1.0.0.0"));
    }

    #[test]
    fn a_byte_order_mark_is_passed_over() {
        let m = format!("\u{feff}{}", meta("u-1", "Camera"));
        let bytes = pak(&[("MODS/Camera/META.LSX", m.as_bytes(), 0)]);
        assert_eq!(
            module_of(Cursor::new(bytes), "x.pak")
                .unwrap()
                .unwrap()
                .uuid,
            "u-1"
        );
    }

    #[test]
    fn no_meta_is_an_override() {
        let bytes = pak(&[
            ("Public/Shared/x.txt", b"x", 0),
            ("Mods/meta.lsx", b"not a module's", 0),
            ("Mods/A/B/meta.lsx", b"nor this", 0),
        ]);
        assert_eq!(module_of(Cursor::new(bytes), "x.pak").unwrap(), None);
    }

    #[test]
    fn several_metas_the_pak_name_chooses() {
        let (a, b, c) = (
            meta("u-a", "Alpha"),
            meta("u-b", "Beta"),
            meta("u-c", "Gamma"),
        );
        let files: [(&str, &[u8], u8); 3] = [
            ("Mods/Alpha/meta.lsx", a.as_bytes(), 2),
            ("Mods/Beta/meta.lsx", b.as_bytes(), 1),
            ("Mods/Gamma/meta.lsx", c.as_bytes(), 3),
        ];
        let read = |name: &str| {
            module_of(Cursor::new(pak(&files)), name)
                .unwrap()
                .unwrap()
                .uuid
        };
        assert_eq!(read("Gamma_Patch.pak"), "u-c");
        assert_eq!(read("Beta.pak"), "u-b");
        assert_eq!(read("Other.pak"), "u-a");
    }

    #[test]
    fn a_broken_meta_is_an_error() {
        let bytes = pak(&[("Mods/A/meta.lsx", b"<save/>", 0)]);
        assert!(matches!(
            module_of(Cursor::new(bytes), "A.pak"),
            Err(Error::Meta(_))
        ));
        let bytes = pak(&[("Mods/A/meta.lsx", b"\xff\xfe<", 0)]);
        assert!(matches!(
            module_of(Cursor::new(bytes), "A.pak"),
            Err(Error::NotText)
        ));
        assert!(matches!(
            module_of(Cursor::new(b"nope".to_vec()), "A.pak"),
            Err(Error::Pak(_))
        ));
    }
}
