//! Everything the runtime does around a session rather than inside it: snapshots of the working tree, export of a
//! conversation, MCP servers, and the workbench actions the page calls.
//!
//! Ported from `snapshots.py`, `export.py`, `mcp.py` and `workbench.py`. The snapshot layer is the subtle one: it
//! keeps a private git directory whose `alternates` point at the project's objects, and it decides changes by
//! **author attribution**, not by comparing timestamps (`docs/06-impl-extras.md` §1.8.1).

pub mod catalog;
pub mod export;
pub mod gitflow;
pub mod http_client;
pub mod limits;
pub mod mcp;
pub mod metadata;
pub mod meter;
pub mod snapshots;
pub mod workbench;

/// Errors these modules share, because the workbench envelope has to classify them the same way.
#[derive(Debug, thiserror::Error)]
pub enum ExtrasError {
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Git(String),
    /// 0.1.4 `SnapshotConflict`: someone changed the same lines a turn changed. Nothing was restored.
    #[error("{} changed after the agent edited them, in the same places. Nothing was restored, so those changes are kept.", .0.join(", "))]
    Conflict(Vec<String>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
