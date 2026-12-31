use freehand_core::keys as k;

use super::*;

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
pub(crate) fn history_events(dir: &Path) -> Vec<Value> {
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
                ..
            } => {
                // `pictures` (0.2.0, `export._with_pictures`) is only filled when an export asks to bind the images
                // folder; a live session's timeline carries the count above and no paths.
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
            Entry::Assistant { text, partial, ts, .. } => {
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
                ..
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
            Entry::TurnEnd {
                status, summary, ts, ..
            } => {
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
            Entry::Reasoning { ts: value, .. } | Entry::TurnResume { ts: value } => {
                last = ts_f64(&value).or(last);
            }
            Entry::Step { .. } | Entry::Shared { .. } | Entry::Refusal { .. } | Entry::Changes { .. } => {}
        }
    }
    close(&mut events, &mut open, started, last);
    events
}

/// `ui.size_text`: the images a model put into its context to view them, "2 images · 1400×954, 1400×954".
pub(crate) fn viewed_note(viewed: &Option<Value>) -> String {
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
pub(crate) fn ts_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

/// `Resumed · {turn} model calls so far · {model} · {effort}[ · N% context][ · cost]` (`ui.context_share`), from the
/// same fields the footer's `footer_parts`/`context_share` read. `None` for a session with no conversation yet, which
/// is what `start_over` on a fresh session shows (the welcome alone).
pub(crate) fn resumed_notice(dir: &Path) -> Option<String> {
    let meta: Value = freehand_core::fsutil::read_text(paths::meta_json(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())?;
    let cfg = freehand_core::config::Config::load(dir).0.to_value();
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let model = text(&cfg, "model");
    let effort = text(&cfg, "reasoning_effort");
    let turn = meta.get("turn").and_then(Value::as_u64).unwrap_or(0);
    let mut line = format!("Resumed · {turn} model calls so far · {model} · {effort}");
    // `context_share` (`ui.context_share`): the share of the window the last request used, when both are known.
    let window = cfg.get(k::CONTEXT_WINDOW).and_then(Value::as_f64).unwrap_or(0.0);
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
pub(crate) fn follow_tui(
    out_dir: &Path,
    sender: &Arc<Mutex<mpsc::Sender<Value>>>,
    stop: &std::sync::atomic::AtomicBool,
) {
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

pub(crate) fn observed_event(kind: &str, data: &Value) -> Option<Value> {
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
        EventKind::TranscriptEdit => {
            // 只有带令牌估计的编辑才转给 TUI（触发上下文压缩动画，IT-7）；否则保持原有的丢弃行为。
            if data.get("tokens_after_est").is_some_and(|value| !value.is_null()) {
                let mut event = data.clone();
                if let Value::Object(map) = &mut event {
                    map.insert("type".into(), json!("transcript_edit"));
                }
                Some(event)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The turn's status word for the interface: a reply is `replied`, a stop is `interrupted`.
pub(crate) fn turn_status(outcome: &RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Done | RunOutcome::Replied => "replied",
        RunOutcome::Cancelled => "interrupted",
        other => other.status(),
    }
}

/// `cost_text` (`ui.cost_text`): `$0.12`, or `≈$0.12 at API prices` on a ChatGPT plan; empty without usage.
pub(crate) fn cost_text(cost_usd: f64, known: bool, auth: &str, input_tokens: u64, long: bool) -> String {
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
pub(crate) fn kfmt(n: f64) -> String {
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
    let auth = shared.cfg.get(k::AUTH).and_then(Value::as_str).unwrap_or("");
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
pub(crate) fn snapshot_gate(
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
pub(crate) fn append_message(dir: &Path, items: usize, commit: Option<&str>, text: &str, sent: f64) {
    let path = paths::messages_json(dir);
    let mut records: Vec<Value> = freehand_core::fsutil::read_text(&path)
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
pub(crate) fn finish_snapshot(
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
pub(crate) fn theme_name() -> String {
    read_settings()
        .get("theme")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_string()
}

/// `ui.Interactive.login_chatgpt.notify`: after a turn longer than 30 s, ring the terminal bell or post a macOS notification,
/// according to the `notify` setting (`bell` is the default; `off` disables it).
pub(crate) fn notify_turn(elapsed: f64, status: &str) {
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
pub(crate) fn share_shell(dir: &Path, cfg: &Map<String, Value>, command: &str, rc: i32, output: &str) {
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
pub(crate) fn editor_place(program: &str, text: &str, cursor: usize) -> Option<String> {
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

pub(crate) fn wall_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

pub(crate) fn send_error(sender: &mpsc::Sender<Value>, reason: &str) {
    let _ = sender.send(json!({"type": "turn_end", "status": "error", "summary": reason}));
}

pub(crate) fn clear_busy(shared: &Arc<Mutex<Shared>>) {
    let mut shared = shared.lock().unwrap_or_else(|error| error.into_inner());
    shared.started = None;
}
