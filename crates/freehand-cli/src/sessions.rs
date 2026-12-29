//! `sessions` subcommands: list, export, rm.
//!
//! Ported from `cli.cmd_sessions` (`cmd_sessions`), `session.export_markdown` (`export_markdown`) and `export.py`
//! (`export_html`). The listing line format is an L2 string contract (`docs/06-impl-session.md` §…): two spaces
//! between columns, a right-aligned `model_calls` field of width 4, an input-token figure in millions at width 6 with
//! two decimals, the title clipped to 60 characters, and — with `--all` only — the session's directory after it.
//! Nothing here may be "prettified" without changing what a script greps.
//!
//! `rm` is upstream's: permanent deletion after a `[y/N]` question (or immediately with `-y`), and the call trace is
//! removed with the session. It is *not* the interactive trash: `freehand gc` does not bring it back.

use freehand_core::keys as k;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use freehand_session::sessions_dir;
use freehand_session::store;
use serde_json::{json, Value};

use crate::SessionsArgs;
use freehand_core::py::truthy_opt as py_truthy;

/// How many lines of a bash result an export keeps before eliding the middle (`session.all_sessions`).
const MAX_OUTPUT_LINES: usize = 60;

/// The fence upstream uses: four backticks, so a code block inside the session cannot close it (`session.all_sessions`).
const FENCE: &str = freehand_session::console::FENCE;

