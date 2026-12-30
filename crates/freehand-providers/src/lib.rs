//! The provider layer: how a transcript becomes an HTTP request, and how a stream becomes items again.
//!
//! Ported from `src/freehand/runtime/providers.py`. The contract every module here honours is that a request body
//! is compared field by field with what the Python runtime sends, and a stream is compared event by event with what
//! it produces — see `docs/02-runtime-providers.md` and `docs/06-impl-providers.md`.

pub mod anthropic;
pub mod anthropic_cache;
pub mod calltrace;
pub mod chat;
pub mod chat_calls;
pub mod chatgpt;
pub mod cleanup;
pub mod convert;
pub mod copilot;
pub mod error;
pub mod google;
mod host;
pub mod oauth;
mod oauth_close;
pub use freehand_core::jsonpy;
pub mod persistent;
pub mod provider;
pub mod responses;
pub mod responses_stream;
pub mod retry;
pub mod send;
pub mod sse;
pub mod transport;
mod usage;
pub mod ws;
mod ws_tls;

pub use error::{ModelError, StreamFailure, StreamInterrupted};
pub use usage::context_exhausted;

/// The three APIs the runtime speaks, named as `config.json` names them.
pub const RESPONSES: &str = "openai-responses";
pub const ANTHROPIC: &str = "anthropic";
pub const CHAT: &str = "openai-chat";
/// `providers.COPILOT`. Not an HTTP API: `send` goes through
/// [`copilot::Copilot`] and the official SDK's out-of-process adapter.
pub const COPILOT: &str = "copilot";
