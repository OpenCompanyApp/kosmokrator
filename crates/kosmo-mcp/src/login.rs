//! OAuth for servers that want one, as the MCP specification describes it.

use kosmo_login::{
    Callback, LoginError, Pkce, Tokens, Vault, callback,
    callback::{Fields, field},
    now,
    oauth::{query, random, refusal, request_tokens, send},
};
use kosmo_net::{HttpClient, Request, http::Uri};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LoginOptions;

const GROUP: &str = "mcp";
/// Renews a token this many seconds before it ends.
const MARGIN: i64 = 60;

/// What is kept of a login. It belongs to the address of the server, so that a
/// server with the same name somewhere else never gets the token.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    issuer: String,
    token_endpoint: String,
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    /// Whether the secret goes in a header.
    #[serde(default)]
    basic: bool,
    resource: String,
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

/// What a server says when it refuses a request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Challenge {
    pub metadata: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
}

/// Forgets the login for an address. Returns whether there was one.
pub fn forget(vault: &Vault, url: &str) -> Result<bool, LoginError> {
    Ok(vault.set(GROUP, url, None::<&Value>)?)
}

/// The login for one server.
#[derive(Clone)]
pub(crate) struct Login {
    pub http: HttpClient,
    pub vault: Vault,
    pub url: String,
}

impl Login {
    fn saved(&self) -> Result<Option<Saved>, LoginError> {
        Ok(self.vault.get(GROUP, &self.url)?)
    }

    /// A token that should work, or `None` when somebody has to log in first.
    /// `rejected` is one that the server didn't accept.
    pub async fn token(&self, rejected: Option<&str>) -> Result<Option<String>, LoginError> {
        let usable = |saved: &Saved| {
            Some(&*saved.access_token) != rejected && saved.expires_at.is_none_or(|end| end > now() + MARGIN)
        };
        let Some(saved) = self.saved()? else { return Ok(None) };
        if usable(&saved) {
            return Ok(Some(saved.access_token));
        }
        let lock = self.vault.renewing().await?;
        // Another process may have been faster.
        let Some(saved) = self.saved()? else { return Ok(None) };
        if usable(&saved) {
            return Ok(Some(saved.access_token));
        }
        // Goes on by itself, because the new refresh token has to be saved even
        // when nobody waits for this any more.
        let login = self.clone();
        let renewal = tokio::spawn(async move {
            let _lock = lock;
            login.renew(saved).await
        });
        renewal.await.map_err(|error| LoginError::Unexpected(error.to_string()))?
    }

