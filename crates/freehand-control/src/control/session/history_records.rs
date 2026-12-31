//! `session.history`: the journal records folded into ordered interface history entries.

use super::*;

pub fn history_records(dir: &Path, records: &[Value], first: usize, image_offset: usize) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut pending: Option<Value> = None;
    let mut stored = freehand_workbench::export::stored_images(dir)
        .into_iter()
        .skip(image_offset);
    let mut asked = first as u64;
    for event in records {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
        let text_of = |key: &str| event.get(key).cloned().unwrap_or(Value::String(String::new()));
        // The fixture journal writes `ts`, not `at`; upstream's `export.timeline` maps it to `ts` and `history`
        // reads that. Keep `at` for older journals that already used the API's spelling.
        let at = event
            .get("at")
            .or_else(|| event.get("ts"))
            .cloned()
            .unwrap_or(Value::Null);
        // `export._timeline`: a tool call that never got a result is yielded at the next user/assistant/interrupt
        // line, and only an interrupt makes it "stopped" (a user message before a result means "no result").
        if matches!(kind, "user" | "interrupt" | "assistant" | "rewind") {
            if let Some(mut tool) = pending.take() {
                tool["stopped"] = json!(kind == "interrupt");
                tool["ok"] = json!(false);
                tool["status"] = json!(if kind == "interrupt" { "stopped" } else { "no result" });
                out.push(tool);
            }
        }
        match kind {
            "user" if truthy(event.get("context_only")) => {
                // `export._timeline`: a shared `!command` is a `shared` entry, not one of the person's messages.
                out.push(json!({ "type": "shared", "text": text_of("text") }));
            }
            "user" => {
                let queued = truthy(event.get("queued"));
                let images = event.get("images").and_then(Value::as_u64).unwrap_or(0);
                // `export.stored_images` (`history`, `control.history`): the files in `images/` are matched to
                // the messages by the count each journal entry records, so a rewound message keeps its pictures.
                let mut pictures: Vec<Value> = Vec::new();
                for _ in 0..images {
                    if let Some(path) = stored.next() {
                        pictures.push(json!(path.file_name().map(|name| name.to_string_lossy().into_owned())));
                    }
                }
                // `export._timeline`: `user_text` strips the <context> block the first message carried (F87).
                let mut entry = json!({
                    "type": "user",
                    "text": freehand_workbench::export::user_text(text_of("text").as_str().unwrap_or_default()),
                    "queued": queued,
                    "images": images,
                    "at": at,
                    "pictures": pictures,
                });
                if !queued {
                    entry["n"] = json!(asked);
                    asked += 1;
                }
                out.push(entry);
            }
            "shared" => out.push(json!({ "type": "shared", "text": text_of("text") })),
            "assistant" => out.push(json!({ "type": "assistant", "text": text_of("text"), "at": at, "turn": event.get("turn").cloned().unwrap_or(Value::Null) })),
            "reasoning" => out.push(json!({ "type": "thought", "text": text_of("text"), "at": at })),
            // `export.timeline` only makes a `finish` entry from a `tool_call` with `tool == "finish"`.
            // A journal line with `kind: "finish"` (what the headless fixture writes) is not shown as history.
            "finish" => {}
            "compaction" | "compaction_failed" => out.push(json!({
                "type": "compaction",
                "note": freehand_workbench::export::compaction_note_with(
                    event.get("tokens_before"),
                    event.get("estimated_tokens_after"),
                    event.get("error"),
                    truthy(event.get("fallback")),
                ),
            })),
            // `control.edit_event` (F63): a transcript edit is an interface-visible context line, with the same
            // note text the terminal and the HTML export show.
            "transcript_edit" => {
                if let Some(viewed) = event.get("viewed").filter(|value| truthy(Some(value))) {
                    out.push(json!({
                        "type": "context_edit",
                        "viewed": true,
                        "note": freehand_workbench::export::viewed_note(viewed),
                    }));
                } else {
                    let note = freehand_workbench::export::edit_note(
                        event.get("tokens_before"),
                        event.get("tokens_after_est"),
                        event.get("items_before"),
                        event.get("items_after"),
                        event.get("images_before"),
                        event.get("images_after"),
                    );
                    out.push(json!({
                        "type": "context_edit",
                        "you": event.get("when").and_then(Value::as_str) == Some("between turns"),
                        "note": note,
                        "tokens_before": event.get("tokens_before").cloned().unwrap_or(Value::Null),
                        "tokens_after": event.get("tokens_after_est").cloned().unwrap_or(Value::Null),
                    }));
                }
            }
            "interrupt" => {
                if let Some(Value::Object(last)) = out.last_mut() {
                    if last.get("type").and_then(Value::as_str) == Some("assistant") {
                        last.insert("cut".into(), json!(true));
                    }
                }
                out.push(json!({ "type": "interrupt", "at": at }));
            }
            "refusal" => out.push(json!({ "type": "turn_end", "status": "stopped_refusal", "summary": "" })),
            "turn_resume" => out.push(json!({ "type": "turn_resume", "at": at })),
            "turn_end" => out.push(json!({
                "type": "turn_end",
                "status": text_of("status"),
                "summary": text_of("summary"),
                "at": at, "turn": event.get("turn").cloned().unwrap_or(Value::Null),
            })),
            "changes" => out.push(json!({
                "type": "changes",
                "files": event.get("files").cloned().unwrap_or_else(|| json!([])),
                "commit": event.get("commit").cloned().unwrap_or(Value::Null),
                "to": event.get("to").cloned().unwrap_or(Value::Null),
            })),
            // `export.timeline`: a rewind takes the entries before the n-th non-queued user start back, so the
            // history the page redraws after one shows what is left — not the turns that were undone.
            "rewind" => {
                let starts: Vec<usize> = out
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| {
                        entry.get("type").and_then(Value::as_str) == Some("user") && !truthy(entry.get("queued"))
                    })
                    .map(|(index, _)| index)
                    .collect();
                let wanted = event.get("users").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
                let n = wanted.saturating_sub(first);
                let cut = starts.get(n).copied().unwrap_or(out.len());
                out.truncate(cut);
                // `history` assigns `n` from the timeline's *visible* user entries, so a rewind that drops turns
                // must not leave the counter inflated by their numbers.
                asked = first as u64
                    + out
                        .iter()
                        .filter(|entry| {
                            entry.get("type").and_then(Value::as_str) == Some("user") && !truthy(entry.get("queued"))
                        })
                        .count() as u64;
            }
            "tool_call" => {
                // Journals written by the turn engine use `tool_call`/`tool_result`; the headless fixture uses the
                // final tool name as `kind`. Keep the call pending until its result or the next boundary.
                if let Some(tool) = pending.take() {
                    out.push(tool);
                }
                let name = event.get("tool").and_then(Value::as_str).unwrap_or("");
                let args = match event.get("args") {
                    Some(Value::String(raw)) => {
                        serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.clone()))
                    }
                    Some(value) => value.clone(),
                    None => json!({}),
                };
                if name == "finish" {
                    // `export.timeline`: a `tool_call` named finish becomes a `finish` entry; `control.history`
                    // replays it as `{"type": "finish", "summary", "at"}` (F63).
                    out.push(json!({
                        "type": "finish",
                        "summary": args.get("summary").and_then(Value::as_str).unwrap_or(""),
                        "at": at,
                    }));
                } else {
                    pending = Some(json!({
                        "type": "tool",
                        "name": name,
                        "args": args,
                        "done": false,
                        "ok": false,
                        "status": "",
                        "at": at,
                    }));
                }
            }
            "tool_result" => {
                if let Some(mut tool) = pending.take() {
                    let same = tool.get("name").and_then(Value::as_str) == event.get("tool").and_then(Value::as_str);
                    if same {
                        let result = event.get("result").cloned().unwrap_or_else(|| event.clone());
                        let called = tool.get("at").cloned().unwrap_or(Value::Null);
                        tool["done"] = json!(true);
                        tool["at"] = result.get("ts").cloned().unwrap_or(Value::Null);
                        if tool.get("name").and_then(Value::as_str) == Some("bash") {
                            let took = format!("{:.1}s", number_of(result.get("duration_s")).unwrap_or(0.0));
                            let killed = truthy(result.get("killed"));
                            let exit = result.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                            let ok = exit == 0 && !killed;
                            tool["ok"] = json!(ok);
                            tool["status"] = json!(if killed {
                                format!("killed after {took}")
                            } else if ok {
                                took
                            } else {
                                format!("exit {exit} · {took}")
                            });
                            // `control.history`: `output=clip(export.bash_output(e).rstrip("\n"))` (F63).
                            let args_map = tool.get("args").and_then(Value::as_object).cloned().unwrap_or_default();
                            let output = freehand_workbench::export::bash_output(&args_map, result.as_object());
                            tool["output"] = json!(super::turn::clip(output.trim_end_matches('\n')));
                        } else if tool.get("name").and_then(Value::as_str) == Some("request_user_input") {
                            // `control.history` (0.2.0) for the `tool_call`/`tool_result` journal shape: the same
                            // `questions.receipt` label and body the kind-per-call shape gets below.
                            let receipt = result
                                .get("result")
                                .map(|value| string_of(Some(value)))
                                .unwrap_or_default();
                            let (status, output) = freehand_agent::questions::receipt(&receipt);
                            tool["status"] = json!(status);
                            tool["output"] = json!(output);
                            tool["ok"] = json!(true);
                            freehand_agent::questions::decorate(&mut tool, &receipt, Some(&called));
                        } else {
                            tool["ok"] = json!(true);
                        }
                        tool["result"] = result;
                    }
                    out.push(tool);
                }
            }
            "bash" | "apply_patch" | "view_image" | "request_user_input" => {
                let result = event.get("result").cloned().unwrap_or(Value::Null);
                let done = result.is_object() && !result.as_object().map(Map::is_empty).unwrap_or(true);
                let args = event.get("args").cloned().unwrap_or_else(|| json!({}));
                let mut entry = json!({
                    "type": "tool",
                    "name": kind,
                    "args": args,
                    "done": done,
                    "ok": true,
                    "status": "",
                    "at": result.get("ts").cloned().unwrap_or(Value::Null),
                });
                if kind == "bash" && done {
                    let took = format!("{:.1}s", number_of(result.get("duration_s")).unwrap_or(0.0));
                    let killed = truthy(result.get("killed"));
                    let exit = result.get("exit_code").and_then(Value::as_i64).unwrap_or(-1);
                    let ok = exit == 0 && !killed;
                    entry["ok"] = json!(ok);
                    entry["status"] = json!(if killed {
                        format!("killed after {took}")
                    } else if ok {
                        took
                    } else {
                        format!("exit {exit} · {took}")
                    });
                    // `control.history`: the replay carries the command's clipped output from its output file.
                    let args_map = args.as_object().cloned().unwrap_or_default();
                    let output = freehand_workbench::export::bash_output(&args_map, result.as_object());
                    entry["output"] = json!(super::turn::clip(output.trim_end_matches('\n')));
                } else if kind == "request_user_input" && done {
                    // `control.history` (0.2.0): `entry["status"], entry["output"] = questions.receipt(r["result"])`
                    // — the label and the body a `request_user_input` result is replayed with.
                    let receipt = result
                        .get("result")
                        .map(|value| string_of(Some(value)))
                        .unwrap_or_default();
                    let (status, output) = freehand_agent::questions::receipt(&receipt);
                    entry["status"] = json!(status);
                    entry["output"] = json!(output);
                    freehand_agent::questions::decorate(&mut entry, &receipt, event.get("ts"));
                } else if !done {
                    entry["ok"] = json!(false);
                    entry["status"] = json!(if truthy(event.get("stopped")) {
                        "stopped"
                    } else {
                        "no result"
                    });
                }
                out.push(entry);
            }
            _ => {}
        }
    }
    if let Some(mut tool) = pending.take() {
        tool["ok"] = json!(false);
        tool["status"] = json!("no result");
        out.push(tool);
    }
    Value::Array(out)
}
