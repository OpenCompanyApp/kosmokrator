//! `kosmo update`: puts a newer release in the place of this program.

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use kosmo_login::files;
use kosmo_net::{HttpClient, NetError, Request, Response, Timeouts};
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{config::Config, session::Folders};

const RELEASES: &str = "https://api.github.com/repos/OpenCompanyApp/kosmokrator/releases";
const CHECKSUMS: &str = "checksums.sha256";
const DAY: i64 = 24 * 60 * 60;
const MB: usize = 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

impl Release {
    fn version(&self) -> Option<Version> {
        Version::parse(self.tag_name.trim_start_matches('v')).ok()
    }

    fn address(&self, name: &str) -> Result<&str, String> {
        let asset = self.assets.iter().find(|asset| asset.name == name);
        let asset = asset.ok_or_else(|| format!("The release {} has no {name}.", self.tag_name))?;
        Ok(&asset.browser_download_url)
    }
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo checks it")
}

/// The file of a release that this program came from; the release workflow says so. `None` for other builds.
fn asset() -> Option<String> {
    let testing = env::var("KOSMO_RELEASE_ASSET").ok().filter(|_| cfg!(debug_assertions));
    testing.or_else(|| option_env!("KOSMO_RELEASE_ASSET").map(str::to_owned))
}

pub async fn run(only_check: bool, beta: bool) -> Result<(), String> {
    let current = current();
    let release = newest(beta || !current.pre.is_empty()).await?;
    let newer = release.and_then(|release| Some((release.version()?, release)));
    let Some((version, release)) = newer.filter(|(version, _)| *version > current) else {
        println!("KosmoKrator {current} is the newest version.");
        return Ok(());
    };
    if only_check {
        println!("KosmoKrator {version} is out; this is {current}. Get it with `kosmo update`.");
        return Ok(());
    }
    let asset = asset().ok_or_else(|| {
        format!("KosmoKrator {version} is out, but this one was built from source. Update it the way you installed it.")
    })?;

    println!("Getting KosmoKrator {version}…");
    let checksums = download(release.address(CHECKSUMS)?, MB).await?;
    let expected = checksum(&String::from_utf8_lossy(&checksums), &asset)
        .ok_or_else(|| format!("The release {version} has no checksum for {asset}."))?;
    let program = download(release.address(&asset)?, 500 * MB).await?;
    if hex(&Sha256::digest(&program)) != expected {
        return Err("The download is damaged, so nothing changed. Try it again.".to_owned());
    }
    let path = env::current_exe().and_then(fs::canonicalize);
    let path = path.map_err(|error| format!("Can't find this program's own file: {error}."))?;
    install(&path, &program, &version)?;
    println!("Updated {} from {current} to {version}.", path.display());
    println!("What is new: https://github.com/OpenCompanyApp/kosmokrator/releases/tag/{}", release.tag_name);
    Ok(())
}