    async fn renew(&self, saved: Saved) -> Result<Option<String>, LoginError> {
        let Some(refresh_token) = saved.refresh_token.clone() else { return Ok(None) };
        let fields =
            [("grant_type", "refresh_token"), ("refresh_token", &*refresh_token), ("resource", &*saved.resource)];
        match self.ask(&saved, &fields).await {
            Ok(tokens) => {
                let new = with_tokens(saved, tokens);
                self.vault.set(GROUP, &self.url, Some(&new))?;
                Ok(Some(new.access_token))
            }
            Err(LoginError::Refused { code, .. }) if ["invalid_grant", "invalid_client"].contains(&&*code) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn ask(&self, saved: &Saved, fields: &[(&str, &str)]) -> Result<Tokens, LoginError> {
        let mut fields = fields.to_vec();
        let secret = saved.client_secret.as_deref();
        let basic = secret.filter(|_| saved.basic).map(|secret| (&*saved.client_id, secret));
        if basic.is_none() {
            fields.push(("client_id", &saved.client_id));
            fields.extend(secret.map(|secret| ("client_secret", secret)));
        }
        request_tokens(&self.http, &saved.token_endpoint, &fields, basic).await
    }

    /// Finds out where to log in and prepares it.
    pub async fn begin(self, options: &LoginOptions, challenge: Option<Challenge>) -> Result<Pending, LoginError> {
        let challenge = challenge.unwrap_or_default();
        let resource = self.resource_metadata(challenge.metadata.as_deref()).await?;
        let own = own_resource(&self.url);
        let name = match resource["resource"].as_str() {
            Some(name) if covers(name, &self.url) => name.to_owned(),
            Some(name) => {
                return Err(LoginError::Unexpected(format!("the server says it is another one: {}", short(name))));
            }
            None => own,
        };
        let issuer = resource["authorization_servers"][0].as_str().map(str::to_owned);
        let issuer = issuer.unwrap_or_else(|| origin(&self.url).to_owned());
        let server = self.server_metadata(&issuer).await?;

        let endpoint = |name: &str| {
            let address = server[name].as_str().filter(|address| is_safe(address)).map(str::to_owned);
            address.ok_or_else(|| LoginError::Unexpected(format!("{} has no usable {name}", short(&issuer))))
        };
        let (authorize, token_endpoint) = (endpoint("authorization_endpoint")?, endpoint("token_endpoint")?);
        if !list(&server["code_challenge_methods_supported"]).contains(&"S256") {
            return Err(LoginError::Unexpected(format!("{} has no secure login (PKCE)", short(&issuer))));
        }

        let mut scopes: Vec<String> = Vec::new();
        let mut add = |more: &str| {
            for scope in more.split_whitespace() {
                if !scopes.iter().any(|known| known == scope) {
                    scopes.push(scope.to_owned());
                }
            }
        };
        match (&options.scopes, &challenge.scope) {
            (Some(scopes), _) => add(scopes),
            (None, Some(scopes)) => {
                add(self.saved()?.and_then(|saved| saved.scope).as_deref().unwrap_or_default());
                add(scopes);
            }
            (None, None) => list(&resource["scopes_supported"]).into_iter().for_each(&mut add),
        }
        if list(&server["scopes_supported"]).contains(&"offline_access") {
            add("offline_access");
        }
        let scope = Some(scopes.join(" ")).filter(|scopes| !scopes.is_empty());

        let listening = Callback::listen(&[options.port.unwrap_or(0)], "/callback").await;
        let callback = listening
            .map_err(|error| LoginError::Unexpected(format!("the port for the login can't be used: {error}")))?;
        let methods = list(&server["token_endpoint_auth_methods_supported"]);
        let prefers_basic = methods.is_empty() || methods.contains(&"client_secret_basic");
        let (client_id, client_secret, basic) = match &options.client_id {
            Some(id) => (id.clone(), options.client_secret.clone(), prefers_basic),
            None => self.register(&server, &callback.address(), scope.as_deref()).await?,
        };

        let (pkce, state) = (Pkce::new(), random());
        let redirect = callback.address();
        let mut fields = vec![
            ("response_type", "code"),
            ("client_id", &*client_id),
            ("redirect_uri", &*redirect),
            ("code_challenge", &*pkce.challenge),
            ("code_challenge_method", "S256"),
            ("state", &*state),
            ("resource", &*name),
        ];
        fields.extend(scope.as_deref().map(|scope| ("scope", scope)));
        let separator = if authorize.contains('?') { '&' } else { '?' };
        let address = format!("{authorize}{separator}{}", query(&fields));
        let names_itself = server["authorization_response_iss_parameter_supported"] == true;
        Ok(Pending {
            address,
            redirect,
            state,
            verifier: pkce.verifier,
            callback,
            names_itself,
            saved: Saved {
                issuer: server["issuer"].as_str().unwrap_or(&issuer).to_owned(),
                token_endpoint,
                client_id,
                client_secret,
                basic,
                resource: name,
                access_token: String::new(),
                refresh_token: None,
                expires_at: None,
                scope,
            },
            login: self,
        })
    }

    async fn resource_metadata(&self, named: Option<&str>) -> Result<Value, LoginError> {
        let (origin, path) = (origin(&self.url), path(&self.url));
        let mut places = Vec::new();
        if let Some(named) = named {
            if !is_safe(named) && self::origin(named) != origin {
                return Err(LoginError::Unexpected("the server names an insecure address for its login".to_owned()));
            }
            places.push(named.to_owned());
        } else {
            let known = format!("{origin}/.well-known/oauth-protected-resource");
            if path != "/" {
                places.push(format!("{known}{path}"));
            }
            places.push(known);
        }
        for place in places {
            let (status, body) = self.fetch(&place).await?;
            if status == 200 && body.is_object() {
                return Ok(body);
            }
        }
        // Servers of 2025-03-26 are their own authorization server.
        Ok(Value::Null)
    }

    async fn server_metadata(&self, issuer: &str) -> Result<Value, LoginError> {
        if !is_safe(issuer) {
            return Err(LoginError::Unexpected(format!("the login at {} is not secure", short(issuer))));
        }
        let (origin, path) = (origin(issuer), path(issuer).trim_end_matches('/'));
        let mut places = vec![
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
        ];
        if !path.is_empty() {
            places.push(format!("{origin}{path}/.well-known/openid-configuration"));
        }
        for place in places {
            let (status, body) = self.fetch(&place).await?;
            if status != 200 || !body.is_object() {
                continue;
            }
            // Only the slash at the end may differ, which many get wrong.
            let named = body["issuer"].as_str().unwrap_or_default();
            if named.trim_end_matches('/') != issuer.trim_end_matches('/') {
                let problem = format!("{} describes the login of {}", short(issuer), short(named));
                return Err(LoginError::Unexpected(problem));
            }
            return Ok(body);
        }
        Err(LoginError::Unexpected(format!("{} doesn't say how to log in", short(issuer))))
    }

    async fn fetch(&self, url: &str) -> Result<(u16, Value), LoginError> {
        send(&self.http, Request::get(url).header("accept", "application/json")?).await
    }

    /// Introduces this program to a server that doesn't know it yet.
    async fn register(
        &self,
        server: &Value,
        redirect: &str,
        scope: Option<&str>,
    ) -> Result<(String, Option<String>, bool), LoginError> {
        let Some(endpoint) = server["registration_endpoint"].as_str().filter(|address| is_safe(address)) else {
            return Err(LoginError::Unexpected(
                "the server only knows applications that were registered by hand; register one and put its id in \
                 `oauth.clientId` of the server's settings, with `oauth.callbackPort`"
                    .to_owned(),
            ));
        };
        let mut body = json!({
            "client_name": "KosmoKrator",
            "redirect_uris": [redirect],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "application_type": "native",
        });
        if let Some(scope) = scope {
            body["scope"] = json!(scope);
        }
        let request = Request::post_json(endpoint, &body).header("accept", "application/json")?;
        let (status, answer) = send(&self.http, request).await?;
        let id = answer["client_id"].as_str().filter(|_| (200..300).contains(&status));
        let id = id.ok_or_else(|| refusal(status, &answer))?;
        let secret = answer["client_secret"].as_str().filter(|secret| !secret.is_empty()).map(str::to_owned);
        let basic = answer["token_endpoint_auth_method"] == "client_secret_basic";
        Ok((id.to_owned(), secret, basic))
    }
}

/// A login that waits for the user.
pub struct Pending {
    /// The page to visit.
    pub address: String,
    redirect: String,
    state: String,
    verifier: String,
    callback: Callback,
    names_itself: bool,
    saved: Saved,
    login: Login,
}

impl Pending {
    /// Waits for the browser, or for the address it ended up at when that was
    /// another machine and the user copies it.
    pub async fn finish(self, pasted: impl Future<Output = String>) -> Result<(), LoginError> {
        let Self { redirect, state, verifier, callback, names_itself, saved, login, .. } = self;
        let fields = tokio::select! {
            fields = callback.wait(&state) => fields?,
            pasted = pasted => Callback::pasted(&pasted, &state)?,
        };
        let code = accept(&fields, &saved.issuer, names_itself)?;
        let request = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &*redirect),
            ("code_verifier", &*verifier),
            ("resource", &*saved.resource),
        ];
        let tokens = login.ask(&saved, &request).await?;
        login.vault.set(GROUP, &login.url, Some(&with_tokens(saved, tokens)))?;
        Ok(())
    }
}

