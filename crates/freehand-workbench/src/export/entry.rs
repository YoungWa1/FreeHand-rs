use super::*;

// ---------------------------------------------------------------------------------------------------------------
// The file name (`server.Handler.get`).

/// `freehand-{title}.{md|html}`: the title cleaned of what a file name cannot hold, 80 characters at most.
pub fn filename(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if title.is_empty() { dir_name } else { title };
    format!("freehand-{effective}.{extension}")
}

/// `server.Handler.get`: the title as a file name can hold it. Empty when the session has no title.
pub(crate) fn file_title(dir: &Path) -> String {
    let raw = session_info(dir).title;
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (ch as u32) < 0x20 {
            continue;
        }
        cleaned.push(ch);
    }
    let mut spaced = String::with_capacity(cleaned.len());
    let mut in_run = false;
    for ch in cleaned.chars() {
        if is_re_space(ch) || ch == '.' {
            if !in_run {
                spaced.push('-');
                in_run = true;
            }
        } else {
            spaced.push(ch);
            in_run = false;
        }
    }
    spaced.trim_matches(['-', '_']).chars().take(80).collect()
}

/// `server.Handler.get`: the ASCII-only spelling for browsers that ignore `filename*`.
pub fn filename_ascii(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let plain: String = title
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect();
    let plain = plain.trim_matches(['-', '_']);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if plain.is_empty() { dir_name } else { plain.to_string() };
    format!("freehand-{effective}.{extension}")
}

/// `server.Handler.get`: the UTF-8 percent-encoded name, and the whole `Content-Disposition` value.
pub fn content_disposition(dir: &Path, format: &str) -> String {
    let extension = if format == "md" { "md" } else { "html" };
    let title = file_title(dir);
    let dir_name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let effective = if title.is_empty() { dir_name } else { title };
    let wide = quote(&format!("freehand-{effective}.{extension}"));
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{wide}",
        filename_ascii(dir, format)
    )
}

/// `urllib.parse.quote(s, safe="")`: letters, digits and `_.-~` stay, everything else is `%XX` of its UTF-8 bytes.
pub fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// The entry point the HTTP handler calls.

/// The exported document (`format` is `"md"` or `"html"`) and the filename the runtime would offer.
pub fn render(session: &Path, format: &str) -> Result<(String, String), ExtrasError> {
    render_at(session, format, LocalTime::now())
}

/// [`render`] with the footer's clock pinned.
pub fn render_at(session: &Path, format: &str, now: LocalTime) -> Result<(String, String), ExtrasError> {
    // The HTTP handler finds the session before it exports (`server.Hub.folder`), so this is the one refusal the
    // export itself has to make: a folder that does not exist has no conversation to show.
    if !session.is_dir() {
        return Err(ExtrasError::NotFound(format!("no session at {}", session.display())));
    }
    let content = if format == "md" {
        export_markdown(session)
    } else {
        export_html_at(session, now)
    };
    Ok((content, filename(session, format)))
}

