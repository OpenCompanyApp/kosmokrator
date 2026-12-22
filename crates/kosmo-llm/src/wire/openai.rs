//! Chat Completions, as spoken by OpenAI and most other providers.

use kosmo_net::Request;
use serde_json::{Value, json};

use super::{Decoder, endpoint, native, native_format, non_empty, null};
use crate::{
    AssistantMessage, Completion, Delta, Effort, LlmError, LlmRequest, Message, NativeContent, Provider,
    ReasoningStyle, StopReason, ToolCall, Usage,
};

pub(super) fn request(provider: &Provider, key: &str, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    let mut http = Request::post_json(endpoint(provider, "chat/completions"), &payload(provider, request));
    if !key.is_empty() {
        http = http.secret_header("authorization", &format!("Bearer {key}"))?;
    }
    Ok(http.header("accept", "text/event-stream")?)
}

fn payload(provider: &Provider, request: &LlmRequest<'_>) -> Value {
    let mut messages = vec![json!({"role": "system", "content": request.system})];
    messages.extend(request.messages.iter().flat_map(|message| map_message(provider, message)));

    // OpenRouter passes these markers on to Claude; other routes ignore them.
    if provider.cache_control && request.model.id.starts_with("anthropic/") {
        mark_cacheable(&mut messages[0]);
        if messages.len() > 1
            && let Some(last) = messages.last_mut()
        {
            mark_cacheable(last);
        }
    }

    let mut body = json!({"model": request.model.id, "messages": messages, "stream": true});
    if provider.stream_usage {
        body["stream_options"] = json!({"include_usage": true});
    }
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                json!({"type": "function", "function": {
                    "name": tool.name, "description": tool.description, "parameters": tool.parameters,
                }})
            })
            .collect();
        body["tool_choice"] = json!("auto");
    }
    if let Some(limit) = request.max_tokens {
        body[&provider.max_tokens_field] = json!(limit);
    }
    if let Some(temperature) = request.temperature.filter(|_| provider.temperature && !request.model.reasoning) {
        body["temperature"] = json!(temperature);
    }
    if request.model.reasoning {
        let effort = request.model.supported_effort(request.effort);
        match request.model.reasoning_style.unwrap_or(provider.reasoning) {
            ReasoningStyle::Effort if effort != Effort::Off => {
                body["reasoning_effort"] = json!(match effort {
                    Effort::Low | Effort::Medium => effort.as_str(),
                    _ => "high",
                });
            }
            ReasoningStyle::Glm if effort == Effort::Off => body["thinking"] = json!({"type": "disabled"}),
            ReasoningStyle::Glm => {
                let level = if effort >= Effort::Xhigh { "max" } else { "high" };
                body["thinking"] = json!({"type": "enabled", "reasoning_effort": level});
            }
            _ => {}
        }
    }
    body
}

fn map_message(provider: &Provider, message: &Message) -> Vec<Value> {
    match message {
        Message::User { text } => vec![json!({"role": "user", "content": text})],
        Message::Notice { text } => vec![json!({"role": "user", "content": Message::notice_text(text)})],
        Message::Assistant(message) => {
            let mut entry = json!({"role": "assistant", "content": message.text});
            if provider.echo_reasoning && !message.reasoning.is_empty() {
                entry["reasoning_content"] = json!(message.reasoning);
            }
            if let Some(details) = native(provider, message) {
                entry["reasoning_details"] = details.clone();
            }
            if !message.tool_calls.is_empty() {
                entry["tool_calls"] = message
                    .tool_calls
                    .iter()
                    .map(|call| {
                        json!({"id": call.id, "type": "function", "function": {
                            "name": call.name, "arguments": call.arguments.to_string(),
                        }})
                    })
                    .collect();
            }
            vec![entry]
        }
        Message::ToolResults { results } => results
            .iter()
            .map(|result| json!({"role": "tool", "tool_call_id": result.call_id, "content": result.output}))
            .collect(),
    }
}

fn mark_cacheable(message: &mut Value) {
    if let Some(text) = message["content"].as_str().filter(|text| !text.is_empty()) {
        message["content"] = json!([{"type": "text", "text": text, "cache_control": {"type": "ephemeral"}}]);
    }
}

