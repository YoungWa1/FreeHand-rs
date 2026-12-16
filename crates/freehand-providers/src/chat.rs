//! The OpenAI-compatible Chat Completions API: request body, stream increments, and how a stream ends.
//!
//! Ported from `providers.Chat` and the family helpers it calls
//! (`providers.Chat`). As in [`crate::responses`], the body is a JSON value rather than typed structs, because
//! the transcript already is JSON and unknown vendor fields must survive.
//!
//! The two contract points that differ from Responses, and that this module exists to keep straight:
//!
//! * Chat merges `cfg["request_extra"]` into the body, last, so a user field wins over everything
//!   (`providers.Responses`). Responses has no such line.
//! * A Chat stream is complete as soon as any chunk carried a `finish_reason`; `[DONE]` is optional
//!   (`providers.Responses`). Responses is complete only on `response.completed`.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::anthropic::valid_image_source;
use crate::error::{ModelError, StreamFailure, StreamInterrupted};
use crate::jsonpy;
use crate::sse::SseEvent;
use freehand_core::hash::sha256_hex;
use freehand_core::jsonnum;
use freehand_core::py::py_int;
use freehand_core::py::py_str;
pub(crate) use freehand_core::py::truthy as py_truthy;

/// Hosts whose Chat endpoint expects earlier `reasoning_content` back during a tool-call turn
/// (`providers.Chat`).
const INTERLEAVED_HOSTS: [&str; 11] = [
    "deepseek.com",
    "moonshot.ai",
    "moonshot.cn",
    "kimi.ai",
    "kimi.com",
    "bigmodel.cn",
    "z.ai",
    "minimax.io",
    "minimax.cn",
    "minimaxi.com",
    "aliyuncs.com",
];

/// The `fill_empty` host list is deliberately shorter than [`INTERLEAVED_HOSTS`]
/// (`providers._abortable_opener._HTTPConn.connect`): MiniMax and Aliyun accept a missing `reasoning_content`, DeepSeek and Kimi reject it.
const FILL_EMPTY_HOSTS: [&str; 7] = [
    "deepseek.com",
    "moonshot.ai",
    "moonshot.cn",
    "kimi.ai",
    "kimi.com",
    "bigmodel.cn",
    "z.ai",
];

/// Model families whose Chat endpoint is known to want reasoning echoed back (`providers.Chat`).
const MISTRAL_MODELS: [&str; 5] = ["mistral", "codestral", "devstral", "ministral", "pixtral"];

/// Fields stripped from an assistant message when the target does not take reasoning back
/// (`providers.Chat`).
const REASONING_KEYS: [&str; 3] = ["reasoning_content", "reasoning", "reasoning_details"];

/// The `data:` payload that closes a stream, compared after `strip()` (`providers.Chat`).
pub const DONE: &str = "[DONE]";

/// What a model name and an API base say about the target (`_chat_target`, `providers._chat_target`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTarget {
    /// The API base's hostname, lower-cased; empty when `api_base` has none.
    pub host: String,
    /// The configured model name, lower-cased, with any provider prefix still on it.
    pub raw: String,
    /// `raw` with the provider prefix (`…/`) and any `@account` suffix removed.
    pub slug: String,
}

