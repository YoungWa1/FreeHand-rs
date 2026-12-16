//! Transcript persistence: the five primitives of `docs/06-impl-agentloop.md` §2.1.
//!
//! The implementation moved to [`freehand_session::transcript`]: it is session state, and keeping it here made every
//! caller that only lists or forks a session (the CLI's `sessions`, the web backend, `session::store::fork`) link the
//! provider/network stack. Nothing about it is turn-loop specific — it reads and writes `transcript.json`,
//! `meta.json` and `transcript.last_good.json` and never calls the model.
//!
//! This module is a pure re-export, so `freehand_agent::transcript::py_dumps_indent`,
//! `freehand_agent::transcript::save_transcript`, `freehand_agent::TranscriptStore` and the rest keep their names,
//! signatures and ordering guarantees for every existing caller.

pub use freehand_session::transcript::*;
