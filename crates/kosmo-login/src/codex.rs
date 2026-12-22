//! The ChatGPT login that Codex uses, so that a subscription can be used here too.

use std::time::Duration;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use kosmo_net::{HttpClient, Request, http::Method};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Callback, LoginError, Pkce, Tokens, Vault, callback, now,
    oauth::{query, random, refusal, request_tokens, send},
};

const ISSUER: &str = "https://auth.openai.com";
const CLIENT: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const SCOPES: &str = "openid profile email offline_access";
/// The only ports that OpenAI accepts for this client.
const PORTS: [u16; 2] = [1455, 1457];
/// Renews a token this many seconds before it ends.
const MARGIN: i64 = 60;
const DEVICE_PATIENCE: Duration = Duration::from_secs(15 * 60);

/// Says in requests which program is asking.
pub const ORIGINATOR: &str = "kosmokrator";

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub access_token: String,
    pub refresh_token: String,
    /// Seconds since 1970.
    pub expires_at: i64,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
}

#[derive(Clone)]
pub struct Codex {
    http: HttpClient,
    vault: Vault,
    issuer: String,
}

/// A login that waits for the browser on this machine.
pub struct BrowserLogin {
    codex: Codex,
    callback: Callback,
    address: String,
    pkce: Pkce,
    state: String,
}

/// A login with a code that can be entered on any device.
pub struct DeviceLogin {
    codex: Codex,
    device: String,
    pub code: String,
    pub address: String,
    interval: Duration,
}

impl Codex {
    pub fn new(http: HttpClient, vault: Vault) -> Self {
        // For tests with a stand-in.
        let issuer = std::env::var("KOSMO_CODEX_ISSUER").ok().filter(|issuer| !issuer.is_empty());
        let issuer = issuer.unwrap_or_else(|| ISSUER.to_owned());
        Self { http, vault, issuer: issuer.trim_end_matches('/').to_owned() }
    }

    /// The account that is signed in, without checking whether it still works.
    pub fn account(&self) -> Result<Option<Account>, LoginError> {
        Ok(self.vault.get("login", "codex")?)
    }

    /// Forgets the account, and tells OpenAI so. Returns whether there was one.
    pub async fn log_out(&self) -> Result<bool, LoginError> {
        let Some(account) = self.account()? else { return Ok(false) };
        self.vault.set("login", "codex", None::<&Account>)?;
        let body = json!({"token": account.refresh_token, "token_type_hint": "refresh_token", "client_id": CLIENT});
        // Without network the login just ends on its own later.
        let request = Request::post_json(format!("{}/oauth/revoke", self.issuer), &body);
        let _ = tokio::time::timeout(Duration::from_secs(10), self.http.send(request)).await;
        Ok(true)
    }

    pub async fn log_in_with_browser(&self) -> Result<BrowserLogin, LoginError> {
        // A stand-in takes any port, so that nothing gets in the way.
        let ports = if self.issuer == ISSUER { &PORTS[..] } else { &[0] };
        let callback = Callback::listen(ports, "/auth/callback").await.map_err(|error| {
            LoginError::Unexpected(format!(
                "the ports {} and {} are not free ({error}); another login may be waiting",
                PORTS[0], PORTS[1]
            ))
        })?;
        let (pkce, state) = (Pkce::new(), random());
        let fields = query(&[
            ("response_type", "code"),
            ("client_id", CLIENT),
            ("redirect_uri", &callback.address()),
            ("scope", SCOPES),
            ("code_challenge", &pkce.challenge),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("state", &state),
            ("originator", ORIGINATOR),
        ]);
        let address = format!("{}/oauth/authorize?{fields}", self.issuer);
        Ok(BrowserLogin { codex: self.clone(), callback, address, pkce, state })
    }

