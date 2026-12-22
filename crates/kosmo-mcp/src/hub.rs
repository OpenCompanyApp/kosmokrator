//! The servers of a session, shared by all its agents. A server is only
//! started or contacted when somebody needs it.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use futures_util::future::join_all;
use kosmo_login::Vault;
use kosmo_net::HttpClient;
use serde_json::Value;

use crate::{
    Definition, Kind, McpError, Outcome, Progress, ToolInfo,
    connection::{Connection, Target},
    content, login,
    login::{Challenge, Login, Pending},
};

pub struct Hub {
    servers: Vec<Server>,
    /// Where servers run, and what `${workspaceFolder}` means.
    directory: PathBuf,
    http: HttpClient,
    vault: Vault,
}

struct Server {
    definition: Definition,
    connection: tokio::sync::Mutex<Option<Arc<Connection>>>,
    state: Mutex<State>,
    /// The tools that were seen last, to look things up without waiting.
    tools: Mutex<Arc<[ToolInfo]>>,
    challenge: Arc<Mutex<Option<Challenge>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nobody needed it so far.
    Idle,
    Connecting,
    Ready {
        tools: usize,
    },
    NeedsLogin,
    Failed(String),
}

pub struct Status {
    pub name: String,
    /// What runs or where it goes.
    pub summary: String,
    pub state: State,
    /// Whether it is reached over HTTP, where a login can make sense.
    pub remote: bool,
}

