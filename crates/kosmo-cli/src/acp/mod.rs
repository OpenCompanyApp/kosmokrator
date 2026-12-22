//! `kosmo acp`: lets an editor or another program use the agent through the
//! Agent Client Protocol, version 1: JSON-RPC over standard input and output.

mod peer;
mod session;
mod updates;

use std::{
    collections::HashMap,
    io::{self, BufRead},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use clap::Parser;
use kosmo_agent::Approvals;
use kosmo_login::{Vault, codex::Codex, open_browser};
use kosmo_mcp::{Definition, Kind, LoginOptions};
use kosmo_net::HttpClient;
use kosmo_store::{Store, StoreError};
use serde_json::{Value, json};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
    task::{AbortHandle, JoinHandle},
};

use crate::{
    args::{AcpOptions, Args},
    commands,
    session::{self as setup, Extras, Folders},
    signals::Signals,
};
use peer::{Peer, Problem};
use session::{Ask, Runner};

/// Sessions in one answer to `session/list`.
const PAGE: usize = 50;

pub fn run(options: &AcpOptions) -> Result<(), String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|error| format!("KosmoKrator could not start: {error}."))?;
    let result = if options.login {
        runtime.block_on(commands::choose_login())
    } else {
        runtime.block_on(serve(options.args()))
    };
    // The input may still be read.
    runtime.shutdown_timeout(Duration::from_millis(100));
    result
}

impl AcpOptions {
    fn args(&self) -> Args {
        let mut args = Args::parse_from(["kosmo"]);
        args.model.clone_from(&self.model);
        args.provider.clone_from(&self.provider);
        args.effort = self.effort;
        args.yolo = self.yolo;
        args.read_only = self.read_only;
        args
    }
}

/// What the client can do beyond the basics.
#[derive(Debug, Clone, Copy, Default)]
struct Features {
    subagents: bool,
    notices: bool,
    compaction: bool,
    forms: bool,
    terminal: bool,
}

impl Features {
    fn read(client: &Value) -> Self {
        let has = |path: &str| client.pointer(path).is_some_and(Value::is_object);
        Self {
            subagents: has("/subagents"),
            notices: has("/session/notices"),
            compaction: has("/session/compaction"),
            forms: has("/elicitation/form"),
            terminal: client.pointer("/auth/terminal") == Some(&json!(true)),
        }
    }
}

struct Server {
    peer: Peer,
    args: Args,
    /// Known after `initialize`.
    features: Option<Features>,
    /// Stays open, because opening it takes time.
    store: Option<Store>,
    sessions: HashMap<String, Open>,
    /// The request that waits for a login in the browser.
    login: Option<(Value, AbortHandle)>,
}

struct Open {
    /// Where the agent works.
    folder: PathBuf,
    asks: UnboundedSender<Ask>,
    task: JoinHandle<()>,
}

type Answer = Result<Value, Problem>;

async fn serve(args: Args) -> Result<(), String> {
    let mut signals = Signals::listen().map_err(|error| format!("Can't listen for signals: {error}."))?;
    let mut lines = input();
    let mut server = Server {
        peer: Peer::new(io::stdout()),
        args,
        features: None,
        store: None,
        sessions: HashMap::new(),
        login: None,
    };
    loop {
        let line = tokio::select! {
            line = lines.recv() => line,
            _ = signals.next() => None,
        };
        let Some(line) = line else { break };
        server.receive(&line).await;
    }
    // All at once, so that one that is slow to end doesn't hold up the others.
    let closing: Vec<_> = server.sessions.drain().map(|(_, open)| open.close()).collect();
    for closed in closing {
        let _ = closed.await;
    }
    Ok(())
}

