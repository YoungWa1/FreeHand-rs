//! What the runtime does to a transcript just before it becomes a request.
//!
//! These are not conveniences: each one changes what the model sees or what the call trace records, so each is
//! compared against the Python runtime rather than designed here. Ported from `providers.py`'s `digest`,
//! `strip_images`, `strip_reasoning`, and the call pairing helpers (`pair_calls` / `open_calls`).
//!
//! The five operations are not uniform across the three APIs: Responses keeps a flat `input` item list, Chat keeps
//! `messages`, Anthropic keeps content blocks. `Cleanup` dispatches on `convert::Api`; every branch below names the
//! upstream lines it reproduces.

use serde_json::{json, Map, Value};

use crate::convert::Api;
use crate::jsonpy;
use freehand_core::py::truthy as py_truthy;

/// `providers.Anthropic.materialize_images.image`: what a stripped image part becomes. Upstream keeps the marker in the transcript so a later
/// request still shows that an attachment was dropped.
pub const IMAGE_REMOVED: &str =
    "[harness] an attached image was removed because the API rejected it as invalid image data]";

/// `providers.Anthropic`: the `invalid` reason on an Anthropic call cut off by `max_tokens`/`refusal`.
const CUT_OFF_CALL: &str = "the response was cut off before this call was complete; it was not run";

/// The five transcript operations, in the transcript format `api` names.
///
/// The methods take `&mut Vec<Value>` exactly where upstream mutates the list in place, so the call sites keep the
/// upstream shape. `strip_images` returns the parts it removed (the upstream count is `removed.len()`); the others
/// return the upstream count or list unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    api: Api,
}

impl Cleanup {
    pub fn new(api: Api) -> Self {
        Self { api }
    }

    pub fn api(self) -> Api {
        self.api
    }

    /// `digest(resp, keep_reasoning=True)` — Responses `providers.Anthropic`, Chat providers._chat_effort, Anthropic
    /// `:1171-1182`. Returns the items to append, the tool calls to run, and the reply text.
    pub fn digest(self, resp: &Value, keep_reasoning: bool) -> Digest {
        match self.api {
            Api::Responses => responses_digest(resp, keep_reasoning),
            Api::Chat => chat_digest(resp, keep_reasoning),
            Api::Anthropic => anthropic_digest(resp, keep_reasoning),
        }
    }

    /// `prune_transformations(items, entries, keep_ids)` (0.2.0). Only the Responses API reports
    /// `input_transformations`, so another API leaves the transcript alone and returns zero.
    pub fn prune_transformations(self, items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
        match self.api {
            Api::Responses => prune_transformations(items, entries, keep_ids),
            Api::Chat | Api::Anthropic => 0,
        }
    }

    /// `open_calls(items)` — Responses `:252-254`, Chat `:813-816`, Anthropic `:1184-1188`. Call IDs with no result
    /// yet, in transcript order. A call whose ID is absent yields `null`, as upstream's `it.get("call_id")` does.
    pub fn open_calls(self, items: &[Value]) -> Vec<Value> {
        match self.api {
            Api::Responses => {
                let answered: Vec<Value> = items
                    .iter()
                    .filter(|item| kind(item) == Some("function_call_output"))
                    .map(|item| item.get("call_id").cloned().unwrap_or(Value::Null))
                    .collect();
                items
                    .iter()
                    .filter(|item| kind(item) == Some("function_call"))
                    .map(|item| item.get("call_id").cloned().unwrap_or(Value::Null))
                    .filter(|call_id| !answered.contains(call_id))
                    .collect()
            }
            Api::Chat => chat_open_calls(items),
            Api::Anthropic => anthropic_open_calls(items),
        }
    }

    /// `pair_calls(items, text)` — Responses `:209-225`, Chat `:791-802`, Anthropic `:1115-1132`. Gives every call
    /// without a result an error result in place; returns how many results were added.
    pub fn pair_calls(self, items: &mut Vec<Value>, text: &str) -> usize {
        match self.api {
            Api::Responses => responses_pair_calls(items, text),
            Api::Chat => chat_pair_calls(items, text),
            Api::Anthropic => anthropic_pair_calls(items, text),
        }
    }

