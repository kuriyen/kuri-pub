//! The samples in `samples/` at the top of this repository: what its services
//! are asked and what they answer, one value a file, as the bytes are on the
//! wire. Whoever speaks to them in another language checks its own reading
//! and writing against a copy (`samples/README.md`).
//!
//! They are made here, from the contract's own types and never by hand, so
//! they say what the types say now. A plain run compares, and fails on a
//! difference. After a deliberate change, write them again with
//! `KURI_PUB_BLESS=1 cargo test -p kuri-pub --test samples`, and read the
//! difference as every reader in another language will have to: only what a
//! service adds is no work for them.
//!
//! Each app is a module with an [`App`]: its methods, its faults and its
//! samples. [`whole`] sees to it that nothing is left out.

mod drive;
mod folder;
mod library;
mod preview;
mod pub_app;
mod setup;
mod tinker;
mod whole;

use std::path::PathBuf;

use folder::{App, Folder};
use kuri_pub::told::{TOLD, Told, ToldReply};

/// Every app a page speaks to, each a folder in `samples/`.
pub const APPS: [&App; 6] = [
    &pub_app::APP,
    &library::APP,
    &drive::APP,
    &tinker::APP,
    &preview::APP,
    &setup::APP,
];

/// 2026-01-01 08:00 UTC, in milliseconds since the Unix epoch.
pub const WHEN: u64 = 1_767_254_400_000;

/// Five GiB, a size past 32 bits.
pub const LARGE: u64 = 5 << 30;

/// What a person had told their assistant.
pub fn words() -> Told {
    Told {
        text: "把按鈕改成藍色".into(),
        at: WHEN,
        cut: false,
    }
}

/// What `told` answers, of the two apps that have it alike.
pub fn told(f: &mut Folder) {
    let told = Some(words());
    f.reply(TOLD, "", &ToldReply { told });
    let told = Some(Told {
        text: "the beginning of all they said".into(),
        cut: true,
        ..words()
    });
    f.reply(TOLD, "cut", &ToldReply { told });
    f.reply(TOLD, "none", &ToldReply { told: None });
}

/// Where the samples are kept.
pub fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Text of exactly `bytes` bytes, in Chinese as far as it goes: at three
/// bytes a character, what is as long as it may be is not as many
/// characters.
pub fn longest(bytes: usize) -> String {
    let mut text = "長".repeat(bytes / 3);
    text.push_str(&"a".repeat(bytes % 3));
    assert_eq!(text.len(), bytes);
    text
}

/// A path of exactly `bytes` bytes, in folders of a length a disk can hold.
pub fn longest_path(bytes: usize) -> String {
    let mut path = String::new();
    while path.len() + 100 < bytes {
        path.push_str(&longest(99));
        path.push('/');
    }
    path.push_str(&longest(bytes - path.len()));
    assert_eq!(path.len(), bytes);
    path
}

#[test]
fn the_samples_are_what_the_types_say() {
    let bless = std::env::var_os("KURI_PUB_BLESS").is_some();
    for app in APPS {
        let at = samples().join(app.name);
        if bless {
            std::fs::create_dir_all(&at).unwrap();
        }
        for (name, bytes) in Folder::of(app).files() {
            let path = at.join(name);
            if bless {
                std::fs::write(&path, bytes).unwrap();
            }
            let kept = std::fs::read(&path).unwrap_or_else(|e| {
                panic!("{}: {e}; bless it (see main.rs)", path.display());
            });
            assert!(
                kept == *bytes,
                "{}/{name} is not what the types say now. A reader in another language \
                 has to follow, so see that this is meant, then bless it (see main.rs).\n\
                 kept: {}\n now: {}",
                app.name,
                folder::shown(&kept),
                folder::shown(bytes),
            );
        }
    }
}