/// The lines of the input, until it ends.
fn input() -> UnboundedReceiver<Vec<u8>> {
    let (sender, lines) = mpsc::unbounded_channel();
    thread::spawn(move || {
        for line in io::stdin().lock().split(b'\n') {
            let Ok(line) = line else { break };
            if !line.trim_ascii().is_empty() && sender.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

impl Open {
    /// Ends the session. The handle is done when it can be opened again.
    fn close(self) -> JoinHandle<()> {
        let _ = self.asks.send(Ask::Close);
        self.task
    }
}

impl Server {
    async fn receive(&mut self, line: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return self.peer.answer(&Value::Null, Err(Problem::not_json()));
        };
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        let Some(method) = message["method"].as_str() else {
            if message.get("result").is_some() || message.get("error").is_some() {
                self.peer.answered(message);
            } else {
                self.peer.answer(&id.unwrap_or_default(), Err(Problem::request("There is no method.")));
            }
            return;
        };
        let nothing = json!({});
        let params = message.get("params").unwrap_or(&nothing);
        match id {
            Some(id) => {
                if let Some(answer) = self.request(&id, method, params).await.transpose() {
                    self.peer.answer(&id, answer);
                }
            }
            None => self.notified(method, params),
        }
    }

    fn notified(&mut self, method: &str, params: &Value) {
        match method {
            "session/cancel" => {
                let session = params["sessionId"].as_str().unwrap_or_default();
                let (session, agent) = match session.split_once('/') {
                    Some((session, agent)) => (session, Some(agent.to_owned())),
                    None => (session, None),
                };
                if let Some(open) = self.sessions.get(session) {
                    let _ = open.asks.send(Ask::Cancel(agent));
                }
            }
            "$/cancel_request" => {
                let request = &params["requestId"];
                if self.login.as_ref().is_some_and(|(id, _)| id == request) {
                    self.stop_login();
                }
                for open in self.sessions.values() {
                    let _ = open.asks.send(Ask::Forget(request.clone()));
                }
            }
            _ => {}
        }
    }

    /// Returns `None` when the answer comes later.
    async fn request(&mut self, id: &Value, method: &str, params: &Value) -> Result<Option<Value>, Problem> {
        if method == "initialize" {
            return self.initialize(params).map(Some);
        }
        let Some(features) = self.features else {
            return Err(Problem::request("Send \"initialize\" first."));
        };
        match method {
            "authenticate" => self.authenticate(id, params).map(|()| None),
            "session/new" => self.open(id, params, features, None).await.map(|()| None),
            "session/load" | "session/resume" => {
                let session = stored(&self.store()?, params)?;
                self.open(id, params, features, Some((session, method == "session/load"))).await.map(|()| None)
            }
            "session/list" => list(&self.store()?, params).map(Some),
            "session/delete" => {
                let session = session_id(params)?;
                self.close(session).await;
                delete(&self.store()?, params).map(Some)
            }
            "session/close" => {
                let session = session_id(params)?;
                let closed = self.close(session).await;
                if closed { Ok(Some(json!({}))) } else { Err(Problem::no_session(session)) }
            }
            "session/prompt" => {
                let open = self.sessions.get(session_id(params)?);
                let open = open.ok_or_else(|| Problem::no_session(session_id(params).unwrap_or_default()))?;
                let text = session::words(&params["prompt"], &open.folder)?;
                self.ask(params, Ask::Prompt { id: id.clone(), text }).map(|()| None)
            }
            "session/set_config_option" => {
                let given = |key: &str| {
                    let value = params[key].as_str().map(str::to_owned);
                    value.ok_or_else(|| Problem::params(format!("{key} has to be a text.")))
                };
                let (option, value) = (given("configId")?, given("value")?);
                self.ask(params, Ask::SetOption { id: id.clone(), option, value }).map(|()| None)
            }
            method => Err(Problem::method(method)),
        }
    }

    fn store(&mut self) -> Result<Store, Problem> {
        if let Some(store) = &self.store {
            return Ok(store.clone());
        }
        let store = Folders::find().map_err(Problem::failed)?.store();
        let store = store.map_err(|error| Problem::failed(format!("Can't open the sessions: {error}.")))?;
        Ok(self.store.insert(store).clone())
    }

    fn initialize(&mut self, params: &Value) -> Answer {
        let features = Features::read(&params["clientCapabilities"]);
        self.features = Some(features);
        let mut methods = vec![json!({
            "id": "chatgpt", "name": "Sign in with ChatGPT",
            "description": "Opens the login of ChatGPT in the browser",
        })];
        if features.terminal {
            methods.push(json!({
                "id": "login", "name": "Enter a key", "type": "terminal", "args": ["--login"],
                "description": "Asks for the key or the login of any provider in a terminal",
            }));
        }
        Ok(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "kosmokrator", "title": "KosmoKrator", "version": env!("CARGO_PKG_VERSION")},
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": {"image": false, "audio": false, "embeddedContext": true},
                "mcpCapabilities": {"http": true, "sse": false},
                "sessionCapabilities": {
                    "list": {}, "resume": {}, "close": {}, "delete": {}, "systemPrompt": {"mode": {"override": {}}},
                },
            },
            "authMethods": methods,
        }))
    }

    /// Passes something on to the session that it is meant for.
    fn ask(&self, params: &Value, ask: Ask) -> Result<(), Problem> {
        let id = session_id(params)?;
        let open = self.sessions.get(id).ok_or_else(|| Problem::no_session(id))?;
        open.asks.send(ask).map_err(|_| Problem::failed("The session has ended."))
    }

    fn authenticate(&mut self, id: &Value, params: &Value) -> Result<(), Problem> {
        if params["methodId"] != "chatgpt" {
            return Err(Problem::params("There is no such way to log in here."));
        }
        self.stop_login();
        let (peer, request) = (self.peer.clone(), id.clone());
        let task = tokio::spawn(async move {
            let result = log_in().await;
            peer.answer(&request, result.map(|()| json!({})).map_err(Problem::failed));
        });
        self.login = Some((id.clone(), task.abort_handle()));
        Ok(())
    }

    fn stop_login(&mut self) {
        if let Some((id, task)) = self.login.take()
            && !task.is_finished()
        {
            task.abort();
            self.peer.answer(&id, Err(Problem::cancelled()));
        }
    }

    /// Starts a session, or goes on with an earlier one, whose history the client may want.
    async fn open(
        &mut self,
        id: &Value,
        params: &Value,
        features: Features,
        earlier: Option<(String, bool)>,
    ) -> Result<(), Problem> {
        let folders = Folders::at(absolute(&params["cwd"])?).map_err(Problem::params)?;
        let folder = folders.current.clone();
        let extras = Extras { servers: servers(&params["mcpServers"])?, no_questions: !features.forms };
        let mut args = self.args.clone();
        system_prompt(&mut args, &params["systemPrompt"])?;
        let replay = earlier.as_ref().is_some_and(|(_, replay)| *replay);
        if let Some((session, _)) = &earlier {
            self.close(session).await;
        }
        args.session = earlier.map(|(session, _)| session);
        let session = setup::start_in(folders, &args, Approvals::Ask, extras).map_err(Problem::failed)?;
        if let Some(problem) = session.workshop.choice().problem() {
            session.close().await;
            return Err(Problem::login(problem));
        }
        let name = session.id.clone().unwrap_or_else(|| format!("unsaved-{}", self.sessions.len() + 1));
        let runner = Runner::new(session, &name, self.peer.clone(), features, replay);
        let mut answer = json!({"configOptions": runner.options()});
        if args.session.is_none() {
            answer["sessionId"] = json!(name);
        }
        self.peer.answer(id, Ok(answer));
        let (asks, asked) = mpsc::unbounded_channel();
        self.sessions.insert(name, Open { folder, asks, task: tokio::spawn(runner.run(asked)) });
        Ok(())
    }

    async fn close(&mut self, session: &str) -> bool {
        let Some(open) = self.sessions.remove(session) else { return false };
        let _ = open.close().await;
        true
    }
}

