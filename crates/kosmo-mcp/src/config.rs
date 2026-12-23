//! Server definitions, as KosmoKrator, Claude Code, Cursor and VS Code write them.

use std::{env, path::Path, time::Duration};

use kosmo_login::Vault;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// Where the vault has secrets for the settings of servers.
pub const SECRETS: &str = "secrets";

/// One server from a config file. Its values can still have `${NAME}` in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub kind: Kind,
    pub enabled: bool,
    /// How long one call may take.
    pub timeout: Option<Duration>,
    pub login: LoginOptions,
    /// Values are meant as they are, so nothing is filled in.
    pub literal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Stdio {
        command: String,
        arguments: Vec<String>,
        environment: Vec<(String, String)>,
    },
    Http {
        url: String,
        headers: Vec<(String, String)>,
    },
    /// Something that can't be used, and why.
    Unusable(String),
}

/// For servers whose login needs an application that was registered by hand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginOptions {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub scopes: Option<String>,
    pub port: Option<u16>,
}

/// Reads the servers of a config file. Both `mcpServers` and `servers` are in use.
pub fn parse(content: &[u8]) -> Result<Vec<Definition>, String> {
    let value: Value = serde_json::from_slice(content).map_err(|error| error.to_string())?;
    let servers = value["mcpServers"].as_object().or_else(|| value["servers"].as_object());
    Ok(servers.into_iter().flatten().map(|(name, value)| Definition::read(name, value)).collect())
}

impl Definition {
    pub fn read(name: &str, value: &Value) -> Self {
        let text = |names: &[&str]| {
            names.iter().find_map(|name| value[name].as_str()).filter(|text| !text.is_empty()).map(str::to_owned)
        };
        let pairs = |names: &[&str]| {
            let map = names.iter().find_map(|name| value[name].as_object());
            map.into_iter().flatten().map(|(name, value)| (name.clone(), plain(value))).collect::<Vec<_>>()
        };
        let (url, command) = (text(&["url", "serverUrl"]), text(&["command"]));
        let kind = text(&["type", "transport"]).filter(|kind| kind != "local");
        let kind = kind.unwrap_or_else(|| if url.is_some() { "http" } else { "stdio" }.to_owned());
        let kind = match (&*kind, command, url) {
            ("stdio", Some(command), _) => Kind::Stdio {
                command,
                arguments: value["args"].as_array().into_iter().flatten().map(plain).collect(),
                environment: pairs(&["env", "environment"]),
            },
            ("stdio", None, _) => Kind::Unusable("it has no command".to_owned()),
            ("http" | "streamable-http" | "streamableHttp" | "sse", _, Some(url)) => {
                Kind::Http { url, headers: pairs(&["headers"]) }
            }
            ("http" | "streamable-http" | "streamableHttp" | "sse", _, None) => {
                Kind::Unusable("it has no url".to_owned())
            }
            (other, ..) => Kind::Unusable(format!("its type {other:?} is not supported")),
        };
        let seconds = ["timeout", "timeoutSeconds"].iter().find_map(|name| value[name].as_u64());
        let oauth = &value["oauth"];
        let option = |name: &str| oauth[name].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
        Self {
            name: name.to_owned(),
            kind,
            enabled: match &value["enabled"] {
                Value::Null => value["disabled"] != true,
                Value::Bool(enabled) => *enabled,
                other => matches!(other.as_str(), Some("true" | "on")),
            },
            timeout: seconds.filter(|seconds| *seconds > 0).map(Duration::from_secs),
            login: LoginOptions {
                client_id: option("clientId"),
                client_secret: option("clientSecret"),
                scopes: option("scopes"),
                port: oauth["callbackPort"].as_u64().and_then(|port| u16::try_from(port).ok()),
            },
            literal: false,
        }
    }

