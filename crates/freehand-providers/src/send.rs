//! `Provider.send()`: turn the transcript into a request, send it, and assemble the reply.
//!
//! This is the layer the audit found missing. Everything below it exists (request bodies, SSE parsing, stream
//! assembly, transport, retries); what was absent is the dispatcher that ties them together, resolves the API key,
//! and decides between a streamed and a buffered call.
//!
//! The order of work is upstream's:
//!
//! 1. `Chat.send` checks `api_base` before anything else and raises the `400` at `providers.Chat.send`;
//! 2. the credential is resolved — the explicit one, else `api_key_env` from the environment, else the one saved by
//!    `freehand login` (`providers.api_key`, `providers.Anthropic.send`, reached through `Agent.credentials`,
//!    `agent.Agent.credentials`); `Anthropic.send` is the only provider that refuses to go on without it
//!    (`providers.Anthropic.send`);
//! 3. headers are built from the host and the session (`providers.Anthropic.send`, providers.Chat.strip_reasoning, and the SDK's
//!    `x-api-key` + `anthropic-version` for Messages);
//! 4. the body is built by the provider's own builder (`Responses.body`, `Chat.body`, `Anthropic.params`);
//! 5. the reply is read according to `_post`'s `Content-Type` split (`providers.Chat.strip_reasoning`): an `event-stream`
//!    (or a `stream` body whose reply is not JSON) goes through the provider's SSE aggregator, anything else is one
//!    JSON object that `check_json_reply` validates before it may become items.
//!
//! The retry policy is not here: [`HttpOnce`] is a single POST, so the caller can decide whether a failure is worth
//! another attempt with [`crate::retry`] and [`crate::transport::RetryPolicy`].

use serde_json::Value;

use crate::chat::py_truthy;
use freehand_core::jsonnum;
use freehand_core::py::py_str;

/// The reply, already converted back into the transcript's own format.
///
/// This is upstream's normalised response (`docs/02-runtime-providers.md` §0.2), and every field of it has a caller:
///
/// * `items` — Responses: the `output` item list; Chat: the one assistant message, wrapped as a list so the three
///   formats share a shape; Anthropic: `[{"role": "assistant", "content": [blocks]}]`.
/// * `usage` — Responses: the response object's own `usage`; Chat and Anthropic: the Responses-shaped usage the
///   upstream `Chat.usage` / `Anthropic.send` mapping produces.
/// * `status` — `completed` or `incomplete`, the value upstream's callers test.
/// * `model` — the reply's own model id. The runtime records it in the call trace and, for an account/status line,
///   prefers it over the configured name (`providers.Anthropic.send`).
/// * `stop_reason` — the provider's stop reason (Anthropic always has one, `providers.Anthropic.send`; the OpenAI shapes
///   send it only when the service adds it, so it stays `None` there).
/// * `incomplete_details` — why the reply stopped early: `{"reason": "length"}` for Chat, `{"reason": stop, …}` for
///   Anthropic (`providers.Anthropic.send`). It is what the turn report's "cut off" note reads; dropping it made every
///   truncated turn print `null`.
/// * `refusal` — the safety-classifier refusal, `{"type": "refusal"}` when the service refused
///   (`providers.Anthropic.send`, providers.Anthropic.api_key_env). Kept so `agent.handle_refusal` can see it.
///
/// A field the provider did not send is `None`, never a made-up value: `None` is Python's `None`, and the difference
/// between "the service said nothing" and "the service said `completed`" is one a caller can only preserve here.
#[derive(Debug, Clone, Default)]
pub struct SendReply {
    pub items: Vec<Value>,
    pub usage: Value,
    pub status: String,
    pub model: Option<Value>,
    pub stop_reason: Option<String>,
    pub incomplete_details: Option<Value>,
    pub refusal: Option<Value>,
    /// Text steered into a live WebSocket response and now part of the transcript (`_steered`).
    pub steered: Vec<String>,
    /// `_provider_context_window` / `_provider_context_tokens` (0.1.6 Copilot): the active prompt window and the
    /// imported context size the adapter reported, if any.
    pub provider_context_window: Option<u64>,
    pub provider_context_tokens: Option<u64>,
    /// `input_transformations` (0.2.1): reasoning/thinking blocks the service says it dropped from the request.
    pub input_transformations: Option<Value>,
}

impl SendReply {
    /// The four provider-controlled extras, read out of an upstream-shaped response object.
    ///
    /// Shared by the three reply paths because upstream's contract is shared: `read_stream`, `Chat.from_json`,
    /// `Chat.read_stream` and `Anthropic.send` all build the same normalised object, and a field is present only when
    /// it is truthy (`providers.Chat.read_stream`, providers.Chat.body, providers.Anthropic.clean_block). `stop_reason` is rendered with `str()` because the
    /// protocol treats it as a label, not as JSON.
    fn extras(data: &Value) -> (Option<Value>, Option<String>, Option<Value>, Option<Value>) {
        let truthy = |key: &str| data.get(key).filter(|value| py_truthy(value)).cloned();
        (
            truthy("model"),
            data.get("stop_reason").filter(|value| py_truthy(value)).map(py_str),
            truthy("incomplete_details"),
            truthy("refusal"),
        )
    }

    pub(super) fn with_extras(mut self, data: &Value) -> Self {
        let (model, stop_reason, incomplete_details, refusal) = Self::extras(data);
        self.model = model;
        self.stop_reason = stop_reason;
        self.incomplete_details = incomplete_details;
        self.refusal = refusal;
        self.provider_context_window = data.get("_provider_context_window").and_then(jsonnum::to_u64);
        self.provider_context_tokens = data.get("_provider_context_tokens").and_then(jsonnum::to_u64);
        self.input_transformations = data.get("input_transformations").cloned();
        self
    }
}

mod anthropic_reply;
mod chat_stream;
mod config;
mod http;
mod reply;
mod request;
mod stream;
mod ws_branch;

pub use anthropic_reply::anthropic_relay;
pub use chat_stream::chat_assemble_stream;
pub(crate) use config::emit_stream;
pub use config::{key_env, SendConfig, StreamObserver, ANTHROPIC_VERSION, SUMMARY_REQUEST_KEY};
pub use http::{HttpOnce, ReqwestHttp};
pub use reply::check_json_reply;
pub(crate) use reply::reply_from_normalised;
pub use request::{
    anthropic_cache_points, anthropic_keepalive, anthropic_wire_body, api_key, body_streamed, google_auth,
    normalize_uuid, request_body, request_headers, request_key, request_url, vertex_parts,
};
pub use stream::{send, send_with_observer};
pub use ws_branch::{send_with_steer, ws_request_payload};
