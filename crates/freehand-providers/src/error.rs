//! The provider errors. Their messages reach the person, so they are part of the contract.
//!
//! `ModelError` used to be a flat struct whose `status` field doubled as a classifier: `0` meant "no answer at all"
//! and `200` meant "the reply failed inside the stream" (neither is a status the person received), and the error's
//! code had to be re-guessed from the rendered text. [#1 in the implementation review] replaced that with a tagged
//! enum: the kind is the type, the status is a *projection* kept for the places that still report one, and a stream
//! failure carries its own code instead of having it recovered from a string.

use freehand_core::jsonnum;
use freehand_core::py::truthy as py_truthy;
use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::Value;
use std::fmt;

/// Why a model call failed. The variant is the decision input; `ModelError::status` is only how the failure reports
/// itself to callers that still print an HTTP-ish number.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelError {
    /// No answer at all: the connection, not the service (`providers.py`'s transport path).
    Transport {
        message: String,
        /// A local marker rather than a service code (e.g. [`crate::transport::LOCAL_REFUSED_CODE`]), or a code the
        /// transport read out of a body it never got a status for.
        code: Option<String>,
        retry_after: Option<f64>,
    },
    /// The service answered with a status it did not like.
    Status {
        status: u16,
        body: String,
        /// The service's own error code, when its body carries one (`error.code`, `error.type`, …).
        code: Option<String>,
        /// The wait the service asked for with `Retry-After`, in seconds.
        retry_after: Option<f64>,
    },
    /// The request was answered, but the reply failed inside the stream: an SSE `error` event or `response.failed`.
    /// Retryable by [`crate::retry::stream_failure_parts_retryable`]; the code is the service's, never guessed.
    Stream {
        /// The service's own code, `None` when it named none.
        code: Option<String>,
        /// The rendered line the person sees: `StreamFailure.message` upstream.
        message: String,
        /// The payload the code came from, kept for the recovery regexes.
        body: String,
        retry_after: Option<f64>,
    },
}

/// Replace the userinfo of any `scheme://user:pass@host` in `text` with `***@` (0.2.2.3): a configured gateway
/// credential (`api_base = "https://user:secret@host/v1"`) otherwise appears verbatim in reqwest's URL-bearing error
/// text, the event stream and `requests.jsonl`.
pub(crate) fn redact_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let prefix = &rest[..at];
        let scheme_at = prefix.rfind("://").map(|index| index + 3);
        let redact = scheme_at.is_some_and(|start| {
            let userinfo = &prefix[start..];
            !userinfo.is_empty() && !userinfo.contains(|c: char| c.is_whitespace() || c == '/' || c == ')')
        });
        if let (true, Some(start)) = (redact, scheme_at) {
            out.push_str(&rest[..start]);
            out.push_str("***@");
            rest = &rest[at + 1..];
        } else {
            out.push_str(&rest[..at + 1]);
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    out
}

impl ModelError {
    /// Build from the legacy `(status, body)` pair, keeping the classifier the send layer meant:
    ///
    /// * `0` — the connection never answered ([`ModelError::Transport`]);
    /// * `200` — the request was answered and the reply failed inside the stream ([`ModelError::Stream`]);
    /// * anything else — the service's own status ([`ModelError::Status`]).
    ///
    /// New code should name the variant directly ([`ModelError::transport`], [`ModelError::stream`],
    /// [`ModelError::interrupted`]); this constructor stays because it is the shape every call site already uses.
    /// One shape for a cancelled call (X B13): status 499, code `cancelled`, body "the turn was cancelled".
    /// The request loop, the WebSocket path and Copilot all used to spell this three different ways.
    pub fn cancelled() -> Self {
        ModelError::new(499, "the turn was cancelled").with_code(Some("cancelled".to_string()))
    }

    pub fn new(status: u16, body: impl Into<String>) -> Self {
        let body = redact_url_userinfo(&body.into());
        match status {
            0 => Self::Transport {
                code: error_code(&body),
                message: body,
                retry_after: None,
            },
            200 => Self::Stream {
                code: error_code(&body),
                message: body.clone(),
                body,
                retry_after: None,
            },
            status => Self::Status {
                status,
                code: error_code(&body),
                body,
                retry_after: None,
            },
        }
    }

    /// The connection never answered.
    pub fn transport(message: impl Into<String>) -> Self {
        Self::Transport {
            message: redact_url_userinfo(&message.into()),
            code: None,
            retry_after: None,
        }
    }

