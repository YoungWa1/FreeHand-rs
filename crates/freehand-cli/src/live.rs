//! The live half of the interactive interface: the session behind the screen and the turn behind `Running …`.
//!
//! `freehand-tui` is written as a value: [`App`] owns the screen and asks two injected traits for everything outside
//! it — [`Session`] for what a slash command reads and changes, [`Turn`] for a message's events. This module is the
//! production implementation of both, and keeping it here (rather than in `freehand-tui`) is what keeps the interface
//! testable without a terminal or a model.
//!
//! # Threads
//!
//! A turn is a worker thread (`docs/06-impl-tui.md` §0.1). The worker owns the [`Agent`] for the whole turn and
//! forwards the observer's events through a channel; the UI thread only reduces them ([`App::pump`]). The numbers the
//! footer reads live in [`Shared`] behind a short-lived mutex, because the footer is drawn on every tick and must
//! never wait for a turn.
//!
//! # Known gaps (honest list, not aspirations)
//!
//! * Tool output is printed as it ends; there is no animated spinner or context-edit stage (`meter.Slam`) — the
//!   renderer has the folding and the footer bar but not the animation (`docs/06-impl-tui.md` §5).
//! * A trusted-folder prompt and `--resume` without an id use a text list rather than the arrow-key picker; the
//!   picker itself is wired (`ask.rs`) and the remaining command surfaces use it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Map, Value};

use freehand_agent::agent::{Agent, Control, RunOutcome};
use freehand_agent::hooks::{self, StatusLineCommand};
use freehand_agent::send_client::{build_client_with_auth, credentials_problem};
use freehand_session::{paths, store};
use freehand_tui::app::{Image, ScreenReset, Turn};
use freehand_tui::ask::{Answer, Interaction, Question};
use freehand_tui::commands::{
    Credential, DiffReport, DiffState, FileChange, Fork, Language, LoginResult, LoginUpdate, LogoutPick, McpServer,
    McpTool, Removed, Resumed, RewindPoint, SessionRow, Skill, Status, UndoState,
};
use freehand_tui::event_kind::EventKind;
// The interface's trait and the store's session type would both be called `Session`; the alias keeps the two apart.
use freehand_core::py::truthy;
use freehand_tui::commands::Session as SessionView;

/// How much of a snapshot patch `/diff` prints; the page uses the same ceiling for its own view.
const DIFF_PATCH_CHARS: usize = 200_000;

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
}

impl Shared {
    fn new(dir: PathBuf, cwd: PathBuf, cfg: Map<String, Value>) -> Shared {
        let settings = read_settings();
        let meta = read_meta(&dir);
        let mut shared = Shared {
            model: string_field(&cfg, "model"),
            effort: string_field(&cfg, "reasoning_effort"),
            provider: string_field(&cfg, "provider"),
            context_window: cfg.get("context_window").and_then(Value::as_u64).filter(|w| *w > 0),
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
            vim: settings.get("editor_mode").and_then(Value::as_str) == Some("vim"),
            mouse: settings.get("mouse").and_then(Value::as_bool).unwrap_or(true),
            started: None,
            fresh: false,
            t0: None,
            status: "idle".to_string(),
            status_cmd: None,
        };
        if !meta.is_null() {
            shared.apply_meta(&meta);
        }
        shared
    }

