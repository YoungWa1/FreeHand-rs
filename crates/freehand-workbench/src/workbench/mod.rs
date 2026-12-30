//! The workbench actions: what the page calls around a session rather than inside it.
//!
//! Ported from `workbench.py`. Every action shares one parameter model and one error envelope, and the table of
//! actions is a table — an `if` chain would lose the validation order the acceptance suite checks.

use freehand_core::keys as k;

pub mod activity;
pub mod get;
pub mod post;
pub(crate) mod safe_path;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use crate::export::{py_str_value, py_truthy};

/// Parameters arrive from a query string (GET) or a JSON body (POST); both end up here.
#[derive(Debug, Clone, Default)]
pub struct Params {
    pub query: Vec<(String, String)>,
    pub body: Value,
}

impl Params {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .or_else(|| self.body.get(key).and_then(|v| v.as_str()))
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.body
            .get(key)
            .and_then(|v| v.as_bool())
            .or_else(|| self.str(key).map(|s| s == "1" || s.eq_ignore_ascii_case("true")))
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.body
            .get(key)
            .and_then(|v| v.as_i64())
            .or_else(|| self.str(key).and_then(|s| s.parse().ok()))
    }

    /// `data.get(k) == "1"` (`workbench.Workbench.get`): only the literal one is true.
    pub fn is_one(&self, key: &str) -> bool {
        self.str(key) == Some("1")
    }

    /// `data.get(k) != "0"` (`workbench.Workbench.get`): a missing key counts as true.
    pub fn not_zero(&self, key: &str) -> bool {
        self.str(key) != Some("0")
    }

    /// `data.get("path") or "."` (`workbench.Workbench.get`): the default is the folder itself.
    pub fn or_dot(&self, key: &str) -> &str {
        self.str(key).filter(|value| !value.is_empty()).unwrap_or(".")
    }

    /// `data.get("confirm") is True` (`workbench.Workbench._post````): a real JSON boolean.
    /// `"true"`, `1` and `"1"` must not pass.
    pub fn is_true(&self, key: &str) -> bool {
        matches!(self.body.get(key), Some(Value::Bool(true)))
    }
}

/// The one error envelope the workbench uses.
#[derive(Debug, Clone)]
pub struct ActionError {
    pub status: u16,
    pub message: String,
    pub code: &'static str,
}

