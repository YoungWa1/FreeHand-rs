//! Where sessions live, what a session is, and how two processes avoid stepping on each other.
//!
//! Ported from `session.py` and `control.py`'s lock helpers. The on-disk layout is a contract: the Python runtime,
//! the CLI, the web backend and the desktop shell all read the same `~/.freehand/` tree, so a path built here must
//! match the one built there, down to the slug format and the `.state/` subdirectory.

pub mod config;
pub mod console;
pub mod gc;
pub mod info;
pub mod lock;
pub mod models;
pub mod paths;
pub mod presets;
mod py;
pub mod session_search;
pub mod settings;
pub mod sidebar;
pub mod skills;
pub mod snapshot_gc;
pub mod stamp;
pub mod store;
pub mod transcript;

pub use paths::{home, sessions_dir};
pub use store::{Session, SessionMeta};