/// The provider fields that carry an effort level, in the order `_chat_effort` inserts them
/// (`providers._chat_effort`).
///
/// This returns the *fragment to merge into the body*, not a sub-key of it.
pub fn effort(effort: Option<&Value>, host: &str, slug: &str) -> Map<String, Value> {
    let Some(effort) = effort.filter(|v| py_truthy(v)) else {
        return Map::new();
    };
    let eff = py_str(effort);
    let off = eff == "none" || eff == "off";
    let mut out = Map::new();

    if host.contains("openrouter.ai") {
        out.insert(
            "reasoning".into(),
            json!({"effort": if off { "none".to_string() } else { eff }}),
        );
        return out;
    }
    if host.ends_with("deepseek.com") || starts_with_any(slug, &["deepseek-reasoner", "deepseek-v3.2", "deepseek-v4"]) {
        out.insert(
            "thinking".into(),
            json!({"type": if off { "disabled" } else { "enabled" }}),
        );
        if !off && starts_with_any(slug, &["deepseek-v4", "deepseek-flash"]) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if ends_with_any(host, &["moonshot.ai", "moonshot.cn", "kimi.ai", "kimi.com"])
        || starts_with_any(slug, &["kimi-k2", "kimi-k3"])
    {
        if slug.starts_with("kimi-k3") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("kimi-k2.7") {
            // kimi-k2.7 always thinks: `off` is ignored (`providers._TrackedNetStream.__init__`).
            out.insert("thinking".into(), json!({"type": "enabled"}));
        } else if starts_with_any(slug, &["kimi-k2.5", "kimi-k2.6"]) {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "enabled" }}),
            );
        }
        return out;
    }
    if ends_with_any(host, &["bigmodel.cn", "z.ai"])
        || starts_with_any(slug, &["glm-4.5", "glm-4.6", "glm-4.7", "glm-5"])
    {
        // `re.match(r"glm-(?:5\.[3-9]|[6-9])", slug)` (`providers._StallWatch.error`): GLM-5.3 and later always think; a
        // disabled request is an error there, so `off` still reports `enabled` and drops the effort.
        if glm_thinks_regardless(slug) {
            out.insert("thinking".into(), json!({"type": "enabled"}));
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("glm-5.2") && !off {
            // GLM-5.2 takes an effort only when one was actually asked for (`providers._TrackedNetStream.__getattr__`).
            out.insert("thinking".into(), json!({"type": "enabled"}));
            out.insert("reasoning_effort".into(), Value::String(eff));
        } else {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "enabled" }}),
            );
        }
        return out;
    }
    if slug == "minimax-m4" && matches!(host, "api.minimax.io" | "api.minimax.cn" | "api.minimaxi.com") {
        // M4 always reasons adaptively; off/none are not valid effort values (`providers.get`). The host
        // match is exact equality, not a suffix: a gateway carrying the name does not get this rule.
        if matches!(eff.as_str(), "low" | "medium" | "high" | "xhigh" | "max") {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if ends_with_any(host, &["minimax.io", "minimax.cn", "minimaxi.com"])
        || starts_with_any(slug, &["minimax-m2", "minimax-m3"])
    {
        // M3.1-Flash always thinks and takes low..max; disabled/none is a 400, so `off` sends nothing
        // (`providers._hook_httpx_sockets`). M3 (before 3.1) switches adaptive thinking. M2.x always thinks.
        if slug.starts_with("minimax-m3.1") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("minimax-m3") {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "adaptive" }}),
            );
        }
        return out;
    }
    if ends_with_any(host, &["aliyuncs.com", "qwencloud.com"]) {
        out.insert("enable_thinking".into(), Value::Bool(!off));
        if !off && starts_with_any(slug, &["qwen3.8", "qwen4"]) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if host.ends_with("mistral.ai")
        || starts_with_any(slug, &["mistral-large-4", "mistral-medium-26", "mistral-medium-3"])
    {
        if slug.starts_with("deepseek-v4") {
            // `providers._TrackedNetStream.__getattr__` (0.1.4): hosted DeepSeek takes Mistral's effort field, not DeepSeek's toggle.
            out.insert(
                "reasoning_effort".into(),
                Value::String(if off { "none".to_string() } else { eff }),
            );
        } else if slug.starts_with("mistral-large-4") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if starts_with_any(slug, &["mistral-medium-26", "mistral-medium-3"]) {
            out.insert(
                "reasoning_effort".into(),
                Value::String(if off { "none".to_string() } else { eff }),
            );
        }
        return out;
    }
    if host.ends_with("groq.com") && starts_with_any(slug, &["gpt-oss", "qwen3"]) {
        if !off {
            out.insert("reasoning_effort".into(), Value::String(eff));
        } else if slug.starts_with("qwen3") {
            out.insert("reasoning_effort".into(), Value::String("none".into()));
        }
        return out;
    }
    if host.contains("generativelanguage.googleapis.com")
        || starts_with_any(
            slug,
            &[
                "gemini-2.5",
                "gemini-3",
                "gemini-4",
                "o1",
                "o3",
                "o4",
                "gpt-5",
                "gpt-6",
                "grok-3-mini",
                "grok-4",
                "qwen3",
                "qwen4",
            ],
        )
    {
        // Gemini's own endpoint maps "off" to its default instead of naming an effort (`providers._post`).
        if !(off && host.contains("generativelanguage.googleapis.com")) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
    }
    out
}

/// `(send_reasoning, fill_empty_on_tool_calls)` (`providers._abortable_opener.wrap_create.create`).
///
/// The default setting is `"auto"`: the host and model decide, and so does whether the transcript already carries
/// `reasoning_details` (OpenRouter verifies them).
pub fn sends_reasoning(setting: Option<&Value>, host: &str, slug: &str, items: &[Value]) -> (bool, bool) {
    let interleaved = ends_with_any(host, &INTERLEAVED_HOSTS)
        || interleaved_slug(slug)
        || items.iter().any(|i| {
            i.as_object()
                .is_some_and(|o| o.get("reasoning_details").is_some_and(py_truthy))
        });
    let fill_empty = ends_with_any(host, &FILL_EMPTY_HOSTS) || fill_empty_slug(slug);

    if setting.is_some_and(truthy_setting) {
        return (true, fill_empty);
    }
    if setting.is_some_and(falsy_setting) {
        return (false, false);
    }
    (interleaved || host.contains("openrouter.ai"), fill_empty)
}

