//! The commands beside the agent itself.

mod login;
mod mcp;

pub use login::{choose as choose_login, who};

use std::path::Path;

use crate::{acp, args::Command, config, import, servers::Servers, session::Folders, text, update};

pub fn run(command: Command) -> Result<(), String> {
    let folders = Folders::find()?;
    if !matches!(command, Command::Import { .. } | Command::Update { .. })
        && let Some(notice) = import::first_start(&folders)
    {
        eprintln!("{notice}");
    }
    match command {
        Command::Trust { revoke, status } => trust(&folders, revoke, status),
        Command::Sessions { all, limit } => sessions(&folders, all, limit),
        Command::Login { provider, device } => wait(login::log_in(&folders, provider.as_deref(), device)),
        Command::Logout { provider } => wait(login::log_out(&folders, &provider)),
        Command::Mcp { command } => wait(mcp::run(&folders, command)),
        Command::Update { check, beta } => wait(update::run(check, beta)),
        Command::Import { file } => {
            println!("{}", import::run(&folders, file)?);
            Ok(())
        }
        Command::Acp(options) => acp::run(&options),
    }
}

fn wait(work: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|error| format!("KosmoKrator could not start: {error}."))?;
    let result = runtime.block_on(work);
    // Something may still be reading the terminal.
    runtime.shutdown_timeout(std::time::Duration::from_millis(100));
    result
}

fn trust(folders: &Folders, revoke: bool, status: bool) -> Result<(), String> {
    let trust = folders.trust();
    let failed = |error| format!("Can't save this: {error}.");
    let files = config::reviews(&folders.places())?;
    let servers = Servers::find(folders);
    let servers: Vec<_> = servers.all.into_iter().filter(|server| server.project).collect();
    if files.is_empty() && servers.is_empty() {
        println!("There are no project config files here.");
    }
    if revoke {
        let places = files.iter().map(|file| (&file.path, &file.folder));
        for (path, folder) in places.chain([(&folders.project, &folders.project)]) {
            let trusted = trust.revoke(folder).map_err(failed)?;
            println!("{}: {}", shown(path), if trusted { "no longer trusted" } else { "not trusted" });
        }
        return Ok(());
    }
    for file in files {
        if !status {
            trust.trust(&file.folder, &file.content).map_err(failed)?;
        }
        println!("{}: {}", shown(&file.path), state(trust.is_trusted(&file.folder, &file.content)));
        for name in &file.settings {
            println!("  {}", text::visible(name));
        }
    }
    for server in servers {
        let definition = &server.definition;
        if !status {
            let saved = trust.trust_server(&folders.project, &definition.name, definition.fingerprint());
            saved.map_err(failed)?;
        }
        let state = state(server.trusted || !status);
        println!("{}: MCP server {}: {state}", shown(&server.path), text::visible(&definition.name));
        println!("  {}", text::visible(&definition.to_json().to_string()));
    }
    Ok(())
}

fn state(trusted: bool) -> &'static str {
    if trusted { "trusted" } else { "not trusted" }
}

fn shown(path: &Path) -> String {
    text::visible(&path.display().to_string())
}

fn sessions(folders: &Folders, all: bool, limit: usize) -> Result<(), String> {
    let failed = |error| format!("Can't read the sessions: {error}.");
    let project = (!all).then_some(folders.project.as_path());
    let sessions = folders.store().and_then(|store| store.sessions(project, limit)).map_err(failed)?;
    if sessions.is_empty() {
        println!("There are no sessions yet.");
    }
    for session in sessions {
        let at = text::when(session.updated_ms);
        let place = if all { format!("  {}", text::visible(&session.project)) } else { String::new() };
        println!("{}  {at}  {}{place}", session.id, text::one_line(&session.title, 70));
    }
    Ok(())
}
