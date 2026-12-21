//! Conversion between the three transcript formats.
//!
//! Upstream keeps one transcript and converts it when the configured API changes
//! (`providers.convert`, `providers.convert`). The four functions below are the pieces; `convert` is the
//! dispatcher that returns `None` when no conversion is needed.
//!
//! The differences that matter: image parts (three shapes), tool calls (`function_call` vs `tool_calls` vs
//! `tool_use`), tool results (`function_call_output` vs role `tool` vs `tool_result`), and where the system prompt
//! lives (a leading item vs a request field).

use std::collections::HashMap;

use freehand_core::hash::sha256_hex;
use freehand_core::py::py_str;
use freehand_core::py::py_str_or_empty_opt as py_str_or_empty;
use freehand_core::py::truthy_opt as truthy;
use serde_json::{json, Value};

/// The API whose native format `items` is already in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Responses,
    Chat,
    Anthropic,
}

impl Api {
    /// The `config.json` name of this API.
    pub fn name(self) -> &'static str {
        match self {
            Api::Responses => crate::RESPONSES,
            Api::Chat => crate::CHAT,
            Api::Anthropic => crate::ANTHROPIC,
        }
    }

    /// The transcript format a `config.json` provider name uses (`providers.convert`'s `src`/`dst`,
    /// `providers.convert`).
    ///
    /// "copilot" is Chat-shaped: upstream passes it to `chat_to_responses` / `responses_to_chat` on both sides, and
    /// an empty or unknown name is not a format at all (`None`), which is upstream's `src not in PROVIDERS` branch.
    pub fn from_provider_name(name: &str) -> Option<Api> {
        match name {
            crate::RESPONSES => Some(Api::Responses),
            crate::ANTHROPIC => Some(Api::Anthropic),
            crate::CHAT | crate::COPILOT => Some(Api::Chat),
            _ => None,
        }
    }
}

/// `providers.Anthropic.materialize_images.image`: the placeholder a dropped non-inline image becomes.
const OTHER_URL_IMAGE: &str =
    "[harness] an image that was not inline data was left out when the transcript changed format";

/// `f"{v}"` where `v` is a possibly missing key: a missing key renders as the literal `None`, exactly as the
/// f-string in `_responses_parts` does (`providers._responses_parts`).
fn py_fstr(value: Option<&Value>) -> String {
    match value {
        None => "None".to_string(),
        Some(value) => py_str(value),
    }
}

/// `value or default` with Python truthiness.
fn py_or(value: Option<&Value>, default: Value) -> Value {
    match value {
        Some(value) if truthy(Some(value)) => value.clone(),
        _ => default,
    }
}

