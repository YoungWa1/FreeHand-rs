//! Working-tree snapshots: a private git directory per workdir, used for `/diff`, `/undo` and change attribution.
//!
//! Ported from `snapshots.py` (whole file, 352 lines). Everything the person can see is a contract with the Python
//! runtime, so this keeps its on-disk names, its git command line and its commit identity:
//!
//! * the private repository is `<home>/snapshots/<workdir name>-<sha256(resolved path)[:16]>`
//!   (`snapshots.SnapshotError`; the name is built by [`freehand_session::paths::snapshot_store`] so both runtimes agree),
//!   and a session from before the shared store keeps `<session>/snapshots.git` (`:53-54`);
//! * every git call carries `-c core.fsmonitor=false -c core.quotePath=false --git-dir=… --work-tree=…` and the
//!   identity `user.name=freehand`, `user.email=freehand@localhost`, `commit.gpgsign=false` (`:31-33`, `:89-96`);
//! * the repository never writes to the project: it only borrows the project's object store through
//!   `objects/info/alternates` (`:128-140`), and the project's own `.gitignore` decides what is left out;
//! * `safe_changes` decides by **author attribution**, not by comparing timestamps (`docs/06-impl-extras.md`
//!   §1.8.1): a checkpoint without an `end` boundary is refused, and another session overlapping the same folder
//!   in the same window is refused.
//!
//! `snapshots.Snapshots.checkpoint` takes a **cross-process** repository lock (`fcntl.flock` on Unix) and falls back to a
//! thread lock only when the OS cannot provide one. The port keeps both halves: [`std::sync::Mutex`] inside the
//! process and `freehand_core::lock::acquire_ordered` on `<git dir>/freehand.lock` across processes, because the CLI
//! and the web server snapshot the same workdir at the same time. The lock also makes the `index.lock` cleanup in
//! [`checkpoint`] safe: clearing a lock another process holds would defeat git's own exclusion.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use freehand_session::paths;

use crate::gitpaths;
use crate::ExtrasError;

mod left_out;
mod limits;
mod plan;
mod retained;
mod stage;
pub use limits::{DOWNLOAD_SUFFIXES, LEFT_OUT, MAX_FILE_BYTES, MAX_TURN_BYTES, MIN_FREE_BYTES};
pub(crate) use retained::retained;

#[cfg(test)]
mod tests;

/// `TIMEOUT_S` (`snapshots.TIMEOUT_S`): one git call may take this long before it is killed.
pub const TIMEOUT_S: u64 = 30;
/// `TOOL_WAIT_S` (`snapshots.TOOL_WAIT_BY_SYSTEM`): how long a first command waits for the files' snapshot before
/// it runs without one. Starting git and walking a folder take longer on Windows, where two seconds sometimes got
/// no snapshot at all (#1056).
pub const TOOL_WAIT_S: f64 = if cfg!(windows) { 5.0 } else { 2.0 };
/// `SKIPPED` (`snapshots.SKIPPED`): why undo is off for the turn whose snapshot wait ran out.
pub const SKIPPED: &str = "File snapshot timed out. File changes from this turn cannot be undone.";
/// `MAX_CHECKPOINTS` (`snapshots.MAX_CHECKPOINTS`, 0.2.1): the newest checkpoints a session keeps.
pub const MAX_CHECKPOINTS: usize = 100;
/// `RETENTION_DAYS` (`snapshots.RETENTION_DAYS`, 0.2.1): idle days after which a session's checkpoints expire.
pub const RETENTION_DAYS: f64 = 30.0;
/// `ALWAYS_LEFT_OUT` (`:29-30`), written to the private repository's `info/exclude` when it is created.
///
/// This is the list upstream actually has. `target/`, `build/`, `dist/` and `.git/` are **not** in it: the project's
/// own `.gitignore` covers build output, and git never adds `.git/` to a work tree. Adding them here would diverge
/// from the reference (and from the fixtures).
pub const ALWAYS_LEFT_OUT: [&str; 10] = [
    "node_modules/",
    ".venv/",
    "venv/",
    "__pycache__/",
    "*.pyc",
    ".mypy_cache/",
    ".pytest_cache/",
    ".ruff_cache/",
    ".tox/",
    ".DS_Store",
];

/// The default unified-diff cap `control.changes` asks for (`control.Controller.changes`, `snapshots.Snapshots.diff`).
pub const MAX_PATCH_CHARS: usize = 400_000;

