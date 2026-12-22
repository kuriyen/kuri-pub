"""Checks that every guard is tested.

Removes one guard at a time, runs the tests of the crate it is in, and expects
some test to fail. A guard whose removal leaves every test green is untested.
Run from the repository root: `python3 tools/guards.py [NAME...]`. When a guard
is added, add its mutation here; the last field says which crate it is in.

`python3 tools/guards.py --find` runs no test. It says which mutations no
longer find the code they change, and so check nothing.

What only a real browser shows needs CHROME, the path of a
chrome-headless-shell, and Node 22 or later. Without CHROME those mutations
are not run, and the last line says how many.

Not here, because no test can see them without crashing the machine: the
depot's `fsync`s (of a blob before its rename, of the directory after it, of
the log on each append, of the snapshot before it replaces the old one).
Failed appends are injected in the index's own unit tests. Nor the arm in
`Share::place` that sends only `no_hard_links` errors to the rename: no
filesystem a test can make refuses hard links. `no_hard_links` is tested.
Nor that `kuri-pub-files` starts a service as another user, which only root
can do, or that it asks each folder whether it is another machine's, for which
there would have to be one. How it reads the answer is tested.
"""
import os, signal, subprocess, sys, pathlib

# How long one mutation's tests may take. A mutation that makes a test
# hang is reported as such, not as killed: the test should have a time
# limit of its own and fail.
LIMIT = 900

# A supervisor's SIGTERM (or `timeout`) must still put the mutated file
# back: by default Python dies without running `finally`.
def _terminated(signum, frame):
    raise SystemExit(f"stopped by signal {signum}")
signal.signal(signal.SIGTERM, _terminated)


