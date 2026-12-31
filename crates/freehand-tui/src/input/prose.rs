//! Prose helpers shared with completion: [`prose`] and [`inline_names`].

/// `usercommands.prose`: hide fenced blocks and inline backtick code from completion, including unfinished code
/// while typing. Ported here so the interface can share it without depending on the CLI crate.
pub fn prose(text: &str) -> String {
    if !text.contains('`') && !text.contains("~~~") {
        return text.to_string();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut ticks: Option<String> = None;
    for line in text.split('\n') {
        if let Some((ch, count)) = fence {
            let marker = line.trim();
            if marker.chars().count() >= count && marker.chars().all(|c| c == ch) {
                fence = None;
            }
            lines.push(String::new());
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(ch) = trimmed.chars().next().filter(|c| *c == '`' || *c == '~') {
            let count = trimmed.chars().take_while(|c| *c == ch).count();
            if count >= 3 {
                fence = Some((ch, count));
                lines.push(String::new());
                continue;
            }
        }
        let mut out = String::new();
        let chars: Vec<char> = line.chars().collect();
        let mut at = 0usize;
        while at < chars.len() {
            if chars[at] == '`' {
                let mut end = at;
                while end < chars.len() && chars[end] == '`' {
                    end += 1;
                }
                let part: String = chars[at..end].iter().collect();
                ticks = match ticks {
                    Some(ref open) if *open == part => None,
                    Some(open) => Some(open),
                    None => Some(part),
                };
                out.push_str(&chars[at..end].iter().collect::<String>());
                at = end;
            } else {
                let mut end = at;
                while end < chars.len() && chars[end] != '`' {
                    end += 1;
                }
                if ticks.is_none() {
                    out.extend(&chars[at..end]);
                }
                at = end;
            }
        }
        lines.push(out);
    }
    lines.join("\n")
}

/// The lowercased names of `/skill` mentions outside code (`usercommands.inline_names`).
pub fn inline_names(text: &str) -> Vec<String> {
    let visible = prose(text);
    let chars: Vec<char> = visible.chars().collect();
    let mut names: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] != '/' {
            index += 1;
            continue;
        }
        let preceded_by_space = index == 0 || chars[index - 1].is_whitespace();
        let starts_name = chars.get(index + 1).is_some_and(|c| c.is_ascii_alphanumeric());
        if !preceded_by_space || !starts_name {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < chars.len() && end < index + 41 {
            let c = chars[end];
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                end += 1;
            } else {
                break;
            }
        }
        let boundary = chars
            .get(end)
            .is_none_or(|c| !(c.is_alphanumeric() || *c == '_' || *c == '/' || *c == '.' || *c == '-'));
        if boundary {
            let name: String = chars[index + 1..end].iter().collect();
            let name = name.to_lowercase();
            if !names.contains(&name) {
                names.push(name);
            }
            index = end;
        } else {
            index += 1;
        }
    }
    names
}
