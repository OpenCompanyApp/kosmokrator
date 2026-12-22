//! The user's keys and tokens, in a file only the user can read.

use std::{
    fs::{self, File},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::files;

const FILE: &str = "auth.json";

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("{} is damaged", .0.display())]
    Damaged(PathBuf),
    #[error("can't use {}: {}", .0.display(), .1)]
    File(PathBuf, io::Error),
}

/// Values are grouped, for example `keys` by provider and `mcp` by server.
#[derive(Debug, Clone)]
pub struct Vault {
    folder: PathBuf,
}

impl Vault {
    pub fn new(user_folder: &Path) -> Self {
        Self { folder: user_folder.to_owned() }
    }

    /// Everything in a group; empty when there is none.
    pub fn group(&self, group: &str) -> Result<Map<String, Value>, VaultError> {
        Ok(match self.read()?.remove(group) {
            Some(Value::Object(group)) => group,
            _ => Map::new(),
        })
    }

    /// `None` as well when it has an unknown shape.
    pub fn get<T: DeserializeOwned>(&self, group: &str, name: &str) -> Result<Option<T>, VaultError> {
        Ok(self.group(group)?.remove(name).and_then(|value| serde_json::from_value(value).ok()))
    }

    /// Saves a value, or forgets it. Returns whether there was one before.
    pub fn set(&self, group: &str, name: &str, value: Option<&(impl Serialize + ?Sized)>) -> Result<bool, VaultError> {
        let path = self.folder.join(FILE);
        let failed = |error| VaultError::File(path.clone(), error);
        let _lock = self.lock_file("auth.json.lock").and_then(|file| file.lock().map(|()| file)).map_err(failed)?;
        let mut content = self.read()?;
        content.entry("version").or_insert(json!(1));
        let entry = content.entry(group).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let entry = entry.as_object_mut().expect("just made sure");
        let existed = match value {
            Some(value) => {
                let value = serde_json::to_value(value).map_err(|error| failed(error.into()))?;
                entry.insert(name.to_owned(), value).is_some()
            }
            None => entry.shift_remove(name).is_some(),
        };
        let text = serde_json::to_vec_pretty(&content).map_err(|error| failed(error.into()))?;
        files::replace(&path, &text)
            // Whatever it was before.
            .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o600)))
            .map_err(failed)?;
        Ok(existed)
    }

    /// Waits for other processes that renew a token: most refresh tokens work only once.
    pub async fn renewing(&self) -> Result<File, VaultError> {
        let name = "auth.renew.lock";
        let failed = |error| VaultError::File(self.folder.join(name), error);
        let file = self.lock_file(name).map_err(failed)?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(fs::TryLockError::Error(error)) => return Err(failed(error)),
            }
        }
    }

    fn lock_file(&self, name: &str) -> io::Result<File> {
        fs::create_dir_all(&self.folder)?;
        File::options().write(true).create(true).truncate(false).mode(0o600).open(self.folder.join(name))
    }

    fn read(&self) -> Result<Map<String, Value>, VaultError> {
        let path = self.folder.join(FILE);
        match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map_err(|_| VaultError::Damaged(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(error) => Err(VaultError::File(path, error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_values_private() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        let vault = Vault::new(folder.path());
        assert!(vault.group("keys").unwrap().is_empty());
        fs::write(&path, r#"{"version": 1, "keys": {"a": "1"}, "later": {"token": "t"}}"#).unwrap();
        assert!(!vault.set("keys", "z", Some(&"2")).unwrap());
        assert!(vault.set("keys", "a", None::<&str>).unwrap());
        assert_eq!(vault.get::<String>("keys", "z").unwrap().as_deref(), Some("2"));
        assert_eq!(vault.get::<String>("keys", "a").unwrap(), None);
        assert_eq!(vault.get::<u8>("keys", "z").unwrap(), None);
        assert!(fs::read_to_string(&path).unwrap().contains("\"token\": \"t\""));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        fs::write(&path, "{").unwrap();
        assert!(vault.set("keys", "z", None::<&str>).unwrap_err().to_string().contains("damaged"));
    }
}
