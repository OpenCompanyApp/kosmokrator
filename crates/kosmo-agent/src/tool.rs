use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use kosmo_llm::ToolSpec;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{Action, AgentEvent, AgentId, GoalStatus};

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
    pub call_id: String,
    /// The folder the agent works in.
    pub directory: PathBuf,
    pub(crate) host: Arc<dyn ToolHost>,
}

/// The agent behind a tool call.
pub trait ToolHost: Send + Sync {
    fn emit(&self, event: AgentEvent);

    /// Adds a notice to the conversation, also after the call has ended.
    fn notify(&self, text: String);

    fn ask(&self, question: Question) -> BoxFuture<'_, Option<Answer>>;
}

/// For tools that run outside an agent, such as in tests.
struct NoHost;

impl ToolHost for NoHost {
    fn emit(&self, _: AgentEvent) {}

    fn notify(&self, _: String) {}

    fn ask(&self, _: Question) -> BoxFuture<'_, Option<Answer>> {
        Box::pin(std::future::ready(None))
    }
}

impl ToolContext {
    pub fn new(agent: AgentId, directory: PathBuf) -> Self {
        Self { agent, call_id: String::new(), directory, host: Arc::new(NoHost) }
    }

    pub fn with_host(mut self, host: Arc<dyn ToolHost>) -> Self {
        self.host = host;
        self
    }

    /// Resolves a path the way the agent means it: relative to its folder.
    pub fn resolve(&self, path: &str) -> PathBuf {
        let path = match path.strip_prefix("~/").zip(std::env::var_os("HOME")) {
            Some((rest, home)) => PathBuf::from(home).join(rest),
            None => PathBuf::from(path),
        };
        normalize(&self.directory.join(path))
    }

    /// Shows the latest output while the tool runs. Replaces what was shown before.
    pub fn progress(&self, text: impl Into<String>) {
        self.host.emit(AgentEvent::ToolProgress { call_id: self.call_id.clone(), text: text.into() });
    }

    pub fn emit(&self, event: AgentEvent) {
        self.host.emit(event);
    }

    /// Asks the user. `None` when there is no answer.
    pub async fn ask(&self, question: Question) -> Option<Answer> {
        self.host.ask(question).await
    }

    /// The agent, for work that goes on after the call.
    pub fn host(&self) -> Arc<dyn ToolHost> {
        self.host.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub text: String,
    /// Answers to choose from; the user can always write another one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<QuestionOption>,
    /// Whether several options can be chosen.
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Answer(pub String);

/// One step of the agent's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub title: String,
    pub status: TaskStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

/// What a tool did to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub kind: ChangeKind,
    /// The difference in unified format; cut when it is very long.
    pub diff: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Created,
    Changed,
    Deleted,
    MovedTo(PathBuf),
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
    pub changes: Vec<FileChange>,
    pub finish: Option<Finish>,
}

/// Something that ends with a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// The turn: the model has nothing to add.
    Turn,
    /// Work towards the goal. The turn goes on, so that the model can explain.
    Goal(GoalStatus),
}

impl<T: Into<String>> From<T> for ToolOutput {
    fn from(text: T) -> Self {
        Self { text: text.into(), ..Self::default() }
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
