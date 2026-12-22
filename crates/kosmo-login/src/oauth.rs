//! The parts of OAuth 2.1 that every login needs.

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use kosmo_net::{HttpClient, Request, Timeouts, http::Method};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::LoginError;

/// Proves that the program that asks for the tokens is the one that started the login.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Self {
        let verifier = random();
        Self { challenge: BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)), verifier }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// A value nobody can guess, for `state` and similar.
pub fn random() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

/// Encodes fields for an address or a form.
pub fn query(fields: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish()
}

/// What a token endpoint returns.
#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    /// Seconds from now.
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// Asks a token endpoint for tokens. `basic` has the name and the password for
/// servers that want them in a header.
pub async fn request_tokens(
    http: &HttpClient,
    endpoint: &str,
    fields: &[(&str, &str)],
    basic: Option<(&str, &str)>,
) -> Result<Tokens, LoginError> {
    let mut request = Request::new(Method::POST, endpoint)
        .header("content-type", "application/x-www-form-urlencoded")?
        .header("accept", "application/json")?
        .timeouts(Timeouts { response: std::time::Duration::from_secs(45), ..Timeouts::default() });
    request.body = query(fields).into();
    if let Some((name, password)) = basic {
        let encode = |text: &str| form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
        let both = format!("{}:{}", encode(name), encode(password));
        request = request
            .secret_header("authorization", &format!("Basic {}", base64::prelude::BASE64_STANDARD.encode(both)))?;
    }
    let (status, body) = send(http, request).await?;
    if !(200..300).contains(&status) {
        return Err(refusal(status, &body));
    }
    // GitHub reports problems with a good status.
    serde_json::from_value(body.clone()).map_err(|_| refusal(status, &body))
}

/// Sends a request and reads the answer as JSON; `Null` when it is something else.
pub async fn send(http: &HttpClient, request: Request) -> Result<(u16, Value), LoginError> {
    let mut response = http.send(request).await?;
    let text = response.text(1024 * 1024).await?;
    Ok((response.status.as_u16(), serde_json::from_str(&text).unwrap_or_default()))
}

/// Explains why a server said no. Only repeats the fields that are meant for people.
pub fn refusal(status: u16, body: &Value) -> LoginError {
    let error = &body["error"];
    let text = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    let code = text(error).or_else(|| text(&error["code"])).or_else(|| text(&error["type"]));
    let details = text(&body["error_description"]).or_else(|| text(&error["message"]));
    let details = details.or_else(|| code.clone()).unwrap_or_else(|| format!("HTTP {status}"));
    let details: String = details.chars().filter(|c| !c.is_control()).take(300).collect();
    LoginError::Refused {
        code: code.unwrap_or_default(),
        message: format!("the server refused the login: {}", details.trim_end_matches('.')),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn challenges_follow_the_specification() {
        let pkce = Pkce::new();
        assert!((43..=128).contains(&pkce.verifier.len()) && pkce.verifier != random());
        // The example of RFC 7636.
        let known = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"));
        assert_eq!(known, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn refusals_say_what_the_server_said() {
        let message = |body| refusal(400, &body).to_string();
        assert!(message(json!({"error": "invalid_grant", "error_description": "Too old."})).ends_with(": Too old"));
        assert!(message(json!({"error": {"message": "No", "code": "refresh_token_reused"}})).ends_with(": No"));
        assert!(message(Value::Null).ends_with("HTTP 400"));
        assert!(
            matches!(refusal(400, &json!({"error": {"code": "x"}})), LoginError::Refused { code, .. } if code == "x")
        );
    }
}
