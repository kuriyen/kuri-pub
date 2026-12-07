use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_prompt_holds_every_request_in_order() {
    let p = prompt(&["make it blue".into(), "and bigger".into()]);
    let first = p.find("--- request 1 ---\nmake it blue").unwrap();
    let second = p.find("--- request 2 ---\nand bigger").unwrap();
    assert!(first < second);
    assert!(p.contains("kuri-pub.build"));
}

/// Whether this machine can run the confinement at all.
fn can_confine() -> bool {
    let ok = |c: &str| Command::new(c).arg("--version").output().is_ok();
    ok("bwrap")
        && ok("socat")
        && Command::new("bwrap")
            .args(["--unshare-all", "--ro-bind", "/usr", "/usr"])
            .args([
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
            ])
            .arg("/usr/bin/true")
            .status()
            .is_ok_and(|s| s.success())
}

/// A stand-in agent: it reports what it could reach, writes the tree, and
/// answers as Claude Code would.
const FAKE: &str = r#"#!/usr/bin/bash
prompt=$(cat)
sentinel=$(printf '%s\n' "$prompt" | sed -n 's/^SENTINEL=//p')
seen=no; [ -e "$sentinel" ] && seen=yes
direct=no; (exec 9<>/dev/tcp/1.1.1.1/443) 2>/dev/null && direct=yes
exec 8<>/dev/tcp/127.0.0.1/3128
printf 'CONNECT example.com:443 HTTP/1.1\r\n\r\n' >&8
read -r status <&8
echo changed > /work/changed
printf '{"is_error":false,"result":"seen=%s direct=%s proxy=%s"}\n' "$seen" "$direct" "$(echo "$status" | cut -d' ' -f2)"
"#;

#[test]
fn the_agent_sees_its_tree_and_its_way_out_only() {
    if !can_confine() {
        eprintln!("no bwrap, socat or user namespaces here: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    fs::create_dir(&tree).unwrap();
    let sentinel = dir.path().join("secret");
    fs::write(&sentinel, "the machine's").unwrap();
    let program = dir.path().join("fake-agent");
    fs::write(&program, FAKE).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let credentials = dir.path().join("credentials.json");
    fs::write(&credentials, "{}").unwrap();
    let proxy = Proxy::start(
        &dir.path().join("proxy.sock"),
        vec!["api.anthropic.com:443".into()],
    )
    .unwrap();
    let mut agent = ClaudeCode {
        script: PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/agent-sandbox.sh"
        )),
        program,
        credentials,
        proxy: proxy.clone(),
        io: dir.path().join("io"),
        limit: Duration::from_secs(60),
    };
    let mut said = Vec::new();
    agent
        .change(
            &tree,
            &[format!("SENTINEL={}", sentinel.display())],
            &mut |s| said.push(s.to_owned()),
        )
        .unwrap();
    assert_eq!(said, ["seen=no direct=no proxy=403"]);
    assert_eq!(
        fs::read_to_string(tree.join("changed")).unwrap(),
        "changed\n"
    );
    assert_eq!(proxy.record(), ["DENY CONNECT example.com:443 HTTP/1.1"]);
}

#[test]
fn an_agent_that_fails_says_why() {
    if !can_confine() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    fs::create_dir(&tree).unwrap();
    let program = dir.path().join("fake-agent");
    let credentials = dir.path().join("credentials.json");
    fs::write(&credentials, "{}").unwrap();
    let proxy = Proxy::start(&dir.path().join("proxy.sock"), vec![]).unwrap();
    let mut agent = ClaudeCode {
        script: PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/agent-sandbox.sh"
        )),
        program: program.clone(),
        credentials,
        proxy,
        io: dir.path().join("io"),
        limit: Duration::from_secs(60),
    };
    for (script, why) in [
        (
            "#!/usr/bin/bash\necho '{\"is_error\":true,\"result\":\"out of credit\"}'; exit 1\n",
            "out of credit",
        ),
        ("#!/usr/bin/bash\necho crashed >&2; exit 3\n", "crashed"),
    ] {
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let e = agent.change(&tree, &["x".into()], &mut |_| {}).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
}
