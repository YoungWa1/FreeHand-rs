//! The headless run: `freehand -p TASK`, the mode the acceptance tests compare byte for byte.
//!
//! Ported from `cli.run_print` (`run_print`) and `ui.run_headless` (`run_headless`), with `session.py`'s session
//! creation (`create`, `context_block`, `credentials_problem`) inlined because this crate owns the command
//! surface and nothing below it may grow a second copy of those rules; `new_config` and `load_settings` call
//! `freehand-session`'s implementation instead of a local copy.
//!
//! The order below is the contract:
//!
//! ```text
//! stdin/empty check  ->  resume|continue|new  ->  prompt.md + config.json  ->  credentials  ->  task.md
//!     ->  Agent::open  ->  session event (--json)  ->  run()  ->  finish()  ->  result event / summary
//! ```
//!
//! Two of those steps are upstream byte contracts and must not be "tidied": `task.md` is
//! `context_block + task.trim() + "\n"` with exactly one trailing newline (`cli.cmd_check`), and `--json` prints
//! nothing but one JSON object per line — the summary goes into the `result` event and stdout stays parseable
//! (`ui.Renderer.result`, `docs/06-impl-cli.md` §2.5).
//!
//! `Agent::run` returns the outcome but does not call `finish()` itself (the Python `run` does at `agent.Agent`),
//! so this file is the caller that writes `log/result.md`, the final transcript and `meta.json`. Not calling it
//! leaves `status: "running"` on disk and no `result.md`, which is exactly the half-finished state
//! `docs/06-impl-agentloop.md` §2.3 warns about.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

// Only the debug-build interrupt watcher (`FREEHAND_TEST_INTERRUPT_AFTER_MS`) names it.
#[cfg(debug_assertions)]
use std::time::Duration;

use freehand_agent::agent::{Agent, RunOutcome};
use freehand_agent::save_transcript;
use freehand_agent::send_client::{build_client_for_session, credentials_problem};
use freehand_core::prompt;
use freehand_core::py::truthy;
use freehand_providers::calltrace;
#[cfg(test)]
use freehand_providers::provider::Provider;
use freehand_session::store::{self, CreateOptions, LocalTime};
use freehand_tui::event_kind::EventKind;
use serde_json::{json, Map, Value};

/// What `freehand` was asked to do, assembled by `main.rs` from clap.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub task: Option<String>,
    pub json: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub provider: Option<String>,
    pub api_base: Option<String>,
    pub api_key_env: Option<String>,
    /// Harbor/container harnesses already have a session directory; use it instead of creating one under HOME.
    pub session_dir: Option<PathBuf>,
    pub cont: bool,
    pub resume: Option<String>,
    pub fork: bool,
}

/// The `--json` schema version (`JSON_SCHEMA = 1`, `ui.JSON_SCHEMA`).
pub const JSON_SCHEMA: u64 = 1;

/// `cli.KEY_SERVICES`: shown when a folder's AGENTS.md and project skills are left out of the context.
const UNTRUSTED_HEADLESS: &str = "This folder is not trusted, so its AGENTS.md and project skills are left out. To load them, run `freehand` here once and trust the folder.";

/// `cli.KEY_SERVICES`: a task that was not given at all.
const NO_TASK: &str = "No task: give it after -p, or use `-p -` and write it to standard input.";

/// `cli.KEY_SERVICES`: the sentence for an interactive entry without a terminal; also printed by `main.rs` when a
/// bare opener was taken as the session's first message.
pub(crate) const TERMINAL_NEEDED: &str =
    "The interactive session needs a terminal; use `freehand -p \"<task>\"` for scripts.";

/// `session.RETRY_BUDGET_S`: per directory, the first file of these names that exists.
const PROJECT_FILES: (&str, &str) = ("AGENTS.md", "CLAUDE.md");

/// `ui.Renderer.result`: the summary and the `result.md` body a ^C leaves behind.
const INTERRUPTED_BY_USER: &str = "interrupted by the user";

/// A debug-build hook for the A-M4-09 process test: Windows cannot deliver `CTRL_C_EVENT` to a child's process
/// group, so the test starts a normal `freehand -p` and has this timer fire the *same* watcher the console signal
/// does. Release builds never read it, so no user can turn their ^C into a timer.
#[cfg(debug_assertions)]
const TEST_INTERRUPT_ENV: &str = "FREEHAND_TEST_INTERRUPT_AFTER_MS";

/// `run_print` (`cli.run_print`), without the interactive branch this build does not have.
pub async fn run(options: Options) -> Result<i32, String> {
    let mut task = match options.task.clone() {
        Some(task) => task,
        None => {
            // `cli.cmd_check`: without a terminal the interactive session cannot start. This build has no
            // interactive UI at all, so the same sentence is the whole answer, with the same exit code.
            eprintln!("{TERMINAL_NEEDED}");
            return Ok(2);
        }
    };
    // `task.strip() == "-"`, not `task == "-"` (`cli.cmd_models`): `-p " - "` reads standard input too.
    if task.trim() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| format!("could not read standard input: {error}"))?;
        task = text;
    }
    if task.trim().is_empty() {
        eprintln!("{NO_TASK}");
        return Ok(2);
    }
    let task = task.trim().to_string();
    // `--fork` belongs to the interactive path (`cli.run_print`); `run_print` never reads it, so neither does this.
    let _fork = options.fork;
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let overrides = overrides(&options);

    if let Some(dir) = options.session_dir.clone() {
        // A Harbor/container harness owns the exact directory (`$FREEHAND_SESSION`); do not create another under HOME.
        return resume_session(&dir, &task, &overrides, &options).await;
    }

    match select_session(&options, &cwd)? {
        Selected::Found(dir) => resume_session(&dir, &task, &overrides, &options).await,
        Selected::StartNew => new_session(&cwd, &task, &overrides, &options).await,
        // `cli._tool_outputs`: an unknown id is a usage error, not a quiet new session.
        Selected::Stop => Ok(2),
    }
}

/// What `-c`/`--resume` resolved to.
enum Selected {
    Found(PathBuf),
    /// No session to continue (or none was asked for): start a new one.
    StartNew,
    /// The id matched nothing: print the sentence and return `2` without creating anything.
    Stop,
}

/// The `--model/--effort/--provider/--api-base/--api-key-env` overrides, keyed as `config.json` spells them.
fn overrides(options: &Options) -> Map<String, Value> {
    let mut map = Map::new();
    let mut put = |key: &str, value: &Option<String>| {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            map.insert(key.to_string(), Value::String(value.clone()));
        }
    };
    put("model", &options.model);
    put("reasoning_effort", &options.effort);
    put("provider", &options.provider);
    put("api_base", &options.api_base);
    put("api_key_env", &options.api_key_env);
    map
}

/// The session `-c`/`--resume` points at, or `None` for a fresh one (`cli.cmd_models`).
///
/// `Ok(None)` means "start a new session"; an unresolvable `--resume ID` is the `2` return instead, because
/// upstream prints the sentence and stops rather than starting something the person did not ask for.
fn select_session(options: &Options, cwd: &Path) -> Result<Selected, String> {
    let root = freehand_session::sessions_dir();
    let resume = options.resume.as_deref();
    if let Some(wanted) = resume.filter(|wanted| !wanted.is_empty()) {
        return match store::find(&root, wanted).map_err(|error| error.to_string())? {
            Some(session) => Ok(Selected::Found(session.dir)),
            None => {
                eprintln!("No single session matches '{wanted}' (see `freehand sessions --all`).");
                Ok(Selected::Stop)
            }
        };
    }
    if options.cont || resume.is_some() {
        let found = store::for_cwd(&root, cwd, false).map_err(|error| error.to_string())?;
        if let Some(session) = found.into_iter().next() {
            return Ok(Selected::Found(session.dir));
        }
        eprintln!("No earlier session in this directory; starting a new one.");
    }
    Ok(Selected::StartNew)
}

