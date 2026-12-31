//! Markdown rendering for replies (`markdown_lines` / `markdown_lines_marked`).

// ---- Markdown -------------------------------------------------------------------------------------------------- //
pub(super) struct MdBlock {
    lines: Vec<String>,
    new_line: bool,
}

pub(super) fn is_table_separator(line: &str) -> bool {
    let cells = table_cells(line);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim();
            let cell = cell.strip_prefix(':').unwrap_or(cell);
            let cell = cell.strip_suffix(':').unwrap_or(cell);
            cell.len() >= 3 && cell.chars().all(|ch| ch == '-')
        })
}

pub(super) fn table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    trimmed.split('|').map(|cell| inline(cell.trim())).collect()
}

pub(super) fn render_table(rows: &[Vec<String>]) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut line = String::new();
        for (column, width) in widths.iter().enumerate() {
            if column > 0 {
                line.push_str(" | ");
            }
            let cell = row.get(column).map(String::as_str).unwrap_or("");
            line.push_str(cell);
            for _ in cell.chars().count()..*width {
                line.push(' ');
            }
        }
        out.push(line);
        if index == 0 {
            let mut rule = String::new();
            for (column, width) in widths.iter().enumerate() {
                if column > 0 {
                    rule.push_str("-+-");
                }
                rule.push_str(&"-".repeat(*width));
            }
            out.push(rule);
        }
    }
    out
}
/// What `Md(...)` prints, as plain text (`ui.Md`): headings without `#`, `-` and `1.` list markers, code
/// blocks unindented, a rule as `---`, links as text and address.
pub fn markdown_lines_marked(text: &str) -> Vec<String> {
    // `ui.Md(clean(text))`: terminal escapes in the model's own text are taken out before Markdown is read, so a
    // hyperlink written into a reply is never one the renderer made.
    let cleaned = crate::log::clean_line(text);
    let source: Vec<&str> = cleaned.split('\n').collect();
    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let raw = source[i];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = if trimmed.starts_with("```") { "```" } else { "~~~" };
            i += 1;
            let mut code = Vec::new();
            while i < source.len() {
                let candidate = source[i].trim();
                if candidate.starts_with(marker) {
                    i += 1;
                    break;
                }
                code.push(source[i].to_string());
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            blocks.push(MdBlock {
                lines: code,
                new_line: true,
            });
            continue;
        }
        if let Some(level) = heading_level(trimmed) {
            let content: String = trimmed.chars().skip(level).collect();
            blocks.push(MdBlock {
                lines: vec![inline(content.trim())],
                new_line: true,
            });
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            blocks.push(MdBlock {
                lines: vec!["---".to_string()],
                new_line: false,
            });
            i += 1;
            continue;
        }
        if trimmed.starts_with('>') {
            let mut quoted = Vec::new();
            while i < source.len() && source[i].trim_start().starts_with('>') {
                let line = source[i].trim_start().trim_start_matches('>').trim_start();
                quoted.push(line.to_string());
                i += 1;
            }
            blocks.push(MdBlock {
                lines: vec![format!("▌ {}", inline(&quoted.join(" ")))],
                new_line: true,
            });
            continue;
        }
        if parse_item(trimmed).is_some() {
            i = collect_list(&source, i, &mut blocks);
            continue;
        }
        // A GitHub table: header, a `---` separator row, then rows. Rich draws borders; plain text keeps the
        // columns aligned so the table still reads.
        if trimmed.contains('|') && i + 1 < source.len() && is_table_separator(source[i + 1]) {
            let mut rows: Vec<Vec<String>> = Vec::new();
            rows.push(table_cells(source[i]));
            i += 2;
            while i < source.len() && source[i].contains('|') && !source[i].trim().is_empty() {
                rows.push(table_cells(source[i]));
                i += 1;
            }
            blocks.push(MdBlock {
                lines: render_table(&rows),
                new_line: true,
            });
            continue;
        }
        let mut paragraph = Vec::new();
        while i < source.len() {
            let line = source[i];
            let t = line.trim();
            if t.is_empty() || heading_level(t).is_some() || is_rule(t) || parse_item(t).is_some() {
                break;
            }
            if t.starts_with("```") || t.starts_with("~~~") || t.starts_with('>') {
                break;
            }
            paragraph.push(t.to_string());
            i += 1;
        }
        if paragraph.is_empty() {
            i += 1;
            continue;
        }
        blocks.push(MdBlock {
            lines: vec![inline(&paragraph.join(" "))],
            new_line: true,
        });
    }
    let mut out = Vec::new();
    for (position, block) in blocks.iter().enumerate() {
        if position > 0 && blocks[position - 1].new_line {
            out.push(String::new());
        }
        out.extend(block.lines.iter().cloned());
    }
    out
}

