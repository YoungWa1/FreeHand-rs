//! `cargo test -p freehand-gates --test gates parity_guard_passes` — the Python-free port of `tools/parity_guard.py` (`docs/28` §2).
//!
//! Guards the differential bench's corpus: the recorded files pinned by `parity/guard/manifest.json`, the held-out
//! set kept apart from the recorded corpus, and proof that production code does not embed recorded answers or start
//! a Python interpreter. No upstream checkout and no Rust build are needed.
//!
//! Usage:
//!   cargo run -p freehand-gates -- guard --strict [--report FILE]   the gate
//!   cargo run -p freehand-gates -- guard --record                   rewrite the manifest from the current tree
//!
//! The corpus is rebuilt from `streams.json` scenes, the fixed cases snapshotted in `parity/guard/corpus_cases.json`
//! (synthetic edge cases, WebSocket frames, Anthropic relay events — the script that built them is archived) and
//! `parity/guard/heldout.jsonl`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{json, Value};

use crate::util::{read_text, sha256_hex};

const MIN_RECORDED: usize = 30;
const MIN_HELDOUT: usize = 10;
const MIN_LITERAL: usize = 48;
const HELDOUT_FILE: &str = "parity/guard/heldout.jsonl";
const MANIFEST_FILE: &str = "parity/guard/manifest.json";
const CORPUS_CASES_FILE: &str = "parity/guard/corpus_cases.json";

fn discover(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut add = |rel: String, path: PathBuf| {
        if path.is_file() {
            files.insert(rel, std::fs::read(&path).unwrap_or_default());
        }
    };
    if let Ok(entries) = std::fs::read_dir(root.join("parity/cases")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    add(format!("parity/cases/{name}"), path);
                }
            }
        }
    }
    for rel in [
        "crates/freehand-providers/tests/replay/streams.json",
        "crates/freehand-providers/tests/replay/manifest.json",
    ] {
        add(rel.to_string(), root.join(rel));
    }
    if let Ok(entries) = std::fs::read_dir(root.join("crates/freehand-agent/tests/fixtures/headless/record")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("sse") {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    add(
                        format!("crates/freehand-agent/tests/fixtures/headless/record/{name}"),
                        path,
                    );
                }
            }
        }
    }
    // Fixed-case snapshot (C-4), the parity baselines (F101) and the golden fixtures are corpus data too: hash them
    // so a changed expectation cannot slip through unrecorded.
    add(CORPUS_CASES_FILE.to_string(), root.join(CORPUS_CASES_FILE));
    fn add_tree(root: &Path, dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                add_tree(root, &path, files);
            } else if path.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    files
                        .entry(rel)
                        .or_insert_with(|| std::fs::read(&path).unwrap_or_default());
                }
            }
        }
    }
    for rel in [
        "parity/baselines",
        "parity/reports",
        "tests/fixtures",
        "crates/freehand-workbench/tests/fixtures",
        "crates/freehand-tui/tests/fixtures/layout",
        "crates/freehand-core/data/model-metadata.json",
        "crates/freehand-server/data/model-icons.json",
    ] {
        let path = root.join(rel);
        if path.is_file() {
            files.insert(rel.to_string(), std::fs::read(&path).unwrap_or_default());
        } else {
            add_tree(root, &path, &mut files);
        }
    }
    files
}

fn discover_heldout(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let path = root.join(HELDOUT_FILE);
    if path.is_file() {
        files.insert(HELDOUT_FILE.to_string(), std::fs::read(&path).unwrap_or_default());
    }
    files
}

struct Case {
    name: String,
    body: String,
    recorded: bool,
}