    /// Adopt `meta.json`'s counters and cost, keeping the fields the interface owns untouched.
    fn apply_meta(&mut self, meta: &Value) {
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

/// The JSON object the user's status-line command receives on stdin (`ui.Interactive.status_payload`).
fn status_payload(shared: &Shared) -> Map<String, Value> {
    let mut payload = Map::new();
    let session = shared
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    payload.insert("session".into(), Value::String(session));
    payload.insert("cwd".into(), Value::String(shared.cwd.to_string_lossy().into_owned()));
    payload.insert("model".into(), shared.cfg.get("model").cloned().unwrap_or(Value::Null));
    payload.insert(
        "provider".into(),
        shared.cfg.get("provider").cloned().unwrap_or(Value::Null),
    );
    payload.insert(
        "effort".into(),
        shared.cfg.get("reasoning_effort").cloned().unwrap_or(Value::Null),
    );
    payload.insert("last_context_tokens".into(), json!(shared.context_used));
    payload.insert("context_window".into(), json!(shared.context_window));
    payload.insert("input_tokens".into(), json!(shared.input_tokens));
    payload.insert("output_tokens".into(), json!(shared.output_tokens));
    payload.insert("cost_usd".into(), json!(shared.cost_usd));
    let elapsed = shared.t0.map(|t0| {
        let seconds = (wall_secs() - t0).max(0.0);
        (seconds * 10.0).round() / 10.0
    });
    payload.insert("elapsed_s".into(), json!(elapsed));
    payload.insert("status".into(), Value::String(shared.status.clone()));
    payload
}

/// The pair the interface is built from: one session, one turn source, one set of numbers.
pub struct Live {
    pub shared: Arc<Mutex<Shared>>,
    pub session: LiveSession,
    pub turn: LiveTurn,
    /// The width the interface renders at; the terminal driver owns it (`output.size()` on every frame).
    pub width: Arc<AtomicUsize>,
}

/// A session driven through the real files: `config.json`, `session.json`, `transcript.json`, snapshots.
pub struct LiveSession {
    shared: Arc<Mutex<Shared>>,
    width: Arc<AtomicUsize>,
    /// Where a `/login` or picker question goes; the interface answers through it (`tui.select`).
    interaction: Arc<Interaction>,
    /// Set when `/new`, `/resume` or `/fork` changed the session: the interface clears the screen and replays this.
    screen: Arc<Mutex<Option<ScreenReset>>>,
    /// Updates from a background sign-in (F32); `App::pump` drains it on every tick.
    login_rx: Option<mpsc::Receiver<LoginUpdate>>,
}

impl LiveSession {
    /// The interface's width, which `/help` and the menus read. The terminal driver updates it on resize.
    pub fn set_width(&self, width: usize) {
        self.width.store(width.max(1), Ordering::Relaxed);
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Write `cfg` back as `config.json`, byte-for-byte the way the Python runtime writes it.
    fn persist_cfg(&self) {
        let shared = self.shared();
        let text = store::py_dumps_indent_ascii(&Value::Object(shared.cfg.clone()));
        let _ = freehand_core::fsutil::write_atomic_unique(&paths::config_json(&shared.dir), text.as_bytes());
    }

    /// Open the snapshot store for the current session, if this folder has one.
    fn snapshots(&self) -> Result<freehand_workbench::snapshots::Store, String> {
        let shared = self.shared();
        let workdir = shared.cwd.clone();
        let session = shared.dir.clone();
        drop(shared);
        let home = paths::home();
        freehand_workbench::snapshots::open_under(&home, &user_home(), &workdir, &session)
            .map_err(|error| error.to_string())
    }

    /// The rows `/resume` picks from: this folder's interactive sessions, newest first.
    fn session_rows(&self) -> Vec<(PathBuf, String, String)> {
        let cwd = self.shared().cwd.clone();
        let root = paths::sessions_dir();
        let mut rows: Vec<(f64, store::Session)> = store::list(&root)
            .unwrap_or_default()
            .into_iter()
            .filter(|session| same_path(&session.meta.cwd, &cwd))
            .filter(|session| session.meta.interactive)
            .map(|session| (session.meta.updated, session))
            .collect();
        rows.sort_by(|a, b| b.0.total_cmp(&a.0));
        rows.into_iter()
            .take(20)
            .map(|(_, session)| {
                let meta = &session.meta;
                let title = if meta.title.is_empty() {
                    meta.preview.clone()
                } else {
                    meta.title.clone()
                };
                (session.dir.clone(), title, meta.id.clone())
            })
            .collect()
    }

    /// Switch the live session to `dir`: its `config.json` becomes the current settings.
    fn switch_to(&self, dir: &Path, moved: bool) {
        let loaded = freehand_core::config::Config::load(dir).0;
        let cfg: Map<String, Value> = match loaded.to_value() {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let mut shared = self.shared();
        shared.cfg = cfg;
        shared.dir = dir.to_path_buf();
        // ui.Interactive.open: a session with no items yet is fresh, so its first message carries <context>
        // (F34). /new, /resume and /fork all pass through here.
        shared.fresh = transcript_items(dir).map(|items| items.is_empty()).unwrap_or(true);
        if let Some(workdir) = shared.cfg.get("workdir").and_then(Value::as_str) {
            if moved {
                shared.cwd = PathBuf::from(workdir);
            }
        }
        shared.model = string_field(&shared.cfg, "model");
        shared.effort = string_field(&shared.cfg, "reasoning_effort");
        shared.provider = string_field(&shared.cfg, "provider");
        shared.context_window = shared
            .cfg
            .get("context_window")
            .and_then(Value::as_u64)
            .filter(|w| *w > 0);
        shared.context_used = 0;
        shared.input_tokens = 0;
        shared.output_tokens = 0;
        shared.cost_usd = 0.0;
        shared.status = "idle".to_string();
        let meta = read_meta(dir);
        if !meta.is_null() {
            shared.apply_meta(&meta);
        }
        let trigger = shared.status_cmd.clone();
        drop(shared);
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
    }

    /// Hand the interface a cleared screen for `dir` (`start_over`, `ui.Interactive.start_over`).
    fn queue_reset(&self, dir: &Path) {
        let events = history_events(dir);
        // A fresh session shows the welcome alone; only a conversation with items gets the `Resumed …` line
        // (`ui.Interactive.start_over`, `2719`).
        let notice = transcript_items(dir)
            .is_some_and(|items| !items.is_empty())
            .then(|| resumed_notice(dir))
            .flatten();
        let banner = if events.is_empty() {
            let theme_setting = theme_name();
            let theme = freehand_tui::theme::detect(Some(theme_setting.as_str()));
            let palette = freehand_tui::theme::palette(theme).unwrap_or(&freehand_tui::theme::DARK);
            let cfg = freehand_core::config::Config::load(dir).0.to_value();
            let model = cfg.get("model").and_then(Value::as_str).unwrap_or("");
            let effort = cfg.get("reasoning_effort").and_then(Value::as_str).unwrap_or("");
            let provider = cfg
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("openai-responses");
            let plan = crate::auth::plan_line();
            let mut lines = vec![format!("{model} · {effort}")];
            if provider != "openai-responses" {
                lines.push(provider.to_string());
            }
            if !plan.is_empty() {
                lines.push(plan);
            }
            lines.push(short_path(dir));
            freehand_tui::brand::banner(palette, freehand_core::PRODUCT_VERSION, &lines)
        } else {
            Vec::new()
        };
        let mut screen = self.screen.lock().unwrap_or_else(|error| error.into_inner());
        *screen = Some(ScreenReset { events, banner, notice });
    }
}

impl SessionView for LiveSession {
    fn language(&self) -> Language {
        // Upstream's terminal messages are not translated (`web/i18n.js` covers the page only).
        Language::En
    }

    fn width(&self) -> usize {
        self.width.load(Ordering::Relaxed).max(1)
    }

    /// `tui._modal`: `inputs.FileIndex(self.cwd)` — the folder this session works in.
    fn files_root(&self) -> Option<PathBuf> {
        Some(self.shared().cwd.clone())
    }

    /// `int(cfg.get("image_max_bytes") or 4_000_000)` through `attachments.budget` (`ui.Interactive.loop`).
    fn image_max_bytes(&self) -> usize {
        let cfg = self.shared().cfg.clone();
        freehand_core::attachments::budget(&Value::Object(cfg))
    }

    fn model(&self) -> String {
        self.shared().model.clone()
    }

    fn set_model(&mut self, name: &str) {
        let trigger = {
            let mut shared = self.shared();
            shared.model = name.to_string();
            shared.cfg.insert("model".into(), Value::String(name.to_string()));
            shared.status_cmd.clone()
        };
        self.persist_cfg();
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
    }

    fn models(&self) -> Vec<String> {
        // `ui.Interactive.models`: the connection's saved list first, then a live listing; the bundled catalogue is only
        // the fallback when the service cannot answer.
        let dir = self.shared().dir.clone();
        let cfg = self.shared().cfg.clone();
        if let Some(saved) = saved_models(&cfg) {
            return saved;
        }
        let store = crate::auth::Store::new();
        let provider = cfg
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(freehand_providers::RESPONSES);
        let base = cfg
            .get("api_base")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| {
                freehand_providers::provider::Provider::get(Some(provider))
                    .map(|kind| kind.api_base())
                    .unwrap_or("")
            });
        let env = freehand_providers::send::key_env(
            &Value::Object(cfg.clone()),
            freehand_providers::provider::Provider::get(Some(provider))
                .unwrap_or(freehand_providers::provider::Provider::Responses),
        )
        .unwrap_or_default();
        let token = if plan_signs(&cfg) {
            store.access_token(false).ok()
        } else {
            crate::auth::request_key(
                &store,
                freehand_providers::provider::Provider::get(Some(provider))
                    .unwrap_or(freehand_providers::provider::Provider::Responses),
                if env.is_empty() { None } else { Some(&env) },
            )
            .ok()
            .flatten()
        };
        if let Some(token) = token {
            if let Ok(found) = crate::auth::list_models(&token, base, provider) {
                let slugs: Vec<String> = found.into_iter().map(|entry| entry.slug).collect();
                if !slugs.is_empty() {
                    return slugs;
                }
            }
        }
        let settings = read_settings();
        let _ = dir;
        freehand_workbench::catalog::ensure_slugs(&paths::home(), &settings)
    }

    /// `Agent.switch_api` through `/model` (`ui.Deferred.changed`): a gateway route that names another API converts the
    /// transcript before the model name is saved. The API's display name comes back when it changed.
    fn switch_api(&mut self, name: &str) -> Result<Option<String>, String> {
        let shared = self.shared();
        let current = string_field(&shared.cfg, "provider");
        let gateway = shared
            .cfg
            .get("gateway")
            .and_then(Value::as_object)
            .filter(|gw| gw.get("api_base").and_then(Value::as_str).is_some());
        let route = gateway
            .map(|gateway| crate::headless::gateway_route(name, gateway))
            .unwrap_or_default();
        let target = route
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(&current)
            .to_string();
        if target == current {
            return Ok(None);
        }
        let mut cfg = Value::Object(shared.cfg.clone());
        let format = freehand_agent::agent::switch_api_in_dir(&shared.dir, &mut cfg, name, &target, route)?;
        let mut shared = self.shared();
        if let Some(map) = cfg.as_object() {
            shared.cfg = map.clone();
        }
        shared.provider = target;
        shared.model = name.to_string();
        let trigger = shared.status_cmd.clone();
        drop(shared);
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
        Ok(format)
    }

    fn has_items(&self) -> bool {
        let dir = self.shared().dir.clone();
        transcript_items(&dir).is_some_and(|items| !items.is_empty())
    }

    /// `adopt_credentials` (`ui.Interactive.adopt_credentials`): after a sign-in, a session that has said nothing and was made for
    /// another provider gives way to one for the provider new sessions now use, in the same folder.
    fn adopt_credentials(&mut self) -> Option<String> {
        if !self.credentials_problem() {
            return None;
        }
        if self.has_items() {
            return None;
        }
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let cfg = crate::headless::new_config(&cwd, true, &Map::new(), &settings, trusted);
        if freehand_agent::send_client::credentials_problem(&cfg, &crate::auth::Store::new().path()).is_some() {
            return None;
        }
        let root = paths::sessions_dir();
        let created = store::create(&root, &cwd, "").ok()?;
        let dir = created.dir.clone();
        let provider = string_field(&cfg, "provider");
        crate::headless::write_session_files(&dir, &provider, &cfg, true);
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        Some(format!(
            "This session now uses {} ({}).",
            string_field(&cfg, "model"),
            provider
        ))
    }

    /// `ui.Interactive.messages`: the person's messages, newest last, each with the files its turn changed and whether the
    /// transcript can still be cut before it. `messages.json` lines up with the newest messages.
    fn rewind_points(&self) -> Vec<RewindPoint> {
        let dir = self.shared().dir.clone();
        let users = user_timeline(&dir);
        let records = message_records(&dir);
        let offset = users.len() as i64 - records.len() as i64;
        let items = transcript_items(&dir).unwrap_or_default();
        let store = self.snapshots().ok();
        let firsts: Vec<String> = users
            .iter()
            .map(|entry| entry.0.trim().lines().next().unwrap_or("").to_string())
            .collect();
        let mut out = Vec::new();
        for (index, user) in users.iter().enumerate() {
            let at = index as i64 - offset;
            let record = if at >= 0 { records.get(at as usize) } else { None };
            let nth = firsts[..index].iter().filter(|first| **first == firsts[index]).count();
            let cut = freehand_server::control::cut_point(&items, record, &user.0, nth);
            let files = record
                .and_then(|record| record.get("commit"))
                .and_then(Value::as_str)
                .and_then(|commit| {
                    store.as_ref().and_then(|store| {
                        freehand_workbench::snapshots::changes(store, Some(commit), None)
                            .ok()
                            .and_then(|report| report.get("files").and_then(Value::as_array).map(Vec::len))
                    })
                })
                .unwrap_or(0);
            out.push(RewindPoint {
                first: user.0.clone(),
                when: ago(user.1),
                files,
                can_talk: cut.is_some(),
            });
        }
        out
    }

    fn rewind_apply(
        &mut self,
        index: usize,
        code: bool,
        talk: bool,
        force: bool,
    ) -> Result<(String, Vec<String>), String> {
        let dir = self.shared().dir.clone();
        let users = user_timeline(&dir);
        if index >= users.len() {
            return Err("There is no such message to go back to.".to_string());
        }
        let records = message_records(&dir);
        let offset = users.len() as i64 - records.len() as i64;
        let at = index as i64 - offset;
        let record = if at >= 0 {
            records.get(at as usize).cloned()
        } else {
            None
        };
        let text = users[index].0.clone();
        let commit = record
            .as_ref()
            .and_then(|record| record.get("commit"))
            .and_then(Value::as_str)
            .filter(|commit| !commit.is_empty())
            .map(str::to_string);
        let mut files: Vec<freehand_workbench::snapshots::Change> = Vec::new();
        if code {
            let Some(commit) = commit.as_deref() else {
                return Err("There is no checkpoint to put these files back to.".to_string());
            };
            let store = self.snapshots()?;
            match freehand_workbench::snapshots::restore_to(&store, commit, false, force) {
                Ok(changes) => files = changes,
                Err(freehand_workbench::ExtrasError::Conflict(_)) => return Err("conflict".to_string()),
                Err(error) => return Err(error.to_string()),
            }
        }
        if talk {
            let mut items = transcript_items(&dir).unwrap_or_default();
            let firsts: Vec<String> = users
                .iter()
                .map(|entry| entry.0.trim().lines().next().unwrap_or("").to_string())
                .collect();
            let nth = firsts[..index].iter().filter(|first| **first == firsts[index]).count();
            let Some(cut) = freehand_server::control::cut_point(&items, record.as_ref(), &text, nth) else {
                return Err(
                    "A context edit took this message out of the transcript; only the files can go back.".to_string(),
                );
            };
            items.truncate(cut);
            if !code && !files.is_empty() {
                let listing = files
                    .iter()
                    .take(20)
                    .map(|change| change.path.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                let note = format!(
                    "[harness] the user rewound the conversation to before one of their messages; the files kept                      the changes made after it: {listing}."
                );
                let provider = freehand_core::config::Config::load(&dir)
                    .0
                    .to_value()
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("openai-responses")
                    .to_string();
                items.push(if provider == "anthropic" {
                    json!({"role": "user", "content": [{"type": "text", "text": note}]})
                } else if provider == "openai-chat" || provider == "copilot" {
                    json!({"role": "user", "content": note})
                } else {
                    freehand_core::tokens::dev_message(&note)
                });
            }
            freehand_session::store::atomic_write_json(&paths::transcript_json(&dir), &json!({"items": items}))
                .map_err(|error| error.to_string())?;
            let turn = read_meta(&dir).get("turn").and_then(Value::as_u64).unwrap_or(0);
            let _ = freehand_agent::journal::journal_event(&dir, "rewind", json!({"users": index, "turn": turn}));
            let keep = (index as i64 - offset).max(0) as usize;
            write_message_records(&dir, &records.iter().take(keep).cloned().collect::<Vec<_>>());
            {
                let mut shared = self.shared();
                shared.fresh = shared.fresh || cut == 0;
                shared.context_used = 0;
            }
        }
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        Ok((text, Vec::new()))
    }

    fn edit_input(&mut self, text: &str, cursor: usize) -> Result<Option<String>, String> {
        let editor = std::env::var("VISUAL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| std::env::var("EDITOR").ok().filter(|value| !value.trim().is_empty()))
            .ok_or_else(|| "$EDITOR is not set".to_string())?;
        let mut parts = editor.split_whitespace();
        let program = parts.next().ok_or_else(|| "$EDITOR is empty".to_string())?;
        let path = std::env::temp_dir().join(format!("freehand-input-{}.txt", std::process::id()));
        std::fs::write(&path, text).map_err(|error| error.to_string())?;
        let mut command = freehand_core::win::command(program);
        if let Some(place) = editor_place(program, text, cursor) {
            command.arg(place);
        }
        command.args(parts).arg(&path);
        let status = command
            .status()
            .map_err(|error| format!("Could not start the editor: {error}"))?;
        let edited = std::fs::read_to_string(&path).ok();
        let _ = std::fs::remove_file(&path);
        if !status.success() {
            return Err("The editor exited with an error".to_string());
        }
        Ok(edited)
    }

    /// `!command` / `!!command` (`ui.Interactive.command`, `control.shell`): one line in the person's shell, in the working
    /// folder; shared output becomes a user-context item for the next model call unless `share` is false.
    fn shell(&mut self, command: &str, share: bool) -> Result<Vec<String>, String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("There is no command.".to_string());
        }
        let shared = self.shared();
        let cwd = shared.cwd.clone();
        let dir = shared.dir.clone();
        drop(shared);
        let (rc, output) = freehand_server::http::routes_terminal::run_shell(command, &cwd)
            .map_err(|error| format!("Could not start the shell: {error}"))?;
        if share {
            let text = format!(
                "I ran this command myself:
$ {command}
{}
[exit {rc}]",
                output.trim_end()
            );
            let cfg = freehand_core::config::Config::load(&dir).0.to_value();
            let provider = cfg
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("openai-responses");
            let item = if provider == "anthropic" {
                json!({"role": "user", "content": [{"type": "text", "text": text}]})
            } else if provider == "openai-chat" || provider == "copilot" {
                json!({"role": "user", "content": text})
            } else {
                freehand_core::tokens::user_message(vec![json!({"type": "input_text", "text": text})])
            };
            let mut items = transcript_items(&dir).unwrap_or_default();
            items.push(item);
            let _ = freehand_session::store::atomic_write_json(&paths::transcript_json(&dir), &json!({"items": items}));
            let turn = read_meta(&dir).get("turn").and_then(Value::as_u64).unwrap_or(0);
            let _ = freehand_agent::journal::journal_event(
                &dir,
                "user",
                json!({"text": text, "context_only": true, "turn": turn}),
            );
        }
        let mut lines = vec![format!("$ {command}")];
        lines.extend(output.trim_end().lines().map(str::to_string));
        lines.push(format!("[exit {rc}]"));
        Ok(lines)
    }

    fn effort(&self) -> String {
        self.shared().effort.clone()
    }

    fn set_effort(&mut self, value: &str) {
        let trigger = {
            let mut shared = self.shared();
            shared.effort = value.to_string();
            shared
                .cfg
                .insert("reasoning_effort".into(), Value::String(value.to_string()));
            shared.status_cmd.clone()
        };
        self.persist_cfg();
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
    }

    fn thinking(&self) -> String {
        self.shared().thinking.clone()
    }

    fn set_thinking(&mut self, mode: &str) {
        self.shared().thinking = mode.to_string();
        save_setting("show_thinking", Value::String(mode.to_string()));
    }

    fn theme(&self) -> String {
        self.shared().theme.clone()
    }

    fn set_theme(&mut self, name: &str) {
        self.shared().theme = name.to_string();
        save_setting("theme", Value::String(name.to_string()));
    }

    fn vim(&self) -> bool {
        self.shared().vim
    }

    fn set_vim(&mut self, on: bool) {
        self.shared().vim = on;
        save_setting(
            "editor_mode",
            Value::String(if on { "vim" } else { "emacs" }.to_string()),
        );
    }

    fn mouse(&self) -> bool {
        self.shared().mouse
    }

    fn set_mouse(&mut self, on: bool) {
        self.shared().mouse = on;
        save_setting("mouse", Value::Bool(on));
    }

    fn session_name(&self) -> String {
        self.shared()
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn rename(&mut self, title: &str) {
        let dir = self.shared().dir.clone();
        let _ = store::set_title(&dir, title);
    }

    fn new_session(&mut self) -> String {
        let cwd = self.shared().cwd.clone();
        let root = paths::sessions_dir();
        let created = match store::create(&root, &cwd, "") {
            Ok(session) => session,
            Err(error) => return format!("(could not be created: {error})"),
        };
        let dir = created.dir.clone();
        // The same three files the CLI's interactive entry writes before the first turn: the prompt with the
        // interactive note, and the settings a session started here would get. `write_prompt`/`new_config` are the
        // headless path's, reused so the two entries can never drift.
        let provider = string_field(&self.shared().cfg, "provider");
        crate::headless::write_session_files(&dir, &provider, &self.shared().cfg, true);
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        created.meta.id.clone()
    }

    fn fork(&mut self) -> Option<Fork> {
        // `/fork` (`ui.Interactive.fork`): the conversation so far is copied into a new session and this one goes on
        // there; the old session stays exactly as it was.
        let dir = self.shared().dir.clone();
        if transcript_items(&dir).map(|items| items.is_empty()).unwrap_or(true) {
            return None;
        }
        let old = dir.file_name()?.to_string_lossy().into_owned();
        let copy = match store::fork(&dir) {
            Ok(copy) => copy,
            Err(error) => {
                return Some(Fork {
                    new: String::new(),
                    old,
                    problem: Some(error.to_string()),
                });
            }
        };
        let new = copy.dir.clone();
        self.switch_to(&new, false);
        self.queue_reset(&new);
        Some(Fork {
            new: copy.meta.id.clone(),
            old,
            problem: None,
        })
    }

    fn diff(&mut self, all: bool, path: Option<&str>) -> DiffState {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(reason) => return DiffState::Disabled(reason),
        };
        if let Some(reason) = store.disabled_reason() {
            return DiffState::Disabled(reason);
        }
        let entries = match store.entries() {
            Ok(entries) => entries,
            Err(error) => return DiffState::Disabled(error.to_string()),
        };
        if entries.is_empty() {
            return DiffState::NoEntries;
        }
        let commit = if all && entries.len() > 1 {
            entries[0].commit.clone()
        } else {
            entries[entries.len() - 1].commit.clone()
        };
        let label = if all && entries.len() > 1 {
            entries[0].label.clone()
        } else {
            entries[entries.len() - 1].label.clone()
        };
        let narrow = path.unwrap_or("");
        let report = match freehand_workbench::snapshots::diff(&store, &commit, None, DIFF_PATCH_CHARS, narrow) {
            Ok(report) => report,
            Err(error) => return DiffState::Disabled(error.to_string()),
        };
        let files = report
            .get("files")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(file_change).collect())
            .unwrap_or_default();
        let patch = report.get("patch").and_then(Value::as_str).unwrap_or("").to_string();
        DiffState::Compared(DiffReport {
            files,
            patch,
            label,
            entries: entries.len(),
        })
    }

    fn undo(&mut self) -> UndoState {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(reason) => return UndoState::Disabled(reason),
        };
        if let Some(reason) = store.disabled_reason() {
            return UndoState::Disabled(reason);
        }
        match freehand_workbench::snapshots::changes(&store, None, None) {
            Ok(report) => {
                let label = report.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                let files: Vec<(char, String)> = report
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                let change = file_change(row)?;
                                Some((change.status, change.path))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if files.is_empty() {
                    if label.is_empty() {
                        UndoState::Nothing
                    } else {
                        UndoState::NoChanges { label }
                    }
                } else {
                    UndoState::Changes { label, files }
                }
            }
            Err(error) => UndoState::Disabled(error.to_string()),
        }
    }

    fn restore(&mut self) -> Vec<String> {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(_) => return Vec::new(),
        };
        match freehand_workbench::snapshots::undo(&store, true, false) {
            Ok(Some((_checkpoint, changes))) => changes.into_iter().map(|change| change.path).collect(),
            Ok(None) | Err(_) => Vec::new(),
        }
    }

