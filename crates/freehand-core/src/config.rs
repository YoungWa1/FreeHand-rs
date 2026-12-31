//! `DEFAULT_CONFIG` (agent.DEFAULT_CONFIG) and the `config.json` overlay (`load_config`, 887-905).
//!
//! The 34 `_doc` strings are what a person reads in `config.json` to understand each setting, so they are copied
//! character for character from the Python source: `tests/parity.rs` compares the whole object against
//! `tests/fixtures/default_config.json` (keys, order, values and the nested `compaction` / `_doc` objects).

use serde_json::{json, Map, Value};
use std::path::Path;

/// An ordered JSON object: `serde_json` runs with `preserve_order`, so a `Cfg` keeps `config.json`'s key order.
pub type Cfg = Map<String, Value>;

/// `_compaction.DEFAULTS`: the four keys, fresh on every call (a shared one would be mutated by callers).
pub fn compaction_defaults() -> Value {
    json!({
        "enabled": false,
        "threshold_tokens": null,
        "reserve_tokens": 16384,
        "keep_recent_tokens": 20000,
    })
}

/// `DEFAULT_CONFIG`, freshly built on every call (the Python `dict(DEFAULT_CONFIG)` copy).
pub fn default_config() -> Value {
    Value::Object(default_config_map())
}

/// The same as [`default_config`], already an object, for callers that merge into it.
pub fn default_config_map() -> Cfg {
    let doc = json!({
        "model": "logical model name sent to the API (the proxy at api_base maps it to deployments)",
        "api_base": "OpenAI-compatible Responses API base URL including the version; POST {api_base}/responses",
        "provider": "openai-responses | anthropic | openai-chat: the API, and the native format of transcript.json",
        "api_key_env": "environment variable holding the API key; unset = no key (e.g. behind a proxy)",
        "auth": "auto | chatgpt | api_key | google | none: auto uses the ChatGPT sign-in (`freehand login`) when there \
                 is one, otherwise the API key from api_key_env, otherwise no Authorization header; google sends an \
                 access token from the Google Cloud sign-in (Vertex AI)",
        "stream": "stream responses as server-sent events; always on with a ChatGPT sign-in, which requires it",
        "prompt_cache_key": "send the session ID as prompt_cache_key and as the session_id header, so the provider \
                             routes every turn of the session to the same prompt cache",
        "reasoning_effort": "low | medium | high: reasoning effort of every model call",
        "reasoning_summary": "auto | concise | detailed: ask for reasoning summaries to show the person; null = none",
        "service_tier": "openai-responses: processing tier sent unchanged, e.g. priority; null = omit the field",
        "progress_updates": "progress instructions and bounded silence reminders; interactive sessions default to true",
        "max_output_tokens": "cap on output tokens per model call; null = no cap",
        "parallel_tool_calls": "whether the model may emit several tool calls in one turn (they run in order)",
        "keep_reasoning_items": "keep encrypted reasoning items in the transcript (continuity of reasoning across \
                                turns)",
        "workdir": "cwd of bash and the base for relative paths",
        "bash_timeout_s": "default seconds before a bash command is killed (bash may pass timeout_s per call)",
        "cache_keepalive_s": "anthropic: while a command runs, refresh the prompt cache this many seconds after the \
                             last request began, so that a wait longer than the cache's five-minute lifetime does \
                             not make the next call write the whole context again; null or 0 = never",
        "cache_keepalive_max": "most refreshes during one command; null = as many as cost less than writing the \
                               context again at the model's prices",
        "tool_output_max_chars": "a tool result longer than this is truncated in the middle in the transcript; the full text is saved under log/outputs/",
        "image_max_bytes": "largest image file attached from the person's message (pasted, dropped or named)",
        "status_line": "append a one-line status (turn, context size, tokens, cost, elapsed) after every turn",
        "max_turns": "maximum loop iterations per run or user message; null = unlimited",
        "max_cost_usd": "the loop stops when the accumulated cost exceeds this; null = unlimited",
        "pricing_per_token": "USD per token used for the cost shown to you: input, cached_input, output and optionally \
                              cache_write (default: the input rate); null = the built-in price of the model (a gateway \
                              prefix such as gw- is ignored), or no cost shown when the model is unknown",
        "context_window": "the model's context window in tokens, shown to you in the status line; null = not shown",
        "shell_environment_policy": "Subprocess env filter: inherit (all|core|none), \
                                     ignore_default_excludes, exclude, include_only, set",
        "send_reasoning": "openai-chat: auto | true | false: send earlier reasoning back where the model expects it",
        "request_extra": "openai-chat: extra request fields for the service, e.g. {\"reasoning\": {\"effort\": \
                         \"high\"}}",
        "retry_budget_s": "optional cap on accumulated retry waits per model call, excluding request time; \
                           null = use retry counts and keep waiting for a lost network",
        "request_max_retries": "HTTP request retries (0-100, default 4)",
        "stream_max_retries": "stream reconnection retries per transport (0-100, default 5)",
        "unbounded_connection_retries": "keep waiting for failed remote connections until cancelled",
        "stream_idle_timeout_ms": "milliseconds without response data before reconnecting (default 300000)",
        "accounts": "gateway prefix -> one account behind it, e.g. {\"gw-\": \"team-a\"}: gw-gpt-6-astra is \
                     requested as gw/gpt-6-astra@team-a (LiteLLM deployment names); null = the gateway picks",
    });

    json!({
        "model": "gpt-6-astra",
        "api_base": "https://api.openai.com/v1",
        "provider": "openai-responses",
        "api_key_env": "OPENAI_API_KEY",
        "auth": "auto",
        "stream": true,
        "prompt_cache_key": true,
        "reasoning_effort": "high",
        "reasoning_summary": null,
        "service_tier": null,
        "progress_updates": false,
        "max_output_tokens": null,
        "parallel_tool_calls": true,
        "keep_reasoning_items": true,
        "compaction": compaction_defaults(),
        "workdir": "/app",
        "bash_timeout_s": 120,
        "cache_keepalive_s": 240,
        "cache_keepalive_max": null,
        "tool_output_max_chars": 40000,
        "image_max_bytes": 4000000,
        "status_line": true,
        "max_turns": 1000,
        "max_cost_usd": null,
        "pricing_per_token": null,
        "context_window": null,
        "shell_environment_policy": null,
        "send_reasoning": "auto",
        "request_extra": null,
        "accounts": null,
        "retry_budget_s": null,
        "request_max_retries": 4,
        "stream_max_retries": 5,
        "unbounded_connection_retries": true,
        "stream_idle_timeout_ms": 300000,
        "_doc": doc,
    })
    .as_object()
    .cloned()
    .expect("DEFAULT_CONFIG is a JSON object")
}

