//! `snapshot_gc.py` (0.2.1): snapshot maintenance is owned by [`freehand_session::snapshot_gc`], which `freehand gc`
//! also calls; this module is the workbench-side name for the same implementation, so the two crates cannot drift.
//!
//! The on-disk names (`<home>/snapshots/<name>-<hash>`, `refs/freehand/<commit>`) and the git command line stay
//! upstream's `snapshots.py` / `snapshot_gc.py`. [`crate::snapshots::finish`] schedules the daily sweep through
//! [`schedule`].

pub use freehand_session::snapshot_gc::{
    git_available, maintain, maintain_with, schedule, DAY, MAX_CHECKPOINTS, MAX_TURN_BYTES, MIN_FREE_BYTES, PIN,
    RETENTION_DAYS,
};