/// Makes sure that the answer comes from the server that was asked (RFC 9207).
fn accept<'a>(fields: &'a Fields, issuer: &str, names_itself: bool) -> Result<&'a str, LoginError> {
    match field(fields, "iss") {
        Some(named) if named != issuer => Err(LoginError::Unexpected("the answer came from another server".to_owned())),
        None if names_itself => Err(LoginError::Unexpected("the answer doesn't say who it is from".to_owned())),
        _ => callback::code(fields),
    }
}

fn with_tokens(saved: Saved, tokens: Tokens) -> Saved {
    Saved {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token.or(saved.refresh_token),
        expires_at: tokens.expires_in.map(|seconds| now() + seconds),
        scope: tokens.scope.or(saved.scope),
        ..saved
    }
}

impl Challenge {
    /// Reads a `WWW-Authenticate` header.
    pub fn read(header: &str) -> Self {
        let mut challenge = Self::default();
        let start = header.to_ascii_lowercase().find("bearer").map_or(0, |start| start + "bearer".len());
        let mut rest = &header[start..];
        while let Some((name, value)) = rest.split_once('=') {
            let name = name.rsplit([',', ' ']).next().unwrap_or_default().trim();
            let (value, after) = match value.strip_prefix('"') {
                Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
                None => value.split_at(value.find([',', ' ']).unwrap_or(value.len())),
            };
            let field = match name.to_ascii_lowercase().as_str() {
                "resource_metadata" => Some(&mut challenge.metadata),
                "scope" => Some(&mut challenge.scope),
                "error" => Some(&mut challenge.error),
                _ => None,
            };
            if let Some(field) = field {
                *field = Some(value.to_owned());
            }
            rest = after;
        }
        challenge
    }
}

