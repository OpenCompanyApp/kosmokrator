//! Servers that are reached over HTTP.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use kosmo_login::LoginError;
use kosmo_net::{HttpClient, NetError, Request, Response, SseParser, Timeouts, http::Method};
use serde_json::{Value, json};

use crate::{
    McpError, Progress, answer, headers,
    login::{Challenge, Login},
    progress_text, tidy, unwrap,
};

const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Http(Arc<Inner>);

struct Inner {
    client: HttpClient,
    server: String,
    url: Mutex<String>,
    headers: Vec<(String, String)>,
    /// `None` when the settings have an `Authorization` header.
    login: Option<Login>,
    /// What an older server wants to see with each request.
    session: Mutex<Option<String>>,
    version: Mutex<String>,
    next: AtomicU64,
    challenge: Arc<Mutex<Option<Challenge>>>,
}

fn get<T: Clone>(value: &Mutex<T>) -> T {
    value.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn set<T>(value: &Mutex<T>, new: T) {
    *value.lock().unwrap_or_else(PoisonError::into_inner) = new;
}

impl Http {
    /// `challenge` keeps what the server says about logging in.
    pub fn new(
        client: HttpClient,
        server: String,
        url: String,
        headers: Vec<(String, String)>,
        login: Login,
        challenge: Arc<Mutex<Option<Challenge>>>,
    ) -> Self {
        let own = headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("authorization"));
        Self(Arc::new(Inner {
            client,
            server,
            url: Mutex::new(url),
            headers,
            login: (!own).then_some(login),
            session: Mutex::default(),
            version: Mutex::default(),
            next: AtomicU64::new(1),
            challenge,
        }))
    }

    /// Sent in a header with everything from now on.
    pub fn set_version(&self, version: &str) {
        set(&self.0.version, version.to_owned());
    }

    fn is_modern(&self) -> bool {
        get(&self.0.version) == crate::connection::MODERN
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let response = self.post(&message, &[], Duration::from_secs(30)).await?;
        if response.status.is_success() { Ok(()) } else { Err(self.problem(response).await) }
    }

    /// Sends a request and waits for the answer. `limit` counts from the last
    /// sign of life. Dropping the future cancels the request.
    pub async fn request(
        &self,
        method: &str,
        mut params: Value,
        more: &[(String, String)],
        limit: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        params["_meta"]["progressToken"] = json!(id);
        let mut headers = more.to_vec();
        if self.is_modern() {
            headers.push(("mcp-method".to_owned(), method.to_owned()));
            headers.extend(params["name"].as_str().map(|name| ("mcp-name".to_owned(), headers::encode(name))));
        }
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut call = Call { http: self, id, open: method != "initialize" };
        let result = self.exchange(&message, id, &headers, limit, progress).await;
        call.open &= matches!(result, Err(McpError::Timeout(_)));
        result
    }

    async fn exchange(
        &self,
        message: &Value,
        id: u64,
        headers: &[(String, String)],
        limit: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let mut response = self.post(message, headers, limit).await?;
        if !response.status.is_success() {
            return Err(self.problem(response).await);
        }
        if message["method"] == "initialize"
            && let Some(session) = response.header("mcp-session-id")
        {
            set(&self.0.session, Some(session.to_owned()));
        }
        let mut last_event = None;
        loop {
            if !is_stream(&response) {
                let (body, cut) = response.bytes(MAX_BODY).await.map_err(|error| waited(error, limit))?;
                if cut {
                    return Err(McpError::Other("sent an answer that is too large".to_owned()));
                }
                let answer = serde_json::from_slice(&body).ok().and_then(|body| find(body, id));
                let nothing = || McpError::Other("sent something that is not an answer".to_owned());
                return unwrap(answer.ok_or_else(nothing)?);
            }
            if let Some(answer) = self.follow(&mut response, id, &mut last_event, limit, progress).await? {
                return unwrap(answer);
            }
            // Older servers may close a stream and go on in the next one.
            let Some(event) = last_event.clone().filter(|_| !self.is_modern()) else {
                return Err(McpError::Closed("the answer broke off".to_owned()));
            };
            tokio::time::sleep(Duration::from_secs(1)).await;
            let request = self.request_with(Method::GET, None, limit).await?;
            let request = request.header("accept", "text/event-stream")?.header("last-event-id", &event)?;
            response = self.0.client.send(request).await.map_err(|error| waited(error, limit))?;
            if !response.status.is_success() || !is_stream(&response) {
                return Err(McpError::Closed("the answer broke off".to_owned()));
            }
        }
    }

    /// Reads a stream up to the answer. `None` when it ends before.
    async fn follow(
        &self,
        response: &mut Response,
        id: u64,
        last_event: &mut Option<String>,
        limit: Duration,
        progress: Progress<'_>,
    ) -> Result<Option<Value>, McpError> {
        let mut parser = SseParser::new();
        loop {
            let chunk = match response.chunk().await {
                Ok(chunk) => chunk,
                Err(NetError::Transport(_)) if last_event.is_some() => None,
                Err(error) => return Err(waited(error, limit)),
            };
            let ended = chunk.is_none();
            let events = chunk.map(|bytes| parser.feed(&bytes)).unwrap_or_default();
            let rest = if ended { std::mem::take(&mut parser).finish() } else { None };
            for event in events.into_iter().chain(rest) {
                if event.id.as_ref().is_some_and(|id| !id.is_empty()) {
                    last_event.clone_from(&event.id);
                }
                let Ok(message) = serde_json::from_str::<Value>(&event.data) else { continue };
                match message["method"].as_str() {
                    Some(method) if message.get("id").is_some() => {
                        let reply = answer(&message["id"], method);
                        // If it gets lost, the server says so soon enough.
                        let _ = self.post(&reply, &[], Duration::from_secs(30)).await;
                    }
                    Some(_) => {
                        if let Some(text) = progress_text(&message) {
                            progress(text);
                        }
                    }
                    None => {
                        if let Some(answer) = find(message, id) {
                            return Ok(Some(answer));
                        }
                    }
                }
            }
            if ended {
                return Ok(None);
            }
        }
    }

    /// Posts a message, with a login when there is one.
    async fn post(&self, body: &Value, headers: &[(String, String)], limit: Duration) -> Result<Response, McpError> {
        let mut rejected: Option<String> = None;
        let mut moved = false;
        loop {
            let token = match &self.0.login {
                Some(login) => login.token(rejected.as_deref()).await.map_err(login_problem)?,
                None => None,
            };
            let mut request = self.request_with(Method::POST, token.as_deref(), limit).await?;
            request.body = body.to_string().into();
            request = request.header("content-type", "application/json")?;
            request = request.header("accept", "application/json, text/event-stream")?;
            for (name, value) in headers {
                request = request.header(name, value)?;
            }
            let response = self.0.client.send(request).await.map_err(|error| waited(error, limit))?;
            match response.status.as_u16() {
                401 if self.0.login.is_some() => {
                    set(&self.0.challenge, Some(challenge(&response)));
                    // Once more with a new token, if there can be one.
                    if token.is_some() && rejected.is_none() {
                        rejected = token;
                        continue;
                    }
                    return Err(McpError::NeedsLogin { server: self.0.server.clone() });
                }
                403 if self.0.login.is_some() => {
                    let challenge = challenge(&response);
                    if challenge.error.as_deref() == Some("insufficient_scope") {
                        set(&self.0.challenge, Some(challenge));
                        return Err(McpError::NeedsLogin { server: self.0.server.clone() });
                    }
                    return Ok(response);
                }
                307 | 308 if !moved => {
                    let to = response.header("location").unwrap_or_default();
                    let url = get(&self.0.url);
                    let Some(new) = same_place(&url, to) else {
                        let to = tidy(to, 200);
                        return Err(McpError::Other(format!(
                            "moved to {to}; change its address if you trust that one"
                        )));
                    };
                    set(&self.0.url, new);
                    moved = true;
                }
                _ => return Ok(response),
            }
        }
    }

    async fn request_with(&self, method: Method, token: Option<&str>, limit: Duration) -> Result<Request, McpError> {
        let mut request = Request::new(method, get(&self.0.url)).timeouts(Timeouts { response: limit, idle: limit });
        for (name, value) in &self.0.headers {
            request = request.secret_header(name, value)?;
        }
        if let Some(token) = token {
            request = request.secret_header("authorization", &format!("Bearer {token}"))?;
        }
        let version = get(&self.0.version);
        if !version.is_empty() {
            request = request.header("mcp-protocol-version", &version)?;
        }
        if let Some(session) = get(&self.0.session) {
            request = request.header("mcp-session-id", &session)?;
        }
        Ok(request)
    }

    async fn problem(&self, mut response: Response) -> McpError {
        let status = response.status.as_u16();
        let body = response.text(64 * 1024).await.unwrap_or_default();
        let json = serde_json::from_str::<Value>(&body).unwrap_or_default();
        if status == 404 && get(&self.0.session).is_some() {
            set(&self.0.session, None);
            return McpError::SessionEnded;
        }
        if json["error"]["code"].is_i64()
            && let Err(error) = unwrap(json.clone())
        {
            return error;
        }
        let message = [&json["error_description"], &json["message"], &json["error"]["message"], &json["error"]];
        let message = message.into_iter().find_map(Value::as_str);
        // A page made for people says nothing useful here.
        let plain = (!body.trim_start().starts_with('<') && json.is_null()).then_some(&*body);
        McpError::Http { status, message: tidy(message.or(plain).unwrap_or_default(), 300) }
    }
}

