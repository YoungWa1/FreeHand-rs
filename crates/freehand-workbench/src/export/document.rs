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
    let mut images = stored_images(dir).into_iter();

    let mut out: Vec<String> = Vec::new();
    for entry in timeline(dir) {
        match entry {
            TimelineEntry::User {
                text,
                queued,
                images: count,
                ..
            } => {
                let mut pictures = String::new();
                for _ in 0..count {
                    let Some(path) = images.next() else { break };
                    pictures.push_str(&image_tag(&path));
                }
                let label = if queued {
                    "You · sent while the model worked"
                } else {
                    "You"
                };
                out.push(format!(
                    "<div class=\"entry\"><div class=\"label\">{label}</div>\
                     <div class=\"you\">{}</div>{pictures}</div>",
                    escape_html(&text)
                ));
            }
            TimelineEntry::Shared { text } => out.push(format!(
                "<div class=\"entry\"><div class=\"label\">You · shared output</div><pre class=\"out\">{}</pre></div>",
                escape_html(&text)
            )),
            TimelineEntry::Assistant { text, .. } => {
                out.push(format!("<div class=\"entry reply\">{}</div>", markdown_to_html(&text)));
            }
            TimelineEntry::Tool { kind, args, result, .. } => match kind.as_str() {
                "bash" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    bash_entry(&args, result.as_ref())
                )),
                "apply_patch" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    patch_entry(&args, result.as_ref(), &info)
                )),
                "view_image" => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    view_entry(&args, result.as_ref(), &info)
                )),
                // Any other tool has no row in the page, exactly as upstream renders nothing for it.
                _ => {}
            },
            TimelineEntry::Finish { summary, partial, .. } => {
                let cut = if partial {
                    "<p class=\"note\">… the rest of this reply was not kept in the log</p>"
                } else {
                    ""
                };
                out.push(format!(
                    "<div class=\"entry done reply\">{}{cut}</div>",
                    markdown_to_html(&summary)
                ));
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
                Some(viewed) => out.push(format!(
                    "<div class=\"entry\">{}</div>",
                    tool_row("", "View", &viewed_note(&viewed), "", "", false)
                )),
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
                    out.push(format!("<div class=\"note\">✂ {who}: {}</div>", escape_html(&note)));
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
                out.push(format!("<div class=\"note\">{}</div>", escape_html(&note)));
            }
            TimelineEntry::Interrupt { .. } => out.push("<div class=\"note\">Interrupted</div>".to_string()),
            TimelineEntry::Refusal { .. } => {
                out.push("<div class=\"note\">The model declined to continue</div>".to_string())
            }
            // `changes`, `step`, `turn_end` and `reasoning` have no row in the page (`docs/06 §5.5`).
            _ => {}
        }
    }

    let stats = stats_block(&info.meta);
    let started: String = info.created.replace('T', " ").chars().take(16).collect();
    let head = format!(
        "<header><h1>{}</h1><div class=\"meta\">{} · {} · {} · started {}</div></header>{}",
        escape_html(&title),
        escape_html(&config.get("model").map_or_else(String::new, |value| text(Some(value)))),
        escape_html(
            &config
                .get("reasoning_effort")
                .map_or_else(String::new, |value| text(Some(value)))
        ),
        escape_html(&info.cwd),
        escape_html(&started),
        stats
    );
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
         <title>{} · Freehand</title><style>{CSS}</style></head><body><main>{head}{}{footer}</main></body></html>\n",
        escape_html(&title),
        out.join("\n")
    )
}

