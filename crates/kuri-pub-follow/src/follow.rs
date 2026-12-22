//! One look at one channel, and the swap if it moved.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use kuri_pub::{Channel, Code, Fault, Kind, Manifest, Name, Origin};
use kuri_pub_client::Pub;

/// One channel followed into one root.
#[derive(Debug, Clone)]
pub struct Follow {
    /// The kind of what is followed.
    pub kind: Kind,
    /// Its name.
    pub name: Name,
    /// The channel.
    pub channel: Channel,
    /// The link the web server serves through.
    pub root: PathBuf,
    /// Whether a version this home changed may be served here. Without it
    /// the root stays as it is when the channel is moved to one: what speaks
    /// for an owner is served as upstream made it, whoever moves a channel.
    pub changes: bool,
}

fn storage(e: impl std::fmt::Display) -> Fault {
    Fault::new(Code::Storage, e.to_string())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

impl Follow {
    /// Where the versions are kept: `<root>.versions`.
    pub fn versions(&self) -> PathBuf {
        with_suffix(&self.root, ".versions")
    }

    /// Where the follower says what the root serves: `<root>.json`.
    pub fn serving(&self) -> PathBuf {
        with_suffix(&self.root, ".json")
    }

    /// Says, in [`Follow::serving`], that the root serves `m`: written
    /// after the swap, so a page that reads it there and then reloads gets
    /// that version. Replaced whole, by a rename. Every value is a name,
    /// which the contract keeps free of quotes, backslashes and control
    /// characters, or a digest, so none needs escaping in JSON.
    fn say_serving(&self, m: &Manifest) -> Result<(), Fault> {
        let text = format!(
            "{{\"kind\":\"{}\",\"name\":\"{}\",\"channel\":\"{}\",\"version\":\"{}\",\"manifest\":\"{}\"}}\n",
            m.kind(),
            m.name(),
            self.channel,
            m.version(),
            m.digest()
        );
        let path = self.serving();
        if fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        let next = with_suffix(&path, ".next");
        fs::write(&next, &text).map_err(storage)?;
        fs::rename(&next, &path).map_err(storage)
    }

    /// What the link holds for the version with this digest, relative to
    /// the link's own directory, so the tree can move as a whole.
    fn target(&self, hex: &str) -> PathBuf {
        let versions = self.versions();
        PathBuf::from(versions.file_name().unwrap_or_default()).join(hex)
    }

    /// The digest the root points at now, if it is a link made here.
    fn current(&self) -> Result<Option<String>, Fault> {
        match fs::symlink_metadata(&self.root) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage(format!("{}: {e}", self.root.display()))),
            Ok(m) if !m.file_type().is_symlink() => {
                return Err(storage(format!(
                    "{} is not a link this follower made; move it away to follow {} there",
                    self.root.display(),
                    self.channel
                )));
            }
            Ok(_) => {}
        }
        let to = fs::read_link(&self.root).map_err(storage)?;
        Ok(to.file_name().map(|n| n.to_string_lossy().into_owned()))
    }

    /// Looks at the channel once. If it points at another version than the
    /// root, fetches that version and swaps the root to it; returns it.
    pub async fn once(&self, client: &Pub) -> Result<Option<Manifest>, Fault> {
        let found = client
            .on_channel(&self.kind, &self.name, &self.channel)
            .await?;
        let m = found.manifest;
        if m.files().is_empty() {
            return Err(Fault::new(
                Code::BadManifest,
                format!(
                    "{} {} is a list: it has no files to serve",
                    m.name(),
                    m.version()
                ),
            ));
        }
        if !self.changes && matches!(m.origin(), Some(Origin::Patch { .. })) {
            return Err(Fault::new(
                Code::ReadOnly,
                format!(
                    "{} {} was changed at home, and {} serves only what upstream \
                     made (`changes = true` would allow it)",
                    m.name(),
                    m.version(),
                    self.root.display()
                ),
            ));
        }
        let hex = m.digest().hex().to_owned();
        let previous = self.current()?;
        if previous.as_deref() == Some(hex.as_str()) {
            // A root swapped by a follower that did not say so yet.
            self.say_serving(&m)?;
            return Ok(None);
        }
        let versions = self.versions();
        let dir = versions.join(&hex);
        if !dir.is_dir() {
            let before = previous.as_ref().map(|hex| versions.join(hex));
            let part = versions.join(format!("{hex}.part"));
            self.fetch(client, &m, &part, before.as_deref()).await?;
            fs::rename(versions.join(format!("{hex}.part")), &dir).map_err(storage)?;
        }
        let next = with_suffix(&self.root, ".next");
        if fs::symlink_metadata(&next).is_ok() {
            fs::remove_file(&next).map_err(storage)?;
        }
        std::os::unix::fs::symlink(self.target(&hex), &next).map_err(storage)?;
        fs::rename(&next, &self.root).map_err(storage)?;
        self.say_serving(&m)?;
        self.prune(&hex, previous.as_deref());
        Ok(Some(m))
    }

    /// Fetches every file of `m` into `part`. A part left by a fetch that
    /// stopped is carried on from what it holds; a file in it that turns
    /// out wrong is fetched again from its start.
    ///
    /// A new version leaves most files as they were, so one that `before`,
    /// the version being served, seems to hold is copied from there, and
    /// checked against its digest like any other.
    async fn fetch(
        &self,
        client: &Pub,
        m: &Manifest,
        part: &Path,
        before: Option<&Path>,
    ) -> Result<(), Fault> {
        for file in m.files() {
            // The manifest's paths are checked: relative, `/`-separated,
            // no `.` or `..` (contract.md §2).
            let to = part.join(&file.path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(storage)?;
            }
            if let Some(held) = before.map(|dir| dir.join(&file.path))
                && fs::metadata(&held).is_ok_and(|now| now.len() == file.size)
                && !to.exists()
            {
                // One copied in part is carried on like any other.
                let _ = fs::copy(&held, &to);
            }
            match client.fetch(&file.digest, file.size, &to).await {
                Err(f) if f.code == Code::DigestMismatch => {
                    fs::remove_file(&to).map_err(storage)?;
                    client.fetch(&file.digest, file.size, &to).await?;
                }
                other => other?,
            }
        }
        Ok(())
    }

    /// Removes every version but `keep` and the one before it. A failure
    /// here only leaves a directory behind; the next swap tries again.
    fn prune(&self, keep: &str, before: Option<&str>) {
        let Ok(entries) = fs::read_dir(self.versions()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == keep || Some(&*name) == before {
                continue;
            }
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
