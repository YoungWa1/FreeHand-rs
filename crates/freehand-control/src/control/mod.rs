//! The `Controller`: a session's event log, the state an interface reads around it, and the turn it runs.
//!
//! Ported from `control.item_summary` (state, emit, replay), `control.item_summary` (`send`), `control.item_summary`
//! (`work`), `control.item_summary` (`interrupt`), `control.item_summary` (history, item_summary),
//! `control.item_summary` (context), and `server.Hub.overview` (listed sessions, projects, overview).
//!
//! **Threading** (`docs/06-impl-server.md` §4.2): `Agent::submit` and the model call are blocking, so a turn runs on
//! `spawn_blocking` with its own current-thread runtime, and every lock here is a `std::sync::Mutex` that is never
//! held across an `.await`. The `Agent` is taken out of [`Runtime`] for the length of one turn and put back before
//! `busy` is cleared, so a reader that sees `busy == false` can rely on the agent being present.
//!
//! **Cancellation** (`control.Controller.interrupt`): `interrupt` flips `stopping` (emitting `stopping` once) and cancels the
//! turn's token, which is a clone kept aside so `interrupt` never needs the agent a worker is holding. A cancelled
//! interactive turn is **not** a crash: `Agent::run` returns `RunOutcome::Cancelled` and this controller emits
//! `turn_end{status:"interrupted"}`, then `idle` — the headless `crashes += 1` path belongs to `freehand -p` only.
//!
//! **What is deliberately absent**: the journal watcher. The suggestion worker (P23) is here: one extra model call of
//! its own, in [`Controller::suggest`], never inside a turn. A `steer` message sent while busy is handed to the
//! session's [`SteerHandle`]: text-only messages go into the live Responses socket when one is open, and anything the
//! socket did not take is drained by the worker as the next turn (`take_pending`, exactly like `control.Controller`).
//!
//! The on-disk reads are the real contract: `session.json` merged with `.state/meta.json` and `messages.json`, the
//! per-session `config.json`, `transcript.json` and `log/journal.jsonl`. `settings.json` (`config.json` in
//! `FREEHAND_HOME`) is read through [`read_settings`], which keeps upstream's distinction between "no file" (`{}`)
//! and "a file that cannot be used" (an error the caller turns into a 409 `refused`).
mod actions;
mod connections;
mod messages;
mod observe;
mod session;
mod settings;
mod suggest;
#[cfg(test)]
mod tests_021;
#[cfg(test)]
mod tests_022;
mod turn;
use crate::http::reply;
use crate::hub::Hub;
use crate::sse::Session;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
pub use connections::{activate, clean_models, materialize, picker_config, CONNECTION_SETTINGS};
use freehand_agent::agent::{tools_gate_after, Agent, Control, RunOutcome, SteerHandle, ToolsGate};
use freehand_agent::questions::Questions;
use freehand_agent::send_client::credentials_problem;
use freehand_agent::transcript::{py_dumps_indent, save_meta, save_transcript};
use freehand_agent::turn::ModelClient;
pub use freehand_core::activity::doing;
pub(crate) use freehand_core::activity::doing_kind;
pub use freehand_core::py::py_str_or_empty_opt as py_str_or_empty;
use freehand_core::{keys as k, py::truthy_opt as truthy};
use freehand_workbench::export::{timeline, TimelineEntry};
use freehand_workbench::snapshots::{self, Change};
pub use messages::*;
use serde_json::{json, Map, Value};
pub use session::*;
pub use settings::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
pub use suggest::*;
pub use turn::*;
/// `server.Hub.projects`: projects listed in the sidebar, and sessions sent for each, at first.
pub const MAX_LISTED: usize = 60;
/// `ui`.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// `session.TITLE_PROMPT`: the system prompt of the one naming call.
const TITLE_PROMPT: &str = "You name conversations. Given the start of one, reply with a title for it and nothing \
                             else: at most six words, in the language the person writes in, without quotes, Markdown \
                             or a full stop. Do not call a tool.";

/// `session.TITLE_PROMPT` and `agent.DEFAULT_CONFIG`.
pub const DEFAULT_MODEL: &str = "gpt-6.1-sol";
pub const DEFAULT_PROVIDER: &str = "openai-responses";
pub const DEFAULT_EFFORT: &str = "high";
pub const DEFAULT_API_KEY_ENV: &str = "OPENAI_API_KEY";

/// A route's failure, already shaped as the reply the source sends.
///
/// `ApiError` (`server.ApiError`) carries its own status and payload; `SettingsError` is mapped to **409**
/// `{"error", "code": "refused", "detail": ""}` (`server.ApiError`, `975-976`) — that is the "the configuration
/// is broken" branch `POST /api/sessions` can hit before it creates anything.
#[derive(Debug)]
pub enum RouteError {
    Api { status: StatusCode, payload: Value },
    Settings { message: String },
}

impl RouteError {
    /// `raise ApiError(status, message)`.
    pub fn api(status: StatusCode, message: impl Into<String>) -> Self {
        RouteError::Api {
            status,
            payload: json!({ "error": message.into(), "code": "error" }),
        }
    }

    /// `raise ApiError(status, message, code, **extra)`.
    pub fn api_with(status: StatusCode, message: impl Into<String>, code: &str, extra: Value) -> Self {
        let mut payload = Map::new();
        payload.insert("error".into(), Value::String(message.into()));
        payload.insert("code".into(), Value::String(code.into()));
        if let Value::Object(map) = extra {
            for (key, value) in map {
                payload.insert(key, value);
            }
        }
        RouteError::Api {
            status,
            payload: Value::Object(payload),
        }
    }

