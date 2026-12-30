//! Text helpers from `agent.py`: middle truncation, error-body unwrapping and the retry backoff skeleton.
//!
//! Python's `len()`, slicing and `[:400]` all count *characters*, never bytes; a byte-slice here would cut UTF-8 in
//! the middle and make the character counts the model sees wrong.

use std::sync::OnceLock;

use regex::Regex;

use crate::tokens::py_json_dumps_ascii;

/// Base wait before a retried model call, in seconds.
pub const RETRY_DELAY_S: f64 = 0.2;

/// Attempts at an address on this machine that refuses, before the turn says so.
pub const LOCAL_REFUSED_TRIES: usize = 3;

/// `limit` leading and trailing characters with the middle replaced by a marker.
///
/// `limit <= 0` means "do not truncate". The head gets `limit // 2` characters and the tail the rest, so an odd limit
/// keeps one more character at the end. An empty `full_path` is omitted exactly like `None`.
pub fn truncate_middle(text: &str, limit: i64, full_path: Option<&str>) -> String {
    let length = text.chars().count() as i64;
    if limit <= 0 || length <= limit {
        return text.to_string();
    }
    let head = (limit / 2) as usize;
    let tail = (limit - limit / 2) as usize;
    let removed = (length - head as i64 - tail as i64) as usize;
    let where_ = match full_path {
        Some(path) if !path.is_empty() => format!("; full output: {path}"),
        _ => String::new(),
    };
    let head_text: String = text.chars().take(head).collect();
    let tail_text: String = text.chars().skip(text.chars().count() - tail).collect();
    format!("{head_text}\n…[{removed} chars truncated{where_}]…\n{tail_text}")
}

/// The message inside a service's error body.
///
/// Covers `{"error": {"message"}}` (OpenAI, Anthropic, most gateways), a list of those (Google), `{"message}"`,
/// `{"detail"}`, an HTML page by its title, and anything else cut to 400 characters.
pub fn error_detail(body: &str) -> String {
    error_detail_at(body, 0)
}

fn error_detail_at(body: &str, depth: usize) -> String {
    let text = body.trim();
    let mut data = serde_json::from_str::<serde_json::Value>(text).ok();
    if let Some(serde_json::Value::Array(items)) = &data {
        if !items.is_empty() {
            data = Some(items[0].clone());
        }
    }
    if let Some(serde_json::Value::Object(object)) = &data {
        let whole = serde_json::Value::Object(object.clone());
        // `data.get("error", data)`: a missing key falls back to the whole body, so {"message"} is handled below.
        let inner = object.get("error").unwrap_or(&whole);
        match inner {
            serde_json::Value::String(message) => return innermost_at(message, depth),
            serde_json::Value::Object(inner) => {
                for key in ["message", "detail", "error_description"] {
                    if let Some(serde_json::Value::String(message)) = inner.get(key) {
                        if !message.trim().is_empty() {
                            return innermost_at(message, depth);
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(serde_json::Value::String(detail)) = object.get("detail") {
            return innermost_at(detail, depth);
        }
    }

    if let Some(title) = title_regex().captures(text) {
        let title = title.get(1).map_or("", |m| m.as_str()).trim();
        return title.chars().take(200).collect();
    }
    let stripped = tag_regex().replace_all(text, " ");
    let collapsed = collapse_whitespace(&stripped);
    let cut: String = collapsed.chars().take(400).collect();
    if cut.is_empty() {
        "no details".to_string()
    } else {
        cut
    }
}

/// A gateway (LiteLLM, say) puts the service's whole error body inside its own message: surface the inner one.
pub fn innermost(message: &str) -> String {
    innermost_at(message, 0)
}

/// `INNERMOST_LIMIT` bounds the `error_detail`/`innermost` recursion.
///
/// The two functions call each other once per layer of a quoted error body, and the body is whatever the service (or a
/// proxy in front of it) sent. A few thousand layers — forty kilobytes of `{"error":"{\"error\":\"…` — overflow the
/// thread stack, and a stack overflow aborts the process instead of unwinding, so a malformed error reply could take
/// the whole server down. Upstream has the same shape but Python's own recursion limit raises `RecursionError`
/// instead; eight layers is already more than a real gateway nests.
const INNERMOST_LIMIT: usize = 8;

fn innermost_at(message: &str, depth: usize) -> String {
    if depth >= INNERMOST_LIMIT {
        return collapse_whitespace(message).chars().take(400).collect();
    }
    if let Some(start) = message.find('{') {
        let tail = &message[start..];
        let inner = serde_json::Deserializer::from_str(tail)
            .into_iter::<serde_json::Value>()
            .next()
            .and_then(Result::ok);
        if let Some(inner @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) = inner {
            let deeper = error_detail_at(&py_json_dumps_ascii(&inner), depth + 1);
            // Stop when the inner body yields nothing new, or yields a `{`-prefixed object again.
            if deeper != "no details" && !deeper.starts_with('{') {
                return deeper;
            }
        }
    }
    collapse_whitespace(message).chars().take(400).collect()
}

/// `RETRY_DELAY_S * 2 ** min(attempt, 32)`, the part of the backoff that is bit-for-bit comparable.
///
/// A negative attempt halves the delay. Powers of two are built by shifting so the value is exact.
pub fn retry_delay_base(attempt: i64) -> f64 {
    let exponent = attempt.min(32);
    let power = if exponent >= 0 {
        (1u64 << exponent) as f64
    } else {
        1.0 / (1u64 << -exponent) as f64
    };
    RETRY_DELAY_S * power
}

/// The full wait: the skeleton times a jitter in `[0.9, 1.1]`, from an injectable uniform source.
pub fn retry_delay<F: FnMut() -> f64>(attempt: i64, mut unit: F) -> f64 {
    retry_delay_base(attempt) * (0.9 + 0.2 * unit())
}

/// Whether an error body describes an exhausted context window rather than a retryable service failure.
///
/// This is `_compaction.overflow` from the Python runtime. Rate-limit wording takes precedence because some
/// gateways include generic request guidance in a throttling response. A bare HTTP 413 is intentionally not an
/// overflow: it can be the server's byte limit, while explicit prompt/token-limit wording still matches.
pub fn context_overflow(body: &str) -> bool {
    if rate_limit_regex().is_match(body) {
        return false;
    }
    context_overflow_regex().is_match(body)
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<title>(.*?)</title>").expect("title regex"))
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").expect("tag regex"))
}

fn rate_limit_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)rate limit|too many requests|throttl").expect("rate-limit regex"))
}

fn context_overflow_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)context[_ ](?:length|window).*(?:exceed|limit)|exceeds.*context (?:window|length)|maximum context|prompt (?:is )?too long|input token count.*exceeds|maximum prompt length|prompt token limit exceeded|exceeded model token limit|context window exceeds|reduce the length of the messages|exceeds the available context size|exceeded the model's context size",
        )
        .expect("context-overflow regex")
    })
}

#[cfg(test)]
mod tests;
