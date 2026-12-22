//! The Responses API, as spoken by OpenAI.

use kosmo_net::Request;
use serde_json::{Value, json};

use super::{Decoder, endpoint, native, native_format, non_empty};
use crate::{
    AssistantMessage, Completion, Delta, Effort, LlmError, LlmRequest, Message, NativeContent, Pass, Provider,
    StopReason, ToolCall, Usage,
};

pub(super) fn request(provider: &Provider, key: &str, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    let mut http = Request::post_json(endpoint(provider, "responses"), &payload(provider, request));
    if !key.is_empty() {
        http = http.secret_header("authorization", &format!("Bearer {key}"))?;
    }
    Ok(http.header("accept", "text/event-stream")?)
}

/// The same for a ChatGPT subscription, which sets its own limits.
pub(super) fn codex_request(provider: &Provider, pass: &Pass, request: &LlmRequest<'_>) -> Result<Request, LlmError> {
    let request = LlmRequest { max_tokens: None, temperature: None, ..request.clone() };
    let mut http = self::request(provider, &pass.token, &request)?.header("originator", "kosmokrator")?;
    if let Some(account) = &pass.account {
        http = http.header("chatgpt-account-id", account)?;
    }
    Ok(http)
}

fn payload(provider: &Provider, request: &LlmRequest<'_>) -> Value {
    let mut body = json!({
        "model": request.model.id,
        "instructions": request.system,
        "input": request.messages.iter().flat_map(|message| map_message(provider, message)).collect::<Vec<_>>(),
        "stream": true,
        // The conversation stays here; reasoning travels along encrypted.
        "store": false,
        "include": ["reasoning.encrypted_content"],
    });
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function", "name": tool.name, "description": tool.description,
                    "parameters": tool.parameters, "strict": false,
                })
            })
            .collect();
        body["tool_choice"] = json!("auto");
        body["parallel_tool_calls"] = json!(true);
    }
    if let Some(limit) = request.max_tokens {
        body["max_output_tokens"] = json!(limit);
    }
    if request.model.reasoning {
        // No current model can be told not to think at all.
        let effort = request.model.supported_effort(request.effort).max(Effort::Low);
        body["reasoning"] = json!({"effort": effort.as_str(), "summary": "auto"});
    } else if let Some(temperature) = request.temperature.filter(|_| provider.temperature) {
        body["temperature"] = json!(temperature);
    }
    body
}

