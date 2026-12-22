use std::{
    fmt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use kosmo_llm::{Effort, Message, ToolSpec, Usage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{AgentState, Answer, ApprovalRequest, Brief, Decision, FileChange, Goal, Question, Report, Task};
use std::path::PathBuf;

/// Names one agent within a session; the main agent is called `main`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentId(Arc<str>);

impl AgentId {
    pub fn new(id: &str) -> Self {
        Self(id.into())
    }

    pub fn main() -> Self {
        Self::new("main")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a message came from. The engine treats all sources alike; records and
/// screens can tell them apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    #[default]
    Terminal,
    Headless,
    Acp,
    Agent(AgentId),
}

/// What a consumer can ask an agent to do.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentCommand {
    /// Starts a turn, or joins the running one before its next model request.
    Submit {
        text: String,
        source: InputSource,
    },
    /// Stops the running turn. Finished work is kept.
    Interrupt,
    ResolveApproval {
        id: String,
        decision: Decision,
    },
    /// Answers a question; `None` when the user doesn't want to.
    Answer {
        id: String,
        answer: Option<Answer>,
    },
    /// Tells the agent something the user didn't say. Wakes it when it is idle.
    Notify {
        text: String,
    },
    /// The same, but an idle agent hears it when there is something else to do.
    Mention {
        text: String,
    },
    /// Replaces the conversation so far with a summary, once the agent is idle.
    Compact,
    SetEffort(Effort),
    /// Makes the agent wait before its next request, until `Continue`.
    Pause,
    Continue,
    /// Lets the agent work until the goal is reached; `None` forgets it.
    SetGoal(Option<String>),
    /// Lets the agent finish its turn, then ends it.
    Close,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    TurnStarted,
    /// The conversation begins, or begins anew: requests consist of this and of
    /// the messages that are appended from here on.
    SegmentStarted {
        reason: SegmentReason,
        system: String,
        tools: Vec<ToolSpec>,
        messages: Vec<Message>,
    },
    /// A message became part of the conversation. Replaying these after the last
    /// `SegmentStarted` restores the conversation exactly.
    Appended {
        message: Message,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<InputSource>,
    },
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    /// The model started writing a tool call.
    ToolCallDelta {
        name: String,
    },
    /// The request failed and starts over; discard its deltas.
    Retrying {
        attempt: u32,
        delay_ms: u64,
        reason: String,
    },
    ApprovalRequested {
        id: String,
        request: ApprovalRequest,
    },
    ApprovalResolved {
        id: String,
        decision: Decision,
    },
    /// The agent waits for an answer from the user.
    QuestionAsked {
        id: String,
        question: Question,
    },
    QuestionAnswered {
        id: String,
        answer: Option<Answer>,
    },
    ToolStarted {
        call_id: String,
        name: String,
        arguments: Value,
    },
    /// The latest output of a running tool; replaces the previous one.
    ToolProgress {
        call_id: String,
        text: String,
    },
    ToolFinished {
        call_id: String,
        name: String,
        output: String,
        is_error: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<FileChange>,
    },
    /// The agent's plan changed; this is all of it.
    TasksChanged {
        tasks: Vec<Task>,
    },
    /// The conversation gets too long and is being summarized.
    Compacting,
    /// Facts that are worth keeping for later sessions.
    Learned {
        facts: Vec<Fact>,
    },
    /// The goal is new, or its status changed.
    GoalChanged {
        goal: Option<Goal>,
    },
    /// This agent was started by another one.
    Spawned {
        brief: Brief,
    },
    StateChanged {
        state: AgentState,
        /// What it waits for, for example.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    /// The agent has a copy of its parent's folder to work in.
    WorkspaceReady {
        directory: PathBuf,
        /// The commit the copy was made from.
        base: String,
    },
    /// The work of this agent ended. A message can start it again.
    Reported {
        report: Report,
    },
    UsageChanged {
        total: Usage,
        cost: Option<f64>,
        context: ContextUse,
    },
    /// Something the user should know that is not part of the conversation.
    Warning {
        text: String,
    },
    TurnFinished {
        outcome: TurnOutcome,
    },
    Closed,
}

impl AgentEvent {
    /// Whether the event belongs in the permanent record. The others only matter
    /// while they happen.
    pub fn is_durable(&self) -> bool {
        !matches!(
            self,
            Self::TextDelta { .. }
                | Self::ReasoningDelta { .. }
                | Self::ToolCallDelta { .. }
                | Self::ToolProgress { .. }
                | Self::Compacting
                | Self::Retrying { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed { error: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentReason {
    Started,
    /// The session goes on with other tools or instructions.
    Resumed,
    /// The earlier messages were replaced by a summary.
    Compacted,
}

/// Something to remember beyond this session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    pub kind: FactKind,
    pub title: String,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactKind {
    /// About the code base.
    Project,
    /// About the user and how they like to work.
    User,
    /// A choice that was made, and why.
    Decision,
}

/// How full the model's context window is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    pub used: u64,
    pub window: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Increases by one for every event of a session.
    pub seq: u64,
    pub at_ms: u64,
    pub agent: AgentId,
    #[serde(flatten)]
    pub event: AgentEvent,
}

/// Keeps the permanent record. Called before the agent continues, so a crash
/// loses nothing that anybody has seen.
pub trait Recorder: Send + Sync {
    fn record(&self, envelope: &Envelope) -> Result<(), String>;
}

/// Numbers the events of all agents in a session and hands them out.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<BusInner>,
}

struct Subscriber {
    sender: mpsc::UnboundedSender<Arc<Envelope>>,
    /// Only the events of this agent.
    agent: Option<AgentId>,
}

#[derive(Default)]
struct BusInner {
    next_seq: AtomicU64,
    /// The record is incomplete; said once.
    broken: AtomicBool,
    recorder: Option<Arc<dyn Recorder>>,
    subscribers: Mutex<Vec<Subscriber>>,
}

impl EventBus {
    /// Continues numbering after `last_seq`, the last event of a restored session.
    pub fn recording(recorder: Arc<dyn Recorder>, last_seq: u64) -> Self {
        Self {
            inner: Arc::new(BusInner {
                next_seq: AtomicU64::new(last_seq),
                broken: AtomicBool::new(false),
                recorder: Some(recorder),
                subscribers: Mutex::default(),
            }),
        }
    }

    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<Arc<Envelope>> {
        self.add_subscriber(None)
    }

    /// Only the events of one agent.
    pub fn subscribe_to(&self, agent: &AgentId) -> mpsc::UnboundedReceiver<Arc<Envelope>> {
        self.add_subscriber(Some(agent.clone()))
    }

    fn add_subscriber(&self, agent: Option<AgentId>) -> mpsc::UnboundedReceiver<Arc<Envelope>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let subscriber = Subscriber { sender, agent };
        self.inner.subscribers.lock().unwrap_or_else(PoisonError::into_inner).push(subscriber);
        receiver
    }

    pub fn emit(&self, agent: &AgentId, event: AgentEvent) {
        // The lock covers numbering and delivery, so everyone sees the same order.
        let mut subscribers = self.inner.subscribers.lock().unwrap_or_else(PoisonError::into_inner);
        let envelope = self.envelope(agent, event);
        let mut warning = None;
        if envelope.event.is_durable()
            && let Some(recorder) = &self.inner.recorder
            && let Err(error) = recorder.record(&envelope)
            && !self.inner.broken.swap(true, Ordering::Relaxed)
        {
            let text = format!("This session can't be saved: {error}");
            warning = Some(self.envelope(agent, AgentEvent::Warning { text }));
        }
        for envelope in std::iter::once(envelope).chain(warning) {
            let envelope = Arc::new(envelope);
            subscribers.retain(|subscriber| match &subscriber.agent {
                Some(agent) if *agent != envelope.agent => !subscriber.sender.is_closed(),
                _ => subscriber.sender.send(envelope.clone()).is_ok(),
            });
        }
    }

    fn envelope(&self, agent: &AgentId, event: AgentEvent) -> Envelope {
        Envelope {
            seq: self.inner.next_seq.fetch_add(1, Ordering::Relaxed) + 1,
            at_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            agent: agent.clone(),
            event,
        }
    }
}