    fn replies(&self) -> Vec<String> {
        let dir = self.shared().dir.clone();
        assistant_texts(&dir)
    }

    fn sessions(&self) -> Vec<SessionRow> {
        self.session_rows()
            .into_iter()
            .map(|(_dir, title, detail)| SessionRow { title, detail })
            .collect()
    }

    fn resume(&mut self, index: usize) -> Option<Resumed> {
        let rows = self.session_rows();
        let (dir, _title, _detail) = rows.get(index)?.clone();
        let current = self.shared().cwd.clone();
        self.switch_to(&dir, true);
        self.queue_reset(&dir);
        let path = self.shared().cwd.display().to_string();
        let moved = !same_path(&self.shared().cwd.to_string_lossy(), &current);
        Some(Resumed { path, moved })
    }

    fn mcp_servers(&self) -> Vec<McpServer> {
        let settings = read_settings();
        let Some(servers) = settings.get("mcp_servers").and_then(Value::as_object) else {
            return Vec::new();
        };
        servers
            .iter()
            .map(|(name, spec)| {
                let how = spec
                    .get("url")
                    .and_then(Value::as_str)
                    .map(|url| url.to_string())
                    .unwrap_or_else(|| {
                        let mut parts = vec![spec.get("command").and_then(Value::as_str).unwrap_or("").to_string()];
                        parts.extend(
                            spec.get("args")
                                .and_then(Value::as_array)
                                .map(|args| args.iter().filter_map(Value::as_str).map(str::to_string).collect())
                                .unwrap_or_else(Vec::new),
                        );
                        parts.join(" ")
                    });
                McpServer {
                    name: name.clone(),
                    description: how,
                }
            })
            .collect()
    }

    fn mcp_tools(&mut self, _name: &str) -> Result<Vec<McpTool>, String> {
        // Reaching a server from the interface needs a live client and a kept connection; `freehand mcp tools`
        // already does it from the command line, and until the TUI owns a client this is the honest answer.
        Err("the interface does not hold an MCP connection; `freehand mcp tools NAME` reaches one".to_string())
    }

    fn status(&self) -> Status {
        // Both of these lock the shared numbers, so they are read before the guard below is taken.
        let credentials = self.credentials();
        let skills = self.skills().len();
        let shared = self.shared();
        let plan = crate::auth::plan_line();
        let auth = shared.cfg.get("auth").and_then(Value::as_str).unwrap_or("").to_string();
        let settings = read_settings();
        let mcp_servers = settings
            .get("mcp_servers")
            .and_then(Value::as_object)
            .map(|map| map.len())
            .unwrap_or(0);
        Status {
            model: shared.model.clone(),
            effort: shared.effort.clone(),
            provider: shared.provider.clone(),
            plan: plan.clone(),
            credentials,
            context_used: shared.context_used,
            context_window: shared.context_window,
            model_calls: shared.model_calls,
            tool_calls: shared.tool_calls,
            transcript_edits: shared.transcript_edits,
            input_tokens: shared.input_tokens,
            output_tokens: shared.output_tokens,
            cached_tokens: shared.cached_tokens,
            cost: cost_text(
                shared.cost_usd,
                shared.cost_known,
                shared.cfg.get("auth").and_then(Value::as_str).unwrap_or(""),
                shared.input_tokens,
                true,
            ),
            mcp_servers,
            skills,
            session_path: short_path(&shared.dir),
            auth,
        }
    }

    fn credentials(&self) -> Vec<String> {
        // `ui.Interactive.secret`: the sign-in and the keys saved or in the environment, by name, the one signing this
        // session's requests marked. No secret is ever part of the text.
        let store = crate::auth::Store::new();
        let mut found = Vec::new();
        let plan = plan_signs(&self.shared().cfg);
        if let Ok(Some(account)) = store.active() {
            if account
                .get("refresh_token")
                .and_then(Value::as_str)
                .is_some_and(|token| !token.is_empty())
            {
                let who = account
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| account.get("subject").and_then(Value::as_str))
                    .unwrap_or("");
                let enabled = account.get("plan_usage").is_some_and(truthy);
                let used = if plan { " (in use)" } else { "" };
                found.push(format!(
                    "ChatGPT sign-in ({who}){}{used}",
                    if enabled { "" } else { ", plan usage not enabled" }
                ));
            }
        }
        let api_key_env = string_field(&self.shared().cfg, "api_key_env");
        let saved = store.api_keys();
        let mut names: Vec<String> = key_services().iter().map(|service| service.2.to_string()).collect();
        names.extend(saved.keys().cloned());
        names.sort();
        names.dedup();
        for name in names {
            let used = if name == api_key_env && !plan { " (in use)" } else { "" };
            if std::env::var_os(&name).is_some_and(|value| !value.is_empty()) {
                found.push(format!("{name} in the environment{used}"));
            } else if saved.contains_key(&name) {
                found.push(format!("{name} saved{used}"));
            }
        }
        found
    }

    fn credentials_problem(&self) -> bool {
        let shared = self.shared();
        credentials_problem(&shared.cfg, &paths::auth_json()).is_some()
    }

    fn interaction(&self) -> Option<Arc<Interaction>> {
        Some(Arc::clone(&self.interaction))
    }

    fn ask(&mut self, question: Question) -> Option<Answer> {
        // The production path: record the question for the interface, which answers by re-running the command line.
        self.interaction.ask(question)
    }

    fn take_screen_reset(&mut self) -> Option<ScreenReset> {
        self.screen.lock().unwrap_or_else(|error| error.into_inner()).take()
    }

    fn export(&mut self, path: Option<&str>) -> Result<String, String> {
        // `ui.Renderer.write`: the default is `freehand-{session}.html` in the working directory; `.md`/`.markdown`
        // write Markdown instead. The body comes from the same renderer the HTTP export uses.
        let (dir, cwd, name) = {
            let shared = self.shared();
            let name = shared
                .dir
                .file_name()
                .map(|part| part.to_string_lossy().into_owned())
                .unwrap_or_default();
            (shared.dir.clone(), shared.cwd.clone(), name)
        };
        let target = match path {
            Some(text) if !text.trim().is_empty() => PathBuf::from(expand_home(text.trim())),
            _ => cwd.join(format!("freehand-{name}.html")),
        };
        let markdown = target
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| matches!(extension.to_ascii_lowercase().as_str(), "md" | "markdown"));
        let format = if markdown { "md" } else { "html" };
        let (content, _suggested) =
            freehand_workbench::export::render(&dir, format).map_err(|error| error.to_string())?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&target, content).map_err(|error| error.to_string())?;
        Ok(short_path(&target))
    }

    fn skills(&self) -> Vec<Skill> {
        // `session.skills`, the same walk `freehand skills` prints: a later directory (the
        // project's) replaces an earlier one, and a project's skills are left out while it is untrusted.
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        crate::skills::skills(&cwd, trusted)
            .into_iter()
            .map(|skill| Skill {
                name: skill.name,
                description: skill.description,
            })
            .collect()
    }

    fn message_commands(&self) -> Vec<(String, String)> {
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let taken = crate::headless::taken_commands();
        crate::usercommands::available(&cwd, trusted, &taken)
            .into_iter()
            .map(|command| {
                let about = if command.kind == "skill" {
                    format!("{} (skill)", command.description)
                } else {
                    command.description
                };
                (format!("/{}", command.name), about)
            })
            .collect()
    }

    fn status_line_text(&self) -> Option<String> {
        let cmd = self.shared().status_cmd.clone();
        cmd.and_then(|cmd| cmd.line())
    }

    fn expand_message(&mut self, text: &str) -> Option<String> {
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let taken = crate::headless::taken_commands();
        let literal = text.starts_with(char::is_whitespace);
        let trimmed = text.trim();
        if !literal && trimmed.starts_with('/') {
            // A command of your own, a skill by name, /init or /review: its text is the message.
            return crate::usercommands::expand(&cwd, trimmed, trusted, &taken);
        }
        let expanded = crate::usercommands::expand_inline(&cwd, text, trusted, &taken);
        (expanded != text).then_some(expanded)
    }

    fn removable_credentials(&self) -> Vec<Credential> {
        // `ui.Interactive.command`: the ChatGPT sign-in and every saved key; an environment variable is not Freehand's.
        let store = crate::auth::Store::new();
        let mut found = Vec::new();
        if let Ok(Some(account)) = store.active() {
            if account
                .get("refresh_token")
                .and_then(Value::as_str)
                .is_some_and(|token| !token.is_empty())
            {
                let email = account
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| account.get("subject").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                found.push(Credential::ChatGpt { email });
            }
        }
        for name in store.api_keys().keys() {
            let label = key_services()
                .iter()
                .find(|service| service.2 == name)
                .map(|service| format!("{} API key", service.1))
                .unwrap_or_else(|| format!("API key {name}"));
            found.push(Credential::ApiKey {
                label,
                name: name.clone(),
            });
        }
        found
    }

    fn logout(&mut self, pick: LogoutPick) -> Vec<Removed> {
        let store = crate::auth::Store::new();
        let found = self.removable_credentials();
        let chosen: Vec<Credential> = match pick {
            LogoutPick::All => found,
            LogoutPick::One(index) => found.into_iter().nth(index).into_iter().collect(),
        };
        let mut removed = Vec::new();
        for credential in chosen {
            match credential {
                Credential::ChatGpt { .. } => {
                    // `auth.py`'s local sign-out; this build has no token revocation endpoint yet, which is exactly
                    // Revoke the refresh token, then clear it, exactly as `freehand logout` does; the pair is what
                    // the interface prints (`ui.Renderer.output_lines.build`).
                    let (done, revoked) = crate::auth::tui_logout_chatgpt(&store);
                    removed.push(Removed::ChatGpt { done, revoked });
                }
                Credential::ApiKey { label, name } => {
                    let _ = store.set_api_key(&name, None);
                    let env_name = std::env::var_os(&name).filter(|value| !value.is_empty()).map(|_| name);
                    removed.push(Removed::ApiKey { label, env_name });
                }
            }
        }
        removed
    }

    fn login(&mut self, pick: usize) -> LoginResult {
        // `ui.Interactive.secret`. The ChatGPT row opens the browser and completes the PKCE sign-in through `auth::oauth`;
        // the other rows save one API key, which the secret prompt never echoes.
        match pick {
            0 => self.start_chatgpt_login(),
            1 | 2 => {
                let service = if pick == 1 { "openai" } else { "anthropic" };
                self.login_key(service, false)
            }
            3 => {
                // Another service: a second picker with the gateway row last (`ui.Interactive.login`).
                let other: Vec<KeyService> = key_services()
                    .into_iter()
                    .chain(google_services())
                    .filter(|service| !matches!(service.0, "openai" | "anthropic"))
                    .collect();
                let mut rows: Vec<freehand_tui::commands::Choice> = other
                    .iter()
                    .map(|service| freehand_tui::commands::Choice::new(service.1, ""))
                    .collect();
                rows.push(freehand_tui::commands::Choice::new(
                    "A gateway or a local server",
                    "LiteLLM, Ollama, vLLM: how to set one up",
                ));
                let choice = match self.ask(Question::select("Which service?", &rows)) {
                    None => return LoginResult::Asked,
                    Some(Answer::Picked(index)) => index,
                    Some(_) => return LoginResult::Cancelled,
                };
                if choice >= other.len() {
                    return LoginResult::Gateway {
                        settings_path: short_path(&paths::settings_path()),
                    };
                }
                let service = other[choice].0;
                if crate::service::google_services()
                    .iter()
                    .any(|(name, _)| *name == service)
                {
                    self.login_google(service)
                } else {
                    self.login_key(service, true)
                }
            }
            4 => {
                // `ui.Interactive.login`: the storage question comes before any device code is shown.
                let rows = [
                    freehand_tui::commands::Choice::new("Continue", "shows a GitHub device code next"),
                    freehand_tui::commands::Choice::new("Cancel", "nothing is saved"),
                ];
                match self.ask(Question::confirm("Keep the GitHub sign-in in a file?", &rows)) {
                    None => return LoginResult::Asked,
                    Some(Answer::Picked(0)) => {}
                    Some(_) => {
                        return LoginResult::Lines {
                            lines: vec!["Copilot sign-in cancelled; nothing was saved.".to_string()],
                            failed: false,
                        }
                    }
                }
                self.start_copilot_login()
            }
            _ => LoginResult::Cancelled,
        }
    }

    fn poll_login(&mut self) -> Option<LoginUpdate> {
        let received = self.login_rx.as_ref()?.try_recv();
        match received {
            Ok(update) => {
                if matches!(&update, LoginUpdate::Done(_)) {
                    self.login_rx = None;
                }
                Some(update)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.login_rx = None;
                Some(LoginUpdate::Done(LoginResult::Failed(
                    "Sign-in stopped before it finished.".to_string(),
                )))
            }
        }
    }

    fn login_pending(&self) -> bool {
        self.login_rx.is_some()
    }
}

