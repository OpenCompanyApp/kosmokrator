use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use kosmo_net::{HttpClient, Response, SseParser};
use serde_json::Value;

use crate::{Auth, Completion, Delta, LlmClient, LlmError, LlmRequest, Provider, wire};

/// What a request shows to be let in.
#[derive(Clone, Default)]
pub struct Pass {
    pub token: String,
    /// The account that pays, when a login has several.
    pub account: Option<String>,
}

/// A login whose tokens end and have to be renewed.
#[async_trait]
pub trait Login: Send + Sync {
    /// A pass that works now. `rejected` is one that the provider didn't accept.
    async fn pass(&self, rejected: Option<&Pass>) -> Result<Pass, LlmError>;
}

enum Access {
    Key(Pass),
    Login(Arc<dyn Login>),
}

/// Talks to one provider over HTTP.
pub struct HttpLlm {
    http: HttpClient,
    provider: Provider,
    access: Access,
}

impl HttpLlm {
    pub fn new(http: HttpClient, provider: Provider, key: Option<String>) -> Result<Self, LlmError> {
        let key = key.map(|key| key.trim().to_owned()).filter(|key| !key.is_empty());
        if key.is_none() && provider.auth == Auth::Key {
            return Err(LlmError::MissingKey {
                provider: provider.label.clone(),
                key_env: provider.key_env.clone().unwrap_or_else(|| "the API key".to_owned()),
            });
        }
        let access = Access::Key(Pass { token: key.unwrap_or_default(), account: None });
        Ok(Self { http, provider, access })
    }

    pub fn with_login(http: HttpClient, provider: Provider, login: Arc<dyn Login>) -> Self {
        Self { http, provider, access: Access::Login(login) }
    }

    /// Sends the request; with a login that ended early, once more after renewing it.
    async fn send(&self, request: &LlmRequest<'_>) -> Result<Response, LlmError> {
        let login = match &self.access {
            Access::Key(pass) => return Ok(self.http.send(wire::request(&self.provider, pass, request)?).await?),
            Access::Login(login) => login,
        };
        let pass = login.pass(None).await?;
        let response = self.http.send(wire::request(&self.provider, &pass, request)?).await?;
        if response.status.as_u16() != 401 {
            return Ok(response);
        }
        let pass = login.pass(Some(&pass)).await?;
        Ok(self.http.send(wire::request(&self.provider, &pass, request)?).await?)
    }
}

#[async_trait]
impl LlmClient for HttpLlm {
    async fn complete(
        &self,
        request: &LlmRequest<'_>,
        on_delta: &mut (dyn FnMut(Delta) + Send),
    ) -> Result<Completion, LlmError> {
        let mut response = self.send(request).await?;
        if !response.status.is_success() {
            let retry_after = retry_after(&response);
            let body = response.text(64 * 1024).await.unwrap_or_default();
            return Err(LlmError::from_response(response.status.as_u16(), &body, retry_after));
        }

        let mut decoder = wire::decoder(&self.provider);
        let mut sse = SseParser::new();
        'body: while let Some(bytes) = response.chunk().await? {
            for event in sse.feed(&bytes) {
                if handle(&event.data, &mut *decoder, on_delta)? {
                    break 'body;
                }
            }
        }
        if let Some(event) = sse.finish() {
            handle(&event.data, &mut *decoder, on_delta)?;
        }
        decoder.finish()
    }
}

fn handle(
    data: &str,
    decoder: &mut dyn wire::Decoder,
    on_delta: &mut (dyn FnMut(Delta) + Send),
) -> Result<bool, LlmError> {
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(true);
    }
    match serde_json::from_str::<Value>(data) {
        Ok(event) => decoder.event(&event, on_delta),
        // Keep-alives and comments from proxies are not worth failing for; a
        // response that really is broken fails when it is finished.
        Err(_) => Ok(false),
    }
}

fn retry_after(response: &Response) -> Option<Duration> {
    let seconds = |text: &str| text.trim().parse::<f64>().ok().filter(|value| value.is_finite() && *value >= 0.0);
    if let Some(milliseconds) = response.header("retry-after-ms").and_then(seconds) {
        return Some(Duration::from_secs_f64(milliseconds.min(3_600_000.0) / 1000.0));
    }
    let value = response.header("retry-after")?;
    if let Some(value) = seconds(value) {
        return Some(Duration::from_secs_f64(value.min(3600.0)));
    }
    let at = httpdate::parse_http_date(value).ok()?;
    Some(at.duration_since(SystemTime::now()).unwrap_or_default().min(Duration::from_secs(3600)))
}
