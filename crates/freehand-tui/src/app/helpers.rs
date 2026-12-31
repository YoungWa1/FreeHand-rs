//! Free helper functions shared by the app modules.

use super::*;

/// `ui.COMMANDS` in the order `/` lists them.
pub fn command_table() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for (_, group) in commands::COMMAND_GROUPS {
        for (name, about) in group.iter() {
            out.push((*name, *about));
        }
    }
    out
}

/// `ui.kfmt`：令牌数缩写（K/M）。
pub(super) fn kfmt_tokens(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{}", value.trunc() as i64)
    }
}

/// `ui.edit_note`：`"48.2K → ≈9.6K tokens (-80%)"`；无令牌数时用 items 数。
pub(super) fn edit_note(data: &Value) -> String {
    let t0 = data.get("tokens_before").and_then(Value::as_f64).unwrap_or(0.0);
    let t1 = data.get("tokens_after_est").and_then(Value::as_f64);
    let mut note = match t1 {
        Some(t1) if t0 != 0.0 => format!(
            "{} → ≈{} tokens ({:+.0}%)",
            kfmt_tokens(t0),
            kfmt_tokens(t1),
            100.0 * (t1 - t0) / t0
        ),
        _ => format!(
            "{} → {} items",
            data.get("before").and_then(Value::as_u64).unwrap_or(0),
            data.get("after").and_then(Value::as_u64).unwrap_or(0)
        ),
    };
    let images = data.get("images_after").and_then(Value::as_i64).unwrap_or(0)
        - data.get("images_before").and_then(Value::as_i64).unwrap_or(0);
    if images != 0 {
        note.push_str(&format!(
            " · {:+} image{}",
            images,
            if images.abs() != 1 { "s" } else { "" }
        ));
    }
    note
}

pub(super) fn event_kind(event: &Value) -> &str {
    event
        .get("type")
        .or_else(|| event.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The start of the word before *cursor*: skip spaces, then non-spaces.
pub(super) fn word_left(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut at = cursor.min(chars.len());
    while at > 0 && chars[at - 1].is_whitespace() {
        at -= 1;
    }
    while at > 0 && !chars[at - 1].is_whitespace() {
        at -= 1;
    }
    at
}

/// The end of the word after *cursor*: skip spaces, then non-spaces.
pub(super) fn word_right(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut at = cursor.min(chars.len());
    while at < chars.len() && chars[at].is_whitespace() {
        at += 1;
    }
    while at < chars.len() && !chars[at].is_whitespace() {
        at += 1;
    }
    at
}

/// `re.findall(r"\[Image #(\d+)\]", text)` as a compiled pattern.
pub(super) fn image_token_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[Image #(\d+)\]").expect("the image token regex is valid"))
}

/// `tui.InputArea._status_row` + `_clip_fragments`: remove OSC and non-SGR controls, keep SGR colours, expand tabs
/// to stops of four, and cut to *width* terminal cells.
pub fn status_line_row(line: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let line = line.rsplit('\r').next().unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut used = 0usize;
    let mut styled = false;
    let mut col = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\x1b' {
            // Strict state machine: only a complete `ESC [ [0-9;:]* m` survives. Any other ESC, control character or
            // final byte terminates and discards the current sequence, so a nested ESC can never be smuggled back out
            // (e.g. `ESC [ ESC # 8 m` would otherwise reassemble `ESC # 8`).
            let mut at = index + 1;
            match chars.get(at).copied() {
                Some('[') => {
                    at += 1;
                    let start = at;
                    while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == ';' || chars[at] == ':') {
                        at += 1;
                    }
                    match chars.get(at).copied() {
                        Some('m') => {
                            out.push_str("\x1b[");
                            out.extend(&chars[start..at]);
                            out.push('m');
                            styled = true;
                            index = at + 1;
                        }
                        Some(c) if ('\x40'..='\x7e').contains(&c) => {
                            // Another CSI final byte: discard the whole sequence.
                            index = at + 1;
                        }
                        _ => {
                            // ESC or control inside the sequence (or the line ends early): drop what was scanned and
                            // re-examine the offending character as the start of a fresh token.
                            index = at;
                        }
                    }
                }
                Some(']') => {
                    // OSC: skip through BEL or ST.
                    at += 1;
                    while at < chars.len() {
                        if chars[at] == '\x07' {
                            at += 1;
                            break;
                        }
                        if chars[at] == '\x1b' && chars.get(at + 1) == Some(&'\\') {
                            at += 2;
                            break;
                        }
                        at += 1;
                    }
                    index = at;
                }
                Some(_) => {
                    // Single-character ESC sequence (including `ESC ( B`): drop ESC and the next character.
                    index = (at + 1).min(chars.len());
                }
                None => {
                    index = at;
                }
            }
            continue;
        }
        if ch == '\t' {
            let spaces = 4 - (col % 4);
            for _ in 0..spaces {
                if used + 1 > width {
                    break;
                }
                out.push(' ');
                used += 1;
                col += 1;
            }
            index += 1;
            continue;
        }
        if (ch as u32) < 0x20 || ch == '\x7f' {
            index += 1;
            continue;
        }
        let cell = crate::log::cell_width(ch);
        if used + cell > width {
            break;
        }
        out.push(ch);
        used += cell;
        col += cell;
        index += 1;
    }
    if styled {
        out.push_str("\x1b[0m");
    }
    out
}

