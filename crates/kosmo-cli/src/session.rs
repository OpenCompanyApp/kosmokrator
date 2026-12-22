//! Puts a session together: settings, model, permissions, tools and the record.

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use kosmo_agent::{
    Agent, AgentConfig, AgentHandle, AgentId, Approvals, Conversation, Envelope, EventBus, ModelChoice, SystemPrompt,
    Tool, ToolSet,
    prompt::{self, Commands},
};
use kosmo_guard::{Guard, GuardOptions, Sandbox};
use kosmo_llm::{Effort, Provider, RetryPolicy};
use kosmo_net::HttpClient;
use kosmo_store::{Memories, Store, StoreError};
use kosmo_tools::{
    ApplyPatch, AskUser, Bash, FileEdit, FileRead, FileWrite, Glob, Grep, History, Jobs, MemorySave, MemorySearch,
    SearchService, SeenFiles, ShellOutput, ShellStop, Tasks, WebFetch, WebSearch,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{
    args::Args,
    config::{self, Config},
    provider::{self, Wanted},
    trust::Trust,
};

/// A session with one agent, ready for its next message.
pub struct Session {
    pub agent: AgentHandle,
    pub events: UnboundedReceiver<Arc<Envelope>>,
    /// Provider and model, to show and to report.
    pub model: String,
    /// `None` when the session is not saved.
    pub id: Option<String>,
    /// How many messages there were before.
    pub earlier_messages: usize,
    /// Things the user should know before it starts.
    pub notices: Vec<String>,
}

/// The folders of this run.
pub struct Folders {
    pub current: PathBuf,
    pub home: PathBuf,
    /// Where everything that belongs to the user is: `~/.kosmo`.
    pub user: PathBuf,
    /// What the agent may work in: the repository, or the current folder.
    pub project: PathBuf,
}

impl Folders {
    pub fn find() -> Result<Self, String> {
        let current = env::current_dir()
            .and_then(|folder| folder.canonicalize())
            .map_err(|error| format!("Can't use the current folder: {error}."))?;
        let home = env::home_dir().filter(|home| home.is_absolute());
        let home = home.ok_or("The home folder is unknown. Set HOME.")?;
        let home = home.canonicalize().unwrap_or(home);
        // Some people keep their home folder in git; that doesn't make all of it
        // one project.
        let project = repository(&current).filter(|root| *root != home).unwrap_or_else(|| current.clone());
        Ok(Self { user: home.join(".kosmo"), current, home, project })
    }

    pub fn store(&self) -> Result<Store, StoreError> {
        Store::open(&self.user.join("data"))
    }

    pub fn trust(&self) -> Trust {
        Trust::new(&self.user, env::var("KOSMO_TRUST_PROJECT").ok().as_deref())
    }

    pub fn places(&self) -> config::Places<'_> {
        config::Places { directory: &self.current, user_folder: &self.user }
    }
}

fn repository(folder: &Path) -> Option<PathBuf> {
    let output = Command::new("git").arg("-C").arg(folder).args(["rev-parse", "--show-toplevel"]).output().ok()?;
    let root = String::from_utf8(output.stdout).ok()?;
    let root = PathBuf::from(root.trim_end_matches('\n')).canonicalize().ok()?;
    (output.status.success() && folder.starts_with(&root)).then_some(root)
}

/// The record of a session and what it already has.
struct Record {
    store: Option<Store>,
    session: Option<Arc<kosmo_store::Session>>,
    events: Vec<Envelope>,
}

