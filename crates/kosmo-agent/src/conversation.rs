use std::sync::Arc;

use kosmo_llm::{Message, ToolResult, ToolSpec, Usage};

use crate::{AgentEvent, AgentId, Envelope, Goal, Task};

/// What an agent knows, as restored from its events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conversation {
    pub system: String,
    pub tools: Vec<ToolSpec>,
    pub messages: Vec<Message>,
    /// Of all requests so far, also of those before a summary.
    pub usage: Usage,
    pub cost: Option<f64>,
    pub tasks: Vec<Task>,
    pub goal: Option<Goal>,
}

impl Conversation {
    /// Follows the events of one agent; the others are skipped.
    pub fn replay<'a>(events: impl IntoIterator<Item = &'a Envelope>, agent: &AgentId) -> Self {
        let mut conversation = Self::default();
        for envelope in events {
            if envelope.agent == *agent {
                conversation.apply(&envelope.event);
            }
        }
        conversation.close_open_calls("The session ended before this was finished.");
        conversation
    }

    fn apply(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::SegmentStarted { system, tools, messages, .. } => {
                self.system.clone_from(system);
                self.tools.clone_from(tools);
                self.messages.clone_from(messages);
            }
            AgentEvent::Appended { message, .. } => self.messages.push(message.clone()),
            AgentEvent::UsageChanged { total, cost, .. } => (self.usage, self.cost) = (*total, *cost),
            AgentEvent::TasksChanged { tasks } => self.tasks.clone_from(tasks),
            AgentEvent::GoalChanged { goal } => self.goal.clone_from(goal),
            _ => {}
        }
    }

    /// Every tool call needs a result before the conversation can go on.
    fn close_open_calls(&mut self, reason: &str) {
        self.messages.extend(missing_results(&self.messages, reason));
    }

    /// Removes what only means something in the exact context it was made in.
    pub(crate) fn without_native(messages: &[Message]) -> Vec<Message> {
        let mut messages = messages.to_vec();
        for message in &mut messages {
            if let Message::Assistant(message) = message {
                message.native = None;
            }
        }
        messages
    }
}

/// Results for tool calls at the end of the conversation that have none.
pub(crate) fn missing_results(messages: &[Message], reason: &str) -> Option<Message> {
    let Some(Message::Assistant(message)) = messages.last() else { return None };
    let results: Vec<ToolResult> = message
        .tool_calls
        .iter()
        .map(|call| ToolResult {
            call_id: call.id.clone(),
            name: call.name.clone(),
            output: reason.to_owned(),
            is_error: true,
        })
        .collect();
    (!results.is_empty()).then_some(Message::ToolResults { results })
}

/// A rough number of tokens, for what no provider has counted yet.
pub(crate) fn estimate(message: &Message) -> u64 {
    let bytes = match message {
        Message::User { text } | Message::Notice { text } => text.len(),
        Message::Assistant(message) => {
            let calls: usize = message.tool_calls.iter().map(|call| call.arguments.to_string().len()).sum();
            message.text.len() + message.reasoning.len() + calls
        }
        Message::ToolResults { results } => results.iter().map(|result| result.output.len()).sum(),
    };
    bytes as u64 / 4 + 8
}

/// Builds the system prompt. Called for every new segment, so that it is current
/// when it can change without a cost.
pub type SystemPrompt = Arc<dyn Fn() -> String + Send + Sync>;