fn session_id(params: &Value) -> Result<&str, Problem> {
    let id = params["sessionId"].as_str().ok_or_else(|| Problem::params("sessionId has to be a text."))?;
    if id.contains('/') {
        return Err(Problem::params("This can only be done with a session, not with one of its agents."));
    }
    Ok(id)
}

fn absolute(folder: &Value) -> Result<&Path, Problem> {
    let folder = folder.as_str().map(Path::new).filter(|folder| folder.is_absolute());
    folder.ok_or_else(|| Problem::params("cwd has to be an absolute path."))
}

/// The id of a session that is saved. Only whole ids count here.
fn stored(store: &Store, params: &Value) -> Result<String, Problem> {
    let id = session_id(params)?;
    match store.find_session(id) {
        Ok(session) if session.id == id => Ok(session.id),
        Ok(_) | Err(StoreError::NoSession(_)) => Err(Problem::no_session(id)),
        Err(error) => Err(Problem::failed(format!("Can't open the session: {error}."))),
    }
}

fn list(store: &Store, params: &Value) -> Answer {
    let failed = |error| Problem::failed(format!("Can't read the sessions: {error}."));
    let wanted = Some(&params["cwd"]).filter(|folder| !folder.is_null()).map(absolute).transpose()?;
    let start = match &params["cursor"] {
        Value::Null => 0,
        cursor => {
            let start = cursor.as_str().and_then(|cursor| cursor.parse::<usize>().ok());
            start.filter(|start| *start < 1 << 32).ok_or_else(|| Problem::params("This is not a known cursor."))?
        }
    };
    // Sessions belong to projects, and any folder in one can go on with them.
    let project = wanted.map(|folder| Folders::at(folder).map_or_else(|_| folder.to_owned(), |found| found.project));
    let mut sessions = store.sessions(project.as_deref(), start + PAGE + 1).map_err(failed)?;
    let more = sessions.len() > start + PAGE;
    sessions.truncate(start + PAGE);
    let sessions: Vec<Value> = sessions
        .iter()
        .skip(start)
        .map(|session| {
            let folder = wanted.map_or_else(|| session.project.clone(), |folder| folder.display().to_string());
            let updated = jiff::Timestamp::from_millisecond(session.updated_ms).unwrap_or_default();
            json!({"sessionId": session.id, "cwd": folder, "title": session.title, "updatedAt": updated.to_string()})
        })
        .collect();
    let mut answer = json!({"sessions": sessions});
    if more {
        answer["nextCursor"] = json!((start + PAGE).to_string());
    }
    Ok(answer)
}

