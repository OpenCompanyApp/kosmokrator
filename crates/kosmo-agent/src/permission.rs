use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Something a tool call will do. Tools declare their actions up front;
/// permissions and parallel execution are both decided from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Read {
        path: PathBuf,
    },
    Write {
        path: PathBuf,
    },
    Command {
        command: String,
    },
    Network {
        url: String,
    },
    /// A tool of an MCP server.
    External {
        server: String,
        tool: String,
    },
}

impl Action {
    /// Whether two actions could get in each other's way when run at once.
    pub(crate) fn conflicts_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Write { path: a }, Self::Write { path: b } | Self::Read { path: b })
            | (Self::Read { path: b }, Self::Write { path: a }) => a.starts_with(b) || b.starts_with(a),
            (Self::Command { .. }, Self::Write { .. }) | (Self::Write { .. }, Self::Command { .. }) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// The user decides; `reason` says why they are asked.
    Ask {
        reason: String,
    },
    Deny {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub call_id: String,
    pub tool: String,
    pub actions: Vec<Action>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    Allow,
    /// Also allows the same thing for the rest of the session.
    AllowForSession,
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
}

/// Decides what an agent may do.
#[async_trait]
pub trait Gate: Send + Sync {
    async fn check(&self, tool: &str, actions: &[Action]) -> Verdict;

    /// Called when the user allowed something for the rest of the session.
    fn remember(&self, request: &ApprovalRequest);
}

/// Allows everything. For tests and for tools without side effects.
pub struct AllowAll;

#[async_trait]
impl Gate for AllowAll {
    async fn check(&self, _: &str, _: &[Action]) -> Verdict {
        Verdict::Allow
    }

    fn remember(&self, _: &ApprovalRequest) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_writes_conflict() {
        let read = |path: &str| Action::Read { path: path.into() };
        let write = |path: &str| Action::Write { path: path.into() };
        let command = Action::Command { command: "ls".into() };
        assert!(!read("/a").conflicts_with(&read("/a")));
        assert!(write("/a/b").conflicts_with(&read("/a/b")));
        assert!(read("/a").conflicts_with(&write("/a/b")), "searching a folder that is being changed");
        assert!(!write("/a/b").conflicts_with(&write("/a/bc")));
        assert!(write("/a").conflicts_with(&command));
        assert!(!command.conflicts_with(&command));
    }
}
