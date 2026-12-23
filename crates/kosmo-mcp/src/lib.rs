//! A client for MCP servers.
//!
//! It speaks the protocol without sessions of 2026-07-28 and the older ones that
//! begin with `initialize`, over stdio and HTTP. Tools are all it uses; it tells
//! servers so by declaring no capabilities.

mod config;
mod connection;
mod content;
mod headers;
mod http;
mod hub;
mod login;
mod stdio;

pub use config::{Definition, Kind, LoginOptions, SECRETS, parse};
pub use connection::ToolInfo;
pub use content::{Outcome, read as read_result};
pub use hub::{Hub, State, Status};
pub use kosmo_login::Vault;
pub use login::{Pending, forget};

use std::time::Duration;

use kosmo_net::NetError;
use serde_json::Value;

/// Reports what a server says while a call runs.
pub type Progress<'a> = &'a (dyn Fn(String) + Send + Sync);

/// Written so that it can follow "The server x: ".
#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("could not be started: {0}")]
    Start(String),
    #[error("stopped{}", said(.0))]
    Closed(String),
    #[error("gave no answer within {} seconds", .0.as_secs())]
    Timeout(Duration),
    #[error("reported an error: {message}")]
    Rpc { code: i64, message: String, data: Value },
    #[error("answered with HTTP {status}{}", said(.message))]
    Http { status: u16, message: String },
    #[error("needs a login: use /mcp, or run `kosmo mcp login {server}`")]
    NeedsLogin { server: String },
    /// The connection is fine, but the server forgot about it.
    #[error("ended the session")]
    SessionEnded,
    #[error("could not be reached: {0}")]
    Net(#[from] NetError),
    #[error("{0}")]
    Other(String),
}

fn said(text: &str) -> String {
    if text.is_empty() { String::new() } else { format!(": {text}") }
}

/// Error codes of the protocol without sessions.
mod code {
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const MISSING_CAPABILITY: i64 = -32021;
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

/// One line without control characters, for messages from outside.
fn tidy(text: &str, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().filter(|c| !c.is_control()).take(limit).collect();
    if short.len() < line.len() { format!("{short}…") } else { short }
}

/// Takes a JSON-RPC response apart.
fn unwrap(mut response: Value) -> Result<Value, McpError> {
    if let Some(error) = response.get_mut("error").filter(|error| error.is_object()) {
        return Err(McpError::Rpc {
            code: error["code"].as_i64().unwrap_or_default(),
            message: tidy(error["message"].as_str().unwrap_or("no reason given"), 500),
            data: error["data"].take(),
        });
    }
    match response.get_mut("result") {
        Some(result) => Ok(result.take()),
        None => Err(McpError::Other("sent something that is not an answer".to_owned())),
    }
}

/// The text of a progress notification.
fn progress_text(message: &Value) -> Option<String> {
    if message["method"] != "notifications/progress" {
        return None;
    }
    let params = &message["params"];
    let text = tidy(params["message"].as_str().unwrap_or_default(), 200);
    let done = params["progress"].as_f64()?;
    let amount = match params["total"].as_f64().filter(|total| *total > 0.0) {
        Some(total) => format!("{:.0}%", (done / total * 100.0).clamp(0.0, 100.0)),
        None => format!("{done}"),
    };
    Some(if text.is_empty() { amount } else { format!("{amount} · {text}") })
}

/// The answer to something the server asks of us.
fn answer(id: &Value, method: &str) -> Value {
    match method {
        "ping" => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        _ => serde_json::json!({
            "jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "This client doesn't support it."},
        }),
    }
}
