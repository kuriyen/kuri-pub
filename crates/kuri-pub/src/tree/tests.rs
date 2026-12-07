use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn none(_: &str, _: bool) -> bool {
    false
}

/// A small tree: nested directories, an empty one, an executable, a file
/// whose name sorts between a directory and what it holds.
fn sample(root: &Path) {
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir(root.join("empty")).unwrap();
    fs::write(root.join("a/b/deep.txt"), b"deep").unwrap();
    fs::write(root.join("a-z"), b"between").unwrap();
    fs::write(root.join("kuri-pub.build"), b"build = \"true\"\n").unwrap();
    fs::write(root.join("run.sh"), vec![b'x'; 1000]).unwrap();
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o700)).unwrap();
}

fn archive(root: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    write(root, &none, &mut out).unwrap();
    out
}

#[test]
fn the_same_tree_gives_the_same_bytes() {
    let one = tempfile::tempdir().unwrap();
    sample(one.path());
    let two = tempfile::tempdir().unwrap();
    sample(two.path());
    // Different times, permissions beyond the execute bit, and creation order.
    fs::set_permissions(two.path().join("a-z"), fs::Permissions::from_mode(0o600)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(two.path().join("a/b/deep.txt"), b"deep").unwrap();
    let bytes = archive(one.path());
    assert_eq!(bytes, archive(two.path()));
    assert_eq!(bytes.len() % BLOCK, 0);
    assert_eq!(bytes[bytes.len() - 2 * BLOCK..], [0u8; 2 * BLOCK]);
    let paths: Vec<_> = entries(one.path(), &none)
        .unwrap()
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(
        paths,
        [
            "a",
            "a-z",
            "a/b",
            "a/b/deep.txt",
            "empty",
            "kuri-pub.build",
            "run.sh"
        ]
    );
}

#[test]
fn a_tree_reads_back_as_it_was() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    let bytes = archive(src.path());
    let dest = tempfile::tempdir().unwrap();
    let read_back = read(&mut &bytes[..], dest.path()).unwrap();
    assert_eq!(read_back, entries(src.path(), &none).unwrap());
    assert_eq!(fs::read(dest.path().join("a/b/deep.txt")).unwrap(), b"deep");
    assert_eq!(
        fs::read(dest.path().join("run.sh")).unwrap(),
        vec![b'x'; 1000]
    );
    let mode = |p: &str| {
        fs::metadata(dest.path().join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o111
    };
    assert_ne!(mode("run.sh"), 0);
    assert_eq!(mode("a-z"), 0);
    // And again from what was read: the same bytes.
    assert_eq!(archive(dest.path()), bytes);
}

#[test]
fn tar_reads_it() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    let file = src.path().join("..").join(format!(
        "{}.tar",
        src.path().file_name().unwrap().to_str().unwrap()
    ));
    fs::write(&file, archive(src.path())).unwrap();
    let out = Command::new("tar").arg("-tvf").arg(&file).output();
    fs::remove_file(&file).unwrap();
    let Ok(out) = out else {
        eprintln!("no tar here; skipped");
        return;
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let listing = String::from_utf8(out.stdout).unwrap();
    assert!(listing.contains("a/b/deep.txt"), "{listing}");
    assert!(listing.contains("rwxr-xr-x 0/0"), "{listing}");
    assert_eq!(listing.lines().count(), 7, "{listing}");
}

#[test]
fn links_and_special_files_are_refused() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    std::os::unix::fs::symlink("run.sh", src.path().join("link")).unwrap();
    let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
    assert!(matches!(e, TreeError::Refused(_)), "{e}");
    // Skipped, it is not looked at.
    write(src.path(), &|p, _| p == "link", &mut Vec::new()).unwrap();
    fs::remove_file(src.path().join("link")).unwrap();
    let fifo = src.path().join("pipe");
    let made = Command::new("mkfifo").arg(&fifo).status();
    if made.is_ok_and(|s| s.success()) {
        let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
        assert!(matches!(e, TreeError::Refused(_)), "{e}");
    }
}

#[test]
fn a_skipped_directory_is_not_entered() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    fs::create_dir(src.path().join("target")).unwrap();
    std::os::unix::fs::symlink("/", src.path().join("target/root")).unwrap();
    let got = entries(src.path(), &|p, dir| dir && p == "target").unwrap();
    assert!(got.iter().all(|e| !e.path.starts_with("target")));
}

