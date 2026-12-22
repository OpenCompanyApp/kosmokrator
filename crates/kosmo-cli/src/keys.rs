//! Keys that were entered in the interface, in a file only the user can read.

use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::files;

const FILE: &str = "auth.json";

#[derive(Default, Serialize, Deserialize)]
struct Content {
    version: u32,
    /// By provider.
    #[serde(default)]
    keys: BTreeMap<String, String>,
    /// What another version put here.
    #[serde(flatten)]
    rest: Map<String, Value>,
}

/// The saved keys by provider. Without the file there are none.
pub fn load(user_folder: &Path) -> Result<BTreeMap<String, String>, String> {
    read(user_folder).map(|content| content.keys)
}

fn read(user_folder: &Path) -> Result<Content, String> {
    let path = user_folder.join(FILE);
    match fs::read(&path) {
        Ok(text) => serde_json::from_slice(&text).map_err(|_| format!("{} is damaged.", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Content::default()),
        Err(error) => Err(format!("Can't read {}: {error}.", path.display())),
    }
}

/// Saves the key of a provider, or forgets it.
pub fn save(user_folder: &Path, provider: &str, key: Option<&str>) -> Result<(), String> {
    let mut content = read(user_folder)?;
    content.version = 1;
    match key {
        Some(key) => content.keys.insert(provider.to_owned(), key.to_owned()),
        None => content.keys.remove(provider),
    };
    let path = user_folder.join(FILE);
    let text = serde_json::to_vec_pretty(&content).map_err(|error| error.to_string())?;
    let saved = files::replace(&path, &text)
        // Whatever it was before.
        .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o600)));
    saved.map_err(|error| format!("Can't save the key in {}: {error}.", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_keys_private() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        assert!(load(folder.path()).unwrap().is_empty());
        fs::write(&path, r#"{"version": 1, "keys": {"a": "1"}, "codex": {"token": "t"}}"#).unwrap();
        save(folder.path(), "z", Some("2")).unwrap();
        save(folder.path(), "a", None).unwrap();
        assert_eq!(load(folder.path()).unwrap(), BTreeMap::from([("z".to_owned(), "2".to_owned())]));
        assert!(fs::read_to_string(&path).unwrap().contains("\"token\": \"t\""));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        fs::write(&path, "{").unwrap();
        assert!(save(folder.path(), "z", None).unwrap_err().contains("damaged"));
    }
}
