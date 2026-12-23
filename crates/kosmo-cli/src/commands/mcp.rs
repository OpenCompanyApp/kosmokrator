//! `kosmo mcp`: the servers whose tools the agent can use.

use kosmo_login::Vault;
use kosmo_mcp::{Definition, Hub, Kind, LoginOptions, SECRETS};
use kosmo_net::HttpClient;

use super::login::{entered, invite, pasted};
use crate::{
    args::McpCommand,
    servers::{self, Servers},
    session::Folders,
    text,
};

pub async fn run(folders: &Folders, command: Option<McpCommand>) -> Result<(), String> {
    match command.unwrap_or(McpCommand::List) {
        McpCommand::List => list(folders),
        McpCommand::Add { name, project, env, header, target } => {
            let definition = definition(name, env, header, target)?;
            let path = servers::save(folders, &definition, project)?;
            println!("{} is in {}. See what it can do: kosmo mcp tools {0}", definition.name, path.display());
            Ok(())
        }
        McpCommand::Remove { name, project } => {
            let removed = servers::remove(folders, &name, project)?;
            if removed.is_empty() {
                let other = if project { "your own" } else { "the project's (--project)" };
                return Err(format!("There is no such server here. It may be one of {other}."));
            }
            for path in removed {
                println!("{name} is gone from {}.", path.display());
            }
            Ok(())
        }
        McpCommand::Tools { server } => tools(folders, server.as_deref()).await,
        McpCommand::Login { server } => {
            let login = hub(folders)?.log_in(&server).await?;
            invite(&login.address);
            login.finish(pasted()).await.map_err(|error| format!("Can't log in to {server}: {error}."))?;
            println!("Logged in to {server}.");
            Ok(())
        }
        McpCommand::Secret { name, remove } => {
            let secret = if remove { None } else { Some(entered(&format!("The secret {name}"))?) };
            let vault = Vault::new(&folders.user);
            let existed = vault.set(SECRETS, &name, secret.as_ref()).map_err(|error| format!("{error}."))?;
            println!(
                "{}",
                match (secret, existed) {
                    (Some(_), _) =>
                        format!("It is saved. Use it as ${{KOSMO_SECRET:{name}}} in the settings of a server."),
                    (None, true) => "The secret is forgotten.".to_owned(),
                    (None, false) => "There was no such secret.".to_owned(),
                }
            );
            Ok(())
        }
        McpCommand::Logout { server } => {
            let existed = hub(folders)?.log_out(&server).await?;
            println!("{}", if existed { "The login is forgotten." } else { "There was no login." });
            Ok(())
        }
    }
}

fn hub(folders: &Folders) -> Result<Hub, String> {
    let servers = Servers::find(folders);
    for notice in servers.notices() {
        eprintln!("{}", text::visible(&notice));
    }
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    Ok(Hub::new(servers.usable(), folders.project.clone(), http, Vault::new(&folders.user)))
}

fn definition(
    name: String,
    env: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    target: Vec<String>,
) -> Result<Definition, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) {
        return Err("The name of a server has only letters, digits, - and _.".to_owned());
    }
    let mut target = target.into_iter();
    let first = target.next().unwrap_or_default();
    let kind = if first.starts_with("https://") || first.starts_with("http://") {
        if !env.is_empty() || target.next().is_some() {
            return Err("After an address come no arguments and no --env, only --header before it.".to_owned());
        }
        Kind::Http { url: first, headers }
    } else {
        if !headers.is_empty() {
            return Err("A header goes with an address, not with a command.".to_owned());
        }
        Kind::Stdio { command: first, arguments: target.collect(), environment: env }
    };
    Ok(Definition { name, kind, enabled: true, timeout: None, login: LoginOptions::default(), literal: false })
}

fn list(folders: &Folders) -> Result<(), String> {
    let servers = Servers::find(folders);
    for problem in &servers.problems {
        eprintln!("{}", text::visible(problem));
    }
    if servers.all.is_empty() {
        println!("There are no MCP servers. Add one with `kosmo mcp add`.");
    }
    for server in servers.all {
        let definition = &server.definition;
        let state = match (server.trusted, definition.enabled) {
            (false, _) => "  (not trusted; see `kosmo trust --status`)",
            (_, false) => "  (turned off)",
            _ => "",
        };
        let path = text::path(&server.path, &folders.current);
        println!("{}  {}  {path}{state}", text::visible(&definition.name), text::one_line(&definition.summary(), 100));
    }
    Ok(())
}

async fn tools(folders: &Folders, only: Option<&str>) -> Result<(), String> {
    let hub = hub(folders)?;
    if hub.is_empty() {
        println!("There are no MCP servers. Add one with `kosmo mcp add`.");
        return Ok(());
    }
    let mut problems = Vec::new();
    for (name, answer) in hub.all_tools(only).await {
        match answer {
            Ok((tools, _)) => {
                println!("{name}:");
                for tool in tools.iter() {
                    println!("  {}  {}", text::visible(&tool.name), text::one_line(&tool.description, 100));
                }
            }
            Err(error) => problems.push(format!("The server {name} {error}.")),
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}
