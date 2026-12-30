use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// M2：记录/重放对账台（tools/acceptance/m2.py）

/// Drop \`//\` line comments and \`/* ... */\` block comments outside string literals, so prose in a comment cannot
/// satisfy an existence check (F98).
pub(super) fn strip_comments(text: &str) -> String {
    // One pass over chars that knows string and char literals: a `//` inside "https://..." is not a comment (F98).
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            let mut block = 1usize;
            while i < chars.len() && block > 0 {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    block -= 1;
                    i += 2;
                } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    block += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
            continue;
        }
        if ch == '"' {
            out.push(ch);
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                out.push(current);
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == '"' {
                    break;
                }
            }
            continue;
        }
        if ch == '\'' && is_char_literal(&chars, i) {
            out.push(ch);
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                out.push(current);
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == '\'' {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Whether a `'` at `i` opens a Rust char literal (`'x'`, `'\\n'`, `'\\u{..}'`), not a lifetime.
pub(super) fn is_char_literal(chars: &[char], i: usize) -> bool {
    match chars.get(i + 1) {
        Some('\\') => true,
        Some(_) => chars.get(i + 2) == Some(&'\''),
        None => false,
    }
}

/// Replace the contents of string and char literals with spaces, so `assert!` text inside a string does not count
/// as an assertion (F98).
pub(super) fn strip_strings(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' || (ch == '\'' && is_char_literal(&chars, i)) {
            let quote = ch;
            out.push(' ');
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == quote {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

pub(super) fn assert_count(body: &str) -> usize {
    Regex::new(r"\bassert(?:_eq|_ne)?!")
        .unwrap()
        .find_iter(&strip_strings(body))
        .count()
}

pub(super) fn function_body(text: &str, name: &str) -> Option<String> {
    let start_re = Regex::new(&format!(r"(?m)^(?:async )?fn {}\s*\(", regex::escape(name))).ok()?;
    let m = start_re.find(text)?;
    // A test carrying #[ignore] is not run by cargo test, so it cannot be evidence (F98).
    let before = &text[m.start().saturating_sub(400)..m.start()];
    if before.contains("#[ignore") {
        return None;
    }
    let end = Regex::new(r"(?m)^\}").unwrap().find(&text[m.start()..])?;
    Some(strip_comments(&text[m.start()..m.start() + end.start() + 1]))
}

pub(super) fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A-M2-01..12：先校验 replay 夹具清单/sha256，再真正运行 `freehand-providers --test replay` 里登记给该判据的测试。
pub(super) fn check_m2(repo: &mut Repo, cid: &str) -> Outcome {
    let root = repo.root.clone();
    let summary = match check_group(&root, cid, "providers_replay") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let manifest: Value =
        serde_json::from_str(&repo.text("crates/freehand-providers/tests/replay/manifest.json")).unwrap_or(Value::Null);
    let Some(entry) = manifest.get("criteria").and_then(|criteria| criteria.get(cid)) else {
        return bad(format!("{cid} 未登记在 replay 台 manifest 中（M2 覆盖回退）"), "static");
    };
    let tests: Vec<String> = entry
        .get("tests")
        .and_then(|value| value.as_array())
        .map(|rows| rows.iter().filter_map(|row| row.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if tests.is_empty() {
        return bad(format!("{cid} 在 manifest 中没有登记测试"), "static");
    }
    let fixtures: Vec<String> = entry
        .get("fixtures")
        .and_then(|value| value.as_array())
        .map(|rows| rows.iter().filter_map(|row| row.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let names: Vec<&str> = tests.iter().map(String::as_str).collect();
    let run = repo
        .runner
        .cargo("freehand-providers", CargoTarget::Test("replay"), &names);
    let detail = format!("replay 台夹具 {}（{summary}）", fixtures.join("、"));
    combine_runs(cid, &detail, vec![RunPart { run, names: &names }])
}
