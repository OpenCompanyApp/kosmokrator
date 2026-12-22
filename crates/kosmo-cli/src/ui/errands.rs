//! What takes a while and goes on beside the interface: servers that are asked,
//! and logins that wait for the user.

use kosmo_login::{Vault, codex::Codex, open_browser};
use kosmo_mcp::{State, Status};
use kosmo_net::HttpClient;
use kosmo_tui::{Ui, widgets::Choice};
use tokio::{sync::mpsc::UnboundedSender, sync::oneshot, task::JoinHandle};

use super::{
    Msg,
    desk::{Act, Desk},
    dialogs::{Dialog, Purpose},
};
use crate::{commands::who, servers::Servers, text};

/// What an errand found out.
pub enum News {
    /// The state of a server changed.
    Server,
    /// What a server can do, as a page.
    Tools(String, String),
    /// Where the user has to go to log in.
    Visit(Service, Visit),
    /// How a login ended, and who is logged in.
    LoggedIn(Service, Result<String, String>),
    /// A login is gone.
    LoggedOut(Result<bool, String>),
}

/// Something to log in to.
#[derive(Debug, Clone, PartialEq)]
pub enum Service {
    ChatGpt,
    /// An MCP server.
    Server(String),
}

pub struct Visit {
    address: String,
    /// A code to enter there. Without one, the browser comes back here.
    code: Option<String>,
    opened: bool,
    paste: Option<oneshot::Sender<String>>,
}

pub struct Errands {
    news: UnboundedSender<News>,
    /// The login that is going on.
    login: Option<JoinHandle<()>>,
    paste: Option<oneshot::Sender<String>>,
}

impl Errands {
    pub fn new(news: UnboundedSender<News>) -> Self {
        Self { news, login: None, paste: None }
    }

    fn run(&self, errand: impl Future<Output = News> + Send + 'static) -> JoinHandle<()> {
        let news = self.news.clone();
        tokio::spawn(async move { drop(news.send(errand.await)) })
    }

    /// Stops waiting for a login.
    pub fn give_up(&mut self) {
        self.paste = None;
        if let Some(login) = self.login.take() {
            login.abort();
        }
    }
}

impl Drop for Errands {
    fn drop(&mut self) {
        self.give_up();
    }
}

impl Service {
    fn name(&self) -> &str {
        match self {
            Self::ChatGpt => "ChatGPT",
            Self::Server(name) => name,
        }
    }
}

/// Runs a login from the page to visit to its end. Returns who is logged in.
async fn sign_in(codex: Codex, news: UnboundedSender<News>) -> Result<String, String> {
    let failed = |error| format!("Can't sign in with ChatGPT: {error}.");
    let login = codex.log_in_with_browser().await.map_err(failed)?;
    let address = login.address().to_owned();
    let opened = open_browser(&address);
    if !opened && let Ok(device) = codex.log_in_with_code().await {
        // Easier than to copy addresses between machines.
        drop(login);
        let visit =
            Visit { address: device.address.clone(), code: Some(device.code.clone()), opened: false, paste: None };
        let _ = news.send(News::Visit(Service::ChatGpt, visit));
        return device.finish().await.map(|account| who(&account)).map_err(failed);
    }
    let (paste, pasted) = oneshot::channel();
    let _ = news.send(News::Visit(Service::ChatGpt, Visit { address, code: None, opened, paste: Some(paste) }));
    login.finish(arrival(pasted)).await.map(|account| who(&account)).map_err(failed)
}

async fn arrival(pasted: oneshot::Receiver<String>) -> String {
    match pasted.await {
        Ok(address) => address,
        Err(_) => std::future::pending().await,
    }
}

