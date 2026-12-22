use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use kosmo_net::{HttpClient, Response, SseParser};
use serde_json::Value;

use crate::{Auth, Completion, Delta, LlmClient, LlmError, LlmRequest, Provider, wire};

/// Talks to one provider over HTTP.
pub struct HttpLlm {
    http: HttpClient,
    provider: Provider,
    key: String,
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
        Ok(Self { http, provider, key: key.unwrap_or_default() })
    }
}

#[async_trait]
impl LlmClient for HttpLlm {
    async fn complete(
        &self,
        request: &LlmRequest<'_>,
        on_delta: &mut (dyn FnMut(Delta) + Send),
    ) -> Result<Completion, LlmError> {
        let outgoing = wire::request(&self.provider, &self.key, request)?;
        let mut response = self.http.send(outgoing).await?;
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