    /// `strip_images(items)` — Responses `providers.IMAGE_REMOVED`, Chat providers.Anthropic.pair_calls. Each image
    /// part becomes `IMAGE_REMOVED`; returns the parts it removed, in transcript order.
    pub fn strip_images(self, items: &mut [Value]) -> Vec<Value> {
        let mut removed = Vec::new();
        match self.api {
            Api::Responses => {
                for item in items.iter_mut() {
                    let Some(content) = item.get("content").and_then(Value::as_array).cloned() else {
                        continue;
                    };
                    let mut kept = Vec::with_capacity(content.len());
                    for part in content {
                        if kind(&part) == Some("input_image") {
                            removed.push(part);
                            kept.push(marker("input_text"));
                        } else {
                            kept.push(part);
                        }
                    }
                    put_content(item, kept);
                }
            }
            Api::Chat => {
                for item in items.iter_mut() {
                    let Some(content) = item.get("content").and_then(Value::as_array).cloned() else {
                        continue;
                    };
                    let mut kept = Vec::with_capacity(content.len());
                    for part in content {
                        // 0.1.3 recognizes every image wrapper a transcript can carry, not only Chat's own
                        // (`providers.Chat`).
                        if matches!(kind(&part), Some("image_url" | "input_image" | "image")) {
                            removed.push(part);
                            kept.push(marker("text"));
                        } else {
                            kept.push(part);
                        }
                    }
                    put_content(item, kept);
                }
            }
            Api::Anthropic => {
                for item in items.iter_mut() {
                    let Some(content) = item.get("content").and_then(Value::as_array).cloned() else {
                        continue;
                    };
                    let cleaned = clean_anthropic_content(&content, &mut removed);
                    put_content(item, cleaned);
                }
            }
        }
        removed
    }

    /// `strip_reasoning(items)` — Responses `:272-276` (whole items), Chat `:832-839` (three message keys),
    /// Anthropic `:1211-1218` (content blocks). Returns how many reasoning items/fields/blocks were removed.
    pub fn strip_reasoning(self, items: &mut Vec<Value>) -> usize {
        match self.api {
            Api::Responses => {
                let before = items.len();
                items.retain(|item| kind(item) != Some("reasoning"));
                before - items.len()
            }
            Api::Chat => {
                let mut removed = 0;
                for item in items.iter_mut() {
                    let Value::Object(message) = item else {
                        continue;
                    };
                    for key in ["reasoning_content", "reasoning", "reasoning_details"] {
                        if message.remove(key).is_some() {
                            removed += 1;
                        }
                    }
                }
                removed
            }
            Api::Anthropic => {
                let mut removed = 0;
                for item in items.iter_mut() {
                    if item.get("role").and_then(Value::as_str) != Some("assistant") {
                        continue;
                    }
                    let Some(content) = item.get("content").and_then(Value::as_array).cloned() else {
                        continue;
                    };
                    let before = content.len();
                    let kept: Vec<Value> = content
                        .into_iter()
                        .filter(|block| !matches!(kind(block), Some("thinking") | Some("redacted_thinking")))
                        .collect();
                    removed += before - kept.len();
                    put_content(item, kept);
                }
                removed
            }
        }
    }
}

/// What `digest` hands the agent loop: `(kept_items, calls, text)` upstream.
#[derive(Debug, Clone, PartialEq)]
pub struct Digest {
    /// The transcript items to append.
    pub items: Vec<Value>,
    /// `{"call_id", "name", "arguments"}` objects, in the upstream key order. Anthropic calls also carry `invalid`.
    pub calls: Vec<Value>,
    /// The reply text (`_text` for Responses/Chat, the `text` blocks for Anthropic).
    pub text: String,
}

