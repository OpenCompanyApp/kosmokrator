use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use kosmo_agent::{
    AgentCommand, AgentConfig, AgentEvent, AgentHandle, AgentId, AgentState, Brief, Budget, Conversation, EventBus,
    InputSource, Report, Tool,
};
use kosmo_llm::Usage;
use tokio::sync::{Mutex as AsyncMutex, Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Role, Roles,
    git::Copy,
    slots::{Slot, Slots},
    tools,
};

/// Builds agents. The swarm says who and where, the factory adds the model, the
/// permissions, the tools and the system prompt.
pub trait Factory: Send + Sync {
    fn build(&self, order: Order<'_>) -> Result<AgentConfig, String>;

    /// Whether there is such a model.
    fn check_model(&self, model: &str) -> Result<(), String>;
}

pub struct Order<'a> {
    pub id: AgentId,
    pub role: &'a Role,
    /// 1 for the agents of the main agent.
    pub depth: u32,
    pub directory: PathBuf,
    /// The copy of the project it works in, when it isn't the project itself.
    pub project: Option<PathBuf>,
    pub read_only: bool,
    /// The model the brief asks for.
    pub model: Option<&'a str>,
    /// How to work in the swarm and in this role; belongs in the system prompt.
    pub instructions: String,
    /// The tools of the swarm that this agent gets on top of the usual ones.
    pub tools: Vec<Arc<dyn Tool>>,
}

pub struct SwarmOptions {
    pub factory: Arc<dyn Factory>,
    pub bus: EventBus,
    pub roles: Roles,
    /// Where the main agent works.
    pub directory: PathBuf,
    /// Where the copies of this session go.
    pub copies: PathBuf,
    /// Names the session in git.
    pub session: String,
    /// How many agents work at once.
    pub concurrency: usize,
    /// How deep agents can start agents; 1 means only the main agent can.
    pub max_depth: u32,
    pub read_only: bool,
    /// Gives agents that change files a copy of the project.
    pub isolate: bool,
    /// Has all changes checked by another agent before they are merged.
    pub always_verify: bool,
    /// What the whole session may cost.
    pub budgets: Vec<Arc<Budget>>,
}

/// All agents that work for the main agent, directly or not.
#[derive(Clone)]
pub struct Swarm(pub(crate) Arc<Inner>);

/// Whoever holds it works.
type Turn = Arc<AsyncMutex<()>>;

pub(crate) struct Inner {
    pub options: SwarmOptions,
    pub slots: Slots,
    main: OnceLock<AgentHandle>,
    members: Mutex<Vec<Arc<Member>>>,
    /// One lock per group of agents that work one after another.
    turns: Mutex<HashMap<(AgentId, String), Turn>>,
    /// Held while git makes a copy or merges one.
    pub git: Arc<AsyncMutex<()>>,
    /// The session is over.
    closing: CancellationToken,
}

pub(crate) struct Member {
    pub id: AgentId,
    pub brief: Brief,
    pub role: Role,
    pub read_only: bool,
    live: Mutex<Live>,
    /// The state, for those who wait for the end.
    pub state: watch::Sender<AgentState>,
    /// Something changed that the runner may wait for.
    pub wake: Notify,
}

/// The changing part of a member.
#[derive(Default)]
pub(crate) struct Live {
    pub detail: String,
    pub handle: Option<AgentHandle>,
    pub conversation: Option<Conversation>,
    pub slot: Option<Slot>,
    /// Waits for its own agents within a call, without its place.
    pub aside: bool,
    /// Paused by the user.
    pub paused: bool,
    /// The agent was told to wait.
    pub held: bool,
    /// What to tell it when it starts or goes on.
    pub inbox: Vec<(String, InputSource)>,
    /// Ends the work.
    pub stop: CancellationToken,
    /// Somebody waits for the report, or nobody wants it.
    pub awaited: bool,
    pub place: Option<Place>,
    pub copy: Option<Copy>,
    /// The runner follows a turn, so messages can go to the agent directly.
    pub in_turn: bool,
    /// What the agent said with its last call of `report`.
    pub said: Option<(bool, String)>,
    pub latest: String,
    pub usage: Usage,
    pub cost: Option<f64>,
    pub budgets: Vec<Arc<Budget>>,
    pub report: Option<Report>,
}

