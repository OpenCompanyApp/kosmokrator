//! `kosmo login` and `kosmo logout`: keys and accounts of providers.

use std::io::{self, IsTerminal, Write};

use kosmo_llm::Auth;
use kosmo_login::{
    LoginError, Vault,
    codex::{Account, Codex},
    open_browser,
};
use kosmo_net::HttpClient;
use kosmo_tools::SearchService;
use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};

use crate::{config::Config, session::Folders, text};

pub async fn log_in(folders: &Folders, provider: Option<&str>, device: bool) -> Result<(), String> {
    let config = Config::load(&folders.places(), &folders.trust())?;
    let catalog = config.catalog()?;
    let Some(id) = provider else {
        for provider in catalog.providers().iter().filter(|provider| provider.auth != Auth::None) {
            let state = match config.access(provider) {
                Some(_) if provider.auth == Auth::Codex => "signed in",
                Some(_) => "has a key",
                None => "-",
            };
            println!("{:<16} {state:<10} {}", provider.id, text::visible(&provider.label));
        }
        return Ok(());
    };
    if let Some(service) = SearchService::ALL.into_iter().find(|service| service.id() == id) {
        return save_key(folders, id, service.id());
    }
    let provider = catalog.provider(id).ok_or_else(|| format!("There is no provider called {id:?}."))?;
    match provider.auth {
        Auth::Codex => {
            let account = sign_in(&codex(folders)?, device).await.map_err(|error| failed(&error))?;
            println!("Signed in{}.", who(&account));
        }
        Auth::Key => {
            save_key(folders, id, &provider.label)?;
        }
        Auth::None => println!("{} needs no key.", provider.label),
    }
    Ok(())
}

fn save_key(folders: &Folders, id: &str, label: &str) -> Result<(), String> {
    let key = entered(&format!("The API key for {label}"))?;
    if key.contains(char::is_whitespace) {
        return Err("This is not a key, so nothing changed.".to_owned());
    }
    Vault::new(&folders.user).set("keys", id, Some(&key)).map_err(|error| format!("{error}."))?;
    println!("The key for {label} is saved.");
    Ok(())
}

/// Asks which provider it is about first.
pub async fn choose() -> Result<(), String> {
    let folders = Folders::find()?;
    log_in(&folders, None, false).await?;
    print!("\nWhich one? ");
    let mut provider = String::new();
    let read = io::stdout().flush().and_then(|()| io::stdin().read_line(&mut provider));
    read.map_err(|error| format!("Can't read the answer: {error}."))?;
    match provider.trim() {
        "" => Ok(()),
        provider => log_in(&folders, Some(provider), false).await,
    }
}

pub async fn log_out(folders: &Folders, provider: &str) -> Result<(), String> {
    let existed = if provider == "codex" {
        codex(folders)?.log_out().await.map_err(|error| failed(&error))?
    } else {
        Vault::new(&folders.user).set("keys", provider, None::<&str>).map_err(|error| format!("{error}."))?
    };
    println!("{}", if existed { "It is forgotten." } else { "There was nothing to forget." });
    Ok(())
}

/// Goes before the reason, which is part of a sentence.
fn failed(error: &LoginError) -> String {
    format!("Can't sign in with ChatGPT: {error}.")
}

fn codex(folders: &Folders) -> Result<Codex, String> {
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    Ok(Codex::new(http, Vault::new(&folders.user)))
}

async fn sign_in(codex: &Codex, device: bool) -> Result<Account, LoginError> {
    if device {
        let login = codex.log_in_with_code().await?;
        println!("Go to {} on any device and enter this code:\n\n    {}\n", login.address, login.code);
        println!("Only enter a code that you asked for yourself.");
        return login.finish().await;
    }
    let login = codex.log_in_with_browser().await?;
    invite(login.address());
    login.finish(pasted()).await
}

/// Shows the login page, or where it is.
pub fn invite(address: &str) {
    let opened = open_browser(address);
    println!(
        "{}\n\n{address}\n",
        if opened { "Your browser opens this page:" } else { "Open this page in a browser:" }
    );
    println!("If that browser is on another machine, it ends at a page that doesn't load. Paste its address here.");
}

/// An address the user pastes. Never comes when there is nobody to do so.
pub async fn pasted() -> String {
    let line = tokio::task::spawn_blocking(|| {
        if !io::stdin().is_terminal() {
            return None;
        }
        loop {
            let mut line = String::new();
            match io::stdin().read_line(&mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) if line.trim().is_empty() => {}
                Ok(_) => return Some(line),
            }
        }
    });
    match line.await {
        Ok(Some(line)) => line,
        _ => std::future::pending().await,
    }
}

pub fn who(account: &Account) -> String {
    let email = account.email.as_ref().map(|email| format!(" as {}", text::visible(email))).unwrap_or_default();
    let plan = account.plan.as_ref().map(|plan| format!(" ({})", text::visible(plan))).unwrap_or_default();
    email + &plan
}

/// Asks for a key without showing it.
pub fn entered(what: &str) -> Result<String, String> {
    let key = enter(what).map_err(|error| format!("Can't read it: {error}."))?;
    if key.is_empty() { Err("There is nothing, so nothing changed.".to_owned()) } else { Ok(key) }
}

fn enter(what: &str) -> io::Result<String> {
    let stdin = io::stdin();
    let mut key = String::new();
    let before = tcgetattr(&stdin).ok();
    if let Some(before) = &before {
        print!("{what}: ");
        io::stdout().flush()?;
        let mut silent = before.clone();
        silent.local_modes.remove(LocalModes::ECHO);
        tcsetattr(&stdin, OptionalActions::Now, &silent)?;
    }
    let read = stdin.read_line(&mut key);
    if let Some(before) = &before {
        tcsetattr(&stdin, OptionalActions::Now, before)?;
        println!();
    }
    read.map(|_| key.trim().to_owned())
}