    /// The reply failed inside the stream, with the service's own code and rendered line.
    pub fn stream(code: Option<String>, message: impl Into<String>, body: impl Into<String>) -> Self {
        Self::Stream {
            code,
            message: redact_url_userinfo(&message.into()),
            body: redact_url_userinfo(&body.into()),
            retry_after: None,
        }
    }

    /// A stream failure built from the providers' own [`StreamFailure`], which already holds every part apart.
    pub fn from_stream_failure(failure: &StreamFailure) -> Self {
        Self::Stream {
            code: failure.code.clone(),
            message: failure.message.clone(),
            body: failure.body.clone(),
            retry_after: failure.retry_after,
        }
    }

    /// The stream stopped before its final event.
    pub fn interrupted(message: impl Into<String>) -> Self {
        let message = redact_url_userinfo(&message.into());
        Self::Stream {
            code: error_code(&message),
            message: message.clone(),
            body: message,
            retry_after: None,
        }
    }

    /// [`ModelError::new`] with the `Retry-After` the reply carried (`providers.HTTPStatusError`).
    pub fn with_retry_after(mut self, retry_after: Option<f64>) -> Self {
        match &mut self {
            Self::Status { retry_after: wait, .. }
            | Self::Stream { retry_after: wait, .. }
            | Self::Transport { retry_after: wait, .. } => {
                *wait = retry_after;
            }
        }
        self
    }

    /// Attach the service's own code (or a local marker) to whichever kind this is. Used by the transport for the
    /// local-refused marker and by the stream paths that already hold the code apart.
    pub fn with_code(mut self, code: Option<String>) -> Self {
        match &mut self {
            Self::Status { code: slot, .. } | Self::Stream { code: slot, .. } | Self::Transport { code: slot, .. } => {
                *slot = code
            }
        }
        self
    }

    /// The failure's own wait (`Retry-After`, or a stream failure's `error.retry_after_ms`), in seconds.
    ///
    /// A method rather than only a field so a caller that holds the error reads the wait the same way whichever
    /// construction produced it.
    pub fn retry_after(&self) -> Option<f64> {
        match self {
            Self::Status { retry_after, .. }
            | Self::Stream { retry_after, .. }
            | Self::Transport { retry_after, .. } => *retry_after,
        }
    }

    /// The status the failure reports, as the old flat field did: `0` for a transport failure and `200` for a
    /// stream failure (neither was received as a status). Kept so existing call sites and tests can still read a
    /// number while they migrate to [`ModelError::kind`].
    pub fn status(&self) -> u16 {
        match self {
            Self::Transport { .. } => 0,
            Self::Status { status, .. } => *status,
            Self::Stream { .. } => 200,
        }
    }

    /// The service's body (`Transport` carries the sentence as its body).
    pub fn body(&self) -> &str {
        match self {
            Self::Transport { message, .. } => message,
            Self::Status { body, .. } | Self::Stream { body, .. } => body,
        }
    }

    /// The service's own code, when it named one.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Status { code, .. } | Self::Stream { code, .. } | Self::Transport { code, .. } => code.as_deref(),
        }
    }

    /// Whether the provider reported that the input no longer fits its context window.
    ///
    /// The dedicated code is authoritative. Otherwise this reads the service's body with the same phrases as
    /// `_compaction.overflow`; callers check this before retrying, including when the status is 5xx and a
    /// `Retry-After` header is present.
    pub fn is_context_overflow(&self) -> bool {
        self.code() == Some("context_length_exceeded") || freehand_core::text::context_overflow(self.body())
    }

    /// The text shown to the person: `HTTP <status>: <body cut to 2000 characters>` when the service answered with a
    /// status; a transport failure, a stream failure and an interruption render their own sentence (upstream renders
    /// those as the exception's message, never as `HTTP 200: …`).
    pub fn display_message(&self) -> String {
        match self {
            Self::Status { status, body, .. } => format!("HTTP {status}: {}", cut(body, 2000)),
            Self::Transport { message, .. } => cut(message, 2000),
            Self::Stream { message, .. } => cut(message, 2000),
        }
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_message())
    }
}

impl std::error::Error for ModelError {}

/// The stream ended before its final event (`StreamInterrupted` upstream): the reply is incomplete, not short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInterrupted(pub String);

impl fmt::Display for StreamInterrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StreamInterrupted {}

