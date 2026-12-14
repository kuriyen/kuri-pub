//! Makes the archive BG3 Mod Manager imports a list of mods from, and
//! publishes it, so that `deliver` can put it where a PC reads it.
//!
//! ```text
//! kuri-pub-bg3mm STATE NAME VERSION
//! ```
//!
//! STATE is as for `kuri-pub-channel`. NAME and VERSION name a version of
//! kind `mod.bg3`: a list, whose members, in order, are the load order (a
//! list may name lists; each version counts once, where first reached), or
//! one mod. Every `.pak` of every member goes in the archive; each that
//! declares a module (`Mods/<folder>/meta.lsx`) is named in the order, and
//! one that declares none is an override, which the game loads without an
//! order. The archive is published as version VERSION of NAME, kind
//! `bg3mm`, holding one file, `NAME.zip`, with the list as its one
//! dependency. In BG3 Mod Manager: File, Import Order & Mods from Archive,
//! then choose the order called NAME.
//!
//! The same list always makes the same archive, so running it again
//! publishes nothing new.

use std::io::Write;
use std::path::{Path, PathBuf};

use kuri_link::{Node, Relays};
use kuri_pub::{Dep, Digest, Kind, Manifest, ManifestBuilder, Name, Origin, Version};
use kuri_pub_bg3::archive::{self, Content};
use kuri_pub_bg3::{Module, module_of};
use kuri_pub_client::Pub;
use kuri_pub_client::home::{Found, find, keep, used};
use sha2::{Digest as _, Sha256};

/// The kind mods are published as.
const MODS: &str = "mod.bg3";
/// The kind the archives are published as.
const ARCHIVES: &str = "bg3mm";
/// The most versions one list may reach, as for `deliver`.
const MAX_MEMBERS: usize = kuri_pub::methods::MAX_DELIVER;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("kuri-pub-bg3mm: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|a| format!("{} is not UTF-8", a.to_string_lossy()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [state, name, version] = &args[..] else {
        return Err("usage: kuri-pub-bg3mm STATE NAME VERSION".into());
    };
    let mods = Kind::new(MODS).map_err(|e| e.to_string())?;
    let name = Name::new(name).map_err(|e| e.to_string())?;
    let version = Version::new(version).map_err(|e| e.to_string())?;

    let state = Path::new(state);
    std::fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    // Each run its own, so two runs at once do not clear each other's.
    let work = tempfile::Builder::new()
        .prefix("bg3mm.")
        .tempdir_in(state)
        .map_err(|e| format!("{}: {e}", state.display()))?;
    let work = work.path();

    let key_file = state.join("client.key");
    let key = kuri_link::load_or_create_key(&key_file)
        .map_err(|e| format!("{}: {e}", key_file.display()))?;
    let home_file = state.join("home");
    let home = find(&home_file, &state.join("home.ticket"))?;
    let node = Node::builder()
        .secret_key(key)
        .relays(Relays::None)
        .bind()
        .await
        .map_err(|e| e.to_string())?;
    let home = match home {
        Found::Kept(addr) => addr,
        Found::Ticket(ticket, path) => {
            let addr = node
                .pair(&ticket)
                .await
                .map_err(|e| format!("pairing: {e}"))?;
            keep(&home_file, &addr)?;
            used(&path)?;
            addr
        }
    };
    let result = async {
        let client = Pub(node
            .connect(home, kuri_pub::APP)
            .await
            .map_err(|e| format!("reaching {}: {e}", kuri_pub::APP))?);
        let list = client
            .manifest(&mods, &name, &version)
            .await
            .map_err(|f| format!("{mods}/{name} {version}: {f}"))?;
        let members = members(&client, &list).await?;
        let made = make(&client, &members, &name, work).await?;
        let manifest = ManifestBuilder::new(
            &Kind::new(ARCHIVES).map_err(|e| e.to_string())?,
            &name,
            &version,
        )
        .file(&made.file, &made.digest, made.size)
        .deps(&[Dep {
            kind: mods.clone(),
            name: name.clone(),
            req: version.as_str().to_owned(),
        }])
        .origin(&Origin::Upload)
        .build()
        .map_err(|f| format!("the manifest: {f}"))?;
        client
            .put_missing(std::slice::from_ref(&made.digest), |_| made.path.clone())
            .await
            .map_err(|f| f.to_string())?;
        client.publish(&manifest).await.map_err(|f| f.to_string())?;
        Ok::<_, String>((manifest, made))
    }
    .await;
    node.shutdown().await;
    let (manifest, made) = result?;

    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "{ARCHIVES}/{name} {version}: {} ({}, {} bytes)",
        manifest.digest(),
        made.file,
        made.size
    );
    for (i, m) in made.order.iter().enumerate() {
        let v = m.version().map(|v| format!(" {v}")).unwrap_or_default();
        let _ = writeln!(out, "  {}. {}{v}  {}", i + 1, m.name, m.uuid);
    }
    for o in &made.overrides {
        let _ = writeln!(out, "  override: {o}");
    }
    Ok(())
}