/// Python `bool(value)`: `None`, `False`, `0`, `""` and empty containers are falsy (used by `load_config`'s
/// `if not data.get("api_key_env")`).
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `_compaction.validate(value)` (`runtime/compaction.py`): the strict shape `load_config` enforces before a
/// `config.json` is accepted. `None` is valid (the defaults apply); any unknown key, wrong type, or out-of-range
/// budget is an error. Shared by `Config::load` and the session settings validators (F0 / F25 / F90).
pub fn validate_compaction(value: &Value) -> Result<(), String> {
    const DEFAULTS: [&str; 4] = ["enabled", "threshold_tokens", "reserve_tokens", "keep_recent_tokens"];
    const MAX_SAFE: u64 = (1u64 << 53) - 1;
    if value.is_null() {
        return Ok(());
    }
    let Some(object) = value.as_object() else {
        return Err("compaction must be a JSON object".to_string());
    };
    if object
        .keys()
        .any(|key| !DEFAULTS.contains(&key.as_str()) && key != "model_overrides")
    {
        return Err("unknown compaction setting".to_string());
    }
    if let Some(enabled) = object.get("enabled") {
        if !enabled.is_boolean() {
            return Err("compaction.enabled must be true or false".to_string());
        }
    }
    fn budgets(obj: &Map<String, Value>) -> Result<(), String> {
        for key in ["threshold_tokens", "reserve_tokens", "keep_recent_tokens"] {
            let Some(item) = obj.get(key) else { continue };
            if item.is_null() && key == "threshold_tokens" {
                continue;
            }
            let minimum = if key == "threshold_tokens" { 1 } else { 0 };
            // Python `type(n) is int`: a float such as `1.0` or a string is rejected even if it looks numeric.
            let valid = item.as_u64().is_some_and(|n| n >= minimum && n <= MAX_SAFE);
            if !valid {
                let label = if key == "threshold_tokens" {
                    "positive"
                } else {
                    "non-negative"
                };
                return Err(format!("compaction.{key} must be a {label} safe integer"));
            }
        }
        Ok(())
    }
    budgets(object)?;
    if let Some(overrides) = object.get("model_overrides") {
        let Some(overrides) = overrides.as_object() else {
            return Err("compaction.model_overrides must be an object".to_string());
        };
        for (key, entry) in overrides {
            let Some(entry) = entry.as_object() else {
                return Err("compaction.model_overrides uses provider/model keys and object values".to_string());
            };
            if !key.contains('/') {
                return Err("compaction.model_overrides uses provider/model keys and object values".to_string());
            }
            if entry
                .keys()
                .any(|key| !["threshold_tokens", "reserve_tokens", "keep_recent_tokens"].contains(&key.as_str()))
            {
                return Err("model compaction overrides only accept token budgets".to_string());
            }
            budgets(entry)?;
        }
    }
    Ok(())
}

