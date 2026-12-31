//! Static repository checks (docs/28 §2/§4): the Rust port of `tools/selfcheck.py`, runnable without a Python
//! interpreter. The Python script was archived outside the repository on 2026-12-18 (docs/18 L-87); this module is
//! the single implementation now.

use crate::util::{read_text, sha256_hex, walk};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use sha2::{Digest, Sha256};

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn doc_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root.join("docs")).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// `crates.rglob("src/**/*.rs")`: any `.rs` file under a directory component named `src`.
fn crate_src_files(root: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(&root.join("crates"), "rs", &mut all);
    all.retain(|p| {
        p.strip_prefix(root.join("crates"))
            .map(|r| r.components().any(|c| c.as_os_str() == "src"))
            .unwrap_or(false)
    });
    all
}

fn crate_test_files(root: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(&root.join("crates"), "rs", &mut all);
    all.retain(|p| {
        p.strip_prefix(root.join("crates"))
            .map(|r| r.components().any(|c| c.as_os_str() == "tests"))
            .unwrap_or(false)
    });
    all
}

// ----------------------------------------------------------------------------------------------------------------------
// 1. crate names in docs must exist

const PLANNED: &[&str] = &[
    "freehand-session",
    "freehand-cli",
    "freehand-tui",
    "freehand-server",
    "freehand-workbench",
    "freehand-mcp",
    "freehand-hooks",
    "freehand-daemon",
    "freehand-runtime",
    "freehand-desktop",
    "freehand-ai",
    "freehand-rs",
];

