//! Takes over the sessions, memories, keys and logins of the PHP version. Its own files stay as they are.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use crypto_secretbox::{KeyInit, Nonce, XSalsa20Poly1305, aead::Aead};
use jiff::Timestamp;
use kosmo_login::{Vault, VaultError, codex::Account};
use kosmo_mcp::SECRETS;
use kosmo_store::{OldDatabase, Store, StoreError};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{config, session::Folders, settings};

/// On the first start, takes over what is there. Returns what to tell the user.
pub fn first_start(folders: &Folders) -> Option<String> {
    let file = database(folders)?;
    // When the store has a problem, somebody else says so.
    let store = folders.store().ok()?;
    if store.knows_import(&file).ok()? {
        return None;
    }
    eprintln!("Taking over your sessions from the earlier version…");
    Some(import(folders, &store, &file).unwrap_or_else(|problem| {
        let _ = store.remember_import(&file);
        format!("{problem} To try it again, run `kosmo import`.")
    }))
}

/// Adds what is not here yet, from this database or from the usual one.
pub fn run(folders: &Folders, file: Option<PathBuf>) -> Result<String, String> {
    let file = file.or_else(|| database(folders)).ok_or("There is no database of an earlier version.")?;
    let store = folders.store().map_err(|error| format!("Can't open the new database: {error}."))?;
    import(folders, &store, &file)
}

fn database(folders: &Folders) -> Option<PathBuf> {
    [folders.user.join("data/kosmo.db"), folders.home.join(".kosmokrator/data/kosmokrator.db")]
        .into_iter()
        .find(|file| file.is_file())
}

fn import(folders: &Folders, store: &Store, file: &Path) -> Result<String, String> {
    let failed = |error: StoreError| format!("Can't take over what is in {}: {error}.", file.display());
    let old = OldDatabase::open(file).map_err(failed)?;
    let settings = Settings { values: old.settings().map_err(failed)?, key: credential_key(&folders.home) };
    let vault = Vault::new(&folders.user);
    let secrets = settings.save(&vault).map_err(|error| format!("Can't take over your keys: {error}."))?;
    settings.save_model(&folders.user)?;
    let done = store.import(&old).map_err(failed)?;

    let counts = [
        (done.sessions, "session", "sessions"),
        (done.memories, "memory", "memories"),
        (secrets.keys, "key", "keys"),
        (secrets.logins, "ChatGPT login", "ChatGPT logins"),
        (secrets.servers, "MCP secret", "MCP secrets"),
    ];
    let counts = counts.into_iter().filter(|(count, ..)| *count > 0);
    let counts: Vec<_> =
        counts.map(|(count, one, more)| format!("{count} {}", if count == 1 { one } else { more })).collect();
    let mut told = match counts.split_last() {
        None => "There was nothing new to take over from the earlier version.".to_owned(),
        Some((last, [])) => format!("Took over {last} from the earlier version."),
        Some((last, others)) => format!("Took over {} and {last} from the earlier version.", others.join(", ")),
    };
    if secrets.unreadable > 0 {
        told +=
            &format!(" {} secrets can't be read, because their key is missing; enter them again.", secrets.unreadable);
    }
    Ok(told)
}

#[derive(Default)]
struct Saved {
    keys: usize,
    logins: usize,
    servers: usize,
    unreadable: usize,
}

/// The settings in the old database.
struct Settings {
    values: BTreeMap<String, String>,
    key: [u8; 32],
}

impl Settings {
    /// Puts keys and tokens into the vault, where there are none yet.
    fn save(&self, vault: &Vault) -> Result<Saved, VaultError> {
        let mut saved = Saved::default();
        for (name, value) in self.values.iter().filter(|(_, value)| !value.trim().is_empty()) {
            let provider = name.strip_prefix("provider.").and_then(|name| name.strip_suffix(".api_key"));
            let (group, entry, count) = match provider {
                Some(provider) => ("keys", provider, &mut saved.keys),
                None if name.starts_with("mcp.") => (SECRETS, name.as_str(), &mut saved.servers),
                None => continue,
            };
            match decrypt(value, &self.key) {
                Some(value) => *count += usize::from(add(vault, group, entry, &json!(value.trim()))?),
                None => saved.unreadable += 1,
            }
        }
        if let Some(account) = self.account() {
            saved.logins += usize::from(add(vault, "login", "codex", &json!(account))?);
        }
        Ok(saved)
    }