pub fn start(args: &Args, approvals: Approvals) -> Result<Session, String> {
    let folders = Folders::find()?;
    let config = Config::load(&folders.places(), &folders.trust())?;
    let mut notices = config.notices.clone();

    let (store, earlier) = open_store(args, &folders, &mut notices)?;
    let choice = choose_model(args, &config, earlier.as_ref().map(|earlier| earlier.model.as_str()))?;
    let record = open_record(args, store, earlier.map(|earlier| earlier.id), &folders.project, &choice.id())?;

    let sandbox = env::current_exe().ok().and_then(|program| Sandbox::detect(&program));
    if sandbox.is_none() && !args.yolo {
        notices.push("No sandbox works on this system, so commands need approval unless they only read.".to_owned());
    }
    let commands = match &sandbox {
        _ if args.read_only => Commands::ReadOnly,
        Some(_) => Commands::Contained,
        None => Commands::Approved,
    };
    let guard = Guard::new(GuardOptions {
        project: folders.project.clone(),
        home: Some(folders.home.clone()),
        data: folders.user.clone(),
        rules: config.rules(Some(&folders.home)),
        sandbox,
        read_only: args.read_only,
    });
    guard.set_prometheus(args.yolo);

    let conversation = record.session.is_some().then(|| Conversation::replay(&record.events, &AgentId::main()));
    let earlier_messages = conversation.as_ref().map_or(0, |conversation| conversation.messages.len());
    let bus = match &record.session {
        Some(session) => EventBus::recording(session.clone(), record.events.last().map_or(0, |envelope| envelope.seq)),
        None => EventBus::default(),
    };
    let events = bus.subscribe();

    let memories = record.store.as_ref().map(|store| store.memories(&folders.project));
    let tools = tools(&folders, &guard, &record, memories.as_ref(), approvals == Approvals::Ask)?;
    let model = choice.label();
    let retries = config.count("agent.max_retries");
    let choice = ModelChoice {
        client: provider::connect(&choice)?,
        model: choice.model,
        effort: args.effort.or_else(|| config.effort()).unwrap_or(Effort::High),
        max_tokens: config.count("agent.max_tokens"),
        temperature: config.number("agent.temperature").map(|number| number as f32),
        retry: RetryPolicy { max_attempts: retries.map(|retries| retries.saturating_add(1)) },
    };

    let mut agent = AgentConfig::new(
        AgentId::main(),
        system_prompt(args, &folders, commands, memories),
        choice,
        tools,
        Arc::new(guard),
    );
    agent.approvals = approvals;
    agent.directory = folders.current;
    agent.conversation = conversation;
    agent.max_answers = args.max_turns;
    if let Some(percent) = config.count("context.compact_threshold").filter(|percent| (20..=95).contains(percent)) {
        agent.compact_at = percent as u8;
    }
    Ok(Session {
        agent: Agent::spawn(agent, bus),
        events,
        model,
        id: record.session.map(|session| session.id().to_owned()),
        earlier_messages,
        notices,
    })
}

/// Opens the database and finds the session to go on with.
fn open_store(
    args: &Args,
    folders: &Folders,
    notices: &mut Vec<String>,
) -> Result<(Option<Store>, Option<kosmo_store::SessionInfo>), String> {
    let problem = |error: StoreError| format!("Can't open the session: {error}.");
    let resuming = args.continue_last || args.session.is_some();
    let store = match folders.store() {
        Ok(store) => store,
        Err(error) if resuming => return Err(problem(error)),
        Err(error) => {
            notices.push(format!("Sessions and memories are not available: {error}."));
            return Ok((None, None));
        }
    };
    let earlier = match &args.session {
        Some(id) => Some(store.find_session(id).map_err(problem)?),
        None if args.continue_last => {
            let latest = store.sessions(Some(&folders.project), 1).map_err(problem)?.pop();
            Some(latest.ok_or("This project has no earlier session.")?)
        }
        None => None,
    };
    if let Some(earlier) = &earlier
        && Path::new(&earlier.project) != folders.project
    {
        return Err(format!("This session belongs to {}. Continue it there.", earlier.project));
    }
    Ok((Some(store), earlier))
}

fn open_record(
    args: &Args,
    store: Option<Store>,
    earlier: Option<String>,
    project: &Path,
    model: &str,
) -> Result<Record, String> {
    let Some(opened) = store.as_ref().filter(|_| !args.no_session) else {
        return Ok(Record { store, session: None, events: Vec::new() });
    };
    let (session, events) = match earlier {
        Some(id) => opened.resume_session(&id),
        None => opened.start_session(project, model).map(|session| (session, Vec::new())),
    }
    .map_err(|error| format!("Can't open the session: {error}."))?;
    Ok(Record { store, session: Some(Arc::new(session)), events })
}

