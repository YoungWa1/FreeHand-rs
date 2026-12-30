//! Chat Completions tool-call assembly (`providers._chat_used_call_ids`, `_fill_chat_call_ids`,
//! `_ChatCallAssembler`, 0.2.1).
//!
//! A streamed Chat reply's `tool_calls` deltas arrive by `index`, but some services omit the index,
//! reuse it for a new call, or omit the id. The assembler gives every call a unique fallback id
//! (`call_N`) that cannot collide with an id already in the transcript.

use std::collections::{HashMap, HashSet};

use freehand_core::py::py_int;
use serde_json::{json, Value};

/// Tool-call IDs already in the transcript, so synthetic fallback IDs never collide across turns.
pub fn chat_used_call_ids(items: &[Value]) -> HashSet<String> {
    let mut used = HashSet::new();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(calls) = item.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    if !id.is_empty() {
                        used.insert(id.to_string());
                    }
                }
            }
        }
    }
    used
}

/// Assign unique fallback IDs (`call_N`) to Chat tool calls whose ID was omitted or empty.
pub fn fill_chat_call_ids(tool_calls: &[Value], used_ids: &HashSet<String>) -> Vec<Value> {
    let mut seen: HashSet<String> = used_ids.clone();
    for call in tool_calls {
        if let Some(id) = call.get("id").and_then(Value::as_str) {
            if !id.is_empty() {
                seen.insert(id.to_string());
            }
        }
    }
    let mut out = Vec::with_capacity(tool_calls.len());
    for (n, raw) in tool_calls.iter().enumerate() {
        let mut call = raw.clone();
        let has_id = call.get("id").and_then(Value::as_str).is_some_and(|id| !id.is_empty());
        if !has_id {
            let mut k = n;
            loop {
                let candidate = format!("call_{k}");
                if !seen.contains(&candidate) {
                    call["id"] = Value::String(candidate.clone());
                    seen.insert(candidate);
                    break;
                }
                k += 1;
            }
        }
        out.push(call);
    }
    out
}

fn parse_index(raw: Option<&Value>) -> Option<i64> {
    match raw? {
        Value::Null | Value::Bool(_) => None,
        other => py_int(other),
    }
}

fn complete_json(text: &str) -> bool {
    !text.trim().is_empty() && serde_json::from_str::<Value>(text).is_ok()
}

/// Assemble streamed Chat Completions `tool_calls` deltas when `index` is omitted, null, or reused.
#[derive(Default)]
pub struct ChatCallAssembler {
    slots: Vec<((i64, usize), Value)>,
    by_index: HashMap<i64, usize>,
    by_id: HashMap<String, usize>,
    reused: HashSet<i64>,
    last: Option<usize>,
}

impl ChatCallAssembler {
    fn slot_id(&self, pos: usize) -> Option<&str> {
        self.slots[pos]
            .1
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
    }