impl LiveSession {
    /// Run the ChatGPT PKCE sign-in on a worker thread (F32): the browser URL is streamed to the interface as soon
    /// as it exists, and the TUI keeps drawing and accepting keys while the browser flow waits.
    fn start_chatgpt_login(&mut self) -> LoginResult {
        let (sender, receiver) = mpsc::channel::<LoginUpdate>();
        self.login_rx = Some(receiver);
        let notify_sender = sender.clone();
        let spawned = std::thread::Builder::new()
            .name("freehand-login".to_string())
            .spawn(move || {
                let store = crate::auth::Store::new();
                let mut deps = crate::auth::oauth::Deps::real();
                let notify = move |line: &str| {
                    let lines: Vec<String> = line.lines().map(str::to_string).collect();
                    if !lines.is_empty() {
                        let _ = notify_sender.send(LoginUpdate::Lines(lines));
                    }
                };
                deps.notify = &notify;
                let result = match crate::auth::oauth::login(&store, &deps) {
                    Ok((account, first)) => LoginResult::ChatGpt {
                        email: account.get("email").and_then(Value::as_str).unwrap_or("").to_string(),
                        first,
                        // The URL and progress lines were streamed through `notify`; only the final status is new.
                        lines: Vec::new(),
                    },
                    Err(error) => LoginResult::Failed(format!("Sign-in failed: {error}")),
                };
                let _ = sender.send(LoginUpdate::Done(result));
            });
        if let Err(error) = spawned {
            self.login_rx = None;
            return LoginResult::Failed(format!("Sign-in failed: {error}"));
        }
        LoginResult::Pending {
            lines: vec![
                "Opening your browser to sign in with ChatGPT. You can keep using this window while you finish; the link is printed here as soon as it is ready."
                    .to_string(),
            ],
        }
    }

    /// Run the GitHub Copilot device sign-in on a worker thread (F32): the device code and URL are printed as soon
    /// as the runtime hands them over.
    fn start_copilot_login(&mut self) -> LoginResult {
        let (sender, receiver) = mpsc::channel::<LoginUpdate>();
        self.login_rx = Some(receiver);
        let spawned = std::thread::Builder::new()
            .name("freehand-login".to_string())
            .spawn(move || {
                let stream_sender = sender.clone();
                let mut notify = |line: &str| {
                    if !line.is_empty() {
                        let _ = stream_sender.send(LoginUpdate::Lines(vec![line.to_string()]));
                    }
                };
                let (_lines, done) = crate::auth::tui_login_copilot_notify(&mut notify);
                let result = LoginResult::Lines {
                    lines: if done {
                        Vec::new()
                    } else {
                        vec!["Copilot sign-in did not complete.".to_string()]
                    },
                    failed: !done,
                };
                let _ = sender.send(LoginUpdate::Done(result));
            });
        if let Err(error) = spawned {
            self.login_rx = None;
            return LoginResult::Failed(format!("Sign-in failed: {error}"));
        }
        LoginResult::Pending {
            lines: vec![
                "Waiting for GitHub Copilot sign-in. The device code and link are printed here as soon as the official runtime provides them."
                    .to_string(),
            ],
        }
    }

    /// One question through the interface: `None` means it has not answered yet and the command must wait.
    fn ask(&self, question: Question) -> Option<Answer> {
        self.interaction.ask(question)
    }

    /// Ask for the places a service address leaves open, then one API key (`ui.Interactive.open`).
    fn login_key(&self, service: &str, _default: bool) -> LoginResult {
        let Some(entry) = key_services().into_iter().find(|entry| entry.0 == service) else {
            return LoginResult::Failed(format!("unknown service {service}"));
        };
        let Some((places, model)) = self.ask_places(service, entry.1) else {
            return LoginResult::Cancelled;
        };
        let where_ = short_path(&crate::auth::Store::new().path());
        let detail =
            format!("Paste or type it; it is not shown. It is saved in {where_}, which only your account can read.");
        let key = match self.ask(Question::secret(format!("{} API key", entry.1), detail)) {
            None => return LoginResult::Asked,
            Some(Answer::Text(text)) => text,
            Some(_) => return LoginResult::Cancelled,
        };
        if key.is_empty() {
            return LoginResult::NoKey;
        }
        match crate::auth::tui_login_key(service, &key, Some(&places), model.as_deref()) {
            Ok(lines) => LoginResult::Lines { lines, failed: false },
            Err(error) => LoginResult::Failed(error),
        }
    }

    /// `login_google` (`ui.Interactive.login_google`): only the project (and its address places) is asked for.
    fn login_google(&self, service: &str) -> LoginResult {
        let Some((label, _)) = crate::service::google_services()
            .iter()
            .find(|(name, _)| *name == service)
            .map(|(name, label)| (*name, *label))
        else {
            return LoginResult::Failed(format!("unknown service {service}"));
        };
        let Some((places, _)) = self.ask_places(service, label) else {
            return LoginResult::Cancelled;
        };
        match crate::auth::tui_login_google(service, &places) {
            Ok(lines) => LoginResult::Lines { lines, failed: false },
            Err(error) => LoginResult::Failed(error),
        }
    }

    /// The open places of a service address, in the order `service_places` gives them, plus an Azure deployment name.
    fn ask_places(
        &self,
        service: &str,
        label: &str,
    ) -> Option<(std::collections::BTreeMap<String, String>, Option<String>)> {
        let mut places = std::collections::BTreeMap::new();
        for (place, offered) in crate::service::service_places(service) {
            let what = crate::service::place_what(&place);
            let answer = self.ask(Question::text(format!("{label} {place}"), what, offered));
            let value = match answer {
                None => return None,
                Some(Answer::Text(text)) => text.trim().to_string(),
                Some(_) => return None,
            };
            if crate::service::place_problem(&place, &value).is_some() {
                return None;
            }
            places.insert(place, value);
        }
        let preset = crate::service::preset(service);
        let mut model = None;
        if preset.is_some_and(|preset| preset.deployment) {
            let offered = preset.and_then(|preset| preset.model).unwrap_or("");
            let answer = self.ask(Question::text(
                format!("{label} deployment name"),
                "The name the model was given when it was deployed.",
                offered,
            ));
            let value = match answer {
                None => return None,
                Some(Answer::Text(text)) => text.trim().to_string(),
                Some(_) => return None,
            };
            if value.is_empty() {
                return None;
            }
            model = Some(value);
        }
        Some((places, model))
    }
}

/// A service `/login` and `/logout` know, as `cli.KEY_SERVICES` spells it (`auth.rs`): `(service, label, env var)`.
type KeyService = (&'static str, &'static str, &'static str);

/// The sign-in progress line goes nowhere while the interface owns the screen (`ui.login` prints it in its own
/// scrollback after the callback, not while the browser is open).
#[allow(dead_code)] // the `--json` path installs no notifier; this keeps the signature in one place
fn silent_notify(_line: &str) {}

/// The table this interface offers. `auth.rs` keeps the same list for the command line; it is duplicated here because
/// the TUI must offer services the CLI knows without reaching into a private constant of another module.
fn key_services() -> Vec<KeyService> {
    vec![
        ("openai", "OpenAI", "OPENAI_API_KEY"),
        ("anthropic", "Anthropic", "ANTHROPIC_API_KEY"),
        ("openrouter", "OpenRouter", "OPENROUTER_API_KEY"),
        ("aimlapi", "AI/ML API", "AIMLAPI_API_KEY"),
        ("gemini", "Google Gemini", "GEMINI_API_KEY"),
        ("deepseek", "DeepSeek", "DEEPSEEK_API_KEY"),
        ("kimi", "Moonshot Kimi", "MOONSHOT_API_KEY"),
        ("kimi-cn", "Moonshot Kimi (CN)", "MOONSHOT_API_KEY"),
        ("qwen", "Alibaba Qwen", "DASHSCOPE_API_KEY"),
        ("qwen-cn", "Alibaba Qwen (CN)", "DASHSCOPE_API_KEY"),
        ("zai", "Z.ai GLM", "ZAI_API_KEY"),
        ("zhipu", "Zhipu GLM (CN)", "ZHIPU_API_KEY"),
        ("minimax", "MiniMax", "MINIMAX_API_KEY"),
        ("minimax-cn", "MiniMax (CN)", "MINIMAX_API_KEY"),
        ("xai", "xAI", "XAI_API_KEY"),
        ("groq", "Groq", "GROQ_API_KEY"),
        ("mistral", "Mistral", "MISTRAL_API_KEY"),
    ]
}

/// The two Google Cloud services: no key, only a project (`cli.GOOGLE_SERVICES`). The empty third field keeps the
/// same shape the picker's `KeyService` uses.
fn google_services() -> Vec<KeyService> {
    crate::service::google_services()
        .iter()
        .map(|(name, label)| (*name, *label, ""))
        .collect()
}

/// `plan_signs(cfg)` (`auth.Store.set_api_key`): a ChatGPT plan signs the requests instead of an API key.
fn plan_signs(cfg: &Map<String, Value>) -> bool {
    let provider = config_str(cfg, "provider");
    if !provider.is_empty() && provider != freehand_providers::RESPONSES {
        return false;
    }
    let base = config_str(cfg, "api_base");
    let base = if base.is_empty() {
        freehand_providers::provider::Provider::Responses.api_base().to_string()
    } else {
        base
    };
    if base.trim_end_matches('/')
        != freehand_providers::provider::Provider::Responses
            .api_base()
            .trim_end_matches('/')
    {
        return false;
    }
    let auth = config_str(cfg, "auth");
    if auth == "api_key" {
        return false;
    }
    if auth == "chatgpt" {
        return true;
    }
    // "auto": the sign-in is used whenever there is one; a missing/unknown value is handled like the runtime does.
    crate::auth::Store::new().has_login()
}

fn config_str(cfg: &Map<String, Value>, key: &str) -> String {
    cfg.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// `short_path` (`ui.py`): `~` for the person's home folder.
fn short_path(path: &Path) -> String {
    let home = user_home();
    let text = path.display().to_string();
    let root = home.display().to_string();
    if text == root {
        return "~".to_string();
    }
    if !root.is_empty() && text.starts_with(&format!("{root}{}", std::path::MAIN_SEPARATOR)) {
        let rest = &text[root.len()..];
        return format!("~{rest}");
    }
    text
}

/// `Path(arg).expanduser()`: only the leading `~` a person types is expanded.
fn expand_home(text: &str) -> String {
    let home = user_home();
    if text == "~" {
        return home.display().to_string();
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        return home.join(rest).display().to_string();
    }
    text.to_string()
}

/// A turn: one worker thread, one [`Agent`], one channel of observer events.
pub struct LiveTurn {
    shared: Arc<Mutex<Shared>>,
    control: Control,
    events: Option<Receiver<Value>>,
    /// The thread of the turn in flight, so a second message cannot start a race with one still stopping.
    worker: Option<std::thread::JoinHandle<()>>,
    /// How many images were pasted into this interface, so each `[Image #n]` token is distinct (`ui.Spinner.start`).
    pasted: usize,
}

impl LiveTurn {
    /// What the transport reports about a started turn: the half every implementation shares.
    fn begin_turn(&mut self, text: &str, images: Vec<Value>) -> Result<(), String> {
        let (dir, cwd, cfg) = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            (shared.dir.clone(), shared.cwd.clone(), shared.cfg.clone())
        };
        let (sender, receiver) = mpsc::channel::<Value>();
        let shared_out = Arc::clone(&self.shared);
        let control = self.control.clone();
        let message = text.to_string();
        let worker = std::thread::spawn(move || {
            // A current-thread runtime, created on the worker: the UI thread must not carry a reactor it never uses,
            // and the agent's futures are not `Send` across runtimes.
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    send_error(&sender, &format!("the turn runtime could not start: {error}"));
                    clear_busy(&shared_out);
                    return;
                }
            };
            runtime.block_on(async move {
                run_turn_async(dir, cwd, cfg, message, images, control, sender, shared_out).await
            });
        });
        self.worker = Some(worker);
        self.events = Some(receiver);
        Ok(())
    }
}