def run_tests(command, cwd="."):
    """Runs `command` in `cwd`, in a process group of its own, which is
    killed whole after LIMIT seconds. Returns (exit status or None, output)."""
    child = subprocess.Popen(command, cwd=cwd, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        out, _ = child.communicate(timeout=LIMIT)
        return child.returncode, out
    except subprocess.TimeoutExpired:
        return None, ""
    finally:
        if child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()


def cargo(*args):
    return (["cargo", "test", "-q", *args], ".")


# Where each mutation's file is, and the tests that must see it: a command
# and the directory it runs in.
CRATES = {
    0: (pathlib.Path("crates/kuri-pub/src"), cargo("-p", "kuri-pub", "--lib")),
    1: (pathlib.Path("crates/kuri-pub-depot/src"), cargo("-p", "kuri-pub-depot")),
    2: (pathlib.Path("crates/kuri-pub-build/src"), cargo("-p", "kuri-pub-build")),
    # The builder's tests use the client too, so they run with it.
    3: (pathlib.Path("crates/kuri-pub-client/src"), cargo("-p", "kuri-pub-client", "-p", "kuri-pub-build")),
    4: (pathlib.Path("crates/kuri-pub-follow/src"), cargo("-p", "kuri-pub-follow")),
    5: (pathlib.Path("app/lib"), (["flutter", "test"], "app")),
    6: (pathlib.Path("crates/kuri-pub-preview/src"), cargo("-p", "kuri-pub-preview")),
    7: (pathlib.Path("crates/kuri-pub-tinker/src"), cargo("-p", "kuri-pub-tinker")),
    8: (pathlib.Path("crates/kuri-pub-preview/src/page"), cargo("-p", "kuri-pub-preview", "--", "--ignored")),
    9: (pathlib.Path("crates/kuri-pub-files/src"), cargo("-p", "kuri-pub-files")),
}
IN_A_BROWSER = {8}
M = [
 ("segment: empty", "names.rs", "    if s.is_empty() {\n        return Err(\"is empty\"", "    if false {\n        return Err(\"is empty\"", 0),
 ("segment: NFC", "names.rs", "if !is_nfc(s) {", "if false {", 0),
 ("segment: control", "names.rs", "find(|c| c.is_control())", "find(|_| false)", 0),
 ("segment: forbidden chars", "names.rs", "find(|c| FORBIDDEN.contains(c))", "find(|_| false)", 0),
 ("segment: trailing dot/space", "names.rs", "if s.ends_with(['.', ' ']) {", "if false {", 0),
 ("segment: device names", "names.rs", "if RESERVED.iter().any(", "if false && RESERVED.iter().any(", 0),
 ("segment: device names ignore extension", "names.rs", "s.split('.').next().unwrap_or(s)", "s", 0),
 ("label: non-empty", "names.rs", "    !b.is_empty()\n", "    true\n", 0),
 ("label: length", "names.rs", "&& b.len() <= MAX_LABEL", "", 0),
 ("label: first char", "names.rs", "&& (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())", "", 0),
 ("label: charset", "names.rs", "|| *c == b'-')", "|| *c == b'-' || *c == b'_')", 0),
 ("kind: second label checked", "names.rs", "is_label(head) && is_label(tail)", "is_label(head)", 0),
 ("name: length", "names.rs", "if s.len() > MAX_NAME {", "if false {", 0),
 ("version: length", "names.rs", "if s.len() > MAX_VERSION {", "if false {", 0),
 ("path: length", "names.rs", "if path.len() > MAX_PATH {", "if false {", 0),
 ("path: segments", "names.rs", "        check_segment(segment)\n", "        Ok::<(), String>(())\n", 0),
 ("paths: case folding", "names.rs", "p.to_lowercase()", "p.to_owned()", 0),
 ("paths: duplicates", "names.rs", "if !seen.insert(key.as_str()) {", "if !seen.insert(key.as_str()) && false {", 0),
 ("paths: file under file", "names.rs", "if seen.contains(&key[..i]) {", "if false {", 0),
 ("digest: alg", "digest.rs", "\"sha256\" => Ok(Alg::Sha256),\n            _ => Err(", "_ => Ok(Alg::Sha256),\n            #[allow(unreachable_patterns)] _ => Err(", 0),
 ("digest: hex length", "digest.rs", "if hex.len() != alg.hex_len() {", "if false {", 0),
 ("digest: lowercase hex", "digest.rs", "        if !hex\n", "        if false && !hex\n", 0),
 ("digest: wire keys exact", "digest.rs", "#[serde(deny_unknown_fields)]\n", "", 0),
 ("check: depth", "cbor.rs", "    if depth > MAX_DEPTH {", "    if false {", 0),
 ("check: float", "cbor.rs", "Value::Float(_) => Err(\"a float; use an integer or text\".into()),", "Value::Float(_) => Ok(()),", 0),
 ("check: tag", "cbor.rs", "Value::Tag(tag, _) => Err(format!(\"tag {tag}; tags are not allowed\")),", "Value::Tag(_, v) => check_at(v, depth + 1),", 0),
 ("check: text keys", "cbor.rs", "let Value::Text(k) = k else {\n                    return Err(\"a map key that is not text\".into());\n                };", "let Value::Text(k) = k else {\n                    continue;\n                };", 0),
 ("check: duplicate keys", "cbor.rs", "if !keys.insert(k.as_str()) {", "if !keys.insert(k.clone()) && false {", 0),
 ("decode: trailing bytes", "cbor.rs", "if r.at != bytes.len() {", "if false {", 0),
 ("decode: indefinite", "cbor.rs", "31 => return Err(\"an indefinite length\".into()),", "31 => 0,", 0),
 ("decode: reserved info", "cbor.rs", "_ => return Err(format!(\"reserved additional information {info}\")),", "_ => 0,", 0),
 ("decode: depth", "cbor.rs", "        if depth > MAX_DEPTH {", "        if false {", 0),
 ("decode: text keys", "cbor.rs", "let Value::Text(k) = self.value(depth + 1)? else {\n                        return Err(\"a map key that is not text\".into());\n                    };", "let k = match self.value(depth + 1)? { Value::Text(k) => k, _ => String::new() };", 0),
 ("decode: duplicate keys", "cbor.rs", "if !keys.insert(k.clone()) {", "if !keys.insert(k.clone()) && false {", 0),
 ("decode: tag", "cbor.rs", "6 => return Err(format!(\"tag {n}; tags are not allowed\")),", "6 => self.value(depth + 1)?,", 0),
 ("decode: float", "cbor.rs", "25..=27 => return Err(\"a float; use an integer or text\".into()),", "25..=27 => Value::Null,", 0),
 ("decode: other simple", "cbor.rs", "_ => return Err(format!(\"the simple value {n}\")),", "_ => Value::Null,", 0),
 ("manifest: received size", "manifest.rs", "        if bytes.len() > MAX_MANIFEST {\n            return Err(Fault::new(\n                Code::TooLarge,\n                format!(\"manifest is", "        if false {\n            return Err(Fault::new(\n                Code::TooLarge,\n                format!(\"manifest is", 0),
 ("manifest: encoded size", "manifest.rs", "        if bytes.len() > MAX_MANIFEST {\n            return Err(Fault::new(\n                Code::TooLarge,\n                format!(\n                    \"manifest encodes", "        if false {\n            return Err(Fault::new(\n                Code::TooLarge,\n                format!(\n                    \"manifest encodes", 0),
 ("manifest: subset on from_value", "manifest.rs", "let bytes = cbor::encode(&value).map_err(", "let bytes = cbor::encode(&value).or_else(|_| Ok::<Vec<u8>, String>(Vec::new())).map_err(", 0),
 ("manifest: format", "manifest.rs", "if uint(format, \"format\")? != FORMAT {", "if false {", 0),
 ("manifest: unsigned", "manifest.rs", "u64::try_from(*i).map_err(|_| bad(format!(\"{what} is negative\")))", "Ok(u64::try_from(*i).unwrap_or(0))", 0),
 ("manifest: meta NFC", "manifest.rs", "if !unicode_normalization::is_nfc(k) {", "if false {", 0),
 ("manifest: unsupported alg kept", "manifest.rs", "Code::UnsupportedAlg => fault,", "Code::UnsupportedAlg => bad(fault.detail),", 0),
 ("manifest: origin upload only", "manifest.rs", "other => Err(bad(format!(\"origin type {other:?} is not defined\"))),", "_ => Ok(Origin::Upload),", 0),
 ("manifest: paths checked", "manifest.rs", "check_path(path).map_err(bad)?;", "", 0),
 ("manifest: paths together", "manifest.rs", "check_paths_together(files.iter().map(|f| f.path.as_str())).map_err(bad)?;", "", 0),
 ("manifest: digest keys exact", "manifest.rs", "if let Some(extra) = d.keys().find(|k| !matches!(**k, \"alg\" | \"hex\")) {", "if let Some(extra) = d.keys().find(|_| false) {", 0),
 ("segment: console devices", "names.rs", "\"CONIN$\", \"CONOUT$\",", "\"CON\", \"CON\",", 0),
 ("reply: kinds as text", "methods.rs", "/// The kind, as the depot reports it.\n    pub kind: String,", "/// The kind, as the depot reports it.\n    pub kind: Kind,", 0),
 ("reply: list name as text", "methods.rs", "/// The name, as the depot reports it.\n    pub name: String,", "/// The name, as the depot reports it.\n    pub name: Name,", 0),
 ("reply: channel names as text", "methods.rs", "pub channels: BTreeMap<String, ChannelPointer>,", "pub channels: BTreeMap<Channel, ChannelPointer>,", 0),
 ("reply: channel version as text", "methods.rs", "/// The version it points at, as the depot reports it.\n    pub version: String,", "/// The version it points at, as the depot reports it.\n    pub version: Version,", 0),
 ("reply: list cursor as text", "methods.rs", "pub items: Vec<ListItem>,\n    /// Pass as `after` for the next page; absent on the last.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub next: Option<String>,", "pub items: Vec<ListItem>,\n    /// Pass as `after` for the next page; absent on the last.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub next: Option<Name>,", 0),
 ("reply: versions cursor as text", "methods.rs", "pub items: Vec<VersionItem>,\n    /// Pass as `after` for the next page; absent on the last.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub next: Option<String>,", "pub items: Vec<VersionItem>,\n    /// Pass as `after` for the next page; absent on the last.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub next: Option<Version>,", 0),
 ("reply: version item as text", "methods.rs", "pub struct VersionItem {\n    /// The version, as the depot reports it.\n    pub version: String,", "pub struct VersionItem {\n    /// The version, as the depot reports it.\n    pub version: Version,", 0),
 ("reply: version item digest reported", "methods.rs", "pub manifest: ReportedDigest,", "pub manifest: Digest,", 0),
 ("reply: manifest version as text", "methods.rs", "pub struct ManifestReply {\n    /// The version, as the depot reports it.\n    pub version: String,", "pub struct ManifestReply {\n    /// The version, as the depot reports it.\n    pub version: Version,", 0),
 ("reply: manifest digest reported", "methods.rs", "pub struct ManifestReply {\n    /// The version, as the depot reports it.\n    pub version: String,\n    /// The manifest's digest.\n    pub digest: ReportedDigest,", "pub struct ManifestReply {\n    /// The version, as the depot reports it.\n    pub version: String,\n    /// The manifest's digest.\n    pub digest: Digest,", 0),
 ("reply: publish digest reported", "methods.rs", "pub struct PublishReply {\n    /// The manifest's digest.\n    pub digest: ReportedDigest,", "pub struct PublishReply {\n    /// The manifest's digest.\n    pub digest: Digest,", 0),
 ("reply: previous as text", "methods.rs", "pub previous: Option<String>,", "pub previous: Option<Version>,", 0),
 ("request: list cursor as text", "methods.rs", "/// Start after this name; the previous page's `next`, as given.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub after: Option<String>,", "/// Start after this name; the previous page's `next`, as given.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub after: Option<Name>,", 0),
 ("request: versions cursor as text", "methods.rs", "/// Start after this version; the previous page's `next`, as given.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub after: Option<String>,", "/// Start after this version; the previous page's `next`, as given.\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub after: Option<Version>,", 0),
 ("digest: reported checked when used", "digest.rs", "        Digest::new(&self.alg, self.hex.clone())\n", "        Ok(Digest { alg: Alg::Sha256, hex: self.hex.clone() })\n", 0),
 ("methods: page cap", "methods.rs", ".clamp(1, MAX_LIMIT)", ".max(1)", 0),
 ("methods: page floor", "methods.rs", ".clamp(1, MAX_LIMIT)", ".min(MAX_LIMIT)", 0),
 ("methods: has cap", "methods.rs", "if self.digests.len() > MAX_HAS {", "if false {", 0),
 ("methods: version xor channel", "methods.rs", "(None, Some(c)) => Ok(At::Channel(c)),", "(_, Some(c)) => Ok(At::Channel(c)),", 0),
 ("fault: code shape", "fault.rs", "Some((code, detail)) if is_code(code) =>", "Some((code, detail)) =>", 0),
 ("depot: a candidate says it is a change", "depot.rs", "        if !matches!(manifest.origin(), Some(Origin::Patch { .. })) {", "        if false {", 1),
 ("depot: list cursor cap", "depot.rs", "cursor(args.after.as_deref(), MAX_NAME)?;", "", 1),
 ("depot: versions cursor cap", "depot.rs", "cursor(args.after.as_deref(), MAX_VERSION)?;", "", 1),
 ("depot: versions cursor must name a version", "depot.rs", ".ok_or_else(|| not_found(format!(\"no version {after:?} to page after\")))?\n                    + 1", ".map_or(usize::MAX - 1, |i| i)\n                    + 1", 1),
 ("depot: publish checks sizes", "depot.rs", "Some(size) if size == f.size => {}", "Some(_) => {}", 1),
 ("depot: publish needs blobs", "depot.rs", "if !missing.is_empty() {", "if false {", 1),
 ("depot: publish conflicts", "depot.rs", "            } else if stored.digest == digest {", "            } else if true {", 1),
 ("depot: manifest stored before the index", "depot.rs", "            .put_bytes(&digest, manifest.bytes())\n", "            .size(&digest).map(|_| ())\n", 1),
 ("depot: channel needs the version", "depot.rs", "            .ok_or_else(|| not_found(format!(\"version {}\", args.version)))?;\n        let candidate =", "            .or(entry.versions.first())\n            .ok_or_else(|| not_found(format!(\"version {}\", args.version)))?;\n        let candidate =", 1),
 ("candidate: only the builder offers", "depot.rs", "        if *asker != Asker::Builder {", "        if false {", 1),
 ("candidate: only an owner keeps", "depot.rs", "        if candidate.is_some() && !matches!(asker, Asker::Owner { decides: true }) {", "        if false {", 1),
 ("candidate: not kept from a page", "asker.rs", "decides: access::decides(&caller.claims),", "decides: true,", 1),
 ("candidate: a patch on another's", "depot.rs", "self.check_complete(&manifest, &Asker::Person(person.to_owned()))?;", "self.check_complete(&manifest, &Asker::Owner { decides: true })?;", 1),
 ("candidate: its blobs are held", "depot.rs", "        self.held().hold(alone, person);", "        let _ = alone;", 1),
 ("candidate: kept, its blobs are open", "depot.rs", "        self.held().open(&kept);", "        let _ = kept;", 1),
 ("candidate: claims believed only from the facade", "depot.rs", "    let asker = if asker::is_facade(caller) {", "    let asker = if true {", 1),
 ("candidate: read by its person alone", "asker.rs", "(Asker::Person(person), Some(held_for)) => person == held_for,", "(Asker::Person(_), Some(_)) => true,", 1),
 ("candidate: no one reads none", "asker.rs", "(Asker::Anyone, Some(_)) => false,", "(Asker::Anyone, Some(_)) => true,", 1),
 ("depot: channel compare-and-set", "depot.rs", "&& expect != seq", "&& false", 1),
 ("depot: get range", "depot.rs", "if offset > size {", "if false {", 1),
 ("depot: put cap", "depot.rs", "if args.size > self.settings.max_blob {", "if false {", 1),
 ("depot: put answers a stored blob at once", "depot.rs", "let result = match self.depot.store.size(&self.digest) {", "let result = match Ok::<Option<u64>, io::Error>(None) {", 1),
 ("depot: put stops past the size", "depot.rs", "if got > self.size {", "if false {", 1),
 ("depot: put size", "depot.rs", "if got != self.size {", "if false {", 1),
 ("depot: put digest", "depot.rs", "if actual != self.digest {", "if false {", 1),
 ("depot: arguments keep their fault code", "depot.rs", "kuri_pub::fault::CODES\n", "kuri_pub::fault::CODES[..0]\n", 1),
 ("store: tmp emptied at start", "store.rs", "            fs::remove_dir_all(&tmp)?;\n", "", 1),
 ("index: torn tail cut", "index.rs", "            log.set_len(good)?;\n", "", 1),
 ("index: record length limit", "index.rs", "let whole = len <= MAX_RECORD && end <= file_len;", "let whole = end <= file_len;", 1),
 ("index: checksum", "index.rs", "(crc32fast::hash(&payload) == crc)", "(true)", 1),
 ("index: publish applied once", "index.rs", "if entry.by_version.contains_key(&version.version) {", "if false {", 1),
 ("index: older channel record loses", "index.rs", "if *seq > current {", "if true {", 1),
 ("index: compaction when long", "index.rs", "self.in_log >= COMPACT_AFTER || ", "", 1),
 ("depot: upload's temporary file guarded", "depot.rs", "            let _ = std::fs::remove_file(path);\n", "            let _ = path;\n", 1),
 ("depot: earliest code in a fault's text", "depot.rs", "            .min()\n", "            .max()\n", 1),
 ("depot: fault details bounded", "depot.rs", "let shown = items.len().min(MISSING_SHOWN);", "let shown = items.len();", 1),
 ("deliver: no share is no_share", "depot.rs", "                Code::NoShare,\n", "                Code::Storage,\n", 1),
 ("deliver: two files on one place", "depot.rs", "check_paths_together(files.iter().map(|(_, rel, _)| rel.as_str())).map_err(|why| {", "Ok::<(), String>(()).map_err(|why| {", 1),
 ("deliver: share checked before writing", "depot.rs", "        if !taken.is_empty() {\n", "        if false && !taken.is_empty() {\n", 1),
 ("deliver: store checked before writing", "depot.rs", "if self.store.size(&f.digest).map_err(storage)? != Some(f.size) {", "if false {", 1),
 ("deliver: each manifest once", "depot.rs", "            if !seen.insert(digest.clone()) {\n", "            if !seen.insert(digest.clone()) && false {\n", 1),
 ("deliver: selection capped", "depot.rs", "if seen.len() > methods::MAX_DELIVER {", "if false {", 1),
 ("deliver: only published manifests", "depot.rs", "        if !named || m.digest() != digest {", "        if m.digest() != digest {", 1),
 ("deliver: manifest size checked before reading", "depot.rs", "Some(size) if size <= MAX_MANIFEST as u64 => {}", "Some(_) => {}", 1),
 ("deliver: lists expanded", "depot.rs", "if !(m.files().is_empty() && !m.deps().is_empty()) {", "if true {", 1),
 ("share: must exist", "share.rs", "        let root = fs::canonicalize(root)?;\n", "        fs::create_dir_all(root)?;\n        let root = fs::canonicalize(root)?;\n", 1),
 ("share: exclusive lock", "share.rs", "match lock.try_lock() {", "match Ok::<(), fs::TryLockError>(()) {", 1),
 ("share: tmp emptied at start", "share.rs", "            fs::remove_dir_all(&tmp)?;\n        }\n        fs::create_dir(&tmp)?;", "        } else {\n        fs::create_dir(&tmp)?; }", 1),
 ("share: path checked again", "share.rs", "        check_path(rel)\n", "        Ok::<(), String>(())\n", 1),
 ("share: links not followed on look", "share.rs", "            if meta.file_type().is_symlink() {\n                return Ok(Found::Other(", "            if false {\n                return Ok(Found::Other(", 1),
 ("share: case twins seen", "share.rs", "if held != name && held.to_lowercase() == folded {", "if false {", 1),
 ("share: created directories take the share's mode", "share.rs", "            fs::set_permissions(dir, fs::Permissions::from_mode(self.dir))?;\n", "            let _ = (dir, fs::Permissions::from_mode(self.dir));\n", 1),
 ("share: delivered files take the share's mode", "share.rs", "        self.modes.file(&out).map_err(|e| storage(rel, e))?;\n", "", 1),
 ("share: files without execute", "share.rs", "Permissions::from_mode(self.dir & 0o666)", "Permissions::from_mode(self.dir & 0o777)", 1),
 ("share: same content hashed", "share.rs", "            return Ok(if actual == *digest {", "            return Ok(if true {", 1),
 ("share: copy checked", "share.rs", "if len != size || actual != *digest {", "if false {", 1),
 ("share: never replaces", "share.rs", "        match fs::hard_link(&tmp, &dest) {", "        match fs::rename(&tmp, &dest) {", 1),
 ("share: rename only without hard links", "share.rs", "[libc::EPERM, libc::EOPNOTSUPP, libc::ENOTSUP, libc::ENOSYS].contains(&n)", "true", 1),
 ("share: temporary file removed", "share.rs", "        let _ = fs::remove_file(&self.0);\n", "        let _ = &self.0;\n", 1),
 ("store: exclusive lock", "store.rs", "match lock.try_lock() {", "match Ok::<(), fs::TryLockError>(()) {", 1),
 ("store: blobs read-only", "store.rs", "        file.set_permissions(read_only)?;\n", "", 1),
 ("index: failed append cut back", "index.rs", "if let Err(cut) = self.cut_back() {", "if let Err(cut) = Ok::<(), io::Error>(()) {", 1),
 ("index: writes stop when not cut back", "index.rs", "if let Some(why) = &self.broken {", "if let Some(why) = None::<&String> {", 1),
 ("index: damage before whole records refused", "index.rs", "None if end >= file_len => break,", "None => break,", 1),
 ("origin: build source stored", "depot.rs", "            if self.store.size(d).map_err(storage)?.is_none() {\n                missing.push(format!(\"{d} (origin)\"));", "            if false {\n                missing.push(format!(\"{d} (origin)\"));", 1),
 ("origin: patch base not found", "depot.rs", "            Err(f) if f.code == Code::NotFound => return Err(not_published()),\n", "", 1),
 ("origin: patch base same name", "depot.rs", "        if base_manifest.kind() != manifest.kind() || base_manifest.name() != manifest.name() {", "        if false {", 1),
 ("origin: patch record read", "depot.rs", "        let record = PatchRecord::decode(&bytes)?;", "        let Ok(record) = PatchRecord::decode(&bytes) else { return Ok(()) };", 1),
 ("origin: record base agrees", "depot.rs", "        if record.base != *base {", "        if false {", 1),
 ("origin: record blobs stored", "depot.rs", "                missing.push(format!(\"{d} (patch record)\"));", "", 1),
 ("origin: build needs source", "manifest.rs", "            source: digest(\"source\")?,\n        }),", "            source: digest(\"source\").unwrap_or(Digest::sha256(b\"\")),\n        }),", 0),
 ("patch: intent not empty", "patch.rs", "            Some(Value::Array(items)) if !items.is_empty() => items", "            Some(Value::Array(items)) => items", 0),
 ("origin: patch base patchable", "depot.rs", "        if !base_manifest.origin().is_some_and(Origin::patchable) {", "        if false {", 1),
 ("origin: upload not patchable", "manifest.rs", "        !matches!(self, Origin::Upload)", "        true", 0),
 ("origin: patch patchable", "manifest.rs", "        !matches!(self, Origin::Upload)", "        matches!(self, Origin::Build { .. })", 0),
 ("patch: canonical form", "patch.rs", "        if cbor::encode(&value).map_err(|e| bad(format!(\"patch record has {e}\")))? != bytes {", "        if false {", 0),
 ("origin: patch record size", "depot.rs", "            Some(size) if size > MAX_PATCH_RECORD as u64 => {", "            Some(size) if false && size > 0 => {", 1),
 ("patch: format checked", "patch.rs", "        if format != PATCH_FORMAT {", "        if false {", 0),
 ("tree: entries sorted", "tree.rs", "    out.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));\n", "", 0),
 ("tree: links refused", "tree.rs", "        } else {\n            return Err(refused(format!(\n                \"{path} is a symbolic link or a special file\"", "        } else if false {\n            return Err(refused(format!(\n                \"{path} is a symbolic link or a special file\"", 0),
 ("tree: path rule", "tree.rs", "        check_path(&path).map_err(refused)?;\n", "", 0),
 ("tree: fits ustar", "tree.rs", "            fits(&path)?;\n", "", 0),
 ("tree: exec bit kept", "tree.rs", "    meta.permissions().mode() & 0o111 != 0", "    false", 0),
 ("tree: open refuses a link", "tree.rs", ".custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)", ".custom_flags(libc::O_NONBLOCK)", 0),
 ("tree: open does not wait on a pipe", "tree.rs", ".custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)", ".custom_flags(libc::O_NOFOLLOW)", 0),
 ("tree: opened is a file of its size", "tree.rs", "            if !opened.is_file() || opened.len() != size {", "            if false {", 0),
 ("tree: write refuses case twins", "tree.rs", "        if !folded.insert(e.path.to_lowercase()) {", "        if !folded.insert(e.path.clone()) {", 0),
 ("tree: read refuses case twins", "tree.rs", "        if !folded.insert(entry.path.to_lowercase()) {", "        if !folded.insert(entry.path.clone()) {", 0),
 ("chat: say at most 16 KiB", "chat.rs", "    if text.len() > MAX_SAY {", "    if false {", 0),
 ("chat: item at most 64 KiB, sent", "chat.rs", "    if bytes.len() > MAX_ITEM {", "    if false {", 0),
 ("chat: item at most 64 KiB, read", "chat.rs", "            None if window.len() == MAX_ITEM => {", "            None if false => {", 0),
 ("chat: look no further than an item", "chat.rs", "self.buf.len().min(MAX_ITEM)", "self.buf.len()", 0),
 ("chat: one known key an event", "chat.rs", "                _ => Err(err(format!(\"an event with the keys {known:?}, not one\"))),", "                _ => Ok(None),", 0),
 ("cbor: first value waits for more", "cbor.rs", "        Err(e) if e == CUT_SHORT => Ok(None),\n", "", 0),
 ("recipe: size", "recipe.rs", "        if bytes.len() > MAX_RECIPE {", "        if false {", 2),
 ("recipe: command not empty", "recipe.rs", "if command.trim().is_empty() || ", "if ", 2),
 ("recipe: no NUL", "recipe.rs", " || command.contains('\\0')", "", 2),
 ("recipe: out is a path", "recipe.rs", "        check_path(&recipe.out).map_err(|e| format!(\"{RECIPE}: out {e}\"))?;\n", "", 2),
 ("candidate: length", "candidate.rs", "        if candidate.len() > MAX_VERSION {", "        if false {", 2),
 ("candidate: taken skipped", "candidate.rs", "        if !taken.contains(&candidate) {", "        if true {", 2),
 ("diff: equal files skipped", "diff.rs", "        && x == y\n", "        && false\n", 2),
 ("diff: NUL is binary", "diff.rs", "    if bytes.contains(&0) {", "    if false {", 2),
 ("diff: context", "diff.rs", "const CONTEXT: usize = 3;", "const CONTEXT: usize = 10;", 2),
 ("diff: mode change", "diff.rs", "        (Some((_, x)), Some((_, y))) if x != y => {", "        (Some((_, x)), Some((_, y))) if false => {", 2),
 ("previewer: only an owner sees another's", "service.rs", "    owner || person == held_for", "    true", 6),
 ("previewer: an owner sees everyone's", "service.rs", "    owner || person == held_for", "    person == held_for", 6),
 ("previewer: only the pages named", "service.rs", "        if !settings.apps.iter().any(|(k, n)| *k == kind && *n == name) {", "        if false {", 6),
 ("previewer: only a page", "service.rs", "        if !manifest.files().iter().any(|f| f.path == INDEX) {", "        if false {", 6),
 ("previewer: a link opens once", "session.rs", "        match self.links.remove(link) {", "        match self.links.get(link).cloned() {", 6),
 ("previewer: a link runs out", "session.rs", "        self.links.retain(|_, (_, until)| now < *until);\n", "", 6),
 ("previewer: a session runs out", "session.rs", "        (now < *until).then(|| shows.clone())", "        Some(shows.clone()).filter(|_| *until > Instant::now() - SESSION)", 6),
 ("previewer: so many links", "session.rs", "    if to.len() >= MOST {", "    if false {", 6),
 ("previewer: its own host", "web.rs", "        if !host.is_some_and(", "        if false && !host.is_some_and(", 6),
 ("previewer: opened from its own page", "web.rs", "        if origin != Some(self.inner.settings.url.as_str()) {", "        if false {", 6),
 ("previewer: a link is short", "web.rs", "Limited::new(request.into_body(), 256)", "Limited::new(request.into_body(), 4096)", 6),
 ("previewer: no service worker", "web.rs", "        if request.headers().contains_key(\"service-worker\") {", "        if false {", 6),
 ("previewer: /.kuri/ is not the candidate's", "web.rs", "            _ if path.starts_with(\"/.kuri/\") => {", "            _ if false => {", 6),
 ("previewer: a file is fetched once at a time", "files.rs", "            let _turn = turn.lock().await;\n", "", 6),
 ("previewer: a file in use stays", "files.rs", " && !keep.contains(&*name)", "", 6),
 ("previewer: what an earlier run left goes", "files.rs", "        match std::fs::remove_dir_all(dir) {", "        match std::fs::metadata(dir).map(|_| ()) {", 6),
 ("opener: the ticket goes on to the candidate", "open.js", "location.replace(ticket ? `/#${ticket}` : '/');", "location.replace('/');", 8),
 ("opener: the ticket is not the server's", "open.js", "body: link }", "body: location.hash.slice(1) || `${link}.${ticket}` }", 8),
 ("opener: the link leaves the address bar", "open.js", "history.replaceState(null, '', location.pathname);\n", "", 8),
 ("previewer: https", "config.rs", "        \"http\" if here => Ok(text),", "        \"http\" => Ok(text),", 6),
 ("previewer: nothing that ends a word of the policy", "config.rs", " || !host.chars().all(plain)", "", 6),
 ("bridge: never a page", "service.rs", "if !access::decides(&caller.claims) {", "if !access::is_owner(&caller.claims) {", 7),
 ("an owner decides: never on a page", "access.rs", "role == \"app\" || role == \"setup\"", "!role.is_empty()", 0),
 ("an owner decides: an owner", "access.rs", "    is_owner(claims)\n        && ", "    ", 0),
 ("bridge: something was said", "service.rs", "                if text.trim().is_empty() {", "                if false {", 7),
 ("bridge: no longer than it may be", "service.rs", "                if text.len() > MAX_TEXT {", "                if false {", 7),
 ("bridge: a name has a bound", "service.rs", " || name.len() > MAX_NAME", "", 7),
 ("bridge: a follow ends", "service.rs", "        let _ = tokio::time::timeout_at(until, self.write(&mut send)).await;", "        let _ = until;\n        self.write(&mut send).await;", 7),
 ("bridge: so many followers", "service.rs", "Semaphore::new(FOLLOWERS)", "Semaphore::new(FOLLOWERS + 9)", 7),
 ("bridge: a quiet follow says so", "service.rs", "tokio::time::timeout(self.still, self.events.next())", "tokio::time::timeout(self.still * 1000, self.events.next())", 7),
 ("bridge: only the account it was opened for", "host.rs", "        if app != Some(&self.app) || !theirs {", "        if false {", 7),
 ("bridge: a conversation is in this app", "host.rs", "        if app != Some(&self.app) || !theirs {", "        if !theirs {", 7),
 ("bridge: a linked account by its number", "host.rs", "(id_said, person) == (Some(id), Some(of))", "person == Some(of)", 7),
 ("bridge: and for whom it was linked", "host.rs", "(id_said, person) == (Some(id), Some(of))", "id_said == Some(id)", 7),
 ("links: an address of a decent length", "links.rs", "            && at.len() <= 2048\n", "", 7),
 ("links: an address without blanks", "links.rs", "            && at.bytes().all(|b| b.is_ascii_graphic())\n", "", 7),
 ("links: a page opens the site that is written down", "links.rs", "and_then(|site| at.strip_prefix(site));", "map(|_| \"/\");", 7),
 ("links: and no site whose name begins with it", "links.rs", "rest.is_some_and(|rest| rest.starts_with('/'))", "rest.is_some()", 7),
 ("links: what is not checked is not passed on", "links.rs", "open: open.filter(|at| self.asking.is_answered_at(at)),", "open,", 7),
 ("bridge config: a site and nothing under it", "config.rs", "asking.answered_at.as_ref().filter(|s| !is_site(s))", "asking.answered_at.as_ref().filter(|_| false)", 7),
 ("bridge config: a site is reached by https", "links.rs", "site.strip_prefix(\"https://\").unwrap_or_default()", "site.rsplit(\"//\").next().unwrap_or_default()", 7),
 ("bridge config: a site is a name", "links.rs", " && name.bytes().all(part)", "", 7),
 ("bridge config: an agent's name can be one", "config.rs", "            Some(name) if Person::new(name.as_str()).is_err() => {", "            Some(name) if false => {", 7),
 ("bridge: an account's number is one", "host.rs", " && id.bytes().all(|b| b.is_ascii_digit())", "", 7),
 ("bridge: a link is to this app", "host.rs", "                let id = id.filter(|_| text(&line, \"app\") == Some(&self.app));\n", "", 7),
 ("bridge: a link taken back is told from a program that is away", "host.rs", "UnixStream::connect(asks).await.is_ok() => {", "false => {", 7),
 ("bridge: a program that is away takes back no link", "host.rs", "Whose::Linked { asks, .. } if UnixStream::connect(asks).await.is_ok() => {", "Whose::Linked { .. } => {", 7),
 ("links: nobody is asked twice", "links.rs", "        if matches!(stands, Linking::Asked { .. }) {\n            return Ok(stands);\n        }\n", "", 7),
 ("links: one question is put at a time", "links.rs", "        let _turn = self.turn.lock().await;\n        let stands", "        let stands", 7),
 ("links: a question taken back is", "links.rs", "                book.asked.remove(person);\n                Linking::None", "                Linking::None", 7),
 ("links: an answer is to its own question", "links.rs", "is_none_or(|a| a.number != number)", "is_none()", 7),
 ("links: an account is one person's", "links.rs", "                kept.accounts.retain(|_, other| *other != id);\n", "", 7),
 ("links: they are kept", "links.rs", "            std::fs::rename(&next, &self.file)?;\n", "", 7),
 ("links: who is forgotten has no link", "links.rs", "        kept.accounts.remove(person);\n", "", 7),
 ("links: who is forgotten has no question", "links.rs", "        self.keep(&mut book, kept)?;\n        book.asked.remove(person);", "        self.keep(&mut book, kept)?;", 7),
 ("links: forgotten once by each change", "links.rs", "        if before.is_some_and(|before| *before >= number) {", "        if false {", 7),
 ("links: and it is remembered that they were", "links.rs", "        kept.forgotten.insert(person.to_owned(), number);\n", "", 7),
 ("links: what was kept names no account twice", "links.rs", "ids.len() != kept.accounts.len() || ", "", 7),
 ("links: what was kept names accounts", "links.rs", " || !ids.iter().all(|id| is_number(id))", "", 7),
 ("bridge: only setup has someone forgotten", "service.rs", "        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {", "        if false {", 7),
 ("bridge: what is written down is not linked", "service.rs", "(matches!(self.assistants, Assistants::Linked(_)) || !LINKS.contains(&method))", "true", 7),
 ("bridge config: links or what is written", "config.rs", "            (Some(mut asking), true) => {", "            (Some(mut asking), _) => {", 7),
 ("bridge: half a line is kept", "host.rs", "        loop {\n            let got", "        self.line.clear();\n        loop {\n            let got", 7),
 ("bridge: what was handed over may have been taken", "host.rs", ".map_err(|_| unsure())?.ok_or_else(unsure)?", ".map_err(|_| unsure())?.unwrap_or_default()", 7),
 ("bridge: who missed something is told everything", "host.rs", "            if welcome.missed == 0 {", "            if true {", 7),
 ("bridge: who missed something is told so", "host.rs", "        welcome.missed = welcome.missed.max(missed);\n", "        let _ = missed;\n", 7),
 ("bridge: only what was read is answered", "host.rs", "        if log != welcome.log {", "        if false {", 7),
 ("bridge: an answer says where it was read", "host.rs", "\"answer\": answer});\n        self.ask(&args.log, ask)", "\"answer\": answer});\n        self.ask(\"L2\", ask)", 7),
 ("bridge: a stop says where it was read", "host.rs", "\"turn\": args.turn});\n        self.ask(&args.log, ask)", "\"turn\": args.turn});\n        self.ask(\"L2\", ask)", 7),
("bridge: words say where they were written", "host.rs", "self.ask(log, json!({\"do\": \"say\"", "self.ask(\"L2\", json!({\"do\": \"say\"", 7),
 ("bridge: a cut text says so", "host.rs", "    if any_cut {", "    if false {", 7),
 ("bridge: an event fits", "host.rs", "if main { MAX_TEXT } else { MAX_ASIDE }", "MAX_TEXT", 7),
 ("bridge: from where the reader was, or from the start", "host.rs", "        if let (Some(log), Some(since)) = (&after.log, after.since) {", "        if let (Some(log), since) = (&after.log, after.since) {", 7),
 ("bridge: one socket, one person", "config.rs", "            if hosts.values().any(|h| h.at == host.at) {", "            if false {", 7),
 ("job: nothing changed", "job.rs", "        if source == *base_source {", "        if false {", 2),
 ("job: a failed build fails", "job.rs", "        if !built.passed {", "        if false {", 2),
 ("job: no output through a link", "job.rs", "            if !fs::symlink_metadata(&out).is_ok_and(|m| m.is_dir()) {", "            if !fs::metadata(&out).is_ok_and(|m| m.is_dir()) {", 2),
 ("job: deps only when the base has them", "job.rs", "        if !base.deps().is_empty() {", "        if true {", 2),
 ("job: meta only when the base has it", "job.rs", "        if !base.meta().is_empty() {", "        if true {", 2),
 ("job: a tree cut short is the tree's fault", "job.rs", "if e.kind() == io::ErrorKind::UnexpectedEof => {", "if false && e.kind() == io::ErrorKind::UnexpectedEof => {", 2),
 ("job: the recipe is the base's", "job.rs", "        if recipe_at(&work) != recipe_at(&base) {", "        if false {", 2),
 ("job: a recipe that is a directory fails the tree", "job.rs", "            Some(Err(e)) => Err(format!(\"{RECIPE} cannot be read: {e}\")),", "            Some(Err(e)) => return Err(JobError(e.to_string())),", 2),
 ("secrets: not in the tree", "job.rs", "            .holds(&self.person, &[&work, &asked, &told])", "            .holds(&self.person, &[&asked, &told])", 2),
 ("secrets: not in what was asked", "job.rs", "            .holds(&self.person, &[&work, &asked, &told])", "            .holds(&self.person, &[&work, &told])", 2),
("secrets: not in what was told", "job.rs", "            .holds(&self.person, &[&work, &asked, &told])", "            .holds(&self.person, &[&work, &asked])", 2),
("told: the builder passes it on", "service.rs", "        let told = self.told(&by).await;", "        let told = None;", 2),
("told: of the person it is made for", "service.rs", "            let of = OfPerson { person, agent };", "            let of = OfPerson { person: \"cy\".into(), agent };", 2),
("told: for the agent that hands it in", "service.rs", "            let of = OfPerson { person, agent };", "            let of = OfPerson { person, agent: \"tinker\".into() };", 2),
("told: by the name the gateway knows it under", "service.rs", "        agent: agent.name.as_str().to_owned(),", "        agent: \"tinker\".into(),", 2),
("bridge: another agent's change has no words", "service.rs", "            let told = if host.agent == Some(agent) {", "            let told = if true {", 7),
("bridge: nor one of an agent that is not named", "service.rs", "host.agent == Some(agent)", "host.agent.as_ref().is_none_or(|a| *a == agent)", 7),
("told: on no disk once it is kept", "index.rs", " || self.to_forget {", " {", 1),
("told: for who decides", "depot.rs", "        if *asker != (Asker::Owner { decides: true }) {", "        if !matches!(asker, Asker::Owner { .. }) {", 1),
("told: has a bound", "depot.rs", "        if args.told.as_ref().is_some_and(|t| t.text.len() > MAX_TEXT) {", "        if false {", 1),
("told: goes with the hold", "index.rs", "                entry.versions[at].told = None;\n", "", 1),
("told: is kept over a compaction", "index.rs", "                            told: v.told.clone(),", "                            told: None,", 1),
("index: a record that cannot be read is not written", "index.rs", "    if payload.len() > MAX_RECORD as usize {", "    if false {", 1),
("bridge: only the builder asks what was told", "service.rs", "        if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {", "        if service.is_none() {", 7),
("bridge: a turn that ended is not told", "host.rs", "                    \"ended\" if now.as_ref().is_some_and(|(at, _)| *at == turn) => now = None,\n", "", 7),
("bridge: another turn's end does not end it", "host.rs", "\"ended\" if now.as_ref().is_some_and(|(at, _)| *at == turn) => now = None", "\"ended\" => now = None", 7),
("bridge: what no one said is not told", "host.rs", "=> now = event.text(\"message\").map(|m| (turn, m.to_owned())),", "=> now = event.text(\"message\").map(|m| (turn, m.to_owned())).or(now),", 7),
("bridge: one that began anew names other messages", "host.rs", "        if welcome.log != log {\n            return Ok(None);", "        if false {\n            return Ok(None);", 7),
("words: only what came since is asked for", "host.rs", "            since: Some(since),\n        };\n        let (welcome, mut events)", "            since: since.checked_sub(9),\n        };\n        let (welcome, mut events)", 7),
("words: nothing said, nobody asked", "service.rs", "        let Some((log, since)) = words.since() else {\n            return Ok(None);\n        };", "        let (log, since) = words.since().unwrap_or((\"L1\", 0));", 7),
("words: in the order they were taken", "service.rs", "                let here = self.here(person.as_str());\n                let mut words = here.words.lock().await;\n                let (said, since) = host.say(&log, &text).await?;", "                let here = self.here(person.as_str());\n                let (said, since) = host.say(&log, &text).await?;\n                let mut words = here.words.lock().await;", 7),
("words: go with the person", "service.rs", "            here.words.lock().await.forget();\n", "", 7),
("words: when they said it", "service.rs", "                    at: now.map_or(0, |now| now.as_millis() as u64),", "                    at: now.map_or(0, |now| now.as_secs()),", 7),
("words: another log's are other messages", "words.rs", "        if self.log != log {", "        if false {", 7),
("words: what is done with goes", "words.rs", "        self.held.drain(..done);\n", "        let _ = done;\n", 7),
("words: who waits is not let go", "words.rs", "            (None, Some(ahead)) => usize::try_from(ahead).map_or(MAX_HELD, |n| n.saturating_add(1)),", "            (None, Some(ahead)) => usize::try_from(ahead).unwrap_or(MAX_HELD),", 7),
("words: there is a most", "words.rs", "before.min(MAX_HELD - 1)", "before.min(MAX_HELD + 9)", 7),
("words: no way back", "words.rs", "        self.held.drain(..at);\n        self.held.front()", "        self.held.get(at)", 7),
("words: none in what is printed", "words.rs", "        write!(f, \"Words({})\", self.held.len())", "        write!(f, \"Words({:?})\", self.held.front().map(|h| &h.told.text))", 7),
 ("secrets: not in the log", "job.rs", "found(\"the build's log\", holds)", "found(\"the build's log\", holds).filter(|_| false)", 2),
 ("secrets: not in the output", "job.rs", "found(\"the build's output\", holds)", "found(\"the build's output\", holds).filter(|_| false)", 2),
 ("secrets: a search not made stops it", "job.rs", "            .map_err(JobError)?;\n        if let Some(outcome) = found(\"the changed tree", "            .unwrap_or_default();\n        if let Some(outcome) = found(\"the changed tree", 2),
 ("check: a find is told by the exit", "check.rs", "            Some(1) => {", "            Some(1) if false => {", 2),
 ("check: a broken search says nothing it read", "check.rs", "format!(\"it exited with {code}\")", "format!(\"it exited with {code}: {}\", String::from_utf8_lossy(&ran.log))", 2),
 ("check: whose secrets", "check.rs", "cmd.arg(account).args(paths);", "cmd.arg(person).args(paths);", 2),
 ("service: only an agent", "service.rs", "    let agent = caller.agent()?;\n    Some(Paired {\n        person: agent.acts_for.as_str().to_owned(),\n        agent: agent.name.as_str().to_owned(),\n    })", "    let who = caller.agent().map(|a| a.acts_for).or(caller.person())?;\n    Some(Paired { person: who.as_str().to_owned(), agent: String::new() })", 2),
 ("service: the person is whom it acts for", "service.rs", "        person: agent.acts_for", "        person: agent.name", 2),
 ("service: another's candidate is not found", "service.rs", "&& v.held_for.as_deref().is_none_or(|p| p == person)", "", 2),
 ("service: a tree has a bound", "service.rs", "        if args.size > build::MAX_TREE {", "        if false {", 2),
 ("service: something was asked", "service.rs", "        if args.asked.is_empty() || args.asked.iter().any(|a| a.trim().is_empty()) {", "        if false {", 2),
 ("service: so many requests", "service.rs", "        if args.asked.len() > build::MAX_ASKED {", "        if false {", 2),
 ("service: no longer than said", "service.rs", "            if got > self.args.size {", "            if false {", 2),
 ("service: the tree said", "service.rs", " || Digest::from_sha256(hash.finalize().into()) != self.args.tree {", " {", 2),
 ("service: one tree a person", "service.rs", "        if !persons.insert(person.to_owned()) {", "        if !persons.insert(person.to_owned()) && false {", 2),
 ("service: a person's turn ends", "service.rs", "        persons.remove(&self.person);", "", 2),
 ("service: one build at a time", "service.rs", "turn: Semaphore::new(1)", "turn: Semaphore::new(2)", 2),
 ("service: a job's directory goes", "service.rs", "        let _ = crate::tidy::remove(&self.0);", "", 2),
 ("service: what an earlier run left goes", "service.rs", "        crate::tidy::remove(&settings.jobs)?;\n", "", 2),
 ("service: the build outlives its agent", "service.rs", "            // No one listens any more. The work goes on without this.\n            return;", "            panic!();", 2),
 ("service: versions from the depot", "service.rs", "version: next_version(self.base.version(), &taken)", "version: next_version(self.base.version(), &Default::default())", 2),
 ("service: offered to its person", "service.rs", "self.depot.offer_told(manifest, &self.person, told)", "self.depot.offer_told(manifest, \"ana\", told)", 2),
 ("check: the account, not the person", "check.rs", "cmd.arg(account).args(paths);", "cmd.arg(person).args(paths);", 2),
 ("build config: someone's agent", "config.rs", "        if config.check.accounts.is_empty() {", "        if false {", 2),
 ("build config: an account is a plain name", "config.rs", "            if !is_account(account) {", "            if false {", 2),
 ("build config: some app", "config.rs", "        if served.is_empty() {", "        if false {", 2),
 ("build: a failure is cut to fit", "build.rs", "    if why.len() <= MAX_WHY {", "    if true {", 0),
 ("agent: the source is the one said", "build.rs", "            if base.source != Digest::sha256(&packed).into() {", "            if false {", 3),
 ("agent: git's own is left out", "build.rs", "    is_dir && path == \".git\"", "    is_dir && path.is_empty()", 3),
 ("proc: leftovers killed", "proc.rs", "    kill_group(child.id());\n    let mut log", "    let mut log", 2),
 ("proc: time limit", "proc.rs", "        if Instant::now() >= deadline {", "        if false {", 2),
 ("proc: log keeps its end", "proc.rs", "            if log.len() > keep {", "            if false {", 2),
 ("sandbox: prepared first", "sandbox.rs", "        if !self.env.join(\"toolchains\").is_file() {", "        if false {", 2),
 ("sandbox: script first", "sandbox.rs", "        if !self.script.is_file() {", "        if false {", 2),
 ("resident: reaches pub", "resident.rs", "reached(Home::new(Pub(pub_client), client));", "let _ = (reached, Home::new(Pub(pub_client), client));", 3),
 ("resident: a used ticket is removed", "resident.rs", "keep(&home_file, &addr)?;\n                used(&path)?;", "keep(&home_file, &addr)?;", 3),
 ("resident: the gateway's address is kept", "resident.rs", "keep(&gateway_file, &addr)?;\n", "", 3),
 ("config: relative to its file", "config.rs", "            if p.is_relative() {", "            if p.is_relative() && false {", 2),
 ("config: unknown keys refused", "config.rs", "#[serde(deny_unknown_fields)]\npub struct SandboxConfig", "pub struct SandboxConfig", 2),
 ("tidy: permissions given back", "tidy.rs", "            reopen(dir)?;\n", "", 2),
 ("follow: nothing moved, nothing done", "follow.rs", "        if previous.as_deref() == Some(hex.as_str()) {", "        if false {", 4),
 ("follow: not someone's directory", "follow.rs", "            Ok(m) if !m.file_type().is_symlink() => {", "            Ok(m) if false && !m.file_type().is_symlink() => {", 4),
 ("follow: a wrong part is fetched again", "follow.rs", "                Err(f) if f.code == Code::DigestMismatch => {", "                Err(f) if false && f.code == Code::DigestMismatch => {", 4),
 ("follow: an unchanged file is not fetched", "follow.rs", "                && !to.exists()\n", "                && false\n", 4),
 ("follow: the one before is kept", "follow.rs", "            if name == keep || Some(&*name) == before {", "            if name == keep {", 4),
 ("follow: the others go", "follow.rs", "            let _ = fs::remove_dir_all(entry.path());", "            let _ = entry;", 4),
 ("follow: a list is refused", "follow.rs", "        if m.files().is_empty() {", "        if false {", 4),
 ("follow: changed at home, only where said", "follow.rs", "        if !self.changes && matches!", "        if false && matches!", 4),
 ("follow config: changes only where said", "config.rs", "                changes: f.changes,", "                changes: true,", 4),
 ("follow config: roots distinct", "config.rs", "            if follows.iter().any(|o| o.root == root) {", "            if false {", 4),
 ("follow program: a used ticket is removed", "bin/kuri-pub-follow.rs", "                keep(&home_file, &addr)?;\n                used(&path)?;", "                keep(&home_file, &addr)?;", 4),
 ("channel program: the current is marked", "bin/kuri-pub-channel.rs", "let mark = if Some(&v) == at.as_ref() { \" <-\" } else { \"\" };", "let mark = \"\";", 3),
 ("channel program: expects where it looked", "bin/kuri-pub-channel.rs", "let expect = Some(now.as_ref().and_then(|f| f.seq).unwrap_or(0));", "let expect = Some(0);", 3),
 ("client: a fetch resumes", "lib.rs", "                offset: Some(have),", "                offset: Some(0),", 3),
 ("client: a fetch is checked", "lib.rs", "        if len != size || hashed != *digest {", "        if len != size {", 3),
 ("client: a fetch gives up", "lib.rs", "                if stalls >= STALLS {", "                if false {", 3),
 ("client: a whole fetch is bounded", "lib.rs", "            if bytes.len() as u64 > max {", "            if false {", 3),
 ("client: what came before a break counts", "lib.rs", "            Ok(0) | Err(_) => break,", "            Ok(0) => break,\n            Err(_) => return Ok(0),", 3),
 ("client: a failure to write is the caller's", "lib.rs", "        to.write_all(&buf[..n]).await?;", "        let _ = to.write_all(&buf[..n]).await;", 3),
 ("client: what came is written out", "lib.rs", "    to.flush().await?;\n    Ok(got)", "    Ok(got)", 3),
 ("follow config: a root as its components", "config.rs", "resolve(f.root).components().collect();", "resolve(f.root);", 4),
 ("follow: a good tick ends a failure", "lib.rs", "            self.0.remove(&what);\n", "", 4),
 ("client: set_channel passes expect", "lib.rs", "                expect,\n", "                expect: None,\n", 3),
 ("front: a say has a bound", "builder.dart", "  if (utf8.encode(text).length > maxSay) {", "  if (false) {", 5),
 ("front: an event has one known key", "builder.dart", "  if (known.length > 1) {", "  if (false) {", 5),
 ("front: an item has a bound", "builder.dart", "      if (at + arg > maxItem) {", "      if (arg > maxItem) {", 5),
 ("front: an unfinished item has a bound", "builder.dart", "        if (_held.length > maxItem) {", "        if (false) {", 5),
 ("front: an item that stops is broken", "builder.dart", "      if (_reader.midItem) {", "      if (false) {", 5),
 ("front: the builder's refusal is its fault", "builder.dart", "      if (e.fault == FaultCode.app) throw DepotFault.parse(e.message);", "", 5),
 ("front: finished once", "builder.dart", "    if (_finished || _over) return;", "    if (_over) return;", 5),
 ("front: a missing channel is at nothing", "depot.dart", "      if (f.code == 'not_found') return null;", "", 5),
 ("front: undo moves only from where the change left it", "front.dart", "        expect: change.seq,", "        expect: 0,", 5),
 ("front: turns one after another", "front.dart", "    final next = _turns.then((_) => turn());", "    final next = turn();", 5),
 ("front: words not sent are not shown", "front.dart", "      c.lines.add(ChatLine('error', 'Not sent: $e'));", "      rethrow;", 5),
 ("front: nothing said after Done", "front.dart", "    if (c != null && c.open && c.finished) {", "    if (c != null && c.open && c.finished && false) {", 5),
 ("front: every failure of undo is shown", "front.dart", "    } catch (e) {\n      // Not the builder's answer", "    } on StateError catch (e) {\n      // Not the builder's answer", 5),
 ("front: a gone panel is left alone", "main.dart", "    if (sent && mounted && _words.text == words) {", "    if (sent && _words.text == words) {", 5),
 ("front: a stream that breaks as it ends", "front.dart", "      await _chat?.finish();\n    } catch (e) {", "      await _chat?.finish();\n    } on StateError catch (e) {", 5),
 ("front: a map's entries are two elements", "builder.dart", "      final elements = major == 5 ? 2 * arg : arg;\n      if (at + elements > maxItem) {", "      final elements = major == 5 ? 2 * arg : arg;\n      if (at + arg > maxItem) {", 5),
 ("front: one conversation per version", "front.dart", "    if (c == null || !c.open) {", "    if (true) {", 5),
 ("args: a field nobody knows is refused", "methods.rs", "#[serde(deny_unknown_fields)]\npub struct SetChannelArgs {", "pub struct SetChannelArgs {", 0),
 ("args: nor one within an offer's words", "told.rs", "    #[serde(remote = \"Told\", deny_unknown_fields)]", "    #[serde(remote = \"Told\")]", 0),
 ("args: null asks for nothing", "args.rs", "        Value::Null => Value::Map(Vec::new()),\n", "", 0),
 ("tree: changed while read", "tree.rs", "            if copied != size || file.read(&mut more)? != 0 {", "            if false {", 0),
 ("tree: read order", "tree.rs", "            && last.path.as_bytes() >= entry.path.as_bytes()", "            && false", 0),
 ("tree: read parent exists", "tree.rs", "            && !dirs.contains(parent)", "            && false", 0),
 ("tree: read padding zero", "tree.rs", "                if padding.iter().any(|&b| b != 0) {", "                if false {", 0),
 ("tree: read nothing after end", "tree.rs", "            if input.read(&mut more)? != 0 {", "            if false {", 0),
 ("tree: read two zero blocks", "tree.rs", "            if h != [0u8; BLOCK] {\n                return Err(not_canonical(\"one zero block", "            if false {\n                return Err(not_canonical(\"one zero block", 0),
 ("tree: read header canonical", "tree.rs", "    if header(&entry).is_none_or(|canonical| canonical != *h) {", "    if header(&entry).is_some_and(|_| false) {", 0),
 ("tree: read empty destination", "tree.rs", "    if fs::read_dir(dest)?.next().is_some() {", "    if false {", 0),
 ("tree: read keeps exec bit", "tree.rs", "                if entry.executable {\n                    fs::set_permissions", "                if false {\n                    fs::set_permissions", 0),
 ("files: setup alone", "service.rs", "if !service.is_some_and(|s| serves.is_some_and(|m| m.serves(s.as_str()))) {", "if false {", 9),
 ("files: a ticket is read first", "service.rs", "if ticket.parse::<Ticket>().is_err() {", "if false {", 9),
 ("files: arguments not known", "service.rs", "kuri_pub::args::read(args).map_err(|e| Fault::new(Code::BadName, format!(\"{method}: {e}\")))", "kuri_link::from_value(args).map_err(|e| Fault::new(Code::BadName, format!(\"{method}: {e}\")))", 9),
 ("files: one pairing at a time", "keeper.rs", "        if it.paired() {\n            return Err(", "        if false {\n            return Err(", 9),
 ("files: a pairing that failed leaves nothing", "keeper.rs", "            now.stop().await;\n            it.unpair()?;\n", "            now.stop().await;\n", 9),
 ("files: a stop drops the pairing", "keeper.rs", "            running.stop().await;\n        }\n        it.unpair()?;\n        Ok(it.standing())", "            running.stop().await;\n        }\n        Ok(it.standing())", 9),
 ("files: a stop drops the key", "keeper.rs", "for name in [TICKET, GATEWAY, KEY] {", "for name in [TICKET, GATEWAY] {", 9),
 ("files: only a paired one is begun", "keeper.rs", "if it.at.join(GATEWAY).exists() || it.at.join(TICKET).exists() {", "if true {", 9),
 ("files: a paired one is begun", "keeper.rs", "if it.at.join(GATEWAY).exists() || it.at.join(TICKET).exists() {", "if it.at.join(TICKET).exists() {", 9),
 ("files: one program for a state", "keeper.rs", "                return Err(said(&lock, &\"this program runs already\"));", "", 9),
 ("files: state closed to others", "keeper.rs", "if is.permissions().mode() & 0o077 & !mode != 0 {", "if false {", 9),
 ("files: the key only while paired", "keeper.rs", "key: paired.then(|| self.key()).flatten(),", "key: self.key().or(Some(String::new())),", 9),
 ("files: a service ends with its pipe", "child.rs", "        let _ = kill_process(getpid(), Signal::TERM);\n", "", 9),
 ("files: a ticket is not quoted", "child.rs", ".map_err(|_| format!(\"{AS_SERVICE} is for this program itself, not for a person\"))", ".map_err(|e| e.to_string())", 9),
 ("files: a share of another machine's", "child.rs", "        0x6969 => Some(\"NFS\"),\n", "", 9),
 ("files: every folder is tried", "child.rs", "            wrong.push(format!(\"{}: {e}\", at.display()));\n", "            wrong = vec![format!(\"{}: {e}\", at.display())];\n", 9),
 ("files: a trial leaves nothing", "child.rs", "        let _ = fs::remove_file(name);\n", "        let _ = name;\n", 9),
 ("files: a channel in use is left", "child.rs", "        Ok(found) => {\n            let at = found.manifest.version();", "        Ok(found) => {\n            let _ = depot.set_channel(ready.manifest(), &channel, None).await;\n            let at = found.manifest.version();", 9),
 ("files: no folder made for a disk", "keeper.rs", "    match std::fs::DirBuilder::new().mode(mode).create(at) {", "    match std::fs::DirBuilder::new().recursive(true).mode(mode).create(at) {", 9),
 ("files: the store is the depot's alone", "keeper.rs", "let mode = if at == store { 0o700 } else { 0o755 };", "let mode = 0o755;", 9),
 ("mark: another name each time", "mark.rs", "format!(\"{START}{}\", random::<8>()?)", "format!(\"{START}0011223344556677\")", 9),
 ("mark: readable by others", "mark.rs", "from_mode(0o644)", "from_mode(0o600)", 9),
 ("mark: only a mark is removed", "mark.rs", "    if !is_mark(name) {", "    if false {", 9),
 ("mark: the whole name", "mark.rs", "n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit())", "!n.is_empty()", 9),
 ("mark: only a file is removed", "mark.rs", "Ok(found) if found.is_file() => fs::remove_file(at),", "Ok(found) if found.is_file() || found.is_dir() => fs::remove_file(&at).or_else(|_| fs::remove_dir(at)),", 9),
 ("mark: old ones go", "mark.rs", "            remove(dir, name)?;\n", "            let _ = name;\n", 9),
 ("files config: a service at least", "config.rs", "if services.is_empty() {", "if false {", 9),
 ("files config: whole paths", "config.rs", "if !path.is_absolute() || !path.components().all(plain) {", "if false {", 9),
 ("files config: no way up", "config.rs", "if !path.is_absolute() || !path.components().all(plain) {", "if !path.is_absolute() {", 9),
 ("files config: folders apart", "config.rs", "        apart(&folders)?;\n", "", 9),
 ("files config: neither in the other", "config.rs", "real[n].starts_with(&real[m]) || real[m].starts_with(&real[n])", "real[m].starts_with(&real[n])", 9),
 ("files config: apart by links too", "config.rs", "map(|(_, path)| resolved(path))", "map(|(_, path)| path.clone())", 9),
 ("files config: not root", "config.rs", "if found.uid == 0 {", "if false {", 9),
 ("files config: the whole name of a user", "config.rs", "fields.next() == Some(&user);", "fields.next().is_some_and(|n| n.starts_with(&*user));", 9),
 ("tree: directory mode pinned", "tree.rs", "        executable: matches!(kind, EntryKind::Dir) || mode_field == \"0000755\",", "        executable: mode_field == \"0000755\",", 0),
]
only = sys.argv[1:]
bad = []
if only == ["--find"]:
    lost = [name for name, f, old, _, crate in M if not (CRATES[crate][0] / f).is_file() or old not in (CRATES[crate][0] / f).read_text()]
    print("\n".join(f"{name}: pattern not found" for name in lost) or f"all {len(M)} mutations find their place")
    sys.exit(1 if lost else 0)
# A name that matches nothing would leave "all killed" true of nothing.
for name in sorted(set(only) - {m[0] for m in M}):
    bad.append(f"{name}: no such mutation"); print("NONAME", name)
skipped = 0
if not os.environ.get("CHROME"):
    left = [m for m in M if m[4] not in IN_A_BROWSER]
    skipped = len([m for m in M if not only or m[0] in only]) - len([m for m in left if not only or m[0] in only])
    M = left
# Every crate's tests must pass as they are: a test that is already red
# would "kill" every mutation.
for crate in sorted({m[4] for m in M if not only or m[0] in only}):
    status, out = run_tests(*CRATES[crate][1])
    if status != 0:
        sys.exit(f"the tests of {CRATES[crate][0]} fail before any mutation:\n{out[-2000:]}")
ran = 0
for name, f, old, new, crate in M:
    if only and name not in only: continue
    ran += 1
    S, tests = CRATES[crate]
    p = S / f; src = p.read_text()
    n = src.count(old)
    if n < 1: bad.append(f"{name}: pattern not found"); print("NOPATTERN", name); continue
    p.write_text(src.replace(old, new, 1))
    try:
        status, out = run_tests(*tests)
        if status is None: bad.append(f"{name}: HUNG, a test has no time limit"); print("HUNG    ", name)
        elif status == 0: bad.append(f"{name}: SURVIVED"); print("SURVIVED", name)
        elif ("error[" in out and "test result" not in out) or "Failed to load" in out:
            bad.append(f"{name}: did not compile"); print("NOCOMPILE", name, out[max(out.find('error['), out.find('Failed to load')):][:300])
        else: print("killed  ", name)
    finally:
        p.write_text(src)
print("\n".join(bad) or "all killed", f"({ran} of {len(M) + skipped} mutations run)")
if skipped:
    print(f"{skipped} not run: they need a browser, and CHROME is not set")
