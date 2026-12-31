//! Inline Markdown helpers: entities, autolinks, links and images.

use super::*;

pub(super) fn entity(chars: &[char], index: usize) -> (String, usize) {
    let mut end = index + 1;
    while end < chars.len() && end - index < 34 && (chars[end].is_ascii_alphanumeric() || chars[end] == '#') {
        end += 1;
    }
    if end < chars.len() && chars[end] == ';' && end > index + 1 {
        let body: String = chars[index + 1..end].iter().collect();
        let valid = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
            !hex.is_empty() && hex.chars().all(|ch| ch.is_ascii_hexdigit())
        } else if let Some(decimal) = body.strip_prefix('#') {
            !decimal.is_empty() && decimal.chars().all(|ch| ch.is_ascii_digit())
        } else {
            body.chars().all(|ch| ch.is_ascii_alphanumeric())
        };
        if valid {
            if let Some(decoded) = decode_entity(&body) {
                // markdown-it decodes the entity and escapes the character again, so `&amp;` stays `&amp;`.
                return (escape_html(&decoded), end + 1 - index);
            }
        }
    }
    // `&` alone, and an entity markdown-it does not know, stay text with the ampersand escaped.
    ("&amp;".to_string(), 1)
}

/// markdown-it decodes a known entity to its character (`&copy;` → `©`); `None` means it does not know the name.
fn decode_entity(body: &str) -> Option<String> {
    if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return Some(char::from_u32(code).unwrap_or('\u{fffd}').to_string());
    }
    if let Some(decimal) = body.strip_prefix('#') {
        let code: u32 = decimal.parse().ok()?;
        return Some(char::from_u32(code).unwrap_or('\u{fffd}').to_string());
    }
    let decoded = match body {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00a0}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "times" => "×",
        "divide" => "÷",
        "laquo" => "«",
        "raquo" => "»",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "bull" => "•",
        "middot" => "·",
        "deg" => "°",
        "plusmn" => "±",
        "micro" => "µ",
        "para" => "¶",
        "sect" => "§",
        "cent" => "¢",
        "pound" => "£",
        "yen" => "¥",
        "euro" => "€",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        "harr" => "↔",
        "permil" => "‰",
        "prime" => "′",
        "Prime" => "″",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup2" => "²",
        "sup3" => "³",
        _ => return None,
    };
    Some(decoded.to_string())
}

pub(super) fn autolink(chars: &[char], index: usize) -> Option<(usize, String)> {
    let end = chars[index + 1..].iter().position(|ch| *ch == '>')? + index + 1;
    let body: String = chars[index + 1..end].iter().collect();
    if body.contains(' ') || body.contains('<') {
        return None;
    }
    if let Some((scheme, _)) = body.split_once(':') {
        if scheme.len() >= 2
            && scheme.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'))
        {
            // The angle-bracket form is still a link. Run it through the same scheme allowlist as `[x](...)`, so
            // `<javascript:...>` cannot bypass the check that protects ordinary Markdown links — and through
            // `export._link`'s rule, which keeps only http(s), mailto and a page anchor.
            let url = safe_url(&body, false).filter(|url| link_usable(url))?;
            return Some((
                end + 1 - index,
                format!("<a href=\"{}\">{}</a>", escape_html(&url), escape_html(&body)),
            ));
        }
    }
    if let Some((local, domain)) = body.split_once('@') {
        if !local.is_empty() && domain.contains('.') {
            return Some((
                end + 1 - index,
                format!("<a href=\"mailto:{}\">{}</a>", escape_html(&body), escape_html(&body)),
            ));
        }
    }
    None
}

fn label_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

struct Target {
    url: String,
    title: Option<String>,
    length: usize,
}