/// `Chat.normalize_parts` (`providers.Chat.normalize_parts`, 0.1.5): repair known content-part wrappers on the wire only.
///
/// The editable transcript keeps the original attachments and block names; the sent copy is normalized so a model that
/// pasted an entire image block into its own `image_url` field, or produced an Anthropic `source`, still reaches the
/// API. 0.1.5 also rewrites Responses' `input_text`/`output_text` parts to `text`, carrying `cache_control` along.
pub(crate) fn normalize_parts(items: &[Value]) -> Vec<Value> {
    /// One content block → the block to send (`part` in the upstream closure).
    fn part(block: &Value) -> Value {
        let Some(map) = block.as_object() else {
            return block.clone();
        };
        let Some(kind) = map.get("type").and_then(Value::as_str) else {
            return block.clone();
        };
        let mut cache = Map::new();
        if let Some(cache_control) = map.get("cache_control") {
            cache.insert("cache_control".into(), cache_control.clone());
        }
        if matches!(kind, "input_text" | "output_text") {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                let mut out = Map::new();
                out.insert("type".into(), json!("text"));
                out.insert("text".into(), Value::String(text.to_string()));
                out.extend(cache);
                return Value::Object(out);
            }
            return block.clone();
        }
        if !matches!(kind, "image_url" | "input_image" | "image") {
            return block.clone();
        }
        let mut raw = map.get("image_url").cloned();
        if kind == "image_url" {
            // An already-correct wrapper is passed through untouched, extras included (`providers.Chat.normalize_parts.part`).
            let correct = raw
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|inner| inner.get("url"))
                .and_then(Value::as_str)
                .is_some_and(|url| !url.is_empty());
            if correct {
                return block.clone();
            }
        }
        let mut detail = map.get("detail").cloned();
        if kind == "image" {
            // An Anthropic block might already carry a valid source: it becomes the same `data:` URL or URL.
            raw = None;
            if let Some(source) = map.get("source").filter(|source| valid_image_source(source)) {
                let source = source.as_object().expect("valid sources are objects");
                raw = if source.get("type").and_then(Value::as_str) == Some("url") {
                    source.get("url").cloned()
                } else {
                    let media = py_str(source.get("media_type").unwrap_or(&Value::Null));
                    let data = py_str(source.get("data").unwrap_or(&Value::Null));
                    Some(Value::String(format!("data:{media};base64,{data}")))
                };
            }
        }
        // Models sometimes paste an entire image block into its own `image_url` field: peel one layer at a time.
        while let Some(outer) = raw.as_ref().and_then(Value::as_object) {
            if let Some(nested) = outer.get("detail") {
                detail = Some(nested.clone());
            }
            let url = outer.get("url");
            if url.and_then(Value::as_str).is_some_and(|url| !url.is_empty()) {
                raw = url.cloned();
                break;
            }
            raw = outer.get("image_url").cloned();
        }
        if let Some(url) = raw.as_ref().and_then(Value::as_str).filter(|url| !url.is_empty()) {
            let mut image_url = Map::new();
            image_url.insert("url".into(), Value::String(url.to_string()));
            if let Some(chosen) = detail
                .as_ref()
                .and_then(Value::as_str)
                .filter(|detail| matches!(*detail, "auto" | "low" | "high"))
            {
                image_url.insert("detail".into(), Value::String(chosen.to_string()));
            }
            let mut out = Map::new();
            out.insert("type".into(), json!("image_url"));
            out.insert("image_url".into(), Value::Object(image_url));
            out.extend(cache);
            return Value::Object(out);
        }
        let mut out = Map::new();
        out.insert("type".into(), json!("text"));
        out.insert(
            "text".into(),
            json!("[harness] image not sent: missing or invalid image URL or source."),
        );
        out.extend(cache);
        Value::Object(out)
    }

    items
        .iter()
        .map(|item| match item.get("content").and_then(Value::as_array) {
            Some(content) => {
                let mut copy = item.clone();
                if let Value::Object(object) = &mut copy {
                    object.insert("content".into(), Value::Array(content.iter().map(part).collect()));
                }
                copy
            }
            // `if isinstance(m.get("content"), list)` (`providers.get`): anything else is passed through whole.
            None => item.clone(),
        })
        .collect()
}