/// `providers.Responses.prune_transformations` (0.2.0): drop the reasoning items the service reports it already
/// removed from the request (`input_transformations`, a prefix or organization mismatch).
///
/// Kept in the transcript they make every later request carry the reasoning the service already refused; dropped
/// without a trace the response's own items would go too. `keep_ids` names the reasoning this response just added:
/// those stay even when the service says an item with that id was removed, because the retry must honour the removal
/// without losing the answer it just received. Returns how many items were dropped.
pub fn prune_transformations(items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
    let mut removed_ids: Vec<&str> = entries
        .iter()
        .filter(|entry| {
            entry.is_object()
                && entry.get("type").and_then(Value::as_str) == Some("reasoning")
                && entry.get("action").and_then(Value::as_str) == Some("removed")
                && entry.get("id").and_then(Value::as_str).is_some_and(|id| !id.is_empty())
        })
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .collect();
    if !keep_ids.is_empty() {
        removed_ids.retain(|id| !keep_ids.iter().any(|keep| keep == id));
    }
    if removed_ids.is_empty() {
        return 0;
    }
    let before = items.len();
    items.retain(|item| {
        !(item.is_object()
            && item.get("type").and_then(Value::as_str) == Some("reasoning")
            && item
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| removed_ids.contains(&id)))
    });
    before - items.len()
}

// --------------------------------------------------------------------------------------------------------------- //
// Responses — `providers.Responses`
// --------------------------------------------------------------------------------------------------------------- //

fn responses_digest(resp: &Value, keep_reasoning: bool) -> Digest {
    let output = resp
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut kept = Vec::with_capacity(output.len());
    let mut text = String::new();
    for item in output {
        match kind(item) {
            Some("reasoning") => {
                // Only reasoning that can be verified on a later request is kept: `encrypted_content`, and only the
                // five fields the API accepts back.
                if keep_reasoning && item.get("encrypted_content").is_some_and(py_truthy) {
                    let mut out = Map::new();
                    for key in ["type", "id", "summary", "encrypted_content", "content"] {
                        if let Some(value) = item.get(key) {
                            out.insert(key.to_string(), value.clone());
                        }
                    }
                    kept.push(Value::Object(out));
                }
            }
            // `role == "user"` items are a person steering mid-turn: kept verbatim, `id` and extras included.
            Some("message") if item.get("role").and_then(Value::as_str) == Some("user") => {
                kept.push(item.clone());
            }
            Some("message") => {
                // `{"id": it.get("id")}` writes `null` when absent — it is not omitted.
                let content = item.get("content").cloned().unwrap_or_else(|| Value::Array(Vec::new()));
                text.push_str(&text_of(&content));
                let mut out = Map::new();
                out.insert("type".into(), json!("message"));
                out.insert(
                    "role".into(),
                    item.get("role").cloned().unwrap_or_else(|| json!("assistant")),
                );
                out.insert("id".into(), item.get("id").cloned().unwrap_or(Value::Null));
                out.insert("content".into(), content);
                // 0.2.0: a non-empty string `phase` travels with the message (the Responses API's own field).
                if let Some(phase) = item
                    .get("phase")
                    .and_then(Value::as_str)
                    .filter(|phase| !phase.is_empty())
                {
                    out.insert("phase".into(), Value::String(phase.to_string()));
                }
                kept.push(Value::Object(out));
            }
            Some("function_call") => {
                let mut out = Map::new();
                for key in ["type", "id", "call_id", "name", "arguments"] {
                    if let Some(value) = item.get(key) {
                        out.insert(key.to_string(), value.clone());
                    }
                }
                kept.push(Value::Object(out));
            }
            _ => kept.push(item.clone()),
        }
    }
    let calls = output
        .iter()
        .filter(|item| kind(item) == Some("function_call"))
        .map(|item| {
            let mut out = Map::new();
            out.insert("call_id".into(), item.get("call_id").cloned().unwrap_or(Value::Null));
            out.insert("name".into(), item.get("name").cloned().unwrap_or(Value::Null));
            let arguments = item.get("arguments").cloned().unwrap_or(Value::Null);
            // `it.get("arguments") or "{}"`: empty string, null and 0 all mean "no arguments".
            out.insert(
                "arguments".into(),
                if py_truthy(&arguments) { arguments } else { json!("{}") },
            );
            Value::Object(out)
        })
        .collect();
    Digest {
        items: kept,
        calls,
        text,
    }
}

