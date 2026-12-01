//! The front end's one native library.
//!
//! The Flutter app in `front/` talks to the depot through Kuri Link's Dart
//! package, whose bindings live in `kuri-link-ffi`. An app ships exactly one
//! library holding them (Kuri Link's integration guide, step 1), and this is
//! kuri-pub's: built for `wasm32-unknown-unknown` it is the module the page
//! loads (`front/build.sh`). The contract is spoken from Dart, in CBOR, as
//! `docs/contract.md` writes it down; nothing here adds to the bindings, since
//! a second generated API cannot share the library with Kuri Link's.

// Without this line the bindings' entry points are not exported.
pub use kuri_link_ffi;