/// The worker's body, async so it can hold the agent's futures on its own runtime.
#[allow(clippy::too_many_arguments)]
async fn run_turn_async(
    dir: PathBuf,
    cwd: PathBuf,
    cfg: Map<String, Value>,
    text: String,
    images: Vec<Value>,
    control: Control,
    sender: mpsc::Sender<Value>,
    shared: Arc<Mutex<Shared>>,
) {
    let started = Instant::now();
    let mut agent = match Agent::open(&dir, Value::Object(cfg.clone())) {
        Ok(mut agent) => {
            // `ui.Interactive.open`: a failed sign-in is fixed from this interface, without leaving.
            agent.login_hint = "/login".to_string();
            agent
        }
        Err(error) => {
            send_error(&sender, &format!("the session could not be opened: {error}"));
            clear_busy(&shared);
            return;
        }
    };
    agent.headless = false;
    agent.control = control.clone();
    // `ui.Interactive.__init__`: the interactive session attaches the person's hooks when it opens.
    agent.attach_hooks(&paths::home().join("config.json"), &cwd);
    // The message is submitted below, so this is an interactive turn, not a headless run reading `task.md`.
    agent.resumed = true;
    // The observer's payloads are the turn loop's semantic events; the renderer owns their presentation.
    // `saw_text` remembers whether any streamed text reached the interface, so a transport that ignored `stream`
    // (one buffered JSON answer, `providers.Chat.pair_calls`) still shows the reply once at the end — and one that streamed
    // is not shown twice.
    let saw_text = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let sender = Arc::new(Mutex::new(sender.clone()));
        let saw_text = Arc::clone(&saw_text);
        let tail = Arc::new(Mutex::new(Option::<Arc<std::sync::atomic::AtomicBool>>::None));
        let tail_dir = dir.clone();
        let tail_sender = Arc::clone(&sender);
        agent.observer = Some(Arc::new(move |kind: &str, data: Value| {
            if EventKind::from_str(kind) == Some(EventKind::Stream)
                && data.get("event").and_then(Value::as_str).and_then(EventKind::from_str)
                    == Some(EventKind::ResponseOutputTextDelta)
            {
                saw_text.store(true, Ordering::Relaxed);
            }
            // `control.Controller.observe`: a bash command's output file is followed while it runs.
            if EventKind::from_str(kind) == Some(EventKind::ToolStart)
                && data.get("name").and_then(Value::as_str) == Some("bash")
            {
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                *tail.lock().unwrap_or_else(|error| error.into_inner()) = Some(Arc::clone(&stop));
                let sender = Arc::clone(&tail_sender);
                let out_dir = tail_dir.join("log").join("outputs");
                std::thread::spawn(move || follow_tui(&out_dir, &sender, &stop));
            } else if EventKind::from_str(kind) == Some(EventKind::ToolEnd) {
                if let Some(stop) = tail.lock().unwrap_or_else(|error| error.into_inner()).take() {
                    stop.store(true, Ordering::SeqCst);
                }
            }
            if let Some(event) = observed_event(kind, &data) {
                let _ = sender.lock().unwrap_or_else(|error| error.into_inner()).send(event);
            }
        }));
    }
    // `control.Controller.turn`: the checkpoint is taken off the turn's critical path, and commands wait for it. The gate
    // opens even when the snapshot fails, so a broken repository cannot deadlock the bash tool.
    // `ui.Interactive.wait`: the first message of a session carries the `<context>` block. Checked before the snapshot
    // gate so the gate's label is the person's own text, as upstream's is.
    let text = first_message(&shared, &cwd, &text);
    let snapshot_items = agent.store.items.len();
    let (snapshot_gate, snapshot_commit) = snapshot_gate(&dir, &text, snapshot_items, wall_secs());
    agent.tools_gate = Some(Arc::clone(&snapshot_gate));
    let session_lock = match agent.lock_session() {
        Ok(lock) => lock,
        Err(error) => {
            send_error(&sender, &format!("{error}"));
            clear_busy(&shared);
            return;
        }
    };
    control.reset();
    if let Err(error) = agent.submit_keeping_cancel_with_images(&text, images) {
        send_error(&sender, &format!("the message could not be added: {error}"));
        clear_busy(&shared);
        return;
    }
    let session_id = agent
        .meta
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let client = match build_client_with_auth(&Value::Object(cfg.clone()), &session_id, Some(&paths::auth_json())) {
        Ok(client) => client,
        Err(reason) => {
            send_error(&sender, &reason);
            clear_busy(&shared);
            return;
        }
    };
    let outcome = agent.run_interactive(client).await;
    agent.tools_gate = None;
    finish_snapshot(&dir, snapshot_gate, snapshot_commit);
    // `ui.Interactive.send.stopped`: the person stopped the turn. `interrupted()` closes the open tool calls and journals the
    // stop; the interface has already drawn its line (the Esc key closed the turn), so nothing is emitted here.
    if matches!(outcome, RunOutcome::Cancelled) {
        let _ = agent.interrupted();
        let trigger = {
            let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.apply_meta(&agent.meta);
            shared.started = None;
            shared.status = "idle".to_string();
            shared.status_cmd.clone()
        };
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
        return;
    }
    let summary = agent.last_summary.clone();
    // `agent.Agent.submit`: what `submit()` does at the end of an interactive turn (no `result.md`; that is headless).
    let _ = agent.settle_interactive(&outcome, &summary);
    let status = turn_status(&outcome);
    let elapsed = started.elapsed().as_secs_f64();
    // A buffered answer (a service that ignored `stream`) produced no deltas, so the reply is sent in one block; the
    // renderer's stream handler draws it exactly like a completed stream. A streamed answer already reached the
    // interface, so it is not repeated here.
    if !saw_text.load(Ordering::Relaxed) && !summary.is_empty() && matches!(status, "replied" | "done") {
        let _ = sender.send(json!({
            "type": "stream",
            "event": "response.output_text.delta",
            "data": {"delta": summary},
        }));
    }
    {
        let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
        shared.apply_meta(&agent.meta);
        shared.started = None;
    }
    let shown = if matches!(status, "replied" | "done") {
        String::new()
    } else {
        summary
    };
    notify_turn(elapsed, status);
    let _ = sender.send(json!({
        "type": "turn_end",
        "status": status,
        "summary": shown,
        "elapsed_s": elapsed,
    }));
    let trigger = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .status_cmd
        .clone();
    if let Some(cmd) = trigger {
        cmd.trigger();
    }
    drop(session_lock);
    // `ui.Interactive.send.record`: after the turn is drawn, observational only.
    if let Some(hooks) = agent.hooks.as_ref() {
        hooks.post_turn(status, elapsed);
    }
}

impl Turn for LiveTurn {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.start_images(text, &[])
    }

    fn shell(&mut self, command: &str, share: bool) -> Result<(), String> {
        let command = command.trim().to_string();
        if command.is_empty() {
            return Err("There is no command.".to_string());
        }
        let (dir, cwd, cfg) = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            (shared.dir.clone(), shared.cwd.clone(), shared.cfg.clone())
        };
        let (tx, rx) = mpsc::channel();
        self.events = Some(rx);
        // A fresh token for this command (X C4): an Esc that cancelled an earlier turn left the token cancelled, so
        // the next `!command` was killed on its first poll.
        self.control.reset();
        let control = self.control.clone();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(json!({"type": "tool_start", "name": "bash", "args": {"command": command}}));
            let shell = freehand_agent::bash::locate_shell(|name| std::env::var_os(name), |path| path.is_file());
            let mut shell_command = freehand_core::win::command(&shell);
            shell_command
                .arg("-lc")
                .arg(&command)
                .current_dir(&cwd)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Unix: lead a process group so Esc's `kill_tree` reaches the whole tree, exactly like the bash tool
            // (F33); without it kill(-pid) hit nothing and child.wait() blocked behind surviving descendants.
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                shell_command.process_group(0);
            }
            let mut child = match shell_command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let _ = tx.send(json!({"type": "tool_end", "name": "bash",
                        "args": {"command": command}, "result": format!("Could not start the shell: {error}")}));
                    return;
                }
            };
            let output = Arc::new(Mutex::new(String::new()));
            let mut readers = Vec::new();
            for source in [
                child
                    .stdout
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
                child
                    .stderr
                    .take()
                    .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
            ]
            .into_iter()
            .flatten()
            {
                let output = Arc::clone(&output);
                let tx = tx.clone();
                readers.push(std::thread::spawn(move || {
                    use std::io::Read;
                    let mut source = source;
                    // Bound the captured output of an interactive !command (X C15): keep draining so the child never
                    // blocks on a full pipe, but stop accumulating and forwarding past 2 MiB.
                    const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
                    let mut buffer = [0u8; 8192];
                    while let Ok(read) = source.read(&mut buffer) {
                        if read == 0 {
                            break;
                        }
                        let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                        let mut out = output.lock().unwrap_or_else(|error| error.into_inner());
                        if out.len() >= MAX_OUTPUT_BYTES {
                            continue;
                        }
                        let remaining = MAX_OUTPUT_BYTES - out.len();
                        let piece: String = text.chars().take(remaining).collect();
                        out.push_str(&piece);
                        if out.len() >= MAX_OUTPUT_BYTES {
                            out.push_str(
                                "
…[output truncated]…
",
                            );
                        }
                        drop(out);
                        let _ = tx.send(json!({"type": "tool_output", "delta": piece}));
                    }
                }));
            }
            // `control.Controller.shell`: Esc stops the person's own command; poll so the token is noticed without a
            // blocking wait, then kill the process tree as `inputs.stop_shell` does.
            let mut stopped = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => {}
                    Err(_) => break None,
                }
                if control.is_cancelled() {
                    freehand_agent::bash::kill_tree(child.id());
                    stopped = true;
                    break child.wait().ok();
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            };
            for reader in readers {
                let _ = reader.join();
            }
            let rc = status.map(|status| status.code().unwrap_or(-1)).unwrap_or(-1);
            let _ = stopped;
            let text = output.lock().unwrap_or_else(|error| error.into_inner()).clone();
            if share {
                share_shell(&dir, &cfg, &command, rc, &text);
            }
            let _ = tx.send(json!({"type": "tool_end", "name": "bash",
                "args": {"command": command}, "result": format!("{}
[exit {rc}]", text.trim_end())}));
        });
        self.worker = Some(worker);
        Ok(())
    }

    fn start_images(&mut self, text: &str, images: &[Image]) -> Result<(), String> {
        if let Some(worker) = self.worker.as_ref() {
            if !worker.is_finished() {
                // Esc closes the interface's turn at once; the worker may still be unwinding. A second turn now
                // would run two agents over one session, so it waits for the first to finish instead.
                return Err("the previous turn is still stopping; try again in a moment".to_string());
            }
        }
        // `ui.Interactive.send`: keep each image in the session's `images/` folder, then send its `input_image` part.
        // A payload that is not one of the four image types has no part (upstream drops it the same way).
        let dir = {
            let shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.dir.clone()
        };
        let mut parts = Vec::new();
        for image in images {
            let _ = freehand_workbench::export::store_image(&dir, &image.bytes);
            if let Some(part) = freehand_workbench::export::image_part(&image.bytes) {
                parts.push(part);
            }
        }
        {
            let mut shared = self.shared.lock().unwrap_or_else(|error| error.into_inner());
            shared.started = Some(Instant::now());
            shared.status = "running".to_string();
        }
        self.begin_turn(text, parts)
    }

    fn next_event(&mut self) -> Option<Value> {
        self.events.as_ref()?.try_recv().ok()
    }

    fn interrupt(&mut self) {
        self.control.cancel();
    }

    fn paste_image(&mut self) -> Option<Image> {
        // `ui.Interactive.paste_image`: the clipboard's image as a token; `None` covers "nothing there" and "no clipboard API".
        let bytes = freehand_tui::clipboard::clipboard_image_now()?;
        self.pasted += 1;
        Some(Image {
            token: format!("[Image #{}]", self.pasted),
            bytes,
            label: "clipboard".to_string(),
        })
    }
}

/// The interface's two injected halves over one session.
///
/// * `fresh` is upstream's `self.fresh`: true when this session has no conversation yet, so the first message must
///   carry the `<context>` block (`ui.Interactive.paste_image`).
pub fn live(dir: &Path, cwd: &Path, cfg: Map<String, Value>, fresh: bool) -> Live {
    let shared = Arc::new(Mutex::new(Shared::new(dir.to_path_buf(), cwd.to_path_buf(), cfg)));
    shared.lock().unwrap_or_else(|error| error.into_inner()).fresh = fresh;
    // `ui.Interactive.__init__`: the status-line command reads the session as it is and updates asynchronously.
    let weak_payload = Arc::downgrade(&shared);
    let weak_idle = Arc::downgrade(&shared);
    let status_cmd = hooks::StatusLineCommand::new(
        paths::settings_path(),
        cwd.to_path_buf(),
        Box::new(move || match weak_payload.upgrade() {
            Some(shared) => status_payload(&shared.lock().unwrap_or_else(|error| error.into_inner())),
            None => Map::new(),
        }),
        Box::new(|| {}),
        Box::new(move || match weak_idle.upgrade() {
            Some(shared) => shared
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .started
                .is_none(),
            None => true,
        }),
    );
    shared.lock().unwrap_or_else(|error| error.into_inner()).status_cmd = Some(status_cmd.clone());
    status_cmd.trigger();
    let width = Arc::new(AtomicUsize::new(80));
    Live {
        session: LiveSession {
            shared: Arc::clone(&shared),
            width: Arc::clone(&width),
            interaction: Arc::new(Interaction::new()),
            screen: Arc::new(Mutex::new(None)),
            login_rx: None,
        },
        turn: LiveTurn {
            shared: Arc::clone(&shared),
            control: Control::new(),
            events: None,
            worker: None,
            pasted: 0,
        },
        shared,
        width,
    }
}

/// Stop the user's status-line command when the interface leaves (`ui.Interactive.run`'s `finally`).
pub fn close_status_line(shared: &Arc<Mutex<Shared>>) {
    let cmd = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .status_cmd
        .clone();
    if let Some(cmd) = cmd {
        cmd.close();
    }
}

/// `ui.Interactive.start_turn`: on a session with no conversation yet the first message is the context block plus the text.
fn first_message(shared: &Arc<Mutex<Shared>>, cwd: &Path, text: &str) -> String {
    let fresh = {
        let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
        let fresh = shared.fresh;
        shared.fresh = false;
        fresh
    };
    if !fresh {
        return text.to_string();
    }
    let trusted = crate::headless::trust(&crate::headless::load_settings(), cwd) == Some(true);
    format!("{}{}", crate::headless::context_block(cwd, 40_000, trusted), text)
}

// ----------------------------------------------------------------------------------------------------------------------
// The wire between the turn loop and the renderer

