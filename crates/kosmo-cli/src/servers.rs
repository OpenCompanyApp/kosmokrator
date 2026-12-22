//! The MCP servers in the config files of the user and the project.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use kosmo_login::files;
use kosmo_mcp::Definition;
use serde_json::{Map, Value, json};

use crate::session::Folders;

/// Files of a project. A later one replaces servers of the same name.
const PROJECT_FILES: [&str; 3] = [".vscode/mcp.json", ".cursor/mcp.json", ".mcp.json"];

pub struct Server {
    pub definition: Definition,
    pub path: PathBuf,
    /// Whether it may be used. The user's own servers always may; those of a
    /// project start programs, so the user has to look at them first.
    pub trusted: bool,
    /// Whether it comes with the project.
    pub project: bool,
}

#[derive(Default)]
pub struct Servers {
    /// One for each name, and those of the project that wait for a review.
    pub all: Vec<Server>,
    pub problems: Vec<String>,
}

impl Servers {
    pub fn find(folders: &Folders) -> Self {
        let mut found = Self::default();
        for path in user_files(&folders.user) {
            for definition in found.read(&path) {
                found.add(Server { definition, path: path.clone(), trusted: true, project: false });
            }
        }
        let trust = folders.trust();
        for path in PROJECT_FILES.map(|name| folders.project.join(name)) {
            for definition in found.read(&path) {
                let trusted = trust.is_server_trusted(&folders.project, &definition.name, &definition.fingerprint());
                found.add(Server { definition, path: path.clone(), trusted, project: true });
            }
        }
        found
    }

    fn read(&mut self, path: &Path) -> Vec<Definition> {
        let read = match fs::read(path) {
            Ok(content) => kosmo_mcp::parse(&content),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                return Vec::new();
            }
            Err(error) => Err(error.to_string()),
        };
        read.unwrap_or_else(|problem| {
            self.problems.push(format!("Can't use the MCP servers in {}: {problem}.", path.display()));
            Vec::new()
        })
    }

    /// One that waits doesn't take the place of one that works.
    fn add(&mut self, server: Server) {
        let same = |known: &Server| known.definition.name == server.definition.name && known.trusted == server.trusted;
        match self.all.iter_mut().find(|known| same(known)) {
            Some(known) => *known = server,
            None => self.all.push(server),
        }
    }

    pub fn usable(&self) -> Vec<Definition> {
        self.all.iter().filter(|server| server.trusted).map(|server| server.definition.clone()).collect()
    }

    pub fn waiting(&self) -> impl Iterator<Item = &Server> {
        self.all.iter().filter(|server| !server.trusted)
    }

    /// Tells about files that can't be read and servers that wait.
    pub fn notices(&self) -> Vec<String> {
        let mut notices = self.problems.clone();
        let names: Vec<&str> = self.waiting().map(|server| server.definition.name.as_str()).collect();
        if !names.is_empty() {
            notices.push(format!(
                "Left out these MCP servers of the project, because they are not trusted: {}. Review them, then run \
                 `kosmo trust`.",
                names.join(", ")
            ));
        }
        notices
    }
}

/// The older one first, so that the other wins.
fn user_files(user_folder: &Path) -> [PathBuf; 2] {
    let home = user_folder.parent().unwrap_or(user_folder);
    [home.join(".kosmokrator/mcp.json"), user_folder.join("mcp.json")]
}

/// Writes a server to the user's file, or to that of the project.
pub fn save(folders: &Folders, definition: &Definition, project: bool) -> Result<PathBuf, String> {
    let path = if project { folders.project.join(".mcp.json") } else { folders.user.join("mcp.json") };
    change(&path, |servers| {
        servers.insert(definition.name.clone(), definition.to_json());
    })?;
    if project {
        // The user just wrote it.
        folders
            .trust()
            .trust_server(&folders.project, &definition.name, definition.fingerprint())
            .map_err(|error| format!("Can't save that it is trusted: {error}."))?;
    }
    Ok(path)
}

/// Removes a server from the files of the user, or from those of the project. Returns the files that had it.
pub fn remove(folders: &Folders, name: &str, project: bool) -> Result<Vec<PathBuf>, String> {
    let files = if project {
        PROJECT_FILES.map(|name| folders.project.join(name)).to_vec()
    } else {
        user_files(&folders.user).to_vec()
    };
    let mut removed = Vec::new();
    for path in files.into_iter().filter(|path| path.exists()) {
        let known = fs::read(&path).ok().and_then(|content| kosmo_mcp::parse(&content).ok()).unwrap_or_default();
        if known.iter().any(|definition| definition.name == name) {
            change(&path, |servers| drop(servers.shift_remove(name)))?;
            removed.push(path);
        }
    }
    Ok(removed)
}

/// Changes the servers of a file and leaves everything else in it alone.
fn change(path: &Path, change: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
    let damaged = || format!("{} is not valid, so it stays as it is.", path.display());
    let mut content = match fs::read(path) {
        Ok(content) => serde_json::from_slice(&content).map_err(|_| damaged())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(format!("Can't read {}: {error}.", path.display())),
    };
    let group =
        if content["mcpServers"].is_null() && content["servers"].is_object() { "servers" } else { "mcpServers" };
    let file = content.as_object_mut().ok_or_else(damaged)?;
    change(file.entry(group).or_insert_with(|| json!({})).as_object_mut().ok_or_else(damaged)?);
    let mut text = serde_json::to_string_pretty(&content).map_err(|error| error.to_string())?;
    text.push('\n');
    files::replace(path, text.as_bytes()).map_err(|error| format!("Can't write {}: {error}.", path.display()))
}
