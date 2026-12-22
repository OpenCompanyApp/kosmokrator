use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use kosmo_llm::ToolSpec;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{Action, AgentId};

/// Something the model can call.
///
/// Dropping the `run` future cancels the call, so a tool has to clean up on drop
/// whatever it started.
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// What this call will touch. Fails when the arguments make no sense.
    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError>;

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError>;
}

/// What a tool knows about the call it serves.
pub struct ToolContext {
    pub agent: AgentId,
    /// The project folder, or the worktree of this agent.
    pub directory: PathBuf,
    progress: Box<dyn Fn(String) + Send + Sync>,
}

impl ToolContext {
    pub fn new(agent: AgentId, directory: PathBuf) -> Self {
        Self { agent, directory, progress: Box::new(|_| {}) }
    }

    /// Resolves a path the way the agent means it: relative to its folder.
    pub fn resolve(&self, path: &str) -> PathBuf {
        let path = match path.strip_prefix("~/").zip(std::env::var_os("HOME")) {
            Some((rest, home)) => PathBuf::from(home).join(rest),
            None => PathBuf::from(path),
        };
        normalize(&self.directory.join(path))
    }

    /// Sets who hears about progress.
    pub fn on_progress(&mut self, listener: impl Fn(String) + Send + Sync + 'static) {
        self.progress = Box::new(listener);
    }

    /// Shows the latest output while the tool runs. Replaces what was shown before.
    pub fn progress(&self, text: impl Into<String>) {
        (self.progress)(text.into());
    }
}

/// Removes `.` and `..` without touching the file system.
fn normalize(path: &std::path::Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                result.pop();
            }
            part => result.push(part),
        }
    }
    result
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolOutput {
    pub text: String,
    /// The call worked as asked but reports a problem, such as a failing command.
    pub is_error: bool,
}

impl<T: Into<String>> From<T> for ToolOutput {
    fn from(text: T) -> Self {
        Self { text: text.into(), is_error: false }
    }
}

/// A message for the model that says what went wrong and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl<T: Into<String>> From<T> for ToolError {
    fn from(text: T) -> Self {
        Self(text.into())
    }
}

/// Reads the arguments of a call into a type.
pub fn parse_arguments<T: DeserializeOwned>(arguments: &Value) -> Result<T, ToolError> {
    T::deserialize(arguments).map_err(|error| ToolError(format!("Invalid arguments: {error}.")))
}

/// The tools of one agent. The set is fixed for a conversation, because changing
/// it would invalidate the provider's cache and earlier reasoning.
#[derive(Clone, Default)]
pub struct ToolSet {
    tools: Vec<Arc<dyn Tool>>,
    specs: Vec<ToolSpec>,
}

impl ToolSet {
    pub fn new(tools: impl IntoIterator<Item = Arc<dyn Tool>>) -> Self {
        let tools: Vec<_> = tools.into_iter().collect();
        let specs = tools.iter().map(|tool| tool.spec()).collect();
        Self { tools, specs }
    }

    pub fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        let index = self.specs.iter().position(|spec| spec.name == name)?;
        Some(&self.tools[index])
    }
}
