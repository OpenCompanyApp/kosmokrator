//! A connection to one server, whichever version of the protocol it speaks.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use kosmo_login::Vault;
use kosmo_net::HttpClient;
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    Kind, McpError, Progress, code,
    headers::{self, Mirrored},
    http::Http,
    login::{Challenge, Login},
    stdio::Stdio,
    tidy,
};

pub(crate) const MODERN: &str = "2026-07-28";
/// Versions that begin with `initialize`, the newest first.
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The first start may have to download the server.
const CONNECT: Duration = Duration::from_secs(90);
/// How long an older server on this machine may be puzzled by the newer protocol.
const PROBE: Duration = Duration::from_secs(4);
const CALL: Duration = Duration::from_secs(600);
/// How long a list of tools is used without asking again.
const FRESH: Duration = Duration::from_secs(300);
const MAX_PAGES: usize = 100;
/// How often a server may say that it needs another round for a call.
const MAX_ROUNDS: usize = 10;

/// A tool of a server.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub schema: Value,
    /// Only what the server says about itself.
    pub read_only: bool,
    pub(crate) mirrored: Mirrored,
}

enum Transport {
    Stdio(Stdio),
    Http(Http),
}

pub(crate) struct Connection {
    transport: Transport,
    modern: bool,
    limit: Duration,
    pub instructions: Option<String>,
    tools: tokio::sync::Mutex<Option<(Instant, Arc<[ToolInfo]>)>>,
}

/// What a connection is made from.
pub(crate) struct Target<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub directory: &'a std::path::Path,
    pub timeout: Option<Duration>,
    pub http: &'a HttpClient,
    pub vault: &'a Vault,
    pub challenge: Arc<Mutex<Option<Challenge>>>,
}

fn quiet(_: String) {}

fn program() -> Value {
    json!({"name": "kosmokrator", "title": "KosmoKrator", "version": env!("CARGO_PKG_VERSION")})
}

impl Connection {
    pub async fn open(target: Target<'_>) -> Result<Self, McpError> {
        let limit = CONNECT.max(target.timeout.unwrap_or_default());
        let (transport, modern, about) = match &target.kind {
            Kind::Stdio { command, arguments, environment } => {
                let start = || Stdio::start(command, arguments, environment, target.directory);
                let (server, modern, about) = greet(start, limit).await?;
                (Transport::Stdio(server), modern, about)
            }
            Kind::Http { url, headers } => {
                let login = Login { http: target.http.clone(), vault: target.vault.clone(), url: url.clone() };
                let http = Http::new(
                    target.http.clone(),
                    target.name.to_owned(),
                    url.clone(),
                    headers.clone(),
                    login,
                    target.challenge,
                );
                let (modern, about) = greet_http(&http, limit).await?;
                (Transport::Http(http), modern, about)
            }
            Kind::Unusable(problem) => return Err(McpError::Start(problem.clone())),
        };
        let instructions = about["instructions"].as_str().map(|text| text.trim().to_owned());
        Ok(Self {
            transport,
            modern,
            limit: target.timeout.unwrap_or(CALL),
            instructions: instructions.filter(|text| !text.is_empty()),
            tools: tokio::sync::Mutex::default(),
        })
    }

    pub fn is_closed(&self) -> bool {
        matches!(&self.transport, Transport::Stdio(server) if server.is_closed())
    }

    async fn request(
        &self,
        method: &str,
        mut params: Value,
        headers: &[(String, String)],
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        if self.modern {
            params["_meta"] = about_us();
        }
        match &self.transport {
            Transport::Stdio(server) => server.request(method, params, self.limit, progress).await,
            Transport::Http(server) => server.request(method, params, headers, self.limit, progress).await,
        }
    }

    pub async fn tools(&self) -> Result<Arc<[ToolInfo]>, McpError> {
        let mut known = self.tools.lock().await;
        if let Some((at, tools)) = &*known
            && at.elapsed() < FRESH
        {
            return Ok(tools.clone());
        }
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
            let page = match self.request("tools/list", params, &[], &quiet).await {
                // Not every server has tools.
                Err(McpError::Rpc { code: -32601, .. }) => break,
                page => page?,
            };
            tools.extend(page["tools"].as_array().into_iter().flatten().filter_map(|tool| self.read_tool(tool)));
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        let tools: Arc<[ToolInfo]> = tools.into();
        *known = Some((Instant::now(), tools.clone()));
        Ok(tools)
    }

    fn read_tool(&self, tool: &Value) -> Option<ToolInfo> {
        let schema = &tool["inputSchema"];
        let mirrored = match &self.transport {
            // The specification wants tools with wrong annotations left out.
            Transport::Http(_) if self.modern => headers::mirrored(schema).ok()?,
            _ => Mirrored::new(),
        };
        let annotations = &tool["annotations"];
        let title = tool["title"].as_str().or_else(|| annotations["title"].as_str());
        Some(ToolInfo {
            name: tool["name"].as_str().filter(|name| !name.is_empty())?.to_owned(),
            title: title.map(|title| tidy(title, 100)).filter(|title| !title.is_empty()),
            description: tool["description"].as_str().unwrap_or_default().trim().to_owned(),
            schema: if schema.is_object() { schema.clone() } else { json!({"type": "object"}) },
            read_only: annotations["readOnlyHint"] == true,
            mirrored,
        })
    }