/// `DEFAULT_CONFIG` overlaid with `config.json`: a shallow merge, like Python's `dict.update`.
///
/// Known keys keep their default position; unknown keys are appended, so a session's own settings survive a reload.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    value: Cfg,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            value: default_config_map(),
        }
    }
}

impl Config {
    /// `dict(DEFAULT_CONFIG)` then `cfg.update(data)`: every key of `data` wins, unknown keys are kept.
    pub fn from_value(value: &Value) -> Self {
        let mut merged = default_config_map();
        if let Some(over) = value.as_object() {
            for (key, item) in over {
                merged.insert(key.clone(), item.clone());
            }
        }
        Self { value: merged }
    }

    /// Read `root/config.json` with the same post-processing as upstream `agent.Agent.load_config`:
    ///
    /// * a missing file is created holding `DEFAULT_CONFIG`;
    /// * invalid JSON, a non-object, an invalid `compaction`, or a non-boolean `progress_updates` is reported as a
    ///   note and the defaults are used (upstream keeps the previous settings, which for a fresh load are the same);
    /// * after the shallow merge, a missing or falsy `api_key_env` becomes `null` instead of `DEFAULT_CONFIG`'s
    ///   `OPENAI_API_KEY`, so a custom `api_base` does not receive that key (F0).
    pub fn load(root: impl AsRef<Path>) -> (Self, Option<String>) {
        let path = root.as_ref().join("config.json");
        let raw = match crate::fsutil::read_text(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // `write_json(p, DEFAULT_CONFIG)`: indent=1, UTF-8, trailing newline; best effort.
                let text = crate::jsonpy::dumps_indent(&default_config()) + "\n";
                return match crate::fsutil::write_atomic_unique(&path, text.as_bytes()) {
                    Ok(()) => (Self::default(), None),
                    Err(error) => (
                        Self::default(),
                        Some(format!("{}: {error}; using the defaults", path.display())),
                    ),
                };
            }
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("{}: {err}; using the defaults", path.display())),
                )
            }
        };
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!(
                        "{}: config.json is not valid JSON ({err}); using the defaults",
                        path.display()
                    )),
                )
            }
        };
        let Some(data) = value.as_object() else {
            return (
                Self::default(),
                Some(format!(
                    "{}: config.json must be a JSON object; using the defaults",
                    path.display()
                )),
            );
        };
        if let Err(error) = validate_compaction(data.get("compaction").unwrap_or(&Value::Null)) {
            return (
                Self::default(),
                Some(format!(
                    "{}: config.json is not valid JSON ({error}); using the defaults",
                    path.display()
                )),
            );
        }
        for key in ["progress_updates", "request_user_input"] {
            if let Some(value) = data.get(key) {
                if !value.is_boolean() {
                    return (
                        Self::default(),
                        Some(format!(
                            "{}: config.json is not valid JSON ({key} must be true or false); using the defaults",
                            path.display()
                        )),
                    );
                }
            }
        }
        let mut config = Self::from_value(&value);
        let named = data.get("api_key_env").map(py_truthy).unwrap_or(false);
        if !named {
            config.value.insert("api_key_env".to_string(), Value::Null);
        }
        (config, None)
    }

    /// A setting by name, including keys the defaults do not know.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.value.get(key)
    }

    /// A string setting: `cfg.get(key) or default`, as the Python readers spell it.
    pub fn str_or(&self, key: &str, default: &str) -> String {
        self.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
    }

    /// A non-negative integer setting; anything else (including a string) takes `default`.
    pub fn u64_or(&self, key: &str, default: u64) -> u64 {
        self.get(key).and_then(crate::jsonnum::as_u64).unwrap_or(default)
    }

    /// A boolean setting; a JSON `true`/`false` only, matching `type(x) is bool` in `load_config`.
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    /// The ordered settings object, for writing `config.json` back.
    pub fn to_value(&self) -> Value {
        Value::Object(self.value.clone())
    }

    /// The settings object without a copy, for callers that only read it.
    pub fn as_map(&self) -> &Cfg {
        &self.value
    }
}