#[derive(Default)]
pub(super) struct OpenAiDecoder {
    format: String,
    text: String,
    reasoning: String,
    /// Signed reasoning as OpenRouter passes it on.
    details: Vec<Value>,
    calls: Vec<PartialCall>,
    usage: Usage,
    finish_reason: Option<String>,
}

#[derive(Default)]
struct PartialCall {
    index: u64,
    id: String,
    name: String,
    arguments: String,
}

impl Decoder for OpenAiDecoder {
    fn event(&mut self, event: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Result<bool, LlmError> {
        if event["error"].is_object() || event["error"].is_string() {
            return Err(LlmError::from_stream(event));
        }
        let choice = &event["choices"][0];
        for usage in [&event["usage"], &choice["usage"]] {
            if usage.is_object() {
                self.usage = usage_from(usage);
            }
        }

        let delta = &choice["delta"];
        if let Some(text) = ["reasoning_content", "reasoning"].iter().find_map(|key| non_empty(&delta[key])) {
            self.reasoning.push_str(text);
            on_delta(Delta::Reasoning(text.to_owned()));
        }
        if let Some(text) = non_empty(&delta["content"]) {
            self.text.push_str(text);
            on_delta(Delta::Text(text.to_owned()));
        }
        for part in delta["reasoning_details"].as_array().into_iter().flatten() {
            self.detail(part);
        }
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            self.tool_call(part, on_delta);
        }
        if let Some(reason) = non_empty(&choice["finish_reason"]).filter(|reason| *reason != "null") {
            self.finish_reason = Some(reason.to_owned());
        }
        // The usage follows in its own event, so only `[DONE]` or the end of the
        // body ends the response.
        Ok(false)
    }

    fn finish(self: Box<Self>) -> Result<Completion, LlmError> {
        let this = *self;
        let reason = this.finish_reason.as_deref();
        if reason.is_none() && this.calls.is_empty() && this.text.is_empty() {
            return Err(LlmError::Network("the response ended before it was complete".to_owned()));
        }
        // Without a finish reason the last call may be half a call.
        if reason.is_none() && !this.calls.is_empty() {
            return Err(LlmError::Network("the response ended in the middle of a tool call".to_owned()));
        }
        let stop = match reason {
            Some("length") => StopReason::MaxTokens,
            Some("content_filter" | "sensitive") => StopReason::Refused { reason: None },
            _ => StopReason::Finished,
        };
        let tool_calls = this
            .calls
            .into_iter()
            .enumerate()
            .map(|(position, call)| {
                let id = if call.id.is_empty() { format!("call_{position}") } else { call.id };
                ToolCall::from_raw(id, call.name, &call.arguments)
            })
            .collect();
        let native = (!this.details.is_empty())
            .then(|| NativeContent { format: this.format, content: Value::Array(this.details) });
        Ok(Completion {
            message: AssistantMessage { text: this.text, reasoning: this.reasoning, tool_calls, native },
            usage: this.usage,
            stop,
        })
    }
}

impl OpenAiDecoder {
    pub fn new(provider: &Provider) -> Self {
        Self { format: native_format(provider), ..Default::default() }
    }

    /// Joins the pieces of one entry, which share its index.
    fn detail(&mut self, part: &Value) {
        let known = self
            .details
            .iter_mut()
            .rfind(|known| known["index"].is_u64() && known["index"] == part["index"] && known["type"] == part["type"]);
        let Some(known) = known else {
            self.details.push(part.clone());
            return;
        };
        for (key, value) in part.as_object().into_iter().flatten() {
            match (&mut known[key], value) {
                (Value::String(text), Value::String(more)) if matches!(&**key, "text" | "summary" | "data") => {
                    text.push_str(more);
                }
                (_, Value::Null) => {}
                (slot, value) => *slot = value.clone(),
            }
        }
    }