    pub fn into_response(self) -> Response {
        match self {
            RouteError::Api { status, payload } => reply::json(status, payload),
            RouteError::Settings { message } => reply::json(
                StatusCode::CONFLICT,
                json!({ "error": message, "code": "refused", "detail": "" }),
            ),
        }
    }
}

impl IntoResponse for RouteError {
    fn into_response(self) -> Response {
        RouteError::into_response(self)
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// The Controller

/// Where a controller's [`ModelClient`] comes from. Production is [`freehand_agent::send_client::build_client`]; a
/// test injects a scripted one so nothing here ever touches the network. The second argument is the session id (the
/// provider headers carry it, `providers.Responses.strip_reasoning`); the third is the session's shared transport
/// handles (H1), which the production factory borrows so every turn's client uses the one call trace and the same
/// WebSocket/Copilot/HTTP state. A scripted factory ignores it.
pub type ClientFactory = dyn Fn(&Value, &str, Option<&Arc<freehand_agent::send_client::SessionShared>>) -> Result<Arc<dyn ModelClient>, String>
    + Send
    + Sync;

/// The factory a folder-less test controller gets: [`freehand_agent::send_client::build_client`] in the
/// [`ClientFactory`] shape, ignoring the session-shared handles it has none of.
fn detached_factory(
    cfg: &Value,
    session_id: &str,
    _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>,
) -> Result<Arc<dyn ModelClient>, String> {
    freehand_agent::send_client::build_client(cfg, session_id)
}

/// `Mutex::lock` that survives a panicking holder: every one of these locks guards plain data, so a poisoned lock
/// is still usable and refusing to serve the session would be worse than reading it.
fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state of one session's turn engine, under one lock.
///
/// `agent` is `Some` unless a turn is running: the worker takes it out, drives it, and puts it back before `busy`
/// turns false. Keeping both in the same `Mutex` is what makes that invariant observable.
struct Runtime {
    agent: Option<Agent>,
    /// The steering half of the agent while a worker owns the whole `Agent` (`control.Controller.send`: `send` touches
    /// `self.agent` from the HTTP thread). Cleared when the agent comes back at the end of a turn.
    steer: Option<SteerHandle>,
    /// Why `Agent::open` failed, if it did (`control.Controller.send` constructs it in `__init__`, so a failure surfaces
    /// on the first request rather than at construction time). Every `send` on this session refuses with this.
    failure: Option<String>,
    busy: bool,
    stopping: bool,
    /// `self.queued` (`control.Controller.messages`): the texts of messages waiting, for the input's counter.
    queued: Vec<String>,
    /// `self.waiting` (`control.Controller.messages`): `{id, text, mode, images}` per waiting message, for `unqueue`.
    waiting: Vec<Value>,
    /// `self.deferred` (`control.Controller.messages`): the messages waiting behind the running turn, with the mode they were
    /// sent with, started as a new turn when this one ends. Upstream keeps `queue` here and delivers `steer` into
    /// the running request; `Agent` has no such seam yet, so both wait here and the mode is only reported back.
    deferred: Vec<(String, Vec<(String, Vec<u8>)>, String)>,
    /// `self._interrupted_event` (`control.Controller.messages`): the `turn_end` receipt, emitted in `work`'s `finally`, before
    /// `idle`, so "Stopped" on the page means rewind is already safe.
    interrupted: Option<Value>,
    /// `self.pending` (`control.Controller.messages`): settings chosen while a turn runs, applied once it is over. A `Vec` because
    /// Python's dict keeps insertion order and `apply_pending` applies in it.
    pending: Vec<(String, Value)>,
    /// `self.doing` (`control.py`): what the running turn is at, for Activity's live line and `state()["resuming"]`.
    doing: Option<Value>,
    /// `self.retry` (`control.py`): the retry attempt in flight, cleared by the next progress event or turn end.
    retry: Option<Value>,
    /// `self.transport_notice` (`control.py`): the fallback notice shown until the next model call or turn end.
    transport_notice: Option<Value>,
    asked_at: f64,
    /// Short-lived actions (undo/rewind/remove/...) that require an idle session (F86): `send` refuses while
    /// any is in flight, and `idle_guard` refuses to start while a turn is running.
    idle_ops: usize,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            agent: None,
            steer: None,
            failure: None,
            busy: false,
            stopping: false,
            queued: Vec::new(),
            waiting: Vec::new(),
            deferred: Vec::new(),
            interrupted: None,
            pending: Vec::new(),
            doing: None,
            retry: None,
            transport_notice: None,
            asked_at: 0.0,
            idle_ops: 0,
        }
    }
}

/// How a controller builds the gate a turn's commands wait on: `(workdir, session, label) -> gate`.
///
/// `A-M8-04`'s test seam. A real controller uses the checkpoint closure in [`Controller::start_tools_gate`]; a test
/// installs one of these so the snapshot's duration and failure are its to control.
pub type ToolsGateFactory = dyn Fn(&Path, &Path, &str) -> Arc<ToolsGate> + Send + Sync;

