//! The commands beside the agent itself.

use jiff::{Timestamp, tz::TimeZone};

use crate::{args::Command, config, session::Folders, text};

pub fn run(command: Command) -> Result<(), String> {
    let folders = Folders::find()?;
    match command {
        Command::Trust { revoke, status } => trust(&folders, revoke, status),
        Command::Sessions { all, limit } => sessions(&folders, all, limit),
    }
}

fn trust(folders: &Folders, revoke: bool, status: bool) -> Result<(), String> {
    let trust = folders.trust();
    let files = config::reviews(&folders.places())?;
    if files.is_empty() {
        println!("There are no project config files here.");
    }
    let failed = |error| format!("Can't save this: {error}.");
    for file in files {
        let path = text::visible(&file.path.display().to_string());
        if revoke {
            let trusted = trust.revoke(&file.folder).map_err(failed)?;
            println!("{path}: {}", if trusted { "no longer trusted" } else { "was not trusted" });
            continue;
        }
        if !status {
            trust.trust(&file.folder, &file.content).map_err(failed)?;
        }
        let state = if trust.is_trusted(&file.folder, &file.content) { "trusted" } else { "not trusted" };
        println!("{path}: {state}");
        for name in &file.settings {
            println!("  {}", text::visible(name));
        }
    }
    Ok(())
}

fn sessions(folders: &Folders, all: bool, limit: usize) -> Result<(), String> {
    let failed = |error| format!("Can't read the sessions: {error}.");
    let project = (!all).then_some(folders.project.as_path());
    let sessions = folders.store().and_then(|store| store.sessions(project, limit)).map_err(failed)?;
    if sessions.is_empty() {
        println!("There are no sessions yet.");
    }
    for session in sessions {
        let at = Timestamp::from_millisecond(session.updated_ms).unwrap_or_default();
        let at = at.to_zoned_datetime(TimeZone::system()).strftime("%Y-%m-%d %H:%M");
        let place = if all { format!("  {}", text::visible(&session.project)) } else { String::new() };
        println!("{}  {at}  {}{place}", session.id, text::one_line(&session.title, 70));
    }
    Ok(())
}