/// `_plain(content)` — the concatenated text of a content list (`providers._plain`).
///
/// Shared with `Chat.body`, which sends a `role: "tool"` message's parts as this string while the transcript keeps
/// what the model wrote (`providers.Chat.body`).
pub(crate) fn plain(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => {
            let mut out = String::new();
            for part in items {
                if !part.is_object() {
                    continue;
                }
                let kind = part.get("type").and_then(Value::as_str);
                if !matches!(kind, Some("text") | Some("input_text") | Some("output_text")) {
                    continue;
                }
                if let Some(text) = part.get("text") {
                    if truthy(Some(text)) {
                        out.push_str(&py_str(text));
                    }
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// `_data_url(url)` — `(media type, base64 data)` for a `data:` URL (`providers._data_url`).
fn data_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("data:")?;
    let (media, data) = rest.split_once(";base64,")?;
    Some((media.to_string(), data.to_string()))
}

// --------------------------------------------------------------------------------------------------------------- //
// Responses -> Anthropic (`to_anthropic`, providers.to_anthropic)
// --------------------------------------------------------------------------------------------------------------- //

/// Append `blocks` under `role`, merging into a preceding assistant message (`providers.to_anthropic`).
fn push_blocks(out: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if role == "assistant" {
        if let Some(last) = out.last_mut() {
            if last.get("role").and_then(Value::as_str) == Some("assistant") {
                if let Some(content) = last.get_mut("content").and_then(Value::as_array_mut) {
                    content.extend(blocks);
                }
                return;
            }
        }
    }
    out.push(json!({"role": role, "content": Value::Array(blocks)}));
}

/// `_anthropic_parts(content)` (`providers._anthropic_parts`). Non-inline images degrade to a text note.
fn anthropic_parts(content: Option<&Value>) -> Vec<Value> {
    if let Some(Value::String(text)) = content {
        if text.is_empty() {
            return Vec::new();
        }
        return vec![json!({"type": "text", "text": text})];
    }
    let Some(Value::Array(items)) = content else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in items {
        if !part.is_object() {
            continue;
        }
        let kind = part.get("type").and_then(Value::as_str);
        match kind {
            Some("input_text") | Some("output_text") | Some("text") => {
                if let Some(text) = part.get("text") {
                    if truthy(Some(text)) {
                        out.push(json!({"type": "text", "text": text}));
                    }
                }
            }
            Some("refusal") => {
                if let Some(refusal) = part.get("refusal") {
                    if truthy(Some(refusal)) {
                        // Upstream turns a refusal into ordinary text.
                        out.push(json!({"type": "text", "text": refusal}));
                    }
                }
            }
            Some("input_image") | Some("image_url") => {
                let raw = part.get("image_url");
                let url = match raw {
                    Some(Value::Object(map)) => map.get("url"),
                    other => other,
                };
                let text = py_str_or_empty(url);
                if text.starts_with(freehand_core::imagefiles::PREFIX) {
                    out.push(json!({"type": "image", "source": {"type": "url", "url": text}}));
                } else {
                    match data_url(&text) {
                        Some((media_type, data)) => out.push(json!({
                            "type": "image",
                            "source": {"type": "base64", "media_type": media_type, "data": data},
                        })),
                        None => out.push(json!({"type": "text", "text": OTHER_URL_IMAGE})),
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Anthropic rejects tool_use IDs outside `^[a-zA-Z0-9_-]{1,64}$` (`providers.Anthropic`).
struct IdMap {
    renamed: HashMap<String, String>,
}

impl IdMap {
    fn new() -> Self {
        Self {
            renamed: HashMap::new(),
        }
    }

    /// `_anthropic_id(raw, mapping)`.
    fn id(&mut self, raw: Option<&Value>) -> String {
        let raw = match raw {
            Some(value) => py_str(value),
            None => String::new(),
        };
        if let Some(mapped) = self.renamed.get(&raw) {
            return mapped.clone();
        }
        if valid_anthropic_id(&raw) && !self.renamed.values().any(|v| v == &raw) {
            self.renamed.insert(raw.clone(), raw.clone());
            return raw;
        }
        let stem = sanitize_stem(&raw);
        let mut candidate = format!("{stem}_{}", &sha256_hex(raw.as_bytes())[..12]);
        if candidate.chars().count() > 64 {
            candidate = candidate.chars().take(64).collect();
        }
        self.renamed.insert(raw, candidate.clone());
        candidate
    }
}

/// `_ANTHROPIC_TOOL_ID.match(s)`. Python's `$` also matches immediately before one trailing newline, so
/// `"abc\n"` is accepted upstream; that quirk is reproduced here.
fn valid_anthropic_id(text: &str) -> bool {
    fn core_ok(text: &str) -> bool {
        let count = text.chars().count();
        (1..=64).contains(&count) && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }
    core_ok(text) || text.strip_suffix('\n').is_some_and(core_ok)
}

/// `re.sub(r"[^a-zA-Z0-9_-]", "_", s)[:48].strip("_") or "call"` — truncate first, strip after.
fn sanitize_stem(text: &str) -> String {
    let replaced: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let truncated: String = replaced.chars().take(48).collect();
    let trimmed = truncated.trim_matches('_');
    if trimmed.is_empty() {
        "call".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Convert to Anthropic's Messages format.
///
/// The Responses transcript is walked item by item: `function_call` becomes `tool_use`, `function_call_output`
/// becomes `tool_result` (a list output is kept as blocks), a developer/system item becomes a `system` message,
/// reasoning is dropped, and adjacent assistant messages merge (`providers.Anthropic`).
pub fn to_anthropic(items: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut ids = IdMap::new();

    for item in items {
        let kind = item.get("type").and_then(Value::as_str);
        match kind {
            Some("function_call") => {
                let input = match item.get("arguments") {
                    Some(Value::String(arguments)) if !arguments.is_empty() => {
                        serde_json::from_str::<Value>(arguments).ok()
                    }
                    _ => None,
                };
                let input = match input {
                    Some(Value::Object(map)) => Value::Object(map),
                    _ => json!({}),
                };
                let id = ids.id(item.get("call_id"));
                let name = item.get("name").cloned().unwrap_or(Value::Null);
                push_blocks(
                    &mut out,
                    "assistant",
                    vec![json!({"type": "tool_use", "id": id, "name": name, "input": input})],
                );
            }
            Some("function_call_output") => {
                let output = item.get("output");
                let content = match output {
                    Some(Value::String(text)) => Value::String(text.clone()),
                    _ => {
                        let parts = anthropic_parts(output);
                        if parts.is_empty() {
                            Value::String(String::new())
                        } else {
                            Value::Array(parts)
                        }
                    }
                };
                let tool_use_id = ids.id(item.get("call_id"));
                push_blocks(
                    &mut out,
                    "user",
                    vec![json!({"type": "tool_result", "tool_use_id": tool_use_id, "content": content})],
                );
            }
            Some("reasoning") => {}
            _ => {
                let role = item.get("role").and_then(Value::as_str);
                if matches!(role, Some("developer") | Some("system")) {
                    // A system item is appended as its own message; it is never merged.
                    out.push(json!({"role": "system", "content": plain(item.get("content"))}));
                } else if let Some(role @ ("user" | "assistant")) = role {
                    push_blocks(&mut out, role, anthropic_parts(item.get("content")));
                }
            }
        }
    }
    out
}

// --------------------------------------------------------------------------------------------------------------- //
// Anthropic -> Responses (`to_responses`, providers.to_responses)
// --------------------------------------------------------------------------------------------------------------- //

/// `_responses_parts(blocks)` (`providers._responses_parts`). Anthropic's `image`/`image_url` become `input_image`.
fn responses_parts(blocks: Option<&Value>) -> Vec<Value> {
    let Some(Value::Array(blocks)) = blocks else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in blocks {
        if !block.is_object() {
            continue;
        }
        match block.get("type").and_then(Value::as_str) {
            Some("text") | Some("input_text") | Some("output_text") => {
                if let Some(text) = block.get("text") {
                    if truthy(Some(text)) {
                        out.push(json!({"type": "input_text", "text": text}));
                    }
                }
            }
            Some("image") => {
                let source = py_or(block.get("source"), json!({}));
                if source.get("type").and_then(Value::as_str) == Some("url")
                    && source
                        .get("url")
                        .and_then(Value::as_str)
                        .is_some_and(|url| url.starts_with(freehand_core::imagefiles::PREFIX))
                {
                    out.push(
                        json!({"type": "input_image", "image_url": source.get("url").cloned().unwrap_or(Value::Null)}),
                    );
                } else if source.get("type").and_then(Value::as_str) == Some("base64") {
                    // Missing fields render as `None`, exactly like the upstream f-string.
                    let media_type = py_fstr(source.get("media_type"));
                    let data = py_fstr(source.get("data"));
                    out.push(json!({
                        "type": "input_image",
                        "image_url": format!("data:{media_type};base64,{data}"),
                    }));
                } else {
                    out.push(json!({"type": "input_text", "text": OTHER_URL_IMAGE}));
                }
            }
            Some("image_url") => {
                let raw = block.get("image_url");
                let url = match raw {
                    Some(Value::Object(map)) => map.get("url"),
                    other => other,
                };
                if truthy(url) {
                    out.push(json!({"type": "input_image", "image_url": py_str(url.unwrap())}));
                }
            }
            Some("input_image") => {
                if let Some(url) = block.get("image_url") {
                    if truthy(Some(url)) {
                        out.push(json!({"type": "input_image", "image_url": py_str(url)}));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Convert to the Responses format.
///
/// Thinking blocks are dropped (they only verify for the model that wrote them), `tool_use` becomes
/// `function_call`, `tool_result` becomes `function_call_output`, and an image inside a tool result is emitted as
/// a separate user message right after the output (`providers.Responses`).
pub fn to_responses(items: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        let role = item.get("role").and_then(Value::as_str);
        let content = item.get("content");
        if role == Some("system") {
            out.push(json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": plain(content)}],
            }));
            continue;
        }
        let blocks: Vec<Value> = match content {
            Some(Value::String(text)) => vec![json!({"type": "text", "text": text})],
            Some(Value::Array(items)) => items.iter().filter(|b| b.is_object()).cloned().collect(),
            _ => Vec::new(),
        };
        match role {
            Some("assistant") => {
                let mut texts: Vec<Value> = Vec::new();
                for block in &blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(text) = block.get("text") {
                                if truthy(Some(text)) {
                                    texts.push(json!({"type": "output_text", "text": text}));
                                }
                            }
                        }
                        Some("tool_use") => {
                            if !texts.is_empty() {
                                out.push(json!({
                                    "type": "message",
                                    "role": "assistant",
                                    "content": Value::Array(std::mem::take(&mut texts)),
                                }));
                            }
                            out.push(json!({
                                "type": "function_call",
                                "call_id": block.get("id").cloned().unwrap_or(Value::Null),
                                "name": block.get("name").cloned().unwrap_or(Value::Null),
                                "arguments": crate::jsonpy::dumps_ascii(&py_or(block.get("input"), json!({}))),
                            }));
                        }
                        _ => {}
                    }
                }
                if !texts.is_empty() {
                    out.push(json!({"type": "message", "role": "assistant", "content": texts}));
                }
            }
            Some("user") => {
                let mut parts: Vec<Value> = Vec::new();
                for block in &blocks {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let result = block.get("content");
                        let sub = match result {
                            Some(Value::Array(_)) => responses_parts(result),
                            _ => Vec::new(),
                        };
                        let text = match result {
                            Some(Value::Array(_)) => plain(result),
                            _ => py_str_or_empty(result),
                        };
                        out.push(json!({
                            "type": "function_call_output",
                            "call_id": block.get("tool_use_id").cloned().unwrap_or(Value::Null),
                            "output": text,
                        }));
                        let images: Vec<Value> = sub
                            .iter()
                            .filter(|part| part.get("type").and_then(Value::as_str) == Some("input_image"))
                            .cloned()
                            .collect();
                        if !images.is_empty() {
                            out.push(json!({"type": "message", "role": "user", "content": images}));
                        }
                    } else {
                        // Upstream passes `[b]`: `_responses_parts` takes a block list, not a single block.
                        parts.extend(responses_parts(Some(&Value::Array(vec![block.clone()]))));
                    }
                }
                if !parts.is_empty() {
                    out.push(json!({"type": "message", "role": "user", "content": parts}));
                }
            }
            // A `developer` role (or anything else) is dropped: only `system` maps onto a developer item.
            _ => {}
        }
    }
    out
}

// --------------------------------------------------------------------------------------------------------------- //
// Responses -> Chat (`responses_to_chat`, providers.responses_to_chat)
// --------------------------------------------------------------------------------------------------------------- //

/// `Chat.user(parts)` (`providers.responses_to_chat`): all-text parts collapse to one string, otherwise a block list.
fn chat_user(parts: &[Value]) -> Value {
    let all_text = parts
        .iter()
        .all(|part| part.get("type").and_then(Value::as_str) == Some("input_text"));
    if all_text {
        let mut text = String::new();
        for part in parts {
            text.push_str(part.get("text").and_then(Value::as_str).unwrap_or(""));
        }
        return json!({"role": "user", "content": text});
    }
    let content: Vec<Value> = parts
        .iter()
        .map(|part| {
            if part.get("type").and_then(Value::as_str) == Some("input_image") {
                json!({
                    "type": "image_url",
                    "image_url": {"url": part.get("image_url").cloned().unwrap_or(Value::Null)},
                })
            } else {
                json!({"type": "text", "text": part.get("text").and_then(Value::as_str).unwrap_or("")})
            }
        })
        .collect();
    json!({"role": "user", "content": content})
}

/// Append a tool call to the previous assistant message, or start one (`providers._StallWatch.start`).
fn push_tool_call(out: &mut Vec<Value>, call: Value) {
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("assistant") {
            if let Some(map) = last.as_object_mut() {
                let entry = map.entry("tool_calls").or_insert_with(|| Value::Array(Vec::new()));
                if let Some(list) = entry.as_array_mut() {
                    list.push(call);
                    return;
                }
                // A malformed existing `tool_calls` is replaced instead of panicking (X B15).
                *entry = Value::Array(vec![call]);
                return;
            }
        }
    }
    out.push(json!({"role": "assistant", "content": "", "tool_calls": [call]}));
}

/// A Responses transcript as Chat Completions messages. Encrypted reasoning is dropped, a developer/system item
/// becomes a user note, and adjacent assistant text is concatenated (`providers.Responses`).
pub fn responses_to_chat(items: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        let kind = item.get("type").and_then(Value::as_str);
        let role = item.get("role").and_then(Value::as_str);
        if kind == Some("reasoning") {
            continue;
        }
        match kind {
            Some("function_call") => {
                let call = json!({
                    "id": item.get("call_id").cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": {
                        "name": py_or(item.get("name"), json!("")),
                        "arguments": py_or(item.get("arguments"), json!("{}")),
                    },
                });
                push_tool_call(&mut out, call);
            }
            Some("function_call_output") => {
                let output = item.get("output");
                let content = match output {
                    Some(Value::String(text)) => Value::String(text.clone()),
                    _ => Value::String(plain(output)),
                };
                out.push(json!({
                    "role": "tool",
                    "tool_call_id": item.get("call_id").cloned().unwrap_or(Value::Null),
                    "content": content,
                }));
            }
            _ => {
                if matches!(role, Some("developer") | Some("system")) {
                    // Chat has no system slot in the transcript; upstream writes a user note instead.
                    out.push(json!({"role": "user", "content": plain(item.get("content"))}));
                } else if role == Some("user") {
                    match item.get("content") {
                        Some(Value::String(text)) => out.push(json!({"role": "user", "content": text})),
                        content => out.push(chat_user(&responses_parts(content))),
                    }
                } else if role == Some("assistant") {
                    let text = plain(item.get("content"));
                    if !text.is_empty() {
                        if let Some(last) = out.last_mut() {
                            let mergeable = last.get("role").and_then(Value::as_str) == Some("assistant")
                                && !truthy(last.get("tool_calls"));
                            if mergeable {
                                let joined = format!("{}{}", py_str_or_empty(last.get("content")), text);
                                last["content"] = Value::String(joined);
                                continue;
                            }
                        }
                        out.push(json!({"role": "assistant", "content": text}));
                    }
                }
            }
        }
    }
    out
}

// --------------------------------------------------------------------------------------------------------------- //
// Chat -> Responses (`chat_to_responses`, providers.chat_to_responses)
// --------------------------------------------------------------------------------------------------------------- //

/// A Chat Completions transcript as Responses items. Vendor-specific reasoning fields are dropped, a system or
/// developer message becomes a developer item, and `tool_calls` become `function_call` items
/// (`providers.Responses`).
pub fn chat_to_responses(items: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for item in items {
        let role = item.get("role").and_then(Value::as_str);
        let content = item.get("content");
        match role {
            Some("system") | Some("developer") => {
                out.push(json!({
                    "type": "message",
                    "role": "developer",
                    "content": [{"type": "input_text", "text": plain(content)}],
                }));
            }
            Some("user") => {
                let parts = match content {
                    Some(Value::String(text)) => vec![json!({"type": "input_text", "text": text})],
                    other => responses_parts(other),
                };
                if !parts.is_empty() {
                    out.push(json!({"type": "message", "role": "user", "content": parts}));
                }
            }
            Some("assistant") => {
                let text = plain(content);
                if !text.is_empty() {
                    out.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{"type": "output_text", "text": text}],
                    }));
                }
                if let Some(Value::Array(calls)) = item.get("tool_calls") {
                    for call in calls {
                        let function = py_or(call.get("function"), json!({}));
                        out.push(json!({
                            "type": "function_call",
                            "call_id": call.get("id").cloned().unwrap_or(Value::Null),
                            "name": function.get("name").cloned().unwrap_or(Value::Null),
                            "arguments": py_or(function.get("arguments"), json!("{}")),
                        }));
                    }
                }
            }
            Some("tool") => {
                let output = match content {
                    Some(Value::String(text)) => Value::String(text.clone()),
                    other => Value::String(plain(other)),
                };
                out.push(json!({
                    "type": "function_call_output",
                    "call_id": item.get("tool_call_id").cloned().unwrap_or(Value::Null),
                    "output": output,
                }));
            }
            _ => {}
        }
    }
    out
}

// --------------------------------------------------------------------------------------------------------------- //
// Dispatcher (`convert`, providers.convert)
// --------------------------------------------------------------------------------------------------------------- //

/// Convert `items` from `src` to `dst`; `None` when they are already in the target format.
///
/// The route is a dogleg: `src -> Responses -> dst`. Upstream returns the very same list for a same-format
/// request; the Rust contract spells that as `None` (nothing to do).
pub fn convert(items: &[Value], src: Api, dst: Api) -> Option<Vec<Value>> {
    if src == dst {
        return None;
    }
    let responses = match src {
        Api::Responses => items.to_vec(),
        Api::Anthropic => to_responses(items),
        Api::Chat => chat_to_responses(items),
    };
    Some(match dst {
        Api::Responses => responses,
        Api::Anthropic => to_anthropic(&responses),
        Api::Chat => responses_to_chat(&responses),
    })
}
