//! What the engine and its record say about agents that work for other agents.
//! The `kosmo-swarm` crate runs them.

use kosmo_llm::Usage;
use serde::{Deserialize, Serialize};

use crate::{AgentId, FileChange};

/// What an agent was started for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Brief {
    pub parent: AgentId,
    /// 1 for the agents of the main agent.
    pub depth: u32,
    pub role: String,
    pub task: String,
    /// Agents that have to finish first; their results are added to the task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<AgentId>,
    /// Agents of the same group work one after another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The parent goes on and gets the result as a notice.
    #[serde(default)]
    pub background: bool,
    /// Another agent checks the work before it is merged.
    #[serde(default)]
    pub verify: bool,
    /// The agent whose work this one checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// In US dollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// For the agents it depends on, or for its group.
    Waiting,
    /// For a free place.
    Queued,
    Running,
    Paused,
    /// Its work is being checked or merged.
    Checking,
    Done,
    Failed,
    Cancelled,
}

impl AgentState {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Checking => "checking",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// How the work of an agent ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// One of the final states.
    pub state: AgentState,
    /// What the agent found or did, or what went wrong.
    pub text: String,
    /// Files it changed in the folder of its parent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FileChange>,
    /// Where git keeps changes that were not merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmerged: Option<String>,
    pub usage: Usage,
    pub cost: Option<f64>,
    pub duration_ms: u64,
}

/// Something the agent works towards until it is reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub objective: String,
    pub status: GoalStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    /// The user interrupted it, or the agent did nothing for it any more.
    Paused,
    Reached,
    /// It can't go on without the user.
    Blocked,
}