#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub directory: PathBuf,
    /// The root of the copy it is in.
    pub copy: Option<PathBuf>,
}

/// What a screen can show of an agent.
#[derive(Debug, Clone)]
pub struct MemberInfo {
    pub id: AgentId,
    pub brief: Brief,
    pub state: AgentState,
    pub detail: String,
    /// The last thing it said.
    pub latest: String,
    pub usage: Usage,
    pub cost: Option<f64>,
    pub report: Option<Report>,
}

/// An agent that should be started.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    pub task: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub verify: bool,
    #[serde(default)]
    pub budget: Option<f64>,
}

impl Member {
    pub fn new(id: AgentId, brief: Brief, role: Role, read_only: bool, budgets: Vec<Arc<Budget>>) -> Arc<Self> {
        let live = Live { budgets, ..Live::default() };
        Arc::new(Self {
            id,
            brief,
            role,
            read_only,
            live: Mutex::new(live),
            state: watch::Sender::new(AgentState::Waiting),
            wake: Notify::new(),
        })
    }

    pub fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn state(&self) -> AgentState {
        *self.state.borrow()
    }

    /// Waits until the work has ended.
    pub async fn finished(&self) -> Report {
        let mut state = self.state.subscribe();
        // The sender lives in the member itself.
        let _ = state.wait_for(|state| state.is_final()).await;
        self.live().report.clone().unwrap_or_else(|| Report {
            state: AgentState::Failed,
            text: "It ended without a report.".to_owned(),
            changes: Vec::new(),
            unmerged: None,
            usage: Usage::default(),
            cost: None,
            duration_ms: 0,
        })
    }

    fn info(&self) -> MemberInfo {
        let live = self.live();
        MemberInfo {
            id: self.id.clone(),
            brief: self.brief.clone(),
            state: self.state(),
            detail: live.detail.clone(),
            latest: live.latest.clone(),
            usage: live.usage,
            cost: live.cost,
            report: live.report.clone(),
        }
    }
}

impl Swarm {
    pub fn new(options: SwarmOptions) -> Self {
        Self(Arc::new(Inner {
            slots: Slots::new(options.concurrency),
            options,
            main: OnceLock::new(),
            members: Mutex::default(),
            turns: Mutex::default(),
            git: Arc::default(),
            closing: CancellationToken::new(),
        }))
    }

    /// The agent that everything here works for. Its tools come from
    /// `main_tools`, so it can only be told afterwards.
    pub fn set_main(&self, handle: AgentHandle) {
        let _ = self.0.main.set(handle);
    }

    pub fn main_tools(&self) -> Vec<Arc<dyn Tool>> {
        self.tools(0, self.options().read_only)
    }

    pub(crate) fn tools(&self, depth: u32, read_only: bool) -> Vec<Arc<dyn Tool>> {
        if depth >= self.options().max_depth {
            return Vec::new();
        }
        vec![Arc::new(tools::Agents::new(self.clone(), read_only)), Arc::new(tools::Control::new(self.clone()))]
    }

    pub(crate) fn options(&self) -> &SwarmOptions {
        &self.0.options
    }

    fn list(&self) -> MutexGuard<'_, Vec<Arc<Member>>> {
        self.0.members.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn add(&self, member: Arc<Member>) {
        self.list().push(member);
    }

    pub(crate) fn member(&self, id: &AgentId) -> Option<Arc<Member>> {
        self.list().iter().find(|member| member.id == *id).cloned()
    }

    pub(crate) fn children(&self, parent: &AgentId) -> Vec<Arc<Member>> {
        self.list().iter().filter(|member| member.brief.parent == *parent).cloned().collect()
    }

