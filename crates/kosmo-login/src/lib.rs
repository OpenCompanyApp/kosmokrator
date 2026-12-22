//! Signing in: OAuth through the browser, the ChatGPT login of Codex, and the
//! file with the user's keys and tokens.

mod browser;
pub mod callback;
pub mod codex;
pub mod files;
pub mod oauth;
mod vault;

pub use browser::open as open_browser;
pub use callback::Callback;
pub use oauth::{Pkce, Tokens};
pub use vault::{Vault, VaultError};

use kosmo_net::NetError;

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    /// The server or the person said no.
    #[error("{message}")]
    Refused {
        /// The code from the OAuth specification, such as `invalid_grant`.
        code: String,
        message: String,
    },
    #[error("{0}")]
    Network(#[from] NetError),
    #[error("{0}")]
    Vault(#[from] VaultError),
    #[error("{0}")]
    Unexpected(String),
}

/// Seconds since 1970.
pub fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    since.as_secs().cast_signed()
}