/// The service closed or refused mid-stream: reconnectable, unlike [`StreamInterrupted`].
///
/// The four parts are kept apart on purpose (`docs/06-impl-providers.md` §1.1: upstream's `StreamFailure` carries
/// `code`, `body` and `retry_after` as separate attributes, and merging them into one string loses the retry
/// decision and the wait the service asked for). `message` is only the rendered line the person sees, byte for byte
/// `f"{code or 'error'}: {body[:2000]}"` (`providers.StreamFailure`); the other three stay readable.
///
/// `retry_after` has two sources upstream (`providers.StreamFailure` and `providers.StreamFailure`): the stream's own
/// `error.retry_after_ms` (read here, in [`StreamFailure::new`]) and the reply's `Retry-After` header (filled in by
/// the transport with [`StreamFailure::fill_retry_after`] only when the stream carried none).
#[derive(Debug, Clone, PartialEq)]
pub struct StreamFailure {
    /// The rendered line: exactly what `StreamFailure.__init__` passes to `Exception`.
    pub message: String,
    /// The service's own code, `None` when it named none (upstream renders that as `error`).
    pub code: Option<String>,
    /// The payload the code came from: the raw SSE `data` for an `error` event, or `{"error": …}` re-serialised
    /// for `response.failed`. Empty when the transport never received a body (the Anthropic SDK path).
    pub body: String,
    /// Seconds to wait, from the body's `error.retry_after_ms` or from the `Retry-After` header.
    pub retry_after: Option<f64>,
}

impl StreamFailure {
    /// `StreamFailure.__init__` (`providers.StreamFailure.__init__`): render the line, keep the parts, and when no wait was
    /// passed, read `error.retry_after_ms` out of the body (`float(...) / 1000`, then `_retry_after`'s
    /// `max(0.0, …)` / finite check).
    pub fn new(code: Option<String>, body: impl Into<String>) -> Self {
        let body = body.into();
        let message = format!(
            "{}: {}",
            rendered_code(code.as_deref()),
            body.chars().take(2000).collect::<String>()
        );
        let retry_after = retry_after_from_body(&body);
        Self {
            message,
            code,
            body,
            retry_after,
        }
    }

    /// The transport's second source (`providers._StallWatch._run`): the reply's `Retry-After` only fills a wait the
    /// stream itself did not carry. `None` changes nothing.
    pub fn fill_retry_after(&mut self, retry_after: Option<f64>) {
        if self.retry_after.is_none() {
            self.retry_after = retry_after;
        }
    }
}

impl fmt::Display for StreamFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StreamFailure {}

/// `code or "error"`: a missing or empty code renders as the literal `error` (`providers._StallWatch.error`).
fn rendered_code(code: Option<&str>) -> &str {
    match code {
        Some(code) if !code.is_empty() => code,
        _ => "error",
    }
}

/// One scalar field of an inbound failure body, typed at the wire boundary.
///
/// `Number` keeps the raw literal (`arbitrary_precision`), so `1.0`, `1e3`, `1e999` and 30-digit integers reach
/// the readers with their spelling intact instead of being rounded by a typed `f64` field. `Other` is for a
/// shape Python's `float()` would reject (`TypeError`, caught by the caller): it deserialises without failing
/// the rest of the body and is simply ignored (`IgnoredAny`).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FailureScalar {
    Number(serde_json::Number),
    String(String),
    Bool(bool),
    Other(IgnoredAny),
}

/// The top-level members of a failure body, deserialised straight from the wire text.
///
/// `error` stays a `Value` on purpose: the fallback `data["error"] or data` is a Python *truthiness* decision
/// over an arbitrary JSON value (an empty object/list/string, `false`, `0` and `null` all fall back), and an
/// untagged enum or `#[serde(flatten)]` would misread arbitrary-precision non-integer numbers as maps. Once
/// `error` is known to be a non-empty object, its own fields are read by [`FailureError`].
#[derive(Debug, Deserialize)]
struct FailureBody {
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    retry_after_ms: Option<FailureScalar>,
}

/// `retry_after_ms` on the `error` object itself. Unknown members are ignored (`#[serde(default)]` fields only),
/// so no `flatten` buffering is involved and raw number literals reach [`FailureScalar::Number`] untouched.
#[derive(Debug, Deserialize)]
struct FailureError {
    #[serde(default)]
    retry_after_ms: Option<FailureScalar>,
}