pub fn run(args: SessionsArgs) -> Result<i32, String> {
    match args.action.as_deref().unwrap_or("list") {
        "list" => list(&args),
        "export" => export(args.id.as_deref(), args.output.as_deref(), args.html),
        "rm" => remove(args.id.as_deref(), args.yes),
        // `main` validates the action first; a direct call still gets upstream's sentence rather than a panic.
        other => {
            eprintln!(
                "freehand sessions: error: argument action: invalid choice: {other:?} (choose from list, export, rm)"
            );
            Ok(2)
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions list`

fn list(args: &SessionsArgs) -> Result<i32, String> {
    let root = sessions_dir();
    let mut rows = store::list(&root).map_err(|error| format!("could not read {}: {error}", root.display()))?;
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    // `cli.cmd_sessions`: without `--all`, only the sessions started in this directory.
    if !args.all {
        let wanted = store::normalize_cwd(&cwd);
        rows.retain(|session| session.meta.cwd == wanted);
    }
    for session in rows.iter().take(args.limit) {
        let meta = read_meta(&session.dir);
        let when = local_stamp(session.meta.updated);
        let calls = meta.get("model_calls").and_then(Value::as_u64).unwrap_or(0);
        let input = meta.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        let title = session_title(session);
        // `cli.cmd_sessions`: the directory column exists only for `--all`.
        let where_ = if args.all {
            format!("  {}", session.meta.cwd)
        } else {
            String::new()
        };
        println!(
            "{}  {}  {:>4} calls  {:>6.2}M in  {}{}",
            session.meta.id,
            when,
            calls,
            input as f64 / 1e6,
            title.chars().take(60).collect::<String>(),
            where_
        );
    }
    if rows.is_empty() {
        // `cli.cmd_sessions`.
        println!(
            "{}",
            if args.all {
                "No sessions yet."
            } else {
                "No sessions here yet."
            }
        );
    }
    Ok(0)
}

/// `session.info()`'s title (`session.info`): the recorded one, else the person's first words, else "(untitled)".
fn session_title(session: &freehand_session::Session) -> String {
    let title = if session.meta.title.is_empty() {
        // `session.first_user_text` (`S13`/`S14`): the shared reader that accepts the wrapped and the bare-list
        // transcript, strips the context block, and clips the first line.
        store::first_user_text(&session.dir)
    } else {
        session.meta.title.clone()
    };
    if title.is_empty() {
        "(untitled)".to_string()
    } else {
        title
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions export`

fn export(id: Option<&str>, output: Option<&str>, html: bool) -> Result<i32, String> {
    let dir = match find(id)? {
        Some(dir) => dir,
        None => return Ok(1),
    };
    // `cli.run_interactive`: `--html` or an output filename ending `.html`/`.htm` (case-insensitively).
    let html = html
        || output
            .map(|path| {
                let lower = path.to_lowercase();
                lower.ends_with(".html") || lower.ends_with(".htm")
            })
            .unwrap_or(false);
    let text = if html {
        // `export.export_html` is ported in `freehand-workbench`; it reads the same journal.
        #[cfg(feature = "workbench")]
        {
            freehand_workbench::export::export_html(&dir)
        }
        #[cfg(not(feature = "workbench"))]
        {
            eprintln!("`freehand sessions --html` was not built into this binary (requires the `workbench` feature)");
            return Ok(1);
        }
    } else {
        export_markdown(&dir)
    };
    match output {
        Some(path) => {
            // `cli.run_interactive`: written as UTF-8 and named on stdout; the document itself is not echoed.
            std::fs::write(path, &text).map_err(|error| format!("could not write {path}: {error}"))?;
            println!("Exported to {path}");
        }
        // `cli.run_interactive`: `print(text)`, so the document ends with exactly one newline.
        None => println!("{text}"),
    }
    Ok(0)
}

/// `session.export_markdown`: the whole session as Markdown, from its journal.
///
/// The journal is the source, not the transcript, so what the model later removed from its own context still shows
/// up. A `bash` call and its result become one ```` ````console ```` block; [`freehand_session::console::ConsoleFence`]
/// is the upstream `open_console` flag, so an event that is not the matching result closes the block first instead of
/// nesting the rest of the session inside a code fence.
fn export_markdown(dir: &Path) -> String {
    let session = store::load(dir).ok();
    let fallback_id = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (id, cwd, created, title) = match &session {
        Some(session) => (
            session.meta.id.clone(),
            session.meta.cwd.clone(),
            session.meta.created.clone(),
            session.meta.title.clone(),
        ),
        None => (fallback_id, String::new(), String::new(), String::new()),
    };
    let heading = if title.is_empty() {
        match &session {
            Some(session) => {
                let derived = session_title(session);
                if derived == "(untitled)" {
                    id.clone()
                } else {
                    derived
                }
            }
            None => id.clone(),
        }
    } else {
        title
    };
    let cfg = read_json(&dir.join("config.json"));
    let provider = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("openai-responses");
    let model = cfg.get(k::MODEL).map(json_str).unwrap_or_default();
    let mut out: Vec<String> = vec![
        format!("# {heading}"),
        String::new(),
        format!("Freehand session `{id}` · {cwd} · {provider} {model} · started {created}"),
        String::new(),
    ];
    let mut fence = freehand_session::console::ConsoleFence::new();
    for raw in std::fs::read_to_string(dir.join("log").join("journal.jsonl"))
        .unwrap_or_default()
        .lines()
    {
        let Ok(event) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let kind = event
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        // `session.export_markdown`: an event that is not the matching result closes the console block before it is written.
        out.extend(fence.before(&kind).map(str::to_string));
        match kind.as_str() {
            "user" if !py_truthy(event.get("context_only")) => {
                let queued = if py_truthy(event.get("queued")) {
                    " (queued while the model worked)"
                } else {
                    ""
                };
                out.push(format!("## You{queued}"));
                out.push(String::new());
                out.push(user_text(&json_str(event.get("text").unwrap_or(&Value::Null))));
                out.push(String::new());
            }
            "user" => {
                out.push("## You (shared)".to_string());
                out.push(String::new());
                out.push(format!("{FENCE}text"));
                out.push(json_str(event.get("text").unwrap_or(&Value::Null)));
                out.push(FENCE.to_string());
                out.push(String::new());
            }
            "assistant" => {
                let text = json_str(event.get("text").unwrap_or(&Value::Null));
                if !text.is_empty() {
                    out.push("## Model".to_string());
                    out.push(String::new());
                    out.push(text);
                    out.push(String::new());
                }
            }
            "tool_call" => {
                let tool = json_str(event.get("tool").unwrap_or(&Value::Null));
                let args = tool_args(&json_str(event.get("args").unwrap_or(&Value::Null)));
                match tool.as_str() {
                    "bash" => {
                        // `session.export_markdown`: the opening line is the one the state machine just set.
                        out.push(fence.opened().to_string());
                        out.push(format!("$ {}", json_str(args.get("command").unwrap_or(&Value::Null))));
                    }
                    "apply_patch" => {
                        out.push(format!("{FENCE}diff"));
                        out.push(json_str(args.get("patch").unwrap_or(&Value::Null)).trim().to_string());
                        out.push(FENCE.to_string());
                        out.push(String::new());
                    }
                    "finish" => {
                        out.push(format!(
                            "**Finished:** {}",
                            json_str(args.get("summary").unwrap_or(&Value::Null))
                        ));
                        out.push(String::new());
                    }
                    _ => {
                        out.push(format!("`{tool}` {}", json_compact(&args)));
                        out.push(String::new());
                    }
                }
            }
            "tool_result" if event.get("tool").and_then(Value::as_str) == Some("bash") => {
                // `session.export_markdown`: a result whose call was not written still gets its opening fence.
                if let Some(opening) = fence.closed_by_result() {
                    out.push(opening.to_string());
                }
                // The first line of the saved output is the command; the body is what the person reads. The
                // record's `output` is a path, never the text itself (`docs/02-runtime-agent-loop.md`).
                // The journal's `output` is a path; read it only when it resolves inside this session (X C11), so a
                // crafted journal line cannot make an export read an arbitrary file.
                let raw_path = std::path::PathBuf::from(json_str(event.get("output").unwrap_or(&Value::Null)));
                let resolved = if raw_path.is_absolute() {
                    raw_path
                } else {
                    dir.join(raw_path)
                };
                let inside = match (resolved.canonicalize(), dir.canonicalize()) {
                    (Ok(target), Ok(root)) => target.starts_with(root),
                    _ => false,
                };
                let text = if inside {
                    std::fs::read_to_string(&resolved)
                } else {
                    Ok(String::new())
                }
                .map(|text| {
                    text.split_once('\n')
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
                let body: Vec<&str> = text.trim_end_matches('\n').lines().collect();
                let body = if body.len() > MAX_OUTPUT_LINES {
                    let half = MAX_OUTPUT_LINES / 2;
                    let hidden = body.len() - MAX_OUTPUT_LINES;
                    let mut kept: Vec<String> = body[..half].iter().map(|line| line.to_string()).collect();
                    kept.push(format!("… {hidden} lines …"));
                    kept.extend(body[body.len() - half..].iter().map(|line| line.to_string()));
                    kept
                } else {
                    body.iter().map(|line| line.to_string()).collect()
                };
                out.extend(body);
                let status = if py_truthy(event.get("killed")) {
                    "killed (timeout)".to_string()
                } else {
                    format!("exit {}", json_str(event.get("exit_code").unwrap_or(&Value::Null)))
                };
                out.push(format!(
                    "[{status}, {}s]",
                    json_str(event.get("duration_s").unwrap_or(&Value::Null))
                ));
                out.push(FENCE.to_string());
                out.push(String::new());
            }
            // `session.export_markdown`: a transcript edit the model made (or the person made between turns) is a
            // context note in the export (F89).
            "transcript_edit" => {
                if let Some(viewed) = event.get("viewed").filter(|value| py_truthy(Some(value))) {
                    #[cfg(feature = "workbench")]
                    let note = freehand_workbench::export::viewed_note(viewed);
                    #[cfg(not(feature = "workbench"))]
                    let note = {
                        let _ = viewed;
                        String::new()
                    };
                    out.push(format!("> ◉ The model viewed {note}"));
                    out.push(String::new());
                } else {
                    let who = if event.get("when").and_then(Value::as_str) == Some("between turns") {
                        "You edited"
                    } else {
                        "The model edited"
                    };
                    #[cfg(feature = "workbench")]
                    let note = freehand_workbench::export::edit_note(
                        event.get("tokens_before"),
                        event.get("tokens_after_est"),
                        event.get("items_before"),
                        event.get("items_after"),
                        event.get("images_before"),
                        event.get("images_after"),
                    );
                    #[cfg(not(feature = "workbench"))]
                    let note = {
                        let _ = event;
                        String::new()
                    };
                    out.push(format!("> ↺ {who} the context: {note}"));
                    out.push(String::new());
                }
            }
            "interrupt" => {
                out.push("> ⏹ interrupted".to_string());
                out.push(String::new());
            }
            _ => {}
        }
    }
    // `session.export_markdown`: whatever is still open when the journal ends is closed.
    out.extend(fence.finish().map(str::to_string));
    let meta = read_meta(dir);
    if !meta.is_object() || meta.as_object().map(|map| map.is_empty()).unwrap_or(true) {
        return out.join("\n");
    }
    let calls = |key: &str| meta.get(key).and_then(Value::as_u64).unwrap_or(0);
    let input = calls("input_tokens");
    let cached = if input > 0 {
        100.0 * calls("cached_tokens") as f64 / input as f64
    } else {
        0.0
    };
    let cost_known = meta.get("cost_known").and_then(Value::as_bool).unwrap_or(true);
    let cost = meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    let cost_text = if cost_known {
        format!("${cost:.2} at API prices")
    } else {
        "cost unknown".to_string()
    };
    out.push("---".to_string());
    out.push(String::new());
    out.push(format!(
        "{} model calls · {} tool calls · input {} tokens ({cached:.0}% cached) · output {} · {cost_text}",
        calls("model_calls"),
        calls("tool_calls"),
        thousands(input),
        thousands(calls("output_tokens")),
    ));
    out.push(String::new());
    out.join("\n")
}

/// `export.user_text`: the message without the context block, only when it opens with one.
fn user_text(text: &str) -> String {
    let text = if text.starts_with("<context>") {
        match text.split_once("</context>") {
            Some((_, rest)) => rest,
            None => "",
        }
    } else {
        text
    };
    text.trim().to_string()
}

/// `export._args`: the recorded JSON, or a placeholder when it cannot be read.
fn tool_args(raw: &str) -> Value {
    let raw = if raw.is_empty() { "{}" } else { raw };
    match serde_json::from_str::<Value>(raw) {
        Ok(value @ Value::Object(_)) => value,
        _ => json!({"_truncated": raw}),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `sessions rm`

fn remove(id: Option<&str>, yes: bool) -> Result<i32, String> {
    let dir = match find(id)? {
        Some(dir) => dir,
        None => return Ok(1),
    };
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !yes {
        // `session.info(d).get("title") or "untitled"`.
        let title = store::load(&dir)
            .ok()
            .map(|session| session_title(&session))
            .unwrap_or_else(|| "(untitled)".to_string());
        print!("Delete session {name} ({title})? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let read = std::io::stdin().lock().read_line(&mut line);
        if read.is_err() || line.trim().to_lowercase() != "y" {
            return Ok(1);
        }
    }
    // `cli.reasoning_round_trip.call`: the tree and its call trace, permanently.
    std::fs::remove_dir_all(&dir).map_err(|error| format!("could not remove {name}: {error}"))?;
    delete_trace(&dir);
    println!("Deleted {name}");
    Ok(0)
}

/// `shutil.rmtree(calltrace.trace_dir(d), ignore_errors=True)`.
fn delete_trace(dir: &Path) {
    let trace = freehand_providers::calltrace::trace_dir(dir);
    let _ = std::fs::remove_dir_all(trace);
}

/// `session.find` with the sentence upstream prints when the prefix matches nothing or several sessions.
fn find(id: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(wanted) = id.filter(|wanted| !wanted.is_empty()) else {
        eprintln!("No single session matches None (see `freehand sessions`).");
        return Ok(None);
    };
    match store::find(&sessions_dir(), wanted) {
        Ok(Some(session)) => Ok(Some(session.dir)),
        Ok(None) => {
            eprintln!("No single session matches '{wanted}' (see `freehand sessions`).");
            Ok(None)
        }
        Err(error) => Err(format!("could not read the sessions: {error}")),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// Small readers and spellings

/// One session's `.state/meta.json`, read through the agent crate's path helper so a state file is never named in
/// two places.
fn read_meta(dir: &Path) -> Value {
    read_json(&freehand_agent::meta_path(dir))
}

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// `time.strftime("%Y-%m-%d %H:%M", time.localtime(updated))`.
///
/// The zone offset is read once for "now" and applied to the record's instant; a session written on the other side
/// of a DST boundary therefore shows that boundary's neighbour hour. The alternative is a calendar dependency this
/// crate does not need for one column.
fn local_stamp(updated: f64) -> String {
    let offset = freehand_session::store::LocalTime::now().offset_minutes as i64;
    let local = updated as i64 + offset * 60;
    let days = local.div_euclid(86_400);
    let seconds = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    ((year + i64::from(month <= 2)), month, day)
}

/// Python's `f"{n:,}"`.
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn json_compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

fn json_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