    pub(crate) fn active_children(&self, parent: &AgentId) -> Vec<Arc<Member>> {
        let mut children = self.children(parent);
        children.retain(|child| !child.state().is_final());
        children
    }

    /// Whether `id` works for `ancestor`, directly or not.
    pub(crate) fn works_for(&self, id: &AgentId, ancestor: &AgentId) -> bool {
        let mut next = self.member(id);
        while let Some(member) = next {
            if member.brief.parent == *ancestor {
                return true;
            }
            next = self.member(&member.brief.parent);
        }
        false
    }

    /// All agents in the order they were started.
    pub fn members(&self) -> Vec<MemberInfo> {
        self.list().iter().map(|member| member.info()).collect()
    }

    /// Whether anybody is still working, or will.
    pub fn is_active(&self) -> bool {
        self.list().iter().any(|member| !member.state().is_final())
    }

    /// Reaches an agent directly: to answer its questions, for example.
    pub fn handle(&self, id: &AgentId) -> Option<AgentHandle> {
        match self.0.main.get() {
            Some(main) if main.id() == id => Some(main.clone()),
            _ => self.member(id)?.live().handle.clone(),
        }
    }

    pub(crate) fn emit(&self, id: &AgentId, event: AgentEvent) {
        self.options().bus.emit(id, event);
    }

    pub(crate) fn set_state(&self, member: &Member, state: AgentState, detail: &str) {
        {
            let mut live = member.live();
            // The user paused it; that is what counts until they let it go on.
            if live.paused && !state.is_final() && state != AgentState::Paused {
                return;
            }
            if member.state() == state && live.detail == detail {
                return;
            }
            detail.clone_into(&mut live.detail);
        }
        // First the state, so that who sees the event finds it.
        member.state.send_replace(state);
        self.emit(&member.id, AgentEvent::StateChanged { state, detail: detail.to_owned() });
    }

    pub(crate) fn place_of(&self, id: &AgentId) -> Place {
        self.member(id)
            .and_then(|member| member.live().place.clone())
            .unwrap_or_else(|| Place { directory: self.options().directory.clone(), copy: None })
    }

    pub(crate) fn turn_of(&self, parent: &AgentId, group: &str) -> Turn {
        let mut turns = self.0.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.entry((parent.clone(), group.to_owned())).or_default().clone()
    }

    /// Starts agents for `parent`. Either all of them or none.
    pub fn spawn(&self, parent: &AgentId, specs: Vec<Spec>, background: bool) -> Result<Vec<AgentId>, String> {
        Ok(self.start(parent, specs, background)?.iter().map(|member| member.id.clone()).collect())
    }

    pub(crate) fn start(
        &self,
        parent: &AgentId,
        specs: Vec<Spec>,
        background: bool,
    ) -> Result<Vec<Arc<Member>>, String> {
        if specs.is_empty() {
            return Err("There are no agents to start.".to_owned());
        }
        let (depth, read_only, budgets) = match self.member(parent) {
            Some(parent) => (parent.brief.depth, parent.read_only, parent.live().budgets.clone()),
            None => (0, self.options().read_only, self.options().budgets.clone()),
        };
        if depth >= self.options().max_depth {
            return Err("Agents at this depth can't start others.".to_owned());
        }
        let mut members = self.list();
        let mut started: Vec<Arc<Member>> = Vec::new();
        let ids = names(&specs, &members)?;
        for (spec, id) in specs.iter().zip(&ids) {
            let known = |name: &&String| {
                let own = members.iter().filter(|member| member.brief.parent == *parent).map(|member| &member.id);
                own.chain(&ids).any(|id| id.as_str() == name.as_str())
            };
            if let Some(name) = spec.depends_on.iter().find(|name| !known(name)) {
                return Err(format!("{id} depends on {name:?}, but you have no such agent."));
            }
            let role = self.role(spec.role.as_deref(), read_only)?;
            if let Some(model) = &spec.model {
                self.options().factory.check_model(model)?;
            }
            if spec.budget.is_some_and(|budget| !budget.is_finite() || budget <= 0.0) {
                return Err(format!("The budget of {id} has to be more than 0."));
            }
            if spec.task.trim().is_empty() {
                return Err(format!("{id} has no task."));
            }
            let brief = Brief {
                parent: parent.clone(),
                depth: depth + 1,
                role: role.name.clone(),
                task: spec.task.trim().to_owned(),
                depends_on: spec.depends_on.iter().map(|name| AgentId::new(name)).collect(),
                group: spec.group.clone(),
                background,
                verify: spec.verify || self.options().always_verify,
                checks: None,
                model: spec.model.clone(),
                budget: spec.budget,
            };
            let mut budgets = budgets.clone();
            budgets.extend(spec.budget.map(|budget| Arc::new(Budget::new(budget))));
            let reads = read_only || role.access == Access::Read;
            started.push(Member::new(id.clone(), brief, role, reads, budgets));
        }
        if let Some(id) = in_a_circle(&started) {
            return Err(format!("{id} would wait for itself through what it depends on."));
        }
        members.extend(started.iter().cloned());
        drop(members);
        for member in &started {
            member.live().awaited = !background;
            self.launch(member.clone());
        }
        Ok(started)
    }