    /// The definition as it is written to a config file.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        let pairs =
            |pairs: &[(String, String)]| pairs.iter().cloned().map(|(name, text)| (name, json!(text))).collect();
        match &self.kind {
            Kind::Stdio { command, arguments, environment } => {
                map.insert("command".to_owned(), json!(command));
                if !arguments.is_empty() {
                    map.insert("args".to_owned(), json!(arguments));
                }
                if !environment.is_empty() {
                    map.insert("env".to_owned(), Value::Object(pairs(environment)));
                }
            }
            Kind::Http { url, headers } => {
                map.insert("type".to_owned(), json!("http"));
                map.insert("url".to_owned(), json!(url));
                if !headers.is_empty() {
                    map.insert("headers".to_owned(), Value::Object(pairs(headers)));
                }
            }
            Kind::Unusable(_) => {}
        }
        if !self.enabled {
            map.insert("enabled".to_owned(), json!(false));
        }
        if let Some(timeout) = self.timeout.filter(|timeout| timeout.as_secs() != 30) {
            map.insert("timeout".to_owned(), json!(timeout.as_secs()));
        }
        let mut oauth = Map::new();
        let LoginOptions { client_id, client_secret, scopes, port } = &self.login;
        for (name, text) in [("clientId", client_id), ("clientSecret", client_secret), ("scopes", scopes)] {
            oauth.extend(text.as_ref().map(|text| (name.to_owned(), json!(text))));
        }
        oauth.extend(port.map(|port| ("callbackPort".to_owned(), json!(port))));
        if !oauth.is_empty() {
            map.insert("oauth".to_owned(), Value::Object(oauth));
        }
        Value::Object(map)
    }

    /// Changes with everything that matters for what the server can do. The PHP
    /// version computes the same one, so what was trusted there stays trusted.
    pub fn fingerprint(&self) -> String {
        Sha256::digest(self.to_json().to_string()).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// What runs or where it goes, in one line.
    pub fn summary(&self) -> String {
        match &self.kind {
            Kind::Stdio { command, arguments, .. } => {
                std::iter::once(command).chain(arguments).map(String::as_str).collect::<Vec<_>>().join(" ")
            }
            Kind::Http { url, .. } => url.clone(),
            Kind::Unusable(problem) => problem.clone(),
        }
    }

    /// Fills in variables and secrets. `project` stands for `${workspaceFolder}`.
    pub(crate) fn resolve(&self, project: &Path, vault: &Vault) -> Result<Kind, String> {
        if self.literal && !matches!(self.kind, Kind::Unusable(_)) {
            return Ok(self.kind.clone());
        }
        let value = |name: &str| match name.strip_prefix("KOSMO_SECRET:") {
            Some(secret) => vault.get(SECRETS, secret).ok().flatten(),
            None => env::var(name).ok(),
        };
        let fill = |text: &str| match text.strip_prefix("@secret:") {
            Some(secret) => fill(&format!("${{KOSMO_SECRET:{secret}}}"), project, value),
            None => fill(text, project, value),
        };
        let pairs = |pairs: &[(String, String)]| {
            pairs.iter().map(|(name, text)| Ok((name.clone(), fill(text)?))).collect::<Result<Vec<_>, String>>()
        };
        Ok(match &self.kind {
            Kind::Stdio { command, arguments, environment } => Kind::Stdio {
                command: fill(command)?,
                arguments: arguments.iter().map(|text| fill(text)).collect::<Result<_, _>>()?,
                environment: pairs(environment)?,
            },
            Kind::Http { url, headers } => Kind::Http { url: fill(url)?, headers: pairs(headers)? },
            Kind::Unusable(problem) => return Err(problem.clone()),
        })
    }
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null | Value::Bool(false) => String::new(),
        Value::Bool(true) => "1".to_owned(),
        other => other.to_string(),
    }
}

