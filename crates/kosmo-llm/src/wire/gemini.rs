//! Google's `generateContent`.

use kosmo_net::Request;
use serde_json::{Value, json};

use super::{Decoder, endpoint, native, native_format};
use crate::{
    AssistantMessage, Completion, Delta, Effort, LlmError, LlmRequest, Message, NativeContent, Provider,
    ReasoningStyle, StopReason, ToolCall, Usage,
};

/// Google's own marker for calls that another model made.
const NO_SIGNATURE: &str = "skip_thought_signature_validator";

pub(super) fn request(provider: &Provider, key: &str, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    let path = format!("models/{}:streamGenerateContent?alt=sse", request.model.id);
    Ok(Request::post_json(endpoint(provider, &path), &payload(provider, request))
        .secret_header("x-goog-api-key", key)?
        .header("accept", "text/event-stream")?)
}

fn payload(provider: &Provider, request: &LlmRequest<'_>) -> Value {
    let mut body = json!({
        "systemInstruction": {"parts": [{"text": request.system}]},
        "contents": contents(provider, request.messages),
    });
    if !request.tools.is_empty() {
        let functions: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name, "description": tool.description, "parametersJsonSchema": tool.parameters,
                })
            })
            .collect();
        body["tools"] = json!([{"functionDeclarations": functions}]);
    }
    let mut config = json!({});
    if let Some(limit) = request.max_tokens.or(request.model.max_output) {
        config["maxOutputTokens"] = json!(limit);
    }
    if request.model.reasoning {
        let effort = request.model.supported_effort(request.effort);
        config["thinkingConfig"] = match request.model.reasoning_style.unwrap_or(provider.reasoning) {
            // The 2.5 models.
            ReasoningStyle::Budget => json!({"includeThoughts": true, "thinkingBudget": match effort {
                Effort::Off => 0,
                Effort::Low => 2_048,
                Effort::Medium => 8_192,
                _ => 24_576,
            }}),
            _ => json!({"includeThoughts": true, "thinkingLevel": match effort {
                Effort::Off | Effort::Low => "low",
                Effort::Medium => "medium",
                Effort::High => "high",
                Effort::Xhigh | Effort::Max => "xhigh",
            }}),
        };
    } else if let Some(temperature) = request.temperature {
        config["temperature"] = json!(temperature);
    }
    body["generationConfig"] = config;
    body
}

fn contents(provider: &Provider, messages: &[Message]) -> Vec<Value> {
    let mut contents: Vec<Value> = Vec::new();
    for message in messages {
        let (role, parts) = match message {
            Message::User { text } => ("user", vec![json!({"text": text})]),
            Message::Notice { text } => ("user", vec![json!({"text": Message::notice_text(text)})]),
            Message::ToolResults { results } => (
                "user",
                results
                    .iter()
                    .map(|result| {
                        let key = if result.is_error { "error" } else { "output" };
                        json!({"functionResponse": {
                            "id": result.call_id, "name": result.name, "response": {key: result.output},
                        }})
                    })
                    .collect(),
            ),
            Message::Assistant(message) => {
                let parts = match native(provider, message) {
                    Some(Value::Array(parts)) => parts.clone(),
                    _ => plain_parts(message),
                };
                if parts.is_empty() {
                    continue;
                }
                ("model", parts)
            }
        };
        contents.push(json!({"role": role, "parts": parts}));
    }
    contents
}

fn plain_parts(message: &AssistantMessage) -> Vec<Value> {
    let text = (!message.text.is_empty()).then(|| json!({"text": message.text}));
    let calls = message.tool_calls.iter().enumerate().map(|(index, call)| {
        let mut part = json!({"functionCall": {"id": call.id, "name": call.name, "args": call.arguments}});
        if index == 0 {
            part["thoughtSignature"] = json!(NO_SIGNATURE);
        }
        part
    });
    text.into_iter().chain(calls).collect()
}

pub(super) struct GeminiDecoder {
    format: String,
    parts: Vec<Value>,
    calls: Vec<ToolCall>,
    usage: Usage,
    finish_reason: Option<String>,
    blocked: Option<String>,
}

impl GeminiDecoder {
    pub fn new(provider: &Provider) -> Self {
        Self {
            format: native_format(provider),
            parts: Vec::new(),
            calls: Vec::new(),
            usage: Usage::default(),
            finish_reason: None,
            blocked: None,
        }
    }