    fn account(&self) -> Option<Account> {
        let value = |name: &str| {
            let value = self.values.get(&format!("provider.codex.{name}"))?;
            Some(value.clone()).filter(|value| !value.is_empty())
        };
        Some(Account {
            access_token: value("access_token")?,
            refresh_token: value("refresh_token")?,
            // When in doubt the token is renewed.
            expires_at: value("expires_at").and_then(|at| at.parse().ok()).map_or(0, Timestamp::as_second),
            account_id: value("account_id"),
            email: value("email"),
            plan: None,
        })
    }

    /// The first versions had the choice of the model in the database. It counted when there was no config file.
    fn save_model(&self, user_folder: &Path) -> Result<(), String> {
        let names = ["agent.default_provider", "agent.default_model"];
        let changes = names.map(|name| Some((name.to_owned(), Some(json!(self.values.get(name)?)))));
        let changes: Vec<_> = changes.into_iter().flatten().collect();
        if changes.is_empty() || config::user_file(user_folder).exists() {
            return Ok(());
        }
        settings::save(user_folder, &changes)
    }
}

/// Returns whether it is new.
fn add(vault: &Vault, group: &str, name: &str, value: &Value) -> Result<bool, VaultError> {
    if vault.group(group)?.contains_key(name) {
        return Ok(false);
    }
    vault.set(group, name, Some(value)).map(|_| true)
}

/// The key that secrets of MCP servers were encrypted with.
fn credential_key(home: &Path) -> [u8; 32] {
    let variable = |name| env::var(name).ok().filter(|key| !key.is_empty());
    if let Some(key) = variable("KOSMO_CREDENTIAL_KEY").or_else(|| variable("KOSMO_SECRET_KEY")) {
        return Sha256::digest(key).into();
    }
    let text = fs::read_to_string(home.join(".kosmokrator/credentials.key")).unwrap_or_default();
    let key = STANDARD.decode(text.trim()).ok();
    key.and_then(|key| key.first_chunk().copied()).unwrap_or_else(|| Sha256::digest(text.trim()).into())
}

/// Not everything is encrypted. `None` when it is, but not with this key.
fn decrypt(value: &str, key: &[u8; 32]) -> Option<String> {
    let Some(encrypted) = value.strip_prefix("enc:v1:") else { return Some(value.to_owned()) };
    let encrypted = STANDARD.decode(encrypted).ok()?;
    let (nonce, text) = encrypted.split_first_chunk::<24>()?;
    let text = XSalsa20Poly1305::new(key.into()).decrypt(Nonce::from_slice(nonce), text).ok()?;
    String::from_utf8(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_php_version_encrypted() {
        // Made with CredentialCipher and the key "only for tests".
        let text = "enc:v1:+kJgTTGuT/xNKvRryUG+TYxeg7MGWMRcGjpezA1xcYSynn9CknLqsEf0qHv3lTzm1/8=";
        let key = Sha256::digest("only for tests").into();
        assert_eq!(decrypt(text, &key).as_deref(), Some("mcp-secret"));
        assert_eq!(decrypt(text, &[0; 32]), None);
        assert_eq!(decrypt("enc:v1:AAAA", &key), None);
        assert_eq!(decrypt("as it is", &key).as_deref(), Some("as it is"));
    }

    #[test]
    fn finds_the_key_file() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join(".kosmokrator")).unwrap();
        fs::write(home.path().join(".kosmokrator/credentials.key"), STANDARD.encode([7; 32]) + "\n").unwrap();
        assert_eq!(credential_key(home.path()), [7; 32]);
        fs::write(home.path().join(".kosmokrator/credentials.key"), "short").unwrap();
        assert_eq!(credential_key(home.path()), <[u8; 32]>::from(Sha256::digest("short")));
    }
}
