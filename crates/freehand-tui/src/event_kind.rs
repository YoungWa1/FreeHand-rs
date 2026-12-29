//! Re-exported from the shared core crate: the event-name table is also used by the headless runner and the
//! diagnostics reader, so it no longer pulls the terminal crate into those builds.
pub use freehand_core::event_kind::*;