/// 已知配置键名（`config.json` 与会话配置）。集中放在 core 里供 agent、providers、server、CLI 共用：拼错键名
/// 在编译期就会失败，而不是悄悄读到 `None`；常量的值就是上游 Python 使用的字符串，不做任何改名。
pub mod keys {
    pub const MODEL: &str = "model";
    pub const GATEWAY: &str = "gateway";
    pub const API_BASE: &str = "api_base";
    pub const PROVIDER: &str = "provider";
    pub const REASONING_EFFORT: &str = "reasoning_effort";
    pub const API_KEY_ENV: &str = "api_key_env";
    pub const AUTH: &str = "auth";
    pub const CONTEXT_WINDOW: &str = "context_window";
    pub const WORKDIR: &str = "workdir";
    pub const PROMPT: &str = "prompt";
    pub const PROGRESS_UPDATES: &str = "progress_updates";
    pub const REQUEST_USER_INPUT: &str = "request_user_input";
    pub const REQUEST_EXTRA: &str = "request_extra";
    pub const MAX_OUTPUT_TOKENS: &str = "max_output_tokens";
    pub const TOOLS: &str = "tools";
    pub const MAX_TURNS: &str = "max_turns";
    pub const CONNECTIONS: &str = "connections";
    pub const STATUS_LINE: &str = "status_line";
    pub const SERVICE_TIER: &str = "service_tier";
    pub const PROJECTS: &str = "projects";
    pub const PROJECT_SCRIPTS: &str = "project_scripts";
    pub const PROJECT_INSTRUCTIONS: &str = "project_instructions";
    pub const PRICING_PER_TOKEN: &str = "pricing_per_token";
    pub const NEXT_QUESTION: &str = "next_question";
    pub const MODEL_DEFAULTS: &str = "model_defaults";
    pub const MCP_SERVERS: &str = "mcp_servers";
    pub const MAX_COST_USD: &str = "max_cost_usd";
    pub const IMAGE_MAX_BYTES: &str = "image_max_bytes";
    pub const CONNECTION_ID: &str = "connection_id";
    pub const COMPACTION: &str = "compaction";
    pub const ACTIVE_CONNECTION: &str = "active_connection";
    pub const UPDATE_CHECK: &str = "update_check";
    pub const UNBOUNDED_CONNECTION_RETRIES: &str = "unbounded_connection_retries";
    pub const TOOL_OUTPUT_MAX_CHARS: &str = "tool_output_max_chars";
    pub const STREAM_IDLE_TIMEOUT_MS: &str = "stream_idle_timeout_ms";
    pub const SESSION_TITLES: &str = "session_titles";
    pub const RETRY_BUDGET_S: &str = "retry_budget_s";
    pub const PROMPT_CACHE_KEY: &str = "prompt_cache_key";
    pub const MOUSE: &str = "mouse";
    pub const MODEL_CATALOG_URL: &str = "model_catalog_url";
    pub const MID_TURN_STEERING: &str = "mid_turn_steering";
    pub const KEEP_REASONING_ITEMS: &str = "keep_reasoning_items";
    pub const INSTRUCTION_FALLBACKS: &str = "instruction_fallbacks";
    pub const FOOTER_COMMAND: &str = "footer_command";
    pub const EDITOR_MODE: &str = "editor_mode";
    pub const CONTEXT_PROMPT: &str = "context_prompt";
    pub const CACHE_KEEPALIVE_S: &str = "cache_keepalive_s";
    pub const ACCOUNTS: &str = "accounts";
}