/// The request body for one call (`Chat.body`, `providers.Chat.body`).
///
/// * `items` is the transcript as the runtime holds it: Chat `messages` *without* the system message, which comes
///   from `cfg["prompt"]`.
/// * `cfg` is the session's `config.json` as a JSON object: `model`, `api_base`, `prompt`, `stream`,
///   `send_reasoning`, `reasoning_effort`, `max_output_tokens`, `request_extra`, `accounts`, and `no_stream_options`
///   (the sticky `agent._no_stream_options` flag, `providers.Chat`).
/// * `tools` is `agent.tools`: `{"name", "description", "parameters"}` entries, wrapped here into Chat's
///   `{"type": "function", "function": {...}}` shape (`providers.Chat`).
///
/// Field order matters for byte-level comparison, so the body is assembled in upstream's order
/// (`providers._chat_effort`): `model, messages, tools, stream`, then `stream_options`, then
/// `max_tokens`/`max_completion_tokens`, then the `_chat_effort` fragment, then `request_extra`.
///
/// A missing `api_base` is *not* a body problem upstream: `body` is built anyway and `send` raises first
/// (`providers._chat_effort`). Use [`require_api_base`] for that behaviour rather than folding it in here.
pub fn request_body(items: &[Value], cfg: &Value, tools: &[Value]) -> Value {
    let target = target(cfg_get(cfg, "api_base"), cfg_get(cfg, "model"));
    let setting = cfg_get(cfg, "send_reasoning");
    let (send_reasoning, fill_empty) = sends_reasoning(setting, &target.host, &target.slug, items);
    let mistral = target.host.ends_with("mistral.ai") || starts_with_any(&target.slug, &MISTRAL_MODELS);

    let mut messages = vec![json!({
        "role": "system",
        "content": cfg_get(cfg, "prompt").cloned().unwrap_or(Value::Null),
    })];
    // `for it in self.normalize_parts(agent.items)` (`providers.Chat.normalize_parts`): the parts are repaired on the way out
    // only, after `send_reasoning` has been decided against the unmodified transcript.
    let normalized = normalize_parts(items);
    messages.extend(chat_messages(&normalized, send_reasoning, fill_empty, mistral));

    // OpenRouter forwards Anthropic `cache_control` breakpoints on `anthropic/*` models (`providers.Anthropic`).
    if target.host.contains("openrouter.ai")
        && (target.raw.contains("anthropic/") || target.slug.starts_with("claude-"))
    {
        messages = mark_anthropic_cache(&messages);
    }

    let stream = cfg_get(cfg, "stream").map(py_truthy).unwrap_or(true);
    let mut body = Map::new();
    body.insert(
        "model".into(),
        Value::String(deployment(cfg_get(cfg, "model"), cfg_get(cfg, "accounts"))),
    );
    body.insert("messages".into(), Value::Array(messages));
    body.insert("tools".into(), Value::Array(chat_tools(tools)));
    body.insert("stream".into(), Value::Bool(stream));
    if stream && !cfg_get(cfg, "no_stream_options").is_some_and(py_truthy) {
        // Some compatible servers reject the field; the caller retries once without it and keeps the flag
        // (`providers.Chat.strip_images`, providers.Chat.tools).
        body.insert("stream_options".into(), json!({"include_usage": true}));
    }
    if let Some(tokens) = cfg_get(cfg, "max_output_tokens")
        .filter(|v| py_truthy(v))
        .and_then(py_int)
    {
        let key = if starts_with_any(&target.slug, &["o1", "o3", "o4", "gpt-5", "gpt-6"]) {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body.insert(key.into(), Value::from(tokens));
    }
    body.extend(effort(cfg_get(cfg, "reasoning_effort"), &target.host, &target.slug));
    if let Some(extra) = cfg_get(cfg, "request_extra").and_then(Value::as_object) {
        // Explicit user fields always win, and land last (`providers.Chat`). Only Chat does this.
        body.extend(extra.clone());
    }
    Value::Object(body)
}

/// The 400 upstream raises before sending when `api_base` is missing (`providers.Anthropic.api_base`).
///
/// The body is `json.dumps(...)` with its default separators, so the text is compared verbatim by tests and by the
/// retry policy that reads `"stream_options"` out of an error body.
pub fn require_api_base(cfg: &Value) -> Result<(), ModelError> {
    if cfg_get(cfg, "api_base").is_some_and(py_truthy) {
        return Ok(());
    }
    let message = "openai-chat needs api_base, e.g. https://openrouter.ai/api/v1";
    Err(ModelError::new(
        400,
        jsonpy::dumps_ascii(&json!({"error": {"message": message}})),
    ))
}

/// The URL a call goes to: `str(cfg["api_base"]).rstrip("/") + "/chat/completions"` (`providers.Anthropic.api_base`).
pub fn url(cfg: &Value) -> String {
    let base = cfg_get(cfg, "api_base").map(py_str).unwrap_or_default();
    format!("{}/chat/completions", base.trim_end_matches('/'))
}

/// `_chat_target` (`providers._chat_target`).
pub fn target(api_base: Option<&Value>, model: Option<&Value>) -> ChatTarget {
    let host = hostname(&str_or_empty(api_base));
    let raw = str_or_empty(model).to_lowercase();
    let slug = raw
        .rsplit('/')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .to_string();
    ChatTarget { host, raw, slug }
}

/// One Chat message's text delta, joined across the chunk's `choices` (`providers.Chat`).
///
/// Returns `None` for a chunk that carries no text: a `[DONE]` marker, a usage-only chunk, a reasoning-only or
/// tool-call-only delta. Empty strings are dropped because upstream's `if delta.get("content")` is a truthiness test.
pub fn stream_text(event: &SseEvent) -> Option<String> {
    let mut out = String::new();
    each_delta(event, |delta| {
        if let Some(Value::String(text)) = delta.get("content") {
            out.push_str(text);
        }
    });
    (!out.is_empty()).then_some(out)
}

/// The reasoning delta, preferring `reasoning_content` over `reasoning` (`providers.Chat.normalize_parts.part`).
///
/// Only a string is accepted; upstream ignores a non-string piece, which keeps a misbehaving server from
/// appending `"[object Object]"`-like text.
pub fn stream_reasoning(event: &SseEvent) -> Option<String> {
    let mut out = String::new();
    each_delta(event, |delta| {
        let piece = delta
            .get("reasoning_content")
            .filter(|v| py_truthy(v))
            .or_else(|| delta.get("reasoning").filter(|v| py_truthy(v)));
        if let Some(Value::String(text)) = piece {
            out.push_str(text);
        }
    });
    (!out.is_empty()).then_some(out)
}

/// The last truthy `finish_reason` in the chunk (`providers.Chat.normalize_parts.part`).
pub fn stream_finish_reason(event: &SseEvent) -> Option<String> {
    let chunk = event.json()?;
    chunk
        .get("choices")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|choice| choice.get("finish_reason").filter(|v| py_truthy(v)))
        .filter_map(|v| v.as_str().map(str::to_string))
        .next_back()
}

