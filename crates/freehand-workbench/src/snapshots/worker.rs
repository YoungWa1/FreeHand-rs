//! The first command's snapshot wait gate (#1056) and warm-up helpers.

use super::*;

// ---- the first command's snapshot wait (#1056) --------------------------------------------------------------- //

thread_local! {
    /// `_Store._worker.gate` (`snapshots._Store._worker`): the checkpoint gate of the thread doing the work. While
    /// it is set and expired, the next git call stops instead of finishing a snapshot nobody will see.
    static WORKER_GATE: RefCell<Option<Arc<CheckpointGate>>> = const { RefCell::new(None) };
    /// `_worker.remaining` (`snapshots._capture_end`, 0.2.1): the byte budget left for the closing diff of a pending
    /// turn; absent for any other checkpoint.
    static WORKER_REMAINING: RefCell<Option<u64>> = const { RefCell::new(None) };
    /// `_worker.bytes_read` (`snapshots._stage_changes`, 0.2.1): what the last scan on this thread read.
    static WORKER_BYTES_READ: Cell<u64> = const { Cell::new(0) };
}

/// `_worker.remaining` (`snapshots._stage_changes`, 0.2.1).
pub(super) fn worker_remaining() -> Option<u64> {
    WORKER_REMAINING.with(|cell| *cell.borrow())
}

pub(super) fn set_worker_remaining(value: Option<u64>) {
    WORKER_REMAINING.with(|cell| *cell.borrow_mut() = value);
}

/// `getattr(self._worker, "bytes_read", 0)` (`snapshots._stage_changes`, 0.2.1).
pub(super) fn set_worker_bytes_read(value: u64) {
    WORKER_BYTES_READ.with(|cell| cell.set(value));
}

pub(super) fn worker_bytes_read() -> u64 {
    WORKER_BYTES_READ.with(Cell::get)
}

/// Whether the gate of the thread doing the work has expired (`_Store._check_expired`).
pub(super) fn gate_expired() -> bool {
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
pub(super) struct GateState {
    pub(super) deadline: Option<Instant>,
    pub(super) done: bool,
    pub(super) expired: bool,
    pub(super) recorded: bool,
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
    let permanent = resolved == resolve(user_home) || resolved == resolve(home) || resolved.parent().is_none();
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
    let (private, scope) = private_region(&resolved, home);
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
        private,
        scope,
        left_out_at: Mutex::new(BTreeMap::new()),
        lock_wait: Duration::from_secs(TIMEOUT_S),
    };
    if let Err(error) = store.stage(true, None) {
        // 0.2.1 (`snapshots.warm`): read-tree may already have seeded an index; it is not ready for reuse yet. A
        // crash or a killed git can leave the lock beside it too, which would keep the index unusable forever.
        let _ = fs::remove_file(store.dir.join("warm-index"));
        let _ = fs::remove_file(store.dir.join("warm-index.lock"));
        return Err(error);
    }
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
