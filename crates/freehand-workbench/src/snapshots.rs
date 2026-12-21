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

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use freehand_session::paths;

use crate::ExtrasError;

/// `TIMEOUT_S` (`snapshots.TIMEOUT_S`): one git call may take this long before it is killed.
pub const TIMEOUT_S: u64 = 30;
/// `MAX_FILE_BYTES` (`:28`): bigger files are left out for good, so undo never mistakes one for a new file.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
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
/// The longest `git add -- <paths>` argument list this port builds before it falls back to `git add -A`.
///
/// A Windows command line is limited to 32,767 characters and the fixed trailers (`--git-dir`, `--work-tree`, the
/// identity `-c` pairs) already take a few hundred, so a path list that would not fit keeps the original whole-tree
/// add instead of failing: a checkpoint that cannot be taken would switch undo off for the session.
const MAX_ADD_ARGV_CHARS: usize = 20_000;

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

impl Store {
    /// Why snapshots are off, if they are (`snapshots.store_for`).
    pub fn disabled_reason(&self) -> Option<String> {
        self.disabled.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The commit the last checkpoint made, if any.
    pub fn last_commit(&self) -> Option<String> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The checkpoints this session recorded (`snapshots.Snapshots._check_restore.unreadable`): an unreadable index is an empty one.
    pub fn entries(&self) -> Result<Vec<Checkpoint>, ExtrasError> {
        let text = match fs::read_to_string(&self.index) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        match serde_json::from_str::<Vec<Checkpoint>>(&text) {
            Ok(entries) => Ok(entries),
            Err(_) => {
                // Keep the unreadable list before treating it as empty (X E2): the next save would otherwise
                // silently replace every checkpoint in it.
                let backup = self.index.with_extension("json.corrupt");
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(&self.index, &backup);
                Ok(Vec::new())
            }
        }
    }

    /// One git call at a time for this repository: the process-wide mutex, then the OS-level lock.
    ///
    /// The file lock waits as long as a git call may take (`TIMEOUT_S`) and is skipped if the OS refuses it, so a
    /// sandbox that cannot create the lock file degrades to the old behaviour instead of failing the checkpoint.
    fn guard(&self) -> Guard<'_> {
        let process = self.lock.lock().unwrap_or_else(|error| error.into_inner());
        // A disabled store has no repository yet and must not create one (`snapshots.TIMEOUT_S`: a home/root workdir
        // is refused before any git runs), so the lock file only appears beside a repository that already exists.
        // The first checkpoint creates both under the process-wide mutex, which is enough while nothing is on disk.
        let file = if self.dir.is_dir() {
            freehand_core::lock::acquire_ordered(
                freehand_core::lock::LockKind::Home,
                &self.dir.join("freehand.lock"),
                freehand_core::lock::LockTimeouts {
                    wait: Duration::from_secs(TIMEOUT_S),
                    ..freehand_core::lock::DEFAULT_TIMEOUTS
                },
            )
            .ok()
        } else {
            None
        };
        Guard {
            _process: process,
            _file: file,
        }
    }

