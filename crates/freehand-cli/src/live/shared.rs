//! The numbers and settings the live interface reads between events (`Shared`).

use freehand_core::keys as k;

use super::*;

/// What the interface reads between events: the footer every tick, a command on demand.
///
/// A mutex, not a channel: these are shared reads and the critical sections are a handful of field copies. The turn
/// worker writes them when a turn starts, when it ends, and on the events that carry counts.
pub struct Shared {
    pub dir: PathBuf,
    pub cwd: PathBuf,
    pub cfg: Map<String, Value>,
    pub model: String,
    pub effort: String,
    pub provider: String,
    pub context_used: u64,
    pub context_window: Option<u64>,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub transcript_edits: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cost_usd: f64,
    pub cost_known: bool,
    pub turn: u64,
    /// Display-only settings: `/thinking`, `/theme`, `/vim`, `/mouse`.
    pub thinking: String,
    pub theme: String,
    pub vim: bool,
    pub mouse: bool,
    /// When the running turn started; `None` while idle.
    pub started: Option<Instant>,
    /// The next message is this session's first, so it carries the `<context>` block (`ui.Interactive.start_turn`).
    pub fresh: bool,
    /// `meta["t0"]`: the wall clock the session started at (for the status-line payload's `elapsed_s`).
    pub t0: Option<f64>,
    /// `meta["status"]`: `"idle"`, `"running"`, or the last turn's status.
    pub status: String,
    /// The user's status-line command (`hooks.StatusLineCommand`); shared by the session and the turn.
    pub status_cmd: Option<StatusLineCommand>,
    /// The session's question box and the queue its answers travel through (`questions.Questions`, 0.2.1).
    pub questions: Arc<freehand_agent::questions::Questions>,
    pub answer_outbox: Arc<Mutex<std::collections::VecDeque<String>>>,
}

impl Shared {
    pub(super) fn new(dir: PathBuf, cwd: PathBuf, cfg: Map<String, Value>) -> Shared {
        let settings = read_settings();
        let meta = read_meta(&dir);
        let (questions, answer_outbox) = question_box::bridge();
        let mut shared = Shared {
            model: string_field(&cfg, "model"),
            effort: string_field(&cfg, "reasoning_effort"),
            provider: string_field(&cfg, "provider"),
            context_window: cfg.get(k::CONTEXT_WINDOW).and_then(Value::as_u64).filter(|w| *w > 0),
            dir,
            cwd,
            cfg,
            context_used: 0,
            model_calls: 0,
            tool_calls: 0,
            transcript_edits: 0,
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            cost_usd: 0.0,
            cost_known: true,
            turn: 0,
            thinking: settings
                .get("show_thinking")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("titles")
                .to_string(),
            theme: settings
                .get("theme")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_string(),
            vim: settings.get(k::EDITOR_MODE).and_then(Value::as_str) == Some("vim"),
            mouse: settings.get(k::MOUSE).and_then(Value::as_bool).unwrap_or(true),
            started: None,
            fresh: false,
            t0: None,
            status: "idle".to_string(),
            status_cmd: None,
            questions,
            answer_outbox,
        };
        if !meta.is_null() {
            shared.apply_meta(&meta);
        }
        shared
    }

    /// Adopt `meta.json`'s counters and cost, keeping the fields the interface owns untouched.
    pub(super) fn apply_meta(&mut self, meta: &Value) {
        let counter = |key: &str| meta.get(key).and_then(Value::as_u64).unwrap_or(0);
        self.turn = counter("turn");
        self.model_calls = counter("model_calls");
        self.tool_calls = counter("tool_calls");
        self.transcript_edits = counter("transcript_edits");
        self.input_tokens = counter("input_tokens");
        self.output_tokens = counter("output_tokens");
        self.cached_tokens = counter("cached_tokens");
        self.context_used = counter("last_context_tokens");
        self.cost_usd = meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
        self.cost_known = meta.get("cost_known").and_then(Value::as_bool).unwrap_or(true);
        if let Some(t0) = meta.get("t0").and_then(Value::as_f64) {
            self.t0 = Some(t0);
        }
        if let Some(status) = meta.get("status").and_then(Value::as_str) {
            self.status = status.to_string();
        }
    }
}
