//! The ChatGPT browser sign-in: OAuth 2 authorization code + PKCE on `127.0.0.1`.
//!
//! Ported from `runtime/auth.py`. Upstream this module is not separate: `login`, `Store.access_token`,
//! `logout`, the loopback `_Callback` and the token helpers all live in `auth.py`. They are split out here for one
//! reason only: the flow needs a browser, an HTTPS client and a clock, and every one of them has to be injectable
//! so a test never opens a real browser or a socket to the internet. `auth.rs` keeps the on-disk `Store` and the
//! command surface, and declares this module (`#[path = "oauth.rs"] pub(crate) mod oauth;`) so the M4 acceptance
//! test that compiles `auth.rs` on its own keeps seeing a self-contained module tree.
//!
//! What is a byte-for-byte contract, and what is not:
//!
//! * `auth.json` — bytes, field names, field order, `indent=1` ASCII escaping, atomic replace and `0600` — is the
//!   same contract `auth.rs::Store::save` already implements; this module only decides *what* to write.
//! * The authorize URL's parameter order and the form bodies are compared field by field: the Python
//!   `urlencode` of the same ordered list.
//! * The loopback pages (`You can close this window. …`, `Not found.`, …) are compared literally.
//! * `AuthError` messages other than the token-exchange paths are reproduced literally; Rust cannot reproduce
//!   Python exception text embedded in `malformed ID token (…)`, which is recorded in the module docs upstream
//!   (`docs/06-impl-session.md` §T-A9).
//!
//! Failure semantics follow `auth.NeedLogin` and `auth.AuthError`: an `AuthError` is a sign-in that may be tried
//! again, a `TokenError::NeedLogin` is one only `freehand login` clears.  Both are strings to the person.

// The injected seams (`CallbackServer::port`, `random_token`, `form_urlencode`, …) are the test and integration
// surface of a flow whose two callers are `auth.rs` and the tests; "not called from the binary yet" is not dead
// code, the same reason `auth.rs` allows this.
#![allow(dead_code)]

use std::time::Duration;

use serde_json::Value;

mod callback;
mod flow;
mod helpers;
mod http;
mod policy;
mod read_request;

pub use callback::{CallbackResult, CallbackServer};
pub use flow::{access_token, access_token_from, apply_token_response, clear_tokens, login, logout, TokenError};
pub use helpers::{
    auth_base, b64url, b64url_decode, check_id_token, error_code, form_urlencode, jwt_claims, parse_query, quote_plus,
    utc_stamp, uuid4,
};
pub use http::{
    code_challenge, open_url, random_token, Clock, Deps, HttpClient, HttpError, ReqwestAuthHttp, Rng, SystemClock,
    SystemRng, REAL_HTTP, SYSTEM_CLOCK,
};

/// A sign-in problem, in the words shown to the person (`auth.AuthError`). It lives in the shared OAuth module so
/// the CLI and the web server use one flow and one type.
#[derive(Debug)]
pub struct AuthError(String);

impl AuthError {
    pub fn new(message: impl Into<String>) -> Self {
        AuthError(message.into())
    }

    /// The sentence, for callers that print it without the error wrapper (`TokenError::message`).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthError {}

impl From<std::io::Error> for AuthError {
    fn from(err: std::io::Error) -> Self {
        AuthError(err.to_string())
    }
}

/// The store operations the browser sign-in and token lifecycle need from `auth.json` (`auth.Store`): the CLI's
/// `Store` and the web server's home-backed store both implement it.
pub trait LoginStore {
    fn host_id(&self) -> Result<String, AuthError>;
    fn active(&self) -> Result<Option<Value>, AuthError>;
    fn load(&self) -> Result<Value, AuthError>;
    fn save(&self, data: &Value) -> Result<(), AuthError>;
    fn lock(&self, timeout_ms: u64) -> Result<freehand_core::lock::Guard, AuthError>;
}

/// The wait for `auth.lock` during a refresh (`auth.Store.has_login`).
pub const LOCK_TIMEOUT_MS: u64 = 30_000;

/// The name shown in the sign-in page and sent as `agent_name_hint` on the first registration (`auth.fcntl`).
pub const AGENT_NAME: &str = "Freehand";
/// The public client ID the first sign-in starts with; OpenAI answers with the issued ID (`auth.fcntl`).
pub const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
/// The API the access token is for (`auth.fcntl`).
pub const RESOURCE: &str = "https://api.openai.com/v1";
/// The scope that lets the token draw on the person's ChatGPT plan (`auth.fcntl`).
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// Everything the token endpoint is asked for, in this order (the order is visible in `auth.json:scopes`).
pub const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The one path the loopback server answers; every other path is a 404 and the server keeps listening
/// (`auth.SCOPE`, `auth.SCOPE`).
pub const CALLBACK_PATH: &str = "/auth/callback";
/// Upstream's fixed callback port; the auction URL falls back to a system-assigned one when it is taken
/// (`auth.SCOPE`, `auth.SCOPE`).
pub const DEFAULT_PORT: u16 = 1455;
/// Refresh this long before expiry so that no request starts with a token about to lapse (`auth.SCOPE`).
pub const REFRESH_MARGIN_S: f64 = 300.0;
/// Refresh errors that mean the token set is gone for good; the tokens are cleared and `login` is required
/// (`auth.login`).
pub const TERMINAL_REFRESH_ERRORS: &[&str] = &[
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];
/// The default wait for the browser, in seconds (`auth.login(..., timeout=600)`).
pub const LOGIN_TIMEOUT_S: u64 = 600;

/// Maximum number of loopback connections handled at once. A browser preconnect or a local process that opens a
/// socket and sends nothing must not stall the accept loop; excess connections are dropped immediately (R7-19).
const MAX_CALLBACK_CONNECTIONS: usize = 16;

/// Read timeout for a single read while waiting for the request head.
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_millis(500);

/// Total time allowed to read one request head, even if bytes trickle in.
const CALLBACK_HEAD_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(test)]
mod tests;
