//! The tools of KosmoKrator's agent.

mod apply_patch;
mod bash;
mod capture;
mod file_edit;
mod file_read;
mod file_write;
mod files;
mod interaction;
mod jobs;
mod mcp;
mod memory;
mod process;
mod search;
mod web;

pub use apply_patch::ApplyPatch;
pub use bash::Bash;
pub use file_edit::FileEdit;
pub use file_read::FileRead;
pub use file_write::FileWrite;
pub use files::SeenFiles;
pub use interaction::{AskUser, GoalUpdate, Tasks};
pub use jobs::{Jobs, ShellOutput, ShellStop};
pub use mcp::{McpCall, McpFind};
pub use memory::{History, MemorySave, MemorySearch};
pub use search::{Glob, Grep};
pub use web::{SearchService, WebFetch, WebSearch};

/// Runs work with files outside the async runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, kosmo_agent::ToolError> + Send + 'static,
) -> Result<T, kosmo_agent::ToolError> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| Err("The tool crashed.".into()))
}