/// The model of an earlier session goes before the settings, but not before the
/// command line.
fn choose_model(args: &Args, config: &Config, earlier: Option<&str>) -> Result<provider::Choice, String> {
    let catalog = config.catalog()?;
    let key = |provider: &Provider| {
        let variable = provider.key_env.as_deref().and_then(|name| env::var(name).ok());
        config.api_key(&provider.id).or(variable).filter(|key| !key.trim().is_empty())
    };
    let (default_provider, default_model) = (config.text("agent.default_provider"), config.text("agent.default_model"));
    let wanted = Wanted {
        provider: args.provider.as_deref(),
        model: args.model.as_deref(),
        default_provider: default_provider.as_deref(),
        default_model: default_model.as_deref(),
    };
    if wanted.provider.is_none()
        && wanted.model.is_none()
        && let Some((provider, model)) = earlier.and_then(|earlier| earlier.split_once('/'))
        && let Ok(choice) = provider::choose(
            &catalog,
            Wanted { provider: Some(provider), model: Some(model), ..Default::default() },
            key,
        )
    {
        return Ok(choice);
    }
    provider::choose(&catalog, wanted, key)
}

fn tools(
    folders: &Folders,
    guard: &Guard,
    record: &Record,
    memories: Option<&Memories>,
    interactive: bool,
) -> Result<ToolSet, String> {
    let http = |client: Result<HttpClient, _>| client.map_err(|error: kosmo_net::NetError| error.to_string());
    let seen = SeenFiles::default();
    let jobs = Jobs::new(folders.user.join("data/outputs"));
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(FileRead::new(seen.clone())),
        Arc::new(FileEdit::new(seen.clone())),
        Arc::new(FileWrite::new(seen.clone())),
        Arc::new(ApplyPatch::new(seen)),
        Arc::new(Glob::new(guard.clone())),
        Arc::new(Grep::new(guard.clone())),
        Arc::new(Bash::new(guard.clone(), jobs.clone())),
        Arc::new(ShellOutput::new(jobs.clone())),
        Arc::new(ShellStop::new(jobs)),
        Arc::new(Tasks),
        Arc::new(WebFetch::new(http(HttpClient::public_only())?)),
    ];
    let service = SearchService::ALL
        .into_iter()
        .find_map(|service| Some((service, env::var(service.key_env()).ok().filter(|key| !key.trim().is_empty())?)));
    if let Some((service, key)) = service {
        tools.push(Arc::new(WebSearch::new(http(HttpClient::new())?, service, key)));
    }
    if let (Some(store), Some(memories)) = (&record.store, memories) {
        // A session that is not saved leaves nothing behind.
        if let Some(session) = &record.session {
            tools.push(Arc::new(MemorySave::new(memories.clone(), session.id())));
        }
        tools.push(Arc::new(MemorySearch::new(memories.clone())));
        tools.push(Arc::new(History::new(store.clone(), &folders.project)));
    }
    if interactive {
        tools.push(Arc::new(AskUser));
    }
    Ok(ToolSet::new(tools))
}

fn system_prompt(args: &Args, folders: &Folders, commands: Commands, memories: Option<Memories>) -> SystemPrompt {
    let (replacement, addition) = (args.system_prompt.clone(), args.append_system_prompt.clone());
    let (directory, user_folder) = (folders.current.clone(), folders.user.clone());
    Arc::new(move || {
        let system = replacement.clone().unwrap_or_else(|| {
            prompt::build(&prompt::Environment {
                directory: directory.clone(),
                user_folder: Some(user_folder.clone()),
                today: jiff::ZonedDateTime::now().date().to_string(),
                commands,
                memories: memories.as_ref().and_then(|memories| memories.brief().ok()).unwrap_or_default(),
            })
        });
        match &addition {
            Some(addition) => format!("{system}\n\n{addition}"),
            None => system,
        }
    })
}