impl ActionError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
            code: "workbench",
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: message.into(),
            code: "workbench",
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
            code: "workbench",
        }
    }

    /// `ApiError` (`server.ApiError`): a session that does not exist is not a workbench mistake.
    pub fn api(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            code: "error",
        }
    }

    /// `session.SettingsError` (`server.Handler.json`): a `config.json` that cannot be used.
    pub fn refused(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
            code: "refused",
        }
    }

    /// An exception GET does not plan for (`server.unexpected`). The fixed text is upstream's; `detail` is not
    /// carried by this envelope (recorded in the report).
    pub fn unexpected(detail: impl std::fmt::Display) -> Self {
        let _ = detail;
        Self {
            status: 500,
            message: "Something went wrong in Freehand's local service. Try again; if it happens again, Service \
                      health in Settings has diagnostics to copy."
                .to_string(),
            code: "error",
        }
    }

    /// `confirm is True`: the runtime refuses a destructive action unless the value is a real JSON boolean.
    pub fn destructive(params: &Params) -> Result<(), ActionError> {
        match params.body.get("confirm") {
            Some(Value::Bool(true)) => Ok(()),
            _ => Err(Self::bad("This action needs confirm: true.")),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Constants (`docs/06-impl-extras.md` §0.2). They are `pub` so the acceptance tests can quote them.

/// The nineteen GET top-level actions (`workbench.Workbench.__init__`).
pub const GET_ACTION_COUNT: usize = 19;
/// The twenty-two Git sub-operations (`workbench.Workbench.__init__`).
pub const GIT_OPERATION_COUNT: usize = 22;
/// `run()` default timeout in seconds (`workbench.Workbench.__init__`).
pub const RUN_TIMEOUT_SECS: u64 = 20;
/// Long Git writes: commit, push, fetch, pull, merge (`workbench.Workbench.__init__`, workbench.Workbench._post).
pub const GIT_WRITE_TIMEOUT_SECS: u64 = 120;
/// `run()` keeps at most this many characters of stdout (`workbench.Workbench.__init__`).
pub const RUN_STDOUT_LIMIT: usize = 1_000_000;
/// `run()` keeps the last 4000 characters of the failure text (`workbench.Workbench.__init__`).
pub const RUN_STDERR_TAIL: usize = 4000;
/// A patch shown by `git-commit` / `git-diff` (`workbench.Workbench.__init__`, workbench.Workbench.get).
pub const PATCH_LIMIT: usize = 400_000;
/// The file listing stops here (`workbench.Workbench.__init__`).
pub const FILES_LIMIT: usize = 2000;
/// A CSV preview is limited to 2 MB (`workbench.Workbench.__init__`).
pub const CSV_BYTES_LIMIT: u64 = 2_000_000;
/// A CSV preview keeps 1000 rows (`workbench.Workbench.__init__`).
pub const CSV_ROWS_LIMIT: usize = 1000;
/// A CSV preview keeps 100 columns per row (`workbench.Workbench.__init__`).
pub const CSV_COLUMNS_LIMIT: usize = 100;
/// A skill is at most 1 MB (`workbench.Workbench.__init__`).
pub const SKILL_BYTES_LIMIT: u64 = 1_000_000;
/// `inventory()` stops after this many files (`workbench.Workbench.__init__`).
pub const INVENTORY_FILES_LIMIT: u64 = 200_000;
/// The UI state allowlist (`workbench_state.KEYS`).
pub const UI_STATE_KEYS: &[&str] = &[
    "folded", "next", "theme", "sidebar", "drawer", "codeWrap", "wide", "noside",
];
/// One UI state value (`workbench_state.KEYS`).
pub const UI_STATE_LIMIT: usize = 48_000_000;
/// The whole UI state (`workbench_state.KEYS`).
pub const UI_STATE_TOTAL: u64 = 96_000_000;
/// The Advanced allowlist (`workbench.parse_mcp`).
pub const ADVANCED: &[&str] = &[
    "provider",
    "model",
    "api_base",
    "api_key_env",
    "auth",
    "reasoning_effort",
    "gateway",
    "request_extra",
    "bash_timeout_s",
    "retry_budget_s",
    "shell_environment_policy",
    "request_max_retries",
    "stream_max_retries",
    "unbounded_connection_retries",
    "stream_idle_timeout_ms",
    "compaction",
    "context_window",
    "max_output_tokens",
    "image_max_bytes",
    "model_options",
    "service_tier",
];
/// `session.DEFAULT_MODELS`, in insertion order; 0.1.3 adds the Copilot entry.
pub const DEFAULT_MODELS: &[(&str, Option<&str>)] = &[
    ("openai-responses", Some("gpt-6.1-sol")),
    ("anthropic", Some("claude-opus-5-5")),
    ("openai-chat", None),
    ("copilot", Some("auto")),
];
/// `session.DEFAULT_CONFIG["reasoning_effort"]` (`agent.DEFAULT_CONFIG`).
pub const DEFAULT_REASONING_EFFORT: &str = "high";
/// The provider names `advanced` lists (`workbench.Workbench.get`); 0.1.3 adds `copilot`.
pub const PROVIDER_NAMES: &[&str] = &["openai-responses", "openai-chat", "anthropic", "copilot"];
/// `ui.PLAN_SERVICES`: subscriptions paid by the month, not by the token. The usage rows pair the
/// `ui.service_text` result with this tuple to decide the `plan` flag.
pub const PLAN_SERVICES: &[&str] = &["ChatGPT plan", "GitHub Copilot"];

/// `session.GIT` plus `credential.interactive=false` (`workbench.GIT`, `session.GIT`).
pub const GIT_PREFIX: &[&str] = &[
    "git",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "credential.interactive=false",
];

mod gitenv;
use gitenv::*;

mod tools;
pub use tools::*;

mod gitcmd;
pub use gitcmd::*;

// ---------------------------------------------------------------------------------------------------------------
// The host port: the runtime the GET actions read (`docs/06-impl-extras.md` §0.3). The server crate implements it;
/// tests implement it with a fake. Nothing here executes a model call.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub busy: bool,
    /// `Controller.doing()` (`control.py`, 0.2.2): the running turn's current step as the object shape Activity
    /// draws (`{"kind": …, "label": …}`), or `None`.
    pub doing: Option<Value>,
    pub asked_at: Option<f64>,
    pub elsewhere_since: Option<f64>,
    pub meta: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct SessionCtx {
    pub id: String,
    pub dir: PathBuf,
    /// `c.agent.cfg["workdir"] or c.cwd`, resolved (`workbench.validate_advanced`).
    pub cwd: PathBuf,
    /// `session.project_path(session.info(c.dir))` (`workbench.validate_advanced`).
    pub project: Option<String>,
    pub live: Option<Live>,
}

#[derive(Debug, Clone)]
pub struct TerminalRef {
    pub id: String,
    /// `c.dir.name` (`workbench.Workbench.get`).
    pub owner: String,
}

/// The workbench's view of the running app. `freehand-server` adapts `Hub` to this; the workbench never depends on
/// the server crate.
pub trait GetHost: Send + Sync {
    fn home(&self) -> PathBuf {
        freehand_session::paths::home()
    }

    fn started(&self) -> f64 {
        0.0
    }

    fn build(&self) -> String {
        String::new()
    }

    fn busy(&self) -> bool {
        false
    }

    fn cwd(&self) -> PathBuf {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    /// `hub.controller(sid)`: `None` means `ApiError 404 "No such session."`.
    fn context(&self, sid: &str) -> Option<SessionCtx>;

    fn controllers(&self) -> Vec<SessionCtx> {
        Vec::new()
    }

    /// `Controller.idle()` (`control.py`): refuse while a turn is running (409). `Ok(())` means nothing is busy.
    fn idle(&self, _cwd: &Path) -> Result<(), ActionError> {
        Ok(())
    }

    /// `hub.projects(cwd, 10**6)` as the resolved folder paths the sidebar lists.
    fn projects(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn list_project(&self, _path: &str) {}

    /// `hub.listed_sessions()`: `session.info` dicts, newest first.
    fn listed_sessions(&self) -> Vec<Value> {
        Vec::new()
    }

    /// `hub.listed_sessions(lambda s: bool(s.get("interactive")))` for Activity (`tasks`, 0.2.2).
    ///
    /// Upstream filters on the session header before resolving missing titles, so a headless job's large untitled
    /// transcript is never read; the default filters after listing, and a host that can filter early overrides it.
    fn listed_task_sessions(&self) -> Vec<Value> {
        self.listed_sessions()
            .into_iter()
            .filter(|session| py_truthy(session.get("interactive")))
            .collect()
    }

    /// `hub.row(s)`.
    fn row(&self, _record: &Value) -> Value {
        Value::Object(Map::new())
    }

    /// `hub.credentials()` (`server.Hub.credentials`): the credential rows the page draws settings from. The `limits`
    /// action reads only the ones with `present: true`; the default is "no credentials", never a made-up row.
    fn credentials(&self) -> Vec<Value> {
        Vec::new()
    }

    fn terminals(&self) -> Vec<TerminalRef> {
        Vec::new()
    }

    /// Whether a terminal is open in that folder (`workbench.locked`).
    fn terminal_in(&self, _cwd: &Path) -> bool {
        false
    }

    /// `terminal.read(after)`.
    fn terminal_read(&self, _id: &str, _after: i64) -> Value {
        Value::Null
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Gitflow (`gitflow.py`), which the `git-summary` GET and the Git sub-operations share.

pub mod flow;

// ---------------------------------------------------------------------------------------------------------------
// The Git sub-operations (`workbench.git`). Upstream they hang off the POST `git` action; the engine lives
// here so `get.rs` (and the POST workstream) share one implementation and one set of checks.

pub mod gitops;

// ---------------------------------------------------------------------------------------------------------------
// `endpoint()` (`workbench.endpoint`), needed by the Git remote check.

/// A bare-bones `urlsplit` for the endpoint rules: no crate dependency, and the three refusals are the contract.
pub fn endpoint(value: &Value) -> Result<String, ActionError> {
    let Some(text) = value.as_str() else {
        return Err(ActionError::bad("An endpoint must be a URL."));
    };
    let Some((scheme, rest)) = text.split_once("://") else {
        return Err(ActionError::bad("Invalid endpoint URL."));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    if let Some((userinfo, _host)) = authority.rsplit_once('@') {
        let (user, password) = match userinfo.split_once(':') {
            Some((user, password)) => (user, password),
            None => (userinfo, ""),
        };
        if !user.is_empty() || !password.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    if let Some(query) = tail.split_once('?').map(|(_, query)| query) {
        let query = query.split('#').next().unwrap_or("");
        if !query.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    if let Some(fragment) = tail.split_once('#').map(|(_, fragment)| fragment) {
        if !fragment.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    let host = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    let host = match host.rfind(']') {
        Some(end) => &host[..=end],
        None => host.split(':').next().unwrap_or(""),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if host.is_empty() {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    if scheme != "https" && !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(ActionError::bad(
            "Remote endpoints must use HTTPS. HTTP is allowed only on loopback.",
        ));
    }
    Ok(text.trim_end_matches('/').to_string())
}

// ---------------------------------------------------------------------------------------------------------------
// The connections layer (`connections.py`), shared by the GET and POST actions.

/// `session.CONNECTION_SETTINGS`: the keys a profile carries, in upstream's order.
pub(crate) const CONNECTION_SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
    "compaction",
];

/// `providers.get(name)`: the default address and key variable of a known provider (`connections.identity` needs
/// them). An unknown name gets the Responses defaults, which is what upstream's `providers.get` raises past — the
/// callers below only use it for a provider they have already accepted.
pub(crate) fn provider_defaults(name: &str) -> (&'static str, &'static str) {
    match name {
        "anthropic" => ("https://api.anthropic.com", "ANTHROPIC_API_KEY"),
        "openai-chat" => ("", "OPENAI_API_KEY"),
        "copilot" => ("https://api.githubcopilot.com", "COPILOT_GITHUB_TOKEN"),
        _ => ("https://api.openai.com/v1", "OPENAI_API_KEY"),
    }
}

/// `connections.config_of`: the connection-shaped keys as they stand.
pub(crate) fn config_of(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = settings.get(*key) {
            out.insert((*key).to_string(), value.clone());
        }
    }
    out
}

/// `connections.identity`: the five fields that say which connection a config names.
pub(crate) fn identity(config: &Map<String, Value>) -> (String, String, String, String, Value) {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses")
        .to_string();
    let (default_base, default_env) = provider_defaults(&name);
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto")
        .to_string();
    if mode == "auto" && (name != "openai-responses" || base != default_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_env)
        .to_string();
    (
        name,
        base,
        env,
        mode,
        config.get(k::GATEWAY).cloned().unwrap_or(Value::Null),
    )
}

/// `connections.label`: the service's own label where its address and key match a preset of
/// `session.SERVICES`, else "Current connection". The address is matched through `service_of`, so a region or resource
/// the preset leaves open does not stop it being that service.
pub(crate) fn label(config: &Map<String, Value>) -> String {
    if py_truthy(config.get(k::GATEWAY)) {
        return "Gateway".to_string();
    }
    if config.get(k::PROVIDER).and_then(Value::as_str) == Some("copilot") {
        return "GitHub Copilot".to_string();
    }
    let mine = identity(config);
    let Some(found) = freehand_session::presets::service_of(&mine.0, &mine.1) else {
        return "Current connection".to_string();
    };
    let Some(preset) = freehand_session::presets::service(found) else {
        return "Current connection".to_string();
    };
    // `identity(session.SERVICES[found])[2]`: the preset's own variable, or the provider's when it stores none
    // (the two Google-signed presets).
    let preset_env = preset
        .api_key_env
        .unwrap_or_else(|| freehand_session::presets::provider_api_key_env(preset.provider));
    if mine.2 == preset_env {
        return preset.label.to_string();
    }
    "Current connection".to_string()
}

/// `re.sub(r"[^A-Za-z0-9_.-]", "-", text)`: every character outside the POSIX-safe set becomes a dash.
fn slug(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

/// `connections.valid_icon` (0.2.1): a connection badge is `{"text", "color"}` — one or two printable,
/// untrimmed characters and a `#rrggbb` colour — and exactly those two keys.
pub(crate) fn valid_icon(icon: &serde_json::Value) -> bool {
    let Some(map) = icon.as_object() else {
        return false;
    };
    if map.len() != 2 || !map.contains_key("text") || !map.contains_key("color") {
        return false;
    }
    let (Some(text), Some(color)) = (
        map.get("text").and_then(serde_json::Value::as_str),
        map.get("color").and_then(serde_json::Value::as_str),
    ) else {
        return false;
    };
    let count = text.chars().count();
    if !(1..=2).contains(&count) || text.trim() != text {
        return false;
    }
    // Python's `str.isprintable()`: no control or format character, no separator except the plain space.
    if !text.chars().all(|ch| {
        ch == ' '
            || !(ch.is_control()
                || matches!(
                    ch,
                    '\u{a0}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{200b}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{feff}'
                        | '\u{fffe}'
                        | '\u{ffff}'
                ))
    }) {
        return false;
    }
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}