/// Every corpus case: recorded scenes + fixed cases, then the held-out lines.
fn corpus(root: &Path) -> Result<Vec<Case>, String> {
    let mut cases = Vec::new();
    let scenes_text = read_text(&root.join("crates/freehand-providers/tests/replay/streams.json"));
    let scenes: Value = serde_json::from_str(&scenes_text).map_err(|e| format!("streams.json: {e}"))?;
    if let Some(map) = scenes.get("scenes").and_then(Value::as_object) {
        for (name, scene) in map {
            if !(name.starts_with("responses_") || name.starts_with("chat_")) {
                continue;
            }
            let mut body = String::new();
            if let Some(chunks) = scene.get("chunks").and_then(Value::as_array) {
                for chunk in chunks {
                    if let Some(text) = chunk.as_str() {
                        body.push_str(text);
                    }
                }
            }
            cases.push(Case {
                name: name.clone(),
                body: body.clone(),
                recorded: true,
            });
            cases.push(Case {
                name: format!("{name}/iter_sse"),
                body,
                recorded: true,
            });
        }
    }
    let snap_text = read_text(&root.join(CORPUS_CASES_FILE));
    let snap: Value = serde_json::from_str(&snap_text).map_err(|e| format!("{CORPUS_CASES_FILE}: {e}"))?;
    for case in snap.get("cases").and_then(Value::as_array).cloned().unwrap_or_default() {
        cases.push(Case {
            name: case.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
            // WS frames and Anthropic relay events are part of the fixed case too (C-4): keep them in the body the
            // anti-cheat scan sees.
            body: {
                let mut body = case.get("body").and_then(Value::as_str).unwrap_or("").to_string();
                for key in ["frames", "events"] {
                    if let Some(items) = case.get(key).and_then(Value::as_array) {
                        for item in items {
                            body.push_str(&serde_json::to_string(item).unwrap_or_default());
                        }
                    }
                }
                body
            },
            recorded: true,
        });
    }
    let held_text = read_text(&root.join(HELDOUT_FILE));
    for (number, line) in held_text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("{HELDOUT_FILE}:{}: {e}", number + 1))?;
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{HELDOUT_FILE}:{}: a case needs `name`", number + 1))?;
        cases.push(Case {
            name: name.to_string(),
            body: value.get("body").and_then(Value::as_str).unwrap_or("").to_string(),
            recorded: false,
        });
    }
    Ok(cases)
}

fn counts(cases: &[Case]) -> (usize, usize) {
    let recorded = cases.iter().filter(|case| case.recorded).count();
    (recorded, cases.len() - recorded)
}

fn describe(files: &BTreeMap<String, Vec<u8>>, cases: usize) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    map.insert("cases".to_string(), json!(cases));
    let mut files_map: BTreeMap<String, Value> = BTreeMap::new();
    for (name, data) in files {
        let mut entry = BTreeMap::new();
        entry.insert("bytes".to_string(), json!(data.len()));
        entry.insert("sha256".to_string(), json!(sha256_hex(data)));
        files_map.insert(name.clone(), serde_json::to_value(entry).unwrap_or(Value::Null));
    }
    map.insert(
        "files".to_string(),
        serde_json::to_value(files_map).unwrap_or(Value::Null),
    );
    map
}

/// `CI` 环境变量的值是否表示“运行在 CI 里”：非空且不是 `"0"` / `"false"`（大小写不敏感）。
fn ci_value(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let trimmed = raw.trim();
        !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("0") && !trimmed.eq_ignore_ascii_case("false")
    })
}

fn ci_env() -> bool {
    ci_value(std::env::var("CI").ok().as_deref())
}

/// `--record` 会重写 `parity/guard/manifest.json`：在 CI 里拒绝，保证清单变更只能在本地经审查后提交。
fn record_guarded(root: &Path, is_ci: bool) -> i32 {
    if is_ci {
        eprintln!("refusing to re-record guard manifest in CI (CI=true); manifest updates must be reviewed locally");
        return 1;
    }
    record(root)
}

fn record(root: &Path) -> i32 {
    let cases = match corpus(root) {
        Ok(cases) => cases,
        Err(error) => {
            eprintln!("parity guard: {error}");
            return 1;
        }
    };
    let (recorded_cases, heldout_cases) = counts(&cases);
    let recorded = discover(root);
    let heldout = discover_heldout(root);
    let mut manifest: BTreeMap<String, Value> = BTreeMap::new();
    manifest.insert(
        "heldout".to_string(),
        serde_json::to_value(describe(&heldout, heldout_cases)).unwrap_or(Value::Null),
    );
    manifest.insert(
        "recorded".to_string(),
        serde_json::to_value(describe(&recorded, recorded_cases)).unwrap_or(Value::Null),
    );
    manifest.insert("schema".to_string(), json!(1));
    let text =
        serde_json::to_string_pretty(&serde_json::to_value(manifest).unwrap_or(Value::Null)).unwrap_or_default() + "\n";
    let path = root.join(MANIFEST_FILE);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(&path, text) {
        eprintln!("parity guard: cannot write {MANIFEST_FILE}: {error}");
        return 1;
    }
    println!("recorded: {} files / {recorded_cases} cases", recorded.len());
    println!("heldout:  {} files / {heldout_cases} cases", heldout.len());
    println!("manifest: {MANIFEST_FILE}");
    0
}