/// One row of `<session>/snapshots.json` (`snapshots.Snapshots.checkpoint`, snapshots.Snapshots._borrow_objects).
///
/// `end` is the commit recorded when the turn finished, and `end_time` when that happened. Both are absent until
/// `finish` runs, which is exactly the state `safe_changes` refuses to reason about.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Checkpoint {
    pub commit: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub time: f64,
    #[serde(default)]
    pub owner: String,
    /// `bytes` (`snapshots.Snapshots.checkpoint`, 0.2.1): what the checkpoint's scan read, so the closing diff of the
    /// same turn shares one [`MAX_TURN_BYTES`] budget. Absent on checkpoints from before 0.2.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<f64>,
}

/// A file that differs between two commits, as `(status, path)` (`snapshots.Snapshots._leave_out_large`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub status: String,
    pub path: String,
}

/// One file's planned version: an object in a commit, or merged bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    Object(String, String),
    Bytes(Vec<u8>),
}

/// One file in a 0.1.4 restore plan (`snapshots.Snapshots.restore`): `how` is restore/kept/conflict.
#[derive(Debug, Clone)]
pub struct Step {
    pub path: String,
    pub how: String,
    pub result: Option<Version>,
    pub source: String,
}

static NEXT_MERGE: AtomicU64 = AtomicU64::new(0);
/// The snapshot repository for a working directory, shared by every session working in it.
pub struct Store {
    /// The private git directory (`--git-dir`). Never the project's `.git`.
    pub dir: PathBuf,
    /// The folder snapshotted (`--work-tree`).
    pub workdir: PathBuf,
    /// `<session>/snapshots.json` — this session's own checkpoints, not the shared repository's.
    pub index: PathBuf,
    /// How many files `_leave_out_large` has excluded so far (`snapshots.Snapshots._leave_out_large`); only diagnostics.
    pub left_out: AtomicU64,
    /// `self.disabled` (`:57-62`, `:184`): why undo is off, or `None`.
    disabled: Mutex<Option<String>>,
    /// A home/root workdir or missing git is permanently disabled. A one-off winrun or timeout is retryable.
    permanently_disabled: AtomicBool,
    /// Timeout streaks; the second one disables undo for this session (`snapshots.Snapshots.undo`, 0.1.5).
    consecutive_timeouts: AtomicU32,
    /// `self.lock` (`:58`): one git at a time from this process; see the module note for the cross-process half.
    lock: Mutex<()>,
    /// Checkpoint call order: `next` is the next ticket handed out, `served` the last one finished. A checkpoint
    /// started while an earlier one runs waits for it (`snapshots.Snapshots.checkpoint_async`'s `after` event).
    order: Mutex<CheckpointOrder>,
    order_ready: Condvar,
    /// The commit [`begin`] recorded, so `finish` has something to close.
    last: Mutex<Option<String>>,
    /// 0.1.4 `overwritten`: `(commit, paths)` a forced rewind replaced, for `put_back()`.
    overwritten: Mutex<Option<(String, Vec<String>)>>,
    /// `_private` (0.2.1): FREEHAND_HOME relative to the workdir when the workdir contains it; never staged.
    private: Option<PathBuf>,
    /// `_scope` (0.2.1): `-- :(exclude,literal)<private>` when [`Store::private`] is set.
    scope: Vec<String>,
    /// `_left_out_at` (0.2.1): the paths each checkpoint message lists as left out, read once per commit.
    left_out_at: Mutex<BTreeMap<String, BTreeSet<String>>>,
    /// How long [`Store::guard`] waits for the cross-process `freehand.lock`: `TIMEOUT_S` in production, short in
    /// tests that check the fail-closed timeout.
    lock_wait: Duration,
}
#[derive(Debug, Default)]
struct CheckpointOrder {
    next: u64,
    served: u64,
}
/// Releases a checkpoint ticket when the checkpoint returns, so the next queued checkpoint can start.
struct Ticket<'a> {
    store: &'a Store,
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let mut order = self.store.order.lock().unwrap_or_else(|e| e.into_inner());
        order.served += 1;
        self.store.order_ready.notify_all();
    }
}

mod api;
mod git;
mod ops;
mod store;
mod util;
mod worker;

pub use api::*;
use git::*;
use util::*;
pub use worker::*;

#[cfg(all(test, unix))]
mod added_symlink_tests {
    use super::*;

    #[test]
    fn removing_an_added_symlink_to_a_directory_unlinks_the_link_not_the_target() {
        let root = std::env::temp_dir().join(format!("fh-snapshot-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let target = root.join("real-dir");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "important").unwrap();
        let link = root.join("link-to-dir");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        remove_added_path(&link).expect("unlink the directory symlink, not rmdir it");
        assert!(fs::symlink_metadata(&link).is_err(), "the link is gone");
        assert_eq!(
            freehand_core::fsutil::read_text(target.join("keep.txt")).unwrap(),
            "important"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