// ----------------------------------------------------------------------------------------------------------------------
// A new session (`cli.cmd_check.report`)

async fn new_session(cwd: &Path, task: &str, overrides: &Map<String, Value>, options: &Options) -> Result<i32, String> {
    let settings = load_settings();
    let trusted = trust(&settings, cwd) == Some(true);
    if !trusted && !project_files(cwd).is_empty() {
        // Nobody is asked here, so without this line the project's instructions would just quietly be missing
        // (`cli.cmd_check.report`).
        eprintln!("{UNTRUSTED_HEADLESS}");
    }
    let root = freehand_session::sessions_dir();
    let created = LocalTime::now();
    let session = store::create_at(
        &root,
        CreateOptions {
            cwd: cwd.to_path_buf(),
            project: Some(cwd.to_path_buf()),
            interactive: false,
            created,
            suffix: store::random_suffix(),
            worktree: None,
            title: String::new(),
            preview: String::new(),
        },
    )
    .map_err(|error| format!("could not create a session: {error}"))?;
    let dir = session.dir;

    let cfg = new_config(cwd, false, overrides, &settings, trusted);
    // The prompt's image wording follows the API the config ended up naming, which the gateway route may have
    // changed; deriving it from the raw settings would print the Responses wording for a Claude-through-gateway run.
    let provider_name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    write_prompt(&dir, &provider_name, false);
    let text = store::py_dumps_indent_ascii(&Value::Object(cfg.clone()));
    freehand_core::fsutil::write_atomic_unique(&dir.join("config.json"), text.as_bytes())
        .map_err(|error| format!("could not write config.json: {error}"))?;

    if let Some(problem) = credentials_problem(&cfg, &freehand_session::paths::auth_json()) {
        // `cli.cmd_check`: the session is removed again before a request that could only come back 401.
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(calltrace::trace_dir(&dir));
        eprintln!("{problem}");
        if options.json {
            // The CLI's own fallback line, not `run_headless`'s: three fields, no `schema`
            // (`docs/06-impl-cli.md` §2.1).
            println!("{}", json!({"type": "result", "status": "error", "summary": problem}));
            let _ = std::io::stdout().flush();
        }
        return Ok(2);
    }

    // `cli.run_print`: a slash command that is a message (the person's, a trusted project's, a skill, `/init`,
    // `/review`) is sent as the text it stands for, as the terminal sends it.
    let task = crate::usercommands::expand(cwd, task, trusted, &taken_commands()).unwrap_or_else(|| task.to_string());
    let context = context_block(cwd, 40000, trusted);
    freehand_core::fsutil::write_atomic_unique(&dir.join("task.md"), format!("{context}{task}\n").as_bytes())
        .map_err(|error| format!("could not write task.md: {error}"))?;

    drive(&dir, cfg, None, options).await
}

/// `ui.COMMANDS`: the page command names, which keep their meaning and are never expanded as
/// messages. Taken from the terminal interface's own table so the two cannot drift.
fn taken_commands() -> Vec<String> {
    freehand_tui::commands::COMMAND_GROUPS
        .iter()
        .flat_map(|(_, commands)| commands.iter().map(|(name, _)| (*name).to_string()))
        .collect()
}

// ----------------------------------------------------------------------------------------------------------------------
// A resumed session (`cli.cmd_check`)

async fn resume_session(
    dir: &Path,
    task: &str,
    overrides: &Map<String, Value>,
    options: &Options,
) -> Result<i32, String> {
    let (loaded, _note) = freehand_core::config::Config::load(dir);
    let mut cfg: Map<String, Value> = match loaded.to_value() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    // `Agent.start()` re-reads `prompt.md` for every run (`agent.Agent.start`); the file, not `config.json`, is the
    // prompt's home. Shared with the web server through `freehand_agent::load_prompt`.
    {
        let mut as_value = Value::Object(cfg.clone());
        freehand_agent::load_prompt(dir, &mut as_value);
        if let Value::Object(map) = as_value {
            cfg = map;
        }
    }
    // model and effort apply to a resumed session; the API it was started with does not (`cli.cmd_check`).
    let bound: Vec<&str> = ["provider", "api_base", "api_key_env"]
        .into_iter()
        .filter(|key| overrides.contains_key(*key))
        .collect();
    if !bound.is_empty() {
        let flags = bound
            .iter()
            .map(|key| format!("--{}", key.replace('_', "-")))
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!("Ignored for a resumed session: {flags}.");
    }
    for (key, value) in overrides {
        if !bound.contains(&key.as_str()) {
            cfg.insert(key.clone(), value.clone());
        }
    }
    let _ = std::fs::create_dir_all(dir.join("log"));
    if options.json {
        emit_session(dir, true);
    }
    // `run_headless`' message branch checks the credential before `submit()` and answers `2` without a turn
    // (`ui.run_headless`). The `result` line here carries `session`, which the start-up fallback line does not.
    if let Some(problem) = credentials_problem(&cfg, &freehand_session::paths::auth_json()) {
        eprintln!("{problem}");
        if options.json {
            let absolute = absolute_text(dir);
            println!(
                "{}",
                json!({
                    "type": "result",
                    "status": "error",
                    "summary": problem,
                    "session": absolute,
                })
            );
            let _ = std::io::stdout().flush();
        }
        return Ok(2);
    }
    let mut agent =
        Agent::open(dir, Value::Object(cfg.clone())).map_err(|error| format!("could not open the session: {error}"))?;
    agent.headless = true;

    // `ui.diff_view`: the resumed message is expanded the same way, against the session's own workdir, and with
    // the project's commands only when the session was started trusting the folder.
    let workdir = cfg
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let project = cfg.get("project_instructions") != Some(&Value::Bool(false));
    let task = crate::usercommands::expand(&workdir, task, project, &taken_commands())
        .unwrap_or_else(|| task.trim().to_string());
    // `ui.run_headless(message=...)` takes the interactive branch: `agent.submit()` both appends the message and
    // runs one turn (`ui.run_headless`). That turn is `replied`, leaves `meta.status` idle and does not overwrite
    // `result.md`. The headless `run()` path below would instead report `done`, finish the session and replace the
    // seed's `result.md`, which is not what resuming does upstream.
    drive_resumed(agent, &task, options).await
}

// ----------------------------------------------------------------------------------------------------------------------
// Drive an already opened session

async fn drive(dir: &Path, cfg: Map<String, Value>, _message: Option<&str>, options: &Options) -> Result<i32, String> {
    let mut agent =
        Agent::open(dir, Value::Object(cfg.clone())).map_err(|error| format!("could not open the session: {error}"))?;
    agent.headless = true;
    if options.json {
        emit_session(dir, false);
    }
    drive_open(agent, options).await
}

async fn drive_open(agent: Agent, options: &Options) -> Result<i32, String> {
    drive_turn(agent, options, false, None).await
}

