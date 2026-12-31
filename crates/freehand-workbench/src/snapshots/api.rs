//! Public snapshot operations: begin, checkpoint, changes, diff, undo and restore.

use super::*;

/// Remove a path a turn added, without following a symlink to its target.
///
/// On Unix a symlink (even one pointing at a directory) is unlinked with `remove_file`; `remove_dir` would call
/// `rmdir` on the link and fail with `ENOTDIR`. On Windows a directory symlink/junction must use `remove_dir`, which
/// removes the reparse point itself. The old restore path checked `target.is_dir()` (which follows the link) and used
/// `remove_dir` on every platform, leaving Unix undo half-applied.
#[allow(dead_code)]
pub(super) fn remove_added_path(target: &Path) -> Result<(), std::io::Error> {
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
pub(crate) struct Guard<'a> {
    pub(super) _process: MutexGuard<'a, ()>,
    pub(super) _file: Option<freehand_core::lock::LockGuard>,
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
    let (private, scope) = private_region(&resolved, home);
    let permanent = resolved == resolve(user_home) || resolved == resolve(home) || resolved.parent().is_none();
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
        private,
        scope,
        left_out_at: Mutex::new(BTreeMap::new()),
        lock_wait: Duration::from_secs(TIMEOUT_S),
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
    let _guard = store.guard()?;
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
    let commit = match store.commit_message(&format!("before: {label}"), true, None) {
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
        Err(ExtrasError::Limit(reason)) => {
            if gate_expired() {
                return Ok(None);
            }
            store.consecutive_timeouts.store(0, Ordering::SeqCst);
            *store.disabled.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("undo is off until the next checkpoint succeeds: {reason}"));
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
        bytes: Some(worker_bytes_read()),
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
    {
        let _guard = store.guard()?;
        let mut entries = store.entries()?;
        for entry in &mut entries {
            if entry.commit == commit {
                entry.end = Some(end.to_string());
                entry.end_time = Some(now());
            }
        }
        store.save(&entries)?;
    }
    crate::snapshot_gc::schedule(&store.dir);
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
    let _guard = store.guard()?;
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
    let _guard = store.guard()?;
    valid_commit(commit)?;
    if let Some(to) = to {
        valid_commit(to)?;
    }
    store.diff_report(commit, to, max_chars, path)
}

/// `undo()` (`snapshots.Snapshots.checkpoint`): restore the files to the last checkpoint and drop it.
///
/// With `require_end` — what `/undo` does (`control.Controller.turn`) — a checkpoint whose turn has no recorded end is
/// **refused**: its authorship cannot be established, and a whole-folder snapshot cannot prove the files are the
/// turn's work. Returns `Ok(None)` when there is nothing to undo.
pub fn undo(store: &Store, require_end: bool, force: bool) -> Result<Option<(Checkpoint, Vec<Change>)>, ExtrasError> {
    let _guard = store.guard()?;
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
    let _guard = store.guard()?;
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
    let _guard = store.guard()?;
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
    if !changes.is_empty() || !require_end {
        store.save(&entries[..at])?;
    }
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
    let _guard = store.guard()?;
    let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let now = store.commit_message("before file restore", false, None)?;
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
    let _guard = store.guard()?;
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
    let _guard = store.guard()?;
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
    let _guard = store.guard()?;
    valid_commit(commit)?;
    store.restore(commit, None)
}