    pub async fn call(&self, tool: &str, arguments: &Value, progress: Progress<'_>) -> Result<Value, McpError> {
        let mut renewed = false;
        let mut state = None;
        let mut rounds = 0;
        loop {
            // The list says which arguments have to be repeated in headers.
            let mirrored = match &self.transport {
                Transport::Http(_) if self.modern => {
                    let tools = self.tools().await?;
                    tools.iter().find(|known| known.name == tool).map(|known| known.mirrored.clone())
                }
                _ => None,
            };
            let headers = headers::for_call(&mirrored.unwrap_or_default(), arguments);
            let mut params = json!({"name": tool, "arguments": arguments});
            if let Some(state) = &state {
                params["requestState"] = json!(state);
            }
            let result = match self.request("tools/call", params, &headers, progress).await {
                Err(McpError::Rpc { code: code::HEADER_MISMATCH, .. }) if !renewed => {
                    *self.tools.lock().await = None;
                    renewed = true;
                    continue;
                }
                Err(McpError::Rpc { code: code::MISSING_CAPABILITY, .. }) => return Err(needs_more()),
                result => result?,
            };
            if result["resultType"] != "input_required" {
                return Ok(result);
            }
            rounds += 1;
            let asks = result["inputRequests"].as_object().is_some_and(|requests| !requests.is_empty());
            match result["requestState"].as_str() {
                Some(next) if !asks && rounds < MAX_ROUNDS => state = Some(next.to_owned()),
                _ => return Err(needs_more()),
            }
        }
    }
}

fn needs_more() -> McpError {
    McpError::Other("wants to ask the user something, which KosmoKrator can't do for it".to_owned())
}

/// Goes with every request of the protocol without sessions.
fn about_us() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN,
        "io.modelcontextprotocol/clientInfo": program(),
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

fn hello() -> Value {
    json!({"protocolVersion": LEGACY[0], "capabilities": {}, "clientInfo": program()})
}

/// Whether a discovery says that the server speaks the newer protocol.
fn is_modern(discovery: &Result<Value, McpError>) -> bool {
    let versions = match discovery {
        Ok(about) => &about["supportedVersions"],
        Err(McpError::Rpc { code: code::UNSUPPORTED_VERSION, data, .. }) => &data["supported"],
        Err(_) => return false,
    };
    versions.as_array().is_some_and(|versions| versions.iter().any(|version| version == MODERN))
}

fn check_version(about: &Value) -> Result<&str, McpError> {
    let version = about["protocolVersion"].as_str().unwrap_or_default();
    if LEGACY.contains(&version) {
        return Ok(version);
    }
    Err(McpError::Other(format!("speaks version {:?} of the protocol, which is not supported", tidy(version, 40))))
}

/// Finds out which protocol a server on this machine speaks. Older ones may
/// refuse the question, ignore it or even stop because of it.
async fn greet(start: impl Fn() -> Result<Stdio, McpError>, limit: Duration) -> Result<(Stdio, bool, Value), McpError> {
    let mut server = start()?;
    let (discovery, early) = {
        let discover = server.request("server/discover", json!({"_meta": about_us()}), limit, &quiet);
        tokio::pin!(discover);
        match timeout(PROBE, &mut discover).await {
            Ok(discovery) => (discovery, None),
            // Perhaps it is just slow to start: ask both ways and see.
            Err(_) => {
                let initialize = server.request("initialize", hello(), limit, &quiet);
                tokio::pin!(initialize);
                tokio::select! {
                    Ok(about) = &mut initialize => (Err(McpError::Timeout(PROBE)), Some(about)),
                    discovery = &mut discover => {
                        let early = if is_modern(&discovery) { None } else { initialize.await.ok() };
                        (discovery, early)
                    }
                }
            }
        }
    };
    if is_modern(&discovery) {
        return Ok((server, true, discovery.unwrap_or_default()));
    }
    let about = match early {
        Some(about) => about,
        None => {
            if server.is_closed() {
                server = start()?;
            }
            server.request("initialize", hello(), limit, &quiet).await?
        }
    };
    check_version(&about)?;
    server.notify("notifications/initialized");
    Ok((server, false, about))
}

async fn greet_http(http: &Http, limit: Duration) -> Result<(bool, Value), McpError> {
    http.set_version(MODERN);
    let discovery = http.request("server/discover", json!({"_meta": about_us()}), &[], limit, &quiet).await;
    if is_modern(&discovery) {
        return Ok((true, discovery.unwrap_or_default()));
    }
    if let Err(error @ (McpError::NeedsLogin { .. } | McpError::Net(_) | McpError::Timeout(_))) = discovery {
        return Err(error);
    }
    http.set_version("");
    let about = http.request("initialize", hello(), &[], limit, &quiet).await?;
    http.set_version(check_version(&about)?);
    http.notify("notifications/initialized", json!({})).await?;
    Ok((false, about))
}
