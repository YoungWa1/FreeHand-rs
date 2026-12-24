use super::*;

// ---------------------------------------------------------------------------------------------------------------
// The HTML document (`export.store_image`).

/// `export.store_image`: the stylesheet, byte for byte (a golden file in the tests).
pub const CSS: &str = r#"
:root { --bg:#ffffff; --fg:#1f2328; --dim:#6e7781; --card:#f6f8fa; --line:#d8dee4; --accent:#0e8a7e; --ok:#1a7f37;
  --err:#cf222e; --add:#dafbe1; --del:#ffebe9; --code:#eff1f3; --you:#eef6f5; }
@media (prefers-color-scheme: dark) { :root { --bg:#0d1117; --fg:#e6edf3; --dim:#8b949e; --card:#161b22; --line:#30363d;
  --accent:#4fd1c5; --ok:#4eba65; --err:#ff6b6b; --add:#12301d; --del:#3d1a20; --code:#1f242c; --you:#122624; } }
* { box-sizing:border-box; }
body { margin:0; background:var(--bg); color:var(--fg); font:15px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",
  Helvetica,Arial,sans-serif; }
main { max-width:880px; margin:0 auto; padding:40px 20px 80px; }
header h1 { font-size:24px; line-height:1.3; margin:0 0 8px; }
.meta { color:var(--dim); font-size:13px; }
.stats { display:flex; flex-wrap:wrap; gap:8px; margin:16px 0 32px; }
.stat { background:var(--card); border:1px solid var(--line); border-radius:8px; padding:6px 12px; font-size:13px; }
.stat b { display:block; font-size:16px; }
.entry { margin:18px 0; }
.you { background:var(--you); border-left:3px solid var(--accent); border-radius:6px; padding:10px 14px;
  white-space:pre-wrap; overflow-wrap:anywhere; }
.label { font-size:12px; color:var(--dim); text-transform:uppercase; letter-spacing:.04em; margin-bottom:4px; }
.reply > :first-child { margin-top:0; } .reply > :last-child { margin-bottom:0; }
.reply pre, pre.out { background:var(--code); border-radius:6px; padding:10px 12px; overflow-x:auto; font-size:13px;
  line-height:1.45; }
code { font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace; font-size:.92em; }
.reply :not(pre) > code { background:var(--code); padding:1px 5px; border-radius:4px; }
.reply table { border-collapse:collapse; } .reply td, .reply th { border:1px solid var(--line); padding:4px 10px; }
details.tool { border:1px solid var(--line); border-radius:8px; background:var(--card); }
details.tool > summary { cursor:pointer; padding:8px 12px; list-style:none; display:flex; gap:8px; align-items:baseline;
  font-size:14px; }
details.tool > summary::-webkit-details-marker { display:none; }
details.tool[open] > summary { border-bottom:1px solid var(--line); }
.dot { color:var(--ok); } .bad .dot { color:var(--err); }
.name { font-weight:600; } .arg { font-family:ui-monospace,Menlo,monospace; font-size:13px; overflow:hidden;
  text-overflow:ellipsis; white-space:nowrap; flex:1; min-width:0; } .side { color:var(--dim); font-size:12px; white-space:nowrap; }
details.tool .body { padding:4px 12px 12px; }
pre.out { margin:8px 0 0; white-space:pre-wrap; overflow-wrap:anywhere; }
.diff { font-family:ui-monospace,Menlo,monospace; font-size:13px; line-height:1.45; overflow-x:auto; margin-top:8px; }
.diff div { white-space:pre; padding:0 8px; } .diff .a { background:var(--add); } .diff .d { background:var(--del); }
.diff .f { color:var(--dim); padding-top:6px; }
.note { color:var(--dim); font-size:13px; text-align:center; margin:22px 0; }
.note::before, .note::after { content:"—"; margin:0 8px; color:var(--line); }
.done { border-left:3px solid var(--ok); padding:2px 14px; }
img.att { max-width:100%; border-radius:6px; border:1px solid var(--line); margin-top:8px; display:block; }
footer { color:var(--dim); font-size:12px; margin-top:48px; text-align:center; }
"#;

/// `export.CSS`: an attached image as a `data:` URI, or `""` when it cannot be shown.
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

/// `export._img`: one `<details>` tool row.
pub fn tool_row(class: &str, name: &str, arg: &str, side: &str, body: &str, open: bool) -> String {
    format!(
        "<details class=\"tool {class}\"{}><summary><span class=\"dot\">●</span>\
         <span class=\"name\">{}</span><span class=\"arg\">{}</span><span class=\"side\">{}</span></summary>\
         <div class=\"body\">{body}</div></details>",
        if open { " open" } else { "" },
        escape_html(name),
        escape_html(arg),
        escape_html(side)
    )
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
}

pub(crate) fn read_json_object(path: &Path) -> Map<String, Value> {
    let Ok(body) = std::fs::read_to_string(path) else {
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
    }
}

/// `session.sync_catalog`: the person's first words, without the context block.
pub(crate) fn first_user_text(dir: &Path) -> String {
    let Ok(body) = std::fs::read_to_string(dir.join("transcript.json")) else {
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