    fn part(&mut self, part: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) {
        if let Some(call) = part.get("functionCall") {
            let name = call["name"].as_str().unwrap_or_default().to_owned();
            on_delta(Delta::ToolCall { name: name.clone() });
            // Older models give their calls no id.
            let id = call["id"].as_str().map_or_else(|| format!("call_{}", self.calls.len()), str::to_owned);
            let arguments = if call["args"].is_object() { call["args"].clone() } else { json!({}) };
            self.calls.push(ToolCall { id, name, arguments });
        }
        let thought = part["thought"] == true;
        if let Some(text) = part["text"].as_str() {
            if !text.is_empty() {
                on_delta(if thought { Delta::Reasoning(text.to_owned()) } else { Delta::Text(text.to_owned()) });
            }
            // Pieces of the same text become one part; a signature ends it.
            if let Some(last) = self.parts.last_mut()
                && last["text"].is_string()
                && last.get("thoughtSignature").is_none()
                && (last["thought"] == true) == thought
            {
                let joined = format!("{}{text}", last["text"].as_str().unwrap_or_default());
                last["text"] = json!(joined);
                if let Some(signature) = part.get("thoughtSignature") {
                    last["thoughtSignature"] = signature.clone();
                }
                return;
            }
        }
        self.parts.push(part.clone());
    }
}

impl Decoder for GeminiDecoder {
    fn event(&mut self, event: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Result<bool, LlmError> {
        if event["error"].is_object() {
            return Err(LlmError::from_stream(event));
        }
        if let Some(reason) = event["promptFeedback"]["blockReason"].as_str() {
            self.blocked = Some(reason.to_owned());
        }
        let candidate = &event["candidates"][0];
        for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
            self.part(part, on_delta);
        }
        if let Some(reason) = candidate["finishReason"].as_str() {
            self.finish_reason = Some(reason.to_owned());
        }
        let usage = &event["usageMetadata"];
        if usage.is_object() {
            let read = |key: &str| usage[key].as_u64().unwrap_or(0);
            let reasoning = read("thoughtsTokenCount");
            self.usage = Usage {
                input: read("promptTokenCount") + read("toolUsePromptTokenCount"),
                output: read("candidatesTokenCount") + reasoning,
                cache_read: read("cachedContentTokenCount"),
                cache_write: 0,
                reasoning,
            };
        }
        // The usage can follow the finish reason, so the end of the body counts.
        Ok(false)
    }

