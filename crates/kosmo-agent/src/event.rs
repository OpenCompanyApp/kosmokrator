use std::{
    fmt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use kosmo_llm::{Effort, Message, Usage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{ApprovalRequest, Decision};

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
    SetEffort(Effort),
    /// Lets the agent finish its turn, then ends it.
    Close,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    TurnStarted,
    /// A message became part of the conversation. Together these events are the
    /// conversation: replaying them restores it exactly.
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
    fn record(&self, envelope: &Envelope);
}

/// Numbers the events of all agents in a session and hands them out.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<BusInner>,
}

#[derive(Default)]
struct BusInner {
    next_seq: AtomicU64,
    recorder: Option<Arc<dyn Recorder>>,
    subscribers: Mutex<Vec<mpsc::UnboundedSender<Arc<Envelope>>>>,
}

impl EventBus {
    /// Continues numbering after `last_seq`, the last event of a restored session.
    pub fn recording(recorder: Arc<dyn Recorder>, last_seq: u64) -> Self {
        Self {
            inner: Arc::new(BusInner {
                next_seq: AtomicU64::new(last_seq),
                recorder: Some(recorder),
                subscribers: Mutex::default(),
            }),
        }
    }

    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<Arc<Envelope>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.inner.subscribers.lock().unwrap_or_else(PoisonError::into_inner).push(sender);
        receiver
    }

    pub fn emit(&self, agent: &AgentId, event: AgentEvent) {
        // The lock covers numbering and delivery, so everyone sees the same order.
        let mut subscribers = self.inner.subscribers.lock().unwrap_or_else(PoisonError::into_inner);
        let envelope = Arc::new(Envelope {
            seq: self.inner.next_seq.fetch_add(1, Ordering::Relaxed) + 1,
            at_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            agent: agent.clone(),
            event,
        });
        if envelope.event.is_durable()
            && let Some(recorder) = &self.inner.recorder
        {
            recorder.record(&envelope);
        }
        subscribers.retain(|subscriber| subscriber.send(envelope.clone()).is_ok());
    }
}
