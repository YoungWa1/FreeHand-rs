//! `login`, `logout`, `status`: what this installation is signed in to.
//!
//! Ported from `runtime/auth.py` (`Store`, `logout`, `_clear_tokens`) and the three command arms of `cli.py`
//! (`cli.read_secret`). The on-disk layout is a contract with the Python runtime: the same `$FREEHAND_HOME/auth.json`,
//! the same `auth.lock` and `host_id`, the same field names and the same `indent=1` bytes, so a credential saved by
//! either runtime is the one the other reads.
//!
//! What this build does, and what it deliberately does not:
//!
//! * API keys (`login openai`, `login anthropic`, … or `--api-key-env NAME`) are saved under the environment
//!   variable's name in `auth.json:api_keys`, exactly as upstream does (`auth.login`, `cli.read_secret`).
//! * The ChatGPT browser sign-in (PKCE S256, loopback callback, code exchange, ID-token checks) lives in `oauth.rs`
//!   and is what `login` defaults to; `auth.json` is written with the same fields, order and `indent=1` bytes as
//!   the Python runtime, so either runtime reads the other's sign-in.
//! * `logout` revokes the refresh token first (discovery document, then the revocation endpoint, with upstream's
//!   1/2/3-second retries) and then clears the four token fields; the issued `client_id` stays for a later sign-in.
//! * `Store::access_token` maintains the access token with the 300-second margin and upstream's double check under
//!   `auth.lock`; a terminal refresh error clears the tokens and reports that `freehand login` is required.
//! * `set_default_provider` belongs to settings (`session.py`), not to auth; `login <service>` saves the key and
//!   leaves `config.json` alone. That difference is stated in the module docs, not silently papered over.
//!
//! The `login` port flags are carried by the library entry points; `oauth.rs` lives here so `tests/credentials.rs` sees a full tree.
//! `status` has no `--json` here because upstream has none (`cli.cmd_status`).
//!
//! File permissions: `auth.json`, `host_id` and their temporary files are `0600` and the directory `0700` on Unix; on
//! Windows the file inherits the profile ACL and is restricted to the current user with `icacls` (best effort).

// `Store::at`, `has_login`, `host_id` and `resolve_api_key` are the rest of the ported `Store` API: the headless
// run and the provider call layer are the callers that are still being written in parallel, and each of them is
// exercised by `tests/m4_auth.rs` today. Keeping them public is the point; the warning would only say "not wired
// yet".
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use freehand_core::py::truthy as py_truthy;
use freehand_core::{keys as k, py::py_str};
use freehand_providers::provider::Provider;
use freehand_providers::send::{self, SendConfig};
use freehand_session::{lock, paths, store};

/// The browser sign-in and the token lifecycle, shared with the web server through `freehand-providers::oauth`.
pub use freehand_providers::oauth;

pub use oauth::{AuthError, TokenError};

/// What `login` reads (`cli.main`). It lives beside the command's implementation rather than in `main.rs`
/// because the integration tests include this file on its own (`#[path = "../src/auth.rs"]`), and it must resolve
/// there too.
#[derive(Debug, Clone)]
pub struct LoginArgs {
    pub service: Option<String>,
    pub key_env: Option<String>,
    pub default: bool,
    pub region: Option<String>,
    pub resource: Option<String>,
    pub deployment: Option<String>,
    pub project: Option<String>,
    pub new_account: bool,
    pub port: u16,
    pub no_browser: bool,
    pub allow_plaintext: bool,
}

impl Default for LoginArgs {
    fn default() -> Self {
        LoginArgs {
            service: None,
            key_env: None,
            default: false,
            region: None,
            resource: None,
            deployment: None,
            project: None,
            new_account: false,
            port: DEFAULT_PORT,
            no_browser: false,
            allow_plaintext: false,
        }
    }
}

/// Where a ChatGPT plan's usage is managed; printed by `status` and by a successful sign-in (`auth.USER_AGENT`).
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";

/// How long a credential write waits for the refresh lock; `flock` upstream waits forever, but a CLI held open
/// forever is worse than a clear error, and refreshes are short.
const LOCK_TIMEOUT_MS: u64 = 30_000;

/// `cli.update_command`: argparse's default for `login --port`.
pub const DEFAULT_PORT: u16 = oauth::DEFAULT_PORT;