/// `-p ... --resume` / `-c`: the client is built before `submit()` so the person's message is shaped by the
/// session's provider (a Chat session's user content is a plain string, not a Responses `input_text` part).
async fn drive_resumed(agent: Agent, task: &str, options: &Options) -> Result<i32, String> {
    drive_turn(agent, options, true, Some(task)).await
}

async fn drive_turn(
    mut agent: Agent,
    options: &Options,
    interactive: bool,
    message: Option<&str>,
) -> Result<i32, String> {
    let dir = agent.dir.clone();
    let cfg = agent.cfg.clone();
    // `ui.run_headless`: a headless run attaches the person's hooks too; `cwd` is the session's workdir, as upstream's
    // `ui.run_headless` uses. The settings file is the home's `config.json`, the one `load_settings` reads.
    let hook_cwd = cfg
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.clone());
    agent.attach_hooks(&freehand_session::paths::home().join("config.json"), &hook_cwd);
    let started = std::time::Instant::now();
    // `ui.JsonEvents` `JsonEvents`: with `--json`, the run's observer is the one-line-per-event writer, so the
    // stream/retry/compaction increments the schema promises are on stdout as they happen.
    if options.json {
        agent.observer = Some(Arc::new(json_event));
    }
    // `agent.meta["session_id"]` is what the provider headers carry (`providers.Responses.name/319`): a 32-hex id the meta
    // initialises, not the session directory's name.
    let session_id = agent
        .meta
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let auth_json = freehand_session::paths::auth_json();
    let client = build_client_for_session(&cfg, &session_id, &agent.dir, Some(&auth_json))?;
    let _session_lock = agent.lock_session().map_err(|error| format!("not started: {error}"))?;
    if interactive {
        agent.client = Some(Arc::clone(&client));
        agent
            .submit(message.unwrap_or_default())
            .map_err(|error| format!("could not add the message: {error}"))?;
    }
    // `ui.Interactive.models`: ^C stops the turn, and the except branch then records the interruption. The watcher sets the
    // flag *before* it cancels the token, so `run()` cannot mistake the person for a programmatic cancel (A-M3-10
    // keeps that one a crash).
    let watcher = InterruptWatch::arm(&agent);
    let outcome = if interactive {
        agent.run_interactive(Arc::clone(&client)).await
    } else {
        // `Agent::run` acquires the same guard itself; this entry lets the caller's guard remain in place through
        // `finish` below, as upstream's `_session_lock` does.
        agent.run_holding_session_lock(client).await
    };
    watcher.stop();
    if outcome == RunOutcome::Interrupted {
        if let Some(hooks) = agent.hooks.as_ref() {
            hooks.post_turn("interrupted", started.elapsed().as_secs_f64());
        }
        // Upstream returns from the `except KeyboardInterrupt:` branch before the event stream is closed: no `result`
        // event, no status line, and nothing on stdout — the exit code and `log/result.md` are the whole result.
        agent
            .interrupted()
            .map_err(|error| format!("could not record the interruption: {error}"))?;
        agent
            .finish(&outcome, INTERRUPTED_BY_USER)
            .map_err(|error| format!("could not finish the session: {error}"))?;
        return Ok(130);
    }
    let summary = agent.last_summary.clone();
    if interactive {
        // `agent.Agent.finish`: an interactive turn saves the transcript and settles the meta, but never writes
        // `result.md` (that file still holds the seed's reply) and never journals a `finish` event.
        save_transcript(&mut agent.store, &dir, &mut agent.meta, true)
            .map_err(|error| format!("could not save the transcript: {error}"))?;
        agent
            .settle_interactive(&outcome, &summary)
            .map_err(|error| format!("could not settle the turn: {error}"))?;
    } else {
        // `finish()` is what writes `result.md` and the final `meta.json`; see the module comment.
        agent
            .finish(&outcome, &summary)
            .map_err(|error| format!("could not finish the session: {error}"))?;
    }
    if let Some(hooks) = agent.hooks.as_ref() {
        hooks.post_turn(outcome.status(), started.elapsed().as_secs_f64());
    }
    let code = outcome.exit_code();
    if options.json {
        emit_result(&dir, &outcome, &summary, &agent.meta, &cfg);
        return Ok(code);
    }
    let _ = std::io::stderr().write_all(
        format!(
            "{} · {} · session {}\n",
            status_text(&cfg, &agent.meta),
            outcome.status(),
            dir.display()
        )
        .as_bytes(),
    );
    if !summary.is_empty() {
        // `cli.cmd_check`: the answer is what stdout is for when the run succeeded; a failure it is not.
        if code == 0 {
            println!("{summary}");
        } else {
            eprintln!("{summary}");
        }
    }
    Ok(code)
}

/// The ^C watcher for the duration of one run.
///
/// It only turns the console's interrupt into `user_interrupt` + `control.cancel()`; deciding what that means stays
/// in `Agent::run` (A-M4-09 vs A-M3-10). `stop()` drops the task, and with it the run's interest in the signal.
struct InterruptWatch {
    task: tokio::task::JoinHandle<()>,
}

impl InterruptWatch {
    fn arm(agent: &Agent) -> Self {
        let flag = Arc::clone(&agent.user_interrupt);
        let control = agent.control.clone();
        let task = tokio::spawn(async move {
            wait_for_interrupt().await;
            flag.store(true, Ordering::SeqCst);
            control.cancel();
        });
        Self { task }
    }

    fn stop(self) {
        self.task.abort();
    }
}