/// `error = data["error"] or data; float(error["retry_after_ms"]) / 1000`, guarded by `_retry_after`.
///
/// Every failure mode upstream catches (`ValueError`, `TypeError`, `KeyError`, `AttributeError`) yields `None`
/// here, so a malformed body simply carries no wait. The envelope and both `retry_after_ms` spellings are typed
/// structs parsed from the raw body; `error` remains a `Value` only to reproduce the `or data` truthiness
/// fallback, and when it is a truthy object it is re-read as [`FailureError`] from its compact serialisation
/// (raw number literals survive `Value::to_string`, per the core number matrix).
fn retry_after_from_body(body: &str) -> Option<f64> {
    let envelope: FailureBody = serde_json::from_str(body).ok()?;
    let raw = match envelope.error {
        Some(error) if py_truthy(&error) => {
            // `error.get("retry_after_ms")` on a truthy non-object fails upstream (`AttributeError`, caught):
            // no wait, and no fallback to the top-level field.
            error.as_object()?;
            let nested: FailureError = serde_json::from_str(&serde_json::to_string(&error).ok()?).ok()?;
            nested.retry_after_ms?
        }
        // Absent, null, or falsy `error`: `error = data`, so the top-level field is the one read.
        _ => envelope.retry_after_ms?,
    };
    let milliseconds = match raw {
        // `float(Number)` of a huge literal is not finite and yields no wait, exactly like `1e999` did before.
        FailureScalar::Number(number) => jsonnum::as_f64(&Value::Number(number))?,
        FailureScalar::String(text) => text.trim().parse::<f64>().ok()?,
        FailureScalar::Bool(flag) => {
            if flag {
                1.0
            } else {
                0.0
            }
        }
        FailureScalar::Other(_) => return None,
    };
    let seconds = milliseconds / 1000.0;
    // Same 300 s ceiling as the header path (F8): an unbounded value later becomes inf in the turn loop and
    // panics Duration::from_secs_f64.
    seconds
        .is_finite()
        .then(|| seconds.clamp(0.0, crate::retry::MAX_RETRY_AFTER_SECS))
}

fn cut(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// A `code` / `type` member of an error body: string or number. Everything else (bool, array, object) falls
/// into the catch-all and is skipped, as before; it deserialises without failing the rest of the body.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CodeScalar {
    Text(String),
    Number(serde_json::Number),
    Other(IgnoredAny),
}

/// The fields read from an `error` object: `code` then `type`, in that order.
///
/// The `flatten` map is not read; it is what makes this struct accept **only** a JSON object. Without it serde
/// would also accept an array positionally (`[1]` would bind `1` to `code`), while Python's `error.get("code")`
/// on a list raises (`AttributeError`, caught) and falls through to the bare top-level `code`.
#[derive(Debug, Default, Deserialize)]
struct ErrorTarget {
    #[serde(default)]
    code: Option<CodeScalar>,
    #[serde(default, rename = "type")]
    kind: Option<CodeScalar>,
    #[serde(flatten)]
    _unknown: serde_json::Map<String, Value>,
}

/// The `error` member: an object (read through [`ErrorTarget`]) or anything else. Anything else falls through
/// to the bare top-level `code`, which is what the previous `error.get(...)`-then-`value.get("code")` walk did.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ErrorSlot {
    Object(ErrorTarget),
    Other(IgnoredAny),
}

/// An error body, deserialised straight from the wire text: top-level `code`, and `error.code` / `error.type`
/// typed through [`ErrorTarget`]. Unknown members are ignored by serde.
#[derive(Debug, Deserialize)]
struct ErrorDocument {
    #[serde(default)]
    error: Option<ErrorSlot>,
    #[serde(default)]
    code: Option<CodeScalar>,
}

/// The string a code member contributes, or `None` when it is falsy or not a code shape.
///
/// Mirrors `auth.error_code`: an empty string, `false`, and a numeric zero (`0`, `0.0`, `-0`, `1e-400`) are
/// falsy and skipped; a truthy number keeps its raw literal as the code (`123`, `1e3`, `9007199254740993`).
fn error_code_of(scalar: Option<CodeScalar>) -> Option<String> {
    match scalar? {
        CodeScalar::Text(text) if !text.is_empty() => Some(text),
        CodeScalar::Number(number) => {
            let value = Value::Number(number);
            jsonnum::as_f64(&value)
                .is_some_and(|number| number != 0.0)
                .then(|| value.to_string())
        }
        _ => None,
    }
}

/// The service's own error code from a JSON body: `error.code`, then `error.type`, then a bare `code`.
///
/// Mirrors `auth.error_code`: a falsy value (0, "", false) yields `None` rather than an empty string, because the
/// retry policy treats an empty code as a real code.
pub fn error_code(body: &str) -> Option<String> {
    let document: ErrorDocument = serde_json::from_str(body.trim()).ok()?;
    let target = match document.error {
        Some(ErrorSlot::Object(target)) => target,
        // A non-object `error` (or a number mis-buffered by `untagged` as an empty object) has no code/type; the
        // bare top-level `code` below is still consulted, exactly as the old walk did.
        _ => ErrorTarget::default(),
    };
    error_code_of(target.code)
        .or_else(|| error_code_of(target.kind))
        .or_else(|| error_code_of(document.code))
}

#[cfg(test)]
mod tests;
