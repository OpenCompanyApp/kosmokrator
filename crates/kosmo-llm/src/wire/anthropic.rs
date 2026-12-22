//! The Messages API, as spoken by Anthropic and MiniMax.

use std::collections::BTreeMap;

use kosmo_net::Request;
use serde_json::{Value, json};

use super::{Decoder, endpoint, native, native_format};
use crate::{
    AssistantMessage, Completion, Delta, Effort, LlmError, LlmRequest, Message, NativeContent, Provider,
    ReasoningStyle, StopReason, ToolCall, Usage,
};

/// Enough room for long answers; a model with a lower limit wins.
const MAX_TOKENS: u32 = 64_000;

pub(super) fn request(provider: &Provider, key: &str, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    let mut http = Request::post_json(endpoint(provider, "messages"), &payload(provider, request))
        .secret_header("x-api-key", key)?
        .header("accept", "text/event-stream")?;
    // Only Anthropic itself knows its newer versions and beta features.
    let own = provider.id == "anthropic";
    http = http.header("anthropic-version", if own { "2026-10-21" } else { "2023-06-01" })?;
    if own && request.model.refusal_fallback {
        http = http.header("anthropic-beta", "server-side-fallback-2026-07-01")?;
    }
    Ok(http)
}

fn payload(provider: &Provider, request: &LlmRequest<'_>) -> Value {
    let own = provider.id == "anthropic";
    let limit = request.model.max_output.unwrap_or(MAX_TOKENS).min(MAX_TOKENS);
    let max_tokens = request.max_tokens.unwrap_or(limit);

    let mut system = json!({"type": "text", "text": request.system});
    if provider.cache_control {
        system["cache_control"] = json!({"type": "ephemeral"});
    }
    let mut body = json!({
        "model": request.model.id,
        "max_tokens": max_tokens,
        "stream": true,
        "system": [system],
        "messages": request.messages.iter().filter_map(|message| map_message(provider, message)).collect::<Vec<_>>(),
    });
    if provider.cache_control {
        // Caches the growing conversation; the marker above keeps the shared part.
        body["cache_control"] = json!({"type": "ephemeral"});
    }
    if own && request.model.refusal_fallback {
        body["fallbacks"] = json!("default");
    }
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                let mut entry = json!({
                    "name": tool.name, "description": tool.description, "input_schema": tool.parameters,
                });
                if own {
                    entry["eager_input_streaming"] = json!(true);
                }
                entry
            })
            .collect();
        body["tool_choice"] = json!({"type": "auto"});
    }
    if request.model.reasoning {
        let effort = request.model.supported_effort(request.effort);
        match request.model.reasoning_style.unwrap_or(provider.reasoning) {
            // Current Claude models always think; low effort is the least.
            ReasoningStyle::Adaptive => {
                body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
                body["output_config"] = json!({"effort": effort.max(Effort::Low).as_str()});
            }
            ReasoningStyle::Budget if effort != Effort::Off => {
                let budget = match effort {
                    Effort::Off | Effort::Low => 4_000,
                    Effort::Medium => 10_000,
                    Effort::High => 20_000,
                    Effort::Xhigh | Effort::Max => 32_000,
                };
                // The budget has to stay below the output limit.
                let budget = budget.min(max_tokens / 2);
                if budget >= 1024 {
                    body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
                }
            }
            _ => {}
        }
    }
    body
}

fn map_message(provider: &Provider, message: &Message) -> Option<Value> {
    let user = |content: Value| Some(json!({"role": "user", "content": content}));
    match message {
        Message::User { text } => user(json!([{"type": "text", "text": text}])),
        Message::Notice { text } => user(json!([{"type": "text", "text": Message::notice_text(text)}])),
        Message::ToolResults { results } => user(
            results
                .iter()
                .map(|result| {
                    let mut block =
                        json!({"type": "tool_result", "tool_use_id": result.call_id, "content": result.output});
                    if result.is_error {
                        block["is_error"] = json!(true);
                    }
                    block
                })
                .collect(),
        ),
        Message::Assistant(message) => {
            let content = native(provider, message).cloned().unwrap_or_else(|| plain_content(message));
            // An assistant message without content is rejected.
            let empty = content.as_array().is_none_or(Vec::is_empty);
            (!empty).then(|| json!({"role": "assistant", "content": content}))
        }
    }
}

fn plain_content(message: &AssistantMessage) -> Value {
    let text = (!message.text.trim().is_empty()).then(|| json!({"type": "text", "text": message.text}));
    let calls = message
        .tool_calls
        .iter()
        .map(|call| json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments}));
    text.into_iter().chain(calls).collect()
}