/// `KEY_SERVICES` (`cli.update_command`): the service names `login`/`logout` accept, their label and the environment
/// variable the key stands in for. 0.1.3 adds the two Bedrock and two Azure presets.
///
/// Upstream's tuples also name a provider class, which decides the default provider a `login --default` writes; that
/// comes from [`crate::service::provider_of`] here, one table for both.
pub(crate) const KEY_SERVICES: &[(&str, &str, &str)] = &[
    ("openai", "OpenAI", "OPENAI_API_KEY"),
    ("anthropic", "Anthropic", "ANTHROPIC_API_KEY"),
    ("openrouter", "OpenRouter", "OPENROUTER_API_KEY"),
    ("aimlapi", "AI/ML API", "AIMLAPI_API_KEY"),
    ("gemini", "Google Gemini", "GEMINI_API_KEY"),
    ("deepseek", "DeepSeek", "DEEPSEEK_API_KEY"),
    ("kimi", "Moonshot Kimi", "MOONSHOT_API_KEY"),
    ("kimi-cn", "Moonshot Kimi (CN)", "MOONSHOT_API_KEY"),
    ("qwen", "Alibaba Qwen", "DASHSCOPE_API_KEY"),
    ("qwen-cn", "Alibaba Qwen (CN)", "DASHSCOPE_API_KEY"),
    ("zai", "Z.ai GLM", "ZAI_API_KEY"),
    ("zhipu", "Zhipu GLM (CN)", "ZHIPU_API_KEY"),
    ("minimax", "MiniMax", "MINIMAX_API_KEY"),
    ("minimax-cn", "MiniMax (CN)", "MINIMAX_API_KEY"),
    ("xai", "xAI", "XAI_API_KEY"),
    ("groq", "Groq", "GROQ_API_KEY"),
    ("mistral", "Mistral", "MISTRAL_API_KEY"),
    ("bedrock", "Amazon Bedrock", "AWS_BEARER_TOKEN_BEDROCK"),
    ("bedrock-openai", "Bedrock (OpenAI API)", "AWS_BEARER_TOKEN_BEDROCK"),
    ("azure", "Azure OpenAI", "AZURE_OPENAI_API_KEY"),
    ("azure-claude", "Azure Foundry Claude", "ANTHROPIC_FOUNDRY_API_KEY"),
];

// `#[path]` keeps the child modules beside this file (`src/auth/…`) when an integration test pulls this source in
// with `#[path = "../src/auth.rs"] mod auth;` — plain `mod` would then look for them next to `src/`.
#[path = "auth/chatgpt.rs"]
mod chatgpt;
#[path = "auth/connections.rs"]
mod connections;
#[path = "auth/copilot_login.rs"]
mod copilot_login;
#[path = "auth/credentials.rs"]
mod credentials;
#[path = "auth/helpers.rs"]
mod helpers;
#[path = "auth/login.rs"]
mod login;
#[path = "auth/logout.rs"]
mod logout;
#[path = "auth/models.rs"]
mod models;
#[path = "auth/status.rs"]
mod status;
#[path = "auth/tui.rs"]
mod tui;

// The re-exports keep every path this module had before the split. Each `allow(unused_imports)` is deliberate: the
// binary target, the unit tests and the integration tests (which compile `auth.rs` on their own) each use a different
// subset of the seams, and the crate-root lint would otherwise flag the re-exports the current target does not call.
#[allow(unused_imports)]
pub(crate) use chatgpt::login_chatgpt_with;
#[allow(unused_imports)]
pub(crate) use copilot_login::login_copilot_with;
#[allow(unused_imports)]
pub use credentials::{request_key, resolve_api_key, validate_api_key, Store};
#[allow(unused_imports)]
pub use freehand_providers::google::INSTALL as GOOGLE_INSTALL;
#[allow(unused_imports)]
pub(crate) use helpers::restrict;
#[allow(unused_imports)]
pub use login::google_problem;
#[allow(unused_imports)]
pub use login::login;
#[allow(unused_imports)]
pub(crate) use login::save_key;
#[allow(unused_imports)]
pub use login::{login_with, plan_line, run_login};
#[allow(unused_imports)]
pub use logout::logout;
#[allow(unused_imports)]
pub(crate) use logout::logout_chatgpt_with;
#[allow(unused_imports)]
pub use logout::run_logout;
#[allow(unused_imports)]
pub use models::{discovery_message, list_models, ModelEntry};
#[allow(unused_imports)]
pub use models::{list_models_with_timeout, models_url, ListError};
#[allow(unused_imports)]
pub use status::status;
#[allow(unused_imports)]
pub use status::{status_lines, status_with};
#[allow(unused_imports)]
pub(crate) use tui::{
    tui_login_copilot, tui_login_copilot_notify, tui_login_google, tui_login_key, tui_logout_chatgpt,
};

#[cfg(test)]
mod tests {
    // `include!` (not `mod tests;`) so the file also works when this source is pulled into an integration test
    // via `#[path = "../src/auth.rs"] mod auth;` — the module path would otherwise resolve from the test crate.
    include!("auth/tests.rs");
}
