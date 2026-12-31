//! The control plane shared by `freehand-server` (the HTTP backend) and `freehand-cli` (the terminal/ACP front
//! ends): session controllers, the hub, the SSE log, transcript/export adapters and the HTML preview origin.
//!
//! It carries no HTTP routes and no pseudo-terminal process tree (both stay in `freehand-server`, which re-exports
//! these modules so every `crate::hub::…`-style path there keeps working). The one coupling that remains — the hub
//! asking the PTY table whether terminals are running or closing them — goes through [`terminals`], a host hook the
//! PTY layer installs.

pub mod control;
pub mod html_preview;
pub mod http {
    pub mod blocking;
    pub mod reply;
}
pub mod hub;
mod hub_evict;
pub mod runtime;
pub mod shells;
pub mod sse;
pub mod r#static;
pub mod terminals;

pub use hub::{Hub, ServerConfig};