/// Deletes a session. One that is already gone is no problem.
fn delete(store: &Store, params: &Value) -> Answer {
    let id = match stored(store, params) {
        Ok(id) => id,
        Err(problem) if problem.is_missing() => return Ok(json!({})),
        Err(problem) => return Err(problem),
    };
    store
        .delete_session(&id)
        .map(|()| json!({}))
        .map_err(|error| Problem::failed(format!("Can't delete the session: {error}.")))
}

/// The MCP servers that the client wants the agent to use.
fn servers(list: &Value) -> Result<Vec<Definition>, Problem> {
    let missing = || Problem::params("An MCP server is not complete.");
    let text = |value: &Value| value.as_str().map(str::to_owned).ok_or_else(missing);
    let pairs = |list: &Value| -> Result<Vec<(String, String)>, Problem> {
        let list = list.as_array().into_iter().flatten();
        list.map(|pair| Ok((text(&pair["name"])?, text(&pair["value"])?))).collect()
    };
    let mut servers = Vec::new();
    for server in list.as_array().into_iter().flatten() {
        let kind = match server["type"].as_str() {
            None | Some("stdio") => Kind::Stdio {
                command: text(&server["command"])?,
                arguments: server["args"].as_array().into_iter().flatten().map(text).collect::<Result<_, _>>()?,
                environment: pairs(&server["env"])?,
            },
            Some("http") => Kind::Http { url: text(&server["url"])?, headers: pairs(&server["headers"])? },
            Some(kind) => return Err(Problem::params(format!("MCP servers of the type {kind:?} are not supported."))),
        };
        servers.push(Definition {
            name: text(&server["name"])?,
            kind,
            enabled: true,
            timeout: None,
            login: LoginOptions::default(),
            literal: true,
        });
    }
    Ok(servers)
}

fn system_prompt(args: &mut Args, wanted: &Value) -> Result<(), Problem> {
    if wanted.is_null() {
        return Ok(());
    }
    let blocks = wanted["content"].as_array().into_iter().flatten();
    let texts: Option<Vec<&str>> =
        blocks.map(|block| block["text"].as_str().filter(|_| block["type"] == "text")).collect();
    let text = texts.map(|texts| texts.join("\n\n")).filter(|text| !text.trim().is_empty());
    let text = text.ok_or_else(|| Problem::params("The system prompt has to be text."))?;
    match wanted["mode"].as_str() {
        None | Some("append") => args.append_system_prompt = Some(text),
        Some("override") => args.system_prompt = Some(text),
        Some(mode) => return Err(Problem::params(format!("There is no system prompt mode {mode:?}."))),
    }
    Ok(())
}

async fn log_in() -> Result<(), String> {
    let folders = Folders::find()?;
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    let failed = |error| format!("Can't sign in with ChatGPT: {error}.");
    let login = Codex::new(http, Vault::new(&folders.user)).log_in_with_browser().await.map_err(failed)?;
    let address = login.address().to_owned();
    if !open_browser(&address) {
        eprintln!("Open this page in a browser: {address}");
    }
    login.finish(std::future::pending()).await.map_err(failed)?;
    Ok(())
}