fn map_message(provider: &Provider, message: &Message) -> Vec<Value> {
    let input = |role: &str, text: &str| {
        vec![json!({"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]})]
    };
    match message {
        Message::User { text } => input("user", text),
        Message::Notice { text } => input("developer", &Message::notice_text(text)),
        Message::ToolResults { results } => results
            .iter()
            .map(|result| json!({"type": "function_call_output", "call_id": result.call_id, "output": result.output}))
            .collect(),
        Message::Assistant(message) => {
            if let Some(Value::Array(items)) = native(provider, message) {
                return items.clone();
            }
            let text = (!message.text.is_empty()).then(|| {
                json!({
                    "type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": message.text}],
                })
            });
            let calls = message.tool_calls.iter().map(|call| {
                json!({
                    "type": "function_call", "call_id": call.id, "name": call.name,
                    "arguments": call.arguments.to_string(),
                })
            });
            text.into_iter().chain(calls).collect()
        }
    }
}

pub(super) struct ResponsesDecoder {
    format: String,
    items: Vec<Value>,
    /// Whether a summary was already shown, to separate the next one.
    summarized: bool,
    usage: Usage,
    stop: Option<StopReason>,
}

impl ResponsesDecoder {
    pub fn new(provider: &Provider) -> Self {
        Self {
            format: native_format(provider),
            items: Vec::new(),
            summarized: false,
            usage: Usage::default(),
            stop: None,
        }
    }

    fn close(&mut self, response: &Value) {
        let usage = &response["usage"];
        let read = |value: &Value| value.as_u64().unwrap_or(0);
        self.usage = Usage {
            input: read(&usage["input_tokens"]),
            output: read(&usage["output_tokens"]),
            cache_read: read(&usage["input_tokens_details"]["cached_tokens"]),
            cache_write: read(&usage["input_tokens_details"]["cache_write_tokens"]),
            reasoning: read(&usage["output_tokens_details"]["reasoning_tokens"]),
        };
        self.stop = Some(match response["incomplete_details"]["reason"].as_str() {
            Some("content_filter") => StopReason::Refused { reason: None },
            Some(_) => StopReason::MaxTokens,
            None => StopReason::Finished,
        });
    }
}

impl Decoder for ResponsesDecoder {
    fn event(&mut self, event: &Value, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Result<bool, LlmError> {
        match event["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = non_empty(&event["delta"]) {
                    on_delta(Delta::Text(text.to_owned()));
                }
            }
            "response.reasoning_summary_part.added" => {
                if self.summarized {
                    on_delta(Delta::Reasoning("\n\n".to_owned()));
                }
                self.summarized = true;
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(text) = non_empty(&event["delta"]) {
                    on_delta(Delta::Reasoning(text.to_owned()));
                }
            }
            "response.output_item.added" if event["item"]["type"] == "function_call" => {
                let name = event["item"]["name"].as_str().unwrap_or_default().to_owned();
                on_delta(Delta::ToolCall { name });
            }
            "response.output_item.done" => {
                let mut item = event["item"].clone();
                if let Some(fields) = item.as_object_mut() {
                    // Ids point to stored responses, which these are not.
                    fields.remove("id");
                    fields.remove("status");
                }
                self.items.push(item);
            }
            "response.completed" | "response.incomplete" => {
                self.close(&event["response"]);
                return Ok(true);
            }
            "response.failed" => return Err(LlmError::from_stream(&event["response"])),
            "error" if event["error"].is_object() => return Err(LlmError::from_stream(event)),
            "error" => return Err(LlmError::from_stream(&json!({"error": event}))),
            _ => {}
        }
        Ok(false)
    }

    fn finish(self: Box<Self>) -> Result<Completion, LlmError> {
        let Some(mut stop) = self.stop else {
            return Err(LlmError::Network("the response ended before it was complete".to_owned()));
        };
        let mut message = AssistantMessage::default();
        for item in &self.items {
            match item["type"].as_str().unwrap_or_default() {
                "message" => {
                    for part in item["content"].as_array().into_iter().flatten() {
                        if let Some(text) = part["text"].as_str() {
                            join(&mut message.text, text);
                        } else if let Some(reason) = part["refusal"].as_str() {
                            stop = StopReason::Refused { reason: Some(reason.to_owned()) };
                        }
                    }
                }
                "reasoning" => {
                    for part in item["summary"].as_array().into_iter().flatten() {
                        join(&mut message.reasoning, part["text"].as_str().unwrap_or_default());
                    }
                }
                "function_call" => message.tool_calls.push(ToolCall::from_raw(
                    item["call_id"].as_str().unwrap_or_default(),
                    item["name"].as_str().unwrap_or_default(),
                    item["arguments"].as_str().unwrap_or_default(),
                )),
                _ => {}
            }
        }
        message.native = Some(NativeContent { format: self.format, content: Value::Array(self.items) });
        Ok(Completion { message, usage: self.usage, stop })
    }
}