fn responses_pair_calls(items: &mut Vec<Value>, text: &str) -> usize {
    // `have` is computed once, before any insertion, against the original list.
    let have: Vec<Option<Value>> = items
        .iter()
        .filter(|item| kind(item) == Some("function_call_output"))
        .map(|item| item.get("call_id").cloned())
        .collect();
    // The trailing `{}` flushes a pending run at the end; `if it:` keeps it out of the output.
    let sentinel = json!({});
    let mut out = Vec::with_capacity(items.len());
    let mut pending: Vec<Option<Value>> = Vec::new();
    let mut added = 0;
    for item in items.iter().chain(std::iter::once(&sentinel)) {
        let current = kind(item);
        if !pending.is_empty() && current != Some("function_call") && current != Some("function_call_output") {
            added += pending.len();
            for call_id in pending.drain(..) {
                let mut output = Map::new();
                output.insert("type".into(), json!("function_call_output"));
                output.insert("call_id".into(), call_id.unwrap_or(Value::Null));
                output.insert("output".into(), json!(text));
                out.push(Value::Object(output));
            }
        }
        if py_truthy(item) {
            out.push(item.clone());
        }
        if current == Some("function_call") {
            let call_id = item.get("call_id").cloned();
            if !have.contains(&call_id) {
                pending.push(call_id);
            }
        }
    }
    *items = out;
    added
}

// --------------------------------------------------------------------------------------------------------------- //
// Chat — `providers.Chat`
// --------------------------------------------------------------------------------------------------------------- //

fn chat_digest(resp: &Value, keep_reasoning: bool) -> Digest {
    // `resp.get("output") or {...}`: an empty dict/list also falls back to the default assistant message.
    let mut message = match resp.get("output") {
        Some(Value::Object(output)) if !output.is_empty() => output.clone(),
        _ => {
            let mut default = Map::new();
            default.insert("role".into(), json!("assistant"));
            default.insert("content".into(), json!(""));
            default
        }
    };
    if !keep_reasoning {
        for key in ["reasoning_content", "reasoning", "reasoning_details"] {
            message.remove(key);
        }
    }
    let calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| calls.iter().map(chat_call).collect())
        .unwrap_or_default();
    let text = text_of(message.get("content").unwrap_or(&Value::Null));
    Digest {
        items: vec![Value::Object(message)],
        calls,
        text,
    }
}

fn chat_call(call: &Value) -> Value {
    // `(c.get("function") or {})`: a missing or empty function object reads as no name and no arguments.
    let function = call.get("function").and_then(Value::as_object);
    let mut out = Map::new();
    out.insert("call_id".into(), call.get("id").cloned().unwrap_or(Value::Null));
    out.insert(
        "name".into(),
        function.and_then(|f| f.get("name")).cloned().unwrap_or(Value::Null),
    );
    let arguments = function
        .and_then(|f| f.get("arguments"))
        .cloned()
        .unwrap_or(Value::Null);
    out.insert(
        "arguments".into(),
        if py_truthy(&arguments) { arguments } else { json!("{}") },
    );
    Value::Object(out)
}

