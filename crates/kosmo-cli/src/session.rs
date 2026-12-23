//! Puts a session together: settings, model, permissions, tools and the record.

use std::{
    collections::{HashMap, hash_map::Entry},
    env,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock},
    thread,
    time::Duration,
};

use kosmo_agent::{
    Agent, AgentCommand, AgentConfig, AgentHandle, AgentId, Approvals, Budget, Conversation, Envelope, EventBus,
    ModelChoice, SystemPrompt, Tool, ToolSet,
    prompt::{self, Commands},
};
use kosmo_guard::{Guard, GuardOptions, Sandbox};
use kosmo_llm::{Auth, Effort, LlmClient, Provider, RetryPolicy};
use kosmo_login::Vault;
use kosmo_mcp::{Definition, Hub};
use kosmo_net::HttpClient;
use kosmo_store::{Memories, Store, StoreError};
use kosmo_swarm::{Factory, Order, Recipes, Roles, Swarm, SwarmOptions};
use kosmo_tools::{
    ApplyPatch, AskUser, Bash, FileEdit, FileRead, FileWrite, Glob, GoalUpdate, Grep, History, Jobs, McpCall, McpFind,
    MemorySave, MemorySearch, SearchService, SeenFiles, ShellOutput, ShellStop, Tasks, WebFetch, WebSearch,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{
    args::Args,
    config::{self, Config},
    import,
    provider::{self, Wanted},
    servers::Servers,
    text,
    trust::Trust,
};

/// A session with its main agent, ready for the next message.
pub struct Session {
    pub agent: AgentHandle,
    pub swarm: Swarm,
    pub recipes: Recipes,
    pub workshop: Arc<Workshop>,
    /// Everything that happened before.
    pub history: Vec<Envelope>,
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
        let current = env::current_dir().map_err(|error| format!("Can't use the current folder: {error}."))?;
        Self::at(&current)
    }

    pub fn at(folder: &Path) -> Result<Self, String> {
        let current =
            folder.canonicalize().map_err(|error| format!("Can't use the folder {}: {error}.", folder.display()))?;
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
    start_in(Folders::find()?, args, approvals, Extras::default())
}

/// What a session can have besides the settings.
#[derive(Default)]
pub struct Extras {
    /// MCP servers that go before those in the config files.
    pub servers: Vec<Definition>,
    /// The user can allow things, but not answer questions.
    pub no_questions: bool,
}

pub fn start_in(folders: Folders, args: &Args, approvals: Approvals, extras: Extras) -> Result<Session, String> {
    let imported = import::first_start(&folders);
    let config = Config::load(&folders.places(), &folders.trust())?;
    let mut notices: Vec<String> = imported.into_iter().chain(config.notices.clone()).collect();

    let (store, earlier) = open_store(args, &folders, &mut notices)?;
    let choice = choose_model(args, &config, earlier.as_ref().map(|earlier| earlier.model.as_str()))?;
    let record = open_record(args, store, earlier.map(|earlier| earlier.id), &folders.project, &choice.id())?;

    let sandbox = env::current_exe().ok().and_then(|program| Sandbox::detect(&program));
    if sandbox.is_none() && !args.yolo {
        notices.push("No sandbox works on this system, so commands need approval unless they only read.".to_owned());
    }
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
    let id = record.session.as_ref().map(|session| session.id().to_owned());
    let model = choice.label();
    let budgets: Vec<_> = args.budget.map(|budget| Arc::new(Budget::new(budget))).into_iter().collect();

    // The project's own files go before the user's.
    let own = |name: &str| [folders.user.join(name), folders.project.join(".kosmo").join(name)];
    let (roles, problems) = Roles::load(&own("agents"));
    notices.extend(problems);
    let [user_skills, project_skills] = own("skills");
    let shared_skills = folders.project.join(".agents/skills");
    let (recipes, problems) = Recipes::load(&own("recipes"), &[user_skills, shared_skills, project_skills]);
    notices.extend(problems);

    let servers = Servers::find(&folders);
    notices.extend(servers.notices());
    let mut definitions = servers.usable();
    definitions.retain(|known| extras.servers.iter().all(|new| new.name != known.name));
    definitions.extend(extras.servers);
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    let mcp = Arc::new(Hub::new(definitions, folders.project.clone(), http, Vault::new(&folders.user)));

    let workshop = Arc::new(Workshop {
        mcp,
        memories: record.store.as_ref().map(|store| store.memories(&folders.project)),
        skills: recipes.skills(),
        clients: Mutex::default(),
        asking: Arc::default(),
        folders,
        config: RwLock::new(Arc::new(config)),
        guard,
        store: record.store,
        session: record.session,
        approvals,
        questions: approvals == Approvals::Ask && !extras.no_questions,
        choice: Mutex::new(choice),
        effort: Mutex::new(args.effort),
        read_only: args.read_only,
    });
    let folders = &workshop.folders;
    let copies = folders.user.join("worktrees");
    let old = copies.clone();
    thread::spawn(move || kosmo_swarm::clean_up(&old));
    let session = id.clone().unwrap_or_else(|| format!("unsaved-{}", std::process::id()));
    let config = workshop.config();
    let swarm = Swarm::new(SwarmOptions {
        factory: workshop.clone(),
        bus: bus.clone(),
        roles,
        directory: folders.current.clone(),
        copies: copies.join(&session),
        session,
        concurrency: config.count("agent.subagent_concurrency").unwrap_or(10) as usize,
        max_depth: config.count("agent.subagent_max_depth").unwrap_or(3),
        read_only: args.read_only,
        isolate: config.switch("agent.subagent_worktrees") != Some(false),
        always_verify: config.switch("agent.subagent_verify") == Some(true),
        budgets: budgets.clone(),
    });

    let mut agent = workshop.main_agent(args, swarm.main_tools())?;
    agent.conversation = conversation;
    agent.max_answers = args.max_turns;
    agent.budgets = budgets;
    let agent = Agent::spawn(agent, bus);
    swarm.set_main(agent.clone());
    let unfinished = swarm.restore(&record.events);
    if !unfinished.is_empty() {
        let ids: Vec<&str> = unfinished.iter().map(AgentId::as_str).collect();
        notices.push(format!("Going on with unfinished agents: {}.", ids.join(", ")));
    }
    let history = record.events;
    Ok(Session { agent, swarm, recipes, workshop, history, events, model, id, earlier_messages, notices })
}

impl Session {
    /// Stops all work and lets go of the session, so that it can be opened again.
    pub async fn close(self) {
        self.swarm.stop_all();
        until(|| {
            self.agent.send(AgentCommand::Interrupt);
            !self.agent.is_busy() && !self.swarm.is_active()
        })
        .await;
        self.agent.send(AgentCommand::Close);
        self.swarm.close();
        let record = self.workshop.store.clone().zip(self.id.clone());
        drop(self);
        // All agents share the record, and the last one to end closes it.
        until(|| record.as_ref().is_none_or(|(store, id)| !store.is_open(id))).await;
    }
}

/// Waits, but not forever for something that doesn't end.
async fn until(is_over: impl Fn() -> bool) {
    let wait = async {
        while !is_over() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), wait).await;
}

