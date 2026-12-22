//! Small HTTPS client shared by the model, web and MCP code.
//!
//! It uses rustls with bundled root certificates, so release binaries don't
//! depend on system TLS libraries and can be cross-compiled. Redirects are never
//! followed here; callers that want them decide per hop.

mod proxy;
mod resolve;
mod sse;

use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioTimer},
};
use rustls::pki_types::{CertificateDer, pem::PemObject};

pub use http;
pub use sse::{SseEvent, SseParser};

use proxy::ProxyConnector;
use resolve::Resolver;
pub use resolve::is_public;

type Connector = hyper_rustls::HttpsConnector<ProxyConnector>;

/// Sent with every request unless the caller sets its own value.
pub const USER_AGENT: &str = concat!("kosmokrator/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("invalid URL {0:?}")]
    InvalidUrl(String),
    #[error("invalid header value for {0}")]
    InvalidHeader(String),
    #[error("{0} is not on the public internet")]
    NotPublic(String),
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("no response within {}s", .0.as_secs())]
    ResponseTimeout(Duration),
    #[error("connection went silent for {}s", .0.as_secs())]
    IdleTimeout(Duration),
    #[error("connection failed: {0}")]
    Transport(String),
    #[error("could not load certificates: {0}")]
    Certificates(String),
}

/// How long to wait before giving up. There is no limit on the total duration:
/// a model may stream for a long time as long as it keeps sending.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Until the response headers arrive.
    pub response: Duration,
    /// Between two pieces of the body.
    pub idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self { response: Duration::from_secs(600), idle: Duration::from_secs(300) }
    }
}

#[derive(Clone)]
pub struct HttpClient {
    inner: Client<Connector, Full<Bytes>>,
    public_only: bool,
}

impl HttpClient {
    /// Builds a client that trusts the bundled roots plus `SSL_CERT_FILE`, and
    /// honours `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY`.
    pub fn new() -> Result<Self, NetError> {
        Self::build(false)
    }

    /// Like `new`, but only connects to addresses on the public internet, for
    /// URLs that nobody has checked. A proxy decides for itself.
    pub fn public_only() -> Result<Self, NetError> {
        Self::build(true)
    }

    fn build(public_only: bool) -> Result<Self, NetError> {
        let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        if let Some(path) = std::env::var_os("SSL_CERT_FILE").filter(|path| !path.is_empty()) {
            let describe =
                |error: &dyn std::fmt::Display| NetError::Certificates(format!("{}: {error}", path.to_string_lossy()));
            for certificate in CertificateDer::pem_file_iter(&path).map_err(|e| describe(&e))? {
                roots.add(certificate.map_err(|e| describe(&e))?).map_err(|e| describe(&e))?;
            }
        }

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| NetError::Certificates(error.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();

        let tcp = |public_only| {
            let mut tcp = HttpConnector::new_with_resolver(Resolver { public_only });
            tcp.enforce_http(false);
            tcp.set_nodelay(true);
            tcp.set_connect_timeout(Some(Duration::from_secs(30)));
            tcp.set_keepalive(Some(Duration::from_secs(60)));
            tcp
        };

        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(ProxyConnector::from_env(tcp(public_only), tcp(false)));

        let inner = Client::builder(TokioExecutor::new())
            .timer(TokioTimer::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(Duration::from_secs(90))
            .build(https);
        Ok(Self { inner, public_only })
    }

    pub async fn send(&self, request: Request) -> Result<Response, NetError> {
        let Request { method, url, mut headers, body, timeouts } = request;
        let uri: Uri = url.parse().map_err(|_| NetError::InvalidUrl(url.clone()))?;
        if uri.host().is_none() || !matches!(uri.scheme_str(), Some("http" | "https")) {
            return Err(NetError::InvalidUrl(url));
        }
        // Addresses never reach the resolver, which checks the names.
        let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
        if self.public_only && (resolve::is_local_name(host) || host.parse().is_ok_and(|ip| !is_public(ip))) {
            return Err(NetError::NotPublic(host.to_owned()));
        }
        headers.entry(http::header::USER_AGENT).or_insert(HeaderValue::from_static(USER_AGENT));

        let mut outgoing = http::Request::new(Full::new(body));
        *outgoing.method_mut() = method;
        *outgoing.uri_mut() = uri;
        *outgoing.headers_mut() = headers;

        let response = tokio::time::timeout(timeouts.response, self.inner.request(outgoing))
            .await
            .map_err(|_| NetError::ResponseTimeout(timeouts.response))?
            .map_err(|error| {
                let message = innermost(&error);
                if error.is_connect() { NetError::Connect(message) } else { NetError::Transport(message) }
            })?;
        let (parts, body) = response.into_parts();
        Ok(Response { status: parts.status, headers: parts.headers, body, idle: timeouts.idle })
    }
}

/// The most specific message in an error chain; the outer ones say little.
fn innermost(error: &dyn std::error::Error) -> String {
    let mut current = error;
    while let Some(source) = current.source() {
        current = source;
    }
    current.to_string()
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub timeouts: Timeouts,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self { method, url: url.into(), headers: HeaderMap::new(), body: Bytes::new(), timeouts: Timeouts::default() }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::GET, url)
    }

    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> Self {
        let mut request = Self::new(Method::POST, url);
        request.headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        request.body = Bytes::from(body.to_string());
        request
    }

    pub fn header(mut self, name: &str, value: &str) -> Result<Self, NetError> {
        let invalid = || NetError::InvalidHeader(name.to_owned());
        let key = HeaderName::try_from(name).map_err(|_| invalid())?;
        self.headers.insert(key, HeaderValue::try_from(value).map_err(|_| invalid())?);
        Ok(self)
    }

    /// Adds a header whose value never shows up in debug output.
    pub fn secret_header(mut self, name: &str, value: &str) -> Result<Self, NetError> {
        let invalid = || NetError::InvalidHeader(name.to_owned());
        let key = HeaderName::try_from(name).map_err(|_| invalid())?;
        let mut value = HeaderValue::try_from(value).map_err(|_| invalid())?;
        value.set_sensitive(true);
        self.headers.insert(key, value);
        Ok(self)
    }

    pub fn timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }
}

pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    body: Incoming,
    idle: Duration,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The next piece of the body, or `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, NetError> {
        loop {
            let frame = tokio::time::timeout(self.idle, self.body.frame())
                .await
                .map_err(|_| NetError::IdleTimeout(self.idle))?;
            match frame {
                None => return Ok(None),
                Some(Err(error)) => return Err(NetError::Transport(innermost(&error))),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }

    /// Reads at most `limit` bytes. The flag tells whether anything was cut off.
    pub async fn bytes(&mut self, limit: usize) -> Result<(Vec<u8>, bool), NetError> {
        let mut collected = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            let room = limit - collected.len();
            if chunk.len() > room {
                collected.extend_from_slice(&chunk[..room]);
                return Ok((collected, true));
            }
            collected.extend_from_slice(&chunk);
        }
        Ok((collected, false))
    }

    pub async fn text(&mut self, limit: usize) -> Result<String, NetError> {
        let (bytes, _) = self.bytes(limit).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}
