//! The commonmark subset `_md()` renders for exported sessions (the markdown-it shapes upstream emits).
//! Split out of `export.rs`; the renderer is self-contained apart from `escape_html` and the Python
//! string helpers it imports from its parent.

use super::*;

// ---------------------------------------------------------------------------------------------------------------
// `_md()`: a commonmark renderer producing the tags markdown-it produces for the shapes an export emits.

/// `export._md`: markdown to HTML with markdown-it's commonmark + table + strikethrough settings.
// Recursion caps (F52): model output can nest block quotes or link labels thousands deep; beyond these limits the
// nested content is emitted as plain text instead of overflowing the stack.
const MAX_BLOCK_DEPTH: usize = 128;
const MAX_INLINE_DEPTH: usize = 64;

std::thread_local! {
    static BLOCK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct DepthGuard(&'static std::thread::LocalKey<std::cell::Cell<usize>>);

impl DepthGuard {
    fn enter(key: &'static std::thread::LocalKey<std::cell::Cell<usize>>, limit: usize) -> Option<Self> {
        let allowed = key.with(|cell| {
            let depth = cell.get();
            if depth >= limit {
                false
            } else {
                cell.set(depth + 1);
                true
            }
        });
        allowed.then_some(DepthGuard(key))
    }
}

impl Drop for DepthGuard {
    fn drop(&mut self) {
        self.0.with(|cell| cell.set(cell.get().saturating_sub(1)));
    }
}

pub fn markdown_to_html(text: &str) -> String {
    let lines = py_splitlines(text);
    let mut out = String::new();
    render_blocks(&lines, &mut out, false);
    out
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|ch| *ch == ' ').count()
}

fn strip_indent(line: &str, count: usize) -> String {
    line.chars().skip(count).collect()
}

fn render_blocks(lines: &[String], out: &mut String, tight: bool) {
    let Some(_depth) = DepthGuard::enter(&BLOCK_DEPTH, MAX_BLOCK_DEPTH) else {
        // Too deep: emit the remaining lines as plain escaped text.
        for line in lines {
            out.push_str(&escape_html(line));
            out.push(' ');
        }
        return;
    };
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            index += 1;
            continue;
        }
        if let Some((html, next)) = fenced_code(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = indented_code(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((level, content)) = atx_heading(line) {
            out.push_str(&format!("<h{level}>{}</h{level}>\n", inline(&content)));
            index += 1;
            continue;
        }
        if is_hr(line) {
            out.push_str("<hr />\n");
            index += 1;
            continue;
        }
        if line.trim_start().starts_with('>') {
            let (html, next) = block_quote(lines, index);
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = table(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = list_block(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        if let Some((html, next)) = setext_heading(lines, index) {
            out.push_str(&html);
            index = next;
            continue;
        }
        let (html, next) = paragraph(lines, index, tight);
        out.push_str(&html);
        index = next;
    }
}

fn fenced_code(lines: &[String], start: usize) -> Option<(String, usize)> {
    let line = &lines[start];
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let marker = line[indent..].chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = line[indent..].chars().take_while(|ch| *ch == marker).count();
    if run < 3 {
        return None;
    }
    let info = line[indent + run..].trim().to_string();
    let mut body: Vec<String> = Vec::new();
    let mut index = start + 1;
    while index < lines.len() {
        let candidate = &lines[index];
        let candidate_indent = leading_spaces(candidate);
        let trimmed = strip_indent(candidate, candidate_indent);
        let closing = trimmed.chars().take_while(|ch| *ch == marker).count();
        if candidate_indent <= 3 && closing >= run && trimmed[closing..].trim().is_empty() {
            index += 1;
            break;
        }
        body.push(strip_indent(candidate, candidate_indent.min(indent)));
        index += 1;
    }
    let joined = body.join("\n");
    let joined = if body.is_empty() {
        String::new()
    } else {
        format!("{joined}\n")
    };
    // `export._fence` (0.2.0): the block is drawn as the app draws one — an optional language label and the code —
    // instead of markdown-it's `<pre><code class="language-x">`.
    Some((code_block_html(&info, &joined), index))
}

fn indented_code(lines: &[String], start: usize) -> Option<(String, usize)> {
    if leading_spaces(&lines[start]) < 4 {
        return None;
    }
    let mut body: Vec<String> = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            body.push(String::new());
            index += 1;
            continue;
        }
        if leading_spaces(line) < 4 {
            break;
        }
        body.push(strip_indent(line, 4));
        index += 1;
    }
    while body.last().is_some_and(|line| line.is_empty()) {
        body.pop();
    }
    let joined = format!("{}\n", body.join("\n"));
    // `export._fence` is the render rule for `code_block` too: an indented block has no language, so no label.
    Some((code_block_html("", &joined), index))
}

fn atx_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut content = rest.trim().to_string();
    let stripped = content.trim_end_matches('#');
    if stripped.len() < content.len() && (stripped.is_empty() || stripped.ends_with(' ')) {
        content = stripped.trim_end().to_string();
    }
    Some((hashes, content))
}

fn is_hr(line: &str) -> bool {
    let trimmed: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    if trimmed.len() < 3 {
        return false;
    }
    let marker = trimmed.chars().next().unwrap_or(' ');
    matches!(marker, '-' | '*' | '_') && trimmed.chars().all(|ch| ch == marker)
}

fn setext_heading(lines: &[String], start: usize) -> Option<(String, usize)> {
    let next = lines.get(start + 1)?;
    let marker: String = next.chars().filter(|ch| !ch.is_whitespace()).collect();
    let level = if !marker.is_empty() && marker.chars().all(|ch| ch == '=') {
        1
    } else if !marker.is_empty() && marker.chars().all(|ch| ch == '-') {
        2
    } else {
        return None;
    };
    Some((
        format!("<h{level}>{}</h{level}>\n", inline(lines[start].trim())),
        start + 2,
    ))
}

fn block_quote(lines: &[String], start: usize) -> (String, usize) {
    let mut inner: Vec<String> = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let line = &lines[index];
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            inner.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            index += 1;
        } else if !is_blank(line) {
            inner.push(line.clone());
            index += 1;
        } else {
            break;
        }
    }
    let mut body = String::new();
    render_blocks(&inner, &mut body, false);
    (format!("<blockquote>\n{body}</blockquote>\n"), index)
}

