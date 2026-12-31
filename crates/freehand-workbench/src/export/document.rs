use freehand_core::keys as k;

use super::*;

// ---------------------------------------------------------------------------------------------------------------
// The document (`export_html`).

/// `export.export_html`: the session as one HTML document.
pub fn export_html(dir: &Path) -> String {
    export_html_at(dir, LocalTime::now())
}

/// [`export_html`] with the footer's clock pinned, so a fixture can compare bytes.
pub fn export_html_at(dir: &Path, now: LocalTime) -> String {
    let info = session_info(dir);
    let config = read_json_object(&dir.join("config.json"));
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = if info.title.is_empty() {
        dir_name.clone()
    } else {
        info.title.clone()
    };

    let mut out: Vec<String> = Vec::new();
    // `export.export_html`: the work between the person's message and the reply is folded into one line, and the
    // turn's clock runs from that message to the last thing that happened in it.
    let mut turn: Vec<TurnItem> = Vec::new();
    let mut began = 0.0f64;
    let mut ended = 0.0f64;

    for entry in timeline_full(dir, None, 0, Some(0)) {
        if let TimelineEntry::User {
            text,
            queued,
            pictures,
            ts,
            ..
        } = entry
        {
            out.extend(folded_turn(&turn, if began != 0.0 { ended - began } else { 0.0 }));
            turn.clear();
            let at = py_float(Some(&ts));
            began = at;
            ended = at;
            let pics: String = pictures.iter().map(|path| image_tag(path)).collect();
            // as in the app: what the person sent is a bubble on the right, which says whose it is without a label
            let label = if queued {
                "<div class=\"label\">Sent while the model worked</div>"
            } else {
                ""
            };
            out.push(format!(
                "<div class=\"entry mine\">{label}<div class=\"you\">{}</div>{pics}</div>",
                escape_html(&text)
            ));
            continue;
        }
        ended = ended.max(entry_ts(&entry));
        match entry {
            TimelineEntry::Shared { text, .. } => turn.push(TurnItem {
                kind: "shared",
                html: format!(
                    "<div class=\"entry\"><div class=\"label\">You · shared output</div><pre class=\"out\">{}</pre></div>",
                    escape_html(&text)
                ),
            }),
            TimelineEntry::Assistant { text, .. } => turn.push(TurnItem {
                kind: "reply",
                html: format!("<div class=\"entry reply\">{}</div>", markdown_to_html(&text)),
            }),
            TimelineEntry::Tool { kind, args, result, .. } => match kind.as_str() {
                "bash" => {
                    let (failed, html) = bash_step(&args, result.as_ref(), &info);
                    turn.push(TurnItem {
                        kind: if failed { "failed" } else { "step" },
                        html: format!("<div class=\"entry\">{html}</div>"),
                    });
                }
                "apply_patch" => {
                    let (failed, html) = patch_step(&args, result.as_ref(), &info);
                    turn.push(TurnItem {
                        kind: if failed { "failed" } else { "step" },
                        html: format!("<div class=\"entry\">{html}</div>"),
                    });
                }
                "view_image" => {
                    let (failed, html) = view_step(&args, result.as_ref(), &info);
                    turn.push(TurnItem {
                        kind: if failed { "failed" } else { "step" },
                        html: format!("<div class=\"entry\">{html}</div>"),
                    });
                }
                // Any other tool has no row in the page, exactly as upstream renders nothing for it.
                _ => {}
            },
            TimelineEntry::Finish { summary, partial, .. } => {
                let cut = if partial {
                    "<p class=\"note\">… the rest of this reply was not kept in the log</p>"
                } else {
                    ""
                };
                turn.push(TurnItem {
                    kind: "reply",
                    html: format!(
                        "<div class=\"entry done reply\">{}{cut}</div>",
                        markdown_to_html(&summary)
                    ),
                });
            }
            TimelineEntry::Edit {
                you,
                viewed,
                tokens_before,
                tokens_after_est,
                before,
                after,
                images_before,
                images_after,
            } => match viewed {
                Some(viewed) => turn.push(TurnItem {
                    kind: "step",
                    html: format!(
                        "<div class=\"entry\">{}</div>",
                        tool_step(
                            &format!("View {}", viewed_note(&viewed)),
                            "",
                            "",
                            false,
                            false
                        )
                    ),
                }),
                None => {
                    let who = if you {
                        "You edited the context"
                    } else {
                        "The model edited its context"
                    };
                    let note = edit_note(
                        Some(&tokens_before),
                        Some(&tokens_after_est),
                        Some(&before),
                        Some(&after),
                        Some(&images_before),
                        Some(&images_after),
                    );
                    turn.push(TurnItem {
                        kind: "note",
                        html: format!("<div class=\"note\">✂ {who}: {}</div>", escape_html(&note)),
                    });
                }
            },
            TimelineEntry::Compaction {
                tokens_before,
                estimated_tokens_after,
                error,
                fallback,
                ..
            } => {
                let note = compaction_note_with(
                    Some(&tokens_before),
                    Some(&estimated_tokens_after),
                    Some(&error),
                    fallback,
                );
                turn.push(TurnItem {
                    kind: "note",
                    html: format!("<div class=\"note\">{}</div>", escape_html(&note)),
                });
            }
            TimelineEntry::Interrupt { .. } => turn.push(TurnItem {
                kind: "note",
                html: "<div class=\"note\">Interrupted</div>".to_string(),
            }),
            TimelineEntry::Refusal { .. } => turn.push(TurnItem {
                kind: "note",
                html: "<div class=\"note\">The model declined to continue</div>".to_string(),
            }),
            // `changes`, `step`, `turn_end` and `reasoning` have no row in the page (`docs/06 §5.5`).
            _ => {}
        }
    }
    out.extend(folded_turn(&turn, if began != 0.0 { ended - began } else { 0.0 }));

    let stats = stats_line(&info.meta);
    let started: String = info.created.replace('T', " ").chars().take(16).collect();
    let about = [
        config.get(k::MODEL).map_or_else(String::new, |value| text(Some(value))),
        config
            .get("reasoning_effort")
            .map_or_else(String::new, |value| text(Some(value))),
        info.cwd.clone(),
        started,
    ];
    let facts: Vec<String> = [&about[..], &stats[..]]
        .iter()
        .map(|line| {
            line.iter()
                .filter(|part| !part.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .collect();
    let mut head = format!("<header><h1>{}</h1>", escape_html(&title));
    for line in facts.iter().filter(|line| !line.is_empty()) {
        head.push_str(&format!("<div class=\"meta\">{}</div>", escape_html(line)));
    }
    head.push_str("</header>");
    let footer = format!(
        "<footer>Exported from Freehand {VERSION} on {:04}-{:02}-{:02} {:02}:{:02} · session {}</footer>",
        now.year,
        now.month,
        now.day,
        now.hour,
        now.minute,
        escape_html(&dir_name)
    );
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{} · Freehand</title><style>{}</style></head><body><main>{head}{}{footer}</main></body></html>\n",
        escape_html(&title),
        css(),
        out.join("\n")
    )
}

/// `float(e.get("ts") or 0)` for one timeline entry: the entries that carry no time count as zero.
fn entry_ts(entry: &TimelineEntry) -> f64 {
    let ts = match entry {
        TimelineEntry::Assistant { ts, .. }
        | TimelineEntry::Reasoning { ts, .. }
        | TimelineEntry::Finish { ts, .. }
        | TimelineEntry::Interrupt { ts }
        | TimelineEntry::TurnResume { ts }
        | TimelineEntry::TurnEnd { ts, .. } => Some(ts),
        _ => None,
    };
    ts.map_or(0.0, |value| py_float(Some(value)))
}

/// `export.export_html`'s `count`: a number with thousands separators and its word in the plural where it is one.
fn count(n: i64, word: &str) -> String {
    format!("{} {word}{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// `export.export_html`'s `stats`: the numbers that were the chips under the header are one line of the header now.
pub(crate) fn stats_line(meta: &Map<String, Value>) -> Vec<String> {
    if meta.is_empty() {
        return Vec::new();
    }
    let input = int_or_zero(meta.get("input_tokens"));
    let cached = if input != 0 {
        format!(
            " ({:.0}% cached)",
            100.0 * int_or_zero(meta.get("cached_tokens")) as f64 / input as f64
        )
    } else {
        String::new()
    };
    let plan = meta.get("auth").and_then(Value::as_str) == Some("chatgpt");
    let mut stats = vec![
        count(int_or_zero(meta.get("model_calls")), "model call"),
        count(int_or_zero(meta.get("tool_calls")), "tool call"),
        format!("{} tokens in{cached}", thousands(input)),
        format!("{} out", thousands(int_or_zero(meta.get("output_tokens")))),
    ];
    if meta.get("cost_known").is_none_or(|value| py_truthy(Some(value))) {
        let cost = format!("${:.2}", py_float(meta.get("cost_usd")));
        stats.push(if plan { format!("≈{cost} at API prices") } else { cost });
    } else {
        stats.push("cost unknown".to_string());
    }
    let edits = int_or_zero(meta.get("transcript_edits"));
    if edits != 0 {
        stats.push(count(edits, "context edit"));
    }
    stats
}

/// `export.export_html`'s bash branch: the step and whether it *failed* — one that was interrupted did not fail,
/// which is why the answer is not simply `!ok`.
fn bash_step(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> (bool, String) {
    let command = args
        .get("command")
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("_truncated"))
        .map_or_else(String::new, |value| text(Some(value)));
    let killed = result.is_some_and(|map| py_truthy(map.get("killed")));
    let ok = result
        .and_then(|map| map.get("exit_code"))
        .is_some_and(|value| int_or_zero(Some(value)) == 0)
        && !killed;
    let side = match result {
        None => "interrupted".to_string(),
        Some(map) => {
            let mut side = if killed {
                "killed (timeout)".to_string()
            } else {
                format!("exit {}", py_str_required(map.get("exit_code")))
            };
            // `export.export_html`: the duration is added only when the record has one (not when it is null).
            if let Some(duration) = map.get("duration_s").filter(|value| !value.is_null()) {
                side.push_str(&format!(" · {}s", py_str_value(duration)));
            }
            side
        }
    };
    let mut lines = py_splitlines(bash_output_in_session(&info.dir, &info.cwd, args, result).trim_end_matches('\n'));
    if lines.len() > MAX_OUTPUT_LINES {
        let half = MAX_OUTPUT_LINES / 2;
        let hidden = lines.len() - MAX_OUTPUT_LINES;
        let mut kept: Vec<String> = lines[..half].to_vec();
        kept.push(format!("… {hidden} lines …"));
        kept.extend_from_slice(&lines[lines.len() - half..]);
        lines = kept;
    }
    let mut body = format!(
        "<pre class=\"out\"><code>$ {}</code></pre>",
        code_html(&command, "bash")
    );
    if !lines.is_empty() {
        body.push_str(&format!("<pre class=\"out\">{}</pre>", escape_html(&lines.join("\n"))));
    }
    // `export.export_html`: the model's own description of the command is the step's name where there is one, and
    // the command line itself otherwise; the duration takes the place the exit code has on a failure.
    let said = args
        .get("description")
        .filter(|value| py_truthy(Some(value)))
        .map(py_str_value)
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let first = py_splitlines(&command).first().cloned().unwrap_or_default();
    let took = result
        .and_then(|map| map.get("duration_s"))
        .filter(|value| !value.is_null())
        .map(|value| format!("{}s", py_str_value(value)))
        .unwrap_or_default();
    let name = if said.is_empty() { first } else { said.clone() };
    // `failed = bool(r) and not ok`: a command with no result at all was interrupted, which is not a failure.
    let failed = result.is_some_and(|map| !map.is_empty()) && !ok;
    let html = tool_step(&name, if ok { &took } else { &side }, &body, failed, said.is_empty());
    (failed, html)
}

/// `export.export_html`'s apply_patch branch: the step and whether it failed.
fn patch_step(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> (bool, String) {
    let patch = args
        .get("patch")
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("_truncated"))
        .map_or_else(String::new, |value| text(Some(value)));
    let files: Vec<String> = match result
        .and_then(|map| map.get("files"))
        .filter(|value| py_truthy(Some(value)))
    {
        Some(Value::Array(items)) => items.iter().map(|item| text(Some(item))).collect(),
        _ => py_splitlines(&patch)
            .into_iter()
            .filter(|line| {
                line.starts_with("*** Update File:")
                    || line.starts_with("*** Add File:")
                    || line.starts_with("*** Delete File:")
            })
            .filter_map(|line| line.split_once(':').map(|(_, rest)| rest.trim().to_string()))
            .collect(),
    };
    let adds = py_splitlines(&patch)
        .iter()
        .filter(|line| line.starts_with('+'))
        .count();
    let dels = py_splitlines(&patch)
        .iter()
        .filter(|line| line.starts_with('-'))
        .count();
    let ok = result
        .and_then(|map| map.get("ok"))
        .is_none_or(|value| !matches!(value, Value::Bool(false)));
    let mut body = diff_html(&patch);
    if !ok {
        let error = result
            .and_then(|map| map.get("error"))
            .map_or_else(String::new, |value| text(Some(value)));
        body.push_str(&format!("<pre class=\"out\">{}</pre>", escape_html(&error)));
    }
    let name = format!(
        "Edit {}",
        files
            .iter()
            .map(|file| relative_to_cwd(file, &info.cwd))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let html = tool_step(&name, &format!("+{adds} −{dels}"), &body, !ok, false);
    (!ok, html)
}

/// `export.export_html`'s view_image branch: the step and whether it failed.
fn view_step(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> (bool, String) {
    let path = result
        .and_then(|map| map.get("path"))
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("path").filter(|value| py_truthy(Some(value))))
        .map_or_else(String::new, |value| text(Some(value)));
    let shown = py_path_str(&path);
    let ok = result
        .and_then(|map| map.get("ok"))
        .is_none_or(|value| !matches!(value, Value::Bool(false)));
    let body = if ok && readable_in_session(Path::new(&shown), &info.dir, &info.cwd) {
        image_tag(Path::new(&shown))
    } else {
        String::new()
    };
    let name = format!("View {}", relative_to_cwd(&shown, &info.cwd));
    let html = tool_step(&name, "", &body, !ok, false);
    (!ok, html)
}

// ---------------------------------------------------------------------------------------------------------------
// The Markdown document (`session.all_sessions`).

/// `session.all_sessions`: the whole session as Markdown, every journal event in the order it happened.
pub fn export_markdown(dir: &Path) -> String {
    export_markdown_with(dir, MD_MAX_OUTPUT_LINES)
}

/// [`export_markdown`] with the output-line budget the caller asks for.
pub fn export_markdown_with(dir: &Path, max_output_lines: usize) -> String {
    let info = session_info(dir);
    let config = read_json_object(&dir.join("config.json"));
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = if info.title.is_empty() {
        dir_name.clone()
    } else {
        info.title.clone()
    };
    let provider = config
        .get("provider")
        .filter(|value| py_truthy(Some(value)))
        .map_or_else(|| "openai-responses".to_string(), py_str_value);
    // `session.find`: `cfg.get('model')` has no default, so an absent model prints `None`.
    let model = py_str_or(config.get(k::MODEL), "None");
    let fence = "````";
    let known = known_calls(dir);
    let mut out: Vec<String> = vec![
        format!("# {title}"),
        String::new(),
        format!(
            "Freehand session `{}` · {} · {provider} {model} · started {}",
            dir_name, info.cwd, info.created
        ),
        String::new(),
    ];
    // `session.export_markdown`: the conversation *after* the rewinds — a message the person took back is gone
    // from the conversation, so it is gone from the export too.
    let mut open_console = false;
    for event in after_rewinds(&journal(dir), 0) {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
        if open_console
            && matches!(
                kind,
                "user" | "assistant" | "tool_call" | "transcript_edit" | "interrupt"
            )
        {
            out.push(fence.to_string());
            out.push(String::new());
            open_console = false;
        }
        match kind {
            "user" if !py_truthy(event.get("context_only")) => {
                let queued = if py_truthy(event.get("queued")) {
                    " (queued while the model worked)"
                } else {
                    ""
                };
                out.push(format!("## You{queued}"));
                out.push(String::new());
                out.push(user_text(&py_str_or(event.get("text"), "")));
                out.push(String::new());
            }
            "user" => {
                out.push("## You (shared)".to_string());
                out.push(String::new());
                out.push(format!("{fence}text"));
                out.push(py_str_or(event.get("text"), ""));
                out.push(fence.to_string());
                out.push(String::new());
            }
            "assistant" if py_truthy(event.get("text")) => {
                out.push("## Model".to_string());
                out.push(String::new());
                out.push(py_str_or(event.get("text"), ""));
                out.push(String::new());
            }
            "tool_call" => {
                let tool = py_str_required(event.get("tool"));
                let args = tool_args(&py_str_or(event.get("args"), ""), &known);
                match tool.as_str() {
                    "bash" => {
                        out.push(format!("{fence}console"));
                        out.push(format!("$ {}", text(args.get("command"))));
                        open_console = true;
                    }
                    "apply_patch" => {
                        out.push(format!("{fence}diff"));
                        out.push(py_strip(&text(args.get("patch"))));
                        out.push(fence.to_string());
                        out.push(String::new());
                    }
                    "finish" => {
                        out.push(format!("**Finished:** {}", text(args.get("summary"))));
                        out.push(String::new());
                    }
                    _ => {
                        out.push(format!("`{tool}` {}", py_json_dumps(&Value::Object(args.clone()))));
                        out.push(String::new());
                    }
                }
            }
            "tool_result" if event.get("tool").and_then(Value::as_str) == Some("bash") => {
                if !open_console {
                    out.push(format!("{fence}console"));
                }
                let path = text(event.get("output"));
                let allowed = !path.is_empty() && readable_in_session(Path::new(&path), &info.dir, &info.cwd);
                let body = if allowed {
                    read_text_universal(Path::new(&path)).unwrap_or_default()
                } else {
                    String::new()
                };
                // `session.fork`: the first line of the file holds the command; only the body is shown.
                let body = body
                    .split_once('\n')
                    .map_or(String::new(), |(_, rest)| rest.to_string());
                let mut lines = if path.is_empty() {
                    Vec::new()
                } else if allowed {
                    py_splitlines(body.trim_end_matches('\n'))
                } else {
                    vec![path]
                };
                if lines.len() > max_output_lines {
                    let half = max_output_lines / 2;
                    let hidden = lines.len() - max_output_lines;
                    let mut kept: Vec<String> = lines[..half].to_vec();
                    kept.push(format!("… {hidden} lines …"));
                    kept.extend_from_slice(&lines[lines.len() - half..]);
                    lines = kept;
                }
                let status = if py_truthy(event.get("killed")) {
                    "killed (timeout)".to_string()
                } else {
                    format!("exit {}", py_str_required(event.get("exit_code")))
                };
                out.extend(lines);
                out.push(format!("[{status}, {}s]", py_str_required(event.get("duration_s"))));
                out.push(fence.to_string());
                out.push(String::new());
                open_console = false;
            }
            "transcript_edit" if py_truthy(event.get("viewed")) => {
                let viewed = event.get("viewed").cloned().unwrap_or(Value::Null);
                out.push(format!("> ◉ The model viewed {}", viewed_note(&viewed)));
                out.push(String::new());
            }
            "transcript_edit" => {
                let who = if event.get("when").and_then(Value::as_str) == Some("between turns") {
                    "You edited"
                } else {
                    "The model edited"
                };
                let note = edit_note(
                    event.get("tokens_before"),
                    event.get("tokens_after_est"),
                    event.get("items_before"),
                    event.get("items_after"),
                    event.get("images_before"),
                    event.get("images_after"),
                );
                out.push(format!("> ↺ {who} the context: {note}"));
                out.push(String::new());
            }
            "interrupt" => {
                out.push("> ⏹ interrupted".to_string());
                out.push(String::new());
            }
            _ => {}
        }
    }
    // `session.export_markdown`: a command whose output the log never recorded still closes its fence.
    if open_console {
        out.push(fence.to_string());
        out.push(String::new());
    }
    if !info.meta.is_empty() {
        let input = int_or_zero(info.meta.get("input_tokens"));
        let cached = if input != 0 {
            100.0 * int_or_zero(info.meta.get("cached_tokens")) as f64 / input as f64
        } else {
            0.0
        };
        let cost_known = info.meta.get("cost_known").is_none_or(|value| py_truthy(Some(value)));
        let cost = if cost_known {
            format!("${:.2} at API prices", py_float(info.meta.get("cost_usd")))
        } else {
            "cost unknown".to_string()
        };
        out.push("---".to_string());
        out.push(String::new());
        out.push(format!(
            "{} model calls · {} tool calls · input {} tokens ({cached:.0}% cached) · output {} · {cost}",
            py_str_or(info.meta.get("model_calls"), "0"),
            py_str_or(info.meta.get("tool_calls"), "0"),
            thousands(input),
            thousands(int_or_zero(info.meta.get("output_tokens")))
        ));
        out.push(String::new());
    }
    out.join("\n")
}