/// The Markdown as plain text (`markdown_lines`): the link marks are removed, so exported text and the golden
/// comparisons see the same words the screen draws.
pub fn markdown_lines(text: &str) -> Vec<String> {
    markdown_lines_marked(text)
        .into_iter()
        .map(|line| crate::log::clean_line(&line))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Bullet,
    Number,
}

pub(super) struct ListItem {
    indent: usize,
    marker: Marker,
    content: String,
}

pub(super) fn parse_item(line: &str) -> Option<ListItem> {
    let indent = line.chars().take_while(|c| *c == ' ').count();
    let rest: String = line.chars().skip(indent).collect();
    for marker in ["- ", "* ", "+ "] {
        if let Some(content) = rest.strip_prefix(marker) {
            return Some(ListItem {
                indent,
                marker: Marker::Bullet,
                content: content.trim().to_string(),
            });
        }
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() && rest[digits.len()..].starts_with(". ") {
        return Some(ListItem {
            indent,
            marker: Marker::Number,
            content: rest[digits.len() + 2..].trim().to_string(),
        });
    }
    None
}

pub(super) fn collect_list(source: &[&str], start: usize, blocks: &mut Vec<MdBlock>) -> usize {
    let mut i = start;
    let mut lists: Vec<Vec<ListItem>> = Vec::new();
    let mut current: Vec<ListItem> = Vec::new();
    let mut kind: Option<Marker> = None;
    while i < source.len() {
        let line = source[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            let mut next = i + 1;
            while next < source.len() && source[next].trim().is_empty() {
                next += 1;
            }
            if next < source.len() && parse_item(source[next].trim()).is_some() {
                i = next;
                continue;
            }
            break;
        }
        if let Some(item) = parse_item(trimmed) {
            if kind.is_some_and(|k| k != item.marker) && !current.is_empty() {
                lists.push(std::mem::take(&mut current));
            }
            kind = Some(item.marker);
            current.push(item);
            i += 1;
        } else if !current.is_empty() && line.starts_with(' ') {
            if let Some(last) = current.last_mut() {
                last.content.push(' ');
                last.content.push_str(trimmed);
            }
            i += 1;
        } else {
            break;
        }
    }
    if !current.is_empty() {
        lists.push(current);
    }
    for list in lists {
        let mut lines = Vec::new();
        let ordered = list.first().is_some_and(|item| item.marker == Marker::Number);
        let last_number = 1 + list.len();
        let number_width = last_number.to_string().len() + 2;
        for (index, item) in list.iter().enumerate() {
            let pad = " ".repeat(item.indent);
            let content = inline(&item.content);
            if ordered {
                let numeral = format!("{}.", index + 1);
                lines.push(format!("{pad}{numeral:<number_width$}{content}"));
            } else {
                lines.push(format!("{pad}- {content}"));
            }
        }
        blocks.push(MdBlock { lines, new_line: true });
    }
    i
}

pub(super) fn heading_level(line: &str) -> Option<usize> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest: String = line.chars().skip(hashes).collect();
    if rest.is_empty() || rest.starts_with(' ') {
        Some(hashes)
    } else {
        None
    }
}

pub(super) fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-') || compact.chars().all(|c| c == '*') || compact.chars().all(|c| c == '_'))
}

