use std::time::Duration;

use kosmo_net::NetError;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LlmError {
    #[error("{provider} needs an API key. Set {key_env}, or enter the key with /setup.")]
    MissingKey { provider: String, key_env: String },
    /// The user has to sign in, and how.
    #[error("{0}")]
    LoginNeeded(String),
    #[error("the provider rejected the API key: {0}")]
    Unauthorized(String),
    #[error("rate limited: {message}")]
    RateLimited { message: String, retry_after: Option<Duration> },
    #[error("the provider is overloaded or failing: {message}")]
    Unavailable { message: String, retry_after: Option<Duration> },
    #[error("network problem: {0}")]
    Network(String),
    #[error("the conversation is too long for this model: {0}")]
    ContextTooLong(String),
    #[error("the provider rejected the request: {0}")]
    Rejected(String),
    #[error("unexpected response from the provider: {0}")]
    BadResponse(String),
}

impl LlmError {
    /// Whether the same request can succeed when it is sent again.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::RateLimited { .. } | Self::Unavailable { .. } | Self::Network(_))
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited { retry_after, .. } | Self::Unavailable { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub(crate) fn from_response(status: u16, body: &str, retry_after: Option<Duration>) -> Self {
        let json = serde_json::from_str::<Value>(body).ok();
        let kind = json.as_ref().and_then(error_kind);
        if let Some(limit) = json.as_ref().and_then(plan_limit) {
            return Self::Rejected(limit);
        }
        let message =
            format!("{} (HTTP {status})", json.as_ref().and_then(error_message).unwrap_or_else(|| plain_text(body)));
        Self::classify(Some(status), kind.as_deref(), message, retry_after)
    }

    /// An error object that arrived inside a stream with a successful status.
    pub(crate) fn from_stream(event: &Value) -> Self {
        let message = error_message(event).unwrap_or_else(|| "the stream reported an error".to_owned());
        let status = event["error"]["code"].as_u64().and_then(|code| u16::try_from(code).ok());
        Self::classify(status, error_kind(event).as_deref(), message, None)
    }

    fn classify(status: Option<u16>, kind: Option<&str>, message: String, retry_after: Option<Duration>) -> Self {
        let kind = kind.unwrap_or_default();
        let lower = message.to_lowercase();
        let too_long = [
            "context_length",
            "context length",
            "prompt is too long",
            "maximum context",
            "context window",
            "too many tokens",
        ]
        .iter()
        .any(|needle| lower.contains(needle) || kind.contains(needle));
        // Retrying cannot fix an empty account, even though it arrives as a 429.
        let out_of_credit = kind == "insufficient_quota" || lower.contains("insufficient balance");

        match status {
            _ if out_of_credit => Self::Rejected(message),
            Some(400 | 413) | None if too_long => Self::ContextTooLong(message),
            Some(401 | 403) => Self::Unauthorized(message),
            Some(429) => Self::RateLimited { message, retry_after },
            Some(408 | 409 | 500..=599) => Self::Unavailable { message, retry_after },
            _ if kind == "rate_limit_error" => Self::RateLimited { message, retry_after },
            _ if matches!(kind, "overloaded_error" | "api_error" | "server_error" | "timeout_error") => {
                Self::Unavailable { message, retry_after }
            }
            _ => Self::Rejected(message),
        }
    }
}

impl From<NetError> for LlmError {
    fn from(error: NetError) -> Self {
        match error {
            NetError::InvalidUrl(_) | NetError::InvalidHeader(_) | NetError::Certificates(_) => {
                Self::Rejected(error.to_string())
            }
            _ => Self::Network(error.to_string()),
        }
    }
}

fn error_message(body: &Value) -> Option<String> {
    let error = &body["error"];
    [&error["message"], error, &body["message"], &body["detail"]]
        .into_iter()
        .find_map(|value| value.as_str().map(str::trim).filter(|text| !text.is_empty()))
        .map(|text| shorten(&redact(text), 500))
}

fn error_kind(body: &Value) -> Option<String> {
    let error = &body["error"];
    // A specific code such as `context_length_exceeded` says more than the type.
    [&error["code"], &error["type"]].into_iter().find_map(|value| value.as_str()).map(str::to_owned)
}

/// A subscription that is used up for now. Trying again only helps after hours or days.
fn plan_limit(body: &Value) -> Option<String> {
    let error = &body["error"];
    match error["type"].as_str()? {
        "usage_limit_reached" => {
            let minutes = error["resets_in_seconds"].as_u64().map(|seconds| seconds.div_ceil(60));
            let when = minutes.map_or_else(String::new, |minutes| match minutes {
                0..60 => format!("; it resets in {minutes} minutes"),
                60..2880 => format!("; it resets in {} hours", minutes.div_ceil(60)),
                _ => format!("; it resets in {} days", minutes.div_ceil(1440)),
            });
            Some(format!("the usage limit of your plan is reached{when}"))
        }
        "usage_not_included" => Some("your plan doesn't include this".to_owned()),
        _ => None,
    }
}

/// Turns an HTML or plain text error page into one short line.
fn plain_text(body: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() { "no error message".to_owned() } else { shorten(&redact(&line), 200) }
}

/// Some providers repeat the key in their error message.
fn redact(text: &str) -> String {
    let mut words = Vec::new();
    let mut after_bearer = false;
    for word in text.split(' ') {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let looks_like_key = bare.starts_with("sk-") || bare.starts_with("AIza") || bare.starts_with("xai-");
        words.push(if after_bearer || (looks_like_key && bare.len() >= 8) { "[redacted]" } else { word });
        after_bearer = bare.eq_ignore_ascii_case("bearer");
    }
    words.join(" ")
}

fn shorten(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(status: u16, body: &str) -> LlmError {
        LlmError::from_response(status, body, None)
    }

    #[test]
    fn classifies_provider_errors() {
        assert!(matches!(classify(429, "{}"), LlmError::RateLimited { .. }));
        assert!(matches!(
            classify(529, r#"{"error":{"type":"overloaded_error","message":"busy"}}"#),
            LlmError::Unavailable { .. }
        ));
        assert!(matches!(classify(401, r#"{"error":{"message":"bad key"}}"#), LlmError::Unauthorized(_)));
        assert!(matches!(
            classify(400, r#"{"error":{"message":"nope","code":"context_length_exceeded"}}"#),
            LlmError::ContextTooLong(_)
        ));
        assert!(matches!(
            classify(400, r#"{"error":{"message":"prompt is too long: 210000 tokens"}}"#),
            LlmError::ContextTooLong(_)
        ));
        assert!(matches!(
            classify(429, r#"{"error":{"message":"pay up","code":"insufficient_quota"}}"#),
            LlmError::Rejected(_)
        ));
        let limit = r#"{"error":{"type":"usage_limit_reached","message":"x","resets_in_seconds":7000}}"#;
        assert!(matches!(classify(429, limit), LlmError::Rejected(text) if text.ends_with("resets in 2 hours")));
        assert!(matches!(
            LlmError::from_stream(
                &serde_json::json!({"type":"error","error":{"type":"overloaded_error","message":"busy"}})
            ),
            LlmError::Unavailable { .. }
        ));
    }

    #[test]
    fn messages_are_readable_and_hide_keys() {
        let html = classify(502, "<html><h1>Bad\n Gateway</h1></html>").to_string();
        assert!(html.contains("Bad Gateway (HTTP 502)"), "{html}");
        let leaked = classify(401, r#"{"error":{"message":"Incorrect key sk-abcdef123456 or Bearer abc.def given"}}"#)
            .to_string();
        assert!(!leaked.contains("abcdef") && !leaked.contains("abc.def"), "{leaked}");
    }
}
