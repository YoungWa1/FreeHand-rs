//! Shell command grouping, summaries and detail lines.

use super::*;

// ---- shell commands --------------------------------------------------------------------------------------------- //
const KINDS: [(&str, &str, &str, &str, &str); 4] = [
    ("search", "Searching for", "Searched for", "pattern", "patterns"),
    ("read", "Reading", "Read", "file", "files"),
    ("list", "Listing", "Listed", "directory", "directories"),
    ("run", "Running", "Ran", "shell command", "shell commands"),
];

pub(super) fn command_kind(command: &str) -> &'static str {
    static WRITES: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let writes = WRITES.get_or_init(|| {
        // The source's pattern uses look-around, which Rust's `regex` does not support: `Regex::new` returned an
        // error, `.ok()` swallowed it, and a redirection was then classified by its first word instead
        // (`ls > out.txt` showed "Listed"). This spelling says the same thing with consuming pieces:
        //   * `>` or `>>` whose preceding character is absent or not a digit/`&` (so `2>`, `&>` are not writes);
        //   * not redirecting into `/dev/null` or `&N` (the character after the operator must not be `/` or `&`);
        //   * or `tee`, `sed ... -i`, `-delete`, `-exec`.
        regex::Regex::new(r"(?:^|[^0-9&])>>?\s*[^\s/&]|\btee\b|\bsed\s+(?:-\w+\s+)*-i|\s-(?:delete|exec)\b").ok()
    });
    if writes.as_ref().is_some_and(|re| re.is_match(command)) {
        return "run";
    }
    for segment in split_command(command.trim()) {
        let words: Vec<&str> = segment.split_whitespace().collect();
        let Some(first) = words.first() else { continue };
        if matches!(*first, "cd" | "export" | "set" | "source" | "." | "pushd" | "popd") {
            continue;
        }
        let first = if words.len() >= 2 && words[0] == "git" && words[1] == "grep" {
            "git grep"
        } else {
            *first
        };
        return match first {
            "grep" | "rg" | "ag" | "ack" | "find" | "fd" | "git grep" => "search",
            "cat" | "head" | "tail" | "less" | "more" | "nl" | "wc" | "bat" => "read",
            "ls" | "tree" | "du" | "exa" | "eza" => "list",
            _ => "run",
        };
    }
    "run"
}

pub(super) fn split_command(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = command.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        if two == "&&" || two == "||" {
            out.push(current.trim().to_string());
            current.clear();
            i += 2;
        } else if chars[i] == ';' || chars[i] == '|' || chars[i] == '\n' {
            out.push(current.trim().to_string());
            current.clear();
            i += 1;
        } else {
            current.push(chars[i]);
            i += 1;
        }
    }
    out.push(current.trim().to_string());
    out
}

/// `summary_text` (`ui.summary_text`): "Read 2 files, ran 1 shell command", or while one runs the -ing form.
pub(super) fn summary_text(commands: &[String], active: bool) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for command in commands {
        let kind = command_kind(command);
        match counts.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind, 1)),
        }
    }
    let mut out = String::new();
    let mut first = true;
    for (kind, doing, did, one, many) in KINDS {
        let Some((_, n)) = counts.iter().find(|(k, _)| *k == kind) else {
            continue;
        };
        let verb = if active { doing } else { did };
        if first {
            out.push_str(verb);
            out.push(' ');
            first = false;
        } else {
            out.push_str(", ");
            let mut chars = verb.chars();
            if let Some(c) = chars.next() {
                out.extend(c.to_lowercase());
                out.push_str(chars.as_str());
            }
            out.push(' ');
        }
        out.push_str(&n.to_string());
        out.push(' ');
        out.push_str(if *n == 1 { one } else { many });
    }
    if active {
        out.push('…');
    }
    out
}

/// `bash_parts` (`ui.bash_parts`): (output, succeeded, status such as "2.0s" or "exit 1 · 2.0s").
pub(super) fn bash_parts(result: &str) -> (String, bool, String) {
    let (body, tail) = match result.rfind('\n') {
        Some(at) => (&result[..at], &result[at + 1..]),
        None => ("", result),
    };
    if !tail.starts_with('[') {
        return (result.to_string(), false, String::new());
    }
    let ok = tail.starts_with("[exit 0");
    let trimmed = tail.trim_matches(|c| c == '[' || c == ']');
    let parts: Vec<&str> = if trimmed.is_empty() {
        vec!["not run"]
    } else {
        trimmed.split(", ").collect()
    };
    let status = if ok {
        parts.get(1..).unwrap_or(&[]).join(" · ")
    } else {
        parts.join(" · ")
    };
    (body.to_string(), ok, status)
}

pub(super) fn tail_lines(body: &str, limit: usize, hint: &str) -> Vec<String> {
    let trimmed = body.trim_end_matches('\n');
    let lines: Vec<&str> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\n').collect()
    };
    if lines.len() <= limit {
        return lines.into_iter().map(str::to_string).collect();
    }
    let mut out = vec![format!("… +{} earlier lines{hint}", lines.len() - limit + 1)];
    out.extend(lines[lines.len() - (limit - 1)..].iter().map(|s| s.to_string()));
    out
}

