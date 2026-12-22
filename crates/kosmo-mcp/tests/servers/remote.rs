use std::{collections::HashMap, sync::Arc, time::Duration};

use kosmo_login::{Vault, callback::field, oauth::query};
use kosmo_mcp::State;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::{Log, call, hub};

struct Asked {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: String,
}

impl Asked {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    fn form(&self) -> Vec<(String, String)> {
        let parts = self.body.split('&').filter_map(|part| part.split_once('='));
        parts.map(|(name, value)| (name.to_owned(), value.replace("%3A", ":").replace("%2F", "/"))).collect()
    }
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
}

fn reply(status: u16, body: &Value) -> Reply {
    Reply { status, headers: vec![("Content-Type", "application/json".to_owned())], body: body.to_string() }
}

fn stream(body: String) -> Reply {
    Reply { status: 200, headers: vec![("Content-Type", "text/event-stream".to_owned())], body }
}

impl Reply {
    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// Starts a web server and returns its address.
async fn serve(handle: impl Fn(&Asked, &str) -> Reply + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (own, handle) = (address.clone(), Arc::new(handle));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, own.clone(), handle.clone()));
        }
    });
    address
}

async fn answer(mut stream: TcpStream, own: String, handle: Arc<impl Fn(&Asked, &str) -> Reply>) {
    let mut bytes = Vec::new();
    let head = loop {
        if stream.read_buf(&mut bytes).await.unwrap() == 0 {
            return;
        }
        if let Some(end) = bytes.windows(4).position(|end| end == b"\r\n\r\n") {
            break end;
        }
    };
    let text = String::from_utf8(bytes[..head].to_vec()).unwrap();
    let mut lines = text.lines();
    let mut first = lines.next().unwrap().split(' ');
    let headers: HashMap<_, _> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_lowercase(), value.to_owned()))
        .collect();
    let length: usize = headers.get("content-length").map_or(0, |length| length.parse().unwrap());
    while bytes.len() < head + 4 + length {
        stream.read_buf(&mut bytes).await.unwrap();
    }
    let asked = Asked {
        method: first.next().unwrap().to_owned(),
        target: first.next().unwrap().to_owned(),
        headers,
        body: String::from_utf8(bytes[head + 4..].to_vec()).unwrap(),
    };
    let reply = handle(&asked, &own);
    let mut text =
        format!("HTTP/1.1 {} X\r\nConnection: close\r\nContent-Length: {}\r\n", reply.status, reply.body.len());
    for (name, value) in reply.headers {
        text += &format!("{name}: {value}\r\n");
    }
    stream.write_all(format!("{text}\r\n{}", reply.body).as_bytes()).await.unwrap();
    let _ = stream.shutdown().await;
}

fn result(asked: &Asked, result: &Value) -> Reply {
    reply(200, &json!({"jsonrpc": "2.0", "id": asked.json()["id"], "result": result}))
}

fn text(text: &str) -> Value {
    json!({"resultType": "complete", "content": [{"type": "text", "text": text}]})
}