fn split_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            if ch != '|' {
                current.push('\\');
            }
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current = String::new();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn table(lines: &[String], start: usize) -> Option<(String, usize)> {
    if !lines[start].contains('|') {
        return None;
    }
    let header = split_row(&lines[start]);
    let separator = split_row(lines.get(start + 1)?);
    if header.len() != separator.len() {
        return None;
    }
    let mut aligns: Vec<&str> = Vec::new();
    for cell in &separator {
        let cell = cell.trim();
        let left = cell.starts_with(':');
        let right = cell.ends_with(':');
        let body = cell.trim_matches(':');
        if body.is_empty() || !body.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => "center",
            (true, false) => "left",
            (false, true) => "right",
            (false, false) => "",
        });
    }
    let mut out = String::from("<table>\n<thead>\n");
    out.push_str(&table_row(&header, &aligns, "th"));
    out.push_str("</thead>\n");
    let mut index = start + 2;
    let mut body = String::new();
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) || !line.contains('|') {
            break;
        }
        body.push_str(&table_row(&split_row(line), &aligns, "td"));
        index += 1;
    }
    if !body.is_empty() {
        out.push_str("<tbody>\n");
        out.push_str(&body);
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n");
    Some((out, index))
}

fn table_row(cells: &[String], aligns: &[&str], tag: &str) -> String {
    let mut row = String::from("<tr>\n");
    for (index, cell) in cells.iter().enumerate() {
        let align = aligns.get(index).copied().unwrap_or("");
        let style = if align.is_empty() {
            String::new()
        } else {
            format!(" style=\"text-align:{align}\"")
        };
        row.push_str(&format!("<{tag}{style}>{}</{tag}>\n", inline(cell)));
    }
    row.push_str("</tr>\n");
    row
}

struct ListMarker {
    ordered: bool,
    start: u64,
    indent: usize,
    content_start: usize,
}

fn list_marker(line: &str) -> Option<ListMarker> {
    let indent = leading_spaces(line);
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let chars: Vec<char> = rest.chars().collect();
    if chars.is_empty() {
        return None;
    }
    if matches!(chars[0], '-' | '+' | '*') {
        if chars.len() > 1 && chars[1] == ' ' {
            return Some(ListMarker {
                ordered: false,
                start: 1,
                indent,
                content_start: indent + 2,
            });
        }
        return None;
    }
    let digits = chars.iter().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 || digits > 9 || chars.len() < digits + 2 {
        return None;
    }
    let delimiter = chars[digits];
    if !matches!(delimiter, '.' | ')') || chars[digits + 1] != ' ' {
        return None;
    }
    let start: String = chars[..digits].iter().collect();
    Some(ListMarker {
        ordered: true,
        start: start.parse().unwrap_or(1),
        indent,
        content_start: indent + digits + 2,
    })
}

/// Whether a line starts a block that interrupts a tight list item.
fn starts_block(lines: &[String], index: usize) -> bool {
    let line = &lines[index];
    fenced_code(lines, index).is_some()
        || atx_heading(line).is_some()
        || is_hr(line)
        || list_marker(line).is_some()
        || line.trim_start().starts_with('>')
        || table(lines, index).is_some()
        || leading_spaces(line) >= 4
}

