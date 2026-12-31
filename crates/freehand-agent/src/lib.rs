//! The turn loop and everything it persists.
//!
//! Ported from `src/freehand/runtime/agent.py`. The rule this crate lives under is the same as everywhere else: the
//! bytes on disk and the bytes the model sees must equal what the Python runtime writes. That makes the write order
//! part of the interface — see `docs/06-impl-agentloop.md` §2, where each ordering mistake is shown producing a
//! specific, observable corruption.

pub mod agent;

pub use agent::load_prompt;
pub mod bash;
pub mod compaction;
mod failover;
pub mod failure_text;
pub mod hooks;
pub mod item;
pub mod journal;
pub mod meta;
pub mod meta_guard;
pub mod progress;
pub mod questions;
pub mod send_client;
pub mod statusline;
pub mod subtask;
pub mod transcript;
pub mod turn;
pub mod user_input;

pub use transcript::{save_transcript, write_json, TranscriptStore};

/// `transcript.json` and the state files beside it.
pub const TRANSCRIPT: &str = "transcript.json";
pub const META: &str = "meta.json";

/// The state directory inside a session: `session/.state` (`agent.Agent`).
///
/// `meta.json`, `transcript.last_good.json` and `last_error.txt` all live here, not in the session root. Reading
/// them from the root silently loses every counter of a session written by the Python runtime, and makes a revert
/// unable to find the copy it is supposed to restore.
pub fn state_dir(root: &std::path::Path) -> std::path::PathBuf {
    root.join(".state")
}

/// `session/.state/meta.json`.
pub fn meta_path(root: &std::path::Path) -> std::path::PathBuf {
    state_dir(root).join(META)
}

/// `session/.state/last_error.txt`.
pub fn last_error_path(root: &std::path::Path) -> std::path::PathBuf {
    state_dir(root).join("last_error.txt")
}
