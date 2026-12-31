//! Driven turns for headless runs (`ui.run_headless`): open a session, stream `--json` events, finish it.

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Drive an already opened session

pub(super) async fn drive(
    dir: &Path,
    cfg: Map<String, Value>,
    _message: Option<&str>,
    options: &Options,
) -> Result<i32, String> {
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
pub(super) async fn drive_resumed(agent: Agent, task: &str, options: &Options) -> Result<i32, String> {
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
    #[cfg(feature = "workbench")]
    checkpoint::install(&mut agent, &dir, &cfg);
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
    // `ui.run_headless(message=...)` calls `agent.submit(message, interactive=False)`: the message runs a headless
    // turn (the bash tool schema omits `description`) inside a resumable session. The client is wrapped so the
    // interactive outcome (`replied`, no result.md) and the headless tool schema coexist until `run_loop` can take
    // both flags directly.
    let client: Arc<dyn ModelClient> = if interactive {
        Arc::new(HeadlessSpecClient::new(client))
    } else {
        client
    };
    // `ui.run_headless`: a session another process is running a turn of is a start-up refusal with its own code
    // (`SessionBusy`, 0.2.0), not a crash.
    let _session_lock = match agent.lock_session() {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            return Ok(resume_startup_error(
                &dir,
                &error.to_string(),
                "session_busy",
                options.json,
            ));
        }
        Err(error) => return Err(format!("not started: {error}")),
    };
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

/// A client wrapper that keeps `set_interactive(false)` for a resumable `-p --resume` message: upstream's
/// `agent.submit(message, interactive=False)` runs the headless tool schema (no bash `description`) while the turn
/// still reports `replied` and leaves `result.md` alone.
struct HeadlessSpecClient(Arc<dyn ModelClient>);

impl HeadlessSpecClient {
    fn new(inner: Arc<dyn ModelClient>) -> Self {
        inner.set_interactive(false);
        Self(inner)
    }
}

impl ModelClient for HeadlessSpecClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.0.call(items, cfg)
    }

    fn call_streaming<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.0.call_streaming(items, cfg, observer)
    }

    fn fallback_http(&self, detail: &str) -> bool {
        self.0.fallback_http(detail)
    }

    fn steer(&self, text: &str) {
        self.0.steer(text)
    }

    fn take_steered(&self) -> Vec<String> {
        self.0.take_steered()
    }

    fn set_turn(&self, turn: i64) {
        self.0.set_turn(turn)
    }

    fn set_request_ends(&self, ends: Arc<std::sync::Mutex<Vec<usize>>>) {
        self.0.set_request_ends(ends)
    }

    fn clear_request_ends(&self) {
        self.0.clear_request_ends()
    }

    fn set_interactive(&self, _interactive: bool) {
        self.0.set_interactive(false)
    }

    fn trace_note(&self, kind: &str, fields: Map<String, Value>) {
        self.0.trace_note(kind, fields)
    }

    fn trace_edit(&self, turn: u64, when: &str, old: &[Value], new: &[Value]) {
        self.0.trace_edit(turn, when, old, new)
    }

    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        self.0.digest(reply, keep_reasoning)
    }

    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        self.0.tool_result(call_id, output)
    }

    fn note(&self, text: &str) -> Value {
        self.0.note(text)
    }

    fn user(&self, text: &str) -> Value {
        self.0.user(text)
    }

    fn user_parts(&self, text: &str, images: &[Value]) -> Value {
        self.0.user_parts(text, images)
    }

    fn retry_after(&self, failure: &ModelFailure) -> Option<f64> {
        self.0.retry_after(failure)
    }

    fn strip_images(&self, items: &mut [Value]) -> usize {
        self.0.strip_images(items)
    }

    fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize {
        self.0.pair_calls(items, text)
    }

    fn strip_reasoning(&self, items: &mut Vec<Value>) -> usize {
        self.0.strip_reasoning(items)
    }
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
pub(super) fn emit_session(dir: &Path, resumed: bool) {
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
            "model": cfg.get(k::MODEL).cloned().unwrap_or(Value::Null),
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
