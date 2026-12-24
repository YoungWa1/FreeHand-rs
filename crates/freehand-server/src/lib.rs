//! The web backend: the page the desktop shell loads, and the JSON API behind it.
//!
//! Ported from `server.py` and `control.py`. The contract is not a REST style anyone would design from scratch —
//! it is what the unmodified frontend in `web/` already calls, down to the error envelope, the double
//! `Cache-Control` header, and the fact that authorisation failures are decided before the 303 redirect.

pub mod control;
pub mod html_preview;
pub mod http;
pub mod hub;
pub mod pty;
pub mod runtime;
pub mod serve;
pub mod server;
pub mod sse;
pub mod r#static;

pub use hub::{Hub, ServerConfig};
pub use serve::{build_id, BoundServer};
pub use server::router;
