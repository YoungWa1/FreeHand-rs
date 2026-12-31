//! Session-scoped transport handles shared by every client built for one session folder.
//!
//! Moved out of `send_client.rs` unchanged.

use super::*;

/// The transport resources a session owns for as long as the session itself lives.
///
/// Upstream (`agent.Agent`) constructs one provider object per session and keeps it across turns. The Rust port
/// builds a [`SendClient`] per turn (the server's `client_factory`), so anything expensive or exclusive has to live
/// here, on a handle owned by the session (`Agent::open` creates one) and merely borrowed by each client:
///
/// * the call trace holds `calltrace.lock` for its whole lifetime; a second `Trace::new` on the same directory waits
///   3 seconds and then fails (previously swallowed with `.ok()`), silently dropping every trace from turn 2 on;
/// * the WebSocket transport state (`_ws_off`, fallback counters), the Copilot child process and the Anthropic
///   prompt-cache breakpoints are session state upstream, not per-call state;
/// * the reqwest HTTP carrier is one handle for the session's timeout config.
///
/// A trace that cannot be opened is logged to the session's `log/harness.log` and journaled once as `trace_error`
/// instead of disappearing behind `.ok()`; [`SessionShared::trace_failure`] exposes the reason for diagnostics.
pub struct SessionShared {
    /// The session folder the shared resources belong to. `None` for a session-less client (`build_client`).
    pub(super) root: Option<PathBuf>,
    /// `agent._trace`: opened at most once per session.
    pub(super) trace: Arc<Mutex<Option<freehand_providers::calltrace::Trace>>>,
    /// Serialises the one opening attempt (a second client built while it waits uses the same result).
    pub(super) trace_init: Mutex<()>,
    pub(super) trace_attempted: std::sync::atomic::AtomicBool,
    pub(super) trace_error: Mutex<Option<String>>,
    /// The session's HTTP carrier, created from the first config it is built with.
    pub(super) http: Mutex<Option<Arc<ReqwestHttp>>>,
    /// The sticky WebSocket state (`_ws_off`, the fallback counters) across the session's calls.
    pub(super) ws: Arc<tokio::sync::Mutex<freehand_providers::ws::TransportState>>,
    /// A Copilot session's one adapter: the child is started once and reused by every turn.
    pub(super) copilot: Arc<Mutex<Option<Copilot>>>,
    /// Text typed while a call is in flight, drained into the socket between frames.
    pub(super) steers: freehand_providers::ws::SteerQueue,
    /// Text the socket reported as steered, for [`ModelClient::take_steered`].
    pub(super) delivered: Arc<Mutex<Vec<String>>>,
    /// `agent.request_ends` (`agent.Agent`): the Anthropic prompt-cache history shared with the Controller.
    pub(super) request_ends: Arc<Mutex<Arc<Mutex<Vec<usize>>>>>,
    /// The last call went over the WebSocket and did not switch yet (F11).
    pub(super) last_ws: Arc<std::sync::atomic::AtomicBool>,
    /// Set by `fallback_http`; the next request applies `TransportState::fallback` under the WS lock.
    pub(super) pending_fallback: Arc<std::sync::atomic::AtomicBool>,
    /// The exact Anthropic wire body of the last request (0.1.6 cache keep-alive), while a tool call runs.
    pub(super) last_wire: Arc<Mutex<Option<Value>>>,
    /// A service that refused a keep-alive (400/404/422) is not asked again this session.
    pub(super) keepalive_off: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for SessionShared {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionShared {
    /// Shared handles with no session folder yet (a session-less `build_client` or a detached test controller).
    pub fn new() -> Self {
        Self {
            root: None,
            trace: Arc::new(Mutex::new(None)),
            trace_init: Mutex::new(()),
            trace_attempted: std::sync::atomic::AtomicBool::new(false),
            trace_error: Mutex::new(None),
            http: Mutex::new(None),
            ws: Arc::new(tokio::sync::Mutex::new(freehand_providers::ws::TransportState::new())),
            copilot: Arc::new(Mutex::new(None)),
            steers: freehand_providers::ws::SteerQueue::new(),
            delivered: Arc::new(Mutex::new(Vec::new())),
            request_ends: Arc::new(Mutex::new(Arc::new(Mutex::new(Vec::new())))),
            last_ws: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_fallback: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_wire: Arc::new(Mutex::new(None)),
            keepalive_off: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Shared handles for the session rooted at `dir` (called by [`crate::agent::Agent::open`]).
    pub fn for_session(dir: &Path) -> Self {
        let mut shared = Self::new();
        shared.root = Some(dir.to_path_buf());
        shared
    }

    /// Open the session's trace once; a failure is recorded, logged and journaled rather than dropped.
    pub(super) fn ensure_trace(&self, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let Some(root) = self.root.as_deref() else { return };
        let _init = self.trace_init.lock().unwrap_or_else(|error| error.into_inner());
        if self.trace_attempted.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let dir = freehand_providers::calltrace::trace_dir(root);
        match freehand_providers::calltrace::Trace::new(&dir) {
            Ok(trace) => {
                *self.trace.lock().unwrap_or_else(|error| error.into_inner()) = Some(trace);
            }
            Err(error) => {
                let message = format!(
                    "the session's call trace at {} could not be opened: {error}",
                    dir.display()
                );
                *self.trace_error.lock().unwrap_or_else(|error| error.into_inner()) = Some(message.clone());
                crate::agent::log_line(root, &message);
                let _ = crate::journal::journal_event(
                    root,
                    "trace_error",
                    json!({"error": error, "dir": dir.display().to_string()}),
                );
            }
        }
    }

    pub(super) fn http_for(&self, cfg: &Value) -> Arc<ReqwestHttp> {
        let mut slot = self.http.lock().unwrap_or_else(|error| error.into_inner());
        Arc::clone(slot.get_or_insert_with(|| Arc::new(ReqwestHttp::new(cfg.clone()))))
    }

    /// Why the session's trace could not be opened, when it failed; `None` means it opened or was never attempted.
    pub fn trace_failure(&self) -> Option<String> {
        self.trace_error
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

/// The one shared-handle set per session folder, for as long as any client or agent holds it.
///
/// `build_client_for_session` only receives the session's folder: two builds for the same folder (two turns of a
/// caller that does not go through the server, a test, a retry path) must still land on the one call trace. A fresh
/// [`SessionShared`] each time would open a second `Trace` for the same directory, which waits 3 s on the exclusive
/// `calltrace.lock` and then fails. The map holds a weak reference, so the handles — and the trace lock — are
/// released when the last holder drops and a later open after that starts a new trace.
fn shared_sessions() -> &'static Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<SessionShared>>> {
    static SHARED: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<SessionShared>>>> =
        std::sync::OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// The shared handles of the session rooted at `dir`, reused while something still holds them.
pub fn shared_for_session(dir: &Path) -> Arc<SessionShared> {
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut sessions = shared_sessions().lock().unwrap_or_else(|error| error.into_inner());
    sessions.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = sessions.get(&key).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    let shared = Arc::new(SessionShared::for_session(dir));
    sessions.insert(key, Arc::downgrade(&shared));
    shared
}
