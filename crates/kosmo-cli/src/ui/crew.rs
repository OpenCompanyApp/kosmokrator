//! What the interface knows about each agent, gathered from the events.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use kosmo_agent::{AgentEvent, AgentId, AgentState, Brief, ContextUse, Envelope, Report};
use kosmo_llm::Usage;
use serde_json::Value;

use crate::text;

#[derive(Debug, Clone)]
pub struct Mate {
    pub id: AgentId,
    pub brief: Brief,
    pub state: AgentState,
    /// What it waits for, for example.
    pub detail: String,
    /// The latest thing it did.
    pub activity: String,
    pub tools: usize,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub usage: Usage,
    pub cost: Option<f64>,
    pub context: ContextUse,
    pub report: Option<Report>,
    /// Waits for an answer of the user.
    pub asks: bool,
}

impl Mate {
    pub fn worked_ms(&self) -> Option<u64> {
        let end = self.ended_ms.unwrap_or_else(now_ms);
        Some(end.saturating_sub(self.started_ms?))
    }

    /// One line about what goes on.
    pub fn line(&self) -> String {
        if self.asks {
            return "asks for your approval".to_owned();
        }
        match (self.state, &self.report) {
            (_, Some(report)) if self.state.is_final() => text::one_line(&report.text, 200),
            (AgentState::Running, _) if !self.activity.is_empty() => self.activity.clone(),
            _ if !self.detail.is_empty() => format!("{} {}", self.state.name(), self.detail),
            _ => self.state.name().to_owned(),
        }
    }
}

/// How many agents are in which state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub working: usize,
    pub waiting: usize,
    pub done: usize,
    pub failed: usize,
}

impl Counts {
    pub fn active(&self) -> usize {
        self.working + self.waiting
    }
}

/// All agents beside the main one, in the order they were started.
#[derive(Debug, Default)]
pub struct Crew {
    mates: Vec<Mate>,
}

impl Crew {
    pub fn get(&self, id: &AgentId) -> Option<&Mate> {
        self.mates.iter().find(|mate| mate.id == *id)
    }

    fn get_mut(&mut self, id: &AgentId) -> Option<&mut Mate> {
        self.mates.iter_mut().find(|mate| mate.id == *id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Mate> {
        self.mates.iter()
    }

    pub fn counts<'a>(mates: impl IntoIterator<Item = &'a Mate>) -> Counts {
        let mut counts = Counts::default();
        for mate in mates {
            counts.total += 1;
            match mate.state {
                AgentState::Waiting | AgentState::Queued | AgentState::Paused => counts.waiting += 1,
                AgentState::Running | AgentState::Checking => counts.working += 1,
                AgentState::Done => counts.done += 1,
                AgentState::Failed | AgentState::Cancelled => counts.failed += 1,
            }
        }
        counts
    }

    /// Agents with how deep they are below these, each followed by its own.
    pub fn tree(&self, roots: &[AgentId]) -> Vec<(usize, &Mate)> {
        fn add<'a>(crew: &'a Crew, mate: &'a Mate, depth: usize, found: &mut Vec<(usize, &'a Mate)>) {
            found.push((depth, mate));
            for child in crew.mates.iter().filter(|child| child.brief.parent == mate.id) {
                add(crew, child, depth + 1, found);
            }
        }
        let mut found = Vec::new();
        for mate in roots.iter().filter_map(|id| self.get(id)) {
            add(self, mate, 0, &mut found);
        }
        found
    }

    /// All agents that the main one started.
    pub fn roots(&self) -> Vec<AgentId> {
        self.mates.iter().filter(|mate| self.get(&mate.brief.parent).is_none()).map(|mate| mate.id.clone()).collect()
    }

    /// Takes in an event. True when something changed that shows.
    pub fn update(&mut self, envelope: &Envelope, folder: &Path) -> bool {
        if let AgentEvent::Spawned { brief } = &envelope.event {
            self.mates.push(Mate {
                id: envelope.agent.clone(),
                brief: brief.clone(),
                state: AgentState::Waiting,
                detail: String::new(),
                activity: String::new(),
                tools: 0,
                started_ms: None,
                ended_ms: None,
                usage: Usage::default(),
                cost: None,
                context: ContextUse::default(),
                report: None,
                asks: false,
            });
            return true;
        }
        let Some(mate) = self.get_mut(&envelope.agent) else { return false };
        match &envelope.event {
            AgentEvent::StateChanged { state, detail } => {
                mate.state = *state;
                mate.detail.clone_from(detail);
                if *state == AgentState::Running {
                    mate.started_ms.get_or_insert(envelope.at_ms);
                    mate.ended_ms = None;
                } else if state.is_final() {
                    mate.ended_ms = Some(envelope.at_ms);
                    mate.asks = false;
                }
            }
            AgentEvent::Reported { report } => {
                mate.report = Some(report.clone());
                (mate.usage, mate.cost) = (report.usage, report.cost.or(mate.cost));
            }
            AgentEvent::ToolStarted { name, arguments, .. } => {
                mate.tools += 1;
                mate.activity = activity(name, arguments, folder);
            }
            AgentEvent::Retrying { reason, .. } => {
                mate.activity = format!("tries again: {}", text::one_line(reason, 80))
            }
            AgentEvent::ApprovalRequested { .. } => mate.asks = true,
            AgentEvent::ApprovalResolved { .. } | AgentEvent::TurnFinished { .. } => mate.asks = false,
            AgentEvent::UsageChanged { total, cost, context } => {
                (mate.usage, mate.cost, mate.context) = (*total, *cost, *context);
            }
            _ => return false,
        }
        true
    }
}