/// A mid-stream error payload, raised as `StreamFailure` (`providers.StreamFailure`).
///
/// The message is the service's own: `error.code`, else `error.type`, else the literal error text; the body is
/// `{"error": <error>}` spelled the way `json.dumps` spells it.
pub fn stream_failure(event: &SseEvent) -> Option<StreamFailure> {
    let chunk = event.json()?;
    let error = chunk.get("error").filter(|v| py_truthy(v))?;
    let error = if error.is_object() {
        error.clone()
    } else {
        json!({"message": py_str(error)})
    };
    let mut code = None;
    for key in ["code", "type"] {
        if let Some(v) = error.get(key).filter(|v| py_truthy(v)) {
            code = Some(py_str(v));
            break;
        }
    }
    let body = jsonpy::dumps_ascii(&json!({"error": error}));
    // `StreamFailure.__init__` renders `f"{code or 'error'}: {body[:2000]}"` (`providers.StreamFailure.__init__`), while `code`
    // and `body` stay readable: this is the payload the agent's `"stream_options" in exc.body` check uses.
    Some(StreamFailure::new(code, body))
}

/// Whether the payload is the `[DONE]` marker (`providers.Responses.body`).
///
/// Python's `strip()` and Rust's `trim()` both trim all whitespace; the sets differ only for the `\x1c`-`\x1f`
/// control characters, which no SSE stream uses.
pub fn is_done(event: &SseEvent) -> bool {
    event.data.trim() == DONE
}

/// Whether the chunk carried any truthy `finish_reason`, whatever its type.
///
/// Upstream's `finish = choice.get("finish_reason") or finish` keeps a non-`None` value of any type, and the
/// end-of-stream test is `finish is None`, so a numeric or object finish also completes the reply.
fn has_finish_reason(event: &SseEvent) -> bool {
    let Some(chunk) = event.json() else {
        return false;
    };
    chunk.get("choices").and_then(Value::as_array).is_some_and(|choices| {
        choices
            .iter()
            .any(|choice| choice.get("finish_reason").is_some_and(py_truthy))
    })
}

/// The state a Chat stream builds up (`Chat.read_stream`, `providers.Chat.read_stream`).
///
/// Only what the end-of-stream rule needs is kept here: the final event carries the decision, not the text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamState {
    pub content: String,
    pub reasoning: String,
    /// The last string `finish_reason` seen; `None` means the service never named a string reason.
    pub finish_reason: Option<String>,
    /// Whether any chunk carried a truthy `finish_reason` — the real completion test (`providers.Chat.normalize_parts.part`).
    pub saw_finish: bool,
    /// Whether a `[DONE]` marker arrived.
    pub done: bool,
}

impl StreamState {
    /// Fold one event in; returns the text delta it contributed.
    pub fn push(&mut self, event: &SseEvent) -> Option<String> {
        if is_done(event) {
            self.done = true;
            return None;
        }
        let text = stream_text(event);
        if let Some(piece) = &text {
            self.content.push_str(piece);
        }
        if let Some(piece) = stream_reasoning(event) {
            self.reasoning.push_str(&piece);
        }
        if let Some(reason) = stream_finish_reason(event) {
            self.finish_reason = Some(reason);
        }
        self.saw_finish |= has_finish_reason(event);
        text
    }

    /// Whether the reply is complete.
    ///
    /// A `[DONE]` marker **or** any `finish_reason` is enough; this is the opposite of Responses, which requires its
    /// final event (`providers.Responses`, `docs/02-runtime-providers.md` §8.B.11).
    pub fn ended(&self) -> Result<(), StreamInterrupted> {
        if self.done || self.saw_finish {
            Ok(())
        } else {
            Err(StreamInterrupted("the stream ended before its final chunk".into()))
        }
    }
}

