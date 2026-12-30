//! Everything the runtime does around a session rather than inside it: snapshots of the working tree, export of a
//! conversation, MCP servers, and the workbench actions the page calls.
//!
//! Ported from `snapshots.py`, `export.py`, `mcp.py` and `workbench.py`. The snapshot layer is the subtle one: it
//! keeps a private git directory whose `alternates` point at the project's objects, and it decides changes by
//! **author attribution**, not by comparing timestamps (`docs/06-impl-extras.md` §1.8.1).

pub mod catalog;
pub mod export;
pub mod gitflow;
pub mod gitpaths;
pub mod http_client;
pub mod limits;
pub mod mcp;
pub mod metadata;
pub mod meter;
pub mod snapshot_gc;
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
    /// 0.2.1 `SnapshotLimit`: a snapshot is refused before anything is half saved (the per-turn byte budget or the
    /// free disk space). A kind of `SnapshotError`, so `checkpoint` reports it the way it reports any other.
    #[error("{0}")]
    Limit(String),
    /// 0.1.4 `SnapshotConflict`: someone changed the same lines a turn changed. Nothing was restored.
    #[error("{} changed after the agent edited them, in the same places. Nothing was restored, so those changes are kept.", .0.join(", "))]
    Conflict(Vec<String>),
    /// 0.2.0 `SnapshotBlocked` (#1025/#1033): files that could not be put back afterwards sit where a file is to
    /// return. Nothing was restored, forced or not: the person moves them away first.
    #[error("{}", blocked_message(.0))]
    Blocked(Vec<String>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// `snapshots.SnapshotBlocked.__init__`: the sentence the page shows, with at most ten paths named.
pub fn blocked_message(paths: &[String]) -> String {
    let shown = paths.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    let shown = if paths.len() > 10 {
        format!("{shown} and {} more", paths.len() - 10)
    } else {
        shown
    };
    let many = paths.len() > 1;
    format!(
        "{shown} {} in the way of {} the agent removed, and {} files that could not be put back afterwards. \
         Nothing was restored. Move {} somewhere else, then try again.",
        if many { "are" } else { "is" },
        if many { "files" } else { "a file" },
        if many { "hold" } else { "holds" },
        if many { "them" } else { "it" },
    )
}
