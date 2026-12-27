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

use std::cell::RefCell;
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

/// `TIMEOUT_S` (`snapshots.TIMEOUT_S`): one git call may take this long before it is killed.
pub const TIMEOUT_S: u64 = 30;
/// `TOOL_WAIT_S` (`snapshots.TOOL_WAIT_BY_SYSTEM`): how long a first command waits for the files' snapshot before
/// it runs without one. Starting git and walking a folder take longer on Windows, where two seconds sometimes got
/// no snapshot at all (#1056).
pub const TOOL_WAIT_S: f64 = if cfg!(windows) { 5.0 } else { 2.0 };
/// `SKIPPED` (`snapshots.SKIPPED`): why undo is off for the turn whose snapshot wait ran out.
pub const SKIPPED: &str = "File snapshot timed out. File changes from this turn cannot be undone.";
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

    /// `snapshots.disabled = SKIPPED` (`snapshots.CheckpointGate.wait`): the first command waited longer than
    /// [`TOOL_WAIT_S`] for the snapshot, so the file changes of this turn cannot be undone.
    pub fn skip_undo(&self) {
        *self.disabled.lock().unwrap_or_else(|error| error.into_inner()) = Some(SKIPPED.to_string());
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

    /// `has_checkpoint` (`snapshots.Snapshots.has_checkpoint`): whether *commit* is still one of this session's
    /// checkpoints (an undo drops it).
    pub fn has_checkpoint(&self, commit: &str) -> Result<bool, ExtrasError> {
        Ok(self.entries()?.iter().any(|entry| entry.commit == commit))
    }

    /// `_checkpoint_index` (`snapshots.Snapshots._checkpoint_index`): where *commit* sits in this session's
    /// checkpoints, or the refusal that says only the conversation can go back.
    ///
    /// The message record can outlive the checkpoint after an undo. Treating an unknown commit as "restore
    /// everything since it" would bypass the conflict check and overwrite later edits.
    fn checkpoint_index(&self, commit: &str, entries: &[Checkpoint]) -> Result<usize, ExtrasError> {
        entries.iter().position(|entry| entry.commit == commit).ok_or_else(|| {
            ExtrasError::Git(
                "That file checkpoint is no longer in this session; only the conversation can go back.".to_string(),
            )
        })
    }

    /// `drop` (`snapshots.Snapshots.drop`): forget one checkpoint this session no longer has. The caller holds the
    /// repository lock, so a checkpoint another process adds meanwhile is not lost.
    fn forget(&self, commit: &str) -> Result<bool, ExtrasError> {
        let entries = self.entries()?;
        let kept: Vec<Checkpoint> = entries.iter().filter(|entry| entry.commit != commit).cloned().collect();
        if kept.len() == entries.len() {
            return Ok(false);
        }
        self.save(&kept)?;
        Ok(true)
    }

    /// `_command` (`snapshots._Store._command`): the fixed trailers every git call carries, then `args`.
    ///
    /// `core.autocrlf=false` keeps the snapshot blobs at the original bytes, whatever Git for Windows' global
    /// checkout preference is: a snapshot that normalised line endings would make `/undo` write those back.
    fn git_command(&self, args: &[String]) -> Vec<String> {
        let mut argv: Vec<String> = vec![
            "git".into(),
            "-c".into(),
            "core.fsmonitor=false".into(),
            "-c".into(),
            "core.quotePath=false".into(),
            "-c".into(),
            "core.autocrlf=false".into(),
            format!("--git-dir={}", self.dir.display()),
            format!("--work-tree={}", self.workdir.display()),
            "-c".into(),
            "user.name=freehand".into(),
            "-c".into(),
            "user.email=freehand@localhost".into(),
            "-c".into(),
            "commit.gpgsign=false".into(),
        ];
        argv.extend(args.iter().cloned());
        argv
    }

    /// `_batches` (`snapshots._Store._batches`): one command per batch of paths that fits a Windows command line.
    ///
    /// A path too long for Git on Windows is the error the page shows, not a silent whole-folder operation.
    fn batches(&self, command: &[String], paths: &[String]) -> Result<Vec<Vec<String>>, ExtrasError> {
        let prefix = self.git_command(command);
        Ok(gitpaths::batches(&prefix, paths)
            .map_err(|too_long| ExtrasError::Git(too_long.to_string()))?
            .into_iter()
            .map(|group| {
                let mut argv = command.to_vec();
                argv.extend(group);
                argv
            })
            .collect())
    }

    /// `_git` (`snapshots.Snapshots._git`): the same trailers, the same 30 s budget, the same error text.
    fn git(&self, args: &[String], check: bool) -> Result<String, ExtrasError> {
        self.git_with(args, check, false)
    }

    /// `_git(warm=True)` (`snapshots._Store._git`): the background warm-up stages into `warm-index`, not `index`.
    fn git_with(&self, args: &[String], check: bool, warm: bool) -> Result<String, ExtrasError> {
        // `_check_expired` runs under the repository lock, before the process is started: a turn whose snapshot
        // wait ran out must not keep hashing the folder.
        self.check_expired()?;
        // `_locked` creates the repository directory before every call (`snapshots.Snapshots._git`).
        fs::create_dir_all(&self.dir)?;
        let argv = self.git_command(args);
        let mut command = Command::new(&argv[0]);
        freehand_core::win::hide_console(&mut command);
        for arg in &argv[1..] {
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
        if warm {
            command.env("GIT_INDEX_FILE", resolve(&self.dir).join("warm-index"));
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

    /// `_commit` (`snapshots.Snapshots._commit`): stage the tree, then commit even when nothing changed.
    fn commit_message(&self, message: &str) -> Result<String, ExtrasError> {
        self.stage(false)?;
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

    /// `_stage` (`snapshots._Store._stage`, 0.2.0): initialise the repository once, then stage the whole tree minus
    /// what is left out of snapshots.
    ///
    /// `git add -A -- . :(exclude,literal)<path>` is the whole-tree add with the skipped paths named on the command
    /// line as literal exclusions, which is what `git add -A` itself would leave out once `info/exclude` has them.
    ///
    /// `warm` is the background warm-up (#998/#1040): it stages into `<git dir>/warm-index` and leaves it there.
    /// Nothing is committed and no checkpoint is recorded — opening a project must not create an undo point — but
    /// the next checkpoint takes over the index it built ([`Store::reuse_index`]).
    fn stage(&self, warm: bool) -> Result<(), ExtrasError> {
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
        let warm_index = self.dir.join("warm-index");
        let mut pending: Option<String> = None;
        if !warm && warm_index.is_file() {
            pending = self.reuse_index(&warm_index)?;
        }
        let skip = self.skipped_paths(warm, pending.as_deref())?;
        let mut args: Vec<String> = vec!["add".into(), "-A".into(), "--".into(), ".".into()];
        for path in &skip {
            args.push(format!(":(exclude,literal){}", path.trim_end_matches('/')));
        }
        self.git_with(&args, true, warm)?;
        Ok(())
    }

    /// `_reuse_index` (`snapshots._Store._reuse_index`, #998/#1040): take over the index the warm-up built.
    ///
    /// `git add` refreshes edited files itself; only files that became ignored, or grew past the limit, must leave
    /// the index. Returns the files the warm-up saw as modified or untracked, so this checkpoint does not walk the
    /// folder again to list them.
    fn reuse_index(&self, warm_index: &Path) -> Result<Option<String>, ExtrasError> {
        let attempt = || -> Result<String, ExtrasError> {
            let pending = self.git_with(
                &[
                    "ls-files".into(),
                    "--modified".into(),
                    "--others".into(),
                    "--exclude-standard".into(),
                    "-z".into(),
                ],
                true,
                true,
            )?;
            let ignored = self.git_with(
                &[
                    "ls-files".into(),
                    "--cached".into(),
                    "--ignored".into(),
                    "--exclude-standard".into(),
                    "-z".into(),
                ],
                true,
                true,
            )?;
            if !ignored.is_empty() {
                let paths: Vec<String> = ignored
                    .split('\0')
                    .filter(|path| !path.is_empty())
                    .map(str::to_string)
                    .collect();
                let command = vec!["update-index".to_string(), "--force-remove".into(), "--".into()];
                for args in self.batches(&command, &paths)? {
                    self.git_with(&args, true, true)?;
                }
            }
            // `cached.replace(self.git_dir / "index")`: the warm index *becomes* this session's index.
            fs::rename(warm_index, self.dir.join("index"))?;
            Ok(pending)
        };
        match attempt() {
            Ok(pending) => Ok(Some(pending)),
            Err(error @ (ExtrasError::Git(_) | ExtrasError::Io(_))) => {
                let _ = error;
                let _ = fs::remove_file(warm_index);
                // An expired gate is the reason: say so, rather than quietly staging a turn nobody will see.
                self.check_expired()?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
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

    /// `_skipped_paths` (`snapshots._Store._skipped_paths`, 0.2.0): the paths `git add -A` must leave out.
    ///
    /// Files bigger than `MAX_FILE_BYTES` that are not in the snapshots yet are excluded for good, so a later undo
    /// cannot mistake one for a file the turn added. A nested repository with no commit yet cannot be a gitlink and
    /// `add -A` fails on it, which turned undo off; it is skipped only until it has a commit, so the restore check
    /// still sees it then. A file whose metadata cannot be read has vanished since the listing.
    ///
    /// Only a real turn may permanently exclude a large file: it might shrink while the person is typing, so the
    /// warm-up just passes the same paths on to exclude for its own staging.
    fn skipped_paths(&self, warm: bool, pending: Option<&str>) -> Result<Vec<String>, ExtrasError> {
        let mut big: Vec<String> = Vec::new();
        let mut nested: Vec<String> = Vec::new();
        let files = match pending {
            Some(pending) => pending.to_string(),
            None => self.git(
                &[
                    "ls-files".into(),
                    "--others".into(),
                    "--exclude-standard".into(),
                    "-z".into(),
                ],
                true,
            )?,
        };
        for path in files.split('\0').filter(|path| !path.is_empty()) {
            self.check_expired()?;
            if path.ends_with('/') {
                nested.push(path.to_string());
                continue;
            }
            match fs::metadata(self.workdir.join(path)) {
                Ok(meta) if meta.len() > MAX_FILE_BYTES => big.push(path.to_string()),
                Ok(_) => {}
                Err(_) => continue,
            }
        }
        self.check_expired()?;
        let mut unborn: Vec<String> = nested.iter().filter(|path| !self.has_commit(path)).cloned().collect();
        if warm {
            unborn.extend(big);
            return Ok(unborn);
        }
        if !big.is_empty() {
            if pending.is_some() {
                // A file staged during warm-up may have grown past the limit while the person was typing.
                let command = vec!["update-index".to_string(), "--force-remove".into(), "--".into()];
                for args in self.batches(&command, &big)? {
                    self.git(&args, true)?;
                }
            }
            let mut text = String::new();
            for path in &big {
                text.push('/');
                text.push_str(&literal(path));
                text.push('\n');
            }
            append(&self.dir.join("info").join("exclude"), &text)?;
        }
        self.left_out.fetch_add(big.len() as u64, Ordering::SeqCst);
        Ok(unborn)
    }

    /// `_has_commit` (`snapshots._Store._has_commit`): whether the nested repository at *path* has a commit.
    fn has_commit(&self, path: &str) -> bool {
        let mut command = Command::new("git");
        freehand_core::win::hide_console(&mut command);
        command
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("rev-parse")
            .arg("--verify")
            .arg("-q")
            .arg("HEAD")
            .current_dir(self.workdir.join(path))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.env_clear();
        for (name, value) in std::env::vars_os() {
            if !name.to_string_lossy().starts_with("GIT_") {
                command.env(name, value);
            }
        }
        matches!(command.status(), Ok(status) if status.success())
    }

    /// `_check_expired` (`snapshots._Store._check_expired`, #1056): a cancelled turn's next git call stops here.
    fn check_expired(&self) -> Result<(), ExtrasError> {
        if gate_expired() {
            return Err(ExtrasError::Git(SKIPPED.to_string()));
        }
        Ok(())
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

    /// `_restore` (`snapshots._Store._restore`): delete what the turn added, check out what it overwrote.
    ///
    /// `changes` given is a *selected* restore (the files of one path, or the recovery record of a single-file
    /// restore). A folder in the way of a file coming back, or a file that is not in the snapshot where the
    /// snapshot says one was, is refused rather than removed (#986/#1005): the children of a folder are not part
    /// of a single-file restore, and it would delete them.
    fn restore(&self, commit: &str, changes: Option<Vec<Change>>) -> Result<Vec<Change>, ExtrasError> {
        let selected = changes.is_some();
        let changes = match changes {
            Some(changes) => changes,
            None => self.changes_since(commit)?,
        };
        self.check_restore(&changes)?;
        if selected {
            for change in &changes {
                let target = self.workdir.join(&change.path);
                let folder = fs::symlink_metadata(&target)
                    .map(|meta| meta.is_dir() && !freehand_core::safepath::is_link(&meta))
                    .unwrap_or(false);
                if folder {
                    return Err(ExtrasError::Refused(format!(
                        "Cannot restore {}: a folder is in the way. No files were changed.",
                        change.path
                    )));
                }
                if change.status == "D" && fs::symlink_metadata(&target).is_ok() {
                    return Err(ExtrasError::Refused(format!(
                        "Cannot restore {}: the current file is not in the snapshot.",
                        change.path
                    )));
                }
            }
        }
        let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
        sources.insert(
            commit.to_string(),
            changes
                .iter()
                .filter(|change| change.status != "A")
                .map(|change| change.path.clone())
                .collect(),
        );
        let plan = self.checkout_plan(&sources)?;
        for change in &changes {
            if change.status == "A" {
                self.remove(&change.path)?;
            } else if !selected {
                self.clear_dir(&change.path)?;
            }
        }
        for args in plan {
            self.git(&args, true)?;
        }
        Ok(changes)
    }

    /// `_checkout_plan` (`snapshots._Store._checkout_plan`): every `git checkout` a restore will run, measured
    /// before the first deletion, including the longer `:(literal)` form of each path.
    fn checkout_plan(&self, sources: &BTreeMap<String, Vec<String>>) -> Result<Vec<Vec<String>>, ExtrasError> {
        let mut plan = Vec::new();
        for (source, paths) in sources {
            let literal: Vec<String> = paths.iter().map(|path| format!(":(literal){path}")).collect();
            let command = vec!["checkout".to_string(), source.clone(), "--".to_string()];
            plan.extend(self.batches(&command, &literal)?);
        }
        Ok(plan)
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
                        // A Windows junction is a directory entry too, so the test is on the reparse point
                        // (`snapshots._Store._check_restore`, 0.2.0), not on the file type alone.
                        let linked = entry
                            .path()
                            .symlink_metadata()
                            .map(|meta| freehand_core::safepath::is_link(&meta))
                            .unwrap_or(kind.is_symlink());
                        if kind.is_dir() && !linked {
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
        self.changes_since_at(commit, None)
    }

    /// `changes_since(commit, now)` (0.2.0): the same against a snapshot the caller already took, so that what the
    /// restore checked is exactly what it changes.
    fn changes_since_at(&self, commit: &str, now: Option<&str>) -> Result<Vec<Change>, ExtrasError> {
        let now = match now {
            Some(now) => now.to_string(),
            None => self.commit_message("now")?,
        };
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
        let command: Vec<String> = vec![
            "ls-tree".into(),
            "-r".into(),
            "-z".into(),
            "--full-tree".into(),
            commit.into(),
            "--".into(),
        ];
        for args in self.batches(&command, &wanted)? {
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
        // Blocked paths are refused whether or not the person forced the rewind (#1033): what is in the way is not
        // the turn's work, and putting the file back would delete it.
        let blocked: Vec<String> = steps
            .iter()
            .filter(|step| step.how == "blocked")
            .map(|step| step.path.clone())
            .collect();
        if !blocked.is_empty() {
            return Err(ExtrasError::Blocked(blocked));
        }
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
            if step.result.is_some() && !matches!(step.result, Some(Version::Bytes(_))) {
                checkouts
                    .entry(step.source.clone())
                    .or_default()
                    .push(step.path.clone());
            }
        }
        // Every batch is validated before the first deletion (`snapshots._Store._checkout_plan`): a path too long
        // for Git on Windows must not leave the rewind half done.
        let plan = self.checkout_plan(&checkouts)?;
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
                }
            }
        }
        for args in plan {
            self.git(&args, true)?;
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
        // A folder, or a file left out of snapshots, can sit where a file is to come back. The tree does not list
        // it, so the comparison above takes the path for empty; putting the file back would delete it (#1025).
        let removed: Vec<PathBuf> = steps
            .iter()
            .filter(|step| step.result.is_none())
            .map(|step| self.workdir.join(&step.path))
            .collect();
        let now_tree = trees.get(&now).cloned().unwrap_or_default();
        let steps: Vec<Step> = steps
            .into_iter()
            .map(|mut step| {
                if step.result.is_some() && !now_tree.contains_key(&step.path) {
                    if let Some(how) = self.in_the_way(&step.path, &removed) {
                        step.how = how.to_string();
                    }
                }
                step
            })
            .collect();
        Ok(Some((now, steps)))
    }

    /// `_in_the_way` (`snapshots._Store._in_the_way`, #1025/#1033): what `path` is to a file coming back there.
    ///
    /// `"conflict"` for an empty folder, which an overwrite loses nothing by deleting; `"blocked"` when it is, or
    /// holds, a file that is not among those being removed anyway: the files a forced overwrite puts back are those
    /// of the tree, and these are not in it under that path.
    fn in_the_way(&self, path: &str, removed: &[PathBuf]) -> Option<&'static str> {
        let target = self.workdir.join(path);
        let target_meta = fs::symlink_metadata(&target).ok()?;
        if freehand_core::safepath::check_within(&self.workdir, &target, false).is_err() {
            // A link on the way: the restore refuses that itself, and says so.
            return Some("conflict");
        }
        let mut found = Vec::new();
        if target_meta.is_dir() && !freehand_core::safepath::is_link(&target_meta) {
            let mut stack = vec![target];
            while let Some(folder) = stack.pop() {
                let Ok(entries) = fs::read_dir(&folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let child = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&child) else {
                        continue;
                    };
                    // Do not follow links: a link is an entry of its own, not what it points at.
                    if meta.is_dir() && !freehand_core::safepath::is_link(&meta) {
                        stack.push(child);
                    } else {
                        found.push(child);
                    }
                }
            }
            if found.is_empty() {
                return Some("conflict");
            }
        } else {
            found.push(target);
        }
        let going: BTreeSet<String> = removed.iter().filter_map(|path| file_id(path)).collect();
        // By file identity, so that undoing a rename in case only, where case is ignored, is not a conflict.
        let blocked = found
            .iter()
            .filter_map(|path| file_id(path))
            .any(|identity| !going.contains(&identity));
        blocked.then_some("blocked")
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
        // Git Bash often writes LF into a CRLF checkout. Show the edited lines, not a rewrite of the file (#985);
        // if ignoring CR would hide a changed file entirely, keep the exact diff instead.
        let mut options: Vec<String> = Vec::new();
        let mut numstat = String::new();
        for candidate in [vec!["--ignore-cr-at-eol".to_string()], Vec::new()] {
            let mut args = vec!["diff".into(), "--numstat".into(), "--no-renames".into(), "-z".into()];
            args.extend(candidate.iter().cloned());
            args.push(commit.to_string());
            args.push(to.clone());
            args.extend(narrow.iter().cloned());
            numstat = self.git(&args, true)?;
            options = candidate;
            if numstat.matches('\0').count() == status.len() {
                break;
            }
        }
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
            ];
            args.extend(options.iter().cloned());
            args.push(commit.to_string());
            args.push(to.clone());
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
            if gate_expired() {
                // A cancelled turn: the gate already said why undo is off (`CheckpointGate.wait`).
                return Ok(None);
            }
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
    // Do not race a cancelled turn into the undo history (`snapshots.Snapshots.checkpoint`).
    if gate_expired() {
        return Ok(None);
    }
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
    let at = store.checkpoint_index(commit, &entries)?;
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
                "conflict": step.how == "conflict" || step.how == "blocked",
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
    let at = store.checkpoint_index(commit, &entries)?;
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
    Ok(restore_selected(store, commit, paths, None)?.1)
}

/// `restore_selected()` (`snapshots.Snapshots.restore_selected`, 0.2.0): put back only `paths`, and return the
/// snapshot taken before the restore too, so that recovery can use exactly the version that was checked.
///
/// `expected` is the snapshot the person reviewed: when the selected files changed since it, the restore is
/// refused rather than overwrite a change nobody saw.
pub fn restore_selected(
    store: &Store,
    commit: &str,
    paths: &[String],
    expected: Option<&str>,
) -> Result<(String, Vec<Change>), ExtrasError> {
    let _guard = store.guard();
    let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let now = store.commit_message("before file restore")?;
    if let Some(expected) = expected {
        let selected: BTreeSet<String> = paths.iter().cloned().collect();
        if store.tree(expected, &selected)? != store.tree(&now, &selected)? {
            return Err(ExtrasError::Refused(
                "The selected files changed. Review the latest changes and try again.".to_string(),
            ));
        }
    }
    let changes: Vec<Change> = store
        .changes_since_at(commit, Some(&now))?
        .into_iter()
        .filter(|change| wanted.contains(change.path.as_str()))
        .collect();
    let done = store.restore(commit, Some(changes))?;
    Ok((now, done))
}

/// `drop()` (`snapshots.Snapshots.drop`, 0.2.0): forget one checkpoint, under the repository lock so a checkpoint
/// another process adds meanwhile is not lost. Returns whether it was there.
pub fn drop_checkpoint(store: &Store, commit: &str) -> Result<bool, ExtrasError> {
    let _guard = store.guard();
    store.forget(commit)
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

// ---- the first command's snapshot wait (#1056) --------------------------------------------------------------- //

thread_local! {
    /// `_Store._worker.gate` (`snapshots._Store._worker`): the checkpoint gate of the thread doing the work. While
    /// it is set and expired, the next git call stops instead of finishing a snapshot nobody will see.
    static WORKER_GATE: RefCell<Option<Arc<CheckpointGate>>> = const { RefCell::new(None) };
}

/// Whether the gate of the thread doing the work has expired (`_Store._check_expired`).
fn gate_expired() -> bool {
    WORKER_GATE.with(|cell| cell.borrow().as_ref().map(|gate| gate.expired()).unwrap_or(false))
}

/// `CheckpointGate` (`snapshots.CheckpointGate`, #1056): the worker starts with the model; only the first command
/// starts the extra wait budget for the files' snapshot ([`TOOL_WAIT_S`]).
///
/// The agent polls the gate while it runs, so Stop still works. Parallel calls and repeated polls share one
/// deadline: the first [`CheckpointGate::wait`] starts it, every later one waits for what is left of it.
#[derive(Debug, Default)]
pub struct CheckpointGate {
    state: Mutex<GateState>,
    ready: Condvar,
}

#[derive(Debug, Default)]
struct GateState {
    deadline: Option<Instant>,
    done: bool,
    expired: bool,
    recorded: bool,
}

impl CheckpointGate {
    pub fn new() -> Arc<CheckpointGate> {
        Arc::new(CheckpointGate {
            state: Mutex::new(GateState::default()),
            ready: Condvar::new(),
        })
    }

    /// `expired` (`snapshots.CheckpointGate.wait`): the wait ran out, so this turn has no snapshot.
    pub fn expired(&self) -> bool {
        self.state.lock().unwrap_or_else(|error| error.into_inner()).expired
    }

    /// `wait(timeout)` (`snapshots.CheckpointGate.wait`): whether the checkpoint is done or the gate expired.
    ///
    /// When the deadline passes, undo is switched off for the turn with [`SKIPPED`], and the call answers `true`
    /// so the agent runs its command without a snapshot.
    pub fn wait(&self, store: &Store, timeout: Duration) -> bool {
        let deadline = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.done {
                return true;
            }
            *state
                .deadline
                .get_or_insert_with(|| Instant::now() + Duration::from_secs_f64(TOOL_WAIT_S))
        };
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        while !state.done {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next, _) = self
                .ready
                .wait_timeout(state, (deadline - now).min(timeout))
                .unwrap_or_else(|error| error.into_inner());
            state = next;
        }
        if !state.done {
            state.expired = true;
            state.done = true;
            drop(state);
            store.skip_undo();
        }
        true
    }

    /// `finish` (`snapshots.CheckpointGate.finish`): the checkpoint worker is done, whatever it recorded.
    ///
    /// Waiters are woken only now, after the worker released its locks, so a command that starts on the wake-up
    /// never finds the repository still held.
    pub fn finish(&self, _commit: Option<&str>) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.recorded = true;
        state.done = true;
        self.ready.notify_all();
    }

    /// The expired state a cancelled turn leaves behind (`CheckpointGate.wait`): undo is off for the turn with
    /// [`SKIPPED`], and the snapshot worker stops before its next git call.
    ///
    /// The agent reaches this by polling [`CheckpointGate::wait`] past the deadline; this is the same state,
    /// reachable without waiting [`TOOL_WAIT_S`] seconds in a test.
    pub fn expire(&self, store: &Store) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.expired = true;
        state.done = true;
        drop(state);
        store.skip_undo();
    }
}

/// `checkpoint_async`'s worker (`snapshots.Snapshots.checkpoint_async`, #1056) on the calling thread: a checkpoint
/// whose gate the first command polls.
///
/// The gate does the three things upstream's worker thread does — it is what the agent waits on, it refuses to
/// write a cancelled turn into the undo history, and once cancelled the checkpoint touches nothing at all — but
/// the repository work still happens on this thread, so the caller reads the outcome directly.
pub fn checkpoint_gated(
    store: &Store,
    label: &str,
    gate: Option<Arc<CheckpointGate>>,
) -> Result<Option<String>, ExtrasError> {
    if let Some(gate) = &gate {
        // `if not gate.expired: commit = self.checkpoint(label)`
        if gate.expired() {
            return Ok(None);
        }
    }
    let previous = WORKER_GATE.with(|cell| cell.replace(gate.clone()));
    let outcome = checkpoint(store, label);
    WORKER_GATE.with(|cell| cell.replace(previous));
    if let Some(gate) = gate {
        gate.finish(outcome.as_ref().ok().and_then(Option::as_deref));
    }
    outcome
}

/// `warm_async`'s work (`snapshots.warm_async`, #998/#1040): prepare only a cold shared store.
///
/// Hashing a whole folder into a fresh repository is what makes the first snapshot slow, and the first command
/// waits for it. Doing that work when the project is opened, in the background, leaves the first turn with only
/// the files that changed. Nothing is committed and no checkpoint is recorded: opening a project must not create
/// an undo point. Returns whether this call built the warm index.
pub fn warm(home: &Path, user_home: &Path, workdir: &Path) -> Result<bool, ExtrasError> {
    let resolved = resolve(workdir);
    let permanent = resolved == resolve(user_home) || resolved.parent().is_none();
    if permanent {
        return Ok(false);
    }
    // Never scan Freehand's private state, even when a parent of FREEHAND_HOME is trusted.
    let ours = resolve(home);
    if ours.starts_with(&resolved) || resolved.starts_with(&ours) {
        return Ok(false);
    }
    let dir = paths::snapshot_store_under(home, workdir);
    if dir.join("HEAD").exists() {
        return Ok(false);
    }
    // Only a folder the person said they trust: the scan walks and hashes every file in it. The settings come from
    // the same home the store is under (`session.trust`, `session.load_settings`).
    let trusted = freehand_session::skills::trust(&freehand_session::settings::load_settings_under(home), workdir);
    if trusted != Some(true) {
        return Ok(false);
    }
    fs::create_dir_all(&dir)?;
    // A terminal, another tab or the actual first turn may already have started the scan.
    let Ok(_file) =
        freehand_core::lock::try_acquire_ordered(freehand_core::lock::LockKind::Home, &dir.join("freehand.lock"))
    else {
        return Ok(false);
    };
    if dir.join("HEAD").exists() {
        return Ok(false);
    }
    let store = Store {
        dir,
        workdir: workdir.to_path_buf(),
        // A warm-up records no checkpoint, so it has no index: this path is never read or written.
        index: paths::snapshot_store_under(home, workdir).join("warm.json"),
        left_out: AtomicU64::new(0),
        disabled: Mutex::new(None),
        permanently_disabled: AtomicBool::new(false),
        consecutive_timeouts: AtomicU32::new(0),
        lock: Mutex::new(()),
        order: Mutex::new(CheckpointOrder::default()),
        order_ready: Condvar::new(),
        last: Mutex::new(None),
        overwritten: Mutex::new(None),
    };
    store.stage(true)?;
    Ok(true)
}

/// `warm_async` (`snapshots.warm_async`): [`warm`] in a thread of its own, so opening a project never waits.
///
/// The thread is optional work: a failure leaves the first turn to make its own attempt, so nothing is reported.
pub fn warm_async(workdir: &Path) -> Option<std::thread::JoinHandle<()>> {
    let home = paths::home();
    let user_home = user_home();
    let workdir = workdir.to_path_buf();
    std::thread::Builder::new()
        .name("freehand-snapshot-warm".to_string())
        .spawn(move || {
            let _ = warm(&home, &user_home, &workdir);
        })
        .ok()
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

/// `(st_dev, st_ino)` of *path*, as `_in_the_way` compares them: the same file, whatever its name's case.
///
/// On Windows there is no device/inode pair through `std` (`MetadataExt::file_index` is still unstable), so the
/// resolved path stands in for it: `canonicalize` reports the name as the file system stores it, which is what makes
/// a case-only rename the same file and two different files different ones. Hard links are the one case this
/// treats as two files, where `os.lstat` there would treat them as one.
fn file_id(path: &Path) -> Option<String> {
    if fs::symlink_metadata(path).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path).ok()?;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let resolved = fs::canonicalize(path).ok()?;
        let text = resolved.to_string_lossy().into_owned();
        Some(freehand_core::paths::strip_verbatim(&text))
    }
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
