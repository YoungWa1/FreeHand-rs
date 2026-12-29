//! The web backend: the page the desktop shell loads, and the JSON API behind it.
//!
//! Ported from `server.py` and `control.py`. The contract is not a REST style anyone would design from scratch —
//! it is what the unmodified frontend in `web/` already calls, down to the error envelope, the double
//! `Cache-Control` header, and the fact that authorisation failures are decided before the 303 redirect.

// 控制平面（控制器、Hub、SSE、预览、runtime）在 `freehand-control` 里，这里重导出让 `crate::hub::…` 等旧路径
// 与 `freehand_server::control::…` 等公开路径保持不变；HTTP 路由与 PTY 进程树留在本 crate。
pub use freehand_control::{control, html_preview, hub, r#static, runtime, sse};

pub mod http;
pub mod pty;
mod pty_host;
pub mod serve;
pub mod server;

pub use freehand_control::hub::{Hub, ServerConfig};
pub use serve::{build_id, BoundServer};
pub use server::router;