/// One list item's body: tightly packed items leave the paragraph unwrapped, as markdown-it does.
fn render_item(lines: &[String], tight: bool) -> String {
    if !tight {
        let mut body = String::new();
        render_blocks(lines, &mut body, false);
        return body;
    }
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        if is_blank(&lines[index]) {
            index += 1;
            continue;
        }
        if starts_block(lines, index) {
            let mut body = String::new();
            render_blocks(&lines[index..], &mut body, false);
            out.push_str(&body);
            break;
        }
        let start = index;
        while index < lines.len() && !is_blank(&lines[index]) && !(index > start && starts_block(lines, index)) {
            index += 1;
        }
        let paragraph = render_inline_lines(&lines[start..index]);
        out.push_str(&paragraph);
        // A paragraph inside a tight item is followed by a line break only when another block follows it.
        let more = lines[index..].iter().any(|line| !is_blank(line));
        if more {
            out.push('\n');
        }
    }
    out
}

/// A paragraph's inline text, with hard and soft breaks (`export.py` never needs the `<p>` wrapper in a tight item).
fn render_inline_lines(lines: &[String]) -> String {
    let mut html = String::new();
    let count = lines.len();
    for (position, line) in lines.iter().enumerate() {
        let mut body = line.trim().to_string();
        let mut hard = false;
        if position + 1 < count {
            let trailing = line.len() - line.trim_end_matches(' ').len();
            if trailing >= 2 {
                hard = true;
                body = line.trim_end().to_string();
            } else if line.trim_end().ends_with('\\') {
                hard = true;
                body = line.trim_end().trim_end_matches('\\').to_string();
            }
        }
        html.push_str(&inline(&body));
        if position + 1 < count {
            if hard {
                html.push_str("<br />\n");
            } else {
                html.push('\n');
            }
        }
    }
    html
}

fn list_block(lines: &[String], start: usize) -> Option<(String, usize)> {
    let first = list_marker(&lines[start])?;
    let ordered = first.ordered;
    let mut items: Vec<(Vec<String>, bool)> = Vec::new();
    let mut index = start;
    let mut loose = false;
    while index < lines.len() {
        let Some(marker) = list_marker(&lines[index]) else {
            break;
        };
        if marker.ordered != ordered {
            break;
        }
        let content_start = marker.content_start;
        let mut item = vec![strip_indent(&lines[index], content_start)];
        index += 1;
        while index < lines.len() {
            let line = &lines[index];
            if is_blank(line) {
                // A blank line belongs to the list only when a further item or indented content follows it;
                // otherwise the list has ended and the blank line is the block separator.
                let mut look = index;
                while look < lines.len() && is_blank(&lines[look]) {
                    look += 1;
                }
                if look == lines.len() {
                    index = look;
                    break;
                }
                let same_level = list_marker(&lines[look])
                    .is_some_and(|next| next.indent == first.indent && next.ordered == ordered);
                if same_level {
                    loose = true;
                    index = look;
                    break;
                }
                if leading_spaces(&lines[look]) >= content_start {
                    // A blank line inside an item makes the list loose (`<li>\n<p>…</p>`).
                    loose = true;
                    item.push(String::new());
                    index += 1;
                    continue;
                }
                index = look;
                break;
            }
            let nested = list_marker(line);
            if nested.is_some_and(|next| next.indent == first.indent) {
                break;
            }
            if leading_spaces(line) < content_start {
                break;
            }
            item.push(strip_indent(line, leading_spaces(line).min(content_start)));
            index += 1;
        }
        while item.last().is_some_and(|line| line.is_empty()) {
            item.pop();
        }
        items.push((item, false));
    }
    let tag = if ordered { "ol" } else { "ul" };
    let mut out = String::new();
    if ordered && first.start != 1 {
        out.push_str(&format!("<ol start=\"{}\">\n", first.start));
    } else {
        out.push_str(&format!("<{tag}>\n"));
    }
    for (item, _) in &items {
        if loose {
            out.push_str("<li>\n");
            out.push_str(&render_item(item, false));
            out.push_str("</li>\n");
        } else {
            out.push_str(&format!("<li>{}</li>\n", render_item(item, true)));
        }
    }
    let close = if ordered { "ol" } else { tag };
    out.push_str(&format!("</{close}>\n"));
    Some((out, index))
}

fn paragraph(lines: &[String], start: usize, tight: bool) -> (String, usize) {
    let mut index = start;
    let mut collected: Vec<String> = Vec::new();
    while index < lines.len() {
        let line = &lines[index];
        if is_blank(line) {
            break;
        }
        if index > start && starts_block(lines, index) {
            break;
        }
        collected.push(line.clone());
        index += 1;
    }
    let body = render_inline_lines(&collected);
    let html = if tight {
        format!("{body}\n")
    } else {
        format!("<p>{body}</p>\n")
    };
    (html, index)
}