/// `_merge_stream_list` (`providers._merge_stream_list`): accumulate streamed indexed dicts, e.g. OpenRouter
/// `reasoning_details`.
///
/// A matching index *and* `type` extends the slot in place — the string-ish keys append, other keys overwrite, and
/// `type` itself is overwritten too — while anything else is appended whole.
pub fn merge_stream_list(acc: &mut Vec<Value>, incoming: &Value) {
    let Some(items) = incoming.as_array() else {
        return;
    };
    for item in items {
        let Some(source) = item.as_object() else {
            continue;
        };
        // `isinstance(idx, int)`: `1.0` is not an int here, so only an integer literal selects a slot.
        let index = source.get("index").and_then(freehand_core::jsonnum::as_i64);
        let slot = index
            .filter(|i| *i >= 0)
            .map(|i| i as usize)
            .filter(|i| *i < acc.len() && acc[*i].get("type") == source.get("type"));
        let Some(index) = slot else {
            acc.push(item.clone());
            continue;
        };
        let Some(current) = acc[index].as_object_mut() else {
            acc.push(item.clone());
            continue;
        };
        for (key, value) in source {
            if matches!(key.as_str(), "text" | "summary" | "data" | "signature") {
                if let Value::String(piece) = value {
                    let existing = match current.get(key) {
                        Some(Value::String(text)) => text.clone(),
                        Some(other) if py_truthy(other) => py_str(other),
                        _ => String::new(),
                    };
                    current.insert(key.clone(), Value::String(existing + piece));
                } else if !value.is_null() {
                    current.insert(key.clone(), value.clone());
                }
            } else if !value.is_null() {
                current.insert(key.clone(), value.clone());
            }
        }
    }
}