    /// Records a new member and lets it work.
    pub(crate) fn launch(&self, member: Arc<Member>) {
        self.emit(&member.id, AgentEvent::Spawned { brief: member.brief.clone() });
        self.follow(member);
    }

    /// Lets a member live until the session is over.
    pub(crate) fn follow(&self, member: Arc<Member>) {
        let closing = self.0.closing.clone();
        tokio::spawn(closing.run_until_cancelled_owned(self.clone().live(member)));
    }

    fn role(&self, name: Option<&str>, read_only: bool) -> Result<Role, String> {
        let roles = &self.options().roles;
        let name = name.unwrap_or(if read_only { "explore" } else { "general" });
        let role = roles.get(name).ok_or_else(|| {
            let names: Vec<&str> = roles.iter().map(|role| role.name.as_str()).collect();
            format!("There is no role {name:?}. Roles: {}.", names.join(", "))
        })?;
        if read_only && role.access == Access::Write {
            return Err(format!("You can only read, so you can't start agents in the role {name}."));
        }
        Ok(role.clone())
    }

    /// Tells an agent something. One that has finished starts working again and
    /// reports to its parent when it is done.
    pub fn message(&self, id: &AgentId, text: impl Into<String>, source: InputSource) -> Result<(), String> {
        let member = self.member(id).ok_or_else(|| format!("There is no agent {id}."))?;
        let text = text.into();
        let mut live = member.live();
        match &live.handle {
            Some(handle) if live.in_turn => handle.submit(text, source),
            _ => live.inbox.push((text, source)),
        }
        drop(live);
        if member.state().is_final() {
            self.reopen(&member);
            member.wake.notify_one();
        }
        Ok(())
    }

    /// Lets an agent that has finished work again.
    pub(crate) fn reopen(&self, member: &Member) {
        let mut live = member.live();
        live.stop = CancellationToken::new();
        live.awaited = false;
        live.report = None;
        drop(live);
        self.set_state(member, AgentState::Queued, "");
    }

    /// Makes an agent wait after what it is doing now. Another one can have its
    /// place in the meantime.
    pub fn pause(&self, id: &AgentId) {
        let Some(member) = self.member(id).filter(|member| !member.state().is_final()) else { return };
        self.set_state(&member, AgentState::Paused, "");
        let mut live = member.live();
        live.paused = true;
        live.held = true;
        live.slot = None;
        if let Some(handle) = &live.handle {
            handle.send(AgentCommand::Pause);
        }
    }

    pub fn resume(&self, id: &AgentId) {
        let Some(member) = self.member(id) else { return };
        if std::mem::take(&mut member.live().paused) {
            self.set_state(&member, AgentState::Queued, "");
            member.wake.notify_one();
        }
    }