    fn function_str<'a>(&'a self, pos: usize, key: &str) -> &'a str {
        self.slots[pos]
            .1
            .get("function")
            .and_then(|function| function.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    fn new_slot(&mut self, idx: Option<i64>, tc_id: Option<&str>) -> usize {
        let next_idx = match idx {
            Some(index) => index,
            None => self.slots.iter().map(|(key, _)| key.0).max().unwrap_or(-1) + 1,
        };
        let pos = self.slots.len();
        let slot = json!({"id": null, "type": "function", "function": {"name": "", "arguments": ""}});
        self.slots.push(((next_idx, pos), slot));
        if let Some(index) = idx {
            self.by_index.insert(index, pos);
        }
        if let Some(id) = tc_id {
            self.by_id.insert(id.to_string(), pos);
        }
        pos
    }

    fn pick_slot(&mut self, idx: Option<i64>, tc_id: Option<&str>, fn_name: &str) -> Result<usize, String> {
        // A continuation without an ID must not complete a different parallel command by accident.
        if tc_id.is_none()
            && self.slots.len() > 1
            && (idx.is_none() || idx.is_some_and(|index| self.reused.contains(&index)))
        {
            let pending: Vec<usize> = self
                .slots
                .iter()
                .enumerate()
                .filter(|(pos, ((index, _), _))| {
                    (idx.is_none() || Some(*index) == idx) && !complete_json(self.function_str(*pos, "arguments"))
                })
                .map(|(pos, _)| pos)
                .collect();
            if pending.len() > 1 {
                return Err("ambiguous tool-call continuation without a unique index or ID".to_string());
            }
            if let Some(&pos) = pending.first() {
                return Ok(pos);
            }
        }
        if let Some(index) = idx {
            if let Some(&existing) = self.by_index.get(&index) {
                if let (Some(id), Some(current)) = (tc_id, self.slot_id(existing).map(str::to_string)) {
                    if id != current {
                        self.reused.insert(index);
                        // Reused index with a new id (e.g. Ollama legacy path): start a separate call unless seen.
                        let pos = match self.by_id.get(id).copied() {
                            Some(pos) => pos,
                            None => self.new_slot(Some(index), Some(id)),
                        };
                        self.by_index.insert(index, pos);
                        return Ok(pos);
                    }
                }
                if let Some(id) = tc_id {
                    self.by_id.insert(id.to_string(), existing);
                }
                return Ok(existing);
            }
            if let Some(id) = tc_id {
                if let Some(&pos) = self.by_id.get(id) {
                    self.by_index.insert(index, pos);
                    return Ok(pos);
                }
            }
            return Ok(self.new_slot(Some(index), tc_id));
        }
        if let Some(id) = tc_id {
            if let Some(&pos) = self.by_id.get(id) {
                return Ok(pos);
            }
            if let Some(last) = self.last {
                if self.slots[last].1.get("id").is_none_or(Value::is_null) && fn_name.is_empty() {
                    self.by_id.insert(id.to_string(), last);
                    return Ok(last);
                }
            }
            return Ok(self.new_slot(None, Some(id)));
        }
        if let Some(last) = self.last {
            // Start a new slot only when an unindexed, un-ID'd delta starts a new call after complete JSON args.
            if !fn_name.is_empty()
                && !self.function_str(last, "name").is_empty()
                && complete_json(self.function_str(last, "arguments"))
            {
                return Ok(self.new_slot(None, None));
            }
            return Ok(last);
        }
        Ok(self.new_slot(None, None))
    }

    /// One `tool_calls` delta object (`_ChatCallAssembler.add`).
    pub fn add(&mut self, tc: &Value) -> Result<(), String> {
        let Some(object) = tc.as_object() else {
            return Ok(());
        };
        let idx = parse_index(object.get("index"));
        let tc_id = object.get("id").and_then(Value::as_str).filter(|id| !id.is_empty());
        let function = object.get("function").and_then(Value::as_object);
        let fn_name = function
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let pos = self.pick_slot(idx, tc_id, fn_name)?;
        self.last = Some(pos);
        let slot = &mut self.slots[pos].1;
        if let Some(id) = tc_id {
            slot["id"] = Value::String(id.to_string());
        }
        // `slot["function"]["name"] += fn.get("name") or ""` and the same for `arguments`.
        for key in ["name", "arguments"] {
            if let Some(Value::String(piece)) = function.and_then(|function| function.get(key)) {
                let existing = slot["function"][key].as_str().unwrap_or("").to_string();
                slot["function"][key] = Value::String(existing + piece);
            }
        }
        // Vendor fields (`extra_content.google.thought_signature`) are kept, dicts merged.
        for (key, value) in object {
            if matches!(key.as_str(), "index" | "id" | "type" | "function") || value.is_null() {
                continue;
            }
            let existing = slot.get(key).filter(|value| value.is_object());
            if let (Some(Value::Object(existing)), Value::Object(incoming)) = (existing, value) {
                let mut merged = existing.clone();
                merged.extend(incoming.clone());
                slot[key] = Value::Object(merged);
            } else {
                slot[key] = value.clone();
            }
        }
        Ok(())
    }

    /// The assembled calls in index order, with unique ids (`_ChatCallAssembler.finish`).
    pub fn finish(self, used_ids: &HashSet<String>) -> Vec<Value> {
        let mut order: Vec<usize> = (0..self.slots.len()).collect();
        order.sort_by_key(|&pos| self.slots[pos].0);
        let ordered: Vec<Value> = order.into_iter().map(|pos| self.slots[pos].1.clone()).collect();
        fill_chat_call_ids(&ordered, used_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::{chat_used_call_ids, fill_chat_call_ids, ChatCallAssembler};
    use serde_json::json;
    use std::collections::HashSet;

    fn ids(calls: &[serde_json::Value]) -> Vec<&str> {
        calls
            .iter()
            .filter_map(|call| call.get("id").and_then(serde_json::Value::as_str))
            .collect()
    }

    #[test]
    fn fallback_ids_reserve_transcript_and_same_batch_ids() {
        let used: HashSet<String> = ["call_0", "call_1", "call_3"].into_iter().map(str::to_string).collect();
        let calls = [json!({"id": null}), json!({}), json!({"id": "call_3"})];
        let filled = fill_chat_call_ids(&calls, &used);
        assert_eq!(ids(&filled), ["call_2", "call_4", "call_3"]);
    }

    #[test]
    fn used_ids_come_only_from_assistant_tool_calls() {
        let items = vec![
            json!({"role": "assistant", "tool_calls": [{"id": "a"}, {"id": ""}, {"id": 3}]}),
            json!({"role": "user", "tool_calls": [{"id": "ignored"}]}),
            json!({"role": "assistant", "tool_calls": {"id": "not-a-list"}}),
        ];
        let used = chat_used_call_ids(&items);
        assert_eq!(used, HashSet::from(["a".to_string()]));
    }

    #[test]
    fn indexed_deltas_merge_and_a_reused_index_starts_another_call() {
        let mut assembler = ChatCallAssembler::default();
        assembler
            .add(&json!({"index": 0, "id": "first", "function": {"name": "read", "arguments": "{\"path\":"}}))
            .unwrap();
        assembler
            .add(&json!({"index": 1, "id": "second", "function": {"name": "write", "arguments": "{}"}}))
            .unwrap();
        assembler
            .add(&json!({"index": 0, "function": {"arguments": "\"a\"}"}}))
            .unwrap();
        let calls = assembler.finish(&HashSet::new());
        assert_eq!(ids(&calls), ["first", "second"]);
        assert_eq!(calls[0]["function"]["arguments"], "{\"path\":\"a\"}");

        let mut reused = ChatCallAssembler::default();
        reused
            .add(&json!({"index": 0, "id": "one", "function": {"name": "a", "arguments": "{}"}}))
            .unwrap();
        reused
            .add(&json!({"index": 0, "id": "two", "function": {"name": "b", "arguments": "{}"}}))
            .unwrap();
        assert_eq!(ids(&reused.finish(&HashSet::new())), ["one", "two"]);
    }

    #[test]
    fn missing_index_and_id_are_assembled_without_merging_parallel_calls() {
        let mut continued = ChatCallAssembler::default();
        continued
            .add(&json!({"id": "a", "function": {"name": "read", "arguments": "{\"x\":"}}))
            .unwrap();
        continued.add(&json!({"function": {"arguments": "1}"}})).unwrap();
        let calls = continued.finish(&HashSet::new());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["function"]["arguments"], "{\"x\":1}");

        let mut separate = ChatCallAssembler::default();
        separate
            .add(&json!({"function": {"name": "a", "arguments": "{}"}}))
            .unwrap();
        separate
            .add(&json!({"function": {"name": "b", "arguments": "{}"}}))
            .unwrap();
        let calls = separate.finish(&HashSet::new());
        assert_eq!(ids(&calls), ["call_0", "call_1"]);
        assert_eq!(calls[1]["function"]["name"], "b");

        let mut ambiguous = ChatCallAssembler::default();
        ambiguous
            .add(&json!({"id": "a", "function": {"name": "a", "arguments": "{"}}))
            .unwrap();
        ambiguous
            .add(&json!({"id": "b", "function": {"name": "b", "arguments": "{"}}))
            .unwrap();
        let error = ambiguous.add(&json!({"function": {"arguments": "}"}})).unwrap_err();
        assert_eq!(error, "ambiguous tool-call continuation without a unique index or ID");
    }

    #[test]
    fn vendor_fields_survive_and_object_fields_merge() {
        let mut assembler = ChatCallAssembler::default();
        assembler
            .add(&json!({"index": 0, "id": "a", "extra_content": {"google": {"signature": "old"}}}))
            .unwrap();
        assembler
            .add(&json!({"index": 0, "extra_content": {"google": {"signature": "new"}, "kept": true}}))
            .unwrap();
        let calls = assembler.finish(&HashSet::new());
        assert_eq!(
            calls[0]["extra_content"],
            json!({"google": {"signature": "new"}, "kept": true})
        );
    }
}