/// The newer protocol, as strict as the specification allows.
fn modern(asked: &Asked) -> Reply {
    let message = asked.json();
    let params = &message["params"];
    let refuse = |code: i64, text: &str| {
        reply(400, &json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": code, "message": text}}))
    };
    let version = &params["_meta"]["io.modelcontextprotocol/protocolVersion"];
    if asked.header("mcp-protocol-version") != version || asked.header("mcp-method") != message["method"] {
        return refuse(-32020, "Header mismatch");
    }
    match message["method"].as_str().unwrap() {
        "server/discover" => result(asked, &json!({"supportedVersions": ["2026-07-28"], "capabilities": {}})),
        "tools/list" => result(
            asked,
            &json!({"tools": [
                {"name": "wetter é", "inputSchema": {"type": "object", "properties": {
                    "place": {"type": "string", "x-mcp-header": "Place"}}}},
                {"name": "wrong", "inputSchema": {"properties": {"a": {"type": "number", "x-mcp-header": "A"}}}},
            ]}),
        ),
        "tools/call" => {
            if asked.header("mcp-name") != "=?base64?d2V0dGVyIMOp?=" || asked.header("mcp-param-place") != "Gent" {
                return refuse(-32020, "Header mismatch");
            }
            assert!(asked.header("accept").contains("text/event-stream") && asked.header("mcp-session-id").is_empty());
            stream(format!(
                ": hello\n\ndata: {}\n\ndata: {}\n\n",
                json!({"method": "notifications/progress", "params": {"progress": 1}}),
                json!({"jsonrpc": "2.0", "id": message["id"], "result": text("rain")}),
            ))
        }
        _ => refuse(-32601, "?"),
    }
}

#[tokio::test]
async fn the_newer_protocol_repeats_things_in_headers() {
    let url = serve(|asked, _| match &*asked.target {
        "/mcp" => reply(308, &Value::Null).with("Location", "/mcp/"),
        _ => modern(asked),
    })
    .await;
    let folder = tempfile::tempdir().unwrap();
    let hub = hub(&json!({"url": format!("{url}/mcp")}), folder.path());
    let (tools, _) = hub.tools("test").await.unwrap();
    assert_eq!(tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>(), ["wetter é"]);
    assert_eq!(call(&hub, "wetter é", json!({"place": "Gent"})).await.unwrap(), "rain");
}

#[tokio::test]
async fn older_servers_get_a_session() {
    let log = Log::default();
    let known = log.clone();
    let url = serve(move |asked, _| {
        let message = asked.json();
        let method = message["method"].as_str().unwrap_or("answer").to_owned();
        let session = asked.header("mcp-session-id").to_owned();
        known.add(format!("{} {method} {session}", asked.method));
        match (&*asked.method, &*method) {
            (_, "server/discover") => reply(400, &json!({"error": {"code": -32000, "message": "No session"}})),
            (_, "initialize") => {
                let number = known.all().iter().filter(|line| line.contains(" initialize ")).count();
                result(asked, &json!({"protocolVersion": "2025-11-25", "capabilities": {}}))
                    .with("Mcp-Session-Id", format!("s{number}"))
            }
            (_, "notifications/initialized" | "answer") if asked.method == "POST" => reply(202, &Value::Null),
            // The first session ends after the greeting.
            _ if session == "s1" => reply(404, &Value::Null),
            (_, "tools/call") if message["params"]["name"] == "resumed" => {
                stream(format!("id: e1\ndata: {}\n\n", json!({"id": 9, "method": "ping"})))
            }
            ("GET", _) => {
                assert_eq!(asked.header("last-event-id"), "e1");
                assert_eq!(asked.header("mcp-protocol-version"), "2025-11-25");
                // The call after server/discover, initialize and the first one.
                stream(format!("data: {}\n\n", json!({"id": 4, "result": text("later")})))
            }
            _ => result(asked, &text("hello")),
        }
    })
    .await;
    let folder = tempfile::tempdir().unwrap();
    let hub = hub(&json!({"type": "http", "url": url}), folder.path());
    assert_eq!(call(&hub, "greet", json!({})).await.unwrap(), "hello");
    assert_eq!(
        log.all(),
        [
            "POST server/discover ",
            "POST initialize ",
            "POST notifications/initialized s1",
            "POST tools/call s1",
            "POST server/discover ",
            "POST initialize ",
            "POST notifications/initialized s2",
            "POST tools/call s2",
        ]
    );
    assert_eq!(call(&hub, "resumed", json!({})).await.unwrap(), "later");
    assert!(log.all().contains(&"POST answer s2".to_owned()), "a ping gets an answer");
}

#[tokio::test]
async fn problems_are_explained() {
    let folder = tempfile::tempdir().unwrap();
    let url =
        serve(|_, _| Reply { status: 502, headers: Vec::new(), body: "<html>Bad gateway</html>".to_owned() }).await;
    let gateway = hub(&json!({"url": url}), folder.path());
    assert_eq!(call(&gateway, "x", json!({})).await.unwrap_err(), "answered with HTTP 502");

    let url = serve(|_, _| reply(302, &Value::Null)).await;
    let elsewhere = hub(&json!({"url": url}), folder.path());
    assert!(call(&elsewhere, "x", json!({})).await.unwrap_err().contains("HTTP 302"));

    let url = serve(|asked, _| {
        assert_eq!(asked.header("authorization"), "Bearer own");
        reply(401, &json!({"error": "invalid_token", "error_description": "Too old"}))
    })
    .await;
    let own = hub(&json!({"url": url, "headers": {"Authorization": "Bearer own"}}), folder.path());
    assert_eq!(call(&own, "x", json!({})).await.unwrap_err(), "answered with HTTP 401: Too old");
    assert!(own.log_in("test").await.err().unwrap().contains("Authorization header"));
}

/// A server with its own login. Tokens are `t1`, `t2`, …; each works until the next one exists.
fn protected(log: Log) -> impl Fn(&Asked, &str) -> Reply + Send + Sync + 'static {
    move |asked, own| {
        let tokens = log.all().iter().filter(|line| line.starts_with("token ")).count();
        let (path, _) = asked.target.split_once('?').unwrap_or((&asked.target, ""));
        match path {
            "/mcp" if tokens == 0 || asked.header("authorization") != format!("Bearer t{tokens}") => {
                let metadata = format!("Bearer resource_metadata=\"{own}/about\", scope=\"read\"");
                reply(401, &Value::Null).with("WWW-Authenticate", metadata)
            }
            "/mcp" => match asked.json()["method"].as_str().unwrap() {
                "server/discover" => result(asked, &json!({"supportedVersions": ["2026-07-28"]})),
                "tools/list" => result(asked, &json!({"tools": []})),
                _ => result(asked, &text("secret things")),
            },
            "/about" => reply(
                200,
                &json!({"resource": format!("{own}/mcp"), "authorization_servers": [format!("{own}/login")]}),
            ),
            "/.well-known/oauth-authorization-server/login" => reply(
                200,
                &json!({
                    "issuer": format!("{own}/login"),
                    "authorization_endpoint": format!("{own}/authorize"),
                    "token_endpoint": format!("{own}/token"),
                    "registration_endpoint": format!("{own}/register"),
                    "code_challenge_methods_supported": ["S256"],
                    "authorization_response_iss_parameter_supported": true,
                }),
            ),
            "/register" => {
                let body = asked.json();
                assert_eq!((&body["application_type"], &body["scope"]), (&json!("native"), &json!("read")));
                log.add(format!("registered {}", body["redirect_uris"][0].as_str().unwrap()));
                reply(201, &json!({"client_id": "c1"}))
            }
            "/token" => {
                let form = asked.form();
                assert_eq!(field(&form, "resource"), Some(&*format!("{own}/mcp")));
                assert_eq!(field(&form, "client_id"), Some("c1"));
                let given = field(&form, "code").or(field(&form, "refresh_token")).unwrap();
                log.add(format!("token {} {given}", field(&form, "grant_type").unwrap()));
                let new = tokens + 1;
                reply(
                    200,
                    &json!({"access_token": format!("t{new}"), "refresh_token": format!("r{new}"), "token_type": "Bearer", "expires_in": 3600}),
                )
            }
            other => panic!("nobody should ask for {other}"),
        }
    }
}