/// One observer payload as the renderer wants it (`control.observe`, `control.Controller.observe`).
///
/// The turn loop reports `model_call`, `tool_start`, `tool_end`, `retry`, `transcript_edit` and `log`. The renderer
/// draws the first four; an edit is reflected by the next status line, and a log line has no screen of its own.
/// `ui.replay()` (`ui.Interactive.observe`): the conversation so far, as the events that drew it live.
///
/// The timeline is read through [`freehand_workbench::export::timeline`], the same folded record `/export` prints, so
/// a resumed conversation is drawn from exactly the events the session wrote. The last `REPLAY_STEPS` entries are
/// drawn (upstream's ceiling: `ui.Interactive.observe`), starting at a turn boundary, and a notice names what was left out. Every
/// entry maps to the renderer event its live counterpart produced: a user message to `user`, an assistant reply or a
/// `finish` summary to `text` (the same Markdown blocks), a `bash` call to `tool_start`/`tool_end`, a compaction to a
/// side note, and so on. A turn is closed the way upstream closes it: `✓ Worked for …` between the person's message
/// and the last step (`ui.Interactive.observe`).
fn history_events(dir: &Path) -> Vec<Value> {
    /// `ui.Interactive.observe`: how many of a resumed session's entries are drawn at first (ctrl+o draws them all).
    const REPLAY_STEPS: usize = 40;
    /// `ui.Interactive.observe`: the note under a reply an older session cut.
    const CUT_NOTE: &str = "… the rest of this reply was not kept in the log (sessions before this version cut long \
                             replies)";

    let mut entries: Vec<freehand_workbench::export::TimelineEntry> = freehand_workbench::export::timeline(dir)
        .into_iter()
        .filter(|entry| {
            !matches!(
                entry,
                freehand_workbench::export::TimelineEntry::Step { .. }
                    | freehand_workbench::export::TimelineEntry::Shared { .. }
                    | freehand_workbench::export::TimelineEntry::Refusal { .. }
            )
        })
        .collect();
    // `ui.Spinner.start`: drop the oldest entries, then move the start to the next turn boundary.
    let mut hidden = entries.len().saturating_sub(REPLAY_STEPS);
    if hidden > 0 {
        entries.drain(..hidden);
        while !entries.is_empty()
            && !matches!(
                entries.first(),
                Some(freehand_workbench::export::TimelineEntry::User { .. })
            )
        {
            hidden += 1;
            entries.remove(0);
        }
    }
    let mut events: Vec<Value> = Vec::new();
    if hidden > 0 {
        events.push(json!({
            "type": "notice",
            "text": format!("… {hidden} earlier steps · ctrl+o shows them (/export the whole session)"),
        }));
    }

    let mut open = false;
    let mut started: Option<f64> = None;
    let mut last: Option<f64> = None;
    let close = |events: &mut Vec<Value>, open: &mut bool, started: Option<f64>, last: Option<f64>| {
        if !*open {
            return;
        }
        match (started, last) {
            // `✓ Worked for …` when both ends are known and ordered; `✓ Done` otherwise (`ui.Interactive.on_paste`).
            (Some(start), Some(end)) if end >= start => {
                events.push(json!({"type": "turn_end", "status": "replied", "elapsed_s": end - start}));
            }
            _ => events.push(json!({"type": "line", "text": "✓ Done"})),
        }
        *open = false;
    };

    for entry in entries {
        use freehand_workbench::export::TimelineEntry as Entry;
        match entry {
            Entry::User {
                text,
                queued,
                images,
                ts,
            } => {
                // A queued message joined the running turn; only a fresh one starts a new one (`ui.Interactive.expand_last`).
                if !queued {
                    close(&mut events, &mut open, started, last);
                    open = true;
                    started = ts_f64(&ts);
                }
                let attachments: Vec<String> = if images == 0 {
                    Vec::new()
                } else {
                    vec![format!("{images} image{}", if images == 1 { "" } else { "s" })]
                };
                events.push(json!({"type": "user", "text": text, "attachments": attachments}));
                last = ts_f64(&ts).or(last);
            }
            Entry::Assistant { text, partial, ts } => {
                // `ui.Renderer.cut_note`: the same Markdown blocks the streamed reply drew, closed by `cut_note` when the
                // old log kept only its first 4000 characters.
                events.push(json!({"type": "text", "delta": format!("{text}\n")}));
                if partial {
                    events.push(json!({"type": "notice", "text": CUT_NOTE}));
                }
                last = ts_f64(&ts).or(last);
            }
            Entry::Finish { summary, partial, ts } => {
                if !summary.trim().is_empty() {
                    events.push(json!({"type": "text", "delta": format!("{summary}\n")}));
                }
                if partial {
                    events.push(json!({"type": "notice", "text": CUT_NOTE}));
                }
                last = ts_f64(&ts).or(last);
            }
            Entry::Tool {
                kind,
                args,
                result,
                stopped,
            } => {
                let name = kind;
                let args = Value::Object(args);
                let args_map = args.as_object().cloned().unwrap_or_default();
                events.push(json!({"type": "tool_start", "name": name.clone(), "args": args.clone()}));
                let output = match &result {
                    // `ui.Interactive.command`: the call as it looked live — command, status, head and tail of the output.
                    Some(result) => {
                        let mut body = freehand_workbench::export::bash_output(&args_map, Some(result));
                        let killed = truthy(result.get("killed").unwrap_or(&Value::Null));
                        let seconds = result.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
                        let tail = if killed {
                            format!("[killed after {seconds:.1}s timeout]")
                        } else {
                            let exit = result.get("exit_code").and_then(Value::as_i64).unwrap_or(0);
                            format!("[exit {exit}, {seconds:.1}s]")
                        };
                        while body.ends_with('\n') {
                            body.pop();
                        }
                        format!("{body}\n{tail}")
                    }
                    None if stopped => "stopped".to_string(),
                    None => String::new(),
                };
                events.push(json!({"type": "tool_end", "name": name, "args": args, "result": output}));
            }
            Entry::Edit {
                you,
                before,
                after,
                tokens_before,
                tokens_after_est,
                images_before,
                images_after,
                viewed,
            } => {
                if viewed.is_some() {
                    events.push(json!({"type": "line", "text": format!(" ◉ Viewed {}", viewed_note(&viewed))}));
                } else {
                    let who = if you {
                        "You edited the context"
                    } else {
                        "The model edited its own context"
                    };
                    let note = freehand_workbench::export::edit_note(
                        Some(&tokens_before),
                        Some(&tokens_after_est),
                        Some(&before),
                        Some(&after),
                        Some(&images_before),
                        Some(&images_after),
                    );
                    events.push(json!({"type": "line", "text": format!(" ◆ {who} · {note}")}));
                }
            }
            Entry::Compaction {
                failed: _,
                tokens_before,
                estimated_tokens_after,
                error,
                archive: _,
                fallback,
            } => {
                let note = freehand_workbench::export::compaction_note_with(
                    Some(&tokens_before),
                    Some(&estimated_tokens_after),
                    Some(&error),
                    fallback,
                );
                events.push(json!({"type": "notice", "text": note}));
            }
            Entry::Interrupt { ts } => {
                events.push(json!({"type": "interrupt"}));
                open = false;
                last = ts_f64(&ts).or(last);
            }
            Entry::TurnEnd { status, summary, ts } => {
                let status = status.as_str().unwrap_or("");
                // A finished turn is drawn by `✓ Worked for …`; only an abnormal ending prints its own line
                // (`ui.Renderer.group_detail`).
                if !matches!(status, "" | "replied" | "done") {
                    events.push(json!({"type": "turn_end", "status": status, "summary": summary}));
                    open = false;
                }
                last = ts_f64(&ts).or(last);
            }
            // `ui.Interactive.command` has no branch for these: the steps are what `ctrl+o` folds away, a shared context
            // block and a refusal are not shown, and a changed-files list renders from its own command.
            Entry::Reasoning { ts: value, .. } => {
                last = ts_f64(&value).or(last);
            }
            Entry::Step { .. } | Entry::Shared { .. } | Entry::Refusal { .. } | Entry::Changes { .. } => {}
        }
    }
    close(&mut events, &mut open, started, last);
    events
}

/// `ui.size_text`: the images a model put into its context to view them, "2 images · 1400×954, 1400×954".
fn viewed_note(viewed: &Option<Value>) -> String {
    let Some(Value::Array(rows)) = viewed else {
        return String::new();
    };
    let sizes: Vec<String> = rows
        .iter()
        .map(|row| match row.get("w").and_then(Value::as_u64) {
            Some(width) => format!("{width}×{}", row.get("h").and_then(Value::as_u64).unwrap_or(0)),
            None => format!("{} KB", row.get("kb").and_then(Value::as_u64).unwrap_or(0)),
        })
        .collect();
    let shown = sizes.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    let more = if sizes.len() > 3 {
        format!(", +{}", sizes.len() - 3)
    } else {
        String::new()
    };
    format!(
        "{} image{} · {shown}{more}",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" }
    )
}

/// A journal timestamp as seconds; a missing or non-numeric one is `None` (the replay then says `Done`).
fn ts_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// `Resumed · {turn} model calls so far · {model} · {effort}[ · N% context][ · cost]` (`ui.context_share`), from the
/// same fields the footer's `footer_parts`/`context_share` read. `None` for a session with no conversation yet, which
/// is what `start_over` on a fresh session shows (the welcome alone).
fn resumed_notice(dir: &Path) -> Option<String> {
    let meta: Value = std::fs::read_to_string(paths::meta_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())?;
    let cfg = freehand_core::config::Config::load(dir).0.to_value();
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let model = text(&cfg, "model");
    let effort = text(&cfg, "reasoning_effort");
    let turn = meta.get("turn").and_then(Value::as_u64).unwrap_or(0);
    let mut line = format!("Resumed · {turn} model calls so far · {model} · {effort}");
    // `context_share` (`ui.context_share`): the share of the window the last request used, when both are known.
    let window = cfg.get("context_window").and_then(Value::as_f64).unwrap_or(0.0);
    let used = meta.get("last_context_tokens").and_then(Value::as_f64).unwrap_or(0.0);
    if window > 0.0 && used > 0.0 {
        line.push_str(&format!(" · {:.0}% context", (used / window).min(1.0) * 100.0));
    }
    // `footer_parts` (`ui.footer_parts`): the cost after the bar, only from a cent up.
    let auth = meta.get("auth").and_then(Value::as_str).unwrap_or("");
    let input_tokens = meta.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cost_usd = meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    let known = meta.get("cost_known").and_then(Value::as_bool).unwrap_or(true);
    let cost = cost_text(cost_usd, known, auth, input_tokens, false);
    if !cost.is_empty() && cost_usd >= 0.01 {
        line.push_str(&format!(" · {cost}"));
    }
    Some(line)
}

/// `follow_output` for the terminal: read the newest `log/outputs` file every 200 ms and send `tool_output` deltas.
fn follow_tui(out_dir: &Path, sender: &Arc<Mutex<mpsc::Sender<Value>>>, stop: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering;
    let before: std::collections::HashSet<String> = std::fs::read_dir(out_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let mut path: Option<PathBuf> = None;
    let mut position = 0u64;
    let mut skipped = false;
    let mut sent = 0usize;
    while !stop.load(Ordering::SeqCst) && sent < 20_000 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if path.is_none() {
            let mut fresh: Vec<String> = std::fs::read_dir(out_dir)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned()))
                        .filter(|name| !before.contains(name))
                        .collect()
                })
                .unwrap_or_default();
            fresh.sort();
            if let Some(name) = fresh.last() {
                path = Some(out_dir.join(name));
            }
        }
        let Some(file) = path.as_ref() else { continue };
        let mut raw = Vec::new();
        if let Ok(mut handle) = std::fs::File::open(file) {
            use std::io::{Read, Seek, SeekFrom};
            if handle.seek(SeekFrom::Start(position)).is_ok() {
                let _ = handle.read_to_end(&mut raw);
            }
        }
        position += raw.len() as u64;
        let text = String::from_utf8_lossy(&raw);
        if text.is_empty() {
            continue;
        }
        let text = if !skipped {
            match text.find(char::from(10)) {
                Some(at) => {
                    skipped = true;
                    &text[at + 1..]
                }
                None => "",
            }
        } else {
            &text
        };
        if text.is_empty() || stop.load(Ordering::SeqCst) {
            continue;
        }
        sent += text.chars().count();
        let _ = sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .send(json!({"type": "tool_output", "delta": text}));
    }
}

fn observed_event(kind: &str, data: &Value) -> Option<Value> {
    match EventKind::from_str(kind)? {
        // `agent._on_stream` (`agent.Agent._on_stream`): the provider's normalised SSE event, passed through unchanged so
        // the renderer's `stream` branch draws the text as it arrives.
        EventKind::Stream => Some(json!({
            "type": "stream",
            "event": data.get("event").cloned().unwrap_or(Value::Null),
            "data": data.get("data").cloned().unwrap_or(Value::Null),
        })),
        EventKind::ModelCall => Some(json!({
            "type": "model_call",
            "turn": data.get("turn").cloned().unwrap_or(Value::Null),
        })),
        EventKind::ToolStart => Some(json!({
            "type": "tool_start",
            "name": data.get("name").cloned().unwrap_or(Value::Null),
            "args": data.get("args").cloned().unwrap_or(Value::Null),
            "output": data.get("output").cloned().unwrap_or(Value::Null),
        })),
        EventKind::ToolEnd => Some(json!({
            "type": "tool_end",
            "name": data.get("name").cloned().unwrap_or(Value::Null),
            "args": data.get("args").cloned().unwrap_or(Value::Null),
            "result": data.get("result").cloned().unwrap_or(Value::Null),
        })),
        EventKind::Retry => {
            let mut event = data.clone();
            if let Value::Object(map) = &mut event {
                map.insert("type".into(), json!("retry"));
            }
            Some(event)
        }
        _ => None,
    }
}

/// The turn's status word for the interface: a reply is `replied`, a stop is `interrupted`.
fn turn_status(outcome: &RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Done | RunOutcome::Replied => "replied",
        RunOutcome::Cancelled => "interrupted",
        other => other.status(),
    }
}

