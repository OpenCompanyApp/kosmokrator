use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AssistantMessage, LlmError, Message, Model, Price};

/// What the agent needs from a model. Dropping the future cancels the request.
#[async_trait]
pub trait LlmClient: Send + Sync {
    /// Sends the conversation and reports progress through `on_delta` until the
    /// response is complete.
    async fn complete(
        &self,
        request: &LlmRequest<'_>,
        on_delta: &mut (dyn FnMut(Delta) + Send),
    ) -> Result<Completion, LlmError>;
}

#[derive(Debug, Clone)]
pub struct LlmRequest<'a> {
    pub model: &'a Model,
    pub system: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    pub effort: Effort,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
}

/// A tool as described to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON schema of the arguments object.
    pub parameters: Value,
}

/// How much a model should think before it answers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Off,
    Low,
    Medium,
    #[default]
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub const ALL: [Self; 6] = [Self::Off, Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

impl std::str::FromStr for Effort {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|effort| effort.as_str() == text)
            .ok_or_else(|| format!("unknown effort {text:?}; use off, low, medium, high, xhigh or max"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    Reasoning(String),
    /// The model started writing a tool call; its arguments follow.
    ToolCall {
        name: String,
    },
    /// The request failed and is sent again. Everything received so far for this
    /// response is void.
    Retry {
        attempt: u32,
        delay: std::time::Duration,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub message: AssistantMessage,
    pub usage: Usage,
    pub stop: StopReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// The model is done, or waits for tool results.
    Finished,
    /// The output limit was reached; the last tool call may be cut off.
    MaxTokens,
    Refused {
        reason: Option<String>,
    },
}

/// Tokens of one or more requests. `input` includes the cached tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Part of `output`.
    pub reasoning: u64,
}

impl Usage {
    /// Cost in US dollars.
    pub fn cost(&self, price: &Price) -> f64 {
        let fresh = self.input.saturating_sub(self.cache_read + self.cache_write);
        let total = fresh as f64 * price.input
            + self.cache_read as f64 * price.cache_read.unwrap_or(price.input)
            + self.cache_write as f64 * price.cache_write.unwrap_or(price.input)
            + self.output as f64 * price.output;
        total / 1_000_000.0
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.reasoning += other.reasoning;
    }
}