/// A preamble and the answer arrive as separate messages.
fn join(text: &mut String, part: &str) {
    if !text.is_empty() && !part.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(part);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, ToolSpec};

    fn decode(events: &[Value]) -> (Result<Completion, LlmError>, Vec<Delta>) {
        let catalog = Catalog::bundled();
        let mut decoder = Box::new(ResponsesDecoder::new(catalog.provider("openai").unwrap()));
        let mut deltas = Vec::new();
        for event in events {
            match decoder.event(event, &mut |delta| deltas.push(delta)) {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) => return (Err(error), deltas),
            }
        }
        (decoder.finish(), deltas)
    }

    fn turn() -> Vec<Value> {
        vec![
            json!({"type": "response.created", "response": {}}),
            json!({"type": "response.reasoning_summary_part.added"}),
            json!({"type": "response.reasoning_summary_text.delta", "delta": "plan"}),
            json!({"type": "response.output_item.done", "item": {"type": "reasoning", "id": "rs", "summary": [{"type": "summary_text", "text": "plan"}], "encrypted_content": "ENC"}}),
            json!({"type": "response.output_text.delta", "delta": "Reading"}),
            json!({"type": "response.output_item.done", "item": {"type": "message", "id": "m", "status": "completed", "role": "assistant", "phase": "commentary", "content": [{"type": "output_text", "text": "Reading", "annotations": []}]}}),
            json!({"type": "response.output_item.added", "item": {"type": "function_call", "name": "file_read"}}),
            json!({"type": "response.output_item.done", "item": {"type": "function_call", "id": "fc", "call_id": "c1", "name": "file_read", "arguments": "{\"path\":\"a\"}"}}),
            json!({"type": "response.completed", "response": {"usage": {"input_tokens": 100, "input_tokens_details": {"cached_tokens": 80}, "output_tokens": 9, "output_tokens_details": {"reasoning_tokens": 4}}}}),
        ]
    }

    #[test]
    fn a_subscription_gets_no_limits_and_names_the_account() {
        let catalog = Catalog::bundled();
        let provider = catalog.provider("codex").unwrap();
        let request = LlmRequest {
            model: provider.default_model().unwrap(),
            system: "Help.",
            messages: &[],
            tools: &[],
            effort: Effort::Max,
            max_tokens: Some(5),
            temperature: Some(0.5),
        };
        let pass = Pass { token: "secret".to_owned(), account: Some("acc".to_owned()) };
        let http = codex_request(provider, &pass, &request).unwrap();
        assert_eq!(http.url, "https://chatgpt.com/backend-api/codex/responses");
        assert_eq!(http.headers["chatgpt-account-id"], "acc");
        assert_eq!(http.headers["originator"], "kosmokrator");
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert!(body.get("max_output_tokens").is_none() && body.get("temperature").is_none());
        assert_eq!((&body["instructions"], &body["store"]), (&json!("Help."), &json!(false)));
        assert!(!format!("{http:?}").contains("secret"));
    }

    #[test]
    fn items_come_back_unchanged() {
        let (completion, deltas) = decode(&turn());
        let completion = completion.unwrap();
        assert_eq!(completion.stop, StopReason::Finished);
        assert_eq!(completion.usage, Usage { input: 100, output: 9, cache_read: 80, cache_write: 0, reasoning: 4 });
        assert_eq!(
            deltas,
            [
                Delta::Reasoning("plan".into()),
                Delta::Text("Reading".into()),
                Delta::ToolCall { name: "file_read".into() }
            ]
        );
        assert_eq!(completion.message.tool_calls[0].arguments, json!({"path": "a"}));

        let catalog = Catalog::bundled();
        let message = Message::Assistant(completion.message);
        let items = map_message(catalog.provider("openai").unwrap(), &message);
        assert_eq!(items[0]["encrypted_content"], "ENC");
        assert!(items[0].get("id").is_none());
        assert_eq!(items[1]["phase"], "commentary");
        // Another provider can't read the reasoning.
        let elsewhere = map_message(catalog.provider("xai").unwrap(), &message);
        assert_eq!(elsewhere.len(), 2);
        assert_eq!(elsewhere[1]["call_id"], "c1");
    }

    #[test]
    fn failures_and_cut_off_answers() {
        let mut events = turn();
        events.pop();
        assert!(decode(&events).0.unwrap_err().is_transient());
        events.push(
            json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "max_output_tokens"}}}),
        );
        assert_eq!(decode(&events).0.unwrap().stop, StopReason::MaxTokens);
        let failed =
            json!({"type": "response.failed", "response": {"error": {"code": "server_error", "message": "oops"}}});
        assert!(decode(&[failed]).0.unwrap_err().is_transient());
        let error = json!({"type": "error", "code": "context_length_exceeded", "message": "too long"});
        assert!(matches!(decode(&[error]).0, Err(LlmError::ContextTooLong(_))));
    }

    #[test]
    fn payload_keeps_nothing_on_the_server() {
        let catalog = Catalog::bundled();
        let provider = catalog.provider("openai").unwrap();
        let tools = [ToolSpec { name: "x".into(), description: "d".into(), parameters: json!({"type": "object"}) }];
        let build = |model: &str, effort| {
            payload(
                provider,
                &LlmRequest {
                    model: &provider.model(model),
                    system: "sys",
                    messages: &[Message::user("hi"), Message::notice("done")],
                    tools: &tools,
                    effort,
                    max_tokens: Some(9),
                    temperature: Some(0.5),
                },
            )
        };
        let body = build("gpt-6.3-astra", Effort::Off);
        assert_eq!(body["store"], false);
        assert_eq!(body["reasoning"]["effort"], "low");
        assert_eq!(body["input"][1]["role"], "developer");
        assert_eq!(body["tools"][0]["name"], "x");
        assert_eq!(body["max_output_tokens"], 9);
        assert!(body.get("temperature").is_none());
        assert_eq!(build("gpt-6.3-astra", Effort::Max)["reasoning"]["effort"], "max");
        assert_eq!(build("gpt-5.5", Effort::Max)["reasoning"]["effort"], "xhigh");
    }
}