#[test]
fn long_paths_use_the_prefix_or_are_refused() {
    let src = tempfile::tempdir().unwrap();
    // Each segment short, the whole over 100 bytes: the prefix holds the front.
    let dir = format!("{}/{}", "d".repeat(60), "e".repeat(60));
    fs::create_dir_all(src.path().join(&dir)).unwrap();
    fs::write(src.path().join(&dir).join("f"), b"").unwrap();
    let bytes = archive(src.path());
    let dest = tempfile::tempdir().unwrap();
    read(&mut &bytes[..], dest.path()).unwrap();
    assert!(dest.path().join(&dir).join("f").exists());

    // A directory of one segment of 100 bytes cannot be: with its `/` it is
    // 101, and there is nowhere to split it.
    let src = tempfile::tempdir().unwrap();
    fs::create_dir(src.path().join("d".repeat(100))).unwrap();
    let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("does not fit"), "{e}");

    // A last segment over 100 bytes cannot be split.
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("n".repeat(101)), b"").unwrap();
    let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("does not fit"), "{e}");
    // Listing alone refuses it too, for whoever lists without writing.
    let e = entries(src.path(), &none).unwrap_err();
    assert!(e.to_string().contains("does not fit"), "{e}");
}

#[test]
fn a_bad_name_is_refused() {
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("con"), b"").unwrap();
    fs::write(src.path().join("a:b"), b"").unwrap();
    let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
    assert!(matches!(e, TreeError::Refused(_)), "{e}");
}

/// Changes one header field and puts the checksum right, so only the field
/// is wrong.
fn edit(bytes: &mut [u8], at: usize, field: std::ops::Range<usize>, value: &[u8]) {
    let h = &mut bytes[at..at + BLOCK];
    h[field.start..field.start + value.len()].copy_from_slice(value);
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
}

fn refused_read(bytes: &[u8]) -> TreeError {
    let dest = tempfile::tempdir().unwrap();
    read(&mut &bytes[..], dest.path()).unwrap_err()
}

#[test]
fn reading_takes_only_the_canonical_form() {
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("a"), b"one").unwrap();
    fs::write(src.path().join("b"), b"two").unwrap();
    let good = archive(src.path());
    let canon = |e: TreeError| assert!(matches!(e, TreeError::NotCanonical(_)), "{e}");

    // A modification time.
    let mut b = good.clone();
    edit(&mut b, 0, 136..147, b"00000000001");
    canon(refused_read(&b));
    // An owner.
    let mut b = good.clone();
    edit(&mut b, 0, 108..115, b"0001750");
    canon(refused_read(&b));
    // A symbolic link.
    let mut b = good.clone();
    edit(&mut b, 0, 156..157, b"2");
    canon(refused_read(&b));
    // A directory that is not 0755.
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("d")).unwrap();
    let mut b = archive(dir.path());
    edit(&mut b, 0, 100..107, b"0000644");
    canon(refused_read(&b));
    // Out of order: b's entry first.
    let mut b = good[2 * BLOCK..4 * BLOCK].to_vec();
    b.extend_from_slice(&good[..2 * BLOCK]);
    b.extend_from_slice(&good[4 * BLOCK..]);
    canon(refused_read(&b));
    // The same entry twice.
    let mut b = good[..2 * BLOCK].to_vec();
    b.extend_from_slice(&good);
    canon(refused_read(&b));
    // A file in a directory the tree does not have.
    let mut b = good.clone();
    edit(&mut b, 0, 0..3, b"x/a");
    canon(refused_read(&b));
    // Padding that is not zero.
    let mut b = good.clone();
    b[BLOCK + 10] = 1;
    canon(refused_read(&b));
    // Bytes after the end, and an end of one block.
    let mut b = good.clone();
    b.push(0);
    canon(refused_read(&b));
    let mut b = good[..good.len() - BLOCK].to_vec();
    b.extend_from_slice(&[1u8; BLOCK]);
    canon(refused_read(&b));
    // A wrong checksum.
    let mut b = good.clone();
    b[148] = b'7';
    canon(refused_read(&b));
    // Cut short.
    assert!(matches!(
        refused_read(&good[..BLOCK + 2]),
        TreeError::Io(_) | TreeError::NotCanonical(_)
    ));
}

#[test]
fn reading_needs_an_empty_directory() {
    let src = tempfile::tempdir().unwrap();
    fs::write(src.path().join("a"), b"one").unwrap();
    let bytes = archive(src.path());
    let e = read(&mut &bytes[..], src.path()).unwrap_err();
    assert!(matches!(e, TreeError::Refused(_)), "{e}");
}

#[test]
fn a_file_that_changes_size_while_written_is_refused() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    let listed = entries(src.path(), &none).unwrap();
    fs::write(src.path().join("a-z"), b"longer than it was").unwrap();
    let e = write_entries(src.path(), &listed, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("changed while it was read"), "{e}");
    fs::write(src.path().join("a-z"), b"short").unwrap();
    let e = write_entries(src.path(), &listed, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("changed while it was read"), "{e}");
}