fn inline(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let mut out = String::new();
    inline_into(&chars, &mut out);
    out
}

fn inline_into(chars: &[char], out: &mut String) {
    let Some(_depth) = DepthGuard::enter(&INLINE_DEPTH, MAX_INLINE_DEPTH) else {
        for ch in chars {
            out.push_str(&escape_html(&ch.to_string()));
        }
        return;
    };
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '\\' if index + 1 < chars.len() && chars[index + 1].is_ascii_punctuation() => {
                push_escaped(chars[index + 1], out);
                index += 2;
            }
            '`' => {
                let run = chars[index..].iter().take_while(|c| **c == '`').count();
                if let Some(end) = find_run(chars, index + run, '`', run) {
                    let mut body: String = chars[index + run..end].iter().collect();
                    if body.starts_with(' ') && body.ends_with(' ') && !body.trim().is_empty() {
                        body = body[1..body.len() - 1].to_string();
                    }
                    out.push_str(&format!("<code>{}</code>", escape_html(&body)));
                    index = end + run;
                } else {
                    out.push('`');
                    index += run;
                }
            }
            '!' if chars.get(index + 1) == Some(&'[') => match image(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push('!');
                    index += 1;
                }
            },
            '[' => match link(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push('[');
                    index += 1;
                }
            },
            '<' => match autolink(chars, index) {
                Some((consumed, html)) => {
                    out.push_str(&html);
                    index += consumed;
                }
                None => {
                    out.push_str("&lt;");
                    index += 1;
                }
            },
            '&' => {
                let (entity, length) = entity(chars, index);
                out.push_str(&entity);
                index += length;
            }
            '*' | '_' => {
                let previous = index.checked_sub(1).and_then(|before| chars.get(before)).copied();
                let (consumed, html) = emphasis(chars, index, previous);
                out.push_str(&html);
                index += consumed;
            }
            '~' if chars.get(index + 1) == Some(&'~') => match find_del(chars, index + 2) {
                Some(end) => {
                    let mut inner = String::new();
                    inline_into(&chars[index + 2..end], &mut inner);
                    out.push_str(&format!("<s>{inner}</s>"));
                    index = end + 2;
                }
                None => {
                    out.push('~');
                    index += 1;
                }
            },
            '>' => {
                out.push_str("&gt;");
                index += 1;
            }
            '"' => {
                out.push_str("&quot;");
                index += 1;
            }
            '\n' => {
                out.push('\n');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
}

fn push_escaped(ch: char, out: &mut String) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        other => out.push(other),
    }
}

fn find_run(chars: &[char], from: usize, marker: char, run: usize) -> Option<usize> {
    let mut index = from;
    while index < chars.len() {
        if chars[index] == marker {
            let found = chars[index..].iter().take_while(|ch| **ch == marker).count();
            if found == run {
                return Some(index);
            }
            index += found;
        } else {
            index += 1;
        }
    }
    None
}

fn find_del(chars: &[char], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < chars.len() {
        if chars[index] == '~' && chars[index + 1] == '~' {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn emphasis(chars: &[char], index: usize, previous: Option<char>) -> (usize, String) {
    let marker = chars[index];
    let run = chars[index..].iter().take_while(|ch| **ch == marker).count();
    let width = if run >= 2 { 2 } else { 1 };
    let after = chars.get(index + width).copied();
    // CommonMark's intraword rule: `_` cannot open emphasis when a word character stands before it.
    if marker == '_' && previous.is_some_and(|ch| ch.is_alphanumeric()) {
        return (1, marker.to_string());
    }
    if !after.is_some_and(|ch| !ch.is_whitespace()) {
        return (1, marker.to_string());
    }
    let mut scan = index + width;
    while scan + width <= chars.len() {
        if chars[scan] == marker {
            let closing = chars[scan..].iter().take_while(|ch| **ch == marker).count();
            if closing >= width && scan > index + width {
                let before = chars[scan - 1];
                let after_close = chars.get(scan + width).copied();
                let intraword = marker == '_' && after_close.is_some_and(|ch| ch.is_alphanumeric());
                if !before.is_whitespace() && !intraword {
                    let mut inner = String::new();
                    inline_into(&chars[index + width..scan], &mut inner);
                    let tag = if width == 2 { "strong" } else { "em" };
                    return (scan + width - index, format!("<{tag}>{inner}</{tag}>"));
                }
            }
            scan += closing.max(1);
        } else {
            scan += 1;
        }
    }
    (1, marker.to_string())
}

mod inline;
use inline::*;