/// A tool call in one line, such as `Read src/main.rs`.
fn activity(name: &str, arguments: &Value, folder: &Path) -> String {
    let label = super::theme::tool(name).1;
    text::one_line(&format!("{label} {}", subject(name, arguments, folder)), 200)
}

/// What a tool call is about: its file, command, or whatever tells most.
pub fn subject(name: &str, arguments: &Value, folder: &Path) -> String {
    let given = |key: &str| arguments[key].as_str().unwrap_or_default();
    let place = |key: &str| match given(key) {
        "" => String::new(),
        given if folder.join(given) == folder => String::new(),
        given => text::path(&folder.join(given), folder),
    };
    let within = |what: String, place: String| if place.is_empty() { what } else { format!("{what} in {place}") };
    let subject = match name {
        "file_read" => match (place("path"), arguments["offset"].as_u64()) {
            (path, Some(line)) if line > 1 => format!("{path} from line {line}"),
            (path, _) => path,
        },
        "file_write" | "file_edit" => place("path"),
        "grep" | "glob" => within(given("pattern").to_owned(), place("path")),
        "bash" => given("command").trim().to_owned(),
        "web_fetch" => given("url").to_owned(),
        "web_search" | "memory_search" | "history" => given("query").to_owned(),
        "memory_save" => given("title").to_owned(),
        "ask_user" => given("question").to_owned(),
        "agent" => match arguments["agents"].as_array().map(Vec::as_slice) {
            Some([one]) => one["id"].as_str().or_else(|| one["task"].as_str()).unwrap_or_default().to_owned(),
            Some(many) => format!("{} agents", many.len()),
            None => String::new(),
        },
        "agent_control" => format!("{} {}", given("action"), given("id")).trim().to_owned(),
        "mcp_find" => given("query").to_owned(),
        "mcp_call" => format!("{} of {}", given("tool"), given("server")),
        "goal_update" => given("reason").to_owned(),
        "apply_patch" | "tasks" | "report" => String::new(),
        // Tools from elsewhere: the first thing that is said.
        _ => {
            let values = arguments.as_object().into_iter().flat_map(|arguments| arguments.values());
            values.filter_map(Value::as_str).next().unwrap_or_default().to_owned()
        }
    };
    text::visible(&subject)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn brief(parent: &str) -> Brief {
        Brief {
            parent: AgentId::new(parent),
            depth: 1,
            role: "general".to_owned(),
            task: "Do it".to_owned(),
            depends_on: Vec::new(),
            group: None,
            background: false,
            verify: false,
            checks: None,
            model: None,
            budget: None,
        }
    }

    #[test]
    fn follows_agents_by_their_events() {
        let mut crew = Crew::default();
        let mut at_ms = 0;
        let mut tell = |crew: &mut Crew, agent: &str, event| {
            at_ms += 1000;
            let envelope = Envelope { seq: at_ms, at_ms, agent: AgentId::new(agent), event };
            crew.update(&envelope, Path::new("/p"))
        };
        for (id, parent) in [("a", "main"), ("b", "main"), ("a1", "a")] {
            assert!(tell(&mut crew, id, AgentEvent::Spawned { brief: brief(parent) }));
        }
        let running = AgentEvent::StateChanged { state: AgentState::Running, detail: String::new() };
        tell(&mut crew, "a", running);
        let arguments = json!({"path": "src/x.rs", "offset": 20});
        let call = AgentEvent::ToolStarted { call_id: "1".into(), name: "file_read".into(), arguments };
        tell(&mut crew, "a", call);
        assert!(!tell(&mut crew, "main", AgentEvent::TurnStarted));
        assert_eq!(crew.get(&AgentId::new("a")).unwrap().line(), "Read src/x.rs from line 20");
        let ids: Vec<_> = crew.tree(&crew.roots()).iter().map(|(depth, mate)| format!("{depth}{}", mate.id)).collect();
        assert_eq!(ids, ["0a", "1a1", "0b"]);
        tell(&mut crew, "a", AgentEvent::StateChanged { state: AgentState::Done, detail: String::new() });
        let counts = Crew::counts(crew.iter());
        assert_eq!((counts.done, counts.waiting, counts.active()), (1, 2, 2));
        assert_eq!(crew.get(&AgentId::new("a")).unwrap().worked_ms(), Some(3000));
    }
}