impl Desk {
    pub(super) fn log_in(&mut self, ui: &mut Ui<Msg>, service: Service) -> Result<(), String> {
        self.close_dialog(ui);
        self.errands.give_up();
        let news = self.errands.news.clone();
        let login = match &service {
            Service::ChatGpt => {
                let http = HttpClient::new().map_err(|error| error.to_string())?;
                let codex = Codex::new(http, Vault::new(&self.session.workshop.folders.user));
                self.errands.run(async move { News::LoggedIn(Service::ChatGpt, sign_in(codex, news).await) })
            }
            Service::Server(name) => {
                let (hub, service, name) = (self.session.workshop.mcp.clone(), service.clone(), name.clone());
                self.errands.run(async move {
                    let result = async {
                        let login = hub.log_in(&name).await?;
                        let (paste, pasted) = oneshot::channel();
                        let address = login.address.clone();
                        let opened = open_browser(&address);
                        let visit = Visit { address, code: None, opened, paste: Some(paste) };
                        let _ = news.send(News::Visit(service.clone(), visit));
                        let done = login.finish(arrival(pasted)).await;
                        done.map(|()| String::new()).map_err(|error| format!("Can't log in to {name}: {error}."))
                    }
                    .await;
                    News::LoggedIn(service, result)
                })
            }
        };
        self.errands.login = Some(login);
        self.hint(ui, format!("Asking {} for a login…", service.name()));
        Ok(())
    }

    pub(super) fn paste(&mut self, ui: &mut Ui<Msg>, address: &str) -> Result<(), String> {
        if address.is_empty() {
            return Ok(());
        }
        if !address.contains("state=") {
            return Err("This is not the address of that page. It has \"code=\" and \"state=\" in it.".to_owned());
        }
        if let Some(paste) = self.errands.paste.take() {
            let _ = paste.send(address.to_owned());
        }
        self.hint(ui, "One moment…");
        Ok(())
    }

