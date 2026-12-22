//! The program, where it stops before it has done anything.

use std::process::Command;

/// Two pages at one host name would share what a browser keeps for it.
#[test]
fn it_does_not_start_with_two_pages_at_one_host_name() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("setup.toml");
    let text = "state = \"state\"\ngateway = \"gateway\"\n[pages]\n\
                setup = [\"https://home.example\"]\npage = [\"https://home.example:8443\"]\n";
    std::fs::write(&config, text).unwrap();
    let ended = Command::new(env!("CARGO_BIN_EXE_kuri-pub-setup"))
        .arg(&config)
        .output()
        .unwrap();
    let said = String::from_utf8(ended.stderr).unwrap();
    assert!(!ended.status.success(), "{said}");
    assert!(
        said.contains("setup and page are both at home.example"),
        "{said}"
    );
    assert!(!dir.path().join("state").exists(), "nothing was begun");
}
