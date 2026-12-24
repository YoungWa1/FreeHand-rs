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

pub(super) fn fixture_ok(repo: &mut Repo, rel: &str) -> Option<String> {
    let joined = format!("crates/freehand-providers/tests/replay/{rel}");
    let parts: Vec<&str> = joined.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let mut stack: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let path = stack.join("/");
    if !repo.exists(&path) {
        return Some(format!("夹具缺失：{path}"));
    }
    let text = repo.text(&path);
    if path.ends_with(".json") {
        if serde_json::from_str::<Value>(&text).is_err() {
            return Some(format!("夹具不是合法 JSON：{path}"));
        }
    } else if path.ends_with(".jsonl") {
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return Some(format!("夹具为空：{path}"));
        }
        for (i, line) in lines.iter().enumerate() {
            if serde_json::from_str::<Value>(line).is_err() {
                return Some(format!("夹具第 {} 行不是合法 JSON：{path}", i + 1));
            }
        }
    }
    None
}

pub(super) fn m2_preamble(repo: &mut Repo) -> Option<String> {
    let manifest_rel = "crates/freehand-providers/tests/replay/manifest.json";
    let replay_rel = "crates/freehand-providers/tests/replay.rs";
    for rel in [manifest_rel, replay_rel] {
        if !repo.exists(rel) {
            return Some(format!("回放台文件缺失：{rel}"));
        }
    }
    let Ok(manifest) = serde_json::from_str::<Value>(&repo.text(manifest_rel)) else {
        return Some("manifest 不是合法 JSON".to_string());
    };
    if manifest.get("replay_test").and_then(|v| v.as_str()) != Some(replay_rel) {
        return Some("manifest.replay_test 与实际的 replay.rs 路径不一致".to_string());
    }
    let replay = repo.text(replay_rel);
    if !replay.trim_start().starts_with("//!") {
        return Some("replay.rs 缺少说明重放机制的模块文档（`//!`）".to_string());
    }
    if !replay.contains("#[path = \"fake_server.rs\"]") || !replay.contains("mod fake_server;") {
        return Some("replay.rs 没有复用 tests/fake_server.rs 的本地假服务器".to_string());
    }
    let Ok(streams) = serde_json::from_str::<Value>(&repo.text("crates/freehand-providers/tests/replay/streams.json"))
    else {
        return Some("streams.json 不是合法 JSON".to_string());
    };
    if let Some(scenes) = streams.get("scenes").and_then(|v| v.as_object()) {
        for (name, scene) in scenes {
            if !scene.get("source").map(py_truthy).unwrap_or(false) {
                return Some(format!(
                    "streams.json 的场景 {name} 没有 `source`（期望值来源不可追溯）"
                ));
            }
        }
    }
    None
}

pub(super) fn check_m2(repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(reason) = m2_preamble(repo) {
        return bad(reason, "existence");
    }
    let manifest: Value =
        serde_json::from_str(&repo.text("crates/freehand-providers/tests/replay/manifest.json")).unwrap_or(Value::Null);
    let Some(entry) = manifest.get("criteria").and_then(|c| c.get(cid)) else {
        return bad(
            format!("{cid} 未登记在 replay 台 manifest 中（M2 覆盖回退）"),
            "existence",
        );
    };
    let replay = repo.text("crates/freehand-providers/tests/replay.rs");
    let tests = entry
        .get("tests")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    if tests.is_empty() {
        return bad(format!("{cid} 在 manifest 中没有测试"), "existence");
    }
    let expected_prefix = format!(
        "a_{}_",
        cid.split_once('-')
            .map(|(_, r)| r)
            .unwrap_or("")
            .to_lowercase()
            .replace('-', "_")
    );
    let mut problems: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    let mut asserts = 0usize;
    let min_asserts = entry.get("min_asserts").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    let must_contain: Vec<String> = entry
        .get("must_contain")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for name in tests.iter().filter_map(|v| v.as_str()) {
        if !name.starts_with(&expected_prefix) {
            problems.push(format!("测试 {name} 的名字不以 {expected_prefix} 开头（编号错配）"));
        }
        let Some(body) = function_body(&replay, name) else {
            problems.push(format!("replay.rs 没有测试 {name}"));
            continue;
        };
        let count = assert_count(&body);
        asserts += count;
        if count < min_asserts {
            problems.push(format!("{name} 只有 {count} 条 assert，判据要求 ≥ {min_asserts}"));
        }
        let squashed = squash(&body);
        let missing: Vec<&String> = must_contain.iter().filter(|f| !squashed.contains(&squash(f))).collect();
        if !missing.is_empty() {
            problems.push(format!(
                "{name} 缺少断言片段：{}",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("、")
            ));
        }
        details.push(format!("`{name}`（{count} 条 assert）"));
    }
    let fixtures: Vec<String> = entry
        .get("fixtures")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for rel in &fixtures {
        if let Some(reason) = fixture_ok(repo, rel) {
            problems.push(reason);
        }
    }
    if !problems.is_empty() {
        return bad(problems.join("；"), "existence");
    }
    ok(
        format!(
            "replay.rs 的 {} 共 {asserts} 条断言；夹具 {}；请求体与 SSE 响应均按夹具回放（实跑由 `cargo test --test replay` 覆盖）",
            details.join(" + "),
            fixtures.join("、")
        ),
        "existence",
    )
}