/// Knows `${NAME}`, `${NAME:-otherwise}`, `${env:NAME}` and `$NAME`.
fn fill(text: &str, project: &Path, variable: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        result.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        if let Some(inner) = rest.strip_prefix('{') {
            let Some(end) = inner.find('}') else {
                result.push('$');
                continue;
            };
            let (name, otherwise) = match inner[..end].split_once(":-") {
                Some((name, otherwise)) => (name, Some(otherwise)),
                None => (&inner[..end], None),
            };
            let value = match name {
                "workspaceFolder" => Some(project.display().to_string()),
                "userHome" => variable("HOME"),
                name if name.starts_with("input:") => None,
                name => variable(name.strip_prefix("env:").unwrap_or(name)).filter(|value| !value.is_empty()),
            };
            let value = value.or_else(|| otherwise.map(str::to_owned));
            result.push_str(&value.ok_or_else(|| format!("it needs a value for ${{{name}}}, which is not set"))?);
            rest = &inner[end + 1..];
            continue;
        }
        let length = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
        let name = &rest[..length];
        match variable(name).filter(|_| !name.starts_with(|c: char| c.is_ascii_digit())) {
            Some(value) if !name.is_empty() => result.push_str(&value),
            _ => {
                result.push('$');
                result.push_str(name);
            }
        }
        rest = &rest[length..];
    }
    result.push_str(rest);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_others_write() {
        let servers = parse(
            br#"{"mcpServers": {
                "files": {"command": "npx", "args": ["-y", "server", 1], "env": {"A": "b"}, "timeout": 60},
                "web": {"type": "http", "url": "https://x.example/mcp", "headers": {"X": "1"}, "enabled": "false"},
                "cursor": {"serverUrl": "https://y.example"},
                "off": {"command": "x", "disabled": true},
                "odd": {"type": "ws", "url": "wss://z.example"},
                "empty": {}
            }}"#,
        )
        .unwrap();
        let find = |name: &str| servers.iter().find(|server| server.name == name).unwrap();
        assert_eq!(find("files").summary(), "npx -y server 1");
        assert_eq!(find("files").timeout, Some(Duration::from_secs(60)));
        assert!(!find("web").enabled && !find("off").enabled && find("cursor").enabled);
        assert!(matches!(&find("cursor").kind, Kind::Http { url, .. } if url == "https://y.example"));
        assert!(matches!(find("odd").kind, Kind::Unusable(_)) && matches!(find("empty").kind, Kind::Unusable(_)));
        assert_eq!(Definition::read("files", &find("files").to_json()), *find("files"));
        assert_eq!(parse(br#"{"servers": {"a": {"command": "b"}}}"#).unwrap().len(), 1);
        assert!(parse(b"{}").unwrap().is_empty() && parse(b"{").is_err());
    }

    #[test]
    fn fingerprints_match_the_php_version() {
        let fingerprint = |value: Value| Definition::read("x", &value).fingerprint();
        // Made with McpPermissionEvaluator::fingerprint().
        let local = json!({"command": "npx", "args": ["-y", "@a/b", "é"], "env": {"K": "${K}"}, "timeout": 30});
        assert_eq!(fingerprint(local), "85b0668353748590cd925b21844e351d76f61234d8443735133351f59c667f8e");
        let remote = json!({"url": "https://x.example/mcp", "headers": {"A": "b"}, "timeout": 5, "enabled": false});
        assert_eq!(fingerprint(remote), "be1278a354ff4e9d002935168f59723f0a9e513145684164002a370e6f3ca2b1");
    }

    #[test]
    fn variables_are_filled_in() {
        let variable = |name: &str| match name {
            "KEY" => Some("secret".to_owned()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };
        let fill = |text: &str| fill(text, Path::new("/p"), variable);
        assert_eq!(fill("Bearer ${KEY}/${env:KEY}-$KEY.").unwrap(), "Bearer secret/secret-secret.");
        assert_eq!(fill("${NO:-a b}${EMPTY:-c}").unwrap(), "a bc");
        assert_eq!(fill("${workspaceFolder}/x").unwrap(), "/p/x");
        assert_eq!(fill("$NO costs $5, ${open").unwrap(), "$NO costs $5, ${open");
        assert!(fill("${NO}").unwrap_err().contains("${NO}"));
        assert!(fill("${input:key}").is_err());
    }
}