#[test]
fn a_header_no_split_could_give_is_refused_not_a_panic() {
    // A directory whose whole name is in the prefix: 100 bytes, one
    // segment, and an empty name field. With its `/` it is 101 bytes and
    // cannot be split.
    let mut h = [0u8; BLOCK];
    h[345..445].copy_from_slice(&[b'a'; 100]);
    h[100..108].copy_from_slice(b"0000755\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(b"00000000000\0");
    h[136..148].copy_from_slice(b"00000000000\0");
    h[156] = b'5';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let mut bytes = h.to_vec();
    edit(&mut bytes, 0, 0..0, b"");
    bytes.extend_from_slice(&[0u8; 2 * BLOCK]);
    let e = refused_read(&bytes);
    assert!(matches!(e, TreeError::NotCanonical(_)), "{e}");
    // Refused at the header, past the path rule: the path itself is fine.
    assert!(
        e.to_string()
            .contains("is not the one this tree's form gives"),
        "{e}"
    );
}

#[test]
fn a_file_swapped_for_a_link_after_listing_is_refused() {
    let src = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    sample(src.path());
    let listed = entries(src.path(), &none).unwrap();
    // The same size as the listed file, so only the link gives it away.
    fs::write(outside.path().join("secret"), b"between").unwrap();
    fs::remove_file(src.path().join("a-z")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret"), src.path().join("a-z")).unwrap();
    let mut out = Vec::new();
    let e = write_entries(src.path(), &listed, &mut out).unwrap_err();
    assert!(matches!(e, TreeError::Refused(_)), "{e}");
    assert!(e.to_string().contains("became a symbolic link"), "{e}");
}

#[test]
fn a_file_swapped_for_something_else_after_listing_is_refused() {
    let src = tempfile::tempdir().unwrap();
    sample(src.path());
    let listed = entries(src.path(), &none).unwrap();
    fs::remove_file(src.path().join("a-z")).unwrap();
    fs::create_dir(src.path().join("a-z")).unwrap();
    let e = write_entries(src.path(), &listed, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("changed while it was read"), "{e}");
    // A pipe is refused without waiting for a writer: a write that would
    // wait is left behind on its thread, and fails the test.
    fs::remove_dir(src.path().join("a-z")).unwrap();
    let made = Command::new("mkfifo").arg(src.path().join("a-z")).status();
    if made.is_ok_and(|s| s.success()) {
        let (tx, rx) = std::sync::mpsc::channel();
        let root = src.path().to_owned();
        std::thread::spawn(move || {
            let got = write_entries(&root, &listed, &mut Vec::new());
            let _ = tx.send(got.map(|_| ()).map_err(|e| e.to_string()));
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("opening a pipe waited for a writer");
        let e = got.unwrap_err();
        assert!(e.contains("changed while it was read"), "{e}");
    }
}

/// A file that grows after it is opened. Linux's `/proc` gives one without a
/// race: a file there says it holds 0 bytes, and reads as more.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_grows_after_it_is_opened_is_refused() {
    let listed = [Entry {
        path: "status".to_owned(),
        kind: EntryKind::File(0),
        executable: false,
    }];
    let e = write_entries(Path::new("/proc/self"), &listed, &mut Vec::new()).unwrap_err();
    assert!(e.to_string().contains("changed while it was read"), "{e}");
}

#[test]
fn paths_that_differ_only_in_case_are_refused() {
    // Where case is not told apart the twins cannot be made to begin with.
    let probe = tempfile::tempdir().unwrap();
    fs::write(probe.path().join("a"), b"").unwrap();
    if probe.path().join("A").exists() {
        return;
    }
    for (a, b) in [("README", "readme"), ("Src/x", "src/y"), ("doc", "Doc/z")] {
        let src = tempfile::tempdir().unwrap();
        for p in [a, b] {
            let p = src.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"x").unwrap();
        }
        let e = write(src.path(), &none, &mut Vec::new()).unwrap_err();
        assert!(e.to_string().contains("only in case"), "{a} {b}: {e}");
        // Nor does such an archive read.
        let listed = {
            let mut all = Vec::new();
            walk(src.path(), "", &none, &mut all).unwrap();
            all.sort_by(|x, y| x.path.as_bytes().cmp(y.path.as_bytes()));
            all
        };
        let mut bytes = Vec::new();
        write_entries(src.path(), &listed, &mut bytes).unwrap();
        let e = refused_read(&bytes);
        assert!(matches!(e, TreeError::NotCanonical(_)), "{e}");
        assert!(e.to_string().contains("only in case"), "{a} {b}: {e}");
    }
}