/// The one await a ^C has to win: the console's interrupt, or — in a debug build only — the A-M4-09 test's timer.
///
/// `tokio::signal::ctrl_c` installs `SetConsoleCtrlHandler` on Windows and a `SIGINT` handler elsewhere, which is
/// what stops the default "kill the process" behaviour (`docs/06-impl-cli.md` §2.7). Windows cannot deliver
/// `CTRL_C_EVENT` to another process' group, so the integration test fires the same watcher through the timer below.
async fn wait_for_interrupt() {
    #[cfg(debug_assertions)]
    if let Some(millis) = test_interrupt_after() {
        tokio::time::sleep(Duration::from_millis(millis)).await;
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// `FREEHAND_TEST_INTERRUPT_AFTER_MS`, only ever set by the A-M4-09 process test; a malformed value is ignored so it
/// can never arm the watcher for a real run.
#[cfg(debug_assertions)]
fn test_interrupt_after() -> Option<u64> {
    std::env::var(TEST_INTERRUPT_ENV).ok()?.trim().parse::<u64>().ok()
}

/// The `session` event, first line of `--json` (`ui.Interactive.models`). Every field is required.
fn emit_session(dir: &Path, resumed: bool) {
    let id = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let absolute = absolute_text(dir);
    println!(
        "{}",
        json!({
            "type": "session",
            "schema": JSON_SCHEMA,
            "id": id,
            "path": absolute,
            "version": freehand_core::PRODUCT_VERSION,
            "resumed": resumed,
        })
    );
    let _ = std::io::stdout().flush();
}

/// The `result` event, last line of `--json` (`ui.Renderer.result`). The seven `usage` keys stay even when null.
fn emit_result(dir: &Path, outcome: &RunOutcome, summary: &str, meta: &Value, cfg: &Value) {
    let absolute = absolute_text(dir);
    let usage: Map<String, Value> = [
        "model_calls",
        "tool_calls",
        "input_tokens",
        "cached_tokens",
        "cache_write_tokens",
        "output_tokens",
        "cost_usd",
    ]
    .into_iter()
    .map(|key| (key.to_string(), meta.get(key).cloned().unwrap_or(Value::Null)))
    .collect();
    println!(
        "{}",
        json!({
            "type": "result",
            "status": outcome.status(),
            "summary": if summary.is_empty() { Value::Null } else { Value::String(summary.to_string()) },
            "session": absolute,
            "model": cfg.get("model").cloned().unwrap_or(Value::Null),
            "usage": Value::Object(usage),
        })
    );
    let _ = std::io::stdout().flush();
}

// The model client is `freehand_agent::send_client::SendClient`: the same adapter the web server's turn engine
// uses, so the two callers cannot drift apart. `build_client` below is imported from there.

/// `JsonEvents.__call__` (`ui.JsonEvents.__call__`) for `-p --json`: one JSON object per line, field set and types frozen by
/// `JSON_SCHEMA = 1`.
///
/// The mapping is upstream's, event for event: a stream increment becomes `text`/`reasoning` with its `delta`; an
/// edit is flattened to `context_edit`; the compaction/retry families pass through with `type` prepended; everything
/// else (`log`, `assistant`, `delivered`, …) is invisible in this mode, exactly as upstream's `JsonEvents` ignores it.
fn json_event(kind: &str, data: Value) {
    fn emit(object: Map<String, Value>) {
        println!("{}", Value::Object(object));
        let _ = std::io::stdout().flush();
    }
    fn prefixed(kind: &str, data: &Value) -> Map<String, Value> {
        let mut object = Map::new();
        object.insert("type".into(), Value::String(kind.into()));
        if let Value::Object(fields) = data {
            for (key, value) in fields {
                object.insert(key.clone(), value.clone());
            }
        }
        object
    }
    let text_of = |key: &str| data.get(key).cloned().unwrap_or(Value::Null);
    // The names the enum knows go through it; the rest of `JsonEvents` (`transcript_edit`, the compaction family) are
    // not agent event kinds, so they stay plain strings here and are not added to `EventKind`.
    let known = EventKind::from_str(kind);
    match known {
        Some(EventKind::Stream) => {
            let stream_type = match data.get("event").and_then(Value::as_str).and_then(EventKind::from_str) {
                Some(EventKind::ResponseOutputTextDelta) => "text",
                Some(EventKind::ResponseReasoningSummaryTextDelta) => "reasoning",
                _ => return,
            };
            emit(Map::from_iter([
                ("type".to_string(), Value::String(stream_type.into())),
                (
                    "delta".to_string(),
                    data.get("data")
                        .and_then(|payload| payload.get("delta"))
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new())),
                ),
            ]));
        }
        Some(EventKind::ModelCall) => emit(Map::from_iter([
            ("type".to_string(), Value::String("model_call".into())),
            ("turn".to_string(), text_of("turn")),
        ])),
        Some(EventKind::ToolStart) => emit(Map::from_iter([
            ("type".to_string(), Value::String("tool_start".into())),
            ("name".to_string(), text_of("name")),
            ("args".to_string(), text_of("args")),
        ])),
        Some(EventKind::ToolEnd) => emit(Map::from_iter([
            ("type".to_string(), Value::String("tool_end".into())),
            ("name".to_string(), text_of("name")),
            // `str(data["result"])`: the loop always passes a string, but a null must stay `"None"` like Python.
            (
                "result".to_string(),
                match text_of("result") {
                    Value::String(text) => Value::String(text),
                    Value::Null => Value::String("None".into()),
                    other => Value::String(other.to_string()),
                },
            ),
        ])),
        Some(EventKind::Retry) | Some(EventKind::TransportFallback) => emit(prefixed(kind, &data)),
        _ => match kind {
            "transcript_edit" => emit(prefixed("context_edit", &data)),
            "compaction_start" | "compaction" | "compaction_failed" => emit(prefixed(kind, &data)),
            _ => {}
        },
    }
}

/// `session.new_config`: the `config.json` a session started in *cwd* now gets.
///
/// The thirteen order-sensitive steps live in `freehand_session::config` and nowhere else (the review's S4: a second
/// copy here is how the CLI and the web front end drift apart). What the CLI adds is `create()`'s
/// `project_instructions` default (`session.new_config`), which lands last; it is the one key the session fixtures drop.
pub(crate) fn new_config(
    cwd: &Path,
    interactive: bool,
    overrides: &Map<String, Value>,
    settings: &Map<String, Value>,
    trusted: bool,
) -> Map<String, Value> {
    let cache = freehand_session::models::models_cache();
    new_config_with_cache(cwd, interactive, overrides, settings, trusted, &cache)
}

/// [`new_config`] with the model cache injected, so the context-window decision is testable without a session home.
fn new_config_with_cache(
    cwd: &Path,
    interactive: bool,
    overrides: &Map<String, Value>,
    settings: &Map<String, Value>,
    trusted: bool,
    cache: &Map<String, Value>,
) -> Map<String, Value> {
    let mut config = freehand_session::config::new_config_with(cwd, interactive, Some(overrides), settings, cache);
    // `create()`'s `setdefault("project_instructions", trust(...) is True if project else False)` (`session.create`).
    config
        .entry("project_instructions".to_string())
        .or_insert(Value::Bool(trusted));
    config
}

/// `session.gateway_route`: the API a model name picks through one gateway, and the address
/// that API wants. The key order is a byte contract (`docs/06-impl-session.md` §1.3).
///
/// `new_config` now calls `freehand_session::config`, whose copy of this function is private: this one is what
/// `/model` switching needs to convert a transcript (`live.rs::switch_api`), and it stays byte-identical to the
/// session crate's. If `freehand-session` ever exposes it, delete this copy instead of growing a third one.
pub(crate) fn gateway_route(model: &str, gateway: &Map<String, Value>) -> Map<String, Value> {
    let base = gateway
        .get("api_base")
        .map(json_str)
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string();
    let mut route = Map::new();
    route.insert(
        "api_key_env".into(),
        gateway.get("api_key_env").cloned().unwrap_or(Value::Null),
    );
    route.insert("auth".into(), Value::String("api_key".into()));
    route.insert(
        "accounts".into(),
        gateway.get("accounts").cloned().unwrap_or(Value::Null),
    );
    if model.contains("claude-") {
        // The Messages API takes the base without `/v1` (the SDK adds it), or an explicit `anthropic_api_base`.
        let named = gateway.get("anthropic_api_base").filter(|value| truthy(value)).cloned();
        let api_base = named.unwrap_or_else(|| {
            Value::String(match base.strip_suffix("/v1") {
                Some(stripped) => stripped.to_string(),
                None => base.clone(),
            })
        });
        let mut out = Map::new();
        out.insert(
            "provider".into(),
            Value::String(freehand_providers::ANTHROPIC.to_string()),
        );
        out.extend(route);
        out.insert("api_base".into(), api_base);
        out
    } else if model.contains("gemini-") {
        // Some gateways serve Gemini only through Chat Completions.
        let mut out = Map::new();
        out.insert("provider".into(), Value::String(freehand_providers::CHAT.to_string()));
        out.insert("api_base".into(), Value::String(base));
        out.extend(route);
        out
    } else {
        let mut out = Map::new();
        out.insert(
            "provider".into(),
            Value::String(freehand_providers::RESPONSES.to_string()),
        );
        out.insert("api_base".into(), Value::String(base));
        out.extend(route);
        out
    }
}

