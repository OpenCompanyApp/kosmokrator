use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use http::Uri;
use hyper_util::{
    client::{
        legacy::connect::{HttpConnector, proxy::Tunnel},
        proxy::matcher::Matcher,
    },
    rt::TokioIo,
};
use tokio::net::TcpStream;
use tower_service::Service;

use crate::resolve::Resolver;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// TCP connector that goes through the proxy from the environment, if any.
///
/// Every proxied connection uses a CONNECT tunnel, also for plain HTTP targets,
/// so the rest of the client never has to know about the proxy.
#[derive(Clone)]
pub(crate) struct ProxyConnector {
    direct: HttpConnector<Resolver>,
    /// The proxy itself may be on a private address.
    to_proxy: HttpConnector<Resolver>,
    matcher: Arc<Matcher>,
}

impl ProxyConnector {
    pub(crate) fn from_env(direct: HttpConnector<Resolver>, to_proxy: HttpConnector<Resolver>) -> Self {
        Self { direct, to_proxy, matcher: Arc::new(Matcher::from_env()) }
    }
}

impl Service<Uri> for ProxyConnector {
    type Response = TokioIo<TcpStream>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.direct.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, target: Uri) -> Self::Future {
        let Some(proxy) = self.matcher.intercept(&target) else {
            let connecting = self.direct.call(target);
            return Box::pin(async move { connecting.await.map_err(Into::into) });
        };
        let mut tunnel = Tunnel::new(proxy.uri().clone(), self.to_proxy.clone());
        if let Some(auth) = proxy.basic_auth() {
            tunnel = tunnel.with_auth(auth.clone());
        }
        let connecting = tunnel.call(target);
        Box::pin(async move { connecting.await.map_err(Into::into) })
    }
}
