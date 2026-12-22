//! KosmoKrator's agent engine.
//!
//! An [`Agent`] takes [`AgentCommand`]s and emits [`AgentEvent`]s. It knows
//! nothing about screens: the terminal UI, headless mode and ACP are all
//! consumers of the same event stream.

mod agent;
mod event;
mod permission;
pub mod prompt;
mod tool;

pub use agent::{Agent, AgentConfig, AgentHandle, Approvals, ModelChoice};
pub use event::{
    AgentCommand, AgentEvent, AgentId, ContextUse, Envelope, EventBus, InputSource, Recorder, TurnOutcome,
};
pub use permission::{Action, AllowAll, ApprovalRequest, Decision, Gate, Verdict};
pub use tool::{Tool, ToolContext, ToolError, ToolOutput, ToolSet, parse_arguments};
