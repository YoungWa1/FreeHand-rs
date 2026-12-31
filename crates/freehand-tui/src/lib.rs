//! The interactive terminal interface.
//!
//! Ported from `ui.py` and `tui.py`. The two files are one system: `tui.py` keeps a screen of lines with a viewport,
//! and `ui.py` decides what those lines say. The hard part is not drawing — it is that a running command must be
//! *replaced* when it finishes rather than appended after, so the screen never shows both "Running …" and the
//! finished output (`docs/06-impl-tui.md` §1.1).

pub mod app;
pub mod ask;
pub mod brand;
pub mod clipboard;
pub mod commands;
pub mod event_kind;
pub mod files;
pub mod history;
pub mod input;
pub mod layout;
pub mod link;
pub mod log;
pub mod render;
pub mod sanitize;
pub mod selection;
pub mod terminal_input;
pub mod theme;

pub use log::LogState;
pub use render::Renderer;

/// The terminal crate this workspace already depends on, re-exported so the CLI driver (`freehand-cli/src/tui.rs`)
/// uses the same version for raw mode and the window size without adding a second dependency edge of its own.
pub use crossterm;