fn parse_target(chars: &[char], open: usize) -> Option<Target> {
    if chars.get(open) != Some(&'(') {
        return None;
    }
    let mut index = open + 1;
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    let mut url = String::new();
    if chars.get(index) == Some(&'<') {
        index += 1;
        while index < chars.len() && chars[index] != '>' {
            url.push(chars[index]);
            index += 1;
        }
        index += 1;
    } else {
        let mut depth = 0;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '\\' && index + 1 < chars.len() {
                url.push(chars[index + 1]);
                index += 2;
                continue;
            }
            if ch.is_whitespace() {
                break;
            }
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            url.push(ch);
            index += 1;
        }
    }
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    let mut title = None;
    if matches!(chars.get(index), Some('"') | Some('\'') | Some('(')) {
        let quote = chars[index];
        let close = if quote == '(' { ')' } else { quote };
        let start = index + 1;
        index = start;
        while index < chars.len() && chars[index] != close {
            index += 1;
        }
        title = Some(chars[start..index].iter().collect());
        index += 1;
    }
    while index < chars.len() && chars[index] == ' ' {
        index += 1;
    }
    if chars.get(index) != Some(&')') {
        return None;
    }
    Some(Target {
        url,
        title,
        length: index + 1 - open,
    })
}

/// A URL the exported page may point at: `http`, `https`, `mailto`, `file`, or a relative reference.
///
/// The exported document is opened from `file://` and its text comes from the model and the person, so
/// `javascript:` and `data:text/html` must not become clickable. `data:image/…` is kept for images only. This is a
/// deliberate difference from `export.py`, which escapes the text but not the scheme.
fn safe_url(url: &str, image: bool) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("//") || trimmed.contains('\\') {
        // Protocol-relative and backslash forms inherit `file://` and reach a UNC share (X E4).
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("file:") {
        // Local file references only: `file:/x` and `file:///C:/x`, never `file://host/share` or the UNC-shaped
        // `file:////host/share`. Backslashes were rejected above.
        let rest = &trimmed["file:".len()..];
        let slashes = rest.chars().take_while(|ch| *ch == '/').count();
        if slashes == 2 || slashes >= 4 {
            return None;
        }
        return Some(trimmed.to_string());
    }
    if image && lower.starts_with("data:image/") {
        return Some(trimmed.to_string());
    }
    // A relative reference has no scheme before its first `/`, `?` or `#`: `#x`, `/docs`, `./a`, `a/b`.
    let head = lower.split(['/', '?', '#']).next().unwrap_or("");
    if head.contains(':') {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `export._link`: a link to a file of the project leads nowhere from a page that was sent to someone, so only its
/// words are kept. What stays clickable is `http:`, `https:`, `mailto:` and a `#` anchor into the page itself.
fn link_usable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("mailto:") || lower.starts_with('#')
}

pub(super) fn link(chars: &[char], open: usize) -> Option<(usize, String)> {
    let close = label_end(chars, open)?;
    let target = parse_target(chars, close + 1)?;
    let mut inner = String::new();
    inline_into(&chars[open + 1..close], &mut inner);
    let title = target
        .title
        .as_ref()
        .map(|title| format!(" title=\"{}\"", escape_html(title)))
        .unwrap_or_default();
    let consumed = close + 1 + target.length - open;
    let html = match safe_url(&target.url, false) {
        Some(url) if link_usable(&url) => format!("<a href=\"{}\"{title}>{inner}</a>", escape_html(&url)),
        // An unsafe target — or a link to a file the reader does not have: the words stay, the link goes.
        _ => inner,
    };
    Some((consumed, html))
}

pub(super) fn image(chars: &[char], open: usize) -> Option<(usize, String)> {
    let close = label_end(chars, open + 1)?;
    let target = parse_target(chars, close + 1)?;
    let alt: String = chars[open + 2..close].iter().collect();
    let title = target
        .title
        .as_ref()
        .map(|title| format!(" title=\"{}\"", escape_html(title)))
        .unwrap_or_default();
    let consumed = close + 1 + target.length - open;
    let html = match safe_url(&target.url, true) {
        Some(url) => format!(
            "<img src=\"{}\" alt=\"{}\"{title} />",
            escape_html(&url),
            escape_html(&alt)
        ),
        // A rejected image keeps its alt text, so nothing is silently swallowed.
        None => escape_html(&alt),
    };
    Some((consumed, html))
}