    pub async fn log_in_with_code(&self) -> Result<DeviceLogin, LoginError> {
        let (status, body) = self.accounts("deviceauth/usercode", &json!({"client_id": CLIENT})).await?;
        if status == 404 {
            return Err(LoginError::Unexpected("login with a code is turned off; use the browser".to_owned()));
        }
        let text = |names: &[&str]| names.iter().find_map(|name| body[name].as_str()).map(str::to_owned);
        let (Some(device), Some(code)) = (text(&["device_auth_id"]), text(&["user_code", "usercode"])) else {
            return Err(refusal(status, &body));
        };
        let interval = body["interval"].as_u64().or_else(|| body["interval"].as_str()?.trim().parse().ok());
        Ok(DeviceLogin {
            codex: self.clone(),
            device,
            code,
            address: format!("{}/codex/device", self.issuer),
            interval: Duration::from_secs(interval.unwrap_or(5).clamp(1, 60)),
        })
    }

    /// The account with a token that works, renewed when it is about to end or
    /// when the server no longer accepted `rejected`.
    pub async fn fresh(&self, rejected: Option<&str>) -> Result<Account, LoginError> {
        let usable =
            |account: &Account| account.expires_at > now() + MARGIN && Some(&*account.access_token) != rejected;
        let account = self.account()?.ok_or_else(signed_out)?;
        if usable(&account) {
            return Ok(account);
        }
        let _lock = self.vault.renewing().await?;
        // Another process may have been faster.
        let account = self.account()?.ok_or_else(signed_out)?;
        if usable(&account) {
            return Ok(account);
        }
        // A refresh token works once. When the caller gives up halfway, the new
        // one must still be saved, so this goes on by itself.
        let codex = self.clone();
        let renewal = tokio::spawn(async move {
            let _lock = _lock;
            codex.renew(account).await
        });
        renewal.await.map_err(|error| LoginError::Unexpected(error.to_string()))?
    }

    async fn renew(&self, old: Account) -> Result<Account, LoginError> {
        let fields = json!({"grant_type": "refresh_token", "client_id": CLIENT, "refresh_token": old.refresh_token});
        let request = Request::post_json(format!("{}/oauth/token", self.issuer), &fields);
        let (status, body) = send(&self.http, request).await?;
        if status >= 500 || status == 429 {
            return Err(LoginError::Unexpected(format!("the ChatGPT login could not be renewed (HTTP {status})")));
        }
        let Ok(tokens) = serde_json::from_value::<Tokens>(body.clone()) else {
            return Err(refusal(status, &body));
        };
        let new = account(tokens, Some(old))?;
        self.vault.set("login", "codex", Some(&new))?;
        Ok(new)
    }

    async fn finish(&self, code: &str, verifier: &str, redirect: &str) -> Result<Account, LoginError> {
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
            ("client_id", CLIENT),
            ("code_verifier", verifier),
        ];
        let tokens = request_tokens(&self.http, &format!("{}/oauth/token", self.issuer), &fields, None).await?;
        let account = account(tokens, None)?;
        self.vault.set("login", "codex", Some(&account))?;
        Ok(account)
    }

    async fn accounts(&self, path: &str, body: &Value) -> Result<(u16, Value), LoginError> {
        let mut request = Request::new(Method::POST, format!("{}/api/accounts/{path}", self.issuer))
            .header("content-type", "application/json")?;
        request.body = body.to_string().into();
        send(&self.http, request).await
    }
}

impl BrowserLogin {
    /// The page the user has to visit.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Waits for the browser, or for the address it ended up at when that was
    /// another machine and the user copies it.
    pub async fn finish(self, pasted: impl Future<Output = String>) -> Result<Account, LoginError> {
        let redirect = self.callback.address();
        let fields = tokio::select! {
            fields = self.callback.wait(&self.state) => fields?,
            pasted = pasted => Callback::pasted(&pasted, &self.state)?,
        };
        self.codex.finish(callback::code(&fields)?, &self.pkce.verifier, &redirect).await
    }
}