/// Checks that the new program runs before it takes the place of the old one.
fn install(path: &Path, program: &[u8], version: &Version) -> Result<(), String> {
    let new = path.with_file_name(format!(".kosmo-{version}"));
    let result = files::replace(&new, program)
        .and_then(|()| {
            let mode = fs::metadata(path)?.permissions().mode() & 0o777;
            fs::set_permissions(&new, fs::Permissions::from_mode(mode | 0o700))
        })
        .map_err(|error| {
            let folder = path.parent().unwrap_or(path).display();
            format!("Can't write to {folder}: {error}. If it belongs to root, run `sudo kosmo update`.")
        })
        .and_then(|()| {
            let output = Command::new(&new).arg("--version").output();
            let output = output.map_err(|error| format!("The new version doesn't start here: {error}."))?;
            if !output.status.success() || !String::from_utf8_lossy(&output.stdout).contains(&version.to_string()) {
                return Err("The new version doesn't work here, so nothing changed.".to_owned());
            }
            fs::rename(&new, path).map_err(|error| format!("Can't replace {}: {error}.", path.display()))
        });
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

/// Says so when there is a newer release. Looks once a day, for the next start, so that nobody has to wait.
pub fn notice(folders: &Folders, config: &Config) -> Option<String> {
    asset()?;
    if config.switch("ui.update_check") == Some(false) {
        return None;
    }
    let file = folders.user.join("data/update.json");
    let known: Value = fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    if known["checked_at"].as_i64().is_none_or(|at| (kosmo_login::now() - at).abs() > DAY) {
        tokio::spawn(remember_newest(file));
    }
    let newest = Version::parse(known["version"].as_str()?).ok()?;
    (newest > current()).then(|| format!("KosmoKrator {newest} is out. Get it with `kosmo update`."))
}

async fn remember_newest(file: PathBuf) {
    // When it doesn't work, tomorrow is another day.
    let version = newest(!current().pre.is_empty()).await.ok().flatten().and_then(|release| release.version());
    let known = json!({"checked_at": kosmo_login::now(), "version": version.map(|version| version.to_string())});
    let _ = files::replace(&file, known.to_string().as_bytes());
}

async fn newest(beta: bool) -> Result<Option<Release>, String> {
    let base = env::var("KOSMO_UPDATE_URL").unwrap_or_else(|_| RELEASES.to_owned());
    let address = if beta { format!("{base}?per_page=30") } else { format!("{base}/latest") };
    let answer = download(&address, 10 * MB).await?;
    let read = |error| format!("GitHub's answer about releases can't be read: {error}.");
    if !beta {
        return serde_json::from_slice(&answer).map(Some).map_err(read);
    }
    let releases: Vec<Release> = serde_json::from_slice(&answer).map_err(read)?;
    Ok(releases.into_iter().filter(|release| !release.draft).max_by_key(Release::version))
}

async fn download(address: &str, limit: usize) -> Result<Vec<u8>, String> {
    let failed = |error: NetError| format!("Can't get {address}: {error}.");
    let http = HttpClient::new().map_err(failed)?;
    let mut response = follow(&http, address.to_owned()).await.map_err(failed)?;
    if !response.status.is_success() {
        return Err(format!("Can't get {address}: the server says {}.", response.status));
    }
    let (content, cut) = response.bytes(limit).await.map_err(failed)?;
    if cut { Err(format!("Can't get {address}: it is too big.")) } else { Ok(content) }
}

async fn follow(http: &HttpClient, mut address: String) -> Result<Response, NetError> {
    let timeouts = Timeouts { response: Duration::from_secs(30), idle: Duration::from_secs(30) };
    for _ in 0..5 {
        let response = http.send(Request::get(&address).timeouts(timeouts)).await?;
        // GitHub keeps the files somewhere else.
        match response.header("location") {
            Some(next) if response.status.is_redirection() && !is_downgrade(&address, next) => {
                address = next.to_owned();
            }
            _ => return Ok(response),
        }
    }
    Err(NetError::InvalidUrl(address))
}

fn is_downgrade(from: &str, to: &str) -> bool {
    from.starts_with("https://") && !to.starts_with("https://")
}

/// Finds a file in the output of `sha256sum`.
fn checksum(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then(|| sum.to_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_checksums() {
        let list = "AB12  kosmokrator-linux-x86_64\ncd34 *kosmokrator-macos-aarch64\n";
        assert_eq!(checksum(list, "kosmokrator-linux-x86_64").as_deref(), Some("ab12"));
        assert_eq!(checksum(list, "kosmokrator-macos-aarch64").as_deref(), Some("cd34"));
        assert_eq!(checksum(list, "kosmokrator-linux"), None);
    }

    #[test]
    fn never_leaves_encryption() {
        assert!(is_downgrade("https://a.example", "http://b.example") && is_downgrade("https://a.example", "/x"));
        assert!(!is_downgrade("http://127.0.0.1:1", "http://127.0.0.1:2"));
    }
}