    fn tool_call(&mut self, part: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) {
        let id = non_empty(&part["id"]);
        // Some servers send no index, or 0 for every call: a new id is a new call.
        let index = part["index"].as_u64();
        let known = self.calls.iter().rposition(|call| match (index, id) {
            (_, Some(id)) if !call.id.is_empty() => call.id == id,
            (Some(index), _) => call.index == index,
            (None, _) => true,
        });
        let position = known.unwrap_or_else(|| {
            self.calls.push(PartialCall { index: index.unwrap_or(self.calls.len() as u64), ..Default::default() });
            self.calls.len() - 1
        });
        let call = &mut self.calls[position];
        if let Some(id) = id {
            call.id = id.to_owned();
        }
        let function = &part["function"];
        if let Some(name) = non_empty(&function["name"])
            && call.name.is_empty()
        {
            call.name = name.to_owned();
            on_delta(Delta::ToolCall { name: name.to_owned() });
        }
        match &function["arguments"] {
            Value::String(text) => call.arguments.push_str(text),
            // Ollama and some proxies send the finished object instead of text.
            object @ Value::Object(_) => call.arguments = object.to_string(),
            _ => {}
        }
    }
}

fn usage_from(usage: &Value) -> Usage {
    let first = |paths: &[&[&str]]| {
        paths
            .iter()
            .find_map(|path| path.iter().fold(usage, |value, key| value.get(key).unwrap_or(null())).as_u64())
            .unwrap_or(0)
    };
    Usage {
        input: first(&[&["prompt_tokens"], &["input_tokens"]]),
        output: first(&[&["completion_tokens"], &["output_tokens"]]),
        cache_read: first(&[
            &["prompt_tokens_details", "cached_tokens"],
            &["input_tokens_details", "cached_tokens"],
            &["prompt_cache_hit_tokens"],
            &["cached_tokens"],
        ]),
        cache_write: first(&[&["prompt_tokens_details", "cache_write_tokens"], &["cache_creation_input_tokens"]]),
        reasoning: first(&[
            &["completion_tokens_details", "reasoning_tokens"],
            &["output_tokens_details", "reasoning_tokens"],
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, ToolResult, ToolSpec};

    fn decode(events: &[Value]) -> (Result<Completion, LlmError>, Vec<Delta>) {
        let mut decoder = Box::new(OpenAiDecoder::default());
        let mut deltas = Vec::new();
        for event in events {
            if let Err(error) = decoder.event(event, &mut |delta| deltas.push(delta)) {
                return (Err(error), deltas);
            }
        }
        (decoder.finish(), deltas)
    }

    fn chunk(delta: Value, finish: Option<&str>) -> Value {
        json!({"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
    }

    #[test]
    fn collects_text_reasoning_calls_and_late_usage() {
        let (completion, deltas) = decode(&[
            chunk(json!({"role": "assistant", "content": "", "reasoning_content": "hm"}), None),
            chunk(json!({"content": "Look"}), None),
            chunk(
                json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "bash", "arguments": "{\"comm"}}]}),
                None,
            ),
            chunk(json!({"tool_calls": [{"index": 0, "function": {"arguments": "and\":\"ls\"}"}}]}), None),
            chunk(
                json!({"tool_calls": [{"index": 1, "id": "b", "function": {"name": "grep", "arguments": "{}"}}]}),
                None,
            ),
            chunk(json!({}), Some("tool_calls")),
            json!({"choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 80}}}),
        ]);
        let completion = completion.unwrap();
        assert_eq!(completion.message.text, "Look");
        assert_eq!(completion.message.reasoning, "hm");
        assert_eq!(
            completion.message.tool_calls[0],
            ToolCall { id: "a".into(), name: "bash".into(), arguments: json!({"command": "ls"}) }
        );
        assert_eq!(completion.message.tool_calls[1].name, "grep");
        assert_eq!(completion.stop, StopReason::Finished);
        assert_eq!(completion.usage, Usage { input: 100, output: 7, cache_read: 80, ..Default::default() });
        assert_eq!(
            deltas,
            [
                Delta::Reasoning("hm".into()),
                Delta::Text("Look".into()),
                Delta::ToolCall { name: "bash".into() },
                Delta::ToolCall { name: "grep".into() },
            ]
        );
    }

    #[test]
    fn passes_signed_reasoning_back() {
        let detail = |text: &str, signature: Value| json!({"reasoning_details": [{"type": "reasoning.text", "index": 0, "text": text, "signature": signature}]});
        let (completion, _) = decode(&[
            chunk(detail("a", Value::Null), None),
            chunk(detail("b", json!("SIG")), None),
            chunk(json!({"content": "x"}), Some("stop")),
        ]);
        let mut message = completion.unwrap().message;
        let native = message.native.as_mut().unwrap();
        assert_eq!(native.content[0]["text"], "ab");
        native.format = "openrouter".into();
        let catalog = Catalog::bundled();
        let sent = map_message(catalog.provider("openrouter").unwrap(), &Message::Assistant(message));
        assert_eq!(sent[0]["reasoning_details"][0]["signature"], "SIG");
    }

    #[test]
    fn separates_calls_that_share_an_index() {
        let call = |id: &str, args: &str| json!({"tool_calls": [{"index": 0, "id": id, "function": {"name": "t", "arguments": args}}]});
        let (completion, _) =
            decode(&[chunk(call("a", "{\"n\":1}"), None), chunk(call("b", "{\"n\":2}"), Some("stop"))]);
        let calls = completion.unwrap().message.tool_calls;
        assert_eq!(calls.iter().map(|call| call.arguments["n"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn a_cut_off_response_is_an_error_that_can_be_retried() {
        assert!(decode(&[]).0.unwrap_err().is_transient());
        let half = json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "t", "arguments": "{"}}]});
        assert!(decode(&[chunk(half, None)]).0.unwrap_err().is_transient());
        assert!(decode(&[json!({"error": {"code": 502, "message": "upstream"}})]).0.unwrap_err().is_transient());
        assert_eq!(decode(&[chunk(json!({"content": "x"}), Some("length"))]).0.unwrap().stop, StopReason::MaxTokens);
    }

    #[test]
    fn payload_follows_provider_quirks() {
        let catalog = Catalog::bundled();
        let messages = [
            Message::user("hi"),
            Message::Assistant(AssistantMessage {
                reasoning: "why".into(),
                tool_calls: vec![ToolCall::from_raw("a", "bash", "{\"command\":\"ls\"}")],
                ..Default::default()
            }),
            Message::ToolResults {
                results: vec![ToolResult {
                    call_id: "a".into(),
                    name: "bash".into(),
                    output: "ok".into(),
                    is_error: false,
                }],
            },
            Message::notice("done"),
        ];
        let tools =
            [ToolSpec { name: "bash".into(), description: "run".into(), parameters: json!({"type": "object"}) }];
        let build = |provider: &str, model: &str| {
            let provider = catalog.provider(provider).unwrap();
            let model = provider.model(model);
            payload(
                provider,
                &LlmRequest {
                    model: &model,
                    system: "sys",
                    messages: &messages,
                    tools: &tools,
                    effort: Effort::Max,
                    max_tokens: Some(9),
                    temperature: Some(0.0),
                },
            )
        };

        let glm = build("z", "glm-5.2");
        assert_eq!(glm["thinking"], json!({"type": "enabled", "reasoning_effort": "max"}));
        assert_eq!(glm["max_tokens"], 9);
        assert!(glm.get("temperature").is_none());
        assert_eq!(glm["messages"][2]["reasoning_content"], "why");
        assert_eq!(glm["messages"][2]["tool_calls"][0]["function"]["arguments"], "{\"command\":\"ls\"}");
        assert_eq!(glm["messages"][3], json!({"role": "tool", "tool_call_id": "a", "content": "ok"}));
        assert!(glm["messages"][4]["content"].as_str().unwrap().contains("done"));

        let grok = build("xai", "grok-new");
        assert_eq!(grok["reasoning_effort"], "high");
        assert!(grok["messages"][2].get("reasoning_content").is_none());

        let ollama = build("ollama", "qwen");
        assert!(ollama.get("stream_options").is_none());

        let claude = build("openrouter", "anthropic/claude-opus-5.5");
        assert_eq!(claude["messages"][0]["content"][0]["cache_control"]["type"], "ephemeral");
        assert!(build("openrouter", "z-ai/glm-5.2")["messages"][0]["content"].is_string());
    }
}