    fn finish(self: Box<Self>) -> Result<Completion, LlmError> {
        let stop = match (self.blocked, self.finish_reason.as_deref()) {
            (Some(reason), _) => StopReason::Refused { reason: Some(reason.to_lowercase()) },
            (None, None) => {
                return Err(LlmError::Network("the response ended before it was complete".to_owned()));
            }
            (None, Some("MAX_TOKENS")) => StopReason::MaxTokens,
            // The model wrote a call that Google could not read; it can try again.
            (None, Some(reason @ ("MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "MALFORMED_RESPONSE"))) => {
                return Err(LlmError::Network(format!("the model's answer was unusable ({reason})")));
            }
            (
                None,
                Some(reason @ ("SAFETY" | "RECITATION" | "LANGUAGE" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII")),
            ) => StopReason::Refused { reason: Some(reason.to_lowercase().replace('_', " ")) },
            (None, Some(_)) => StopReason::Finished,
        };
        let collect = |thought: bool| {
            self.parts
                .iter()
                .filter(|part| (part["thought"] == true) == thought)
                .filter_map(|part| part["text"].as_str())
                .collect::<String>()
        };
        let mut parts = self.parts.clone();
        // Empty text only matters when it carries a signature.
        parts.retain(|part| part["text"] != "" || part.get("thoughtSignature").is_some());
        // Results refer to calls by id, also for models that gave none.
        let mut ids = self.calls.iter().map(|call| &call.id);
        for part in &mut parts {
            if part.get("functionCall").is_some() {
                part["functionCall"]["id"] = json!(ids.next());
            }
        }
        let message = AssistantMessage {
            text: collect(false),
            reasoning: collect(true),
            native: Some(NativeContent { format: self.format, content: Value::Array(parts) }),
            tool_calls: self.calls,
        };
        Ok(Completion { message, usage: self.usage, stop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, ToolResult, ToolSpec};

    fn decode(events: &[Value]) -> Result<Completion, LlmError> {
        let catalog = Catalog::bundled();
        let mut decoder = Box::new(GeminiDecoder::new(catalog.provider("gemini").unwrap()));
        for event in events {
            decoder.event(event, &mut |_| {})?;
        }
        decoder.finish()
    }

    fn chunk(parts: Value, finish: Option<&str>) -> Value {
        json!({"candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": finish}]})
    }

    #[test]
    fn signatures_stay_where_they_were() {
        let mut last = chunk(json!([{"text": "", "thoughtSignature": "S2"}]), Some("STOP"));
        last["usageMetadata"] = json!({"promptTokenCount": 100, "candidatesTokenCount": 10, "thoughtsTokenCount": 5, "cachedContentTokenCount": 60});
        let completion = decode(&[
            chunk(json!([{"text": "I think", "thought": true}]), None),
            chunk(json!([{"text": " so", "thought": true}, {"text": "Loo"}]), None),
            chunk(json!([{"text": "king"}]), None),
            chunk(
                json!([{"functionCall": {"name": "grep", "args": {"q": "a"}}, "thoughtSignature": "S1"}, {"functionCall": {"name": "glob", "args": {}}}]),
                None,
            ),
            last,
        ])
        .unwrap();
        assert_eq!(completion.message.reasoning, "I think so");
        assert_eq!(completion.message.text, "Looking");
        assert_eq!(completion.usage, Usage { input: 100, output: 15, cache_read: 60, cache_write: 0, reasoning: 5 });
        assert_eq!(completion.message.tool_calls[1].id, "call_1");

        let catalog = Catalog::bundled();
        let messages = [Message::Assistant(completion.message)];
        let parts = &contents(catalog.provider("gemini").unwrap(), &messages)[0]["parts"];
        assert_eq!(parts[1], json!({"text": "Looking"}));
        assert_eq!(parts[2]["thoughtSignature"], "S1");
        assert_eq!(parts[3]["functionCall"]["id"], "call_1");
        assert_eq!(parts[4], json!({"text": "", "thoughtSignature": "S2"}));
    }

    #[test]
    fn stops_and_failures() {
        assert!(decode(&[chunk(json!([{"text": "half"}]), None)]).unwrap_err().is_transient());
        assert!(decode(&[chunk(json!([]), Some("MALFORMED_FUNCTION_CALL"))]).unwrap_err().is_transient());
        assert_eq!(decode(&[chunk(json!([]), Some("MAX_TOKENS"))]).unwrap().stop, StopReason::MaxTokens);
        let blocked = json!({"promptFeedback": {"blockReason": "SAFETY"}});
        assert_eq!(decode(&[blocked]).unwrap().stop, StopReason::Refused { reason: Some("safety".into()) });
    }

    #[test]
    fn payload_follows_the_model() {
        let catalog = Catalog::bundled();
        let provider = catalog.provider("gemini").unwrap();
        let foreign = Message::Assistant(AssistantMessage {
            tool_calls: vec![ToolCall::from_raw("a", "x", "{}"), ToolCall::from_raw("b", "x", "{}")],
            ..Default::default()
        });
        let results = [("a", false), ("b", true)].map(|(id, is_error)| ToolResult {
            call_id: id.into(),
            name: "x".into(),
            output: "o".into(),
            is_error,
        });
        let messages = [Message::user("hi"), foreign, Message::ToolResults { results: results.into() }];
        let tools = [ToolSpec { name: "x".into(), description: "d".into(), parameters: json!({"type": "object"}) }];
        let build = |model: &str, effort| {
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
                    temperature: None,
                },
            )
        };
        let body = build("gemini-4-carbon", Effort::Max);
        assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingLevel"], "high");
        assert_eq!(body["contents"][1]["parts"][0]["thoughtSignature"], NO_SIGNATURE);
        assert!(body["contents"][1]["parts"][1].get("thoughtSignature").is_none());
        assert_eq!(body["contents"][2]["parts"][1]["functionResponse"]["response"], json!({"error": "o"}));
        let neon = build("gemini-4-neon", Effort::Max);
        assert_eq!(neon["generationConfig"]["thinkingConfig"]["thinkingLevel"], "xhigh");
        let old = build("gemini-2.5-pro", Effort::Medium);
        assert_eq!(old["generationConfig"]["thinkingConfig"]["thinkingBudget"], 8192);
    }
}