/// `&Value` 之上的强类型只读配置视图：不复制、不改写底层保序 JSON，读取语义与 Python `cfg.get(key)` 一致
/// （字符串键只接受字符串，布尔与数值同理）；写回仍走原来的 `Value`，未知字段与键顺序不受影响。
#[derive(Debug, Clone, Copy)]
pub struct Settings<'a> {
    raw: &'a Value,
}

impl<'a> Settings<'a> {
    /// 从一份配置 JSON 建立视图。
    pub fn new(raw: &'a Value) -> Self {
        Self { raw }
    }

    /// 原始 JSON，供需要原型的路径（例如把请求字段原样写进请求体）使用。
    pub fn raw(self) -> &'a Value {
        self.raw
    }

    /// 某一配置键的原始值（任意类型）。
    pub fn get(self, key: &str) -> Option<&'a Value> {
        self.raw.get(key)
    }

    /// 某个键的字符串值；缺失或非字符串为 `None`。
    pub fn str_of(self, key: &str) -> Option<&'a str> {
        self.get(key).and_then(Value::as_str)
    }

    /// `cfg["model"]` 的字符串视图。
    pub fn model(self) -> Option<&'a str> {
        self.str_of(keys::MODEL)
    }

    /// `cfg["provider"]` 的字符串视图。
    pub fn provider(self) -> Option<&'a str> {
        self.str_of(keys::PROVIDER)
    }

    /// `cfg["reasoning_effort"]` 的字符串视图。
    pub fn reasoning_effort(self) -> Option<&'a str> {
        self.str_of(keys::REASONING_EFFORT)
    }

    /// `cfg["api_base"]` 的字符串视图。
    pub fn api_base(self) -> Option<&'a str> {
        self.str_of(keys::API_BASE)
    }

    /// `cfg["api_key_env"]` 的字符串视图。
    pub fn api_key_env(self) -> Option<&'a str> {
        self.str_of(keys::API_KEY_ENV)
    }

    /// `cfg["auth"]` 的字符串视图。
    pub fn auth(self) -> Option<&'a str> {
        self.str_of(keys::AUTH)
    }

    /// `cfg["workdir"]` 的字符串视图。
    pub fn workdir(self) -> Option<&'a str> {
        self.str_of(keys::WORKDIR)
    }

    /// `bool(cfg.get(keys::GATEWAY))`：经 Python 真值规则判断。
    pub fn gateway(self) -> bool {
        self.get(keys::GATEWAY).is_some_and(crate::py::truthy)
    }

    /// `cfg.get(keys::PROGRESS_UPDATES) is True`：只认 JSON `true`。
    pub fn progress_updates(self) -> bool {
        matches!(self.get(keys::PROGRESS_UPDATES), Some(Value::Bool(true)))
    }
}

impl<'a> Settings<'a> {
    /// `cfg.get(keys::PROMPT) or None` 的原始值（缺失为 `null`）。
    pub fn prompt(self) -> &'a Value {
        self.get(keys::PROMPT).unwrap_or(&Value::Null)
    }

    /// `cfg.get(keys::TOOLS) or None` 的原始值（缺失为 `null`）。
    pub fn tools(self) -> &'a Value {
        self.get(keys::TOOLS).unwrap_or(&Value::Null)
    }

    /// `cfg.get(keys::COMPACTION)` 的值（校验/解析在调用方）。
    pub fn compaction(self) -> Option<&'a Value> {
        self.get(keys::COMPACTION)
    }

    /// `cfg.get(keys::REQUEST_EXTRA)` 为对象时返回它。
    pub fn request_extra(self) -> Option<&'a Map<String, Value>> {
        self.get(keys::REQUEST_EXTRA).and_then(Value::as_object)
    }

    /// `cfg.get(keys::PRICING_PER_TOKEN)` 为对象时返回它。
    pub fn pricing_per_token(self) -> Option<&'a Map<String, Value>> {
        self.get(keys::PRICING_PER_TOKEN).and_then(Value::as_object)
    }

    /// `cfg.get(keys::CONTEXT_WINDOW)` 的整数视图。
    pub fn context_window(self) -> Option<u64> {
        self.get(keys::CONTEXT_WINDOW).and_then(crate::jsonnum::to_u64)
    }

    /// `cfg.get(keys::MAX_TURNS)` 的整数视图。
    pub fn max_turns(self) -> Option<u64> {
        self.get(keys::MAX_TURNS).and_then(crate::jsonnum::as_u64)
    }

    /// `cfg.get(keys::MAX_COST_USD)`，缺席与 `null` 都表示没有预算。
    pub fn max_cost_usd(self) -> Option<&'a Value> {
        self.get(keys::MAX_COST_USD).filter(|value| !value.is_null())
    }

    /// `cfg.get(keys::RETRY_BUDGET_S)` 的浮点视图。
    pub fn retry_budget_s(self) -> Option<f64> {
        self.get(keys::RETRY_BUDGET_S).and_then(Value::as_f64)
    }

    /// `cfg.get(keys::CACHE_KEEPALIVE_S)` 的原始值。
    pub fn cache_keepalive_s(self) -> Option<&'a Value> {
        self.get(keys::CACHE_KEEPALIVE_S)
    }

    /// `cfg.get(keys::KEEP_REASONING_ITEMS)` 的原始值。
    pub fn keep_reasoning_items(self) -> Option<&'a Value> {
        self.get(keys::KEEP_REASONING_ITEMS)
    }

    /// `cfg.get(keys::STATUS_LINE)` 的原始值。
    pub fn status_line(self) -> Option<&'a Value> {
        self.get(keys::STATUS_LINE)
    }
}