/// The run of commands as one summary line, or every command with its output under ctrl+o (`ui.Interactive.command`).
pub(super) fn group_text(width: usize, group: &GroupState, expanded: bool) -> Vec<String> {
    if expanded {
        return group_detail(width, group);
    }
    let commands: Vec<String> = group.calls.iter().map(|c| c.command.clone()).collect();
    let running = group.calls.last().is_some_and(|c| c.result.is_none());
    let mut line = summary_text(&commands, running);
    let failed: Vec<&Call> = group
        .calls
        .iter()
        .filter(|c| match &c.result {
            None => false,
            Some(result) if result == STOPPED => false,
            Some(result) => !bash_parts(result).1,
        })
        .collect();
    if !failed.is_empty() {
        line.push_str(&format!(" · {} failed", failed.len()));
    }
    if group.calls.iter().any(|c| c.result.as_deref() == Some(STOPPED)) {
        line.push_str(" · stopped");
    }
    let mut out = Vec::new();
    let summary_room = width.saturating_sub(cells(BRANCH)).max(1);
    let mut wrapped = divide_line(&line, summary_room);
    if wrapped.is_empty() {
        wrapped.push(String::new());
    }
    out.push(format!("{BRANCH}{}", wrapped.remove(0)));
    for part in wrapped {
        out.push(format!("{PIPE}  {part}"));
    }
    // `ui.Interactive.command` / `control.Controller.follow_output.read`: the last four lines a running command has printed.
    if running {
        if let Some(call) = group.calls.last() {
            let lines: Vec<&str> = call.live.lines().filter(|line| !line.trim().is_empty()).collect();
            let tail = &lines[lines.len().saturating_sub(TAIL_LINES)..];
            for line in tail {
                out.push(format!(
                    "{PIPE}    {}",
                    fit(line, width.saturating_sub(cells(PIPE) + 5).max(1))
                ));
            }
        }
    }
    for call in failed.iter().take(FAILED_SHOWN) {
        out.extend(failure(width, call));
    }
    if failed.len() > FAILED_SHOWN {
        out.push(format!(
            "{PIPE}    … and {} more failed (ctrl+o for every command)",
            failed.len() - FAILED_SHOWN
        ));
    }
    out
}

pub(super) fn failure(width: usize, call: &Call) -> Vec<String> {
    let result = call.result.as_deref().unwrap_or("");
    let (body, _ok, status) = bash_parts(result);
    let lead = format!("{PIPE}    ");
    let mut out = vec![header(width, "bash", &call.args, Some(&status), &lead)];
    let hint = if width >= 56 {
        " (ctrl+o for all of it)"
    } else {
        " (ctrl+o)"
    };
    for line in tail_lines(&body, FAILED_LINES, hint) {
        out.push(format!(
            "{PIPE}      {}",
            fit(&line, width.saturating_sub(cells(&lead) + 1).max(1))
        ));
    }
    out
}

pub(super) fn group_detail(width: usize, group: &GroupState) -> Vec<String> {
    let mut out = Vec::new();
    for (i, call) in group.calls.iter().enumerate() {
        if i > 0 {
            out.push(PIPE.to_string());
        }
        match &call.result {
            None => {
                out.push(header(width, "bash", &call.args, Some("running"), BRANCH));
                out.extend(extra_command_lines(width, &call.command));
                // Ctrl-O shows the whole output the command has produced so far, not only the four-line tail.
                for line in call.live.lines().filter(|line| !line.trim().is_empty()) {
                    out.push(format!(
                        "{PIPE}      {}",
                        fit(line, width.saturating_sub(cells(&format!("{PIPE}      "))).max(1))
                    ));
                }
            }
            Some(result) => {
                let (body, _ok, status) = bash_parts(result);
                out.push(header(width, "bash", &call.args, Some(&status), BRANCH));
                out.extend(extra_command_lines(width, &call.command));
                let trimmed = body.trim_end_matches('\n');
                let mut lines: Vec<String> = if trimmed.is_empty() {
                    vec!["(no output)".to_string()]
                } else {
                    trimmed.split('\n').map(str::to_string).collect()
                };
                if lines.len() > 500 {
                    let total = lines.len() - 500;
                    lines.truncate(500);
                    lines.push(format!("… +{total} lines"));
                }
                let room = width.saturating_sub(cells(INDENT) + 1).max(1);
                for line in lines {
                    out.extend(wrap_prefixed(INDENT, &line, room));
                }
            }
        }
    }
    out
}

pub(super) fn extra_command_lines(width: usize, command: &str) -> Vec<String> {
    command
        .trim()
        .lines()
        .skip(1)
        .map(|line| {
            let padded = format!("  {}", line.expand_spaces());
            let room = width.saturating_sub(cells(INDENT) + 1).max(1);
            wrap_prefixed(&format!("{PIPE}  "), &padded, room).join("\n")
        })
        .collect()
}

trait ExpandSpaces {
    fn expand_spaces(&self) -> String;
}

impl ExpandSpaces for str {
    fn expand_spaces(&self) -> String {
        // `expandtabs(4)` in the original (`ui.Renderer.tool_end`).
        let mut out = String::new();
        let mut column = 0usize;
        for ch in self.chars() {
            if ch == '\t' {
                let stop = 4 - (column % 4);
                out.push_str(&" ".repeat(stop));
                column += stop;
            } else {
                out.push(ch);
                column += cell_width(ch);
            }
        }
        out
    }
}
