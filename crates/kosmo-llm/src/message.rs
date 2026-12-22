use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One entry of a conversation as the model sees it.
///
/// Conversations only ever grow. Providers cache the unchanged beginning, and
/// current Claude models reject reasoning whose preceding history was edited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User {
        text: String,
    },
    /// Information from KosmoKrator itself, such as a finished background task.
    Notice {
        text: String,
    },
    Assistant(AssistantMessage),
    ToolResults {
        results: Vec<ToolResult>,
    },
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self::User { text: text.into() }
    }

    pub fn notice(text: impl Into<String>) -> Self {
        Self::Notice { text: text.into() }
    }

    /// Providers have no common role for application messages in the middle of a
    /// conversation, so these are sent as marked user text.
    pub(crate) fn notice_text(text: &str) -> String {
        format!("<kosmokrator-notice>\n{text}\n</kosmokrator-notice>")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// The provider's own form of this message, replayed unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeContent>,
}

/// Content that only means something to the API that produced it, such as signed
/// reasoning. Other APIs fall back to the plain fields of the message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeContent {
    pub format: String,
    pub content: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

impl ToolCall {
    const INVALID: &'static str = "INVALID_JSON";

    /// Parses arguments as the model wrote them. Text that is not a JSON object
    /// is kept under a marker key, so the call can be answered with an error.
    pub fn from_raw(id: impl Into<String>, name: impl Into<String>, raw: &str) -> Self {
        Self { id: id.into(), name: name.into(), arguments: Self::parse_arguments(raw) }
    }

    pub(crate) fn parse_arguments(raw: &str) -> Value {
        if raw.trim().is_empty() {
            return json!({});
        }
        let parsed = serde_json::from_str::<Value>(raw).ok().or_else(|| {
            // Some providers send raw control characters inside strings.
            let cleaned: String = raw.chars().filter(|c| !c.is_control() || "\n\r\t".contains(*c)).collect();
            serde_json::from_str(&cleaned).ok()
        });
        match parsed {
            Some(value @ Value::Object(_)) => value,
            Some(Value::Null) => json!({}),
            _ => json!({ Self::INVALID: raw }),
        }
    }

    /// The raw text when the model did not produce a JSON object.
    pub fn invalid_arguments(&self) -> Option<&str> {
        let object = self.arguments.as_object()?;
        if object.len() == 1 { object.get(Self::INVALID)?.as_str() } else { None }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub output: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive_control_characters_and_keep_invalid_text() {
        assert_eq!(ToolCall::from_raw("1", "t", "").arguments, json!({}));
        assert_eq!(ToolCall::from_raw("1", "t", "{\"a\":\"x\u{1}y\"}").arguments, json!({"a": "xy"}));
        let broken = ToolCall::from_raw("1", "t", "{\"a\": ");
        assert_eq!(broken.invalid_arguments(), Some("{\"a\": "));
        assert_eq!(ToolCall::from_raw("1", "t", "[1]").invalid_arguments(), Some("[1]"));
    }

    #[test]
    fn messages_round_trip_through_json() {
        let message = Message::Assistant(AssistantMessage {
            text: "hi".into(),
            tool_calls: vec![ToolCall::from_raw("1", "bash", "{\"command\":\"ls\"}")],
            native: Some(NativeContent { format: "anthropic".into(), content: json!([{"type": "text"}]) }),
            ..Default::default()
        });
        let json = serde_json::to_string(&message).unwrap();
        assert!(json.starts_with("{\"role\":\"assistant\""));
        assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), message);
    }
}