/// `cost_text` (`ui.cost_text`): `$0.12`, or `≈$0.12 at API prices` on a ChatGPT plan; empty without usage.
fn cost_text(cost_usd: f64, known: bool, auth: &str, input_tokens: u64, long: bool) -> String {
    if !known || input_tokens == 0 {
        return String::new();
    }
    let text = format!("${cost_usd:.2}");
    if auth == "chatgpt" {
        return format!("≈{text}") + if long { " at API prices" } else { "" };
    }
    text
}

/// `kfmt` (`ui.kfmt`): `12.3K`, `1.2M`, or the plain integer below a thousand.
fn kfmt(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}K", n / 1e3)
    } else {
        format!("{}", n as i64)
    }
}

/// The line left in the terminal after the alternate screen goes (`ui.kfmt`).
pub fn goodbye(shared: &Shared, session_name: &str) -> String {
    let auth = shared.cfg.get("auth").and_then(Value::as_str).unwrap_or("");
    let cost = cost_text(shared.cost_usd, shared.cost_known, auth, shared.input_tokens, false);
    let mut parts = vec!["Session saved".to_string()];
    if shared.input_tokens > 0 {
        parts.push(format!(
            "{} in · {} out",
            kfmt(shared.input_tokens as f64),
            kfmt(shared.output_tokens as f64)
        ));
    }
    if !cost.is_empty() {
        parts.push(cost);
    }
    parts.push(format!("freehand -c resumes it here (or --resume {session_name})"));
    parts.join(" · ")
}