    /// Ends the work of an agent and of those that work for it. What it changed
    /// so far is kept in git.
    pub fn stop(&self, id: &AgentId) {
        self.stop_children(id);
        if let Some(member) = self.member(id) {
            member.live().stop.cancel();
        }
    }

    /// Ends the work of all agents. The main agent isn't told.
    pub fn stop_all(&self) {
        self.stop_children(&AgentId::main());
    }

    /// Lets go of all agents. Those that still work are cut off, and go on when
    /// the session does.
    pub fn close(&self) {
        self.0.closing.cancel();
        for member in self.list().iter() {
            if let Some(handle) = &member.live().handle {
                handle.send(AgentCommand::Interrupt);
                handle.send(AgentCommand::Close);
            }
        }
    }

    pub(crate) fn stop_children(&self, parent: &AgentId) {
        for child in self.children(parent) {
            self.stop_children(&child.id);
            let mut live = child.live();
            // Its parent ends too, or knows already.
            live.awaited = true;
            live.stop.cancel();
        }
    }

    pub(crate) fn stop_quietly(&self, member: &Member) {
        member.live().awaited = true;
        self.stop(&member.id);
    }

    pub(crate) fn copy_folder(&self, id: &AgentId) -> PathBuf {
        self.options().copies.join(id.as_str())
    }

    /// The name under which git keeps work that wasn't merged.
    pub(crate) fn kept_as(&self, id: &AgentId) -> String {
        format!("refs/kosmo/{}/{id}", self.options().session)
    }
}

/// The ids for new agents: those that were asked for, or the role and a number.
fn names(specs: &[Spec], members: &[Arc<Member>]) -> Result<Vec<AgentId>, String> {
    let taken = |name: &str| name == "main" || members.iter().any(|member| member.id.as_str() == name);
    let mut names: Vec<String> = Vec::new();
    for spec in specs {
        let Some(id) = &spec.id else { continue };
        let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if id.is_empty() || id.len() > 40 || !id.chars().all(good) || id.starts_with('-') {
            return Err(format!("{id:?} is no good id. Use up to 40 lowercase letters, digits and dashes."));
        }
        if taken(id) || names.contains(id) {
            return Err(format!(
                "There already is an agent {id:?}. Choose another id, or send it a message with agent_control."
            ));
        }
        names.push(id.clone());
    }
    let mut given = names.clone().into_iter();
    let mut ids = Vec::new();
    for spec in specs {
        if spec.id.is_some() {
            ids.extend(given.next());
            continue;
        }
        let role = spec.role.as_deref().unwrap_or("agent");
        let free = (1..).map(|number| format!("{role}-{number}")).find(|name| !taken(name) && !names.contains(name));
        let name = free.unwrap_or_default();
        names.push(name.clone());
        ids.push(name);
    }
    Ok(ids.iter().map(|id| AgentId::new(id)).collect())
}

/// An agent whose dependencies lead back to it.
fn in_a_circle(members: &[Arc<Member>]) -> Option<&AgentId> {
    let mut done: Vec<&AgentId> = Vec::new();
    loop {
        let open = |id: &AgentId| members.iter().any(|member| member.id == *id) && !done.contains(&id);
        let next = members
            .iter()
            .filter(|member| !done.contains(&&member.id))
            .find(|member| !member.brief.depends_on.iter().any(open));
        match next {
            Some(member) => done.push(&member.id),
            None => return members.iter().map(|member| &member.id).find(|id| !done.contains(id)),
        }
    }
}

/// Removes copies of sessions that nobody has used for a month.
pub fn clean_up(copies: &Path) {
    const OLD: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);
    let folders = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    };
    for session in folders(copies) {
        let age = session.metadata().and_then(|data| data.modified()).ok().and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age > OLD) {
            folders(&session).iter().for_each(|copy| Copy::discard(copy));
            let _ = std::fs::remove_dir_all(&session);
        }
    }
}
