use super::*;

// ---------------------------------------------------------------------------------------------------------------------
// Small helpers (the shapes `ui.py` gets from rich and difflib).
// ---------------------------------------------------------------------------------------------------------------------

/// Python's `{:,}`: three digits a group, a comma between (`1066` -> `1,066`).
pub fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Cut to *width* display cells, ending in an ellipsis (X E7). Delegates to the layout helper so CJK/emoji
/// text is measured in cells, not characters.
pub(crate) fn fit(text: &str, width: usize) -> String {
    crate::layout::fit(text, width)
}

/// Python's `repr` of a string, as `f"No MCP server is called {arg!r}"` uses it: single quotes, escaped.
pub(crate) fn python_repr(text: &str) -> String {
    if !text.contains('\'') {
        return format!("'{text}'");
    }
    if !text.contains('"') {
        return format!("\"{text}\"");
    }
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The closest of the 23 names (`difflib.get_close_matches(cmd, ..., n=1)`, cutoff 0.6).
pub(crate) fn close_match(cmd: &str) -> Option<&'static str> {
    let names = menu_names();
    names
        .into_iter()
        .map(|name| (similarity(cmd, name), name))
        .filter(|(score, _)| *score > 0.6)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, name)| name)
}

/// Up to *n* names at least *cutoff* similar, best first (`difflib.get_close_matches`).
pub(crate) fn close_matches<'a>(word: &str, candidates: &'a [String], n: usize, cutoff: f64) -> Vec<&'a str> {
    let mut scored: Vec<(f64, usize, &str)> = candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| (similarity(word, candidate), i, candidate.as_str()))
        .filter(|(score, _, _)| *score >= cutoff)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(n).map(|(_, _, name)| name).collect()
}

/// The names the `/` menu lists, aliases included so `/exit` is suggested too (`menu_commands`).
pub(crate) fn menu_names() -> Vec<&'static str> {
    let mut names = command_names();
    names.extend(["/exit", "/clear", "/branch"]);
    names
}

/// `difflib.SequenceMatcher.ratio()`: twice the longest common subsequence over the two lengths.
pub(crate) fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut best = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        let mut previous = 0;
        for j in 1..=b.len() {
            let old = best[j];
            best[j] = if a[i - 1] == b[j - 1] {
                previous + 1
            } else {
                best[j].max(best[j - 1])
            };
            previous = old;
        }
    }
    let matches = best[b.len()] as f64;
    2.0 * matches / (a.len() + b.len()) as f64
}