fn chat_pair_calls(items: &mut Vec<Value>, text: &str) -> usize {
    let missing = chat_open_calls(items);
    let mut added = 0;
    let mut i = 0;
    while i < items.len() {
        let ids: Vec<Value> = if items[i].get("role").and_then(Value::as_str) == Some("assistant") {
            items[i]
                .get("tool_calls")
                .and_then(Value::as_array)
                .map(|calls| {
                    calls
                        .iter()
                        .map(|call| call.get("id").cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let new: Vec<Value> = ids
            .into_iter()
            .filter(|call_id| missing.contains(call_id))
            .map(|call_id| {
                let mut message = Map::new();
                message.insert("role".into(), json!("tool"));
                message.insert("tool_call_id".into(), call_id);
                message.insert("content".into(), json!(text));
                Value::Object(message)
            })
            .collect();
        let count = new.len();
        for (offset, message) in new.into_iter().enumerate() {
            items.insert(i + 1 + offset, message);
        }
        added += count;
        // Upstream skips over the messages just inserted, then advances past the original one.
        i += 1 + count;
    }
    added
}

// --------------------------------------------------------------------------------------------------------------- //
// Anthropic — `providers.Anthropic`
// --------------------------------------------------------------------------------------------------------------- //

fn anthropic_digest(resp: &Value, keep_reasoning: bool) -> Digest {
    let output = resp
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut blocks = Vec::with_capacity(output.len());
    for block in output {
        if !keep_reasoning && matches!(kind(block), Some("thinking") | Some("redacted_thinking")) {
            continue;
        }
        blocks.push(clean_block(block));
    }
    let mut text = String::new();
    for block in &blocks {
        if kind(block) == Some("text") {
            if let Some(piece) = block.get("text").and_then(Value::as_str) {
                text.push_str(piece);
            }
        }
    }
    let cut = matches!(
        resp.get("stop_reason").and_then(Value::as_str),
        Some("max_tokens") | Some("refusal")
    );
    let mut calls = Vec::new();
    for block in &blocks {
        if kind(block) != Some("tool_use") {
            continue;
        }
        let mut call = Map::new();
        call.insert("call_id".into(), block.get("id").cloned().unwrap_or(Value::Null));
        call.insert("name".into(), block.get("name").cloned().unwrap_or(Value::Null));
        // `json.dumps(input)` with Python's default separators: an absent input is the literal `null`.
        let input = block.get("input").unwrap_or(&Value::Null);
        call.insert("arguments".into(), json!(jsonpy::dumps_ascii(input)));
        call.insert("invalid".into(), if cut { json!(CUT_OFF_CALL) } else { Value::Null });
        calls.push(Value::Object(call));
    }
    let items = if blocks.is_empty() {
        Vec::new()
    } else {
        let mut message = Map::new();
        message.insert("role".into(), json!("assistant"));
        message.insert("content".into(), Value::Array(blocks));
        vec![Value::Object(message)]
    };
    Digest { items, calls, text }
}

fn anthropic_pair_calls(items: &mut Vec<Value>, text: &str) -> usize {
    let missing = anthropic_open_calls(items);
    let mut added = 0;
    let mut i = 0;
    while i < items.len() {
        let ids: Vec<Value> = if items[i].get("role").and_then(Value::as_str) == Some("assistant") {
            match items[i].get("content").and_then(Value::as_array) {
                Some(content) => content
                    .iter()
                    .filter(|block| kind(block) == Some("tool_use"))
                    .map(|block| block.get("id").cloned().unwrap_or(Value::Null))
                    .collect(),
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let blocks: Vec<Value> = ids
            .into_iter()
            .filter(|call_id| missing.contains(call_id))
            .map(|call_id| {
                let mut block = Map::new();
                block.insert("type".into(), json!("tool_result"));
                block.insert("tool_use_id".into(), call_id);
                block.insert("content".into(), json!(text));
                block.insert("is_error".into(), json!(true));
                Value::Object(block)
            })
            .collect();
        let count = blocks.len();
        if count > 0 {
            let mut message = Map::new();
            message.insert("role".into(), json!("user"));
            message.insert("content".into(), Value::Array(blocks));
            items.insert(i + 1, Value::Object(message));
            added += count;
            i += 1;
        }
        i += 1;
    }
    added
}

/// `clean_block`: drop the keys whose value is `None`, keeping the rest in order. Used only by Anthropic's digest.
fn clean_block(block: &Value) -> Value {
    match block {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn clean_anthropic_content(content: &[Value], removed: &mut Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(content.len());
    for block in content {
        match kind(block) {
            Some("image") => {
                removed.push(block.clone());
                out.push(marker("text"));
            }
            // Tool results nest content blocks: an image inside one has to go too.
            Some("tool_result") if block.get("content").is_some_and(Value::is_array) => {
                let inner = block
                    .get("content")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let cleaned = clean_anthropic_content(inner, removed);
                let mut copy = block.clone();
                if let Value::Object(map) = &mut copy {
                    map.insert("content".into(), Value::Array(cleaned));
                }
                out.push(copy);
            }
            _ => out.push(block.clone()),
        }
    }
    out
}

fn anthropic_open_calls(items: &[Value]) -> Vec<Value> {
    // Same walk as `Cleanup::open_calls`; kept as a free function so pair_calls can reuse it without an API match.
    let mut answered: Vec<Value> = Vec::new();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        for block in item
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            if kind(block) == Some("tool_result") {
                answered.push(block.get("tool_use_id").cloned().unwrap_or(Value::Null));
            }
        }
    }
    let mut open = Vec::new();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        for block in item
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            if kind(block) == Some("tool_use") {
                let call_id = block.get("id").cloned().unwrap_or(Value::Null);
                if !answered.contains(&call_id) {
                    open.push(call_id);
                }
            }
        }
    }
    open
}

fn chat_open_calls(items: &[Value]) -> Vec<Value> {
    let answered: Vec<Value> = items
        .iter()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|item| item.get("tool_call_id").cloned().unwrap_or(Value::Null))
        .collect();
    let mut open = Vec::new();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        for call in item
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let call_id = call.get("id").cloned().unwrap_or(Value::Null);
            if !answered.contains(&call_id) {
                open.push(call_id);
            }
        }
    }
    open
}

// --------------------------------------------------------------------------------------------------------------- //
// Helpers mirroring Python semantics.
// --------------------------------------------------------------------------------------------------------------- //

/// `it.get("type")` — `None` for a missing key, a non-string, or a non-object value.
fn kind(value: &Value) -> Option<&str> {
    value.get("type").and_then(Value::as_str)
}

/// `{"type": <part type>, "text": IMAGE_REMOVED}` — Responses uses `input_text`, Chat and Anthropic use `text`.
fn marker(part_type: &str) -> Value {
    let mut marker = Map::new();
    marker.insert("type".into(), json!(part_type));
    marker.insert("text".into(), json!(IMAGE_REMOVED));
    Value::Object(marker)
}

/// Write `content` back without moving the key: Python assigns `it["content"] = kept` in place.
fn put_content(item: &mut Value, content: Vec<Value>) {
    if let Value::Object(map) = item {
        map.insert("content".into(), Value::Array(content));
    }
}

/// `_text(parts)` (`providers._plain`): a string stays as is; only `text`/`output_text` parts contribute.
/// `input_text` is deliberately not a contributor here — `_text` and `_plain` are different functions upstream.
fn text_of(parts: &Value) -> String {
    match parts {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let mut out = String::new();
            for part in parts {
                if !matches!(kind(part), Some("text") | Some("output_text")) {
                    continue;
                }
                if let Some(piece) = part.get("text").and_then(Value::as_str) {
                    out.push_str(piece);
                }
            }
            out
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_shapes_are_not_shared() {
        // Responses replaces an image with an `input_text` part; Chat and Anthropic with a `text` block.
        assert!(IMAGE_REMOVED.starts_with("[harness] an attached image was removed"));
        assert_eq!(marker("input_text")["type"], json!("input_text"));
        assert_eq!(marker("text")["type"], json!("text"));
    }

    #[test]
    fn text_of_ignores_input_text() {
        let parts = json!([
            {"type": "input_text", "text": "not counted"},
            {"type": "output_text", "text": "a"},
            {"type": "text", "text": "b"},
            {"text": "no type"},
            "a bare string"
        ]);
        assert_eq!(text_of(&parts), "ab");
        assert_eq!(text_of(&json!("direct")), "direct");
        assert_eq!(text_of(&Value::Null), "");
    }

    #[test]
    fn kind_is_none_for_non_objects() {
        assert_eq!(kind(&json!({"type": "x"})), Some("x"));
        assert_eq!(kind(&json!({"type": null})), None);
        assert_eq!(kind(&json!({"type": 3})), None);
        assert_eq!(kind(&json!("type")), None);
    }

    #[test]
    fn py_truthy_matches_python_containers() {
        assert!(!py_truthy(&Value::Null));
        assert!(!py_truthy(&json!("")));
        assert!(!py_truthy(&json!([])));
        assert!(!py_truthy(&json!({})));
        assert!(!py_truthy(&json!(0)));
        assert!(py_truthy(&json!("0")));
        assert!(py_truthy(&json!([0])));
    }

    /// 0.2.0 (`providers.Responses.digest`): a non-empty `phase` on an assistant message is carried into the
    /// transcript; an empty, absent or non-string one is not written at all.
    #[test]
    fn digest_keeps_a_non_empty_message_phase() {
        let resp = json!({"output": [
            {"type": "message", "role": "assistant", "id": "m1", "phase": "final_answer",
             "content": [{"type": "output_text", "text": "done"}]},
            {"type": "message", "role": "assistant", "id": "m2", "phase": "",
             "content": [{"type": "output_text", "text": "x"}]},
            {"type": "message", "role": "assistant", "id": "m3", "phase": 7,
             "content": [{"type": "output_text", "text": "y"}]},
        ]});
        let digest = Cleanup::new(Api::Responses).digest(&resp, true);
        assert_eq!(digest.items[0]["phase"], json!("final_answer"));
        assert!(digest.items[1].get("phase").is_none(), "an empty phase is no phase");
        assert!(digest.items[2].get("phase").is_none(), "a non-string phase is ignored");
        // The key order stays upstream's: `phase` comes after `content`.
        let keys: Vec<&str> = digest.items[0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["type", "role", "id", "content", "phase"]);
    }

    /// 0.2.0 (`providers.Responses.prune_transformations`): the reasoning items the service says it already removed
    /// leave the transcript; a reasoning item the response itself just added stays when `keep_ids` names it, and
    /// everything that is not a removed reasoning item is untouched.
    #[test]
    fn prune_transformations_drops_only_the_reasoning_the_service_removed() {
        let entries = vec![
            json!({"type": "reasoning", "action": "removed", "id": "r1"}),
            json!({"type": "reasoning", "action": "kept", "id": "r2"}),
            json!({"type": "reasoning", "action": "removed", "id": ""}),
            json!({"type": "message", "action": "removed", "id": "m1"}),
            json!("not an object"),
        ];
        let mut items = vec![
            json!({"type": "reasoning", "id": "r1", "encrypted_content": "a"}),
            json!({"type": "reasoning", "id": "r2", "encrypted_content": "b"}),
            json!({"type": "message", "id": "m1", "role": "user", "content": []}),
        ];
        assert_eq!(prune_transformations(&mut items, &entries, &[]), 1);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "r2");
        assert_eq!(items[1]["id"], "m1");

        // A retry must honour the removal without dropping the reasoning this response just added.
        let mut items = vec![
            json!({"type": "reasoning", "id": "r1"}),
            json!({"type": "reasoning", "id": "r3"}),
        ];
        assert_eq!(
            prune_transformations(&mut items, &entries, &["r1".to_string()]),
            0,
            "the kept id is the one that stays"
        );
        assert_eq!(items.len(), 2);

        // Nothing removed: no change, and the count is zero.
        let mut untouched = vec![json!({"type": "reasoning", "id": "r9"})];
        assert_eq!(prune_transformations(&mut untouched, &[], &[]), 0);
        assert_eq!(
            prune_transformations(&mut untouched, &[json!({"type": "reasoning"})], &[]),
            0
        );
        assert_eq!(untouched.len(), 1);
    }
}