pub(super) fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if (ch == '!' && i + 1 < chars.len() && chars[i + 1] == '[') || ch == '[' {
            let open = if ch == '!' { i + 1 } else { i };
            if let Some((label, url, next)) = parse_link(&chars, open) {
                let words = inline(&label);
                let image = ch == '!';
                // `ui.Md._links` (0.2.2): a picture is its words and address and never a link; a web link is marked
                // on its words and on its address, both of which may be clicked; any other link stays plain text.
                let is_web = !image && crate::link::web_link(&url);
                let (label_text, address_text) = if is_web {
                    (
                        crate::link::marked(&url, crate::link::LinkStyle::Label, &words),
                        crate::link::marked(&url, crate::link::LinkStyle::Address, &url),
                    )
                } else {
                    (words.clone(), url.clone())
                };
                out.push_str(&label_text);
                // `ui._say_once`: a link whose words are its address (`[app/main.py](app/main.py)`) is that address,
                // once — the address beside it would say the same thing twice.
                if image || !says_once(&words, &url) {
                    out.push_str(&format!(" ({address_text})"));
                }
                i = next;
                continue;
            }
        }
        if ch == '`' {
            if let Some(end) = (i + 1..chars.len()).find(|&j| chars[j] == '`') {
                let code: String = chars[i + 1..end].iter().collect();
                out.push_str(&code);
                i = end + 1;
                continue;
            }
        }
        if ch == '*' || ch == '_' || ch == '~' {
            let run = chars[i..].iter().take_while(|c| **c == ch).count();
            let marker: String = std::iter::repeat_n(ch, run).collect();
            if let Some(end) = find_marker(&chars, i + run, &marker) {
                let inner: String = chars[i + run..end].iter().collect();
                out.push_str(&inline(&inner));
                i = end + run;
                continue;
            }
        }
        if ch == '<' {
            if let Some(end) = (i..chars.len()).find(|&j| chars[j] == '>') {
                let inner: String = chars[i + 1..end].iter().collect();
                // An autolink (`<https://…>`, `<someone@example.com>`) is that address, once (`ui._say_once`);
                // anything else between angle brackets is text, as it is upstream.
                if is_autolink(&inner) {
                    let href = if inner.contains(':') {
                        inner.clone()
                    } else {
                        format!("mailto:{inner}")
                    };
                    if crate::link::web_link(&href) {
                        out.push_str(&crate::link::marked(&href, crate::link::LinkStyle::Label, &inner));
                    } else {
                        out.push_str(&inner);
                    }
                } else {
                    out.push_str(&format!("<{inner}>"));
                }
                i = end + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// `ui.RichMarkdown._say_once`: is this link's address the very words it is drawn with?
///
/// The address is unquoted first (`urllib.parse.unquote`) and `mailto:` left off, so `[a b](a%20b)` and
/// `<https://x>` count, and `[docs](https://x)` does not.
pub(super) fn says_once(words: &str, url: &str) -> bool {
    if words.is_empty() {
        return false;
    }
    let href = percent_decode(url);
    href.strip_prefix("mailto:").unwrap_or(&href) == words
}

/// `urllib.parse.unquote`: `%XX` becomes the byte it names; a run that is not UTF-8 is replaced, not refused.
pub(super) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(byte) = hex {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `markdown_it`'s autolink: an absolute URI (a scheme, a colon, nothing that breaks a link) or an email address.
pub(super) fn is_autolink(text: &str) -> bool {
    if text.is_empty() || text.contains(char::is_whitespace) {
        return false;
    }
    if let Some((scheme, rest)) = text.split_once(':') {
        let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if scheme_ok && !rest.is_empty() {
            return true;
        }
    }
    match text.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
        }
        None => false,
    }
}

pub(super) fn find_marker(chars: &[char], from: usize, marker: &str) -> Option<usize> {
    let marker: Vec<char> = marker.chars().collect();
    let mut i = from;
    while i + marker.len() <= chars.len() {
        if chars[i..i + marker.len()] == marker[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `[label](url)` starting at `open` (the `[`).
pub(super) fn parse_link(chars: &[char], open: usize) -> Option<(String, String, usize)> {
    if chars.get(open)? != &'[' {
        return None;
    }
    let close = (open + 1..chars.len()).find(|&j| chars[j] == ']')?;
    if chars.get(close + 1)? != &'(' {
        return None;
    }
    let end = (close + 2..chars.len()).find(|&j| chars[j] == ')')?;
    let label: String = chars[open + 1..close].iter().collect();
    let url: String = chars[close + 2..end].iter().collect();
    Some((label, url, end + 1))
}