/// The mods `list` names, in order: its members when it is a list (lists
/// within it expanded where reached, each version once), or itself.
async fn members(client: &Pub, list: &Manifest) -> Result<Vec<Manifest>, String> {
    let is_list = |m: &Manifest| m.files().is_empty() && !m.deps().is_empty();
    if !is_list(list) {
        if list.files().is_empty() {
            return Err(format!(
                "{} {} has no files and no deps",
                list.name(),
                list.version()
            ));
        }
        return Ok(vec![list.clone()]);
    }
    let mut seen = vec![list.digest().clone()];
    // The deps asked for already, so a version named many times is asked
    // for once.
    let mut asked: std::collections::HashSet<(String, String)> = Default::default();
    let mut found = Vec::new();
    // Each open list and the index of its next dep.
    let mut stack: Vec<(Manifest, usize)> = vec![(list.clone(), 0)];
    while let Some((m, next)) = stack.pop() {
        let Some(dep) = m.deps().get(next) else {
            continue;
        };
        stack.push((m.clone(), next + 1));
        if dep.kind.as_str() != MODS {
            return Err(format!(
                "{} {} names {} {}, which is not a {MODS}",
                m.name(),
                m.version(),
                dep.kind,
                dep.name
            ));
        }
        if !asked.insert((dep.name.as_str().to_owned(), dep.req.clone())) {
            continue;
        }
        let version =
            Version::new(&dep.req).map_err(|e| format!("{} {}: {e}", dep.name, dep.req))?;
        let member = client
            .manifest(&dep.kind, &dep.name, &version)
            .await
            .map_err(|f| {
                format!(
                    "{} {} names {} {}: {f}",
                    m.name(),
                    m.version(),
                    dep.name,
                    dep.req
                )
            })?;
        if seen.contains(member.digest()) {
            continue;
        }
        seen.push(member.digest().clone());
        if seen.len() > MAX_MEMBERS {
            return Err(format!("the list reaches more than {MAX_MEMBERS} versions"));
        }
        if is_list(&member) {
            stack.push((member, 0));
        } else {
            found.push(member);
        }
    }
    Ok(found)
}

/// An archive made.
struct Made {
    path: PathBuf,
    file: String,
    digest: Digest,
    size: u64,
    order: Vec<Module>,
    overrides: Vec<String>,
}

/// Fetches every package of `members` into `work`, reads what each
/// declares, and writes the archive there.
async fn make(
    client: &Pub,
    members: &[Manifest],
    name: &Name,
    work: &Path,
) -> Result<Made, String> {
    let mut order: Vec<Module> = Vec::new();
    let mut overrides = Vec::new();
    // (name in the archive, where it is, whose it is)
    let mut paks: Vec<(String, PathBuf, String)> = Vec::new();
    let mut bytes = 0u64;
    for m in members {
        let whose = format!("{} {}", m.name(), m.version());
        let mut any = false;
        for f in m.files() {
            // A manifest's path segments hold no `\`, `:` or other name
            // Windows refuses (the contract's segment rule, checked when the
            // manifest is read), so the last one is a file name as it is.
            let base = f.path.rsplit('/').next().unwrap_or(&f.path);
            if !base.to_ascii_lowercase().ends_with(".pak") {
                continue;
            }
            any = true;
            let folded = archive::windows_case(base);
            if let Some((_, _, other)) = paks
                .iter()
                .find(|(n, _, _)| archive::windows_case(n) == folded)
            {
                return Err(format!(
                    "{whose} and {other} both have a package named {base}, and BG3 Mod Manager puts every package in one folder"
                ));
            }
            // Refused before it is fetched, not after: the archive could not
            // hold it anyway.
            bytes += f.size;
            if bytes > archive::MAX_ARCHIVE {
                return Err(format!(
                    "the packages come to more than the {} bytes BG3 Mod Manager reads in one archive, at {whose}",
                    archive::MAX_ARCHIVE
                ));
            }
            let at = work.join(format!("{}.pak", f.digest.hex()));
            if !at.exists() {
                client
                    .fetch(&f.digest, f.size, &at)
                    .await
                    .map_err(|e| format!("{whose}: fetching {}: {e}", f.path))?;
            }
            let file = std::fs::File::open(&at).map_err(|e| format!("{}: {e}", at.display()))?;
            let module = module_of(std::io::BufReader::new(file), base)
                .map_err(|e| format!("{whose}: {}: {e}", f.path))?;
            match module {
                Some(module) => {
                    if let Some(same) = order.iter().find(|o| o.uuid == module.uuid) {
                        return Err(format!(
                            "{whose}: {} declares module {}, which {} declares too",
                            f.path, module.uuid, same.name
                        ));
                    }
                    order.push(module);
                }
                None => overrides.push(format!("{base} ({whose})")),
            }
            paks.push((base.to_owned(), at, whose.clone()));
        }
        if !any {
            return Err(format!("{whose} has no .pak"));
        }
    }

    let stem = archive::file_name(name.as_str());
    let json = archive::order_json(&order);
    let json_name = format!("{stem}.json");
    let mut files: Vec<(&str, Content<'_>)> =
        vec![(json_name.as_str(), Content::Bytes(json.as_bytes()))];
    for (base, at, _) in &paks {
        files.push((base, Content::File(at)));
    }
    let file = format!("{stem}.zip");
    let path = work.join("archive.zip");
    let out = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hashing = Hashing(std::io::BufWriter::new(out), Sha256::new());
    let size = archive::write_zip(&mut hashing, &files).map_err(|e| format!("the archive: {e}"))?;
    let digest = Digest::from_sha256(hashing.1.finalize().into());
    Ok(Made {
        path,
        file,
        digest,
        size,
        order,
        overrides,
    })
}

/// A writer that hashes what passes through it.
struct Hashing<W>(W, Sha256);

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
