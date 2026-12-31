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
use freehand_core::{keys as k, py::truthy};
use freehand_tui::commands::Session as SessionView;

/// How much of a snapshot patch `/diff` prints; the page uses the same ceiling for its own view.
const DIFF_PATCH_CHARS: usize = 200_000;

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
    payload.insert("model".into(), shared.cfg.get(k::MODEL).cloned().unwrap_or(Value::Null));
    payload.insert(
        "provider".into(),
        shared.cfg.get(k::PROVIDER).cloned().unwrap_or(Value::Null),
    );
    payload.insert(
        "effort".into(),
        shared.cfg.get(k::REASONING_EFFORT).cloned().unwrap_or(Value::Null),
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
            .map(|session| (session.meta.asked, session))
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
        if let Some(workdir) = shared.cfg.get(k::WORKDIR).and_then(Value::as_str) {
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
            let model = cfg.get(k::MODEL).and_then(Value::as_str).unwrap_or("");
            let effort = cfg.get(k::REASONING_EFFORT).and_then(Value::as_str).unwrap_or("");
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

mod session_view;
mod shared;
mod turn;

pub use shared::Shared;
pub use turn::LiveTurn;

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

mod question_box;
mod wire;
pub(crate) use wire::*;
mod utils;
pub(crate) use utils::*;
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
    question_box::attach(&mut app, &live.shared);
    // `ui.Interactive.run`: the release notice comes before the first prompt, and today's check starts in the
    // background. Only this interactive entry calls it; a `-p` run never does (`updates`).
    if let Some(line) = crate::updates::notice(&settings, &paths::home(), freehand_core::PRODUCT_VERSION) {
        app.reset_and_replay(&freehand_tui::app::ScreenReset {
            notice: Some(line),
            ..Default::default()
        });
    }
    crate::updates::check_later(&settings, &paths::home());
    // `inputs.ProjectHistory(auth.home()/history, cwd)` (`ui.Interactive.open`): every TTY interface shares one history
    // file; a pipe has no input area to remember.
    if mode != freehand_tui::input::Mode::Pipe {
        app.enable_history(freehand_session::paths::history_file(), cwd.to_path_buf());
        // `style.py`: the palette the terminal's background asks for. Tests build an App directly and stay plain.
        app.set_color(freehand_tui::theme::detect(None));
        // `ui.Interactive.make_prompt` 0.2.2: `keys.answer` in the global config, F2 unless set to a usable key.
        app.set_answer_key_from_settings(&Value::Object(settings.clone()));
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

/// 交互式 `!command` 的审批策略：与模型 bash 工具、Web 终端共用同一套规则，读取
/// `$FREEHAND_HOME/extras.json`。缺省文件不装门；损坏的文件或未知模式失败关闭。
fn approval_refusal_in(home: &Path, command: &str, yolo: bool) -> Result<Option<String>, String> {
    let extras = freehand_routing::config::load(home)?;
    let approval = extras.approval;
    if approval.enabled && !freehand_core::gate::mode_is_known(&approval.mode) {
        return Err(format!(
            "extras.json has an unknown approval.mode `{}`; refusing to run commands without a known gate mode",
            approval.mode
        ));
    }
    Ok(freehand_core::gate::refusal_without_confirm(
        approval.enabled,
        &approval.mode,
        &approval.extra_patterns,
        command,
        yolo,
    ))
}

fn live_yolo() -> bool {
    std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false)
}

/// The provider a new session would name, for the prompt's image-part wording (`session.new_config`'s `name`).
fn cfg_provider(overrides: &Map<String, Value>, settings: &Map<String, Value>) -> String {
    overrides
        .get("provider")
        .and_then(Value::as_str)
        .or_else(|| settings.get(k::PROVIDER).and_then(Value::as_str))
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string()
}

#[cfg(test)]
mod tests;
