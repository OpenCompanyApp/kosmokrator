//! KosmoKrator's agent engine.
//!
//! An [`Agent`] takes [`AgentCommand`]s and emits [`AgentEvent`]s. It knows
//! nothing about screens: the terminal UI, headless mode and ACP are all
//! consumers of the same event stream.

mod agent;
mod compact;
mod conversation;
mod event;
mod handle;
mod permission;
pub mod prompt;
mod tool;

pub use agent::{Agent, AgentConfig, Approvals, ModelChoice};
pub use compact::COMPACT_AT;
pub use conversation::{Conversation, SystemPrompt};
pub use event::{
    AgentCommand, AgentEvent, AgentId, ContextUse, Envelope, EventBus, Fact, FactKind, InputSource, Recorder,
    SegmentReason, TurnOutcome,
};
pub use handle::AgentHandle;
pub use permission::{Action, AllowAll, ApprovalRequest, Decision, Gate, Reach, Verdict};
pub use tool::{
    Answer, ChangeKind, FileChange, Question, QuestionOption, Task, TaskStatus, Tool, ToolContext, ToolError, ToolHost,
    ToolOutput, ToolSet, parse_arguments,
};