fn list(value: &Value) -> Vec<&str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn short(text: &str) -> String {
    crate::tidy(text, 120)
}

/// `https://host:port`, without a slash.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |start| start + 3);
    &url[..url[start..].find(['/', '?', '#']).map_or(url.len(), |end| start + end)]
}

/// The path of an address, `/` when there is none.
fn path(url: &str) -> &str {
    let path = &url[origin(url).len()..];
    match &path[..path.find(['?', '#']).unwrap_or(path.len())] {
        "" => "/",
        path => path,
    }
}

fn own_resource(url: &str) -> String {
    url.split('#').next().unwrap_or(url).trim_end_matches('/').to_owned()
}

/// Whether a token for `resource` is meant for this address too.
fn covers(resource: &str, url: &str) -> bool {
    let (outer, inner) = (path(resource).trim_end_matches('/'), path(url).trim_end_matches('/'));
    origin(resource).eq_ignore_ascii_case(origin(url))
        && inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Tokens only travel encrypted, or stay on this machine.
fn is_safe(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else { return false };
    let host = uri.host().unwrap_or_default();
    match uri.scheme_str() {
        Some("https") => !host.is_empty(),
        Some("http") => ["localhost", "127.0.0.1", "[::1]"].contains(&host),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_challenges() {
        let header = r#"Bearer realm="a, b", error="insufficient_scope", scope="files:read files:write", resource_metadata="https://x.example/.well-known/oauth-protected-resource?a=b""#;
        let challenge = Challenge::read(header);
        assert_eq!(challenge.scope.as_deref(), Some("files:read files:write"));
        assert_eq!(challenge.error.as_deref(), Some("insufficient_scope"));
        assert!(challenge.metadata.unwrap().ends_with("resource?a=b"));
        assert_eq!(Challenge::read("Bearer scope=read, error=x").scope.as_deref(), Some("read"));
        assert_eq!(Challenge::read("Bearer"), Challenge::default());
        assert_eq!(Challenge::read(""), Challenge::default());
    }

    #[test]
    fn takes_addresses_apart() {
        assert_eq!(
            (origin("https://x.example:1/a/b?c"), path("https://x.example:1/a/b?c")),
            ("https://x.example:1", "/a/b")
        );
        assert_eq!((origin("https://x.example?q"), path("https://x.example?q")), ("https://x.example", "/"));
        assert!(
            covers("https://x.example", "https://x.example/mcp")
                && covers("https://x.example/mcp/", "https://x.example/mcp")
        );
        assert!(
            !covers("https://x.example/m", "https://x.example/mcp")
                && !covers("https://y.example", "https://x.example")
        );
        assert!(is_safe("https://x.example/a") && is_safe("http://127.0.0.1:80/a") && is_safe("http://[::1]:1/"));
        assert!(!is_safe("http://x.example") && !is_safe("http://localhost.evil.example") && !is_safe("file:///a"));
    }

    #[test]
    fn answers_of_other_servers_are_refused() {
        let fields = |pairs: &[(&str, &str)]| -> Fields {
            pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
        };
        let good = fields(&[("code", "c"), ("iss", "https://a")]);
        assert_eq!(accept(&good, "https://a", true).unwrap(), "c");
        assert!(accept(&good, "https://a/", false).is_err());
        assert!(accept(&fields(&[("code", "c")]), "https://a", true).is_err());
        assert_eq!(accept(&fields(&[("code", "c")]), "https://a", false).unwrap(), "c");
        let wrong = fields(&[("error", "x"), ("error_description", "visit evil"), ("iss", "https://b")]);
        assert!(!accept(&wrong, "https://a", false).unwrap_err().to_string().contains("evil"));
    }
}