#[tokio::test]
async fn logs_in_and_stays_logged_in() {
    let log = Log::default();
    let url = serve(protected(log.clone())).await;
    let folder = tempfile::tempdir().unwrap();
    let hub = hub(&json!({"url": format!("{url}/mcp")}), folder.path());
    let error = call(&hub, "x", json!({})).await.unwrap_err();
    assert!(error.contains("kosmo mcp login test"), "{error}");
    assert_eq!(hub.status()[0].state, State::NeedsLogin);

    let pending = hub.log_in("test").await.unwrap();
    let (page, fields) = pending.address.split_once('?').unwrap();
    assert_eq!(page, format!("{url}/authorize"));
    let find = |name: &str| fields.split('&').find_map(|part| part.strip_prefix(&format!("{name}="))).unwrap();
    assert_eq!((find("client_id"), find("scope"), find("code_challenge_method")), ("c1", "read", "S256"));
    // What the browser would do.
    let back = log.all()[0].strip_prefix("registered ").unwrap().to_owned();
    let issuer = format!("{url}/login");
    let answer = format!("{back}?{}", query(&[("code", "abc"), ("state", find("state")), ("iss", &issuer)]));
    let browser = tokio::spawn(async move {
        let (host, path) = answer.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut stream = TcpStream::connect(host).await.unwrap();
        stream.write_all(format!("GET /{path} HTTP/1.1\r\n\r\n").as_bytes()).await.unwrap();
        let mut page = String::new();
        stream.read_to_string(&mut page).await.unwrap();
        page
    });
    let nobody = std::future::pending::<String>();
    tokio::time::timeout(Duration::from_secs(10), pending.finish(nobody)).await.unwrap().unwrap();
    assert!(browser.await.unwrap().contains("Signed in"));
    assert_eq!(call(&hub, "x", json!({})).await.unwrap(), "secret things");

    // The server stops accepting the token before its time.
    log.add("token issued elsewhere");
    assert_eq!(call(&hub, "x", json!({})).await.unwrap(), "secret things");
    assert_eq!(log.all().last().unwrap(), "token refresh_token r1");
    let saved = Vault::new(folder.path()).group("mcp").unwrap();
    assert_eq!(saved[&format!("{url}/mcp")]["refresh_token"], "r3");

    assert!(hub.log_out("test").await.unwrap());
    assert!(call(&hub, "x", json!({})).await.unwrap_err().contains("needs a login"));
}

#[tokio::test]
async fn an_address_can_be_pasted() {
    let log = Log::default();
    let url = serve(protected(log.clone())).await;
    let folder = tempfile::tempdir().unwrap();
    let hub = hub(&json!({"url": format!("{url}/mcp")}), folder.path());
    let pending = hub.log_in("test").await.unwrap();
    let state = pending.address.split('&').find_map(|part| part.strip_prefix("state=")).unwrap().to_owned();
    let wrong = hub.log_in("test").await.unwrap();
    let paste = |issuer: String| {
        let fields = query(&[("code", "abc"), ("state", &state), ("iss", &issuer)]);
        std::future::ready(format!("http://127.0.0.1:1/callback?{fields}"))
    };
    assert!(wrong.finish(paste(format!("{url}/login"))).await.is_err(), "the state belongs to another login");
    pending.finish(paste(format!("{url}/login"))).await.unwrap();
    assert_eq!(call(&hub, "x", json!({})).await.unwrap(), "secret things");
}