/// `_chat_mark_anthropic_cache` (`providers._chat_mark_anthropic_cache`): put `cache_control` breakpoints on the first and the last
/// message, for OpenRouter's Anthropic models.
pub fn mark_anthropic_cache(messages: &[Value]) -> Vec<Value> {
    let mut out = messages.to_vec();
    if out.is_empty() {
        return out;
    }
    let mut targets = vec![0];
    if out.len() > 1 {
        targets.push(out.len() - 1);
    }
    for idx in targets {
        let content = out[idx].get("content").cloned().unwrap_or(Value::Null);
        let replacement = match content {
            Value::String(text) if !text.is_empty() => Some(json!([{
                "type": "text",
                "text": text,
                "cache_control": {"type": "ephemeral"},
            }])),
            Value::Array(parts) if !parts.is_empty() => {
                let can_mark = parts
                    .last()
                    .is_some_and(|last| last.is_object() && last.get("cache_control").is_none());
                if can_mark {
                    let mut blocks = parts;
                    if let Some(Value::Object(last)) = blocks.last_mut() {
                        last.insert("cache_control".into(), json!({"type": "ephemeral"}));
                    }
                    Some(Value::Array(blocks))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(content) = replacement {
            if let Some(message) = out[idx].as_object_mut() {
                message.insert("content".into(), content);
            }
        }
    }
    out
}

/// The transcript → `messages` walk (`providers._merge_stream_list`).
fn chat_messages(items: &[Value], send_reasoning: bool, fill_empty: bool, mistral: bool) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut id_map: HashMap<String, String> = HashMap::new();
    for it in items {
        let role = it.get("role").and_then(Value::as_str);
        if role == Some("assistant") {
            let mut m = if send_reasoning {
                it.clone()
            } else {
                let mut m = it.clone();
                if let Some(object) = m.as_object_mut() {
                    for key in REASONING_KEYS {
                        object.shift_remove(key);
                    }
                }
                m
            };
            let has_reasoning = REASONING_KEYS.iter().any(|k| m.get(*k).is_some_and(py_truthy));
            if !m.get("content").is_some_and(py_truthy)
                && !m.get("tool_calls").is_some_and(py_truthy)
                && !(send_reasoning && has_reasoning)
            {
                // Nothing to send (a cut-off reply); most APIs reject it (`providers.Anthropic.send`).
                continue;
            }
            if let Some(object) = m.as_object_mut() {
                if object.get("content").is_none_or(Value::is_null) {
                    // Several OpenAI-compatible gateways reject null assistant content (`providers.Anthropic.materialize_images.content`).
                    object.insert("content".into(), Value::String(String::new()));
                }
                if send_reasoning
                    && fill_empty
                    && object.get("tool_calls").is_some_and(py_truthy)
                    && !object.contains_key("reasoning_content")
                {
                    // DeepSeek and Kimi answer 400 when the field is missing entirely (`providers._merge_stream_list`).
                    let reasoning = object.get("reasoning").cloned().unwrap_or(Value::Null);
                    let text = if py_truthy(&reasoning) {
                        py_str(&reasoning)
                    } else {
                        String::new()
                    };
                    object.insert("reasoning_content".into(), Value::String(text));
                }
            }
            if mistral {
                if let Some(Value::Array(calls)) = m.get_mut("tool_calls") {
                    for call in calls.iter_mut() {
                        if let Some(object) = call.as_object_mut() {
                            let id = mistral_id(object.get("id"), &mut id_map);
                            object.insert("id".into(), Value::String(id));
                        }
                    }
                }
            }
            messages.push(m);
        } else if role == Some("tool") && mistral {
            let mut m = it.clone();
            if let Some(object) = m.as_object_mut() {
                let id = mistral_id(object.get("tool_call_id"), &mut id_map);
                object.insert("tool_call_id".into(), Value::String(id));
            }
            messages.push(m);
        } else {
            if mistral
                && role == Some("user")
                && messages.last().and_then(|m| m.get("role")).and_then(Value::as_str) == Some("tool")
            {
                // Mistral rejects a user message right after tool messages (`providers.Responses.user`).
                messages.push(json!({"role": "assistant", "content": "Done."}));
            }
            // A tool result the model wrote as content parts is refused by a gateway that wants a string there;
            // the transcript keeps what the model wrote (`providers.Responses.user`, `_plain` at providers.Anthropic.send).
            if role == Some("tool") {
                let mut message = it.clone();
                if let Some(object) = message.as_object_mut() {
                    object.insert(
                        "content".into(),
                        Value::String(crate::convert::plain(it.get("content"))),
                    );
                }
                messages.push(message);
            } else {
                messages.push(it.clone());
            }
        }
    }
    messages
}

/// `Chat.tools` (`providers.Chat.tools`).
fn chat_tools(specs: &[Value]) -> Vec<Value> {
    specs
        .iter()
        .map(|spec| {
            let mut function = Map::new();
            for key in ["name", "description", "parameters"] {
                function.insert(key.into(), spec.get(key).cloned().unwrap_or(Value::Null));
            }
            let mut tool = Map::new();
            tool.insert("type".into(), Value::String("function".into()));
            tool.insert("function".into(), Value::Object(function));
            Value::Object(tool)
        })
        .collect()
}

/// `deployment` (`providers.deployment`): a gateway prefix with an account becomes
/// `<prefix without its dash>/<model>@<account>`; everything else goes as it is.
fn deployment(model: Option<&Value>, accounts: Option<&Value>) -> String {
    let name = str_or_empty(model);
    if let Some(accounts) = accounts.and_then(Value::as_object) {
        for (prefix, account) in accounts {
            if !py_truthy(&Value::String(prefix.clone())) || !py_truthy(account) {
                continue;
            }
            if name.starts_with(prefix.as_str()) && name.len() > prefix.len() {
                return format!(
                    "{}/{}@{}",
                    prefix.trim_end_matches('-'),
                    &name[prefix.len()..],
                    py_str(account)
                );
            }
        }
    }
    name
}

/// `_mistral_id` (`providers._mistral_id`): Mistral wants a 9-character alphanumeric call id, so a real one is
/// remapped deterministically and remembered, and a missing one is derived from the SHA-256 of its text.
fn mistral_id(raw: Option<&Value>, mapping: &mut HashMap<String, String>) -> String {
    let source = match raw {
        Some(value) if py_truthy(value) => py_str(value),
        _ => String::new(),
    };
    if let Some(known) = mapping.get(&source) {
        return known.clone();
    }
    let clean: String = source.chars().filter(|c| c.is_alphanumeric()).collect();
    let digest = sha256_hex(source.as_bytes());
    let mut candidate: String = if clean.chars().count() >= 9 {
        clean.chars().take(9).collect()
    } else {
        format!("{clean}{digest}").chars().take(9).collect()
    };
    if candidate.is_empty() {
        candidate = "call00001".into();
    }
    let used: Vec<&String> = mapping.values().collect();
    while used.contains(&&candidate) {
        candidate = sha256_hex(format!("{candidate}x").as_bytes()).chars().take(9).collect();
    }
    mapping.insert(source, candidate.clone());
    candidate
}

/// `_INTERLEAVED_RE` (`providers._INTERLEAVED_RE`), which only ever anchors at the start (`re.match`).
fn interleaved_slug(slug: &str) -> bool {
    if starts_with_any(slug, &["deepseek-reasoner", "deepseek-v3.2"]) {
        return true;
    }
    if let Some(rest) = slug.strip_prefix("deepseek-r") {
        // `r\d` is exactly one digit.
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if let Some(rest) = slug.strip_prefix("deepseek-v") {
        if rest.chars().next().is_some_and(|c| ('4'..='9').contains(&c)) {
            return true;
        }
    }
    if slug.starts_with("deepseek-flash") {
        return true;
    }
    if let Some(rest) = slug.strip_prefix("kimi-k") {
        if rest.chars().next().is_some_and(|c| ('2'..='9').contains(&c)) {
            return true;
        }
    }
    if let Some(rest) = slug.strip_prefix("glm-") {
        if starts_with_digit_in(rest, '5', '9') {
            return true;
        }
        if let Some(minor) = rest.strip_prefix("4.") {
            if minor.chars().next().is_some_and(|c| ('5'..='9').contains(&c)) {
                return true;
            }
        }
    }
    if let Some(rest) = slug.strip_prefix("minimax-m") {
        if rest.chars().next().is_some_and(|c| ('2'..='9').contains(&c)) {
            return true;
        }
    }
    for prefix in ["qwen", "qwq"] {
        if let Some(rest) = slug.strip_prefix(prefix) {
            if rest.chars().next().is_some_and(|c| ('3'..='9').contains(&c)) {
                return true;
            }
            // `qwq` needs no digit at all.
            if prefix == "qwq" {
                return true;
            }
        }
    }
    false
}

/// `re.match(r"^(?:deepseek-(?:reasoner|r\d|v[4-9])|kimi-k[2-9]|glm-)", slug)` (`providers._abortable_opener._HTTPSConn`).
fn fill_empty_slug(slug: &str) -> bool {
    if slug.starts_with("glm-") {
        return true;
    }
    for prefix in ["deepseek-reasoner", "deepseek-v"] {
        if let Some(rest) = slug.strip_prefix(prefix) {
            if prefix.ends_with('v') {
                if rest.chars().next().is_some_and(|c| ('4'..='9').contains(&c)) {
                    return true;
                }
            } else {
                return true;
            }
        }
    }
    if let Some(rest) = slug.strip_prefix("deepseek-r") {
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if let Some(rest) = slug.strip_prefix("kimi-k") {
        if rest.chars().next().is_some_and(|c| ('2'..='9').contains(&c)) {
            return true;
        }
    }
    false
}

/// Call `f` for every `choice.delta` object in the chunk, in order.
///
/// The chunk is parsed once per call and dropped afterwards, so no reference to it can escape.
fn each_delta(event: &SseEvent, mut f: impl FnMut(&Map<String, Value>)) {
    let Some(chunk) = event.json() else {
        return;
    };
    let Some(choices) = chunk.get("choices").and_then(Value::as_array) else {
        return;
    };
    for choice in choices {
        if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
            f(delta);
        }
    }
}

/// `urllib.parse.urlparse(text).hostname`, lower-cased (`providers._StallWatch.__exit__`).
///
/// Only the hostname is reproduced: a scheme is skipped when one is present, an authority is required (`//…`),
/// user info goes up to the last `@`, a port starts at the `:` after the host, and an IPv6 host keeps its brackets
/// off. A string with no authority — `openrouter.ai/api/v1` — has no hostname upstream either, which is why a
/// missing scheme is a real misconfiguration rather than a silently accepted URL.
fn hostname(text: &str) -> String {
    let rest = match scheme_end(text) {
        Some(end) => &text[end..],
        None => text,
    };
    let Some(authority) = rest.strip_prefix("//") else {
        return String::new();
    };
    let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
    let hostinfo = authority.rsplit('@').next().unwrap_or_default();
    let host = if let Some(bracketed) = hostinfo.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        hostinfo.split(':').next().unwrap_or_default()
    };
    host.to_lowercase()
}

/// The byte index just past a valid URI scheme and its colon, if there is one.
fn scheme_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (index, ch) in chars {
        if ch == ':' {
            return Some(index + 1);
        }
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')) {
            return None;
        }
    }
    None
}