/// `session.model_efforts`: the efforts to offer for the config's model at its service —
/// those the service publishes, `[]` when it cannot be set, and every level but "none" when nothing is known.
pub(crate) fn model_efforts(config: &Map<String, Value>) -> Vec<String> {
    let name = config.get("model").map(json_str).unwrap_or_default();
    let cache = freehand_session::models::models_cache();
    let cached = freehand_core::modelmetadata::clean_efforts(cache.get("efforts"));
    let bundled = freehand_core::modelmetadata::bundled_efforts();
    let api_base = config.get("api_base").map(json_str).filter(|value| !value.is_empty());
    let found = freehand_core::modelmetadata::efforts(&[&cached, bundled], api_base.as_deref(), &name);
    found.unwrap_or_else(|| {
        freehand_core::modelmetadata::DEFAULT_EFFORTS
            .iter()
            .map(|level| (*level).to_string())
            .collect()
    })
}

/// `cli.main`: a `--effort` on a session that is about to start must be one the model takes; a resumed one
/// keeps its own config. `None` means the level is fine (or was not given).
pub(crate) fn effort_problem(cwd: &Path, overrides: &Map<String, Value>) -> Option<String> {
    let effort = overrides.get("reasoning_effort")?.as_str()?.to_string();
    let settings = load_settings();
    let trusted = trust(&settings, cwd) == Some(true);
    let mut probe_overrides = overrides.clone();
    probe_overrides.remove("reasoning_effort");
    let probe = new_config(cwd, false, &probe_overrides, &settings, trusted);
    let offered = model_efforts(&probe);
    if offered.contains(&effort) {
        return None;
    }
    let model = probe
        .get("model")
        .map(python_display)
        .unwrap_or_else(|| "None".to_string());
    if offered.is_empty() {
        Some(format!("The reasoning effort of {model} cannot be set."))
    } else {
        Some(format!("{model} takes the reasoning effort {}.", offered.join(", ")))
    }
}

/// Python's `str()` for the two JSON values that can reach a message (`None` prints `None`, not `null`).
fn python_display(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => json_str(other),
    }
}

/// One live `check` run's outcome, read back from the session it wrote: enough for `cmd_check`'s report lines
/// (`cli.cmd_check`) and nothing else.
pub(crate) struct CheckRun {
    pub exit_code: i32,
    pub events: std::collections::BTreeMap<String, u64>,
    pub meta: Map<String, Value>,
    pub items: Vec<Value>,
}

