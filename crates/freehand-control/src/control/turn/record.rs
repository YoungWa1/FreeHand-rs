//! Per-turn message records and the checkpoint gate (`control.Controller.turn.record`, `start_turn_gate`).

use super::*;

/// One turn's `messages.json` record, kept in step between the reply finishing and the checkpoint thread finishing.
pub(super) struct TurnRecord {
    entry: Value,
    /// `resuming` (0.2.1): a `Try again` retry adds no new message to `messages.json`.
    resuming: bool,
    state: Mutex<RecordState>,
}

#[derive(Default)]
struct RecordState {
    slot: Option<usize>,
    commit_set: bool,
    commit: Option<String>,
}

impl TurnRecord {
    pub(super) fn new(entry: Value, resuming: bool) -> Arc<Self> {
        Arc::new(Self {
            entry,
            resuming,
            state: Mutex::new(RecordState::default()),
        })
    }
}

/// `control.Controller.turn.record`: the checkpoint finished (possibly before the reply), so record its commit —
/// filling the placeholder when the reply already wrote one — and close the checkpoint with `end = commit`.
pub(super) fn record_message(this: &Controller, record: &TurnRecord, commit: Option<String>) {
    let finish_commit;
    {
        let _messages = lock_or_recover(&this.messages_lock);
        let mut state = lock_or_recover(&record.state);
        state.commit_set = true;
        state.commit = commit.clone();
        let mut records = read_messages(&this.dir);
        match state.slot {
            None => {
                if !record.resuming {
                    let mut entry = record.entry.clone();
                    entry["commit"] = commit.as_ref().map_or(Value::Null, |value| json!(value));
                    records.push(entry);
                    let _ = write_messages(&this.dir, &records);
                }
            }
            Some(slot) => {
                if let Some(commit) = commit.as_ref() {
                    if !record.resuming && slot < records.len() && records[slot] == record.entry {
                        records[slot]["commit"] = json!(commit);
                        let _ = write_messages(&this.dir, &records);
                    }
                }
            }
        }
        finish_commit = state.commit.clone();
    }
    if let Some(commit) = finish_commit {
        finish_checkpoint(this, &commit);
    }
}

/// `control.Controller.turn.finish_text`: the reply finished without running a tool, so record its message as soon
/// as the turn goes idle (a placeholder when the checkpoint is still running, filled in by [`record_message`]).
pub(super) fn finish_text_message(this: &Controller, record: &TurnRecord) {
    let finish_commit;
    {
        let _messages = lock_or_recover(&this.messages_lock);
        let mut state = lock_or_recover(&record.state);
        if !state.commit_set {
            let mut records = read_messages(&this.dir);
            state.slot = Some(records.len());
            if !record.resuming {
                records.push(record.entry.clone());
                let _ = write_messages(&this.dir, &records);
            }
        }
        finish_commit = state.commit.clone();
    }
    if let Some(commit) = finish_commit {
        finish_checkpoint(this, &commit);
    }
}

/// `self.snaps.finish(commit, commit)`: no command ran after this checkpoint, so its end is its own commit.
pub(super) fn finish_checkpoint(this: &Controller, commit: &str) {
    let home = this
        .auth_json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(freehand_session::paths::home);
    let user_home = home_dir();
    let workdir = this.cwd.clone();
    let session = this.dir.clone();
    if let Ok(store) = snapshots::open_under(&home, &user_home, &workdir, &session) {
        let _ = snapshots::finish(&store, commit, commit);
    }
}