/// One session: its folder, its working directory, its event log, and the agent that runs its turns.
pub struct Controller {
    dir: PathBuf,
    cwd: PathBuf,
    log: Arc<Session>,
    /// False for a controller a test registered without a session folder: [`Controller::state`] then returns whatever
    /// state it was given instead of reading a disk that is not there.
    on_disk: bool,
    runtime: Mutex<Runtime>,
    /// The cancellation handle of the turn in flight. `Control` is a cheap handle onto the token, so `interrupt` can
    /// reach the running turn without the `Agent` its worker thread is holding.
    cancel: Mutex<Option<Control>>,
    client_factory: Arc<ClientFactory>,
    /// `agent.request_ends` (`agent.Agent`): the session's Anthropic prompt-cache history. Each turn builds its own
    /// client, so the Controller — which outlives the turns, as the upstream agent does — is what keeps it.
    request_ends: Arc<std::sync::Mutex<Vec<usize>>>,
    /// `~/.freehand/auth.json` (`providers.api_key`'s second source). Injectable so a test never reads the real one.
    auth_json: PathBuf,
    /// `auth.home()`: where the model cache (`models.json`) lives; injected with the hub's home so `efforts` reads the
    /// same cache `/api/models` writes.
    home: PathBuf,
    /// `<FreeHand home>/config.json`, the document a `config` action writes outside the session.
    pub settings_path: Option<PathBuf>,
    /// `self.closed` (`control.Controller`): the hub removed this session, so an `Arc` a caller still holds must not be
    /// used to answer for it again.
    closed: AtomicBool,
    /// `self.titling` (`control.Controller`): one auto-title try per opened session; a failed one is not repeated.
    titling: AtomicBool,
    /// `self.suggestions` (`control.Controller`): the one optional prediction of the person's next message.
    suggestions: Mutex<SuggestionStore>,
    /// `self.suggestion_turn` (`control.Controller`): the turn a suggestion belongs to. A request naming another turn is
    /// `stale`, which is how a page that reloaded cannot bill an old suggestion again.
    suggestion_turn: Mutex<Option<String>>,
    /// A test seam for the turn's snapshot gate (`A-M8-04`). `None` — every real controller — takes the actual
    /// checkpoint in [`Controller::start_tools_gate`]; a test installs a slow or failing closure with
    /// [`Controller::set_tools_gate_factory`] so the ordering can be observed without git and without timing being
    /// the only evidence. It sits behind a mutex because the controller is already behind an `Arc` by the time a
    /// test can reach it.
    tools_gate_factory: Mutex<Option<Arc<ToolsGateFactory>>>,
    /// How large the journal was when this process last looked (`control.Controller`), so `watch` can see another
    /// process's writes without re-reading the file on every tick.
    journal_seen: std::sync::atomic::AtomicU64,
    /// `self.elsewhere` (`control.Controller`): another process was running this session at the last look.
    elsewhere: std::sync::atomic::AtomicBool,
    /// `control.Controller.fresh`: the next message is this session's first, so it carries `<context>`.
    fresh: AtomicBool,
    /// `control.Controller.mcp_names`: `None` reads the person's settings at injection time (web); ACP sets the
    /// session's own list (the person's servers plus the client's private ones).
    mcp_names: Mutex<Option<Vec<String>>>,
    /// `control.Controller.mcp_refresh`: a context block to prepend to the next message on an existing session.
    mcp_refresh: Mutex<Option<String>>,
    /// The last turn's snapshot gate and the commit it recorded: `_wait_snapshot` (`control.Controller`) uses the
    /// first, and `finish_turn` reads the second for `report_changes`.
    snapshot: Mutex<Option<(Arc<ToolsGate>, Arc<Mutex<Option<String>>>)>>,
    /// Serialises a persisted history read against `emit`. The initial page load returns `{seq, history}` and then
    /// opens SSE with `after=seq`; without one lock for both halves, an event landing between the history read and
    /// the seq read is either skipped by the cursor or replayed on top of a history that already contains it.
    snapshot_order: Mutex<()>,
    /// `self.history_index` (`control.Controller`): turn boundaries and a small parsed tail for paged history.
    history_index: session::HistoryIndex,
    /// The reply currently being streamed (`_said`, `_said_at`, `_reply_start`), for a page opened mid-reply.
    reply: Mutex<ReplyState>,
    /// Serialises `messages.json` read-modify-write across concurrent turns and snapshot callbacks.
    messages_lock: Mutex<()>,
    /// The session's shared transport handles (H1), the same ones [`Agent::open`] created for this session: the
    /// call trace (held for the session's lifetime), the WebSocket state, the Copilot adapter and the HTTP carrier.
    /// The turn engine's client factory borrows them, so a second client never waits on `calltrace.lock`.
    shared: Arc<freehand_agent::send_client::SessionShared>,
    /// The turn engine's [`ModelClient`] (H1): built on the first turn and reused by the later ones, as long as the
    /// config that shapes a client does not change (see [`Controller::turn_client`]).
    turn_client: Mutex<Option<(String, Arc<dyn ModelClient>)>>,
    /// `self.questions` (`control.Controller.__init__`, 0.2.0): the host's `request_user_input` collector.
    ///
    /// Created by [`Controller::install_user_input`] rather than in a constructor because its two callbacks
    /// (`questions_changed` and `send`) need an `Arc<Controller>`: upstream's `threading.RLock` and its bound methods
    /// come for free there, while a Rust value cannot hold a strong reference to itself. A controller no interface
    /// installed it on (ACP, or a test) answers `questions: []` in [`Controller::state`], which is what an upstream
    /// collector with nothing pending answers too.
    questions: OnceLock<Arc<Questions>>,
    /// `self.pending_returns` (`control.Controller.__init__`, 0.2.0): the `returned` events the page may not have
    /// seen yet. A tab can leave before a follow-up is returned, so the next page load hands them back with its
    /// cursor (`opening_history`).
    pending_returns: Mutex<Vec<Value>>,
    /// `self._file_reverts` (`control.Controller.__init__`, 0.2.0): `before` snapshot -> `(expected, paths)` for
    /// `put_back(recovery)`. Several single-file reverts can be visible at once; the forced rewind's own recovery
    /// slot (`snapshots.overwritten`) is never used for them. Insertion-ordered and capped at 16, like the source.
    file_reverts: Mutex<Vec<(String, (String, Vec<String>))>>,
    /// Serializes a stream subscribing (and registering its question `watch`) with `questions.finish_turn`:
    /// upstream both run under the controller's `RLock`, so a live form can never miss the check ending a turn.
    question_gate: Mutex<()>,
}