#[cfg(test)]
mod settings_view_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_typed_settings_view_reads_what_cfg_get_reads() {
        let cfg = json!({
            "model": "gpt-x",
            "provider": "openai-responses",
            "reasoning_effort": "high",
            "gateway": true,
            "progress_updates": true,
            "context_window": 128000,
            "max_cost_usd": null,
            "retry_budget_s": 30.0,
            "prompt": {"x": 1},
            "request_extra": {"a": 1},
            "pricing_per_token": {"in": 0.1}
        });
        let settings = Settings::new(&cfg);
        assert_eq!(settings.model(), Some("gpt-x"));
        assert_eq!(settings.provider(), Some("openai-responses"));
        assert_eq!(settings.reasoning_effort(), Some("high"));
        assert!(settings.gateway());
        assert!(settings.progress_updates());
        assert_eq!(settings.context_window(), Some(128000));
        assert!(settings.max_cost_usd().is_none(), "null means no budget");
        assert_eq!(settings.retry_budget_s(), Some(30.0));
        assert_eq!(settings.prompt(), &json!({"x": 1}));
        assert!(settings
            .request_extra()
            .is_some_and(|map| map.get("a") == Some(&json!(1))));
        assert!(settings.pricing_per_token().is_some());

        // Missing keys and wrong types read the way `cfg.get(key)` reads them: None / falsy / null.
        let empty_json = json!({});
        let empty = Settings::new(&empty_json);
        assert_eq!(empty.model(), None);
        assert!(!empty.gateway());
        assert!(!empty.progress_updates());
        assert_eq!(empty.prompt(), &Value::Null);
        let wrong_json = json!({"model": 5, "progress_updates": 1});
        let wrong = Settings::new(&wrong_json);
        assert_eq!(wrong.model(), None);
        assert!(!wrong.progress_updates());
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("freehand-config-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("temporary directory");
        path
    }

    #[test]
    fn request_user_input_accepts_booleans_and_rejects_every_other_json_type() {
        let root = scratch_dir("request-user-input");
        let path = root.join("config.json");

        std::fs::write(&path, r#"{"request_user_input":false}"#).unwrap();
        let (config, note) = Config::load(&root);
        assert_eq!(config.get(keys::REQUEST_USER_INPUT), Some(&json!(false)));
        assert!(note.is_none(), "{note:?}");

        for invalid in [json!(null), json!(0), json!(1), json!("false"), json!([])] {
            std::fs::write(&path, json!({"request_user_input": invalid}).to_string()).unwrap();
            let (config, note) = Config::load(&root);
            assert!(
                note.as_deref()
                    .is_some_and(|text| text.contains("request_user_input must be true or false")),
                "{note:?}"
            );
            assert_eq!(config.get(keys::REQUEST_USER_INPUT), None);
        }

        let _ = std::fs::remove_dir_all(root);
    }
}