/// Tells an older server when nobody waits for an answer any more. With newer
/// ones, closing the connection is enough.
struct Call<'a> {
    http: &'a Http,
    id: u64,
    open: bool,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        if !self.open || self.http.is_modern() {
            return;
        }
        let (http, id) = (self.http.clone(), self.id);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let params = json!({"requestId": id, "reason": "The user or the agent stopped waiting."});
                let _ = http.notify("notifications/cancelled", params).await;
            });
        }
    }
}

fn is_stream(response: &Response) -> bool {
    response.header("content-type").is_some_and(|kind| kind.to_ascii_lowercase().starts_with("text/event-stream"))
}

/// The answer to request `id`, also from a list of messages.
fn find(message: Value, id: u64) -> Option<Value> {
    match message {
        Value::Array(messages) => messages.into_iter().find(|message| message["id"] == id),
        message if message["id"] == id || (message["id"].is_null() && message["error"].is_object()) => Some(message),
        _ => None,
    }
}

fn waited(error: NetError, limit: Duration) -> McpError {
    match error {
        NetError::ResponseTimeout(_) | NetError::IdleTimeout(_) => McpError::Timeout(limit),
        other => McpError::Net(other),
    }
}

fn challenge(response: &Response) -> Challenge {
    let headers = response.headers.get_all("www-authenticate").iter().filter_map(|value| value.to_str().ok());
    Challenge::read(&headers.collect::<Vec<_>>().join(", "))
}