fn starts_with_any(text: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| text.starts_with(prefix))
}

/// `re.match(r"glm-(?:5\.[3-9]|[6-9])", slug)` (`providers._StallWatch.start`), anchored at the start like `re.match`.
///
/// The pattern only consumes a prefix, so `glm-5.30` and `glm-6-something` match too.
fn glm_thinks_regardless(slug: &str) -> bool {
    let Some(rest) = slug.strip_prefix("glm-") else {
        return false;
    };
    if let Some(minor_or_later) = rest.strip_prefix("5.") {
        return minor_or_later.chars().next().is_some_and(|c| ('3'..='9').contains(&c));
    }
    rest.chars().next().is_some_and(|c| ('6'..='9').contains(&c))
}

fn ends_with_any(text: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| text.ends_with(suffix))
}

fn starts_with_digit_in(text: &str, low: char, high: char) -> bool {
    text.chars().next().is_some_and(|c| (low..=high).contains(&c))
}

/// The `True`/`"on"`/`"true"`/`"always"` spellings of `send_reasoning` (`providers._abortable_opener._HTTPSConn.connect`).
///
/// Python's `in` compares with `==`, so the number `1` equals `True` and counts too.
fn truthy_setting(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(_) => jsonnum::as_f64(value) == Some(1.0),
        Value::String(s) => matches!(s.as_str(), "on" | "true" | "always"),
        _ => false,
    }
}

/// The `False`/`"off"`/`"false"`/`"never"` spellings of `send_reasoning` (`providers._abortable_opener._HTTPSConn.connect`).
fn falsy_setting(value: &Value) -> bool {
    match value {
        Value::Bool(b) => !*b,
        Value::Number(_) => jsonnum::as_f64(value) == Some(0.0),
        Value::String(s) => matches!(s.as_str(), "off" | "false" | "never"),
        _ => false,
    }
}

/// `str(x or "")`: a falsy value becomes the empty string instead of `"None"`/`"0"`.
fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        Some(value) if py_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

fn cfg_get<'a>(cfg: &'a Value, key: &str) -> Option<&'a Value> {
    cfg.as_object()?.get(key)
}
