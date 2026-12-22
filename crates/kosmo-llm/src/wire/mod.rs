//! Wire formats. Each one builds a request body and turns the events of a
//! streamed response into deltas and a completion, without doing any I/O.

mod anthropic;
mod openai;

use std::sync::OnceLock;

use kosmo_net::Request;
use serde_json::Value;

use crate::{Api, Completion, Delta, LlmError, LlmRequest, Provider};

pub(crate) trait Decoder: Send {
    /// Handles one JSON event. Returns true when the response is complete.
    fn event(&mut self, event: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Result<bool, LlmError>;

    /// Builds the completion, or fails when the response was cut off.
    fn finish(self: Box<Self>) -> Result<Completion, LlmError>;
}

pub(crate) fn request(provider: &Provider, key: &str, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    match provider.api {
        Api::Openai => openai::request(provider, key, request),
        Api::Anthropic => anthropic::request(provider, key, request),
        Api::Gemini | Api::Codex => {
            Err(LlmError::Rejected(format!("{} is not supported yet in this version", provider.label)))
        }
    }
}

pub(crate) fn decoder(provider: &Provider) -> Box<dyn Decoder> {
    match provider.api {
        Api::Anthropic => Box::new(anthropic::AnthropicDecoder::default()),
        _ => Box::new(openai::OpenAiDecoder::default()),
    }
}

fn endpoint(provider: &Provider, path: &str) -> String {
    format!("{}/{path}", provider.url.trim_end_matches('/'))
}

fn null() -> &'static Value {
    static NULL: OnceLock<Value> = OnceLock::new();
    NULL.get_or_init(|| Value::Null)
}