impl DeviceLogin {
    /// Waits until the user has entered the code.
    pub async fn finish(self) -> Result<Account, LoginError> {
        let body = json!({"device_auth_id": self.device, "user_code": self.code});
        let wait = async {
            loop {
                tokio::time::sleep(self.interval).await;
                let (status, body) = match self.codex.accounts("deviceauth/token", &body).await {
                    // The network may be away for a moment.
                    Err(LoginError::Network(_)) => continue,
                    answer => answer?,
                };
                match (status, body["authorization_code"].as_str(), body["code_verifier"].as_str()) {
                    (200..300, Some(code), Some(verifier)) => return Ok((code.to_owned(), verifier.to_owned())),
                    (403 | 404 | 429 | 500.., ..) => {}
                    _ => return Err(refusal(status, &body)),
                }
            }
        };
        let (code, verifier) = tokio::time::timeout(DEVICE_PATIENCE, wait)
            .await
            .map_err(|_| LoginError::Unexpected("nobody entered the code in time".to_owned()))??;
        let redirect = format!("{}/deviceauth/callback", self.codex.issuer);
        self.codex.finish(&code, &verifier, &redirect).await
    }
}

fn signed_out() -> LoginError {
    LoginError::Refused { code: "signed_out".to_owned(), message: "nobody is signed in with ChatGPT".to_owned() }
}

/// Reads who the tokens belong to. They come straight from OpenAI, so their
/// signature doesn't have to be checked.
fn account(tokens: Tokens, old: Option<Account>) -> Result<Account, LoginError> {
    let id = tokens.id_token.as_deref().map(claims).unwrap_or_default();
    let access = claims(&tokens.access_token);
    let find = |read: &dyn Fn(&Value) -> Option<String>| read(&id).or_else(|| read(&access));
    let text = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    let own = "https://api.openai.com/auth";
    let account_id = find(&|claims| {
        let known = text(&claims[own]["chatgpt_account_id"]).or_else(|| text(&claims["chatgpt_account_id"]));
        known.or_else(|| text(&claims["organizations"][0]["id"]))
    });
    let email =
        find(&|claims| text(&claims["email"]).or_else(|| text(&claims["https://api.openai.com/profile"]["email"])));
    let plan = find(&|claims| text(&claims[own]["chatgpt_plan_type"]));
    let expires_at = access["exp"].as_i64().or(tokens.expires_in.map(|seconds| now() + seconds));
    let old = old.as_ref();
    let refresh_token = tokens.refresh_token.or_else(|| old.map(|old| old.refresh_token.clone()));
    Ok(Account {
        access_token: tokens.access_token,
        refresh_token: refresh_token
            .ok_or_else(|| LoginError::Unexpected("the server sent no refresh token".to_owned()))?,
        expires_at: expires_at.unwrap_or_else(|| now() + 3600),
        account_id: account_id.or_else(|| old?.account_id.clone()),
        email: email.or_else(|| old?.email.clone()),
        plan: plan.or_else(|| old?.plan.clone()),
    })
}

fn claims(token: &str) -> Value {
    let payload = token.split('.').nth(1).unwrap_or_default().trim_end_matches('=');
    let payload = BASE64_URL_SAFE_NO_PAD.decode(payload).unwrap_or_default();
    serde_json::from_slice(&payload).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(claims: &Value) -> String {
        format!("e30.{}.sig", BASE64_URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn accounts_come_from_the_tokens() {
        let auth = json!({"chatgpt_account_id": "acc", "chatgpt_plan_type": "plus"});
        let tokens = |refresh: Option<&str>| Tokens {
            access_token: token(&json!({"exp": 4_000_000_000_i64, "https://api.openai.com/auth": auth})),
            refresh_token: refresh.map(str::to_owned),
            id_token: Some(token(&json!({"email": "a@example.com"}))),
            expires_in: Some(5),
            scope: None,
        };
        let first = account(tokens(Some("r1")), None).unwrap();
        assert_eq!((first.expires_at, first.account_id.as_deref()), (4_000_000_000, Some("acc")));
        assert_eq!((first.email.as_deref(), first.plan.as_deref()), (Some("a@example.com"), Some("plus")));
        assert!(account(tokens(None), None).is_err());
        assert_eq!(account(tokens(None), Some(first)).unwrap().refresh_token, "r1");
        assert_eq!(claims("not a token"), Value::Null);
    }
}
