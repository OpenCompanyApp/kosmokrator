//! Which project config files and MCP servers the user has reviewed.
//!
//! A config file arrives with the repository, so whoever wrote the repository
//! controls it. Until the user trusts it, only settings that can't widen
//! permissions, redirect credentials or start programs are read from it. Trust
//! belongs to the exact content: a changed file has to be trusted again. The
//! format is shared with the PHP version.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use kosmo_login::files;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FILE: &str = "trusted-projects.json";
/// Hashes kept per project; older ones are dropped.
const MAX_HASHES: usize = 8;

pub struct Trust {
    file: PathBuf,
    everything: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Content {
    version: u32,
    #[serde(default)]
    projects: BTreeMap<String, Entry>,
}

#[derive(Default, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    config: Vec<String>,
    /// MCP servers and the fingerprint of the definition that was reviewed.
    #[serde(default, deserialize_with = "map_or_list")]
    mcp: BTreeMap<String, String>,
}

/// PHP writes an empty map as a list.
fn map_or_list<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeMap<String, String>, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    if value.is_array() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

impl Trust {
    /// `everything` comes from `KOSMO_TRUST_PROJECT`, for automated runs.
    pub fn new(user_folder: &Path, everything: Option<&str>) -> Self {
        let everything =
            everything.is_some_and(|value| ["1", "true", "yes", "on"].contains(&value.to_lowercase().as_str()));
        Self { file: user_folder.join(FILE), everything }
    }

    pub fn is_trusted(&self, folder: &Path, content: &[u8]) -> bool {
        self.everything
            || self.read().projects.get(&key(folder)).is_some_and(|entry| entry.config.contains(&hash(content)))
    }

    /// Trusts this content of the project's config file.
    pub fn trust(&self, folder: &Path, content: &[u8]) -> io::Result<()> {
        self.change(|projects| {
            let entry = projects.entry(key(folder)).or_default();
            let hash = hash(content);
            entry.config.retain(|known| *known != hash);
            entry.config.push(hash);
            let excess = entry.config.len().saturating_sub(MAX_HASHES);
            entry.config.drain(..excess);
        })
    }

    pub fn is_server_trusted(&self, project: &Path, name: &str, fingerprint: &str) -> bool {
        let known = |entry: &Entry| entry.mcp.get(name).is_some_and(|known| known == fingerprint);
        self.everything || self.read().projects.get(&key(project)).is_some_and(known)
    }

    /// Trusts this definition of an MCP server of the project.
    pub fn trust_server(&self, project: &Path, name: &str, fingerprint: String) -> io::Result<()> {
        self.change(|projects| {
            projects.entry(key(project)).or_default().mcp.insert(name.to_owned(), fingerprint);
        })
    }

    /// Forgets everything about a project. Returns whether there was anything.
    pub fn revoke(&self, folder: &Path) -> io::Result<bool> {
        let mut existed = false;
        self.change(|projects| existed = projects.remove(&key(folder)).is_some())?;
        Ok(existed)
    }

    fn read(&self) -> Content {
        fs::read(&self.file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    fn change(&self, change: impl FnOnce(&mut BTreeMap<String, Entry>)) -> io::Result<()> {
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let lock =
            File::options().write(true).create(true).truncate(false).open(self.file.with_extension("json.lock"))?;
        lock.lock()?;
        let mut content = self.read();
        content.version = 1;
        change(&mut content.projects);

        let mut text = serde_json::to_vec_pretty(&content)?;
        text.push(b'\n');
        files::replace(&self.file, &text)
    }
}

fn key(folder: &Path) -> String {
    folder.canonicalize().unwrap_or_else(|_| folder.to_owned()).to_string_lossy().into_owned()
}

fn hash(content: &[u8]) -> String {
    Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_belongs_to_the_content() {
        let folder = tempfile::tempdir().unwrap();
        // As the PHP version writes it.
        let project = folder.path().canonicalize().unwrap();
        let known = format!(
            "{{\"version\":1,\"projects\":{{\"{}\":{{\"config\":[\"{}\"],\"mcp\":[]}}}}}}",
            project.display(),
            hash(b"old")
        );
        fs::write(folder.path().join(FILE), known).unwrap();
        let trust = Trust::new(folder.path(), None);
        assert!(trust.is_trusted(&project, b"old") && !trust.is_trusted(&project, b"new"));
        trust.trust(&project, b"new").unwrap();
        assert!(trust.is_trusted(&project, b"old") && trust.is_trusted(&project, b"new"));
        assert!(!trust.is_trusted(folder.path().parent().unwrap(), b"new"));
        assert!(trust.revoke(&project).unwrap() && !trust.revoke(&project).unwrap());
        assert!(!trust.is_trusted(&project, b"new"));
        assert!(Trust::new(folder.path(), Some("1")).is_trusted(&project, b"anything"));
        assert!(!Trust::new(folder.path(), Some("0")).is_trusted(&project, b"anything"));
    }
}