/// Reverse-video the selected cells of one input line, whose first character is *offset* in the whole input.
pub(super) fn input_selection(line: &str, offset: usize, selection: Option<(usize, usize)>) -> String {
    let Some((start, end)) = selection else {
        return line.to_string();
    };
    let chars: Vec<char> = line.chars().collect();
    let from = start.saturating_sub(offset).min(chars.len());
    let to = end.saturating_sub(offset).min(chars.len());
    if from >= to {
        return line.to_string();
    }
    let before: String = chars[..from].iter().collect();
    let middle: String = chars[from..to].iter().collect();
    let after: String = chars[to..].iter().collect();
    format!("{before}\u{1b}[7m{middle}\u{1b}[0m{after}")
}

/// Split `input` into visual rows of at most `available` display cells. Each row is `(text, global_start,
/// global_end)`, with character offsets into the whole input (newlines count as one character). Empty logical lines
/// still occupy a row so a caret on a blank line has somewhere visible to sit.
pub(super) fn wrap_input_rows(input: &str, available: usize) -> Vec<(String, usize, usize)> {
    let available = available.max(1);
    let mut rows = Vec::new();
    let mut offset = 0usize;
    for line in input.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            rows.push((String::new(), offset, offset));
        } else {
            let mut current = String::new();
            let mut start = 0usize;
            let mut used = 0usize;
            for (index, ch) in chars.iter().enumerate() {
                let cell = crate::log::cell_width(*ch);
                if !current.is_empty() && used.saturating_add(cell) > available {
                    rows.push((std::mem::take(&mut current), offset + start, offset + index));
                    start = index;
                    used = 0;
                }
                current.push(*ch);
                used = used.saturating_add(cell);
            }
            if !current.is_empty() {
                rows.push((current, offset + start, offset + chars.len()));
            }
        }
        offset += chars.len() + 1;
    }
    if rows.is_empty() {
        rows.push((String::new(), 0, 0));
    }
    rows
}

/// What one rendered line means to the colour layer, and so which palette role paints it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineRole {
    /// A code-fence delimiter: the `rule` colour, and it flips the fence state.
    Rule,
    /// Inside a fence (or a diff): handed to [`crate::theme::highlight`] instead of a whole-line role.
    Code,
    /// A whole-line palette role.
    Role(&'static str),
}

/// Classify one rendered log line. Pure so the block-colour rules can be read (and tested) without an `App`:
///
/// * the fence delimiters are `rule`, and toggle the fence state; lines inside are syntax-highlighted;
/// * the person's input line (` › …`) is `accent`;
/// * a result marker anywhere in the line paints the whole line: `[stopped]` is `warn`, `[killed …]` and a non-zero
///   `[exit N, …]` are `err`, `[exit 0, …]` is `ok`;
/// * the harness and tool-block furniture — the `●` header dot, `[harness]` notes, horizontal rules, the `│`/`├─`/`╰─`
///   gutters and `…` elision hints — is `dim`;
/// * everything else is the ordinary `text` colour.
pub(super) fn classify_line(line: &str, in_fence: &mut bool) -> LineRole {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        *in_fence = !*in_fence;
        return LineRole::Rule;
    }
    if *in_fence {
        return LineRole::Code;
    }
    if line.starts_with(" › ") || trimmed.starts_with("› ") {
        return LineRole::Role("accent");
    }
    if trimmed.contains(crate::render::STOPPED) {
        return LineRole::Role("warn");
    }
    if trimmed.contains("[killed") {
        return LineRole::Role("err");
    }
    if let Some(rest) = trimmed.split_once("[exit ").map(|(_, rest)| rest) {
        let code = rest.split(',').next().unwrap_or("").trim();
        return LineRole::Role(if code == "0" { "ok" } else { "err" });
    }
    if trimmed.starts_with(crate::render::DOT)
        || trimmed.starts_with("[harness]")
        || trimmed.starts_with('─')
        || trimmed.starts_with('│')
        || trimmed.starts_with('├')
        || trimmed.starts_with('╰')
        || trimmed.starts_with('…')
    {
        return LineRole::Role("dim");
    }
    LineRole::Role("text")
}

/// Paint one rendered log line with `palette`, tracking the code-fence state across the run.
pub(super) fn painted_line(palette: &[(&str, &str)], line: &str, in_fence: &mut bool) -> String {
    match classify_line(line, in_fence) {
        LineRole::Rule => crate::theme::paint(palette, "rule", line),
        LineRole::Code => crate::theme::highlight(palette, line),
        LineRole::Role(role) => crate::theme::paint(palette, role, line),
    }
}