fn workspace_members(root: &Path) -> BTreeSet<String> {
    let text = read_text(&root.join("Cargo.toml"));
    let Some(members) = Regex::new(r"(?s)members\s*=\s*\[(.*?)\]").unwrap().captures(&text) else {
        return BTreeSet::new();
    };
    let names = Regex::new(r#""([^"]+)""#).unwrap();
    let name_re = Regex::new(r#"(?m)^name\s*=\s*"([^"]+)""#).unwrap();
    let mut out = BTreeSet::new();
    for raw in names.captures_iter(&members[1]) {
        let manifest = root.join(&raw[1]).join("Cargo.toml");
        if manifest.exists() {
            if let Some(found) = name_re.captures(&read_text(&manifest)) {
                out.insert(found[1].to_string());
            }
        }
    }
    out
}

fn check_crate_names(root: &Path, members: &BTreeSet<String>, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let re = Regex::new(r"cargo test -p ([a-z0-9-]+)").unwrap();
    let mut seen = BTreeSet::new();
    for doc in doc_files(root) {
        let text = read_text(&doc);
        for cap in re.captures_iter(&text) {
            let name = cap[1].to_string();
            if !members.contains(&name) && !PLANNED.contains(&name.as_str()) {
                problems.push(format!(
                    "[crate-name] {}: `cargo test -p {name}` but no such crate",
                    doc.file_name().and_then(|n| n.to_str()).unwrap_or_default()
                ));
            }
            seen.insert(name);
        }
    }
    notes.push(format!(
        "[crate-name] {} distinct crate names in commands, {} members",
        seen.len(),
        members.len()
    ));
}

// ----------------------------------------------------------------------------------------------------------------------
// 2. test counts written in docs must match the tree

/// Lines that are comments or doc comments are dropped before counting, so prose mentioning a test attribute does
/// not inflate the count (F99). Parameterised tokio tests (`#[tokio::test(flavor = ...)]`) count too, with the
/// same spelling as the README check in main.rs.
pub(crate) fn code_lines(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !(trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*'))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn test_attributes(text: &str) -> usize {
    let re = Regex::new(r"#\[(?:tokio::)?test(?:\s*\([^]]*\))?\]").unwrap();
    // Only a line whose code starts with the attribute declares a test. A mention inside a string literal or an
    // error message (e.g. checks_runtime.rs "以下 crate 没有任何 #[test]：{}") is not an attribute and must not
    // inflate the count; comment lines were already dropped by code_lines.
    code_lines(text)
        .lines()
        .filter(|line| re.find(line.trim_start()).is_some_and(|m| m.start() == 0))
        .count()
}

fn count_tests(crate_dir: &Path) -> usize {
    let mut total = 0;
    let mut files = Vec::new();
    walk(&crate_dir.join("src"), "rs", &mut files);
    walk(&crate_dir.join("tests"), "rs", &mut files);
    for path in files {
        total += test_attributes(&read_text(&path));
    }
    total
}

fn check_test_counts(root: &Path, members: &BTreeSet<String>, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let mut actual: BTreeMap<String, usize> = BTreeMap::new();
    for entry in std::fs::read_dir(root.join("crates")).into_iter().flatten().flatten() {
        let path = entry.path();
        let manifest = path.join("Cargo.toml");
        if !manifest.exists() {
            continue;
        }
        let text = read_text(&manifest);
        for crate_name in members {
            if text.contains(&format!("name = \"{crate_name}\"")) {
                actual.insert(crate_name.clone(), count_tests(&path));
            }
        }
    }
    notes.push(format!(
        "[test-count] actual per crate: {}",
        actual
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let plan = read_text(&root.join("docs/10-master-plan.md"));
    let per_crate = Regex::new(r"`cargo test -p (freehand-[a-z-]+)`[^\n]*?\*\*(\d+)[^*]{0,12}测试").unwrap();
    for cap in per_crate.captures_iter(&plan) {
        let crate_name = &cap[1];
        let claimed: usize = cap[2].parse().unwrap_or(0);
        if let Some(&n) = actual.get(crate_name) {
            if n != claimed {
                problems.push(format!(
                    "[test-count] 10-master-plan claims {claimed} tests for {crate_name}, tree has {n}"
                ));
            }
        }
    }
    let total_re = Regex::new(r"\*\*(\d+) (?:测试|passed)\*\*").unwrap();
    for cap in total_re.captures_iter(&plan) {
        let claimed: usize = cap[1].parse().unwrap_or(0);
        if !actual.values().any(|&n| n == claimed) {
            problems.push(format!(
                "[test-count] 10-master-plan claims **{claimed}**, which matches no crate total"
            ));
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 3. dead enum variants

fn check_dead_variants(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let src_files: Vec<(PathBuf, String)> = crate_src_files(root)
        .into_iter()
        .map(|p| {
            let t = read_text(&p);
            (p, t)
        })
        .collect();
    let test_texts: Vec<String> = crate_test_files(root).into_iter().map(|p| read_text(&p)).collect();
    let enum_re = Regex::new(r"(?s)((?:#\[[^\n]*\]\s*)*)pub enum (\w+)\s*\{(.*?)\n\}").unwrap();
    let variant_re = Regex::new(r"(?m)^\s{4}([A-Z]\w*)").unwrap();
    for (path, text) in &src_files {
        for cap in enum_re.captures_iter(text) {
            let attrs = &cap[1];
            let name = &cap[2];
            let body = &cap[3];
            if attrs.contains("Subcommand") || attrs.contains("Args") {
                continue;
            }
            for v in variant_re.captures_iter(body) {
                let variant = &v[1];
                let needle = format!("{name}::{variant}");
                let mut production = 0usize;
                for (other, other_text) in &src_files {
                    if other == path {
                        continue;
                    }
                    production += other_text.matches(&needle).count();
                }
                let self_re = Regex::new(&format!(r"\bSelf::{}\b", regex::escape(variant))).unwrap();
                let inside = text.matches(&needle).count() + self_re.find_iter(text).count();
                let tests: usize = test_texts.iter().map(|t| t.matches(&needle).count()).sum();
                if production == 0 && inside <= 1 {
                    if tests > 0 {
                        notes.push(format!(
                            "[test-only] {}: `{needle}` is only exercised by tests",
                            rel(root, path)
                        ));
                    } else {
                        problems.push(format!(
                            "[dead-code] {}: `{needle}` is never constructed",
                            rel(root, path)
                        ));
                    }
                }
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 4. fields the runtime normalises must appear in the Rust reply structs

const NORMALISED: &[&str] = &["incomplete_details", "refusal", "stop_reason", "model", "usage"];

fn check_normalised_fields(root: &Path, problems: &mut Vec<String>) {
    let send = root.join("crates/freehand-providers/src/send.rs");
    if !send.exists() {
        return;
    }
    let text = read_text(&send);
    let Some(cap) = Regex::new(r"(?s)pub struct SendReply\s*\{(.*?)\n\}")
        .unwrap()
        .captures(&text)
    else {
        problems.push("[data-flow] send.rs: SendReply not found".to_string());
        return;
    };
    let body = &cap[1];
    for field in NORMALISED {
        if !body.contains(field) {
            problems.push(format!(
                "[data-flow] send.rs: SendReply does not carry `{field}` from the normalised response"
            ));
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 5. modules that are tested but never used in production

fn top_level_rs(dir: &Path) -> String {
    let mut files = Vec::new();
    walk(dir, "rs", &mut files);
    files
        .iter()
        .filter(|p| p.parent() == Some(dir))
        .map(|p| read_text(p))
        .collect::<Vec<_>>()
        .join("\n")
}

fn check_unwired_modules(root: &Path, problems: &mut Vec<String>) {
    let providers = root.join("crates/freehand-providers/src");
    let agent = root.join("crates/freehand-agent/src");
    if !providers.exists() || !agent.exists() {
        return;
    }
    let production = format!("{}\n{}", top_level_rs(&providers), top_level_rs(&agent));
    for module in ["cleanup", "anthropic_cache", "calltrace"] {
        let stripped = production.replace(&format!("pub mod {module};"), "");
        if !stripped.contains(module) {
            problems.push(format!(
                "[unwired] providers::{module} exists but no production code calls it"
            ));
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 7. state files must be reached through the helpers, not by joining their names at the session root

const STATE_NAMES: &[&str] = &["meta.json", "transcript.last_good.json", "last_error.txt"];

fn check_state_paths(root: &Path, problems: &mut Vec<String>) {
    let patterns: Vec<Regex> = STATE_NAMES
        .iter()
        .map(|n| Regex::new(&format!(r#"join(\(s*"{}"\s*\))"#, regex::escape(n))).unwrap())
        .collect();
    for path in crate_src_files(root) {
        // lib.rs and paths.rs are where the helpers define these names; that is the one allowed place.
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if fname == "lib.rs" || fname == "paths.rs" || fname == "tests.rs" {
            continue;
        }
        let text = read_text(&path);
        let production = production_prefix(&text);
        for (name, re) in STATE_NAMES.iter().zip(&patterns) {
            for m in re.find_iter(production) {
                // `.join(".state").join("meta.json")` already names the real location; only a root-level join drifts.
                if production[..m.start()].trim_end().ends_with(r#".join(".state")."#) {
                    continue;
                }
                let line = production[..m.start()].matches('\n').count() + 1;
                problems.push(format!(
                    "[state-path] {}:{line}: joins {name} directly; use state_dir()/meta_path()",
                    rel(root, &path)
                ));
            }
        }
    }
}

/// Production code only: fixtures in `#[cfg(test)] mod tests` write files directly and are not shipped behaviour.
fn production_prefix(text: &str) -> &str {
    let mut from = 0;
    while let Some(at) = text[from..].find("mod tests") {
        let pos = from + at;
        // Snap to a UTF-8 boundary (X F15): a fixed byte offset can land inside a multi-byte character.
        let mut start = pos.saturating_sub(80);
        while start < pos && !text.is_char_boundary(start) {
            start += 1;
        }
        let head = &text[start..pos];
        if head.contains("#[cfg(test)]") {
            return &text[..pos];
        }
        from = pos + 1;
    }
    text
}

// ----------------------------------------------------------------------------------------------------------------------
// 6. source references in the docs: the file must exist, the line must be in range, the symbol should be nearby

/// The upstream snapshot named by `UPSTREAM.lock`, resolved only from this repository's `vendor/` tree.
///
/// No `FREEHAND_UPSTREAM` override and no machine-local `E:\Agent\FreeHand*` fallback: self-check results must not
/// depend on which checkout happens to sit next to this repository.
fn upstream_root(root: &Path) -> Option<PathBuf> {
    let lock: serde_json::Value = serde_json::from_str(&read_text(&root.join("UPSTREAM.lock"))).ok()?;
    let version = lock.get("version").and_then(|value| value.as_str())?;
    let dir = root.join("vendor").join(format!("freehand-{version}"));
    (dir.join("src/freehand").is_dir()).then_some(dir)
}

fn upstream_py_files(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    let Some(up) = upstream_root(root) else { return files };
    for sub in ["src/freehand", "tests", "desktop", "scripts"] {
        let base = up.join(sub);
        if !base.exists() {
            continue;
        }
        let mut found = Vec::new();
        walk(&base, "py", &mut found);
        for p in found {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            files.entry(name).or_insert(p);
        }
    }
    files
}

fn check_source_refs(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let files = upstream_py_files(root);
    if files.is_empty() {
        problems.push(
            "[source-ref] upstream baseline (vendor/freehand-<UPSTREAM.lock version>) is missing; source references cannot be checked"
                .to_string(),
        );
        return;
    }
    let ref_re = Regex::new(r"([A-Za-z0-9_\-]+\.py):(\d+)(?:-(\d+))?").unwrap();
    let quote_re = Regex::new(r"`([A-Za-z_][A-Za-z0-9_]{2,})`").unwrap();
    let mut drifted = 0usize;
    let mut total = 0usize;
    for doc in doc_files(root) {
        let text = read_text(&doc);
        let doc_name = doc.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        for (idx, line) in text.lines().enumerate() {
            let lineno = idx + 1;
            for cap in ref_re.captures_iter(line) {
                total += 1;
                let name = &cap[1];
                let first: usize = cap[2].parse().unwrap_or(0);
                let end: usize = cap.get(3).map(|m| m.as_str().parse().unwrap_or(first)).unwrap_or(first);
                let Some(path) = files.get(name) else {
                    problems.push(format!(
                        "[source-ref] {doc_name}:{lineno}: `{name}` does not exist upstream"
                    ));
                    continue;
                };
                let lines: Vec<String> = read_text(path).lines().map(str::to_string).collect();
                if end > lines.len() || first < 1 {
                    problems.push(format!(
                        "[source-ref] {doc_name}:{lineno}: `{name}:{first}-{end}` beyond the file ({} lines)",
                        lines.len()
                    ));
                    continue;
                }
                let quoted: Vec<&str> = quote_re
                    .captures_iter(line)
                    .map(|c| c.get(1).unwrap().as_str())
                    .filter(|q| *q != name)
                    .collect();
                if quoted.is_empty() {
                    continue;
                }
                let lo = first.saturating_sub(81);
                let hi = (end + 80).min(lines.len());
                let window = lines[lo..hi].join("\n");
                if !quoted.iter().any(|q| window.contains(q)) {
                    drifted += 1;
                }
            }
        }
    }
    notes.push(format!(
        "[source-ref] {total} source references checked, {drifted} with the quoted symbol outside +-80 lines"
    ));
}

// ----------------------------------------------------------------------------------------------------------------------
// 8. the upstream baseline must be the one everything was measured against

fn check_upstream_lock(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let Some(up) = upstream_root(root) else {
        problems.push(
            "[upstream] baseline checkout (vendor/freehand-<UPSTREAM.lock version>) is missing; UPSTREAM.lock cannot be checked"
                .to_string(),
        );
        return;
    };
    let lock_path = root.join("UPSTREAM.lock");
    if !lock_path.exists() {
        problems
            .push("[upstream] UPSTREAM.lock is missing; run tools/upstream_lock.py to pin the baseline".to_string());
        return;
    }
    let lock: serde_json::Value = serde_json::from_str(&read_text(&lock_path)).unwrap_or(serde_json::Value::Null);
    let base = up.join("src/freehand");
    let mut files = Vec::new();
    walk(&base, "py", &mut files);
    let mut hasher = Sha256::new();
    let mut count = 0usize;
    let mut lines = 0usize;
    for path in &files {
        let data = std::fs::read(path).unwrap_or_default();
        let r = path
            .strip_prefix(&base)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(format!("{r}{}", sha256_hex(&data)).as_bytes());
        count += 1;
        lines += data.iter().filter(|&&byte| byte == b'\n').count() + usize::from(!data.ends_with(b"\n"));
    }
    let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let expected = lock.get("tree_sha256").and_then(|v| v.as_str()).unwrap_or_default();
    let expected_files = lock.get("files").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let expected_lines = lock.get("lines").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    if hex != expected || count != expected_files || lines != expected_lines {
        problems.push(format!(
            "[upstream] baseline changed since UPSTREAM.lock (lock {expected_files} files / {expected_lines} lines / tree {expected}, actual {count} files / {lines} lines / tree {hex}): fixtures, doc line references and acceptance results all need re-checking"
        ));
    } else {
        notes.push(format!(
            "[upstream] baseline matches the lock ({}, {count} files, {lines} lines)",
            lock.get("version").and_then(|v| v.as_str()).unwrap_or("?")
        ));
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 10. a console program started from the GUI must not open a console window (ledger #152, #186)

const CONSOLE_SKIP: &[&str] = &["win.rs", "tui.rs", "pty.rs", "commands.rs"];
const CONSOLE_MARKERS: &[&str] = &[
    "hide_console",
    "creation_flags",
    "freehand_core::win::command",
    "#[cfg(unix",
    "#[cfg(all(unix",
    "#[cfg(target_os",
];

fn check_console_windows(root: &Path, problems: &mut Vec<String>) {
    let files = crate_src_files(root);
    let re = Regex::new(r"\bCommand::new\(").unwrap();
    for path in files {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if CONSOLE_SKIP.contains(&name) {
                continue;
            }
        }
        // freehand-rs (freehand-extras) is a console-subsystem CLI wrapper: its children share the caller's console
        // and no window pops over a GUI, so the GUI-only rule does not apply there.
        if rel(root, &path).starts_with("crates/freehand-extras/") {
            continue;
        }
        // The repository gates are developer tooling (the old `xtask` was outside `crates/`): their child
        // processes are run from a terminal or CI, never over the GUI.
        if rel(root, &path).starts_with("crates/freehand-gates/") {
            continue;
        }
        let text = read_text(&path);
        let lines: Vec<&str> = text.lines().collect();
        for m in re.find_iter(&text) {
            let line = text[..m.start()].matches('\n').count() + 1;
            let lo = line.saturating_sub(8);
            let hi = (line + 19).min(lines.len());
            let window = lines[lo.min(lines.len())..hi].join("\n");
            if CONSOLE_MARKERS.iter().any(|marker| window.contains(marker)) {
                continue;
            }
            problems.push(format!(
                "[console-window] {}:{line}: Command::new without hide_console/creation_flags; the child would open a console window over the application",
                rel(root, &path)
            ));
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 11. the server must not keep a second builder for new-session configs (ledger #188)

fn check_new_config_delegation(root: &Path, problems: &mut Vec<String>) {
    // 0.2.2.5: the controller module was split into `control/*.rs`; the delegation rule still applies to whichever
    // file defines `pub fn new_config` (typically `control/mod.rs` or `control/settings.rs`).
    let dir = root.join("crates/freehand-control/src/control");
    let mut files = vec![dir.join("mod.rs"), dir.join("settings.rs")];
    files.retain(|path| path.exists());
    if files.is_empty() {
        return;
    }
    for path in &files {
        let text = read_text(path);
        let Some(start) = text.find("pub fn new_config(") else {
            continue;
        };
        let end = text[start..].find("\n}\n").map(|i| start + i).unwrap_or(text.len());
        let body = &text[start..end];
        if !body.contains("new_config_with") {
            problems.push(
                "[new-config] control::new_config does not call freehand_session::config::new_config_with; a second skeleton drifts from the session crate (ledger #188: web sessions lost api_base)"
                    .to_string(),
            );
        }
        return;
    }
    problems.push(
        "[new-config] freehand-control/src/control has no `pub fn new_config`; it moved or was renamed".to_string(),
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// 12. 参考项目只读：不得把 freehand-rs-main 的代码移植进来

fn reference_dir() -> PathBuf {
    std::env::var_os("FREEHAND_REFERENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"E:\Agent\freehand-rs-main\src"))
}

fn long_logic_lines(root: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut files = Vec::new();
    walk(root, "rs", &mut files);
    for path in files {
        let text = read_text(&path);
        let r = rel(root, &path);
        for line in text.lines() {
            let value = line.trim();
            if value.chars().count() < 60 {
                continue;
            }
            if value.starts_with("//")
                || value.starts_with("///")
                || value.starts_with("use ")
                || value.starts_with("pub use ")
                || value.starts_with("#[")
                || value.starts_with("#![")
            {
                continue;
            }
            if !value.chars().any(|c| c.is_alphanumeric()) {
                continue;
            }
            out.entry(value.to_string()).or_default().push(r.clone());
        }
    }
    out
}

fn check_reference_copy(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    // IT-7（2026-12-24）：参考语料冻结为哈希清单（crates/freehand-gates/reference-copy-manifest.json）；
    // 没有本机参考副本也能检查“是否逐字移植参考项目的长逻辑行”，有副本时重算核对清单未过期。
    let manifest_path = root.join("crates/freehand-gates/reference-copy-manifest.json");
    let Ok(text) = std::fs::read_to_string(&manifest_path) else {
        problems.push(format!("[reference-copy] 冻结清单缺失：{}", manifest_path.display()));
        return;
    };
    let manifest: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            problems.push(format!("[reference-copy] 冻结清单不是合法 JSON：{error}"));
            return;
        }
    };
    let hashes: BTreeSet<String> = manifest
        .get("lines")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let reviewed: BTreeSet<String> = manifest
        .get("reviewed_common")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if hashes.is_empty() {
        problems.push("[reference-copy] 冻结清单 lines 为空".to_string());
        return;
    }
    if let Some(first) = reviewed.iter().find(|hash| !hashes.contains(*hash)) {
        problems.push(format!("[reference-copy] reviewed_common 不在 lines 中：{first}"));
    }
    let reference = reference_dir();
    if reference.is_dir() {
        let counts = long_logic_lines(&reference);
        let frozen: BTreeSet<String> = counts
            .iter()
            .filter(|(_, places)| places.len() <= 2)
            .map(|(line, _)| sha256_hex(line.as_bytes()))
            .collect();
        let missing: Vec<&String> = frozen.iter().filter(|hash| !hashes.contains(*hash)).take(3).collect();
        let extra: Vec<&String> = hashes.iter().filter(|hash| !frozen.contains(*hash)).take(3).collect();
        if !missing.is_empty() || !extra.is_empty() {
            problems.push(format!(
                "[reference-copy] 冻结清单与参考副本不一致（missing {missing:?} extra {extra:?}）；用参考副本重生成清单"
            ));
        } else {
            notes.push(format!(
                "[reference-copy] 冻结清单与参考副本一致（{} 行）",
                hashes.len()
            ));
        }
    } else {
        notes.push("[reference-copy] 无本机参考副本：按冻结清单检查".to_string());
    }
    let ours = long_logic_lines(&root.join("crates"));
    let hits: Vec<(&String, &Vec<String>)> = ours
        .iter()
        .filter(|(line, _)| {
            let hash = sha256_hex(line.as_bytes());
            hashes.contains(&hash) && !reviewed.contains(&hash)
        })
        .collect();
    if let Some((line, places)) = hits.first() {
        problems.push(format!(
            "[reference-copy] {} 行与本机参考项目长逻辑行逐字相同且不在 reviewed_common 白名单；参考项目只读、不得移植（见 AGENTS.md）。例：{:?}: {:?}",
            hits.len(),
            &places[..places.len().min(2)],
            line.chars().take(90).collect::<String>()
        ));
    } else {
        notes.push(format!(
            "[reference-copy] 冻结清单检查通过（{} 行，命中均在 reviewed_common；reviewed {}）",
            hashes.len(),
            reviewed.len()
        ));
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 13. Rust comments name upstream symbols, not drifting `file.py:line` references

fn check_no_upstream_line_refs(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let files = upstream_py_files(root);
    if files.is_empty() {
        notes.push("[upstream-line-refs] upstream checkout not found; Rust line references unchecked".to_string());
        return;
    }
    let ref_re = Regex::new(r"([A-Za-z0-9_\-]+\.py):(\d+)").unwrap();
    let files_to_scan = crate_src_files(root);
    let mut offenders = Vec::new();
    for path in files_to_scan {
        let text = read_text(&path);
        for (idx, line) in text.lines().enumerate() {
            for cap in ref_re.captures_iter(line) {
                if files.contains_key(&cap[1]) {
                    offenders.push(format!("{}:{}: {}:{}", rel(root, &path), idx + 1, &cap[1], &cap[2]));
                }
            }
        }
    }
    if let Some(first) = offenders.first() {
        problems.push(format!(
            "[upstream-line-refs] {} drifting upstream line reference(s) in Rust sources; use the symbol name (docs/27-upstream-symbol-map.md). 例：{first}",
            offenders.len()
        ));
    } else {
        notes.push("[upstream-line-refs] no upstream file.py:line references remain in Rust sources".to_string());
    }
}

fn check_docs18_consistency(root: &Path, problems: &mut Vec<String>) {
    // IT-7（2026-12-24）：docs/18 不再允许已删除的 Tauri 路径，引用的 L 编号必须有定义。
    let path = root.join("docs/18-implementation-differences.md");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if text.contains("src-tauri") {
        problems
            .push("[docs-consistency] docs/18-implementation-differences.md 仍包含已删除路径 `src-tauri`".to_string());
    }
    let def_re = Regex::new(r"(?m)^\|\s*\*{0,2}(L-\d+[a-z]?)\*{0,2}\s*\|").expect("L definition regex");
    let ref_re = Regex::new(r"L-\d+[a-z]?").expect("L reference regex");
    let mut defined: BTreeSet<String> = BTreeSet::new();
    for cap in def_re.captures_iter(&text) {
        defined.insert(cap[1].to_string());
    }
    let mut missing: BTreeSet<String> = BTreeSet::new();
    for m in ref_re.find_iter(&text) {
        if !defined.contains(m.as_str()) {
            missing.insert(m.as_str().to_string());
        }
    }
    if !missing.is_empty() {
        let list: Vec<String> = missing.into_iter().take(8).collect();
        problems.push(format!(
            "[docs-consistency] docs/18 引用了未定义的 L 编号：{}",
            list.join(", ")
        ));
    }
}

fn check_ledger_numbers(root: &Path, problems: &mut Vec<String>) {
    // IT-7（2026-12-24）：台账编号唯一（重复会让按编号检索/引用出错）。
    let path = root.join("docs/07-reconciliation.md");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let re = Regex::new(r"(?m)^\|\s*(\d+)\s*\|").expect("ledger number regex");
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut duplicate: BTreeSet<String> = BTreeSet::new();
    for cap in re.captures_iter(&text) {
        if !seen.insert(cap[1].to_string()) {
            duplicate.insert(cap[1].to_string());
        }
    }
    if !duplicate.is_empty() {
        let list: Vec<String> = duplicate.into_iter().collect();
        problems.push(format!(
            "[ledger] docs/07-reconciliation.md 台账编号重复：{}",
            list.join(", ")
        ));
    }
}

/// Run every check that used to live in `tools/selfcheck.py` except the ones `main.rs` already owns
/// (README test count, raw NUL bytes, web manifest + patch replay).
pub fn run(root: &Path, notes: &mut Vec<String>, problems: &mut Vec<String>) {
    let members = workspace_members(root);
    if members.is_empty() {
        problems.push("[workspace] could not read workspace members".to_string());
        return;
    }
    check_crate_names(root, &members, notes, problems);
    check_test_counts(root, &members, notes, problems);
    check_dead_variants(root, notes, problems);
    check_normalised_fields(root, problems);
    check_unwired_modules(root, problems);
    check_source_refs(root, notes, problems);
    check_state_paths(root, problems);
    check_console_windows(root, problems);
    check_new_config_delegation(root, problems);
    check_upstream_lock(root, notes, problems);
    check_reference_copy(root, notes, problems);
    check_no_upstream_line_refs(root, notes, problems);
    check_unused_deps(root, problems);
    check_docs18_consistency(root, problems);
    check_ledger_numbers(root, problems);
}

/// Dependencies declared in a crate's manifest that its source and tests never mention. A stale dependency slows
/// every build and widens the supply chain silently; the function names are few enough that a word-boundary search
/// for the crate identifier (`-` -> `_`) is exact for this tree (a dependency reached through a macro path or a
/// Cargo feature still has to be named somewhere in the source).
fn check_unused_deps(root: &Path, problems: &mut Vec<String>) {
    let manifest_re = Regex::new(r"^\s*([A-Za-z0-9_\-]+)\s*=").unwrap();
    let Ok(entries) = std::fs::read_dir(root.join("crates")) else {
        return;
    };
    for entry in entries.flatten() {
        let crate_dir = entry.path();
        let Ok(manifest) = std::fs::read_to_string(crate_dir.join("Cargo.toml")) else {
            continue;
        };
        let crate_name = manifest
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("name = \"")
                    .and_then(|rest| rest.split('"').next())
            })
            .map(str::to_string)
            .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
        let mut in_deps = false;
        let mut deps: Vec<String> = Vec::new();
        for line in manifest.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_deps = trimmed.ends_with("dependencies]");
                continue;
            }
            if !in_deps {
                continue;
            }
            if let Some(cap) = manifest_re.captures(trimmed) {
                let dep = cap[1].to_string();
                if !deps.contains(&dep) {
                    deps.push(dep);
                }
            }
        }
        if deps.is_empty() {
            continue;
        }
        let mut files = Vec::new();
        walk(&crate_dir.join("src"), "rs", &mut files);
        walk(&crate_dir.join("tests"), "rs", &mut files);
        let text: String = files.iter().map(|path| read_text(path)).collect::<Vec<_>>().join("\n");
        for dep in deps {
            let ident = dep.replace('-', "_");
            let needle = Regex::new(&format!(r"\b{}\b", regex::escape(&ident))).unwrap();
            if !needle.is_match(&text) {
                problems.push(format!(
                    "[unused-dep] {crate_name}: `{dep}` is declared in Cargo.toml but never referenced in src/ or tests/"
                ));
            }
        }
    }
}