    pub(super) fn servers(&mut self, ui: &mut Ui<Msg>) {
        let workshop = &self.session.workshop;
        let hub = workshop.mcp.clone();
        let waiting = Servers::find(&workshop.folders).waiting().count();
        if hub.is_empty() {
            let page = "MCP servers give the agent more tools: an issue tracker, a database, a browser.\n\n\
                        Add one in your shell, then start a new session:\n\n```sh\n\
                        kosmo mcp add docs https://example.com/mcp\n\
                        kosmo mcp add files -- npx -y @modelcontextprotocol/server-filesystem ~/notes\n```\n\n\
                        Servers of other programs work too, from `.mcp.json` in the project or `~/.kosmo/mcp.json`.\n";
            let more = if waiting > 0 { "\nThis project has some that are not trusted yet: `/trust`.\n" } else { "" };
            let page = format!("{page}{more}");
            let hint = "Esc closes";
            return self.show_dialog(ui, |ui| Dialog::page(ui, Purpose::Read, "No MCP servers", &page, hint));
        }
        let names: Vec<String> = hub.names().map(str::to_owned).collect();
        let hint = "Enter shows the tools or logs in · Esc closes";
        let purpose = Purpose::Servers(names.clone());
        let choices = states(&hub.status());
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, "MCP servers", choices, None, hint));
        for name in names {
            let hub = hub.clone();
            self.errands.run(async move {
                let _ = hub.tools(&name).await;
                News::Server
            });
        }
    }

    /// The tools of a server, or a login when it needs one.
    pub(super) fn server(&mut self, ui: &mut Ui<Msg>, name: &str) -> Result<(), String> {
        let hub = self.session.workshop.mcp.clone();
        if hub.status().iter().any(|status| status.name == name && status.state == State::NeedsLogin) {
            return self.log_in(ui, Service::Server(name.to_owned()));
        }
        self.server_page(ui, name, "Asking the server…");
        let name = name.to_owned();
        self.errands.run(async move {
            let page = match hub.tools(&name).await {
                Ok((tools, _)) if tools.is_empty() => "It has no tools.".to_owned(),
                Ok((tools, _)) => {
                    let line = |tool: &kosmo_mcp::ToolInfo| {
                        format!("- `{}` {}\n", text::visible(&tool.name), text::one_line(&tool.description, 200))
                    };
                    tools.iter().map(line).collect()
                }
                Err(error) => format!("The server {name} {error}."),
            };
            News::Tools(name, page)
        });
        Ok(())
    }

    fn server_page(&mut self, ui: &mut Ui<Msg>, name: &str, page: &str) {
        let status = self.session.workshop.mcp.status().into_iter().find(|status| status.name == name);
        let (remote, summary) = status.map(|status| (status.remote, status.summary)).unwrap_or_default();
        let logins = if remote { "l logs in · o logs out · " } else { "" };
        let hint = format!("r connects again · {logins}Esc goes back");
        let page = format!("`{}`\n\n{page}", text::one_line(&summary, 300).replace('`', "'"));
        let purpose = Purpose::Server(name.to_owned());
        self.show_dialog(ui, |ui| Dialog::page(ui, purpose, name, &page, &hint));
    }

    /// A letter on the page of a server. Returns whether it means something there.
    pub(super) fn server_key(&mut self, ui: &mut Ui<Msg>, name: &str, key: char) -> bool {
        let hub = self.session.workshop.mcp.clone();
        let remote = hub.status().iter().any(|status| status.name == name && status.remote);
        let name = name.to_owned();
        match key {
            'l' if remote => {
                if let Err(problem) = self.log_in(ui, Service::Server(name)) {
                    self.hint(ui, problem);
                }
            }
            'o' if remote => {
                self.errands.run(async move { News::LoggedOut(hub.log_out(&name).await) });
            }
            'r' => {
                self.errands.run(async move {
                    hub.reset(&name).await;
                    News::Server
                });
                self.servers(ui);
            }
            _ => return false,
        }
        true
    }

    pub fn told(&mut self, ui: &mut Ui<Msg>, news: News) {
        match news {
            News::Server => {
                let Some(dialog) = &self.dialog else { return };
                if let (Purpose::Servers(_), Some(select)) = (&dialog.purpose, dialog.select()) {
                    let choices = states(&self.session.workshop.mcp.status());
                    ui.edit(select, |select| {
                        let selected = select.selected();
                        select.set_choices(choices);
                        selected.into_iter().for_each(|index| select.select(index));
                    });
                }
            }
            News::Tools(name, page) => {
                if self.dialog.as_ref().is_some_and(|dialog| dialog.purpose == Purpose::Server(name.clone())) {
                    self.server_page(ui, &name, &page);
                }
            }
            News::Visit(service, visit) => self.visit(ui, service, visit),
            News::LoggedIn(service, result) => {
                self.errands.login = None;
                self.errands.paste = None;
                if let Some(Purpose::Visit(_)) = self.dialog.as_ref().map(|dialog| &dialog.purpose) {
                    self.close_dialog(ui);
                }
                let done = result.and_then(|who| {
                    match &service {
                        Service::ChatGpt => self.go_on_with(ui, "codex")?,
                        Service::Server(name) => self.server(ui, name)?,
                    }
                    self.hint(ui, format!("Logged in to {}{who}.", service.name()));
                    Ok(())
                });
                if let Err(problem) = done {
                    self.main.warn(ui, problem);
                }
            }
            News::LoggedOut(result) => match result {
                Ok(true) => self.hint(ui, "The login is forgotten."),
                Ok(false) => self.hint(ui, "There was no login."),
                Err(problem) => self.hint(ui, problem),
            },
        }
    }

    fn visit(&mut self, ui: &mut Ui<Msg>, service: Service, visit: Visit) {
        // It was given up in the meantime.
        if self.errands.login.is_none() {
            return;
        }
        let Visit { address, code, opened, paste } = visit;
        let mut page =
            format!("{}\n\n<{address}>\n", if opened { "Your browser opens:" } else { "Open in a browser:" });
        if !opened {
            self.act(Act::Copy(address));
            page += "\nThis address is in the clipboard too, if your terminal allows it.\n";
        }
        let title = format!("Log in to {}", service.name());
        let input = match &code {
            Some(code) => {
                page += &format!("\nEnter this code there: **{code}**\n\nOnly enter a code that you asked for.\n");
                false
            }
            None => {
                page += "\nIf that browser is on another machine, it ends at a page that doesn't load. Paste its \
                         address here.\n";
                true
            }
        };
        self.errands.paste = paste;
        let purpose = Purpose::Visit(service);
        self.show_dialog(ui, |ui| Dialog::visit(ui, purpose, &title, &page, input, "Waiting for you… · Esc gives up"));
    }
}

fn states(servers: &[Status]) -> Vec<Choice> {
    let choice = |server: &Status| {
        let state = match &server.state {
            State::Idle => String::new(),
            State::Connecting => "connecting…".to_owned(),
            State::Ready { tools: 1 } => "1 tool".to_owned(),
            State::Ready { tools } => format!("{tools} tools"),
            State::NeedsLogin => "needs a login".to_owned(),
            State::Failed(problem) => problem.clone(),
        };
        let ready = matches!(server.state, State::Ready { .. });
        Choice::new(text::visible(&server.name)).description(text::one_line(&state, 120)).checked(ready)
    };
    servers.iter().map(choice).collect()
}