#[derive(Debug, Default)]
struct ReplyState {
    said: String,
    said_at: usize,
    /// `self._said_turn` (0.2.1): the turn of the reply being streamed, for the page's `said_turn`.
    said_turn: Option<Value>,
    reply_start: u64,
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let runtime = self.lock_runtime();
        f.debug_struct("Controller")
            .field("dir", &self.dir)
            .field("cwd", &self.cwd)
            .field("seq", &self.log.seq())
            .field("busy", &runtime.busy)
            .field("stopping", &runtime.stopping)
            .field("queued", &runtime.queued.len())
            .finish()
    }
}

impl Controller {
    /// `Hub.controller` (`server.Hub.controller`): the folder exists and holds a `session.json`; `cwd` comes from it.
    ///
    /// The `Agent` is opened here, which is "when the session is opened" in upstream's sense (`Controller.__init__`
    /// does it, `control.Controller.__init__`). A failure is kept as [`Runtime::failure`] instead of panicking the request:
    /// the route that needs an agent turns it into the 500 envelope.
    pub fn from_dir(dir: PathBuf, fallback_cwd: &Path) -> Self {
        // The ACP entry builds controllers this way; without `auth.json` a saved key or a ChatGPT sign-in would not
        // reach its turns (`providers._TrackedNetStream.__init__`, `agent.ModelError.__init__`).
        let auth_json = freehand_session::paths::auth_json();
        Self::from_dir_with(
            dir,
            fallback_cwd,
            Arc::new(
                move |cfg: &Value,
                      session_id: &str,
                      _shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| {
                    freehand_agent::send_client::build_client_with_auth(cfg, session_id, Some(auth_json.as_path()))
                },
            ),
        )
    }

