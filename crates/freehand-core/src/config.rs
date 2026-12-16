//! `DEFAULT_CONFIG` (agent.DEFAULT_CONFIG) and the `config.json` overlay (`load_config`, 887-905).
//!
//! The 32 `_doc` strings are what a person reads in `config.json` to understand each setting, so they are copied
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
        "tool_output_max_chars": "a tool result longer than this is truncated in the middle in the transcript; \
                                  the full text is saved under log/outputs/",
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

    /// Read `root/config.json`, falling back to the defaults when it is missing, unreadable or not a JSON object.
    ///
    /// The second part is the note to show the person (`None` on a clean load); it never aborts the session, exactly
    /// like `load_config`, where an invalid file leaves the previous settings in effect.
    pub fn load(root: impl AsRef<Path>) -> (Self, Option<String>) {
        let path = root.as_ref().join("config.json");
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (
                    Self::default(),
                    Some(format!("{}: no config.json; using the defaults", path.display())),
                )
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
        if !value.is_object() {
            return (
                Self::default(),
                Some(format!(
                    "{}: config.json must be a JSON object; using the defaults",
                    path.display()
                )),
            );
        }
        (Self::from_value(&value), None)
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