fn login_problem(error: LoginError) -> McpError {
    match error {
        LoginError::Network(error) => McpError::Net(error),
        other => McpError::Other(format!("could not use its login: {other}")),
    }
}

/// Where a redirect leads, when it stays on the same server.
fn same_place(from: &str, to: &str) -> Option<String> {
    let start = from.find("://")? + 3;
    let origin = &from[..from[start..].find('/').map_or(from.len(), |end| start + end)];
    if to.starts_with('/') && !to.starts_with("//") {
        return Some(format!("{origin}{to}"));
    }
    to.strip_prefix(origin).filter(|rest| rest.starts_with('/')).map(|_| to.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_on_the_server() {
        let to = |to: &str| same_place("https://x.example/mcp", to);
        assert_eq!(to("/mcp/").unwrap(), "https://x.example/mcp/");
        assert_eq!(to("https://x.example/mcp/").unwrap(), "https://x.example/mcp/");
        for other in ["//evil.example/", "https://x.example.evil.example/", "http://x.example/mcp/", "https://y/", ""] {
            assert_eq!(to(other), None, "{other}");
        }
    }

    #[test]
    fn answers_are_found_in_lists() {
        assert_eq!(find(json!([{"id": 1}, {"id": 2, "result": 3}]), 2).unwrap()["result"], 3);
        assert!(find(json!({"id": 1, "result": 3}), 2).is_none());
        assert!(find(json!({"id": null, "error": {"code": 1}}), 2).is_some());
    }
}