    /// [`Controller::from_dir`] with an injected client factory: the turn tests drive a scripted model this way.
    pub fn from_dir_with(dir: PathBuf, fallback_cwd: &Path, client_factory: Arc<ClientFactory>) -> Self {
        let info = read_session(&dir).unwrap_or_else(|| json!({}));
        let cwd = info
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| fallback_cwd.to_path_buf());
        let id = dir_name(&dir);
        let home = freehand_session::paths::home();
        let state = state_of(&dir, &cwd, &freehand_session::paths::auth_json(), &home, None);
        let suggestions = Mutex::new(SuggestionStore::open(&suggestion_state_path(&dir)));
        let suggestion_turn = Mutex::new(saved_suggestion_turn(&dir));
        let (agent, failure) = match Agent::open(&dir, Value::Object(config_of(&dir))) {
            Ok(agent) => (Some(agent), None),
            Err(error) => (None, Some(format!("This session's agent could not be opened: {error}"))),
        };
        let fresh = agent
            .as_ref()
            .map(|agent| !agent.resumed || agent.store.items.is_empty())
            .unwrap_or(true);
        // H1: the session's shared transport handles are the ones `Agent::open` just created; a controller whose
        // agent failed to open still gets a session-rooted set so the factory signature stays uniform.
        let shared = agent
            .as_ref()
            .map(|agent| Arc::clone(&agent.shared))
            .unwrap_or_else(|| Arc::new(freehand_agent::send_client::SessionShared::for_session(&dir)));
        let controller = Self {
            dir,
            cwd,
            log: Session::new(id, state),
            on_disk: true,
            runtime: Mutex::new(Runtime {
                agent,
                failure,
                ..Runtime::default()
            }),
            cancel: Mutex::new(None),
            client_factory,
            shared,
            turn_client: Mutex::new(None),
            auth_json: freehand_session::paths::auth_json(),
            home: freehand_session::paths::home(),
            settings_path: Some(freehand_session::paths::settings_path()),
            request_ends: Arc::new(std::sync::Mutex::new(Vec::new())),
            closed: AtomicBool::new(false),
            titling: AtomicBool::new(false),
            suggestions,
            suggestion_turn,
            tools_gate_factory: Mutex::new(None),
            snapshot: Mutex::new(None),
            snapshot_order: Mutex::new(()),
            history_index: session::HistoryIndex::new(),
            reply: Mutex::new(ReplyState::default()),
            messages_lock: Mutex::new(()),
            journal_seen: std::sync::atomic::AtomicU64::new(0),
            elsewhere: std::sync::atomic::AtomicBool::new(false),
            fresh: AtomicBool::new(fresh),
            mcp_names: Mutex::new(None),
            mcp_refresh: Mutex::new(None),
            questions: OnceLock::new(),
            pending_returns: Mutex::new(Vec::new()),
            file_reverts: Mutex::new(Vec::new()),
            question_gate: Mutex::new(()),
        };
        controller.mark_journal();
        // `control.Controller.__init__` (0.2.1): overlay the user's conversation preferences on the opened agent.
        controller.refresh_conversation_settings();
        controller
    }

    /// A controller whose event log a test owns: the SSE tests register one without a folder (`m6_core.rs`). The
    /// log itself is shared, so events the test emits are the ones the stream reconnects to.
    pub fn detached(sid: &str, state: Value) -> Self {
        Self {
            dir: PathBuf::from(sid),
            cwd: PathBuf::new(),
            log: Session::new(sid, state),
            on_disk: false,
            runtime: Mutex::new(Runtime::default()),
            cancel: Mutex::new(None),
            client_factory: Arc::new(detached_factory),
            shared: Arc::new(freehand_agent::send_client::SessionShared::new()),
            turn_client: Mutex::new(None),
            auth_json: freehand_session::paths::auth_json(),
            home: freehand_session::paths::home(),
            settings_path: Some(freehand_session::paths::settings_path()),
            request_ends: Arc::new(std::sync::Mutex::new(Vec::new())),
            closed: AtomicBool::new(false),
            titling: AtomicBool::new(false),
            suggestions: Mutex::new(SuggestionStore::open(&suggestion_state_path(Path::new(sid)))),
            suggestion_turn: Mutex::new(None),
            tools_gate_factory: Mutex::new(None),
            snapshot: Mutex::new(None),
            snapshot_order: Mutex::new(()),
            history_index: session::HistoryIndex::new(),
            reply: Mutex::new(ReplyState::default()),
            messages_lock: Mutex::new(()),
            journal_seen: std::sync::atomic::AtomicU64::new(0),
            elsewhere: std::sync::atomic::AtomicBool::new(false),
            fresh: AtomicBool::new(true),
            mcp_names: Mutex::new(None),
            mcp_refresh: Mutex::new(None),
            questions: OnceLock::new(),
            pending_returns: Mutex::new(Vec::new()),
            file_reverts: Mutex::new(Vec::new()),
            question_gate: Mutex::new(()),
        }
    }

    /// A controller around an event log a test already holds: its `seq`, `busy` flag and buffered events survive.
    pub fn with_log(sid: &str, log: Arc<Session>) -> Self {
        Self {
            dir: PathBuf::from(sid),
            cwd: PathBuf::new(),
            log,
            on_disk: false,
            runtime: Mutex::new(Runtime::default()),
            cancel: Mutex::new(None),
            client_factory: Arc::new(detached_factory),
            shared: Arc::new(freehand_agent::send_client::SessionShared::new()),
            turn_client: Mutex::new(None),
            auth_json: freehand_session::paths::auth_json(),
            home: freehand_session::paths::home(),
            settings_path: Some(freehand_session::paths::settings_path()),
            request_ends: Arc::new(std::sync::Mutex::new(Vec::new())),
            closed: AtomicBool::new(false),
            titling: AtomicBool::new(false),
            suggestions: Mutex::new(SuggestionStore::open(&suggestion_state_path(Path::new(sid)))),
            suggestion_turn: Mutex::new(None),
            tools_gate_factory: Mutex::new(None),
            snapshot: Mutex::new(None),
            snapshot_order: Mutex::new(()),
            history_index: session::HistoryIndex::new(),
            reply: Mutex::new(ReplyState::default()),
            messages_lock: Mutex::new(()),
            journal_seen: std::sync::atomic::AtomicU64::new(0),
            elsewhere: std::sync::atomic::AtomicBool::new(false),
            fresh: AtomicBool::new(true),
            mcp_names: Mutex::new(None),
            mcp_refresh: Mutex::new(None),
            questions: OnceLock::new(),
            pending_returns: Mutex::new(Vec::new()),
            file_reverts: Mutex::new(Vec::new()),
            question_gate: Mutex::new(()),
        }
    }

    /// A folder-backed controller with a scripted client and an `auth.json` of the test's own.
    pub fn testing(dir: PathBuf, fallback_cwd: &Path, client_factory: Arc<ClientFactory>, auth_json: PathBuf) -> Self {
        let mut controller = Self::from_dir_with(dir, fallback_cwd, client_factory);
        controller.auth_json = auth_json.clone();
        controller.home = auth_json
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(freehand_session::paths::home);
        controller.refresh_state();
        controller
    }

    fn lock_runtime(&self) -> std::sync::MutexGuard<'_, Runtime> {
        self.runtime.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn session(&self) -> Arc<Session> {
        Arc::clone(&self.log)
    }

    /// The FreeHand home this controller reads its model cache from. [`Hub`] sets it to its injected home so a test
    /// never consults the machine's real `models.json`; the constructor default is `auth.home()`.
    pub fn set_home(&mut self, home: PathBuf) {
        self.home = home;
    }

    /// The settings document this controller reads `session_titles` and friends from. [`Hub`] sets it to its injected
    /// `settings_path` for the same reason as [`Self::set_home`]: the constructor default is the machine's own
    /// `config.json`, which a test must not read (and whose `session_titles` would otherwise decide whether a turn
    /// makes upstream's extra title call).
    pub fn set_settings_path(&mut self, path: Option<PathBuf>) {
        self.settings_path = path;
        // `control.Controller.follow_output.read`: the controller attaches the person's hooks the moment the session is opened. The Hub
        // injects its own `config.json` first, so a test home's hooks (usually none) are the ones read.
        if let Some(path) = self.settings_path.clone() {
            let cwd = self.cwd.clone();
            if let Some(agent) = self.lock_runtime().agent.as_mut() {
                agent.attach_hooks(&path, &cwd);
            }
        }
    }

    /// `control.Controller.mcp_names`: set by ACP to the session's server list (person + private); `None` (web)
    /// reads the settings at the moment the first message is injected.
    pub fn set_mcp_names(&self, names: Vec<String>) {
        *self.mcp_names.lock().unwrap_or_else(PoisonError::into_inner) = Some(names);
    }

    /// `control.Controller.mcp_refresh`: ACP's note when a loaded session's MCP list changed.
    pub fn set_mcp_refresh(&self, text: Option<String>) {
        *self.mcp_refresh.lock().unwrap_or_else(PoisonError::into_inner) = text;
    }

    /// `Controller.__init__(user_input=True)` (`control.Controller.__init__`, 0.2.0): install the host's question
    /// collector, so a `request_user_input` call reaches this interface and an answer becomes a user message.
    ///
    /// Takes `&Arc<Self>` because the collector's two callbacks (`questions_changed`, and `send` for a late answer)
    /// call back into this controller. Only an interface that can collect answers installs it: the web hub does
    /// (`server.Hub.controller`, `server.Hub.create`), ACP does not.
    pub fn install_user_input(self: &Arc<Self>) {
        if self.questions.get().is_some() {
            return;
        }
        let changed = {
            let weak = Arc::downgrade(self);
            move || {
                if let Some(controller) = weak.upgrade() {
                    controller.questions_changed();
                }
            }
        };
        let send = {
            let weak = Arc::downgrade(self);
            move |text: &str| match weak.upgrade() {
                // `self.send(text, [], "steer")`: a late answer is a new user message, not a second tool result.
                Some(controller) => {
                    controller
                        .send(text, Vec::new(), "steer")
                        .map(|_| ())
                        .map_err(|error| match error {
                            RouteError::Api { payload, .. } => payload
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("The reply could not be sent.")
                                .to_string(),
                            RouteError::Settings { message } => message,
                        })
                }
                None => Err("This session is no longer open.".to_string()),
            }
        };
        let questions = Arc::new(Questions::new(changed, send));
        // `self.agent.user_input = self.questions`: the tool is offered only when an interface can answer it.
        {
            let mut runtime = self.lock_runtime();
            if let Some(agent) = runtime.agent.as_mut() {
                agent.install_user_input(Arc::clone(&questions));
            }
        }
        let _ = self.questions.set(questions);
    }

    /// `self.questions.snapshot()`: the open `request_user_input` requests, the ones that do not block first.
    pub fn questions(&self) -> Vec<Value> {
        self.questions
            .get()
            .map(|questions| questions.snapshot())
            .unwrap_or_default()
    }

    /// `control.Controller.questions_changed` (0.2.0): the pending list changed, so the page re-reads the whole
    /// state (`{"type": "questions_changed", "state": …}`).
    pub fn questions_changed(&self) {
        let state = self.state();
        self.emit(json!({ "type": "questions_changed", "state": state }));
    }

    /// `control.Controller.answer` (0.2.0): resolve one `request_user_input` request. `None` is an explicit skip;
    /// `Some` must answer every question of the request, with no blank.
    ///
    /// The state check and the answer are in one critical section upstream (its `RLock` is reentrant, so `send`
    /// inside `answer` can take it again). Here the runtime mutex is not reentrant and [`Controller::send`] takes it,
    /// so the `stopping` check is made under the lock and released before the answer.
    pub fn answer(&self, key: &str, answers: Option<&[String]>) -> Result<(), RouteError> {
        if self.lock_runtime().stopping {
            return Err(control_error("This turn is stopping."));
        }
        let Some(questions) = self.questions.get() else {
            // No collector installed: the request cannot exist, which is the source's "no longer pending" answer.
            return Err(control_error("This question is no longer pending."));
        };
        // `questions.answer` raises `ValueError`, which the source turns into a `ControlError`.
        questions.answer(key, answers).map_err(control_error)
    }

    /// `control.Controller.fresh`.
    /// `Controller.context` (F92): the live Agent's items and counters when this process holds it (idle), else the
    /// on-disk snapshot. During a turn the worker owns the Agent, so this falls back to the last saved files.
    pub fn context(&self) -> Value {
        let runtime = self.lock_runtime();
        if let Some(steer) = runtime.steer.as_ref() {
            // The worker owns the Agent during a turn; its turn loop publishes the live snapshot (F92).
            return self::session::context_from_live(&self.dir, &steer.live_context());
        }
        if let Some(agent) = runtime.agent.as_ref() {
            let config = agent.cfg.as_object().cloned().unwrap_or_default();
            return self::session::context_from(&self.dir, &agent.store.items, &config, &agent.meta);
        }
        drop(runtime);
        self::session::context(&self.dir)
    }

    pub fn is_fresh(&self) -> bool {
        self.fresh.load(Ordering::SeqCst)
    }

    /// `control.Controller.turn`'s context injection (F87/F111): the session's first message carries `<context>`
    /// (environment, AGENTS.md/skills when the folder is trusted, MCP servers); a later message carries a pending
    /// `mcp_refresh` note. Every other message passes through unchanged.
    fn prepared_message(&self, agent: &Agent, message: String) -> String {
        // `self.mcp_refresh = None` runs for both branches upstream: a first message carries the context block,
        // not a stale refresh note on the second one.
        let refresh = self.mcp_refresh.lock().unwrap_or_else(PoisonError::into_inner).take();
        if self.fresh.swap(false, Ordering::SeqCst) {
            let trusted = agent.cfg.get(k::PROJECT_INSTRUCTIONS) != Some(&Value::Bool(false));
            let names = self.mcp_names.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let own = format!("{} mcp", freehand_session::skills::own_command());
            let block = freehand_session::skills::context_block(&self.cwd, 40000, trusted, names.as_deref(), &own);
            return block + &message;
        }
        // 0.2.2 removed the `custom_context` prefix: only a pending `mcp_refresh` note goes in front of the message.
        match refresh {
            Some(note) => format!("{note}\n\n{message}"),
            None => message,
        }
    }

    /// `control.Controller.account`. The keys are the source's; values this build cannot know (a turn's cost, the account
    /// text, the suggestion worker) are the neutral value, never a made-up number. The turn flags are overlaid from
    /// [`Runtime`] because they live in memory, not on disk.
    pub fn state(&self) -> Value {
        if !self.on_disk {
            return self.log.state();
        }
        // `control.Controller.turn`: `session.model_efforts(cfg, self.pending.get("model") or cfg.get(k::MODEL))` — a model
        // chosen mid-turn is what the effort list is for, even before the turn ends.
        let pending_model = {
            let runtime = self.lock_runtime();
            runtime
                .pending
                .iter()
                .find(|(key, _)| key == "model")
                .map(|(_, value)| value)
                .filter(|value| truthy(Some(value)))
                .map(py_str_of_value)
        };
        let mut value = state_of(
            &self.dir,
            &self.cwd,
            &self.auth_json,
            &self.home,
            pending_model.as_deref(),
        );
        // `control.Controller.turn`: the turn the person's next message may be predicted from, or null after a turn that did
        // not reply. Read before the runtime lock so the two are never held together.
        let suggestion_turn = lock_or_recover(&self.suggestion_turn).clone();
        {
            let runtime = self.lock_runtime();
            if let Value::Object(map) = &mut value {
                map.insert("busy".to_string(), json!(runtime.busy));
                map.insert(
                    "suggestion_turn".to_string(),
                    suggestion_turn.map_or(Value::Null, Value::String),
                );
                map.insert("stopping".to_string(), json!(runtime.stopping));
                map.insert("retry".to_string(), runtime.retry.clone().unwrap_or(Value::Null));
                map.insert(
                    "transport_notice".to_string(),
                    runtime.transport_notice.clone().unwrap_or(Value::Null),
                );
                map.insert(
                    "resuming".to_string(),
                    json!(doing_kind(runtime.doing.as_ref()) == Some("retrying")),
                );
                map.insert("queued".to_string(), json!(runtime.queued));
                map.insert("queued_messages".to_string(), json!(runtime.waiting));
                // `control.Controller.state` (0.2.0): `"questions": self.questions.snapshot()` — the open
                // `request_user_input` requests the page draws above the input. Read before the runtime lock is
                // dropped: the collector has its own lock and never calls back while holding it.
                map.insert("questions".to_string(), Value::Array(self.questions()));
                // `control.Controller.state` reads `cfg = self.agent.cfg`; the conversation preferences are
                // overlaid there between turns without rewriting config.json (0.2.1), so report the live values.
                if let Some(agent) = runtime.agent.as_ref() {
                    for key in ["progress_updates", "request_user_input", "next_question"] {
                        if let Some(value) = agent.cfg.get(key) {
                            map.insert(key.to_string(), value.clone());
                        }
                    }
                }
                // `control.Controller.turn`: `"pending": dict(self.pending)` — a model chosen mid-turn, not yet applied.
                let mut pending = Map::new();
                for (key, item) in &runtime.pending {
                    pending.insert(key.clone(), item.clone());
                }
                map.insert("pending".to_string(), Value::Object(pending));
            }
        }
        value
    }

    /// The SSE `hello` reads the cached state, so every emit refreshes it (`control.py`'s `state()` is live).
    pub fn refresh_state(&self) {
        if self.on_disk {
            self.log.set_state(self.state());
        }
    }

    /// `control.Controller.__init__`: number the event, notify listeners, and — for `turn_end` — leave the inbox marker
    /// (`control.Controller.__init__`). That marker is written first and its failure is swallowed: an optional file must not
    /// make an otherwise completed turn fail.
    pub fn emit(&self, event: Value) -> u64 {
        let mut event = event;
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("").to_string();
        let incremental = matches!(kind.as_str(), "text" | "reasoning" | "stream" | "tool_output");
        // `control.Controller.emit` (0.2.0): a `returned` event gets an id and is kept, because a tab can leave
        // before a follow-up is returned; `opening_history` hands the ones the page never saw back with the cursor.
        // 0.2.2 also keeps stopped follow-ups: a `turn_end{status:"interrupted"}` with `give_back` gets a return id
        // and is stored as the `returned` event a tab that switched chats mid-Stop loads later.
        let returned = kind == "returned";
        let stopped_followups = kind == "turn_end"
            && event.get("status").and_then(Value::as_str) == Some("interrupted")
            && event.get("give_back").is_some_and(|value| truthy(Some(value)));
        let return_id = if returned || stopped_followups {
            let id = random_hex();
            if let Value::Object(map) = &mut event {
                map.insert("return_id".to_string(), Value::String(id.clone()));
            }
            Some(id)
        } else {
            None
        };
        {
            let mut runtime = self.lock_runtime();
            let next = doing(&event, runtime.doing.as_ref());
            runtime.doing = next;
            if kind == "retry" {
                runtime.retry = Some(event.clone());
            } else if matches!(
                kind.as_str(),
                "model_call" | "text" | "reasoning" | "tool_start" | "retry_end" | "turn_end" | "transport_fallback"
            ) {
                runtime.retry = None;
            }
            if kind == "transport_fallback" {
                runtime.transport_notice = Some(event.clone());
            } else if matches!(kind.as_str(), "model_call" | "turn_end") {
                runtime.transport_notice = None;
            }
        }
        let seq;
        {
            // Same lock as `snapshot_cursor_and_history`: a page loading history observes a cut between whole events.
            let _snapshot_order = self.snapshot_order.lock().unwrap_or_else(PoisonError::into_inner);
            match kind.as_str() {
                "text" => {
                    if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                        lock_or_recover(&self.reply).said.push_str(delta);
                    }
                }
                "turn_end" => {
                    lock_or_recover(&self.reply).said.clear();
                }
                _ => {}
            }
            if kind == "turn_end" && self.on_disk {
                let status = event.get("status").cloned().unwrap_or(Value::Null);
                let replied = matches!(status.as_str(), Some("replied") | Some("done"));
                // `control.Controller.turn`: a turn that replied or was done leaves a *new* turn id — that is what makes
                // the suggestion for the previous turn stale — and any other end leaves none.
                let turn_id = if replied { Some(random_hex()) } else { None };
                *lock_or_recover(&self.suggestion_turn) = turn_id.clone();
                let marker = json!({
                    "outcome": status,
                    "time": now_secs(),
                    "turn_id": turn_id.map_or(Value::Null, Value::String),
                    "summary": event
                        .get("summary")
                        .and_then(Value::as_str)
                        .map(|text| text.chars().take(300).collect::<String>())
                        .unwrap_or_default(),
                });
                // `session._atomic_write_json` (`control.Controller.emit`): a temp file then a rename, so a reader never sees
                // half a marker.
                let path = self.dir.join(".state").join("workbench.json");
                let _ = write_json_atomic(&path, &marker);
            }
            let kept = if returned {
                Some(event.clone())
            } else if stopped_followups {
                Some(json!({
                    "type": "returned",
                    "texts": event.get("give_back").cloned().unwrap_or_else(|| json!([])),
                    "images": event
                        .get("returned_images")
                        .cloned()
                        .filter(|value| value.is_array())
                        .unwrap_or_else(|| json!([])),
                    "return_id": return_id.unwrap_or_default(),
                }))
            } else {
                None
            };
            seq = self.log.emit(event);
            if let Some(mut kept) = kept {
                // `self.pending_returns[event["return_id"]] = event`: the stored copy is the one that was emitted,
                // `seq` included, so a page that later loads it can tell it apart from the replay buffer.
                if let Value::Object(map) = &mut kept {
                    map.insert("seq".to_string(), json!(seq));
                }
                // Keyed by `return_id` (a repeated Stop/return replaces its entry) and bounded so a long session
                // cannot accumulate returned events forever.
                let mut pending = lock_or_recover(&self.pending_returns);
                let id = kept.get("return_id").and_then(Value::as_str).map(str::to_string);
                if let Some(existing) = pending
                    .iter_mut()
                    .find(|item| id.is_some() && item.get("return_id").and_then(Value::as_str) == id.as_deref())
                {
                    *existing = kept;
                } else {
                    const MAX_PENDING_RETURNS: usize = 64;
                    if pending.len() >= MAX_PENDING_RETURNS {
                        let drop = pending.len() + 1 - MAX_PENDING_RETURNS;
                        pending.drain(..drop);
                    }
                    pending.push(kept);
                }
            }
        }
        // H-2（2026-12-24）：`text`/`reasoning`/`stream`/`tool_output` 是增量事件，不改变 state() 的会话汇总；
        // 跳过每个 delta 的全量 refresh_state 读盘（只在状态边界事件后刷新），并把文件 I/O 移出 snapshot_order 锁。
        if !incremental {
            self.refresh_state();
        }
        seq
    }

    pub fn busy(&self) -> bool {
        self.lock_runtime().busy
    }

    /// `c.closed = True` (`server.Hub.busy`): a delete has moved this session to trash.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// A test's way to set the flag without a turn (`routes_extras.rs` clears a stale one the same way).
    pub fn set_busy(&self, busy: bool) {
        self.lock_runtime().busy = busy;
    }

    pub fn seq(&self) -> u64 {
        self.log.seq()
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// The turn engine (`control.Controller.interrupt` send, `600-655` work, `762-778` interrupt)

/// What [`Controller::send`] answers (`control.Controller.interrupt`): a turn was started now, or the message was queued behind
/// the one running.
pub const STARTED: &str = "started";
pub const QUEUED: &str = "queued";

#[cfg(test)]
mod tests;
