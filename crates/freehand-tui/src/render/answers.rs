//! Questions and answers on screen (`ui.Answered`, `ui.reply_pairs`, `ui.banded`, 0.2.1).
//!
//! Kept in a child module so `render.rs` stays inside its size budget. The renderer records the titles of each
//! request left to answer later (`Renderer::asked`), so a `Reply to <id>:` message can be shown as the question
//! with its answer under it rather than as the wire format.

use serde_json::Value;

use super::*;
use crate::log::{cells, clean};

/// `ui.banded`: `body` beside `mark` on a shaded band across the full width.
pub(super) fn band_marked(width: usize, mark: &str, body: &str) -> Vec<String> {
    let mark_width = cells(mark);
    let room = width.saturating_sub(mark_width).max(1);
    let blank = " ".repeat(mark_width);
    let mut out = Vec::new();
    let lines: Vec<&str> = if body.is_empty() {
        vec![""]
    } else {
        body.split('\n').collect()
    };
    for (n, line) in lines.iter().enumerate() {
        let parts = if cells(line) <= room {
            vec![line.to_string()]
        } else {
            divide_line(line, room)
        };
        for (i, part) in parts.iter().enumerate() {
            let prefix = if n == 0 && i == 0 { mark } else { blank.as_str() };
            let mut row = format!("{prefix}{part}");
            let pad = width.saturating_sub(cells(&row));
            row.push_str(&" ".repeat(pad));
            out.push(row);
        }
    }
    out
}

/// The band across the width that sets what you sent apart from the thread (`ui.Renderer.retry`).
pub(super) fn band(width: usize, body: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for (index, line) in body.iter().enumerate() {
        if index == 0 {
            out.extend(band_marked(width, " › ", line));
        } else {
            out.extend(band_marked(width, "   ", line));
        }
    }
    out
}

/// The person's answer to a message (`ui.reply_pairs`): pairs of question and answer, and a closing word.
pub type ReplyPairs = (Vec<(String, Option<String>)>, String);

/// `ui.reply_pairs`: a message answering questions the model left open, as `(question, answer)` pairs and a closing
/// word, or `None` when *text* is not one.
/// The message is made in `Questions::answer`: the request's id, then each question followed by its answer.
pub fn reply_pairs(text: &str, asked: &std::collections::HashMap<String, Vec<String>>) -> Option<ReplyPairs> {
    let rest = text.strip_prefix("Reply to ")?;
    if rest.len() < 14
        || !rest[..12]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    if !rest[12..14].starts_with(":\n") {
        return None;
    }
    let id = &rest[..12];
    let mut body = &rest[14..];
    let titles = asked.get(id);
    if body.trim() == "Skipped." {
        let pairs = titles
            .map(|titles| titles.iter().map(|title| (title.clone(), None)).collect())
            .unwrap_or_default();
        return Some((pairs, "Skipped".to_string()));
    }
    let mut pairs: Vec<(String, Option<String>)> = Vec::new();
    if let Some(titles) = titles {
        for (index, title) in titles.iter().enumerate() {
            let prefix = format!("{title}\n");
            let remainder = body.strip_prefix(&prefix)?;
            body = remainder;
            let end = if index + 1 < titles.len() {
                body.find(&format!("\n{}\n", titles[index + 1]))?
            } else {
                body.len()
            };
            pairs.push((title.clone(), Some(body[..end].to_string())));
            body = if end < body.len() { &body[end + 1..] } else { "" };
        }
    } else {
        let lines: Vec<&str> = body.split('\n').collect();
        if !lines.len().is_multiple_of(2) {
            return None;
        }
        for pair in lines.chunks(2) {
            pairs.push((pair[0].to_string(), Some(pair[1].to_string())));
        }
    }
    Some((pairs, String::new()))
}

