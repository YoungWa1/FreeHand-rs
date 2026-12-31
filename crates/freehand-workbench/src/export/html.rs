use super::*;

// ---------------------------------------------------------------------------------------------------------------
// The HTML document (`export.store_image`).

/// `export.LIGHT` / `export.DARK`: the page's colours are the app's (`web/app.css`), in upstream's order.
///
/// The palette is a list of pairs rather than a map so the custom properties come out in the same order on every
/// build, exactly as the Python dict literal's insertion order does.
pub const LIGHT: &[(&str, &str)] = &[
    ("bg", "#ffffff"),
    ("side", "#f7f7f8"),
    ("ink", "#18181b"),
    ("soft", "#3f3f46"),
    ("muted", "#5c5c65"),
    ("faint", "#6e6e77"),
    ("hair", "#e4e4e7"),
    ("codebg", "#f6f6f7"),
    ("red", "#dc2626"),
    ("ok", "#16803c"),
    ("link", "#007387"),
    ("syntax-keyword", "#a33b75"),
    ("syntax-string", "#26734d"),
    ("syntax-number", "#956218"),
    ("syntax-function", "#6550ad"),
    ("syntax-type", "#28618b"),
];

/// `export.DARK`.
pub const DARK: &[(&str, &str)] = &[
    ("bg", "#0f0f11"),
    ("side", "#141417"),
    ("ink", "#ededef"),
    ("soft", "#c9c9cf"),
    ("muted", "#a4a4ad"),
    ("faint", "#84848f"),
    ("hair", "#27272d"),
    ("codebg", "#151518"),
    ("red", "#f87171"),
    ("ok", "#4ade80"),
    ("link", "#0096af"),
    ("syntax-keyword", "#e5a0cb"),
    ("syntax-string", "#8bc7a3"),
    ("syntax-number", "#d7b87a"),
    ("syntax-function", "#baa7ed"),
    ("syntax-type", "#89bddd"),
];

