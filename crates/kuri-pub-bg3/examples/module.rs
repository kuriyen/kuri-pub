//! Prints the module each package declares.
//!
//! ```text
//! cargo run -p kuri-pub-bg3 --example module -- FILE.pak...
//! ```

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        let name = Path::new(&path)
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let read = File::open(&path).map_err(|e| e.to_string()).and_then(|f| {
            kuri_pub_bg3::module_of(BufReader::new(f), &name).map_err(|e| e.to_string())
        });
        match read {
            Ok(Some(m)) => println!(
                "{path}: {} {} folder {} version {}",
                m.uuid,
                m.name,
                m.folder,
                m.version().unwrap_or_else(|| "none".into())
            ),
            Ok(None) => println!("{path}: no meta.lsx, an override"),
            Err(e) => {
                failed = true;
                eprintln!("{path}: {e}");
            }
        }
    }
    std::process::exit(i32::from(failed));
}