/// `control.Controller.turn.record`'s `checkpoint_async(label, record)`, with the failure swallowed into the gate: a snapshot
/// that cannot be taken turns `/undo` off, it does not stop the command the model is about to run.
fn snapshot_gate(
    dir: &Path,
    text: &str,
    items: usize,
    sent: f64,
) -> (
    Arc<freehand_agent::agent::ToolsGate>,
    Arc<std::sync::Mutex<Option<String>>>,
) {
    let session = dir.to_path_buf();
    let label = text.lines().next().unwrap_or("").chars().take(80).collect::<String>();
    let asked: String = text.chars().take(4000).collect();
    let commit = Arc::new(std::sync::Mutex::new(None));
    let slot = Arc::clone(&commit);
    let gate = freehand_agent::agent::tools_gate_after(move || {
        let workdir = freehand_core::config::Config::load(&session)
            .0
            .to_value()
            .get("workdir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let store = freehand_workbench::snapshots::open_under(&paths::home(), &user_home(), &workdir, &session)
            .map_err(|error| format!("the file snapshot could not be opened: {error}"))?;
        let found = freehand_workbench::snapshots::checkpoint(&store, &label)
            .map_err(|error| format!("the file snapshot could not be taken: {error}"))?;
        *slot.lock().unwrap_or_else(|error| error.into_inner()) = found.clone();
        append_message(&session, items, found.as_deref(), &asked, sent);
        Ok(())
    });
    (gate, commit)
}

/// `ui.Interactive.messages`: the checkpoint's completion records the message in `messages.json`; rewind reads the commit
/// from there. Atomic, Python `indent=1`, the same document the web `Controller` writes.
fn append_message(dir: &Path, items: usize, commit: Option<&str>, text: &str, sent: f64) {
    let path = paths::messages_json(dir);
    let mut records: Vec<Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    records.push(json!({"items": items, "commit": commit, "text": text, "time": sent}));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = store::py_dumps_indent_ascii(&Value::Array(records));
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    if std::fs::write(&temporary, text).is_ok() {
        let _ = std::fs::rename(&temporary, &path);
    }
}

/// `finish_snapshot` (`ui.Interactive.finish_snapshot`): close the checkpoint after the turn so `/undo` can establish authorship.
fn finish_snapshot(
    dir: &Path,
    gate: Arc<freehand_agent::agent::ToolsGate>,
    commit: Arc<std::sync::Mutex<Option<String>>>,
) {
    gate.wait(std::time::Duration::from_secs(130));
    let Some(commit) = commit.lock().unwrap_or_else(|error| error.into_inner()).clone() else {
        return;
    };
    let session = dir.to_path_buf();
    let workdir = freehand_core::config::Config::load(&session)
        .0
        .to_value()
        .get("workdir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let Ok(store) = freehand_workbench::snapshots::open_under(&paths::home(), &user_home(), &workdir, &session) else {
        return;
    };
    if store.disabled_reason().is_some() {
        return;
    }
    if let Ok(found) = freehand_workbench::snapshots::diff(&store, &commit, None, 0, "") {
        if let Some(to) = found.get("to").and_then(Value::as_str) {
            let _ = freehand_workbench::snapshots::finish(&store, &commit, to);
        }
    }
}

/// The terminal's own theme setting (`theme`, not the page's `web_theme`).
fn theme_name() -> String {
    read_settings()
        .get("theme")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_string()
}

/// `ui.Interactive.login_chatgpt.notify`: after a turn longer than 30 s, ring the terminal bell or post a macOS notification,
/// according to the `notify` setting (`bell` is the default; `off` disables it).
fn notify_turn(elapsed: f64, status: &str) {
    if elapsed < 30.0 {
        return;
    }
    let mode = read_settings()
        .get("notify")
        .and_then(Value::as_str)
        .unwrap_or("bell")
        .to_string();
    if mode == "off" {
        return;
    }
    if mode == "system" && cfg!(target_os = "macos") {
        let message = if matches!(status, "replied" | "done") {
            "Turn finished".to_string()
        } else {
            format!("Turn ended: {status}")
        };
        let _ = freehand_core::win::command("osascript")
            .arg("-e")
            .arg(format!("display notification \"{message}\" with title \"Freehand\""))
            .status();
    } else {
        print!("");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
}

/// `!command` with sharing: the output becomes a user-context item for the next model call.
fn share_shell(dir: &Path, cfg: &Map<String, Value>, command: &str, rc: i32, output: &str) {
    let text = format!(
        "I ran this command myself:
$ {command}
{}
[exit {rc}]",
        output.trim_end()
    );
    let provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("openai-responses");
    let item = if provider == "anthropic" {
        json!({"role": "user", "content": [{"type": "text", "text": text}]})
    } else if provider == "openai-chat" || provider == "copilot" {
        json!({"role": "user", "content": text})
    } else {
        freehand_core::tokens::user_message(vec![json!({"type": "input_text", "text": text})])
    };
    let mut items = transcript_items(dir).unwrap_or_default();
    items.push(item);
    let _ = freehand_session::store::atomic_write_json(&paths::transcript_json(dir), &json!({"items": items}));
    let turn = read_meta(dir).get("turn").and_then(Value::as_u64).unwrap_or(0);
    let _ =
        freehand_agent::journal::journal_event(dir, "user", json!({"text": text, "context_only": true, "turn": turn}));
}

/// `tui.editor_command`: editors put the cursor at a place given on their command line (`nano +line,col`,
/// `vim +normal! G$`, `emacs +line:col`, `vi +line`); an editor that takes none gets no argument.
fn editor_place(program: &str, text: &str, cursor: usize) -> Option<String> {
    let name = Path::new(program).file_name()?.to_string_lossy().to_lowercase();
    let before: String = text.chars().take(cursor).collect();
    let line = before.matches(char::from(10)).count() + 1;
    let column = before
        .rsplit(char::from(10))
        .next()
        .map(|part| part.chars().count() + 1)
        .unwrap_or(1);
    match name.as_str() {
        "nano" => Some(format!("+{line},{column}")),
        "vim" | "nvim" => Some("+normal! G$".to_string()),
        "emacs" => Some(format!("+{line}:{column}")),
        "vi" => Some(format!("+{line}")),
        _ => None,
    }
}

fn wall_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

fn send_error(sender: &mpsc::Sender<Value>, reason: &str) {
    let _ = sender.send(json!({"type": "turn_end", "status": "error", "summary": reason}));
}

fn clear_busy(shared: &Arc<Mutex<Shared>>) {
    let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
    shared.started = None;
}

// ----------------------------------------------------------------------------------------------------------------------
// Files and small helpers

fn string_field(cfg: &Map<String, Value>, key: &str) -> String {
    cfg.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn read_settings() -> Map<String, Value> {
    std::fs::read_to_string(paths::settings_path())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Write one settings key, leaving everything else in `config.json` as it was.
fn save_setting(key: &str, value: Value) {
    // The locked read-modify-write shared with the web server and MCP commands (F28/F37).
    let _ = freehand_session::settings::update_settings(|settings| {
        settings.insert(key.to_string(), value);
    });
}

/// The person's home directory, which `snapshots.rs` compares against to switch undo off in `~`.
fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `session.cwd` is stored as text; compare it through `Path` so slashes and case do not create false rows.
fn same_path(left: &str, right: &Path) -> bool {
    let left = Path::new(left);
    left == right || store::normalize_cwd(left).eq_ignore_ascii_case(&store::normalize_cwd(right))
}

/// The person's messages as `(text, time)`, from the journal's timeline (`control.history`).
/// `connections.saved_models(cfg)` (`connections.saved_models`): a profile's model list when the profile still names
/// the same service. A profile without a list, or one whose endpoint changed, falls through to discovery.
fn saved_models(cfg: &Map<String, Value>) -> Option<Vec<String>> {
    let settings = read_settings();
    let profiles = settings.get("connections").and_then(Value::as_object)?;
    let profile = profiles.get(cfg.get("connection_id").and_then(Value::as_str)?)?;
    let models = profile.get("models").and_then(Value::as_array)?;
    let models: Vec<String> = models
        .iter()
        .filter_map(Value::as_str)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
        .collect();
    if models.is_empty() {
        return None;
    }
    let config = profile.get("config").and_then(Value::as_object)?;
    for key in ["provider", "api_base", "api_key_env", "auth", "gateway"] {
        if cfg.get(key) != config.get(key) {
            return None;
        }
    }
    Some(models)
}

fn user_timeline(dir: &Path) -> Vec<(String, f64)> {
    let history = freehand_server::control::history(dir);
    history
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| {
            EventKind::from_str(entry.get("type").and_then(Value::as_str).unwrap_or("")) == Some(EventKind::User)
                && !entry.get("queued").and_then(Value::as_bool).unwrap_or(false)
        })
        .map(|entry| {
            (
                entry.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                entry.get("at").and_then(Value::as_f64).unwrap_or(0.0),
            )
        })
        .collect()
}

fn message_records(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(paths::messages_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

fn write_message_records(dir: &Path, records: &[Value]) {
    let _ = freehand_session::store::atomic_write_json(&paths::messages_json(dir), &Value::Array(records.to_vec()));
}

fn read_meta(dir: &Path) -> Value {
    std::fs::read_to_string(paths::meta_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn ago(then: f64) -> String {
    let now = wall_secs();
    if then <= 0.0 || now <= then {
        return String::new();
    }
    let seconds = (now - then) as i64;
    if seconds < 60 {
        "just now".to_string()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

fn transcript_items(dir: &Path) -> Option<Vec<Value>> {
    let text = std::fs::read_to_string(paths::transcript_json(dir)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.as_array().cloned()
}

/// The assistant's text items, oldest first (`ui.Interactive.login_chatgpt`).
fn assistant_texts(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for item in transcript_items(dir).unwrap_or_default() {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "assistant" {
            continue;
        }
        let text = match item.get("content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };
        if !text.is_empty() {
            out.push(text);
        }
    }
    out
}

/// One row of a snapshot `diff_report` (`{"status": "M", "path": …, "binary": …, "added": …}`).
fn file_change(row: &Value) -> Option<FileChange> {
    let path = row.get("path").and_then(Value::as_str)?.to_string();
    let status = row
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("M")
        .chars()
        .next()
        .unwrap_or('M');
    let binary = row.get("binary").and_then(Value::as_bool).unwrap_or(false);
    Some(FileChange {
        status,
        path,
        added: (!binary).then(|| row.get("added").and_then(Value::as_u64).unwrap_or(0)),
        removed: (!binary).then(|| row.get("deleted").and_then(Value::as_u64).unwrap_or(0)),
    })
}

// ----------------------------------------------------------------------------------------------------------------------
// Opening an interactive session (`cli.cmd_check`)

/// What `freehand [--resume [ID]] [-c] [--fork] …` asked for, already parsed by `main`.
#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    pub first: Option<String>,
    pub resume: Option<String>,
    pub cont: bool,
    pub fork: bool,
    pub overrides: Map<String, Value>,
}

/// Why opening stopped before the screen existed. The message has already been written; the code is the exit status.
pub struct Stop(pub i32);

/// An interface ready to be driven: the screen value, and what it takes to say goodbye.
pub struct Interactive {
    pub app: freehand_tui::app::App,
    pub shared: Arc<Mutex<Shared>>,
    pub session_name: String,
    pub width: Arc<AtomicUsize>,
}

/// `run_interactive` (`cli.run_interactive`), minus the terminal itself: picks or creates the session, then builds the
/// screen over [`Live`].
///
/// The resume picker and the trust question are text prompts on standard error, not `tui.select` dialogs, because
/// this build has no modal picker in the interface yet (the answer and the consequences are identical). `--fork`
/// copies the picked session through `store::fork` before anything is opened, exactly as `cli.pick_session` does.
pub fn open(
    cwd: &Path,
    options: &StartOptions,
    mode: freehand_tui::input::Mode,
    size: (usize, usize),
) -> Result<Interactive, Stop> {
    let settings = crate::headless::load_settings();
    let picked = pick_session(cwd, options)?;
    // `cli.pick_session`: `--fork` turns the picked session into a copy before anything is opened, for `--resume ID`
    // and for the picker alike; the session that was picked is left as it was.
    let picked = match picked {
        Some(dir) if options.fork => {
            let before = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let copy = store::fork(&dir).map_err(|error| {
                eprintln!("the session could not be forked: {error}");
                Stop(2)
            })?;
            let name = copy
                .dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            eprintln!("Forked {before} into {name}.");
            Some(copy.dir)
        }
        other => other,
    };
    let (dir, cfg, resumed) = match picked {
        Some(dir) => {
            let loaded = freehand_core::config::Config::load(&dir).0;
            let mut cfg: Map<String, Value> = match loaded.to_value() {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            let bound: Vec<&str> = ["provider", "api_base", "api_key_env"]
                .into_iter()
                .filter(|key| options.overrides.contains_key(*key))
                .collect();
            if !bound.is_empty() {
                let flags = bound
                    .iter()
                    .map(|key| format!("--{}", key.replace('_', "-")))
                    .collect::<Vec<_>>()
                    .join(", ");
                eprintln!("Ignored for a resumed session: {flags}.");
            }
            for (key, value) in &options.overrides {
                if !bound.contains(&key.as_str()) {
                    cfg.insert(key.clone(), value.clone());
                }
            }
            (dir, cfg, true)
        }
        None => {
            let trusted = match crate::headless::trust(&settings, cwd) {
                Some(value) => value,
                None => match ask_trust(cwd)? {
                    Some(value) => value,
                    None => return Err(Stop(0)),
                },
            };
            let root = paths::sessions_dir();
            let session = store::create_at(
                &root,
                store::CreateOptions {
                    cwd: cwd.to_path_buf(),
                    project: Some(cwd.to_path_buf()),
                    interactive: true,
                    created: store::LocalTime::now(),
                    suffix: store::random_suffix(),
                    worktree: None,
                    title: String::new(),
                    preview: String::new(),
                },
            )
            .map_err(|error| {
                eprintln!("the session could not be created: {error}");
                Stop(2)
            })?;
            let dir = session.dir;
            let provider = cfg_provider(&options.overrides, &settings);
            let mut config = crate::headless::new_config(cwd, true, &options.overrides, &settings, trusted);
            // `session.trust`: the trust decision is a session key, decided once when the session starts.
            config
                .entry("project_instructions".to_string())
                .or_insert(Value::Bool(trusted));
            crate::headless::write_session_files(&dir, &provider, &config, true);
            (dir, config, false)
        }
    };
    let fresh = !resumed || transcript_items(&dir).map(|items| items.is_empty()).unwrap_or(true);
    let session_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let live = live(&dir, cwd, cfg, fresh);
    live.session.set_width(size.0);
    let mut app = freehand_tui::app::App::with_parts(size.0, size.1, mode, Box::new(live.session), Box::new(live.turn));
    // `inputs.ProjectHistory(auth.home()/history, cwd)` (`ui.Interactive.open`): every TTY interface shares one history
    // file; a pipe has no input area to remember.
    if mode != freehand_tui::input::Mode::Pipe {
        app.enable_history(freehand_session::paths::history_file(), cwd.to_path_buf());
        // `style.py`: the palette the terminal's background asks for. Tests build an App directly and stay plain.
        app.set_color(freehand_tui::theme::detect(None));
    }
    Ok(Interactive {
        app,
        shared: live.shared,
        session_name,
        width: live.width,
    })
}

/// `pick_session` (`cli.pick_session`): `--resume ID` by prefix, `-c` the latest here, `--resume` (no id) asks.
fn pick_session(cwd: &Path, options: &StartOptions) -> Result<Option<PathBuf>, Stop> {
    let root = paths::sessions_dir();
    let wanted = options.resume.as_deref().unwrap_or("");
    if !wanted.is_empty() {
        let matches: Vec<PathBuf> = store::list(&root)
            .unwrap_or_default()
            .into_iter()
            .map(|session| session.dir)
            .filter(|dir| {
                dir.file_name()
                    .map(|name| name.to_string_lossy().starts_with(wanted))
                    .unwrap_or(false)
            })
            .collect();
        return match matches.len() {
            1 => Ok(Some(matches[0].clone())),
            0 => {
                eprintln!("No single session matches '{wanted}'.");
                Ok(None)
            }
            _ => {
                eprintln!("'{wanted}' is ambiguous.");
                Ok(None)
            }
        };
    }
    // `cli.pick_session`: `session.for_cwd(cwd)` then `latest`/the picker. `--fork` has already been applied by the
    // caller, so this function only picks.
    let found = store::for_cwd(&root, cwd, true).map_err(|error| {
        eprintln!("the sessions could not be read: {error}");
        Stop(2)
    })?;
    if found.is_empty() {
        if options.cont || options.resume.is_some() {
            eprintln!("No earlier session in this directory; starting a new one.");
        }
        return Ok(None);
    }
    if options.cont {
        return Ok(Some(found[0].dir.clone()));
    }
    if options.resume.is_some() {
        // Upstream opens a picker here; a text list keeps the same choice without a modal interface.
        eprintln!("Resume a session (empty line starts a new one):");
        for (index, session) in found.iter().enumerate() {
            let title = if session.meta.title.is_empty() {
                &session.meta.preview
            } else {
                &session.meta.title
            };
            eprintln!("  {}) {}  {}", index + 1, session.meta.id, title);
        }
        eprint!("Which one? ");
        use std::io::Write;
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() {
            return Ok(None);
        }
        return match line.trim().parse::<usize>() {
            Ok(index) if index >= 1 && index <= found.len() => Ok(Some(found[index - 1].dir.clone())),
            _ => Ok(None),
        };
    }
    Ok(None)
}

/// `ask_trust` (`cli.ask_trust`): asked once per project, before anything is created. `None` means "backed out".
fn ask_trust(cwd: &Path) -> Result<Option<bool>, Stop> {
    use std::io::Write;
    eprintln!("Do you trust the files in this folder?");
    eprintln!("  1) Yes, I trust this folder — its AGENTS.md and project skills are loaded");
    eprintln!("  2) No — its AGENTS.md and project skills are left out");
    eprintln!("{}", project_key(cwd));
    eprintln!(
        "Either way, commands run with your permissions: Freehand has no sandbox. Use a container for code you do \
         not trust."
    );
    eprint!("Trust this folder? [1/2, empty to cancel] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line).map_err(|error| {
        eprintln!("the answer could not be read: {error}");
        Stop(2)
    })?;
    if read == 0 {
        return Ok(None);
    }
    let trusted = match line.trim() {
        "1" | "y" | "Y" | "yes" => true,
        "2" | "n" | "N" | "no" => false,
        _ => return Ok(None),
    };
    set_trust(cwd, trusted);
    Ok(Some(trusted))
}

/// `session.project_key`: the repository a folder is in, or the folder itself.
fn project_key(cwd: &Path) -> String {
    let resolved = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = freehand_core::win::command("git")
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(&resolved)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string()))
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(resolved);
    store::normalize_cwd(&root)
}

/// `session.set_trust`: recorded under the project key in `config.json`.
fn set_trust(cwd: &Path, trusted: bool) {
    let path = paths::settings_path();
    let mut settings = read_settings();
    let mut projects = settings
        .get("projects")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    projects.insert(
        project_key(cwd),
        Value::String(if trusted { "trusted" } else { "untrusted" }.to_string()),
    );
    settings.insert("projects".into(), Value::Object(projects));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = freehand_core::fsutil::write_atomic_unique(
        &path,
        store::py_dumps_indent_ascii(&Value::Object(settings)).as_bytes(),
    );
}

/// The provider a new session would name, for the prompt's image-part wording (`session.new_config`'s `name`).
fn cfg_provider(overrides: &Map<String, Value>, settings: &Map<String, Value>) -> String {
    overrides
        .get("provider")
        .and_then(Value::as_str)
        .or_else(|| settings.get("provider").and_then(Value::as_str))
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_call_becomes_the_event_the_renderer_draws() {
        let event = observed_event("model_call", &json!({"turn": 3})).expect("model_call is drawn");
        assert_eq!(event, json!({"type": "model_call", "turn": 3}));
    }

    #[test]
    fn a_tool_end_keeps_the_result_the_loop_reported() {
        let event = observed_event(
            "tool_end",
            &json!({"name": "bash", "args": {"command": "ls"}, "result": "[exit 0, 0.1s]"}),
        )
        .expect("tool_end is drawn");
        assert_eq!(event["name"], "bash");
        assert_eq!(event["result"], "[exit 0, 0.1s]");
    }

    #[test]
    fn a_retry_is_passed_through_with_its_type() {
        let event = observed_event("retry", &json!({"reason": "429", "wait_s": 1.5})).expect("retry is drawn");
        assert_eq!(event["type"], "retry");
        assert_eq!(event["wait_s"], 1.5);
    }

    #[test]
    fn kinds_the_screen_has_no_place_for_are_dropped() {
        assert!(observed_event("log", &json!({"message": "hi"})).is_none());
        assert!(observed_event("transcript_edit", &json!({"before": 1, "after": 2})).is_none());
    }

    #[test]
    fn a_reply_reads_replied_and_a_stop_reads_interrupted() {
        assert_eq!(turn_status(&RunOutcome::Done), "replied");
        assert_eq!(turn_status(&RunOutcome::Replied), "replied");
        assert_eq!(turn_status(&RunOutcome::Cancelled), "interrupted");
        assert_eq!(turn_status(&RunOutcome::Error), "error");
    }

    #[test]
    fn cost_is_empty_without_usage_and_approximate_on_a_plan() {
        assert_eq!(cost_text(0.0, false, "", 10, true), "");
        assert_eq!(cost_text(0.125, true, "", 0, true), "");
        assert_eq!(cost_text(0.125, true, "", 10, true), "$0.12");
        assert_eq!(cost_text(0.125, true, "chatgpt", 10, true), "≈$0.12 at API prices");
        assert_eq!(cost_text(0.125, true, "chatgpt", 10, false), "≈$0.12");
    }

    #[test]
    fn tokens_are_abbreviated_the_way_python_does() {
        assert_eq!(kfmt(999.0), "999");
        assert_eq!(kfmt(1234.0), "1.2K");
        assert_eq!(kfmt(1_234_567.0), "1.2M");
    }

    #[test]
    fn the_goodbye_line_says_how_to_come_back() {
        let mut shared = Shared::new(
            PathBuf::from("20261205-000000-abc123"),
            PathBuf::from("."),
            [("model".to_string(), json!("m"))].into_iter().collect(),
        );
        shared.input_tokens = 1200;
        shared.output_tokens = 40;
        shared.cost_usd = 0.5;
        let line = goodbye(&shared, "20261205-000000-abc123");
        assert!(
            line.starts_with("Session saved · 1.2K in · 40 out · $0.50 · "),
            "{line}"
        );
        assert!(
            line.ends_with("freehand -c resumes it here (or --resume 20261205-000000-abc123)"),
            "{line}"
        );
    }

    #[test]
    fn a_snapshot_row_becomes_a_file_change_or_is_dropped() {
        let change = file_change(&json!({"status": "A", "path": "a.txt", "binary": false, "added": 3, "deleted": 0}))
            .expect("a row with a path");
        assert_eq!(change.status, 'A');
        assert_eq!(change.added, Some(3));
        assert!(file_change(&json!({"status": "M", "binary": true, "added": 0})).is_none());
    }

    #[test]
    fn meta_counters_reach_the_fields_the_footer_reads() {
        let mut shared = Shared::new(
            PathBuf::from("s"),
            PathBuf::from("."),
            [("model".to_string(), json!("m"))].into_iter().collect(),
        );
        shared.apply_meta(&json!({
            "turn": 2, "model_calls": 3, "tool_calls": 1, "input_tokens": 900, "output_tokens": 40,
            "last_context_tokens": 1200, "cost_usd": 0.5, "cost_known": true,
        }));
        assert_eq!(shared.turn, 2);
        assert_eq!(shared.context_used, 1200);
        assert_eq!(shared.cost_usd, 0.5);
        assert_eq!(shared.model, "m");
    }

    #[test]
    fn the_status_payload_carries_the_twelve_documented_fields() {
        let dir = std::env::temp_dir().join(format!("fh-status-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = json!({
            "model": "gpt-6.1-sol",
            "provider": "openai-responses",
            "reasoning_effort": "high",
            "context_window": 400000
        });
        let mut shared = Shared::new(dir.clone(), dir.clone(), cfg.as_object().unwrap().clone());
        shared.context_used = 1234;
        shared.input_tokens = 11;
        shared.output_tokens = 22;
        shared.cost_usd = 0.5;
        shared.t0 = Some(wall_secs() - 2.0);
        shared.status = "idle".to_string();
        let payload = status_payload(&shared);
        let mut keys: Vec<&str> = payload.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "context_window",
                "cost_usd",
                "cwd",
                "effort",
                "elapsed_s",
                "input_tokens",
                "last_context_tokens",
                "model",
                "output_tokens",
                "provider",
                "session",
                "status"
            ]
        );
        assert_eq!(payload["session"], json!(dir.file_name().unwrap().to_string_lossy()));
        assert_eq!(payload["model"], "gpt-6.1-sol");
        assert_eq!(payload["provider"], "openai-responses");
        assert_eq!(payload["effort"], "high");
        assert_eq!(payload["last_context_tokens"], 1234);
        assert_eq!(payload["context_window"], 400000);
        assert_eq!(payload["input_tokens"], 11);
        assert_eq!(payload["output_tokens"], 22);
        assert_eq!(payload["cost_usd"], 0.5);
        assert_eq!(payload["status"], "idle");
        assert!(payload["elapsed_s"].as_f64().unwrap() >= 1.9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_are_written_with_pythons_layout() {
        // `json.dumps(indent=1)`: one key per line, one space of indent, then the newline the file writer adds. The
        // same serialiser writes `config.json`, and the acceptance tests compare those bytes.
        let text = store::py_dumps_indent_ascii(&json!({"editor_mode": "vim", "theme": "dark"}));
        let prefix = format!("{{{}{}", char::from(10), " \"editor_mode\": \"vim\",");
        assert!(text.starts_with(&prefix), "{text}");
        assert!(text.ends_with("}\n"), "{text}");
    }
}