impl Renderer {
    /// The renderer's view of a `Reply to <id>:` message (`ui.Renderer.user`). `Some(block)` when it was an answer
    /// and has been printed; `None` means an ordinary message the caller draws.
    pub(super) fn answer_user(&mut self, text: &str) -> Option<u64> {
        let (pairs, after) = reply_pairs(text, &self.asked)?;
        let mut rows: Vec<(&'static str, String)> = Vec::new();
        for (question, answer) in pairs {
            rows.push(("   ", clean(&question)));
            if let Some(answer) = answer {
                rows.push((" › ", clean(&answer)));
            }
        }
        if !after.is_empty() {
            rows.push(("   ", after));
        }
        let id = self.log.push_deferred(move |width| {
            let mut out = Vec::new();
            for (mark, body) in &rows {
                out.extend(band_marked(width, mark, body));
            }
            out
        });
        self.in_turn = true;
        Some(id)
    }

    /// `ui.Renderer.doing`: what the model is doing right now for the activity line.
    pub fn doing(&self) -> String {
        if let Some(tool) = self.tool_name.as_deref() {
            if tool == "request_user_input" {
                return if self.tool_waits {
                    "Waiting for your answer".to_string()
                } else {
                    "Asking a question".to_string()
                };
            }
            if tool == "bash" {
                return "Running".to_string();
            }
        }
        "Thinking".to_string()
    }

    /// `ui.Renderer.exchange`: the model's questions in the thread. Each one dim with the person's answer under it,
    /// beside their mark; questions left to answer later stay as asked and their answer arrives as a message.
    pub(super) fn exchange(&mut self, args: &Value, result: &str) -> u64 {
        let data: Option<Value> = serde_json::from_str(result).ok();
        let status = data
            .as_ref()
            .and_then(Value::as_object)
            .and_then(|map| map.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if matches!(status, "already_pending" | "not_pending") {
            let detail = freehand_agent::questions::receipt(result).1;
            return self.notice(&detail);
        }
        if !matches!(status, "answered" | "skipped" | "pending") {
            return self.notice(result);
        }
        let mut asked: Vec<String> = args
            .get("questions")
            .and_then(Value::as_array)
            .map(|questions| {
                questions
                    .iter()
                    .filter(|question| question.is_object())
                    .map(|question| question.get("title").and_then(Value::as_str).unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        let request_id = data
            .as_ref()
            .and_then(|value| value.get("request_id"))
            .map(|value| value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()))
            .unwrap_or_default();
        if status == "pending" {
            self.asked.insert(request_id, asked.clone());
        } else if let Some(given) = args.get("request_id") {
            let key = given.as_str().map(str::to_string).unwrap_or_else(|| given.to_string());
            if let Some(titles) = self.asked.get(&key) {
                asked = titles.clone();
            }
        }
        let pairs: Vec<(String, String)> = data
            .as_ref()
            .and_then(|value| value.get("answers"))
            .and_then(Value::as_array)
            .map(|answers| {
                answers
                    .iter()
                    .map(|item| {
                        (
                            item.get("question").and_then(Value::as_str).unwrap_or("").to_string(),
                            item.get("answer").and_then(Value::as_str).unwrap_or("").to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let count = if !pairs.is_empty() { pairs.len() } else { asked.len() };
        let head = format!("Asked {count} question{}", if count == 1 { "" } else { "s" });
        let rows: Vec<(String, Option<String>)> = if pairs.is_empty() {
            asked.into_iter().map(|title| (title, None)).collect()
        } else {
            pairs.into_iter().map(|(q, a)| (q, Some(a))).collect()
        };
        let after = if status == "skipped" && rows.iter().all(|(_, answer)| answer.is_none()) {
            "Skipped".to_string()
        } else {
            String::new()
        };
        let in_turn = self.in_turn;
        self.close_line();
        self.gap("tool");
        let first = if in_turn { BRANCH } else { "  " };
        let rest = if in_turn { " │  " } else { "  " };
        self.log.push_deferred(move |width| {
            let mark_width = cells(first);
            let room = width.saturating_sub(mark_width).max(10);
            let mut body: Vec<String> = vec![head.clone()];
            for (question, answer) in &rows {
                body.push(clean(question));
                if let Some(answer) = answer {
                    let wrapped = divide_line(&clean(answer), room.saturating_sub(2).max(8));
                    for (i, line) in wrapped.iter().enumerate() {
                        body.push(format!("{}{line}", if i == 0 { "› " } else { "  " }));
                    }
                }
            }
            if !after.is_empty() {
                body.push(format!("› {after}"));
            }
            body.into_iter()
                .enumerate()
                .map(|(index, line)| format!("{}{line}", if index == 0 { first } else { rest }))
                .collect()
        })
    }
}
