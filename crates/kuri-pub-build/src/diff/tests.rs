use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn put(root: &Path, path: &str, bytes: &[u8]) {
    let p = root.join(path);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

fn exec(root: &Path, path: &str) {
    fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o755)).unwrap();
}

/// A base and a change of it touching every kind of section.
fn pair() -> (tempfile::TempDir, tempfile::TempDir) {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let lines: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    for root in [a.path(), b.path()] {
        put(root, "same.txt", b"unchanged\n");
        put(root, "front/main.dart", lines.as_bytes());
        put(root, "run.sh", b"#!/bin/sh\necho hi\n");
        put(root, "img.png", &[0x89, b'P', b'N', b'G', 0, 1]);
    }
    put(a.path(), "gone.txt", b"bye\n");
    put(b.path(), "front/new.dart", b"new\n");
    put(
        b.path(),
        "front/main.dart",
        lines.replace("line 10\n", "line ten\n").as_bytes(),
    );
    put(b.path(), "noeol.txt", b"no newline");
    put(a.path(), "noeol.txt", b"no newline at all");
    exec(b.path(), "run.sh");
    (a, b)
}

#[test]
fn the_sections_say_what_changed() {
    let (a, b) = pair();
    let d = String::from_utf8(diff_trees(a.path(), b.path()).unwrap()).unwrap();
    let heads: Vec<&str> = d.lines().filter(|l| l.starts_with("diff --git")).collect();
    assert_eq!(
        heads,
        [
            "diff --git a/front/main.dart b/front/main.dart",
            "diff --git a/front/new.dart b/front/new.dart",
            "diff --git a/gone.txt b/gone.txt",
            "diff --git a/noeol.txt b/noeol.txt",
            "diff --git a/run.sh b/run.sh",
        ]
    );
    assert!(d.contains("new file mode 100644\n--- /dev/null\n+++ b/front/new.dart\n"));
    assert!(d.contains("deleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n"));
    assert!(d.contains("diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n"));
    assert!(d.contains("-line 10\n+line ten\n"));
    // Three lines of context, not the whole file.
    assert!(d.contains(" line 7\n") && !d.contains(" line 6\n"));
    assert!(d.contains("\\ No newline at end of file"));
}

#[test]
fn git_applies_it_and_gets_the_new_tree() {
    let (a, b) = pair();
    let d = diff_trees(a.path(), b.path()).unwrap();
    let work = tempfile::tempdir().unwrap();
    let copy = Command::new("cp")
        .arg("-a")
        .arg(format!("{}/.", a.path().display()))
        .arg(work.path())
        .status()
        .unwrap();
    assert!(copy.success());
    let patch = work.path().join("..").join(format!(
        "{}.patch",
        work.path().file_name().unwrap().to_str().unwrap()
    ));
    fs::write(&patch, &d).unwrap();
    let out = Command::new("git")
        .args(["apply", "-p1"])
        .arg(&patch)
        .current_dir(work.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", work.path())
        .output();
    fs::remove_file(&patch).unwrap();
    let Ok(out) = out else { return };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let again = diff_trees(work.path(), b.path()).unwrap();
    assert!(again.is_empty(), "{}", String::from_utf8_lossy(&again));
}

#[test]
fn binary_files_are_named_not_carried() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    put(a.path(), "img.png", &[0x89, 0, 1]);
    put(b.path(), "img.png", &[0x89, 0, 2]);
    put(b.path(), "latin1.txt", &[b'a', 0xe9]);
    // Valid UTF-8, but a NUL makes it binary.
    put(b.path(), "zero.txt", b"a\0b\n");
    let d = String::from_utf8(diff_trees(a.path(), b.path()).unwrap()).unwrap();
    assert!(d.contains("Binary files a/img.png and b/img.png differ\n"));
    assert!(d.contains("new file mode 100644\nBinary files /dev/null and b/latin1.txt differ\n"));
    assert!(d.contains("Binary files /dev/null and b/zero.txt differ\n"));
    assert!(!d.contains("---"));
}

#[test]
fn the_same_trees_give_the_same_bytes_and_equal_trees_nothing() {
    let (a, b) = pair();
    assert_eq!(
        diff_trees(a.path(), b.path()).unwrap(),
        diff_trees(a.path(), b.path()).unwrap()
    );
    assert!(diff_trees(a.path(), a.path()).unwrap().is_empty());
    // An empty directory added is not a change a diff can carry.
    fs::create_dir(b.path().join("empty")).unwrap();
    let (c, _) = pair();
    fs::create_dir(c.path().join("empty")).unwrap();
    assert!(diff_trees(a.path(), c.path()).unwrap().is_empty());
}

#[test]
fn a_link_is_refused() {
    let (a, b) = pair();
    std::os::unix::fs::symlink("/etc/passwd", b.path().join("pw")).unwrap();
    assert!(matches!(
        diff_trees(a.path(), b.path()),
        Err(TreeError::Refused(_))
    ));
}