    fn owner(&self) -> String {
        self.index
            .parent()
            .and_then(|dir| dir.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// `_save` (`snapshots.Snapshots.entries`): `json.dumps(entries, indent=1) + "\n"`, keys in insertion order.
    fn save(&self, entries: &[Checkpoint]) -> Result<(), ExtrasError> {
        if let Some(parent) = self.index.parent() {
            fs::create_dir_all(parent)?;
        }
        // Atomic replace (X E2): a crash during the rewrite must leave the previous checkpoint list, not half a file.
        freehand_core::fsutil::write_atomic_unique(&self.index, render_entries(entries).as_bytes())?;
        Ok(())
    }

    /// `_git` (`snapshots.Snapshots._git`): the same trailers, the same 30 s budget, the same error text.
    fn git(&self, args: &[String], check: bool) -> Result<String, ExtrasError> {
        // `_locked` creates the repository directory before every call (`snapshots.Snapshots._git`).
        fs::create_dir_all(&self.dir)?;
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.quotePath=false")
            .arg(format!("--git-dir={}", self.dir.display()))
            .arg(format!("--work-tree={}", self.workdir.display()))
            .arg("-c")
            .arg("user.name=freehand")
            .arg("-c")
            .arg("user.email=freehand@localhost")
            .arg("-c")
            .arg("commit.gpgsign=false");
        for arg in args {
            command.arg(arg);
        }
        command
            .current_dir(&self.workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // `snapshots.ignores_case`: every `GIT_*` variable is dropped so a caller's environment cannot retarget the repo.
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        let out = run(command, Duration::from_secs(TIMEOUT_S))?;
        if check && out.code != Some(0) {
            // `(out.stderr or out.stdout).strip()[:500]` — empty only, whitespace is not empty.
            let text = if out.stderr.is_empty() {
                &out.stdout
            } else {
                &out.stderr
            };
            return Err(ExtrasError::Git(take_chars(text.trim(), 500)));
        }
        Ok(out.stdout)
    }

    /// A git call run in the folder itself, without `--git-dir` (`snapshots.Snapshots._locked`).
    fn git_discover(&self, args: &[String]) -> Result<Option<String>, ExtrasError> {
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.quotePath=false");
        for arg in args {
            command.arg(arg);
        }
        command
            .current_dir(&self.workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        let out = run(command, Duration::from_secs(TIMEOUT_S))?;
        Ok((out.code == Some(0)).then_some(out.stdout))
    }

    /// `_commit` (`snapshots.Snapshots._commit`): initialise once, leave large files out, commit even when nothing changed.
    fn commit_message(&self, message: &str) -> Result<String, ExtrasError> {
        if !self.dir.join("HEAD").exists() {
            self.git(&["init".into(), "-q".into()], true)?;
            fs::create_dir_all(self.dir.join("info"))?;
            append(
                &self.dir.join("info").join("exclude"),
                &(ALWAYS_LEFT_OUT.join("\n") + "\n"),
            )?;
            fs::write(
                self.dir.join("workdir"),
                format!("{}\n", resolve(&self.workdir).display()),
            )?;
            self.borrow_objects()?;
        }
        let untracked = self.leave_out_large()?;
        self.stage(&untracked)?;
        self.git(
            &[
                "commit".into(),
                "-q".into(),
                "--allow-empty".into(),
                "--no-verify".into(),
                "-m".into(),
                message.to_string(),
            ],
            true,
        )?;
        let head = self.git(&["rev-parse".into(), "HEAD".into()], true)?;
        Ok(head.trim().to_string())
    }

    /// Stage what `git add -A` (`snapshots.Snapshots._locked`) stages, without walking the whole work tree for it.
    ///
    /// `add -A` pays for the entire tree on every checkpoint: in a repository with a hundred thousand files it reads
    /// all of them to discover the handful that changed. The same index comes from two narrower calls:
    ///
    /// * `git add -u` stages every tracked file that was modified or deleted. It works from the index and never reads
    ///   a directory, so files the snapshot already knows about stay off the per-call cost;
    /// * the untracked files were already enumerated by [`Store::leave_out_large`] (`git ls-files --others
    ///   --exclude-standard`, the same listing `add -A` runs internally), so they are handed over by name with
    ///   `git add -- <paths>` instead of being discovered a second time.
    ///
    /// `--literal-pathspecs` keeps git from reading a file name that contains `*` or `[` as a pattern: the paths come
    /// from git's own output and must be taken exactly as printed. Together the two calls stage exactly what `add -A`
    /// stages, so the commit content — and therefore what `/undo` can restore — does not change.
    ///
    /// Two cases keep the original `add -A`: a path list that would not fit on one command line (the first checkpoint
    /// of a large tree, where every file is untracked), and a path-limited add that git refuses (a file can vanish
    /// between the listing and the add). The whole-tree add is the safe fallback, not an optimisation.
    fn stage(&self, untracked: &[String]) -> Result<(), ExtrasError> {
        let chars: usize = untracked.iter().map(|path| path.len() + 1).sum();
        if chars > MAX_ADD_ARGV_CHARS {
            self.git(&["add".into(), "-A".into()], true)?;
            return Ok(());
        }
        self.git(&["add".into(), "-u".into()], true)?;
        if untracked.is_empty() {
            return Ok(());
        }
        let mut args = vec!["--literal-pathspecs".into(), "add".into(), "--".into()];
        args.extend(untracked.iter().cloned());
        if self.git(&args, true).is_err() {
            self.git(&["add".into(), "-A".into()], true)?;
        }
        Ok(())
    }

    /// `_borrow_objects` (`snapshots.Snapshots._borrow_objects`): read the project's objects instead of storing a second copy.
    ///
    /// Only the path is written, into *our* `objects/info/alternates`; the project's repository, index and branches
    /// are never touched. A folder that is not a git repository simply gets no alternates.
    fn borrow_objects(&self) -> Result<(), ExtrasError> {
        let common = match self.git_discover(&["rev-parse".into(), "--git-common-dir".into()]) {
            Ok(Some(out)) => out,
            _ => return Ok(()),
        };
        let common = common.trim();
        if common.is_empty() {
            return Ok(());
        }
        let base = if Path::new(common).is_absolute() {
            PathBuf::from(common)
        } else {
            self.workdir.join(common)
        };
        let objects = resolve(&base).join("objects");
        if objects.is_dir() && resolve(&objects) != resolve(&self.dir.join("objects")) {
            fs::create_dir_all(self.dir.join("objects").join("info"))?;
            fs::write(
                self.dir.join("objects").join("info").join("alternates"),
                format!("{}\n", objects.display()),
            )?;
        }
        Ok(())
    }

    /// `_leave_out_large` (`snapshots.Snapshots._leave_out_large`): files bigger than 1 MiB that are not snapshotted yet are
    /// excluded for good, so a later undo cannot mistake one for a file the turn added.
    ///
    /// Returns the untracked files that survive the cut — the ones `add -A` would stage — so [`Store::stage`] can
    /// name them on its `git add` command line. A file whose metadata cannot be read has vanished since the listing
    /// and is left out of both lists: there is nothing of it left to stage.
    fn leave_out_large(&self) -> Result<Vec<String>, ExtrasError> {
        let listed = self.git(
            &[
                "ls-files".into(),
                "--others".into(),
                "--exclude-standard".into(),
                "-z".into(),
            ],
            true,
        )?;
        let mut big = Vec::new();
        let mut keep = Vec::new();
        for path in listed.split('\0').filter(|path| !path.is_empty()) {
            match fs::metadata(self.workdir.join(path)) {
                Ok(meta) if meta.len() > MAX_FILE_BYTES => big.push(path.to_string()),
                Ok(_) => keep.push(path.to_string()),
                Err(_) => {}
            }
        }
        if !big.is_empty() {
            let mut text = String::new();
            for path in &big {
                text.push('/');
                text.push_str(&literal(path));
                text.push('\n');
            }
            append(&self.dir.join("info").join("exclude"), &text)?;
        }
        self.left_out.fetch_add(big.len() as u64, Ordering::SeqCst);
        Ok(keep)
    }

    /// `_remove` (`snapshots.Snapshots._remove`): remove a path a turn added, without following a link, and prune
    /// the empty parents it leaves behind.
    fn remove(&self, path: &str) -> Result<(), ExtrasError> {
        let target = self.workdir.join(path);
        freehand_core::safepath::remove(&self.workdir, &target)?;
        let mut parent = target.parent().map(Path::to_path_buf);
        while let Some(dir) = parent {
            if dir == self.workdir || is_link_path(&dir) || !dir.is_dir() || dir_has_entries(&dir) {
                break;
            }
            let up = dir.parent().map(Path::to_path_buf);
            fs::remove_dir(&dir)?;
            parent = up;
        }
        Ok(())
    }

    /// `_clear_dir` (`snapshots.Snapshots._clear_dir`): remove a directory in place of a file a restore will check out.
    fn clear_dir(&self, path: &str) -> Result<(), ExtrasError> {
        let target = self.workdir.join(path);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.is_dir() && !freehand_core::safepath::is_link(&meta) {
                freehand_core::safepath::remove(&self.workdir, &target)?;
            }
        }
        Ok(())
    }

    /// `_restore` (`snapshots.Snapshots._check_restore.check`): delete what the turn added, check out what it overwrote, 200 at a time.
    fn restore(&self, commit: &str, changes: Option<Vec<Change>>) -> Result<Vec<Change>, ExtrasError> {
        let changes = match changes {
            Some(changes) => changes,
            None => self.changes_since(commit)?,
        };
        self.check_restore(&changes)?;
        let mut to_checkout: Vec<String> = Vec::new();
        for change in &changes {
            if change.status == "A" {
                self.remove(&change.path)?;
            } else {
                self.clear_dir(&change.path)?;
                to_checkout.push(change.path.clone());
            }
        }
        for chunk in to_checkout.chunks(200) {
            let mut args = vec!["checkout".into(), commit.to_string(), "--".into()];
            args.extend(chunk.iter().map(|path| format!(":(literal){path}")));
            self.git(&args, true)?;
        }
        Ok(changes)
    }

    /// `_check_restore` (`snapshots.Snapshots._check_restore`): a directory the restore would remove must not contain a `.git`
    /// entry. A nested repository is not in the checkpoint (only its gitlink is), so erasing it would lose files and
    /// history the checkpoint cannot give back.
    fn check_restore(&self, changes: &[Change]) -> Result<(), ExtrasError> {
        fn refused(message: String) -> ExtrasError {
            ExtrasError::Refused(message)
        }
        fn check(dir: &Path, workdir: &Path) -> Result<(), ExtrasError> {
            match fs::symlink_metadata(dir.join(".git")) {
                Ok(_) => {
                    let relative = dir
                        .strip_prefix(workdir)
                        .map(|path| path.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
                        .unwrap_or_else(|_| dir.display().to_string());
                    Err(refused(format!(
                        "Cannot restore files: nested Git repository at {relative}. The checkpoint does not contain its files or history. No files were changed; checkpoints were kept. Restore other files individually or use Git for this repository."
                    )))
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    Ok(())
                }
                Err(error) => Err(refused(format!(
                    "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                ))),
            }
        }
        let mut checked: BTreeSet<PathBuf> = BTreeSet::new();
        for change in changes {
            let target = self.workdir.join(&change.path);
            // Every path is checked before anything changes: a link on the way would carry the restore out of the
            // working folder, so the whole restore is refused rather than done in part.
            if freehand_core::safepath::check_within(&self.workdir, &target, false).is_err() {
                return Err(refused(format!(
                    "Cannot restore files: {} is reached through a link or lies outside {}. No files were changed; checkpoints were kept.",
                    change.path,
                    self.workdir.display()
                )));
            }
            for parent in target.as_path().ancestors().skip(1) {
                if parent == self.workdir || !checked.insert(parent.to_path_buf()) {
                    break;
                }
                check(parent, &self.workdir)?;
            }
            let target_is_dir = fs::symlink_metadata(&target)
                .map(|meta| meta.is_dir() && !freehand_core::safepath::is_link(&meta))
                .unwrap_or(false);
            if target_is_dir {
                let mut stack = vec![target];
                while let Some(directory) = stack.pop() {
                    check(&directory, &self.workdir)?;
                    let entries = fs::read_dir(&directory).map_err(|error| {
                        refused(format!(
                            "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                        ))
                    })?;
                    for entry in entries {
                        let entry = entry.map_err(|error| {
                            refused(format!(
                                "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                            ))
                        })?;
                        let kind = entry.file_type().map_err(|error| {
                            refused(format!(
                                "Cannot check restore paths: {error}. No files were changed; checkpoints were kept."
                            ))
                        })?;
                        // Do not follow links: removing a link does not remove the repository it points to.
                        if kind.is_dir() && !kind.is_symlink() {
                            stack.push(entry.path());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `changes_since` (`snapshots.Snapshots.changes_since`): `(status, path)` between `commit` and the files now.
    fn changes_since(&self, commit: &str) -> Result<Vec<Change>, ExtrasError> {
        let now = self.commit_message("now")?;
        let out = self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                commit.to_string(),
                now,
            ],
            true,
        )?;
        Ok(pairs(&out))
    }

    /// A git call whose stdout is bytes (0.1.4 `_blob`): `cat-file blob` must not be round-tripped through UTF-8.
    fn git_bytes(&self, args: &[String], check: bool) -> Result<Vec<u8>, ExtrasError> {
        fs::create_dir_all(&self.dir)?;
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("core.quotePath=false")
            .arg(format!("--git-dir={}", self.dir.display()))
            .arg(format!("--work-tree={}", self.workdir.display()))
            .arg("-c")
            .arg("user.name=freehand")
            .arg("-c")
            .arg("user.email=freehand@localhost")
            .arg("-c")
            .arg("commit.gpgsign=false");
        for arg in args {
            command.arg(arg);
        }
        command
            .current_dir(&self.workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        let (code, out, err) = run_raw(command, Duration::from_secs(TIMEOUT_S))?;
        if check && code != Some(0) {
            return Err(ExtrasError::Git(take_chars(String::from_utf8_lossy(&err).trim(), 500)));
        }
        Ok(out)
    }

    /// `_tree` (`snapshots.Snapshots._tree`): path -> (mode, oid) for those of *paths* the commit has.
    fn tree(&self, commit: &str, paths: &BTreeSet<String>) -> Result<BTreeMap<String, (String, String)>, ExtrasError> {
        let wanted: Vec<String> = paths.iter().cloned().collect();
        let mut found = BTreeMap::new();
        for chunk in wanted.chunks(200) {
            let mut args: Vec<String> = vec![
                "ls-tree".into(),
                "-r".into(),
                "-z".into(),
                "--full-tree".into(),
                commit.into(),
                "--".into(),
            ];
            args.extend(chunk.iter().cloned());
            let out = self.git(&args, true)?;
            for row in out.split(0 as char) {
                let Some((meta, path)) = row.split_once(char::from(9)) else {
                    continue;
                };
                let parts: Vec<&str> = meta.split(' ').collect();
                if parts.len() < 3 {
                    continue;
                }
                found.insert(path.to_string(), (parts[0].to_string(), parts[2].to_string()));
            }
        }
        Ok(found)
    }

    fn blob(&self, oid: &str) -> Result<Vec<u8>, ExtrasError> {
        self.git_bytes(&["cat-file".into(), "blob".into(), oid.to_string()], true)
    }

    /// `_text`: the bytes of a version when lines can be merged; absent, binary, a link or a submodule give `None`.
    fn version_text(&self, version: &Option<Version>) -> Result<Option<Vec<u8>>, ExtrasError> {
        match version {
            None => Ok(None),
            Some(Version::Object(mode, oid)) if mode == "100644" || mode == "100755" => {
                let data = self.blob(oid)?;
                Ok((!data.contains(&0)).then_some(data))
            }
            Some(Version::Object(_, _)) => Ok(None),
            Some(Version::Bytes(data)) => Ok((!data.contains(&0)).then(|| data.clone())),
        }
    }

    /// `_merge` (`snapshots.Snapshots._merge`): *ours* with base->theirs applied, or `None` when they overlap.
    fn merge_text(
        &self,
        ours: &Option<Version>,
        base: &Option<Version>,
        theirs: &Option<Version>,
    ) -> Result<Option<Vec<u8>>, ExtrasError> {
        let (Some(ours), Some(base), Some(theirs)) = (
            self.version_text(ours)?,
            self.version_text(base)?,
            self.version_text(theirs)?,
        ) else {
            return Ok(None);
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "freehand-merge-{}-{}-{nanos}",
            std::process::id(),
            NEXT_MERGE.fetch_add(1, Ordering::SeqCst)
        ));
        // Exclusive create with an unpredictable name (X E14): a predictable directory in a shared temp could be
        // pre-created (or planted as a symlink) by another user and redirect the three writes.
        fs::create_dir(&dir)?;
        let names = ["current", "turn-end", "turn-start"];
        for (name, data) in names.iter().zip([&ours, &base, &theirs]) {
            fs::write(dir.join(name), data)?;
        }
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("merge-file")
            .arg("-p")
            .arg(dir.join("current"))
            .arg(dir.join("turn-end"))
            .arg(dir.join("turn-start"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let result = run_raw(command, Duration::from_secs(TIMEOUT_S));
        let _ = fs::remove_dir_all(&dir);
        match result {
            Ok((Some(0), out, _)) => Ok(Some(out)),
            _ => Ok(None),
        }
    }

    /// `_apply` (`snapshots.Snapshots._apply`): write the plan, refusing overlaps unless `force`.
    fn apply_plan(&self, now: &str, steps: &[Step], force: bool) -> Result<Vec<Change>, ExtrasError> {
        let conflicts: Vec<String> = steps
            .iter()
            .filter(|step| step.how == "conflict")
            .map(|step| step.path.clone())
            .collect();
        if !conflicts.is_empty() && !force {
            return Err(ExtrasError::Conflict(conflicts));
        }
        let paths: BTreeSet<String> = steps.iter().map(|step| step.path.clone()).collect();
        let current = self.tree(now, &paths)?;
        let changes: Vec<Change> = steps
            .iter()
            .map(|step| Change {
                status: if !current.contains_key(&step.path) {
                    "D"
                } else if step.result.is_none() {
                    "A"
                } else {
                    "M"
                }
                .to_string(),
                path: step.path.clone(),
            })
            .collect();
        // `snapshots.Snapshots.preview_restore_to`: a directory replacement must not erase a nested repository's files/history.
        self.check_restore(&changes)?;
        let mut checkouts: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for step in steps {
            let target = self.workdir.join(&step.path);
            match &step.result {
                None => {
                    self.remove(&step.path)?;
                }
                Some(Version::Bytes(data)) => {
                    self.clear_dir(&step.path)?;
                    freehand_core::safepath::write_bytes(&self.workdir, &target, data)?;
                }
                Some(Version::Object(_, _)) => {
                    self.clear_dir(&step.path)?;
                    checkouts
                        .entry(step.source.clone())
                        .or_default()
                        .push(step.path.clone());
                }
            }
        }
        for (source, paths) in checkouts {
            for chunk in paths.chunks(200) {
                let mut args = vec!["checkout".into(), source.clone(), "--".into()];
                args.extend(chunk.iter().map(|path| format!(":(literal){path}")));
                self.git(&args, true)?;
            }
        }
        *self.overwritten.lock().unwrap_or_else(|e| e.into_inner()) = if conflicts.is_empty() {
            None
        } else {
            Some((now.to_string(), conflicts))
        };
        Ok(changes)
    }

    /// `plan` (`snapshots.Snapshots.entries`): what going back before *entries* does to each file.
    ///
    /// `None` for checkpoints recorded before 0.1.4 (no turn-end boundary): their original semantics are retained.
    fn plan(&self, entries: &[Checkpoint]) -> Result<Option<(String, Vec<Step>)>, ExtrasError> {
        if entries.is_empty() || entries.iter().any(|entry| entry.end.is_none()) {
            return Ok(None);
        }
        let first = entries[0].clone();
        let last = entries[entries.len() - 1].clone();
        self.refuse_overlapping_sessions(entries, first.time, last.end_time.unwrap_or(f64::INFINITY))?;

        let mut owned: BTreeSet<String> = BTreeSet::new();
        for entry in entries {
            let end = entry.end.clone().unwrap_or_default();
            let out = self.git(
                &[
                    "diff".into(),
                    "--name-status".into(),
                    "--no-renames".into(),
                    "-z".into(),
                    entry.commit.clone(),
                    end,
                ],
                true,
            )?;
            for change in pairs(&out) {
                owned.insert(change.path);
            }
        }
        let now = self.commit_message("before safe restore")?;
        let mut trees: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
        let mut commits: BTreeSet<String> = BTreeSet::new();
        commits.insert(now.clone());
        for entry in entries {
            commits.insert(entry.commit.clone());
            if let Some(end) = &entry.end {
                commits.insert(end.clone());
            }
        }
        for commit in &commits {
            trees.insert(commit.clone(), self.tree(commit, &owned)?);
        }

        let object = |commit: &str, path: &str| {
            trees
                .get(commit)
                .and_then(|tree| tree.get(path))
                .cloned()
                .map(|(m, o)| Version::Object(m, o))
        };
        let mut steps = Vec::new();
        for path in &owned {
            let mut result = object(&now, path);
            let mut how = "restore";
            let mut source = now.clone();
            for entry in entries.iter().rev() {
                let end = entry.end.clone().unwrap_or_default();
                let before = object(&entry.commit, path);
                let after = object(&end, path);
                if before == after {
                    continue;
                }
                if result == after {
                    result = before;
                    source = entry.commit.clone();
                    continue;
                }
                match self.merge_text(&result, &after, &before)? {
                    Some(merged) => {
                        result = Some(Version::Bytes(merged));
                        how = "kept";
                    }
                    None => {
                        how = "conflict";
                        source = first.commit.clone();
                        result = object(&first.commit, path);
                        break;
                    }
                }
            }
            let now_version = object(&now, path);
            let unchanged = result == now_version
                || match (&result, &now_version) {
                    (Some(Version::Bytes(bytes)), Some(version)) => {
                        self.version_text(&Some(version.clone()))?.as_deref() == Some(bytes.as_slice())
                    }
                    _ => false,
                };
            if !unchanged {
                steps.push(Step {
                    path: path.clone(),
                    how: how.to_string(),
                    result,
                    source,
                });
            }
        }
        Ok(Some((now, steps)))
    }

    /// `diff` (`snapshots.Snapshots.diff`) without the lock, so the callers that already hold it can use it.
    fn diff_report(&self, commit: &str, to: Option<&str>, max_chars: usize, path: &str) -> Result<Value, ExtrasError> {
        let narrow: Vec<String> = if path.is_empty() {
            Vec::new()
        } else {
            vec!["--".into(), path.to_string()]
        };
        let to = match to {
            Some(to) => to.to_string(),
            None => self.commit_message("now")?,
        };
        let mut status_args = vec![
            "diff".into(),
            "--name-status".into(),
            "--no-renames".into(),
            "-z".into(),
            commit.to_string(),
            to.clone(),
        ];
        status_args.extend(narrow.iter().cloned());
        let status_out = self.git(&status_args, true)?;
        let mut status: BTreeMap<String, String> = BTreeMap::new();
        for change in pairs(&status_out) {
            status.insert(change.path, change.status);
        }
        let mut numstat_args = vec![
            "diff".into(),
            "--numstat".into(),
            "--no-renames".into(),
            "-z".into(),
            commit.to_string(),
            to.clone(),
        ];
        numstat_args.extend(narrow.iter().cloned());
        let numstat = self.git(&numstat_args, true)?;
        let mut files = Vec::new();
        for row in numstat.split('\0').filter(|row| !row.is_empty()) {
            let (added, rest) = row.split_once('\t').unwrap_or((row, ""));
            let (deleted, path) = rest.split_once('\t').unwrap_or((rest, ""));
            if path.is_empty() {
                continue;
            }
            files.push(json!({
                "path": path,
                "status": status.get(path).cloned().unwrap_or_else(|| "M".to_string()),
                "binary": added == "-",
                "added": added.parse::<u64>().unwrap_or(0),
                "deleted": deleted.parse::<u64>().unwrap_or(0),
            }));
        }
        let patch = if max_chars == 0 {
            String::new()
        } else {
            let mut args = vec![
                "diff".into(),
                "--no-renames".into(),
                "--no-color".into(),
                "--no-ext-diff".into(),
                "--unified=3".into(),
                commit.to_string(),
                to.clone(),
            ];
            args.extend(narrow.iter().cloned());
            self.git(&args, true)?
        };
        let cut = patch.chars().count() > max_chars;
        Ok(json!({
            "commit": commit,
            "to": to,
            "files": files,
            "patch": take_chars(&patch, max_chars),
            "cut": cut,
        }))
    }

    /// `safe_changes` (`snapshots.Snapshots._borrow_objects`, §1.8.1): **author attribution**, not a timestamp comparison.
    ///
    /// Returns `Ok(None)` when any entry has no `end` boundary (the caller decides what to say), and refuses with
    /// [`ExtrasError::Refused`] when another session's own checkpoint overlaps this turn in the same folder, or when
    /// a file this turn owned changed again afterwards.
    #[allow(dead_code)] // kept next to `changes`; the callers that need the filtered form are in the page
    fn safe_changes(&self, entries: &[Checkpoint]) -> Result<Option<Vec<Change>>, ExtrasError> {
        if entries.is_empty() || entries.iter().any(|entry| entry.end.is_none()) {
            return Ok(None);
        }
        let first = &entries[0];
        let last = entries[entries.len() - 1].clone();
        let last_end_time = last.end_time.unwrap_or(f64::INFINITY);
        self.refuse_overlapping_sessions(entries, first.time, last_end_time)?;
        let mut owned: BTreeSet<String> = BTreeSet::new();
        for entry in entries {
            let end = entry.end.clone().unwrap_or_default();
            for change in pairs(&self.git(
                &[
                    "diff".into(),
                    "--name-status".into(),
                    "--no-renames".into(),
                    "-z".into(),
                    entry.commit.clone(),
                    end,
                ],
                true,
            )?) {
                owned.insert(change.path);
            }
        }
        let now = self.commit_message("before safe restore")?;
        let mut changed: BTreeSet<String> = BTreeSet::new();
        let last_end = last.end.clone().unwrap_or_default();
        for change in pairs(&self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                last_end,
                now.clone(),
            ],
            true,
        )?) {
            changed.insert(change.path);
        }
        let conflict: Vec<&String> = owned.intersection(&changed).collect();
        if !conflict.is_empty() {
            let listed = conflict
                .iter()
                .take(10)
                .map(|path| path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(ExtrasError::Refused(format!(
                "These files changed after this session's turn: {listed}. Nothing was restored. Review the current \
                 diff first."
            )));
        }
        let out = self.git(
            &[
                "diff".into(),
                "--name-status".into(),
                "--no-renames".into(),
                "-z".into(),
                first.commit.clone(),
                now,
            ],
            true,
        )?;
        Ok(Some(
            pairs(&out)
                .into_iter()
                .filter(|change| owned.contains(&change.path))
                .collect(),
        ))
    }

    /// Step 2-3 of §1.8.1: another session that **owns** its entry (`owner` equals its directory name), whose
    /// commit is not one of ours, and whose window overlaps ours, makes authorship ambiguous.
    ///
    /// An entry whose `owner` disagrees with its directory was not written by that session and is skipped — this is
    /// the part that is attribution rather than a timestamp comparison.
    fn refuse_overlapping_sessions(
        &self,
        entries: &[Checkpoint],
        first_time: f64,
        last_end_time: f64,
    ) -> Result<(), ExtrasError> {
        let Some(root) = self.index.parent().and_then(|dir| dir.parent()) else {
            return Ok(());
        };
        let ours: BTreeSet<&str> = entries.iter().map(|entry| entry.commit.as_str()).collect();
        let mine = resolve(&self.workdir);
        let mut candidates = Vec::new();
        if let Ok(dir) = fs::read_dir(root) {
            for item in dir.flatten() {
                let index = item.path().join("snapshots.json");
                if index == self.index || !index.is_file() {
                    continue;
                }
                candidates.push(index);
            }
        }
        candidates.sort();
        for index in candidates {
            let others: Vec<Checkpoint> = fs::read_to_string(&index)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            let cfg = fs::read_to_string(index.parent().unwrap_or(Path::new(".")).join("config.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .unwrap_or(Value::Null);
            let same_folder = cfg
                .get("workdir")
                .and_then(Value::as_str)
                .map(|workdir| resolve(Path::new(workdir)))
                .unwrap_or_else(|| resolve(Path::new("/")))
                == mine;
            if !same_folder {
                continue;
            }
            let owner = index
                .parent()
                .and_then(|dir| dir.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for other in others {
                if other.owner != owner || ours.contains(other.commit.as_str()) {
                    continue;
                }
                let start = other.time;
                let end = other.end_time.unwrap_or(f64::INFINITY);
                if start < last_end_time && end > first_time {
                    return Err(ExtrasError::Refused(
                        "Another session overlapped this turn in the same folder. Authorship is ambiguous; review \
                         the diff and restore individual changes in Git, or use separate worktrees for parallel work."
                            .to_string(),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Remove a path a turn added, without following a symlink to its target.
///
/// On Unix a symlink (even one pointing at a directory) is unlinked with `remove_file`; `remove_dir` would call
/// `rmdir` on the link and fail with `ENOTDIR`. On Windows a directory symlink/junction must use `remove_dir`, which
/// removes the reparse point itself. The old restore path checked `target.is_dir()` (which follows the link) and used
/// `remove_dir` on every platform, leaving Unix undo half-applied.
#[allow(dead_code)]
fn remove_added_path(target: &Path) -> Result<(), std::io::Error> {
    match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            #[cfg(windows)]
            {
                if target.is_dir() {
                    return fs::remove_dir(target);
                }
            }
            fs::remove_file(target)
        }
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(target),
        Ok(_) => fs::remove_file(target),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The two halves of the snapshot lock, held together for the length of one repository operation.
struct Guard<'a> {
    _process: MutexGuard<'a, ()>,
    _file: Option<freehand_core::lock::LockGuard>,
}

/// `begin()`: open the folder's snapshot repository and record the tree as it is now, before the turn touches it.
///
/// The returned store remembers the commit [`begin`] made ([`Store::last_commit`]); the turn ends with [`finish`],
/// which is what makes the change safe to attribute later. The label is empty here: the caller that knows the
/// person's message records its own checkpoint with [`checkpoint`] instead.
pub fn begin(workdir: &Path, session: &Path) -> Result<Store, ExtrasError> {
    begin_under(&paths::home(), &user_home(), workdir, session)
}

/// [`begin`] with the two homes injected, so the rule can be tested without touching the person's tree.
///
/// `home` is where `snapshots/` lives (`auth.home()`: `$FREEHAND_HOME` else `~/.freehand`); `user_home` is the
/// person's home directory, which upstream compares against to switch undo off in `~` (`snapshots.Snapshots.undo`).
pub fn begin_under(home: &Path, user_home: &Path, workdir: &Path, session: &Path) -> Result<Store, ExtrasError> {
    let store = open_under(home, user_home, workdir, session)?;
    checkpoint(&store, "")?;
    Ok(store)
}

/// [`begin_under`] without the opening checkpoint: the store is constructed, nothing is recorded yet.
///
/// This is what a caller that records its own labelled checkpoint needs. The controller's turn does exactly that
/// (`control.Controller.turn` → `snapshots.Snapshots.checkpoint`): the snapshot is `checkpoint(label)` on a thread of its own, so
/// giving `begin_under` a second, unlabelled entry would put two checkpoints in `snapshots.json` for one turn and
/// make `/undo` restore the empty one. Every rule about the store (which repository, when undo is off) still lives
/// here, so both constructors agree.
pub fn open_under(home: &Path, user_home: &Path, workdir: &Path, session: &Path) -> Result<Store, ExtrasError> {
    let resolved = resolve(workdir);
    let own = paths::snapshots_git(session);
    // `snapshots.SnapshotConflict.__init__`: a session from before the shared store keeps its own repository.
    let dir = if own.join("HEAD").exists() {
        own
    } else {
        paths::snapshot_store_under(home, workdir)
    };
    let permanent = resolved == resolve(user_home) || resolved.parent().is_none();
    let disabled = if permanent {
        Some(format!("undo is off when working directly in {}", resolved.display()))
    } else {
        None
    };
    Ok(Store {
        dir,
        workdir: workdir.to_path_buf(),
        index: paths::snapshots_json(session),
        left_out: AtomicU64::new(0),
        disabled: Mutex::new(disabled),
        permanently_disabled: AtomicBool::new(permanent),
        consecutive_timeouts: AtomicU32::new(0),
        lock: Mutex::new(()),
        order: Mutex::new(CheckpointOrder::default()),
        order_ready: Condvar::new(),
        last: Mutex::new(None),
        overwritten: Mutex::new(None),
    })
}

/// `checkpoint()` (`snapshots.Snapshots.checkpoint`): record the files as they are before a turn.
///
/// Returns the commit, or `None` when undo is unavailable. A git failure switches undo off for the session with the
/// same wording upstream uses; anything else (I/O) is reported, because upstream only swallows `SnapshotError`.
pub fn checkpoint(store: &Store, label: &str) -> Result<Option<String>, ExtrasError> {
    // A checkpoint waits for every earlier one to finish before it starts: upstream's `checkpoint_async` takes
    // `after` (the previous turn's event) for exactly this ordering when two turns' threads overlap.
    let ticket = {
        let mut order = store.order.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = order.next;
        order.next += 1;
        ticket
    };
    {
        let mut order = store.order.lock().unwrap_or_else(|e| e.into_inner());
        while order.served < ticket {
            let (guard, _) = store
                .order_ready
                .wait_timeout(order, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            order = guard;
        }
    }
    let _ticket = Ticket { store };
    let _guard = store.guard();
    if store.permanently_disabled.load(Ordering::SeqCst) {
        return Ok(None);
    }
    // A previous git process may have died between creating the index lock and removing it. Upstream clears it
    // before the next checkpoint after obtaining the repository lock (`snapshots.Snapshots.checkpoint`, 0.1.5).
    if let Err(error) = fs::remove_file(store.dir.join("index.lock")) {
        if error.kind() != std::io::ErrorKind::NotFound {
            // A directory or a permission error is allowed to surface through git below, where the normal
            // temporary-disable path records the reason.
        }
    }
    let label = take_chars(label, 200);
    let commit = match store.commit_message(&format!("before: {label}")) {
        Ok(commit) => commit,
        Err(ExtrasError::Git(reason)) => {
            let timed_out = reason.starts_with("snapshot took longer than ");
            let timeouts = if timed_out {
                store.consecutive_timeouts.fetch_add(1, Ordering::SeqCst) + 1
            } else {
                store.consecutive_timeouts.store(0, Ordering::SeqCst);
                0
            };
            let permanent = reason == "git is not installed" || timeouts >= 2;
            if permanent {
                store.permanently_disabled.store(true, Ordering::SeqCst);
                *store.disabled.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(format!("undo is off for this session: {reason}"));
            } else {
                *store.disabled.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(format!("undo is off until the next checkpoint succeeds: {reason}"));
            }
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    store.consecutive_timeouts.store(0, Ordering::SeqCst);
    *store.disabled.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut entries = store.entries()?;
    entries.push(Checkpoint {
        commit: commit.clone(),
        label,
        time: now(),
        owner: store.owner(),
        end: None,
        end_time: None,
    });
    store.save(&entries)?;
    *store.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(commit.clone());
    Ok(Some(commit))
}

/// `checkpoint_async`'s `after` wait (`snapshots.Snapshots.checkpoint_async`, 0.1.6): take a checkpoint only once the
/// previous turn's event (its gate) is set, so consecutive turns' snapshots land in message order even when their
/// threads run at the same time. The previous gate always opens (its worker has a `finally: done.set()`), so the wait
/// is unbounded, as `threading.Event.wait()` is.
pub fn checkpoint_after(
    store: &Store,
    label: &str,
    after: Option<&freehand_agent::agent::ToolsGate>,
) -> Result<Option<String>, ExtrasError> {
    if let Some(gate) = after {
        while !gate.wait(Duration::from_secs(1)) {}
    }
    checkpoint(store, label)
}

/// `finish(commit, end)` (`snapshots.Snapshots.finish`): record where the turn ended, so undo cannot claim later edits as
/// that turn's work. `end` is the commit the turn's closing `diff()` returned (`control.Controller.turn.record`).
pub fn finish(store: &Store, commit: &str, end: &str) -> Result<(), ExtrasError> {
    let _guard = store.guard();
    let mut entries = store.entries()?;
    let mut found = false;
    for entry in &mut entries {
        if entry.commit == commit {
            entry.end = Some(end.to_string());
            entry.end_time = Some(now());
            found = true;
        }
    }
    if found {
        store.save(&entries)?;
    }
    Ok(())
}

/// `changes()` (`control.Controller.changes`): a diff of the working directory, either between two checkpoints or — with no
/// `commit` — since the last checkpoint, which is what `undo` would put back.
///
/// Three shapes, exactly as the page receives them:
///
/// * `{"off": reason, "files": [], "patch": "", "label": ""}` when snapshots are off;
/// * `{"files": [], "patch": "", "label": ""}` when this session has no checkpoint yet;
/// * `{"commit": …, "to": …, "files": […], "patch": …, "cut": …, "label": …}` otherwise.
///
/// `commit` and `to` must be a full lowercase hex id of 7..=64 characters; anything else is refused before git runs
/// (`"Invalid commit ID."`, the page's 400).
pub fn changes(store: &Store, commit: Option<&str>, to: Option<&str>) -> Result<Value, ExtrasError> {
    let _guard = store.guard();
    if let Some(reason) = store.disabled_reason() {
        return Ok(json!({"off": reason, "files": [], "patch": "", "label": ""}));
    }
    if let Some(commit) = commit {
        valid_commit(commit)?;
    }
    if let Some(to) = to {
        valid_commit(to)?;
    }
    let mut label = String::new();
    let commit = match commit {
        Some(commit) => commit.to_string(),
        None => {
            let entries = store.entries()?;
            let Some(last) = entries.last() else {
                return Ok(json!({"files": [], "patch": "", "label": ""}));
            };
            label = last.label.clone();
            last.commit.clone()
        }
    };
    let mut report = store.diff_report(&commit, to, MAX_PATCH_CHARS, "")?;
    if let Value::Object(map) = &mut report {
        map.insert("label".into(), Value::String(label));
    }
    Ok(report)
}

/// `diff()` (`snapshots.Snapshots.diff`): the full report, with the unified diff cut at `max_chars`.
pub fn diff(store: &Store, commit: &str, to: Option<&str>, max_chars: usize, path: &str) -> Result<Value, ExtrasError> {
    let _guard = store.guard();
    store.diff_report(commit, to, max_chars, path)
}

/// `undo()` (`snapshots.Snapshots.checkpoint`): restore the files to the last checkpoint and drop it.
///
/// With `require_end` — what `/undo` does (`control.Controller.turn`) — a checkpoint whose turn has no recorded end is
/// **refused**: its authorship cannot be established, and a whole-folder snapshot cannot prove the files are the
/// turn's work. Returns `Ok(None)` when there is nothing to undo.
pub fn undo(store: &Store, require_end: bool, force: bool) -> Result<Option<(Checkpoint, Vec<Change>)>, ExtrasError> {
    let _guard = store.guard();
    let entries = store.entries()?;
    let Some(last) = entries.last().cloned() else {
        return Ok(None);
    };
    let planned = store.plan(std::slice::from_ref(&last))?;
    if require_end && planned.is_none() {
        return Err(ExtrasError::Refused(
            "This checkpoint has no recorded turn end. Its authorship cannot be established; inspect the diff and              restore individual files in Git instead."
                .to_string(),
        ));
    }
    let changes = match planned {
        Some((now, steps)) => store.apply_plan(&now, &steps, force)?,
        None => store.restore(&last.commit, None)?,
    };
    store.save(&entries[..entries.len() - 1])?;
    let previous = if entries.len() >= 2 {
        entries.get(entries.len() - 2).map(|entry| entry.commit.clone())
    } else {
        None
    };
    *store.last.lock().unwrap_or_else(|e| e.into_inner()) = previous;
    Ok(Some((last, changes)))
}

/// `preview_restore_to()` (`snapshots.Snapshots.preview_restore_to`): the same ownership checks as a rewind, without restoring
/// anything or dropping checkpoints — what `rewind-preview` (`G23`) shows.
pub fn preview_restore_to(store: &Store, commit: &str) -> Result<Vec<Value>, ExtrasError> {
    let _guard = store.guard();
    let entries = store.entries()?;
    let at = entries
        .iter()
        .position(|entry| entry.commit == commit)
        .unwrap_or(entries.len());
    let Some((now, steps)) = store.plan(&entries[at..])? else {
        return Err(ExtrasError::Refused(
            "These checkpoints have no recorded turn end. Use Git to restore reviewed files.".to_string(),
        ));
    };
    let paths: BTreeSet<String> = steps.iter().map(|step| step.path.clone()).collect();
    let current = store.tree(&now, &paths)?;
    Ok(steps
        .iter()
        .map(|step| {
            let status = if !current.contains_key(&step.path) {
                "D"
            } else if step.result.is_none() {
                "A"
            } else {
                "M"
            };
            json!({
                "path": step.path,
                "status": status,
                "kept": step.how == "kept",
                "conflict": step.how == "conflict",
                "binary": false,
                "added": 0,
                "deleted": 0,
            })
        })
        .collect())
}

/// `restore_to()` (`snapshots.Snapshots.checkpoint`): rewind to `commit` and drop it and every later checkpoint.
pub fn restore_to(store: &Store, commit: &str, require_end: bool, force: bool) -> Result<Vec<Change>, ExtrasError> {
    let _guard = store.guard();
    let entries = store.entries()?;
    let at = entries
        .iter()
        .position(|entry| entry.commit == commit)
        .unwrap_or(entries.len());
    let planned = store.plan(&entries[at..])?;
    if require_end && planned.is_none() {
        return Err(ExtrasError::Refused(
            "These checkpoints have no recorded turn end. Use Git to restore reviewed files.".to_string(),
        ));
    }
    let changes = match planned {
        Some((now, steps)) => store.apply_plan(&now, &steps, force)?,
        None => store.restore(commit, None)?,
    };
    store.save(&entries[..at])?;
    let previous = if at >= 1 {
        entries.get(at - 1).map(|entry| entry.commit.clone())
    } else {
        None
    };
    *store.last.lock().unwrap_or_else(|e| e.into_inner()) = previous;
    Ok(changes)
}

/// `restore_paths()` (`snapshots.Snapshots.restore_paths`): put back only `paths`, keeping the checkpoint.
pub fn restore_paths(store: &Store, commit: &str, paths: &[String]) -> Result<Vec<Change>, ExtrasError> {
    let _guard = store.guard();
    let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let changes: Vec<Change> = store
        .changes_since(commit)?
        .into_iter()
        .filter(|change| wanted.contains(change.path.as_str()))
        .collect();
    store.restore(commit, Some(changes))
}

/// 0.1.4 `Snapshots.overwritten`: the files a forced rewind replaced, for `put_back()`.
pub fn overwritten(store: &Store) -> Option<(String, Vec<String>)> {
    store
        .overwritten
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// `put_back()` (`snapshots.Snapshots.restore`, `control.Controller.put_back`): restore only the person's files a force overwrote.
pub fn put_back(store: &Store) -> Result<Vec<Change>, ExtrasError> {
    let _guard = store.guard();
    let Some((commit, paths)) = overwritten(store) else {
        return Err(ExtrasError::Refused(
            "There are no overwritten changes to put back.".to_string(),
        ));
    };
    let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let changes: Vec<Change> = store
        .changes_since(&commit)?
        .into_iter()
        .filter(|change| wanted.contains(change.path.as_str()))
        .collect();
    let done = store.restore(&commit, Some(changes))?;
    *store.overwritten.lock().unwrap_or_else(|error| error.into_inner()) = None;
    Ok(done)
}

/// `restore()` (`snapshots.Snapshots.restore`): put back every file that changed since `commit`.
pub fn restore(store: &Store, commit: &str) -> Result<Vec<Change>, ExtrasError> {
    let _guard = store.guard();
    store.restore(commit, None)
}

// ---- small helpers -------------------------------------------------------------------------------------------- //

struct GitRun {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run a git child with the timeout upstream enforces (`snapshots.Snapshots.__init__`), killing it when it overruns.
fn run(command: Command, timeout: Duration) -> Result<GitRun, ExtrasError> {
    let (code, out, err) = run_raw(command, timeout)?;
    Ok(GitRun {
        code,
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

fn run_raw(mut command: Command, timeout: Duration) -> Result<(Option<i32>, Vec<u8>, Vec<u8>), ExtrasError> {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ExtrasError::Git("git is not installed".to_string()));
        }
        Err(err) => return Err(ExtrasError::Io(err)),
    };
    let out_pipe = child.stdout.take().expect("stdout is piped");
    let err_pipe = child.stderr.take().expect("stderr is piped");
    let out_reader = std::thread::spawn(move || crate::workbench::read_bounded(out_pipe, 8 * 1024 * 1024));
    let err_reader = std::thread::spawn(move || crate::workbench::read_bounded(err_pipe, 8 * 1024 * 1024));
    let deadline = Instant::now() + timeout;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().or(Some(-1)),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_reader.join();
                    let _ = err_reader.join();
                    return Err(ExtrasError::Git(format!(
                        "snapshot took longer than {TIMEOUT_S}s (too many files?)"
                    )));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => return Err(err.into()),
        }
    };
    Ok((
        code,
        out_reader.join().unwrap_or_default(),
        err_reader.join().unwrap_or_default(),
    ))
}
/// `_pairs` (`snapshots.Snapshots._pairs`): a NUL-separated `status path` stream as pairs.
fn pairs(out: &str) -> Vec<Change> {
    out.split('\0')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Change {
            status: pair[0].to_string(),
            path: pair[1].to_string(),
        })
        .collect()
}

/// `snapshots.SnapshotConflict`: `Path.resolve()`, but a missing folder keeps the path as given instead of failing.
///
/// Rust's `canonicalize` returns a `\\?\` verbatim path on Windows, which git does not accept in
/// `objects/info/alternates`; Python's `resolve()` does not, so the prefix is stripped to stay byte-compatible.
fn resolve(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(resolved) => strip_verbatim(resolved),
        Err(_) => path.to_path_buf(),
    }
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        path
    }
}

/// `Path.home()`, which is what upstream compares a workdir against (`snapshots.store_for`), not `auth.home()`.
fn user_home() -> PathBuf {
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(value) = nonempty("HOME") {
        return PathBuf::from(value);
    }
    if let Some(value) = nonempty("USERPROFILE") {
        return PathBuf::from(value);
    }
    if let (Some(drive), Some(profile)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
        return PathBuf::from(drive).join(profile);
    }
    PathBuf::from(".")
}

/// `_literal` (`snapshots._literal`): a path as a gitignore pattern that matches only itself.
fn literal(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        if "*?[]\\!#".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    if out.ends_with(' ') {
        out.pop();
        out.push_str("\\ ");
    }
    out
}

fn append(path: &Path, text: &str) -> Result<(), ExtrasError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn dir_has_entries(dir: &Path) -> bool {
    fs::read_dir(dir).map(|mut dir| dir.next().is_some()).unwrap_or(true)
}

/// Whether *path* itself is a symlink or a Windows reparse point (never followed).
fn is_link_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// `[0-9a-f]{7,64}`: the ids `changes` accepts; anything else is the page's 400.
fn valid_commit(id: &str) -> Result<(), ExtrasError> {
    let valid = (7..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(ExtrasError::Refused("Invalid commit ID.".to_string()))
    }
}

fn take_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `json.dumps(entries, indent=1) + "\n"` (`snapshots.Snapshots.entries`), so both runtimes read the same file unchanged.
fn render_entries(entries: &[Checkpoint]) -> String {
    if entries.is_empty() {
        return "[]\n".to_string();
    }
    let mut out = String::from("[\n");
    for (index, entry) in entries.iter().enumerate() {
        out.push_str(" {\n");
        let mut fields: Vec<(&str, Value)> = vec![
            ("commit", Value::String(entry.commit.clone())),
            ("label", Value::String(entry.label.clone())),
            ("time", number(entry.time)),
            ("owner", Value::String(entry.owner.clone())),
        ];
        if let Some(end) = &entry.end {
            fields.push(("end", Value::String(end.clone())));
        }
        if let Some(end_time) = entry.end_time {
            fields.push(("end_time", number(end_time)));
        }
        for (position, (key, value)) in fields.iter().enumerate() {
            let comma = if position + 1 < fields.len() { "," } else { "" };
            out.push_str(&format!("  \"{key}\": {}{comma}\n", value));
        }
        out.push_str(if index + 1 < entries.len() { " },\n" } else { " }\n" });
    }
    out.push_str("]\n");
    out
}

fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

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
        assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "important");
        let _ = fs::remove_dir_all(&root);
    }
}