impl Hub {
    /// Servers that are turned off are left out.
    pub fn new(definitions: Vec<Definition>, directory: PathBuf, http: HttpClient, vault: Vault) -> Self {
        let servers = definitions.into_iter().filter(|definition| definition.enabled).map(|definition| Server {
            definition,
            connection: tokio::sync::Mutex::default(),
            state: Mutex::new(State::Idle),
            tools: Mutex::new(Arc::default()),
            challenge: Arc::default(),
        });
        Self { servers: servers.collect(), directory, http, vault }
    }

    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.servers.iter().map(|server| server.definition.name.as_str())
    }

    pub fn status(&self) -> Vec<Status> {
        let read = |server: &Server| Status {
            name: server.definition.name.clone(),
            summary: server.definition.summary(),
            state: server.state.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            remote: matches!(server.definition.kind, Kind::Http { .. }),
        };
        self.servers.iter().map(read).collect()
    }

    fn server(&self, name: &str) -> Result<&Server, McpError> {
        self.servers.iter().find(|server| server.definition.name == name).ok_or_else(|| {
            let known: Vec<&str> = self.names().collect();
            McpError::Other(format!("is not known; there are: {}", known.join(", ")))
        })
    }

    async fn connection(&self, server: &Server) -> Result<Arc<Connection>, McpError> {
        let mut connection = server.connection.lock().await;
        if let Some(open) = connection.as_ref().filter(|open| !open.is_closed()) {
            return Ok(open.clone());
        }
        *connection = None;
        server.set(State::Connecting);
        // Shows the right thing when nobody waits for it any more.
        let mut attempt = Attempt { server, done: false };
        let definition = &server.definition;
        let opened = async {
            let kind = definition.resolve(&self.directory, &self.vault).map_err(McpError::Start)?;
            Connection::open(Target {
                name: &definition.name,
                kind,
                directory: &self.directory,
                timeout: definition.timeout,
                http: &self.http,
                vault: &self.vault,
                challenge: server.challenge.clone(),
            })
            .await
        }
        .await;
        attempt.done = true;
        let opened = Arc::new(opened.inspect_err(|error| server.failed(error))?);
        *connection = Some(opened.clone());
        Ok(opened)
    }

    /// The tools of a server, and what it says about using them.
    pub async fn tools(&self, name: &str) -> Result<(Arc<[ToolInfo]>, Option<String>), McpError> {
        let server = self.server(name)?;
        let mut again = true;
        loop {
            let connection = self.connection(server).await?;
            let tools = match connection.tools().await {
                Err(McpError::SessionEnded | McpError::Closed(_)) if again => {
                    server.disconnect(&connection).await;
                    again = false;
                    continue;
                }
                tools => tools.inspect_err(|error| server.failed(error))?,
            };
            *server.tools.lock().unwrap_or_else(PoisonError::into_inner) = tools.clone();
            server.set(State::Ready { tools: tools.len() });
            return Ok((tools, connection.instructions.clone()));
        }
    }

    /// Asks these servers at once, or all of them.
    pub async fn all_tools(
        &self,
        only: Option<&str>,
    ) -> Vec<(String, Result<(Arc<[ToolInfo]>, Option<String>), McpError>)> {
        let names: Vec<&str> = match only {
            Some(name) => vec![name],
            None => self.names().collect(),
        };
        join_all(names.into_iter().map(async |name| (name.to_owned(), self.tools(name).await))).await
    }

    /// Whether the server says that this tool changes nothing. False when the
    /// tool has not been seen yet.
    pub fn is_read_only(&self, name: &str, tool: &str) -> bool {
        self.server(name).is_ok_and(|server| {
            let tools = server.tools.lock().unwrap_or_else(PoisonError::into_inner);
            tools.iter().any(|known| known.name == tool && known.read_only)
        })
    }

    pub async fn call(
        &self,
        name: &str,
        tool: &str,
        arguments: &Value,
        progress: Progress<'_>,
    ) -> Result<Outcome, McpError> {
        let server = self.server(name)?;
        let connection = self.connection(server).await?;
        let result = match connection.call(tool, arguments, progress).await {
            // The call never reached the tool, so it is safe to make it again.
            Err(McpError::SessionEnded) => {
                server.disconnect(&connection).await;
                self.connection(server).await?.call(tool, arguments, progress).await
            }
            result => result,
        };
        if let Err(error @ (McpError::NeedsLogin { .. } | McpError::Closed(_))) = &result {
            server.failed(error);
        }
        Ok(content::read(&result?))
    }

    /// Prepares a login; the next use of the server has it.
    pub async fn log_in(&self, name: &str) -> Result<Pending, String> {
        let server = self.server(name).map_err(|error| format!("The server {name} {error}."))?;
        let url = self.url(server)?;
        let challenge = server.challenge.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let challenge = match challenge {
            Some(challenge) => Some(challenge),
            None => {
                // The refusal says where to log in.
                let _ = self.connection(server).await;
                server.challenge.lock().unwrap_or_else(PoisonError::into_inner).clone()
            }
        };
        let login = Login { http: self.http.clone(), vault: self.vault.clone(), url };
        let pending = login.begin(&server.definition.login, challenge).await;
        pending.map_err(|error| format!("Can't log in to {name}: {error}."))
    }

    /// Forgets the login. Returns whether there was one.
    pub async fn log_out(&self, name: &str) -> Result<bool, String> {
        let server = self.server(name).map_err(|error| format!("The server {name} {error}."))?;
        let forgotten = login::forget(&self.vault, &self.url(server)?).map_err(|error| format!("{error}."))?;
        self.reset(name).await;
        Ok(forgotten)
    }

    /// Ends the connection; the next use makes a new one.
    pub async fn reset(&self, name: &str) {
        if let Ok(server) = self.server(name) {
            *server.connection.lock().await = None;
            server.set(State::Idle);
        }
    }

    fn url(&self, server: &Server) -> Result<String, String> {
        let name = &server.definition.name;
        match server.definition.resolve(&self.directory, &self.vault) {
            Ok(Kind::Http { url, headers }) => {
                if headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("authorization")) {
                    return Err(format!("{name} uses the Authorization header from its settings, not a login."));
                }
                Ok(url)
            }
            Ok(_) => Err(format!("{name} runs on this machine and needs no login.")),
            Err(problem) => Err(format!("{name} can't be used: {problem}.")),
        }
    }
}

impl Server {
    fn set(&self, state: State) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    fn failed(&self, error: &McpError) {
        self.set(match error {
            McpError::NeedsLogin { .. } => State::NeedsLogin,
            other => State::Failed(other.to_string()),
        });
    }

    /// Drops a connection that is of no use any more, unless there is a new one.
    async fn disconnect(&self, old: &Arc<Connection>) {
        let mut connection = self.connection.lock().await;
        if connection.as_ref().is_some_and(|open| Arc::ptr_eq(open, old)) {
            *connection = None;
        }
    }
}

struct Attempt<'a> {
    server: &'a Server,
    done: bool,
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.server.set(State::Idle);
        }
    }
}