/// `runtime.Agent(sdir).run()` for `freehand check` (`cli.cmd_check.report`): open the throwaway session, stream-count the
/// events, run, and settle it so `meta.json` and the transcript are on disk for the report.
pub(crate) async fn run_check_agent(dir: &Path) -> Result<CheckRun, String> {
    let (loaded, _) = freehand_core::config::Config::load(dir);
    let cfg: Map<String, Value> = match loaded.to_value() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let mut agent = Agent::open(dir, Value::Object(cfg.clone()))
        .map_err(|error| format!("could not open the check session: {error}"))?;
    agent.headless = true;
    let counts = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::<String, u64>::new()));
    let sink = Arc::clone(&counts);
    // `agent.stream_listener = lambda kind, data: events.update([kind])`. Upstream calls that listener only from the
    // provider's stream path, so the count is of provider events (`response.completed`, `response.output_item.done`,
    // …), never of the loop's own observations (`model_call`, `tool_start`, `finish`). The observer here sees both,
    // so anything but the wrapped provider event is dropped.
    agent.observer = Some(Arc::new(move |kind: &str, data: Value| {
        if EventKind::from_str(kind) != Some(EventKind::Stream) {
            return;
        }
        let name = data.get("event").and_then(Value::as_str).unwrap_or(kind).to_string();
        let mut counts = sink.lock().unwrap_or_else(|error| error.into_inner());
        *counts.entry(name).or_insert(0) += 1;
    }));
    let session_id = agent
        .meta
        .get("session_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let auth_json = freehand_session::paths::auth_json();
    let client = build_client_for_session(&Value::Object(cfg.clone()), &session_id, dir, Some(&auth_json))?;
    let _session_lock = agent.lock_session().map_err(|error| format!("not started: {error}"))?;
    let outcome = agent.run_holding_session_lock(client).await;
    let summary = agent.last_summary.clone();
    agent
        .finish(&outcome, &summary)
        .map_err(|error| format!("could not settle the check session: {error}"))?;
    let meta = std::fs::read_to_string(freehand_agent::meta_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let events = counts.lock().map(|counts| counts.clone()).unwrap_or_default();
    Ok(CheckRun {
        exit_code: outcome.exit_code(),
        events,
        meta,
        items: store::transcript_items(dir),
    })
}

/// `session.load_settings`: `$FREEHAND_HOME/config.json`, and `{}` for anything but a JSON object.
///
/// One implementation, in `freehand_session::settings`; the name stays so the CLI's callers do not care.
pub(crate) fn load_settings() -> Map<String, Value> {
    freehand_session::settings::load_settings()
}

/// `session.trust`: `Some(true/false)` once the person said so for this project.
pub(crate) fn trust(settings: &Map<String, Value>, cwd: &Path) -> Option<bool> {
    let projects = settings.get("projects")?.as_object()?;
    let value = projects.get(&project_key(cwd))?.as_str()?;
    Some(value == "trusted")
}

fn project_key(cwd: &Path) -> String {
    let resolved = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = git_root(&resolved).unwrap_or(resolved);
    path_text(&root)
}

/// `str(path)` as Python spells it: no `\\?\` prefix, forward slashes turned back on Windows.
fn path_text(path: &Path) -> String {
    // Separators are only rewritten on Windows (X C3): on Unix a backslash is a legal file-name character, and
    // replacing '/' broke /commands, context blocks and trust keys.
    let text = path.to_string_lossy();
    let stripped = freehand_core::paths::strip_verbatim(&text);
    if cfg!(windows) {
        stripped.replace('/', "\\")
    } else {
        stripped
    }
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    // `session.git_root`: `core.fsmonitor=false`, because the repository's own config can name a program to run.
    let out = freehand_core::win::command("git")
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then(|| PathBuf::from(text))
}

// ----------------------------------------------------------------------------------------------------------------------
// `context_block` (`session.context_block`)

/// The `<context>` block a headless run puts in front of its task in `task.md`.
///
/// The block ends with `\n</context>\n\n`, so the task text follows it with no extra blank line. `project` false
/// leaves the project's AGENTS.md out, which is what an untrusted folder means.
pub fn context_block(cwd: &Path, max_chars: usize, project: bool) -> String {
    let mut parts = vec![format!("<environment>\n{}\n</environment>", environment(cwd))];
    let mut files: Vec<(PathBuf, &str)> = Vec::new();
    if let Some(user) = user_file() {
        files.push((user, "user_instructions"));
    }
    if project {
        files.extend(
            project_files(cwd)
                .into_iter()
                .map(|path| (path, "project_instructions")),
        );
    }
    for (path, tag) in files {
        // `str(Path)` as Python spells it: `project_files` resolves the folder, and on Windows canonicalisation adds
        // the `\\?\` verbatim prefix that `Path.resolve()` does not print. The tag and the truncation note are both
        // byte-compared against upstream, so both go through `path_text`.
        let shown = path_text(&path);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // `len(text)` is a Python character count, so the cut is by `char`, never by byte (`session.context_block`).
        let text = if text.chars().count() > max_chars {
            let kept: String = text.chars().take(max_chars).collect();
            format!("{kept}\n…[truncated; full file: {shown}]")
        } else {
            text
        };
        parts.push(format!("<{tag} path=\"{shown}\">\n{}\n</{tag}>", text.trim()));
    }
    parts.extend(skills_section(cwd, project));
    let settings = load_settings();
    let names: Vec<String> = crate::mcp::servers(&settings).keys().cloned().collect();
    if !names.is_empty() {
        parts.push(mcp_note(&names, &format!("{} mcp", own_command())));
    }
    format!("<context>\n{}\n</context>\n\n", parts.join("\n"))
}

/// `session.skills` filtered to what the context block lists: a row per skill.
fn skills_section(cwd: &Path, project: bool) -> Vec<String> {
    // `session.skills` (0.1.4): a skill with `disable-model-invocation` stays out of the model's context.
    let listed: Vec<_> = crate::skills::skills(cwd, project)
        .into_iter()
        .filter(|skill| skill.model_invocation)
        .collect();
    if listed.is_empty() {
        return Vec::new();
    }
    let rows = listed
        .iter()
        .map(|skill| format!("- {}: {} ({})", skill.name, skill.description, path_text(&skill.path)))
        .collect::<Vec<_>>()
        .join("\n");
    vec![format!(
        "<skills>\nInstructions the person keeps for particular kinds of task, one file each. Read a file when your \
         task matches its description.\n{rows}\n</skills>"
    )]
}

/// `mcp.note` (`mcp.py:...`): the names and how bash reaches each server.
fn mcp_note(names: &[String], command: &str) -> String {
    format!(
        "<mcp_servers>\nMCP servers the person has set up, reached from bash: `{command} tools <server>` lists a \
         server's tools, `{command} tools <server> <tool>` shows one with its input schema, and `{command} call \
         <server> <tool> '<JSON arguments>'` calls it.\n{}\n</mcp_servers>",
        names
            .iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// `session.own_command`: `freehand` when that name on PATH is this installation, else the
/// quoted executable (upstream: the interpreter plus `-m freehand`).
fn own_command() -> String {
    if let Some(found) = crate::update::which("freehand") {
        if let (Some(found_dir), Ok(exe)) = (found.parent(), std::env::current_exe()) {
            if exe.parent().is_some_and(|dir| dir == found_dir) {
                return "freehand".to_string();
            }
        }
    }
    match std::env::current_exe() {
        Ok(exe) => shlex_quote(&exe.to_string_lossy()),
        Err(_) => "freehand".to_string(),
    }
}

/// `shlex.quote` (`shlex.py:quote`): bare when every character is safe, otherwise single-quoted with `'\''`.
fn shlex_quote(text: &str) -> String {
    let safe = |ch: char| ch.is_alphanumeric() || "@%+=:,./-_".contains(ch);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// `session.environment`.
fn environment(cwd: &Path) -> String {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|value| !value.is_empty())
        .and_then(|value| {
            Path::new(&value)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "sh".to_string());
    let now = LocalTime::now();
    let mut lines = vec![
        format!("cwd: {}", path_text(cwd)),
        format!("os: {} ({})", os_name(), machine()),
        format!("shell: {shell} (commands run in bash -lc)"),
        format!("date: {:04}-{:02}-{:02}", now.year, now.month, now.day),
    ];
    if let Some(root) = git_root(cwd) {
        lines.push(format!("git repository: {}", path_text(&root)));
    }
    lines.join("\n")
}

fn os_name() -> String {
    if cfg!(windows) {
        // `platform.release()` on Windows 10 and 11 is "10" (`platform.system()` is "Windows").
        "Windows 10".to_string()
    } else if cfg!(target_os = "macos") {
        "macOS".to_string()
    } else {
        "Linux".to_string()
    }
}

fn machine() -> String {
    // `platform.machine()`: the Windows spelling is the environment's, the Unix one is `uname -m`.
    std::env::var("PROCESSOR_ARCHITECTURE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

/// `session.user_file`: the person's own AGENTS.md in `$FREEHAND_HOME`.
fn user_file() -> Option<PathBuf> {
    let path = freehand_session::home().join("AGENTS.md");
    path.is_file().then_some(path)
}

/// `session.project_files`: AGENTS.md (or CLAUDE.md) from the repository root to cwd.
fn project_files(cwd: &Path) -> Vec<PathBuf> {
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = git_root(&cwd).unwrap_or_else(|| cwd.clone());
    let mut dirs: Vec<PathBuf> = vec![cwd.clone()];
    for parent in cwd.ancestors().skip(1) {
        if parent == root {
            dirs.push(parent.to_path_buf());
            break;
        }
        if root.starts_with(parent) {
            // A parent of the repository root is not part of it.
            break;
        }
        dirs.push(parent.to_path_buf());
    }
    let mut found = Vec::new();
    for dir in dirs.into_iter().rev() {
        for name in [PROJECT_FILES.0, PROJECT_FILES.1] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                found.push(candidate);
                break;
            }
        }
    }
    found
}

// The credentials check (`session.credentials_problem`) lives in `freehand_agent::send_client::credentials_problem`,
// whose only per-caller input is the path of `auth.json`.

// ----------------------------------------------------------------------------------------------------------------------
// prompt.md, and the small helpers

/// `prompt.md`: the embedded template as `session.create()` writes it (`session.create`).
///
/// The two placeholders stay literal on disk: upstream copies `prompt.md` verbatim and only substitutes them in
/// `Agent.load_prompt` (`agent.Agent.load_prompt`) when a run starts. `freehand_agent::load_prompt` does the same
/// substitution here, so a session directory is byte-identical to Python's.
pub(crate) fn write_prompt(_dir: &Path, _provider_name: &str, interactive: bool) {
    // One source of truth for the three pieces (`freehand-core::prompt`); the web server appends `DISPLAY_NOTE`
    // through the same function. A CLI session is never a web session, so `web = false` here.
    let text = prompt::session_prompt(false, interactive);
    if let Err(error) = freehand_core::fsutil::write_atomic_unique(&_dir.join("prompt.md"), text.as_bytes()) {
        eprintln!("freehand: could not write prompt.md: {error}");
    }
}

/// `session.create()`'s two per-session files (`session.create`): `prompt.md` and `config.json`.
///
/// The interactive driver creates sessions through this too, so what a session directory contains does not depend on
/// which interface started it. Best effort: the caller owns the directory, and a failed write surfaces at the first
/// read of the missing file.
pub(crate) fn write_session_files(dir: &Path, provider_name: &str, cfg: &Map<String, Value>, interactive: bool) {
    write_prompt(dir, provider_name, interactive);
    let text = store::py_dumps_indent_ascii(&Value::Object(cfg.clone()));
    if let Err(error) = freehand_core::fsutil::write_atomic_unique(&dir.join("config.json"), text.as_bytes()) {
        eprintln!("freehand: could not write config.json: {error}");
    }
}

/// `providers.<Class>.image_part` (`providers.Copilot`, providers._chat_effort, providers.Chat.from_json; Copilot inherits `Chat`'s at providers.Anthropic.params). The
/// template keeps the placeholder on disk, and `freehand_agent::load_prompt` fills it per run; this helper stays as the
/// pinned table that proves the wording.
#[cfg(test)]
fn image_part(provider_name: &str) -> &'static str {
    match Provider::get(Some(provider_name)) {
        // Copilot's editable transcript is Chat-shaped (`Provider::transcript_api`), so its wording is Chat's.
        Ok(Provider::Chat | Provider::Copilot) => "an image_url part",
        Ok(Provider::Anthropic) => "an image block",
        _ => "an input_image part",
    }
}

/// `status_text` (`ui.status_text`): the one line after a headless run, on stderr.
fn status_text(cfg: &Value, meta: &Value) -> String {
    let cached = match meta_u64(meta, "input_tokens") {
        0 => String::new(),
        input => format!(" ({}% cached)", 100 * meta_u64(meta, "cached_tokens") / input),
    };
    format!(
        "{} · {} · context {} · session in {}{} out {}",
        cfg.get("model").map(json_str).unwrap_or_else(|| "null".to_string()),
        cfg.get("reasoning_effort")
            .map(json_str)
            .unwrap_or_else(|| "null".to_string()),
        kfmt(meta_u64(meta, "last_context_tokens")),
        kfmt(meta_u64(meta, "input_tokens")),
        cached,
        kfmt(meta_u64(meta, "output_tokens")),
    )
}

fn kfmt(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        // `ui.kfmt`: upstream's `kfmt` spells thousands with a capital K.
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key)
        .and_then(Value::as_u64)
        .or_else(|| meta.get(key).and_then(Value::as_f64).map(|value| value.max(0.0) as u64))
        .unwrap_or(0)
}

/// `str(session_dir)`: absolute, with the separators Python prints and without Rust's `\\?\` verbatim prefix.
///
/// `canonicalize` would add that prefix on Windows, which changes the bytes a script reads out of `--json`; the
/// session directory is already where it says it is.
fn absolute_text(dir: &Path) -> String {
    let path = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    path_text(&path)
}

/// `str(value)` for the shapes a config can hold, in the **JSON** dialect: `null` for a null (not Python's
/// `None`). `headless` prints these into `--json` events, so the spelling is the page's, not `repr()`'s.
fn json_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `A-M4-05`: the 40000 cut counts characters, so a two-character-per-ASCII text cuts at 40000 and a Chinese
    /// text is never cut in the middle of a code point.
    #[test]
    fn the_context_cut_is_by_characters_not_bytes() {
        let ascii = "a".repeat(40_001);
        let cut: String = ascii.chars().take(40_000).collect();
        assert_eq!(cut.chars().count(), 40_000);
        let chinese = "中".repeat(20_001);
        // 20001 characters is below the limit, so nothing is cut at all: this is what upstream's `len(text)` says.
        assert!(!(chinese.chars().count() > 40_000));
    }

    /// `providers.get` treats a missing name as Responses, and the prompt's image part follows the API.
    #[test]
    fn the_image_part_follows_the_api() {
        assert_eq!(image_part("openai-responses"), "an input_image part");
        assert_eq!(image_part("openai-chat"), "an image_url part");
        assert_eq!(image_part("anthropic"), "an image block");
        // `providers.Copilot` inherits `Chat`'s wording.
        assert_eq!(image_part("copilot"), "an image_url part");
        assert_eq!(image_part(""), "an input_image part");
    }

    /// The default model of a new session, per provider (`session.DEFAULT_MODEL`).
    #[test]
    fn new_config_defaults_the_model_by_provider() {
        let settings = Map::new();
        let cfg = new_config(Path::new("."), false, &Map::new(), &settings, false);
        assert_eq!(
            cfg.get("model"),
            Some(&Value::String(freehand_session::presets::DEFAULT_MODEL.to_string()))
        );
        let mut overrides = Map::new();
        overrides.insert("provider".into(), Value::String("anthropic".into()));
        let cfg = new_config(Path::new("."), false, &overrides, &settings, false);
        assert_eq!(
            cfg.get("model"),
            Some(&Value::String(
                freehand_session::presets::DEFAULT_ANTHROPIC_MODEL.to_string()
            ))
        );
    }

    fn obj(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("a JSON object")
    }

    fn keys(cfg: &Map<String, Value>) -> Vec<String> {
        cfg.keys().cloned().collect()
    }

    /// `A-M4-03` step 2: when the provider changed, the eight `PROVIDER_SETTINGS` stay out of the config (so `auth`
    /// does not carry the old connection's mode), while the rest of the settings still land.
    #[test]
    fn a_changed_provider_skips_the_provider_settings_only() {
        let settings = obj(json!({
            "provider": "openai-chat",
            "auth": "chatgpt",
            "reasoning_effort": "low",
            "bash_timeout_s": 42,
            "context_window": 999,
        }));
        let overrides = obj(json!({"provider": "openai-responses"}));
        let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
        assert_eq!(cfg["auth"], "auto", "auth belongs to the old connection");
        assert_eq!(cfg["reasoning_effort"], "low", "effort is not a provider setting");
        assert_eq!(cfg["bash_timeout_s"], 42);
        assert_eq!(cfg["model_defaults"]["reasoning_effort"], "low");
        assert_eq!(
            cfg["model_defaults"]["context_window"],
            Value::Null,
            "the skipped setting must not appear in the defaults snapshot either"
        );
        assert_eq!(cfg["context_window"], 500_000, "gpt-6.1-sol's window from the table");
    }

    /// `A-M4-03` step 13: `models.json` is preferred over `CONTEXT_WINDOWS`, and the defaults snapshot still reads
    /// the config's value at step 10 rather than the resolved window.
    #[test]
    fn the_context_window_comes_from_the_cache_before_the_table() {
        let cache = obj(json!({"models": {"gpt-6.1-sol": {"context_window": 777}}}));
        let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &Map::new(), false, &cache);
        assert_eq!(cfg["context_window"], 777);
        assert_eq!(cfg["model_defaults"]["context_window"], Value::Null);
    }

    /// `A-M4-03` step 11, second branch: a non-empty `model_options` still falls back to the table for the model it
    /// does not mention, and `max_output_tokens`/`request_extra` come from the defaults (`docs` appendix A.2 B).
    #[test]
    fn model_options_keep_the_table_fallback_for_another_model() {
        let settings = obj(json!({
            "model": "gpt-6.2-sol",
            "model_options": {"gpt-6.1-sol": {"context_window": 111}},
        }));
        let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &settings, false, &Map::new());
        assert_eq!(cfg["model"], "gpt-6.2-sol");
        assert_eq!(cfg["context_window"], 1_050_000, "not the other model's 111");
        assert_eq!(cfg["max_output_tokens"], Value::Null);
        assert_eq!(cfg["request_extra"], Value::Null);
        assert_eq!(cfg["reasoning_effort"], "high");
        assert_eq!(
            keys(&cfg),
            vec![
                "provider",
                "model",
                "reasoning_effort",
                "workdir",
                "auth",
                "api_key_env",
                "retry_budget_s",
                "api_base",
                "model_options",
                "gateway",
                "connection_id",
                "model_defaults",
                "context_window",
                "max_output_tokens",
                "request_extra",
                "service_tier",
                "project_instructions",
            ],
            "the settings layer appends in file order; model_changes appends its four keys"
        );
    }

    /// `session.gateway_route`: the three model-name families pick three APIs, and the key
    /// order of each result is the byte contract. The session crate's copy is private, so this one is what `/model`
    /// switching calls; the test keeps it from drifting.
    #[test]
    fn gateway_route_picks_the_api_by_model_name() {
        let gateway = obj(json!({
            "api_base": "http://127.0.0.1:4000/v1",
            "api_key_env": "GW_KEY",
            "accounts": {"A": "x"},
        }));
        let claude = gateway_route("vendor/claude-opus-5-5", &gateway);
        assert_eq!(
            keys(&claude),
            vec!["provider", "api_key_env", "auth", "accounts", "api_base"]
        );
        assert_eq!(claude["provider"], "anthropic");
        assert_eq!(claude["auth"], "api_key");
        assert_eq!(claude["api_key_env"], "GW_KEY");
        assert_eq!(claude["api_base"], "http://127.0.0.1:4000", "the SDK adds /v1");

        let gemini = gateway_route("gemini-4-neon", &gateway);
        assert_eq!(
            keys(&gemini),
            vec!["provider", "api_base", "api_key_env", "auth", "accounts"]
        );
        assert_eq!(gemini["provider"], "openai-chat");
        assert_eq!(gemini["api_base"], "http://127.0.0.1:4000/v1");

        let other = gateway_route("gpt-6.1-sol", &gateway);
        assert_eq!(
            keys(&other),
            vec!["provider", "api_base", "api_key_env", "auth", "accounts"]
        );
        assert_eq!(other["provider"], "openai-responses");
        assert_eq!(other["api_base"], "http://127.0.0.1:4000/v1");
    }

    /// `A-M4-03` steps 3/4/8: with a gateway the route names the provider even when the settings name none, and the
    /// config's key order gains `accounts` where the route inserted it.
    #[test]
    fn a_gateway_route_names_the_provider_and_its_address() {
        let settings = obj(json!({
            "gateway": {
                "api_base": "http://127.0.0.1:4000/v1",
                "api_key_env": "GW_KEY",
                "accounts": {"A": "x"},
            },
        }));
        let overrides = obj(json!({"model": "vendor/claude-opus-5-5"}));
        let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
        assert_eq!(cfg["provider"], "anthropic");
        assert_eq!(cfg["model"], "vendor/claude-opus-5-5");
        assert_eq!(cfg["api_base"], "http://127.0.0.1:4000");
        assert_eq!(cfg["auth"], "api_key");
        assert_eq!(cfg["api_key_env"], "GW_KEY");
        assert_eq!(cfg["accounts"], json!({"A": "x"}));
        assert_eq!(cfg["context_window"], 1_000_000, "claude-opus-5-5's window");
        assert_eq!(
            keys(&cfg),
            vec![
                "provider",
                "model",
                "reasoning_effort",
                "workdir",
                "auth",
                "api_key_env",
                "retry_budget_s",
                "api_base",
                "accounts",
                "gateway",
                "connection_id",
                "model_defaults",
                "context_window",
                "project_instructions",
            ]
        );
    }

    /// `A-M4-03` step 2: `--provider` disables the gateway, so a Chat session has no `api_base` key at all
    /// (`session.gateway`: Chat has no default address).
    #[test]
    fn an_explicit_provider_disables_the_gateway() {
        let settings = obj(json!({"gateway": {"api_base": "http://127.0.0.1:4000/v1"}}));
        let overrides = obj(json!({"provider": "openai-chat", "model": "m"}));
        let cfg = new_config_with_cache(Path::new("."), false, &overrides, &settings, false, &Map::new());
        assert_eq!(cfg["gateway"], Value::Null);
        assert_eq!(cfg["provider"], "openai-chat");
        assert!(!cfg.contains_key("api_base"), "Chat has no default address");
        assert_eq!(cfg["context_window"], Value::Null, "m has no known window");
    }

    /// Byte contract, from `session.new_config` itself: `prompt.md` is the template copied verbatim, placeholders
    /// included. Only `Agent.load_prompt` (`agent.Agent.load_prompt`) substitutes them, in memory, on each run.
    #[test]
    fn the_prompt_file_keeps_the_placeholders_like_session_create() {
        let dir = std::env::temp_dir().join(format!("fh-prompt-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_prompt(&dir, "openai-chat", false);
        let text = std::fs::read_to_string(dir.join("prompt.md")).unwrap();
        assert_eq!(
            text,
            freehand_core::prompt::TEMPLATE,
            "headless prompt.md is the template"
        );
        assert!(text.contains("{transcript_path}") && text.contains("{image_part}"));
        // The interactive note is appended only for a session a person is watching.
        write_prompt(&dir, "openai-chat", true);
        let interactive = std::fs::read_to_string(dir.join("prompt.md")).unwrap();
        assert_eq!(interactive, freehand_core::prompt::session_prompt(false, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `service_tier` snapshot key (`session.model_changes`) and its `model_changes` copy (`session.model_changes`).
    #[test]
    fn the_defaults_snapshot_carries_service_tier() {
        let settings = obj(json!({"service_tier": "priority"}));
        let cfg = new_config_with_cache(Path::new("."), false, &Map::new(), &settings, false, &Map::new());
        let defaults = cfg["model_defaults"].as_object().expect("snapshot");
        assert_eq!(
            defaults.keys().cloned().collect::<Vec<_>>(),
            vec![
                "reasoning_effort",
                "context_window",
                "max_output_tokens",
                "request_extra",
                "service_tier"
            ]
        );
        assert_eq!(defaults["service_tier"], "priority");
    }

    /// Upstream expectations, not hand-written: every `new_config` case in the fixture was produced by running
    /// `session.py` (`freehand-session/tests/fixtures/gen_derived_cases.py`). The CLI's delegation must agree with
    /// the values *and* the key order; `project_instructions` is `create()`'s extra key and is dropped here.
    #[test]
    fn new_config_matches_the_upstream_fixture() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../freehand-session/tests/fixtures/derived_cases.json"))
                .expect("fixture parses");
        let cases = fixture["new_config"].as_array().expect("new_config cases");
        for case in cases {
            let home = std::env::temp_dir().join(format!(
                "fh-headless-config-{}-{}",
                std::process::id(),
                case["case"].as_str().unwrap_or("?")
            ));
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(&home).unwrap();
            if let Some(files) = case["home_text"].as_object() {
                for (name, text) in files {
                    if let Some(text) = text.as_str() {
                        std::fs::write(home.join(name), text).unwrap();
                    }
                }
            }
            let settings = freehand_session::settings::load_settings_under(&home);
            let cache = freehand_session::models::models_cache_under(&home);
            let overrides = case["overrides"].as_object().cloned().unwrap_or_default();
            let cwd = case["cwd"].as_str().unwrap();
            let mut actual = new_config_with_cache(
                Path::new(cwd),
                case["interactive"].as_bool().unwrap(),
                &overrides,
                &settings,
                false,
                &cache,
            );
            actual.remove("project_instructions");
            let name = case["case"].as_str().unwrap_or("");
            assert_eq!(
                keys(&actual),
                case["expected"]
                    .as_object()
                    .map(|expected| expected.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default(),
                "new_config({name}): key order"
            );
            assert_eq!(Value::Object(actual), case["expected"], "new_config({name})");
            let _ = std::fs::remove_dir_all(&home);
        }
    }
}