/// Production `.rs` files (`crates/*/src`), `#[cfg(test)] mod tests` cut off.
fn production_sources(root: &Path) -> Vec<(String, String)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "tests" || name == "target" {
                    continue;
                }
                walk(&path, root, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let mut text = read_text(&path);
                for marker in ["#[cfg(test)]\nmod tests", "#[cfg(test)]\r\nmod tests"] {
                    if let Some(at) = text.find(marker) {
                        text.truncate(at);
                        break;
                    }
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, text));
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root.join("crates")) {
        let mut crates: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        crates.sort();
        for krate in crates {
            // The repository gates (formerly `xtask`, outside `crates/`) legitimately name the corpus paths.
            if krate.file_name().and_then(|name| name.to_str()) == Some("freehand-gates") {
                continue;
            }
            walk(&krate.join("src"), root, &mut out);
        }
    }
    out
}

fn anti_cheat(root: &Path, corpus_text: &str, problems: &mut Vec<String>) -> usize {
    let spawns_python = Regex::new(r#"Command::new\(\s*"(?:python3?|py|python\.exe)""#).expect("regex");
    let literal = Regex::new(&format!(r#""([^"]{{{MIN_LITERAL},}})""#)).expect("regex");
    let pyo3 = Regex::new(r"(?m)^\s*pyo3\s*=").expect("regex");
    let mut checked = 0;
    for (name, text) in production_sources(root) {
        checked += 1;
        if let Some(m) = spawns_python.find(&text) {
            problems.push(format!(
                "[spawn-python] {name}: production code starts a Python interpreter ({})",
                m.as_str()
            ));
        }
        for forbidden in ["parity/guard", "heldout.jsonl", "parity/cases"] {
            if text.contains(forbidden) {
                problems.push(format!("[corpus-path] {name}: production code names {forbidden:?}"));
            }
        }
        for caps in literal.captures_iter(&text) {
            let raw = &caps[1];
            if corpus_text.contains(raw) {
                let snippet: String = raw.chars().take(60).collect::<String>().replace('\n', " ");
                problems.push(format!(
                    "[embedded-fixture] {name}: string literal occurs verbatim in a corpus file: {snippet:?}…"
                ));
            }
        }
    }
    let mut manifests: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root.join("crates")) {
        for entry in entries.flatten() {
            let path = entry.path().join("Cargo.toml");
            if path.is_file() {
                manifests.push(path);
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(root.join("desktop")) {
        for entry in entries.flatten() {
            let path = entry.path().join("Cargo.toml");
            if path.is_file() {
                manifests.push(path);
            }
        }
    }
    manifests.sort();
    for manifest in manifests {
        let text = read_text(&manifest);
        if pyo3.is_match(&text) {
            let rel = manifest
                .strip_prefix(root)
                .unwrap_or(&manifest)
                .to_string_lossy()
                .replace('\\', "/");
            problems.push(format!("[pyo3] {rel}: workspace crate depends on pyo3"));
        }
    }
    checked
}

fn check_report(path: &Path, heldout_cases: usize, problems: &mut Vec<String>) {
    if !path.is_file() {
        problems.push(format!("[report] {} does not exist", path.display()));
        return;
    }
    let report: Value = match serde_json::from_str(&read_text(path)) {
        Ok(value) => value,
        Err(error) => {
            problems.push(format!("[report] {} is not valid JSON: {error}", path.display()));
            return;
        }
    };
    let splits = report
        .get("summary")
        .and_then(|summary| summary.get("splits"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for split in ["recorded", "heldout"] {
        let Some(entry) = splits.get(split) else {
            problems.push(format!("[report] no `{split}` split in the report"));
            continue;
        };
        let differences = entry.get("differences").and_then(Value::as_u64).unwrap_or(0);
        if differences != 0 {
            problems.push(format!("[report] {split}: {differences} unexplained difference(s)"));
        }
    }
    let report_heldout = splits
        .get("heldout")
        .and_then(|entry| entry.get("cases"))
        .and_then(Value::as_u64);
    if report_heldout != Some(heldout_cases as u64) {
        problems.push(format!(
            "[report] held-out cases: manifest {heldout_cases}, report {report_heldout:?}"
        ));
    }
}

struct Pinned {
    cases: Option<u64>,
    files: BTreeMap<String, PinnedFile>,
}

struct PinnedFile {
    sha256: String,
}

fn read_manifest(path: &Path, problems: &mut Vec<String>) -> BTreeMap<String, Pinned> {
    let mut out = BTreeMap::new();
    if !path.is_file() {
        problems.push(format!(
            "[manifest] {MANIFEST_FILE} is missing; run: cargo run -p freehand-gates -- guard --record"
        ));
        return out;
    }
    let value: Value = match serde_json::from_str(&read_text(path)) {
        Ok(value) => value,
        Err(error) => {
            problems.push(format!("[manifest] {MANIFEST_FILE} is not valid JSON: {error}"));
            return out;
        }
    };
    for split in ["recorded", "heldout"] {
        let mut pinned = Pinned {
            cases: None,
            files: BTreeMap::new(),
        };
        if let Some(entry) = value.get(split) {
            pinned.cases = entry.get("cases").and_then(Value::as_u64);
            if let Some(files) = entry.get("files").and_then(Value::as_object) {
                for (name, meta) in files {
                    pinned.files.insert(
                        name.clone(),
                        PinnedFile {
                            sha256: meta.get("sha256").and_then(Value::as_str).unwrap_or("").to_string(),
                        },
                    );
                }
            }
        }
        out.insert(split.to_string(), pinned);
    }
    out
}

fn strict_check(root: &Path, report: Option<&Path>) -> i32 {
    let mut problems: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let manifest = read_manifest(&root.join(MANIFEST_FILE), &mut problems);
    let cases = match corpus(root) {
        Ok(cases) => cases,
        Err(error) => {
            eprintln!("parity guard: {error}");
            return 1;
        }
    };
    let (recorded_cases, heldout_cases) = counts(&cases);
    let recorded_files = discover(root);
    let heldout_files = discover_heldout(root);
    // The embedded-fixture scan reads only the parity *case* corpus (streams, recorded headless SSE, fixed cases,
    // held-out lines). Golden fixtures and baselines are hashed by `discover` for integrity but legitimately share UI
    // strings / config help text with production code (F101 follow-up), so they must not feed this anti-cheat check.
    let mut corpus_text = String::new();
    for (rel, data) in recorded_files.iter().chain(heldout_files.iter()) {
        let case_corpus = rel.starts_with("parity/cases/")
            || rel == "crates/freehand-providers/tests/replay/streams.json"
            || rel == "crates/freehand-providers/tests/replay/manifest.json"
            || rel.starts_with("crates/freehand-agent/tests/fixtures/headless/record/")
            || rel == CORPUS_CASES_FILE
            || rel == HELDOUT_FILE;
        if !case_corpus {
            continue;
        }
        corpus_text.push_str(&String::from_utf8_lossy(data));
        corpus_text.push('\n');
    }

    for (split, files, cases) in [
        ("recorded", &recorded_files, recorded_cases),
        ("heldout", &heldout_files, heldout_cases),
    ] {
        let pinned = manifest.get(split);
        let empty: BTreeMap<String, PinnedFile> = BTreeMap::new();
        let pinned_files = pinned.map(|p| &p.files).unwrap_or(&empty);
        let have: BTreeSet<&String> = files.keys().collect();
        let want: BTreeSet<&String> = pinned_files.keys().collect();
        let added: Vec<&String> = have.difference(&want).copied().collect();
        let removed: Vec<&String> = want.difference(&have).copied().collect();
        if !added.is_empty() {
            problems.push(format!(
                "[corpus-changed] {split}: files not in the manifest: {added:?}"
            ));
        }
        if !removed.is_empty() {
            problems.push(format!(
                "[corpus-changed] {split}: manifest names missing files: {removed:?}"
            ));
        }
        for (name, data) in files {
            if let Some(entry) = pinned_files.get(name) {
                if entry.sha256 != sha256_hex(data) {
                    problems.push(format!(
                        "[corpus-changed] {split}: {name} changed since the manifest was recorded"
                    ));
                }
            }
        }
        let pinned_cases = pinned.and_then(|p| p.cases);
        if pinned_cases != Some(cases as u64) {
            problems.push(format!(
                "[corpus-changed] {split}: manifest says {pinned_cases:?} cases, the tree has {cases}"
            ));
        }
        notes.push(format!("{split}: {} file(s), {cases} case(s), pinned", files.len()));
    }

    if recorded_cases < MIN_RECORDED {
        problems.push(format!(
            "[corpus-small] recorded: {recorded_cases} cases < {MIN_RECORDED}"
        ));
    }
    if heldout_cases < MIN_HELDOUT {
        problems.push(format!("[corpus-small] heldout: {heldout_cases} cases < {MIN_HELDOUT}"));
    }

    let recorded_bodies: BTreeSet<&str> = cases
        .iter()
        .filter(|case| case.recorded)
        .map(|case| case.body.as_str())
        .collect();
    let recorded_names: BTreeSet<&str> = cases
        .iter()
        .filter(|case| case.recorded)
        .map(|case| case.name.as_str())
        .collect();
    for case in cases.iter().filter(|case| !case.recorded) {
        if recorded_bodies.contains(case.body.as_str()) {
            problems.push(format!("[heldout-overlap] {}: body equals a recorded case", case.name));
        }
        if recorded_names.contains(case.name.as_str()) {
            problems.push(format!("[heldout-overlap] {}: name equals a recorded case", case.name));
        }
    }
    let recorded_text: String = recorded_files
        .values()
        .map(|data| String::from_utf8_lossy(data).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let held_path = root.join(HELDOUT_FILE);
    if held_path.is_file() {
        for line in read_text(&held_path).lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Ok(raw) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let body = raw.get("body").and_then(Value::as_str).unwrap_or("");
            if !body.is_empty() && recorded_text.contains(body) {
                problems.push(format!(
                    "[heldout-overlap] {}: body appears in a recorded fixture",
                    raw.get("name").and_then(Value::as_str).unwrap_or("?")
                ));
            }
        }
    }

    let checked = anti_cheat(root, &corpus_text, &mut problems);
    notes.push(format!("anti-cheat: {checked} production source file(s) checked"));
    if let Some(report) = report {
        check_report(report, heldout_cases, &mut problems);
        notes.push(format!("report: {}", report.display()));
    }

    for note in &notes {
        println!("  {note}");
    }
    if problems.is_empty() {
        println!("parity guard: OK");
        0
    } else {
        println!("parity guard: {} problem(s)", problems.len());
        for problem in &problems {
            println!("  {problem}");
        }
        1
    }
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut record_flag = false;
    let mut strict = false;
    let mut report: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--record" => record_flag = true,
            "--strict" => strict = true,
            "--report" => {
                i += 1;
                report = args.get(i).cloned();
            }
            other => {
                eprintln!("guard: unknown argument {other}");
                return 2;
            }
        }
        i += 1;
    }
    if record_flag == strict {
        eprintln!("usage: cargo run -p freehand-gates -- guard <--strict [--report FILE] | --record>");
        return 2;
    }
    if record_flag {
        record_guarded(root, ci_env())
    } else {
        strict_check(root, report.as_deref().map(Path::new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_record_is_refused_in_ci() {
        assert!(ci_value(Some("true")));
        assert!(ci_value(Some("1")));
        assert!(ci_value(Some("TRUE")));
        assert!(ci_value(Some("yes")));
        assert!(!ci_value(Some("0")));
        assert!(!ci_value(Some("false")));
        assert!(!ci_value(Some("FALSE")));
        assert!(!ci_value(Some("")));
        assert!(!ci_value(Some("  ")));
        assert!(!ci_value(None));

        let missing = std::env::temp_dir().join(format!("fh-guard-ci-refuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        assert_eq!(
            record_guarded(&missing, true),
            1,
            "CI must refuse --record with a non-zero exit code"
        );
        assert!(
            !missing.join(MANIFEST_FILE).exists(),
            "CI refusal must not write the manifest"
        );
    }
}
