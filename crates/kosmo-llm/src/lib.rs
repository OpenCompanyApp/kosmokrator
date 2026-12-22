//! Model providers: one message type, one streaming interface, and the wire
//! formats behind it.

mod catalog;
mod client;
mod error;
mod http;
mod message;
mod retry;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod wire;

pub use catalog::{Api, Auth, Catalog, Model, Price, Provider, ReasoningStyle};
pub use client::{Completion, Delta, Effort, LlmClient, LlmRequest, StopReason, ToolSpec, Usage};
pub use error::LlmError;
pub use http::{HttpLlm, Login, Pass};
pub use message::{AssistantMessage, Message, NativeContent, ToolCall, ToolResult};
pub use retry::RetryPolicy;