/// `self.snaps.checkpoint_async(label, record, after=…)` for the web turn: the gate opens only after the checkpoint
/// callback has recorded its message, and the snapshot starts after the previous turn's gate (if any).
pub(super) fn start_turn_gate(
    this: &Arc<Controller>,
    label: &str,
    record: Arc<TurnRecord>,
    after: Option<Arc<ToolsGate>>,
) -> (Arc<ToolsGate>, Arc<Mutex<Option<String>>>) {
    let recorded = Arc::new(Mutex::new(None));
    let factory = lock_or_recover(&this.tools_gate_factory).clone();
    if let Some(factory) = factory {
        let gate = factory(&this.cwd, &this.dir, label);
        let gate_for_record = Arc::clone(&gate);
        let controller = Arc::clone(this);
        std::thread::spawn(move || {
            gate_for_record.wait(std::time::Duration::from_secs(300));
            record_message(&controller, &record, None);
        });
        return (gate, recorded);
    }
    let workdir = this.cwd.clone();
    let session = this.dir.clone();
    let home = this
        .auth_json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(freehand_session::paths::home);
    let user_home = home_dir();
    let label = label.to_string();
    let controller = Arc::clone(this);
    let slot = Arc::clone(&recorded);
    let record_for_thread = record;
    let gate = tools_gate_after(move || {
        if let Some(after) = after {
            after.wait(std::time::Duration::from_secs(300));
        }
        let store = snapshots::open_under(&home, &user_home, &workdir, &session)
            .map_err(|error| format!("the file snapshot could not be opened: {error}"))?;
        let commit = snapshots::checkpoint(&store, &label)
            .map_err(|error| format!("the file snapshot could not be taken: {error}"))?;
        *slot.lock().unwrap_or_else(|error| error.into_inner()) = commit.clone();
        record_message(&controller, &record_for_thread, commit);
        Ok(())
    });
    (gate, recorded)
}

/// `asked.splitlines()[0][:80]` (`control.Controller.asked`): the label a turn's checkpoint carries.
///
/// A Python character slice, not a byte slice: a message whose first line is CJK must not be cut mid-character.
pub fn snapshot_label(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(80).collect()
}

/// `control.Controller.turn`: the turn, and the queue behind it, until nothing is left to start.
///
impl Controller {
    /// The turn engine's [`ModelClient`] (H1): built on the first turn and reused by the later turns.
    ///
    /// Building one per turn meant a fresh call trace on the same session directory every time: `Trace::new` takes
    /// the exclusive `calltrace.lock`, so a client built while the previous one was still alive waited 3 s and then
    /// got no trace at all (swallowed by `.ok()`, F16). The client now borrows the session's shared handles
    /// ([`Controller::shared`]) and is cached; the cache is dropped when something a client is built from changes —
    /// the provider/model/endpoint/credential settings in the config, the session id, or `auth.json` itself, so a
    /// sign-in or a saved key written while the session is open still reaches the next turn.
    pub(super) fn turn_client(&self, cfg: &Value, session_id: &str) -> Result<Arc<dyn ModelClient>, String> {
        let key = turn_client_key(cfg, session_id, &self.auth_json);
        let mut slot = self.turn_client.lock().unwrap_or_else(|error| error.into_inner());
        if let Some((cached_key, client)) = slot.as_ref() {
            if *cached_key == key {
                return Ok(Arc::clone(client));
            }
        }
        let client = (self.client_factory)(cfg, session_id, Some(&self.shared))?;
        *slot = Some((key, Arc::clone(&client)));
        Ok(client)
    }
}

/// What a [`SendClient`](freehand_agent::send_client::SendClient) bakes in when it is built, as one comparable
/// string: the config keys that pick the provider, the endpoint and the credential, the session id, and the
/// `auth.json` modification time (a `login` during the session changes it).
fn turn_client_key(cfg: &Value, session_id: &str, auth_json: &Path) -> String {
    let mut key = json!({
        "provider": cfg.get(k::PROVIDER),
        "model": cfg.get(k::MODEL),
        "api_base": cfg.get(k::API_BASE),
        "api_key_env": cfg.get(k::API_KEY_ENV),
        "auth": cfg.get(k::AUTH),
        "session_id": session_id,
    })
    .to_string();
    if let Ok(modified) = std::fs::metadata(auth_json).and_then(|meta| meta.modified()) {
        key.push('|');
        key.push_str(&format!("{modified:?}"));
    }
    key
}