/// A model that can be chosen.
pub struct Offer {
    /// `provider/model`
    pub id: String,
    pub label: String,
    pub details: String,
    /// Whether there is a key or a login for it.
    pub ready: bool,
}

/// Builds all agents of a session.
pub struct Workshop {
    pub folders: Folders,
    config: RwLock<Arc<Config>>,
    pub guard: Guard,
    pub store: Option<Store>,
    session: Option<Arc<kosmo_store::Session>>,
    pub memories: Option<Memories>,
    /// The part of the system prompt about skills.
    skills: String,
    /// The MCP servers, whose connections all agents share.
    pub mcp: Arc<Hub>,
    approvals: Approvals,
    /// Whether agents can ask the user something.
    questions: bool,
    /// Lets one agent at a time ask the user something.
    asking: Arc<tokio::sync::Mutex<()>>,
    /// The model of the main agent.
    choice: Mutex<provider::Choice>,
    /// What was chosen for this session.
    effort: Mutex<Option<Effort>>,
    pub read_only: bool,
    /// Connections that are in use, by provider and model.
    clients: Mutex<HashMap<String, Arc<dyn LlmClient>>>,
}

impl Workshop {
    pub fn config(&self) -> Arc<Config> {
        self.config.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Reads the settings again. Agents that are started from now on use them.
    pub fn reload(&self) -> Result<(), String> {
        let config = Config::load(&self.folders.places(), &self.folders.trust())?;
        *self.config.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(config);
        self.clients().clear();
        // The key may have changed.
        let id = self.choice().id();
        if let Some((provider, model)) = id.split_once('/')
            && let Ok(choice) = choose_named(&self.config(), Some(provider), Some(model))
        {
            *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        }
        Ok(())
    }

    fn clients(&self) -> MutexGuard<'_, HashMap<String, Arc<dyn LlmClient>>> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn choice(&self) -> provider::Choice {
        self.choice.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn effort(&self) -> Effort {
        let chosen = *self.effort.lock().unwrap_or_else(PoisonError::into_inner);
        chosen.or_else(|| self.config().effort()).unwrap_or(Effort::High)
    }

    pub fn set_effort(&self, effort: Effort) {
        *self.effort.lock().unwrap_or_else(PoisonError::into_inner) = Some(effort);
    }

    /// Goes on with another model, given as `provider/model` or as only one of them.
    pub fn switch(&self, provider: Option<&str>, model: Option<&str>) -> Result<ModelChoice, String> {
        let choice = choose_named(&self.config(), provider, model)?;
        let model = self.model(&choice, None)?;
        if let Some(session) = &self.session {
            session.set_model(&choice.id()).map_err(|error| format!("Can't save the model: {error}."))?;
        }
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        Ok(model)
    }

    /// All models, those that can be used right now first.
    pub fn offers(&self) -> Result<Vec<Offer>, String> {
        let config = self.config();
        let catalog = config.catalog()?;
        let mut offers = Vec::new();
        for provider in catalog.providers() {
            let ready = config.access(provider).is_some();
            offers.extend(provider.models.iter().map(|model| {
                let mut details = vec![provider.label.clone(), format!("{} context", text::count(model.context))];
                details.extend(model.price.map(|price| format!("${} in, ${} out", price.input, price.output)));
                if !ready {
                    details.push(if provider.auth == Auth::Codex { "needs a login" } else { "needs a key" }.to_owned());
                }
                Offer {
                    id: format!("{}/{}", provider.id, model.id),
                    label: model.label().to_owned(),
                    details: details.join(" · "),
                    ready,
                }
            }));
        }
        offers.sort_by_key(|offer| !offer.ready);
        Ok(offers)
    }

    /// Providers that take a key or a login, and whether there is one.
    pub fn providers(&self) -> Result<Vec<(Provider, bool)>, String> {
        let config = self.config();
        let catalog = config.catalog()?;
        let closed = catalog.providers().iter().filter(|provider| provider.auth != Auth::None);
        Ok(closed.map(|provider| (provider.clone(), config.access(provider).is_some())).collect())
    }

    fn main_agent(&self, args: &Args, more: Vec<Arc<dyn Tool>>) -> Result<AgentConfig, String> {
        let mut tools = self.tools(&self.guard)?;
        // A session that is not saved leaves nothing behind.
        if let (Some(memories), Some(session)) = (&self.memories, &self.session) {
            tools.push(Arc::new(MemorySave::new(memories.clone(), session.id())));
        }
        if self.questions {
            tools.push(Arc::new(AskUser));
        }
        tools.push(Arc::new(GoalUpdate));
        tools.extend(more);
        let system = match args.system_prompt.clone() {
            Some(replacement) => Arc::new(move || replacement.clone()) as SystemPrompt,
            None => self.system_prompt(self.folders.current.clone(), args.read_only),
        };
        let system = with_more(system, args.append_system_prompt.clone().unwrap_or_default());
        let model = self.model(&self.choice(), None)?;
        Ok(self.agent(AgentId::main(), system, model, tools, self.guard.clone(), self.folders.current.clone()))
    }

    fn agent(
        &self,
        id: AgentId,
        system: SystemPrompt,
        model: ModelChoice,
        tools: Vec<Arc<dyn Tool>>,
        guard: Guard,
        directory: PathBuf,
    ) -> AgentConfig {
        let mut agent = AgentConfig::new(id, system, model, ToolSet::new(tools), Arc::new(guard));
        agent.approvals = self.approvals;
        agent.asking = self.asking.clone();
        agent.directory = directory;
        let compact_at = self.config().count("context.compact_threshold").filter(|percent| (20..=95).contains(percent));
        if let Some(percent) = compact_at {
            agent.compact_at = percent as u8;
        }
        agent
    }

    fn model(&self, choice: &provider::Choice, effort: Option<Effort>) -> Result<ModelChoice, String> {
        let config = self.config();
        let mut clients = self.clients();
        let client = match clients.entry(choice.id()) {
            Entry::Occupied(known) => known.get().clone(),
            // The user can still enter it.
            Entry::Vacant(_) if !choice.is_ready() && self.approvals == Approvals::Ask => choice.without_access(),
            Entry::Vacant(new) => new.insert(provider::connect(choice)?).clone(),
        };
        drop(clients);
        let retries = config.count("agent.max_retries");
        Ok(ModelChoice {
            client,
            model: choice.model.clone(),
            effort: effort.unwrap_or_else(|| self.effort()),
            max_tokens: config.count("agent.max_tokens"),
            temperature: config.number("agent.temperature").map(|number| number as f32),
            retry: RetryPolicy { max_attempts: retries.map(|retries| retries.saturating_add(1)) },
        })
    }

    /// The model for an agent that works for others: from its brief, its role or
    /// the settings for its depth, and otherwise the one of the main agent.
    fn model_for(&self, order: &Order<'_>) -> Result<provider::Choice, String> {
        let config = self.config();
        if let Some(model) = order.model.or(order.role.model.as_deref()) {
            return choose_named(&config, None, Some(model));
        }
        let deep = ["agent.subagent_depth2", "agent.subagent"];
        for prefix in &deep[usize::from(order.depth < 2)..] {
            let provider = config.text(&format!("{prefix}_provider"));
            let model = config.text(&format!("{prefix}_model"));
            if provider.is_some() || model.is_some() {
                return choose_named(&config, provider.as_deref(), model.as_deref());
            }
        }
        Ok(self.choice())
    }

    /// The tools that every agent has.
    fn tools(&self, guard: &Guard) -> Result<Vec<Arc<dyn Tool>>, String> {
        let http = |client: Result<HttpClient, _>| client.map_err(|error: kosmo_net::NetError| error.to_string());
        let seen = SeenFiles::default();
        let outputs = self.folders.user.join("data/outputs");
        let jobs = Jobs::new(outputs.clone());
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
        let service = SearchService::ALL.into_iter().find_map(|service| {
            let key = self.config().api_key(service.id()).or_else(|| env::var(service.key_env()).ok());
            Some((service, key.filter(|key| !key.trim().is_empty())?))
        });
        if let Some((service, key)) = service {
            tools.push(Arc::new(WebSearch::new(http(HttpClient::new())?, service, key)));
        }
        if let (Some(store), Some(memories)) = (&self.store, &self.memories) {
            tools.push(Arc::new(MemorySearch::new(memories.clone())));
            tools.push(Arc::new(History::new(store.clone(), &self.folders.project)));
        }
        if !self.mcp.is_empty() {
            tools.push(Arc::new(McpFind::new(self.mcp.clone())));
            tools.push(Arc::new(McpCall::new(self.mcp.clone(), outputs)));
        }
        Ok(tools)
    }

    fn system_prompt(&self, directory: PathBuf, read_only: bool) -> SystemPrompt {
        let commands = match self.guard.has_sandbox() {
            _ if read_only => Commands::ReadOnly,
            true => Commands::Contained,
            false => Commands::Approved,
        };
        let (user_folder, memories) = (self.folders.user.clone(), self.memories.clone());
        let system = Arc::new(move || {
            prompt::build(&prompt::Environment {
                directory: directory.clone(),
                user_folder: Some(user_folder.clone()),
                today: jiff::ZonedDateTime::now().date().to_string(),
                commands,
                memories: memories.as_ref().and_then(|memories| memories.brief().ok()).unwrap_or_default(),
            })
        });
        with_more(system, self.skills.clone())
    }
}

fn with_more(system: SystemPrompt, more: String) -> SystemPrompt {
    if more.is_empty() {
        return system;
    }
    Arc::new(move || format!("{}\n\n{more}", system()))
}

impl Factory for Workshop {
    fn build(&self, order: Order<'_>) -> Result<AgentConfig, String> {
        let choice = self.model_for(&order)?;
        let project = order.project.clone().unwrap_or_else(|| self.folders.project.clone());
        let guard = self.guard.for_agent(project, order.read_only);
        let mut tools = self.tools(&guard)?;
        tools.extend(order.tools);
        let system = with_more(self.system_prompt(order.directory.clone(), order.read_only), order.instructions);
        let effort = order.role.effort.or_else(|| self.config().text("agent.subagent_effort")?.parse().ok());
        Ok(self.agent(order.id, system, self.model(&choice, effort)?, tools, guard, order.directory))
    }

    fn check_model(&self, model: &str) -> Result<(), String> {
        choose_named(&self.config(), None, Some(model)).map(|_| ())
    }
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
    if args.provider.is_none()
        && args.model.is_none()
        && let Some((provider, model)) = earlier.and_then(|earlier| earlier.split_once('/'))
        && let Ok(choice) = choose_named(config, Some(provider), Some(model))
    {
        return Ok(choice);
    }
    choose_named(config, args.provider.as_deref(), args.model.as_deref())
}

fn choose_named(config: &Config, provider: Option<&str>, model: Option<&str>) -> Result<provider::Choice, String> {
    let (default_provider, default_model) = (config.text("agent.default_provider"), config.text("agent.default_model"));
    let wanted = Wanted {
        provider,
        model,
        default_provider: default_provider.as_deref(),
        default_model: default_model.as_deref(),
    };
    provider::choose(&config.catalog()?, wanted, |provider| config.access(provider))
}