/// Rebuilds the content blocks exactly as sent, because the next request has to
/// contain them unchanged.
#[derive(Default)]
pub(super) struct AnthropicDecoder {
    format: String,
    blocks: BTreeMap<u64, Block>,
    usage: Usage,
    stop_reason: Option<String>,
    refusal: Option<String>,
    complete: bool,
}

struct Block {
    value: Value,
    arguments: String,
}

impl Decoder for AnthropicDecoder {
    fn event(&mut self, event: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Result<bool, LlmError> {
        match event["type"].as_str().unwrap_or_default() {
            "error" => return Err(LlmError::from_stream(event)),
            "message_start" => self.count(&event["message"]["usage"]),
            "content_block_start" => {
                let value = event["content_block"].clone();
                match value["type"].as_str() {
                    Some("tool_use") => {
                        on_delta(Delta::ToolCall { name: value["name"].as_str().unwrap_or_default().to_owned() });
                    }
                    Some("text") => report(&value["text"], Delta::Text, on_delta),
                    Some("thinking") => report(&value["thinking"], Delta::Reasoning, on_delta),
                    _ => {}
                }
                self.blocks.insert(event["index"].as_u64().unwrap_or(0), Block { value, arguments: String::new() });
            }
            "content_block_delta" => {
                let index = event["index"].as_u64().unwrap_or(0);
                let Some(block) = self.blocks.get_mut(&index) else {
                    return Err(LlmError::BadResponse("content for a block that was never started".to_owned()));
                };
                let delta = &event["delta"];
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        append(&mut block.value, "text", &delta["text"]);
                        report(&delta["text"], Delta::Text, on_delta);
                    }
                    "thinking_delta" => {
                        append(&mut block.value, "thinking", &delta["thinking"]);
                        report(&delta["thinking"], Delta::Reasoning, on_delta);
                    }
                    "signature_delta" => append(&mut block.value, "signature", &delta["signature"]),
                    "input_json_delta" => block.arguments.push_str(delta["partial_json"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            "message_delta" => {
                self.count(&event["usage"]);
                let delta = &event["delta"];
                if let Some(reason) = delta["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_owned());
                }
                let details = &delta["stop_details"];
                self.refusal = [&details["explanation"], &details["category"]]
                    .iter()
                    .find_map(|value| value.as_str())
                    .map(str::to_owned);
            }
            "message_stop" => {
                self.complete = true;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn finish(self: Box<Self>) -> Result<Completion, LlmError> {
        if !self.complete && self.stop_reason.is_none() {
            return Err(LlmError::Network("the response ended before it was complete".to_owned()));
        }
        let mut message = AssistantMessage::default();
        let mut content = Vec::new();
        for Block { mut value, arguments } in self.blocks.into_values() {
            match value["type"].as_str().unwrap_or_default() {
                "text" => {
                    let text = value["text"].as_str().unwrap_or_default();
                    // Empty text blocks are rejected when they are sent back.
                    if text.is_empty() {
                        continue;
                    }
                    message.text.push_str(text);
                }
                "thinking" => message.reasoning.push_str(value["thinking"].as_str().unwrap_or_default()),
                "tool_use" => {
                    if !arguments.is_empty() {
                        value["input"] = ToolCall::parse_arguments(&arguments);
                    }
                    message.tool_calls.push(ToolCall {
                        id: value["id"].as_str().unwrap_or_default().to_owned(),
                        name: value["name"].as_str().unwrap_or_default().to_owned(),
                        arguments: value["input"].clone(),
                    });
                }
                _ => {}
            }
            content.push(value);
        }
        message.native = Some(NativeContent { format: self.format, content: Value::Array(content) });
        let stop = match self.stop_reason.as_deref() {
            Some("max_tokens" | "model_context_window_exceeded") => StopReason::MaxTokens,
            Some("refusal") => StopReason::Refused { reason: self.refusal },
            _ => StopReason::Finished,
        };
        Ok(Completion { message, usage: self.usage, stop })
    }
}

impl AnthropicDecoder {
    pub fn new(provider: &Provider) -> Self {
        Self { format: native_format(provider), ..Default::default() }
    }

    /// Counts are cumulative: a later event replaces the earlier numbers.
    fn count(&mut self, usage: &Value) {
        let read = |key: &str| usage[key].as_u64();
        let previous_fresh = self.usage.input - self.usage.cache_read - self.usage.cache_write;
        let fresh = read("input_tokens").unwrap_or(previous_fresh);
        self.usage.cache_read = read("cache_read_input_tokens").unwrap_or(self.usage.cache_read);
        self.usage.cache_write = read("cache_creation_input_tokens").unwrap_or(self.usage.cache_write);
        self.usage.input = fresh + self.usage.cache_read + self.usage.cache_write;
        self.usage.output = read("output_tokens").unwrap_or(self.usage.output);
    }
}

fn append(block: &mut Value, key: &str, text: &Value) {
    let Some(text) = text.as_str() else { return };
    match &mut block[key] {
        Value::String(existing) => existing.push_str(text),
        slot => *slot = json!(text),
    }
}

fn report(text: &Value, delta: fn(String) -> Delta, on_delta: &mut (dyn FnMut(Delta) + Send)) {
    if let Some(text) = text.as_str().filter(|text| !text.is_empty()) {
        on_delta(delta(text.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, ToolResult, ToolSpec};

    fn decode(events: &[Value]) -> Result<Completion, LlmError> {
        let catalog = Catalog::bundled();
        let mut decoder = Box::new(AnthropicDecoder::new(catalog.provider("anthropic").unwrap()));
        for event in events {
            if decoder.event(event, &mut |_| {})? {
                break;
            }
        }
        decoder.finish()
    }

    fn turn() -> Vec<Value> {
        vec![
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 5, "cache_read_input_tokens": 90, "cache_creation_input_tokens": 5, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "plan"}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIG"}}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Reading"}}),
            json!({"type": "ping"}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "t1", "name": "file_read", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\":"}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "\"a\"}"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 40}}),
            json!({"type": "message_stop"}),
        ]
    }

    #[test]
    fn keeps_signed_blocks_for_the_next_request() {
        let completion = decode(&turn()).unwrap();
        assert_eq!(completion.message.text, "Reading");
        assert_eq!(completion.message.tool_calls[0].arguments, json!({"path": "a"}));
        assert_eq!(completion.usage, Usage { input: 100, output: 40, cache_read: 90, cache_write: 5, reasoning: 0 });

        let catalog = Catalog::bundled();
        let message = Message::Assistant(completion.message);
        let replayed = map_message(catalog.provider("anthropic").unwrap(), &message).unwrap();
        assert_eq!(replayed["content"][0], json!({"type": "thinking", "thinking": "plan", "signature": "SIG"}));
        assert_eq!(replayed["content"][2]["input"], json!({"path": "a"}));
        let elsewhere = map_message(catalog.provider("minimax").unwrap(), &message).unwrap();
        assert_eq!(elsewhere["content"].as_array().unwrap().len(), 2, "no signature of another service");
    }

    #[test]
    fn interrupted_streams_and_errors_can_be_retried() {
        let mut events = turn();
        events.truncate(9);
        assert!(decode(&events).unwrap_err().is_transient());
        events.push(json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}));
        assert!(matches!(decode(&events), Err(LlmError::Unavailable { .. })));
    }

    #[test]
    fn reports_refusals() {
        let completion = decode(&[
            json!({"type": "message_delta", "delta": {"stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber", "explanation": null}}}),
            json!({"type": "message_stop"}),
        ])
        .unwrap();
        assert_eq!(completion.stop, StopReason::Refused { reason: Some("cyber".into()) });
    }

    #[test]
    fn payload_uses_adaptive_thinking_and_caching() {
        let catalog = Catalog::bundled();
        let messages = [
            Message::user("hi"),
            Message::Assistant(AssistantMessage::default()),
            Message::ToolResults {
                results: vec![ToolResult {
                    call_id: "t1".into(),
                    name: "x".into(),
                    output: "no".into(),
                    is_error: true,
                }],
            },
        ];
        let tools = [ToolSpec { name: "x".into(), description: "d".into(), parameters: json!({"type": "object"}) }];
        let build = |provider: &str, model: &str, effort| {
            let provider = catalog.provider(provider).unwrap();
            let model = provider.model(model);
            payload(
                provider,
                &LlmRequest {
                    model: &model,
                    system: "sys",
                    messages: &messages,
                    tools: &tools,
                    effort,
                    max_tokens: None,
                    temperature: Some(0.5),
                },
            )
        };
        let claude = build("anthropic", "claude-opus-5-5", Effort::Off);
        assert_eq!(claude["thinking"]["type"], "adaptive");
        assert_eq!(claude["output_config"]["effort"], "low");
        assert_eq!(claude["max_tokens"], 64_000);
        assert_eq!(claude["fallbacks"], "default");
        assert!(claude.get("temperature").is_none());
        assert_eq!(claude["messages"].as_array().unwrap().len(), 2, "the empty assistant message is left out");
        assert_eq!(claude["messages"][1]["content"][0]["is_error"], true);

        let old = build("anthropic", "claude-haiku-4-5", Effort::High);
        assert_eq!(old["thinking"], json!({"type": "enabled", "budget_tokens": 20_000}));

        let minimax = build("minimax", "MiniMax-M3", Effort::High);
        assert!(minimax.get("thinking").is_none() && minimax.get("cache_control").is_none());
        assert!(minimax["tools"][0].get("eager_input_streaming").is_none());
    }
}