pub(crate) fn stats_block(meta: &Map<String, Value>) -> String {
    let mut out = String::from("<div class=\"stats\">");
    if meta.is_empty() {
        // `export.export_html`: the wrapper is always written, even when no meta.json gave it any rows.
        out.push_str("</div>");
        return out;
    }
    let input = int_or_zero(meta.get("input_tokens"));
    let cached = if input != 0 {
        format!(
            "{:.0}%",
            100.0 * int_or_zero(meta.get("cached_tokens")) as f64 / input as f64
        )
    } else {
        "–".to_string()
    };
    let cost_known = meta.get("cost_known").is_none_or(|value| py_truthy(Some(value)));
    let cost = if cost_known {
        format!(
            "{}${:.2}",
            if meta.get("auth").and_then(Value::as_str) == Some("chatgpt") {
                "≈"
            } else {
                ""
            },
            py_float(meta.get("cost_usd"))
        )
    } else {
        "unknown".to_string()
    };
    let label = if meta.get("auth").and_then(Value::as_str) == Some("chatgpt") {
        "Cost at API prices"
    } else {
        "Cost"
    };
    let rows = [
        ("Model calls", py_str_or(meta.get("model_calls"), "0")),
        ("Tool calls", py_str_or(meta.get("tool_calls"), "0")),
        ("Input tokens", thousands(input)),
        ("Cached", cached),
        ("Output tokens", thousands(int_or_zero(meta.get("output_tokens")))),
        (label, cost),
        ("Context edits", py_str_or(meta.get("transcript_edits"), "0")),
    ];
    for (key, value) in rows {
        out.push_str(&format!(
            "<div class=\"stat\"><b>{}</b>{}</div>",
            escape_html(&value),
            escape_html(key)
        ));
    }
    out.push_str("</div>");
    out
}

pub(crate) fn bash_entry(args: &Map<String, Value>, result: Option<&Map<String, Value>>) -> String {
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
    let mut lines = py_splitlines(bash_output(args, result).trim_end_matches('\n'));
    if lines.len() > MAX_OUTPUT_LINES {
        let half = MAX_OUTPUT_LINES / 2;
        let hidden = lines.len() - MAX_OUTPUT_LINES;
        let mut kept: Vec<String> = lines[..half].to_vec();
        kept.push(format!("… {hidden} lines …"));
        kept.extend_from_slice(&lines[lines.len() - half..]);
        lines = kept;
    }
    let first = py_splitlines(&command).first().cloned().unwrap_or_default();
    let mut body = format!("<pre class=\"out\"><code>$ {}</code></pre>", escape_html(&command));
    if !lines.is_empty() {
        body.push_str(&format!("<pre class=\"out\">{}</pre>", escape_html(&lines.join("\n"))));
    }
    tool_row(if ok { "" } else { "bad" }, "Bash", &first, &side, &body, false)
}

pub(crate) fn patch_entry(
    args: &Map<String, Value>,
    result: Option<&Map<String, Value>>,
    info: &SessionInfo,
) -> String {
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
    let arg = files
        .iter()
        .map(|file| relative_to_cwd(file, &info.cwd))
        .collect::<Vec<_>>()
        .join(", ");
    tool_row(
        if ok { "" } else { "bad" },
        "Edit",
        &arg,
        &format!("+{adds} −{dels}"),
        &body,
        false,
    )
}

pub(crate) fn view_entry(args: &Map<String, Value>, result: Option<&Map<String, Value>>, info: &SessionInfo) -> String {
    let path = result
        .and_then(|map| map.get("path"))
        .filter(|value| py_truthy(Some(value)))
        .or_else(|| args.get("path").filter(|value| py_truthy(Some(value))))
        .map_or_else(String::new, |value| text(Some(value)));
    let shown = py_path_str(&path);
    let ok = result
        .and_then(|map| map.get("ok"))
        .is_none_or(|value| !matches!(value, Value::Bool(false)));
    let body = if ok {
        image_tag(Path::new(&shown))
    } else {
        String::new()
    };
    tool_row(
        if ok { "" } else { "bad" },
        "View",
        &relative_to_cwd(&shown, &info.cwd),
        "",
        &body,
        false,
    )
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
    let model = py_str_or(config.get("model"), "None");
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
    for event in journal(dir) {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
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
                let path = text(event.get("output"));
                let body = read_text_universal(Path::new(&path)).unwrap_or_default();
                // `session.fork`: the first line of the file holds the command; only the body is shown.
                let body = body
                    .split_once('\n')
                    .map_or(String::new(), |(_, rest)| rest.to_string());
                let mut lines = py_splitlines(body.trim_end_matches('\n'));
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