/// `export._vars`: one palette as the CSS custom properties a rule sets, space-separated.
pub fn vars(palette: &[(&str, &str)]) -> String {
    palette
        .iter()
        .map(|(name, value)| format!("--{name}:{value};"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `export.CSS`: the stylesheet, built from the two palettes and the rules below.
pub fn css() -> String {
    format!(
        ":root {{ color-scheme:light dark; {} }}\n\
         @media (prefers-color-scheme: dark) {{ :root {{ {} }} }}\n\n{CSS_BODY}",
        vars(LIGHT),
        vars(DARK)
    )
}

/// The rules of `export.CSS` after the two palettes (`docs/06-impl-extras.md` §1.9).
const CSS_BODY: &str = r#"* { box-sizing:border-box; }
body { margin:0; background:var(--bg); color:var(--ink); overflow-wrap:break-word; font:14px/1.65 -apple-system,
  BlinkMacSystemFont,"Segoe UI","Helvetica Neue","PingFang SC","Hiragino Sans GB","Microsoft YaHei",sans-serif; }
main { max-width:808px; margin:0 auto; padding:48px 24px 64px; }
a { color:var(--link); text-decoration:none; } a:hover { text-decoration:underline; text-underline-offset:2px; }
header { padding-bottom:20px; margin-bottom:32px; border-bottom:1px solid var(--hair); }
header h1 { font-size:20px; font-weight:600; line-height:1.35; letter-spacing:-.01em; margin:0 0 8px; }
.meta { color:var(--muted); font-size:13px; line-height:1.6; font-variant-numeric:tabular-nums; }
.meta + .meta { color:var(--faint); }
.entry { margin:16px 0; }
.mine { display:flex; flex-direction:column; align-items:flex-end; }
.entry:not(.mine) + .mine { margin-top:40px; }
.you { max-width:80%; background:color-mix(in srgb, var(--ink) 7%, var(--bg)); border-radius:16px; padding:8px 14px;
  white-space:pre-wrap; overflow-wrap:anywhere; }
.you:empty { display:none; }
.mine img.att { max-width:80%; }
@media (max-width:600px) { .you, .mine img.att { max-width:92%; } }
.label { font-size:12px; color:var(--faint); margin-bottom:4px; }
code, pre { font-family:ui-monospace,"SF Mono",Menlo,Consolas,"Liberation Mono",monospace; }
.reply > :first-child { margin-top:0; } .reply > :last-child { margin-bottom:0; }
.reply :is(h1,h2,h3,h4) { font-weight:600; line-height:1.35; margin:20px 0 8px; }
.reply h1 { font-size:1.4em; } .reply h2 { font-size:1.2em; } .reply h3 { font-size:1.08em; }
.reply h4 { font-size:1em; }
.reply p { margin:10px 0; } .reply :is(ul,ol) { margin:10px 0; padding-left:24px; } .reply li { margin:4px 0; }
.reply blockquote { margin:10px 0; padding-left:14px; border-left:2px solid var(--hair); color:var(--muted); }
.reply hr { border:0; border-top:1px solid var(--hair); margin:18px 0; }
.reply :not(pre) > code { font-size:.88em; border-radius:6px; padding:1.5px 5px;
  background:color-mix(in srgb, var(--ink) 6.5%, transparent); }
.reply table { display:block; overflow-x:auto; border-collapse:collapse; font-size:13px; margin:12px 0; }
.reply :is(th,td) { border-bottom:1px solid var(--hair); padding:6px 16px 6px 0; text-align:left; vertical-align:top; }
.reply th { font-weight:600; color:var(--muted); font-size:12px; white-space:nowrap; }
.code { margin:12px 0; border:1px solid var(--hair); border-radius:12px; background:var(--codebg); overflow:hidden; }
.code .lang { padding:7px 14px 0; font-size:12px; color:var(--muted); }
.code pre { margin:0; padding:10px 14px 12px; overflow-x:auto; font-size:13px; line-height:1.6; }
.code .lang + pre { padding-top:4px; }
summary { cursor:pointer; list-style:none; } summary::-webkit-details-marker { display:none; }
summary::after { content:"›"; color:var(--faint); transition:transform .12s; }
details[open] > summary::after { transform:rotate(90deg); }
summary:focus-visible { outline:2px solid var(--link); outline-offset:2px; border-radius:6px; }
.work > summary { display:inline-flex; gap:8px; font-size:13px; color:var(--muted); padding:2px 0; }
.work > summary span + span::before { content:"·"; margin-right:8px; color:var(--faint); }
.work > summary:hover, .tool > summary:hover { color:var(--ink); }
.work > .steps { margin:8px 0 24px; padding-left:16px; border-left:1px solid var(--hair); }
.work > .steps > .entry { margin:12px 0; } .work > .steps > .entry:has(> .tool) { margin:2px 0; }
.tool > summary { display:flex; gap:8px; align-items:baseline; padding:3px 0; font-size:13px; color:var(--soft); }
.tool .name { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; min-width:0; }
.tool .name code { font-size:12px; }
.tool .side { color:var(--faint); font-size:12px; white-space:nowrap; font-variant-numeric:tabular-nums; }
.tool .side.bad { color:var(--red); }
.tool .body { padding:4px 0 10px; }
.tool .body pre.out:first-child { background:none; border-color:transparent; padding:0; color:var(--soft); }
pre.out { margin:8px 0 0; padding:9px 12px; background:var(--codebg); border:1px solid var(--hair); border-radius:8px;
  font-size:12px; line-height:1.55; white-space:pre-wrap; overflow-wrap:anywhere; color:var(--muted); }
.diff { font:12px/1.6 ui-monospace,"SF Mono",Menlo,Consolas,monospace; overflow-x:auto; margin-top:8px; padding:6px 0;
  border:1px solid var(--hair); border-radius:8px; }
.diff div { white-space:pre; padding:0 12px; min-width:max-content; }
.diff .a { background:color-mix(in srgb, var(--ok) 14%, transparent); }
.diff .d { background:color-mix(in srgb, var(--red) 14%, transparent); }
.diff .f { color:var(--faint); }
.t-k { color:var(--syntax-keyword); } .t-s { color:var(--syntax-string); } .t-n { color:var(--syntax-number); }
.t-f { color:var(--syntax-function); } .t-t { color:var(--syntax-type); }
.t-c { color:var(--muted); font-style:italic; }
.note { color:var(--faint); font-size:12px; margin:16px 0; }
.done { border-left:2px solid var(--ok); padding-left:14px; }
img.att { max-width:100%; border-radius:8px; border:1px solid var(--hair); margin-top:8px; display:block; }
footer { color:var(--faint); font-size:12px; margin-top:56px; padding-top:16px; border-top:1px solid var(--hair); }
"#;

/// `export.HIGHLIGHT_LIMIT`: a pasted log is not worth a lexer's time (the lexer itself is a deviation, see
/// [`code_html`]).
pub const HIGHLIGHT_LIMIT: usize = 60_000;

/// `export._code`: code as HTML, coloured by the same few roles the app colours.
///
/// Deliberate deviation (`docs/06-impl-extras.md` §1.9, `docs/18`): upstream colours with `pygments` (a
/// third-party dependency this port does not take), so the text is escaped and no `t-*` span is written. The
/// `.t-k`/`.t-c`/… rules stay in the stylesheet, and a page the Python runtime wrote still renders its colours.
pub fn code_html(text: &str, _language: &str) -> String {
    escape_html(text)
}

/// `export._fence`: a fenced or indented code block as the app draws one — an optional language label and the code.
pub fn code_block_html(info: &str, content: &str) -> String {
    let name = info.split_whitespace().next().unwrap_or("");
    let label = if name.is_empty() {
        String::new()
    } else {
        format!("<div class=\"lang\">{}</div>", escape_html(name))
    };
    format!(
        "<div class=\"code\">{label}<pre><code>{}</code></pre></div>\n",
        code_html(content.trim_end_matches('\n'), name)
    )
}

/// `export._img`: a path as a `data:` URI, or `""` when it cannot be shown.
pub fn image_tag(path: &Path) -> String {
    let Ok(data) = std::fs::read(path) else {
        return String::new();
    };
    let mime = image_mime(&data);
    if mime.is_empty() || data.len() > MAX_IMAGE_BYTES {
        return String::new();
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!(
        "<img class=\"att\" alt=\"{}\" src=\"data:{mime};base64,{}\">",
        escape_html(&name),
        base64_encode(&data)
    )
}

/// `export._tool`: one step — what it was for, or the command itself (`code`) when the model did not say.
pub fn tool_step(name: &str, side: &str, body: &str, bad: bool, code: bool) -> String {
    let words = if code {
        format!("<code>{}</code>", escape_html(name))
    } else {
        escape_html(name)
    };
    format!(
        "<details class=\"tool\"><summary><span class=\"name\">{words}</span>\
         <span class=\"side{}\">{}</span></summary><div class=\"body\">{body}</div></details>",
        if bad { " bad" } else { "" },
        escape_html(side)
    )
}

/// One piece of a turn: how it is labelled in the fold, and its HTML (`export.export_html`'s `step`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnItem {
    pub kind: &'static str,
    pub html: String,
}

/// `export._folded`: a turn as the app shows it — everything up to its last step in one line, then the reply.
///
/// With no reply after the work, the work is all there is to read, and stays open.
pub fn folded_turn(turn: &[TurnItem], took: f64) -> Vec<String> {
    let last = turn.iter().rposition(|item| matches!(item.kind, "step" | "failed"));
    let Some(last) = last else {
        return turn.iter().map(|item| item.html.clone()).collect();
    };
    let steps = turn
        .iter()
        .filter(|item| matches!(item.kind, "step" | "failed"))
        .count();
    let failed = turn.iter().filter(|item| item.kind == "failed").count();
    let open = if turn[last + 1..].iter().any(|item| item.kind == "reply") {
        ""
    } else {
        " open"
    };
    let took_label = if took >= 1.0 {
        format!("Worked for {}", duration(took))
    } else {
        "Worked".to_string()
    };
    let mut label = format!(
        "<span>{took_label}</span><span>{steps} step{}</span>",
        if steps == 1 { "" } else { "s" }
    );
    if failed > 0 {
        label.push_str(&format!("<span>{failed} failed</span>"));
    }
    let inside: String = turn[..=last]
        .iter()
        .map(|item| item.html.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = vec![format!(
        "<details class=\"entry work\"{open}><summary>{label}</summary><div class=\"steps\">{inside}</div></details>"
    )];
    out.extend(turn[last + 1..].iter().map(|item| item.html.clone()));
    out
}

/// `tui.duration`: whole seconds, then minutes and hours. The same call the app's own fold makes, so a turn's
/// "Worked for" reads the same in the page as in the terminal.
pub fn duration(seconds: f64) -> String {
    let s = seconds as i64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    }
}

/// `export._tool`: a patch as coloured rows; a blank line keeps a space so the row has height.
pub fn diff_html(patch: &str) -> String {
    let mut rows = String::new();
    for line in py_splitlines(patch) {
        if line == "*** Begin Patch" || line == "*** End Patch" {
            continue;
        }
        let class = if line.starts_with("***") || line.starts_with("@@") {
            "f"
        } else if line.starts_with('+') {
            "a"
        } else if line.starts_with('-') {
            "d"
        } else {
            ""
        };
        let escaped = escape_html(&line);
        rows.push_str(&format!(
            "<div class=\"{class}\">{}</div>",
            if escaped.is_empty() { " " } else { &escaped }
        ));
    }
    format!("<div class=\"diff\">{rows}</div>")
}

// ---------------------------------------------------------------------------------------------------------------
// Session metadata: `session.info()` without the terminal interface.

pub(crate) struct SessionInfo {
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) created: String,
    pub(crate) meta: Map<String, Value>,
    pub(crate) dir: PathBuf,
}

pub(crate) fn read_json_object(path: &Path) -> Map<String, Value> {
    let Ok(body) = freehand_core::fsutil::read_text(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&body) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// `session.sync_catalog`: `session.json` plus the derived title.
pub(crate) fn session_info(dir: &Path) -> SessionInfo {
    let data = read_json_object(&dir.join("session.json"));
    let meta = read_json_object(&dir.join(".state").join("meta.json"));
    let title = match data.get("title").filter(|value| py_truthy(Some(value))) {
        Some(value) => py_str_value(value),
        None => first_user_text(dir),
    };
    SessionInfo {
        title,
        cwd: text(data.get("cwd")),
        created: text(data.get("created")),
        meta,
        dir: dir.to_path_buf(),
    }
}

/// Whether the export may read `path`: it must resolve inside the session's own `images/`, `log/` (which holds
/// `log/outputs/` and older command logs) or working folder. Anything else is shown as text, never read.
pub(crate) fn readable_in_session(path: &Path, dir: &Path, cwd: &str) -> bool {
    let cwd_path = if cwd.is_empty() {
        None
    } else {
        let candidate = PathBuf::from(py_path_str(cwd));
        candidate.is_absolute().then_some(candidate)
    };
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(base) = &cwd_path {
        base.join(path)
    } else {
        return false;
    };
    let Ok(target) = std::fs::canonicalize(&candidate) else {
        return false;
    };
    let target = freehand_core::paths::strip_verbatim_path(&target);
    let mut roots = vec![dir.join("images"), dir.join("log")];
    if let Some(base) = cwd_path {
        roots.push(base);
    }
    roots.iter().any(|root| {
        std::fs::canonicalize(root)
            .map(|resolved| freehand_core::paths::strip_verbatim_path(&resolved))
            .map(|resolved| target.starts_with(&resolved))
            .unwrap_or(false)
    })
}

/// `session.sync_catalog`: the person's first words, without the context block.
pub(crate) fn first_user_text(dir: &Path) -> String {
    let Ok(body) = freehand_core::fsutil::read_text(dir.join("transcript.json")) else {
        return String::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&body) else {
        return String::new();
    };
    let Some(Value::Array(items)) = data.get("items") else {
        return String::new();
    };
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let content = item.get("content").cloned().unwrap_or(Value::Null);
        let words = match &content {
            Value::String(words) => words.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part.as_object())
                .map(|part| py_str_or(part.get("text"), ""))
                .collect(),
            _ => String::new(),
        };
        if py_strip(&words).is_empty() {
            return String::new();
        }
        let tail = words
            .rsplit_once("</context>")
            .map_or(words.as_str(), |(_, after)| after);
        let line = py_splitlines(&py_strip(tail)).first().cloned().unwrap_or_default();
        return clip_title(&line, 80);
    }
    String::new()
}

pub fn clip_title(line: &str, limit: usize) -> String {
    // One implementation (`freehand_session::store::clip_title_with_limit`) so the export and the sidebar
    // cannot disagree on where a long first line is cut.
    freehand_session::store::clip_title_with_limit(line, limit)
}

/// `export.export_html`: a path as the person reads it, relative to the session's folder when it is inside it.
pub(crate) fn relative_to_cwd(path: &str, cwd: &str) -> String {
    let shown = py_path_str(path);
    let candidate = Path::new(&shown);
    if !candidate.is_absolute() {
        return path.to_string();
    }
    let base = if cwd.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(py_path_str(cwd))
    };
    if !base.is_absolute() {
        return path.to_string();
    }
    match candidate.strip_prefix(&base) {
        Ok(rest) => py_path_str(&rest.to_string_lossy()),
        Err(_) => path.to_string(),
    }
}

/// `str(Path(s))`: Windows spells separators `\` and an empty string is `.`.
pub(crate) fn py_path_str(path: &str) -> String {
    let replaced = if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_string()
    };
    if replaced.is_empty() {
        ".".to_string()
    } else {
        replaced
    }
}
