//! Static repository checks, run by `cargo test -p freehand-gates` (and `cargo run -p freehand-gates -- check`).
//!
//! These are the static gates that used to live only in `tools/selfcheck.py`, which needs a Python interpreter the
//! build hosts do not have. They read the same files and enforce the same contracts; since 2026-12-18 the Python
//! tools are archived outside the repository and this crate is the single implementation (`docs/18` L-87).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::sha256_hex;

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    rs_files(&root.join("crates"), &mut out);
    out.sort();
    out
}

/// No raw NUL byte may sit in a Rust source (it makes grep/git treat the file as binary; write `'\0'` instead).
fn check_no_nul(root: &Path) -> Vec<String> {
    let mut bad = Vec::new();
    for path in source_files(root) {
        let bytes = std::fs::read(&path).unwrap_or_default();
        if bytes.contains(&0) {
            bad.push(format!(
                "raw NUL byte in {}",
                path.strip_prefix(root).unwrap_or(&path).display()
            ));
        }
    }
    bad
}

/// Markdown documents must not carry ASCII control characters other than tab, newline and carriage return.
///
/// A Python form-feed/backspace/bell escape written into a doc by a patch script silently turns a path such as
/// `freehand-rs` into a form feed plus `reehand-rs`: the sentence reads broken and copied paths carry invisible
/// bytes (`docs/07` 265). The check covers README.md, AGENTS.md and every `.md` under `docs/`.
fn check_markdown_controls(root: &Path) -> Vec<String> {
    fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                markdown_files(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    let mut files = vec![root.join("AGENTS.md"), root.join("README.md")];
    markdown_files(&root.join("docs"), &mut files);
    let mut bad = Vec::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let mut line = 1usize;
        let mut hits: Vec<String> = Vec::new();
        for byte in &bytes {
            if *byte == 10 {
                line += 1;
            } else if matches!(*byte, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f) && hits.len() < 4 {
                hits.push(format!("line {line}: 0x{byte:02x}"));
            }
        }
        if !hits.is_empty() {
            bad.push(format!(
                "control character in {} ({})",
                path.strip_prefix(root).unwrap_or(&path).display(),
                hits.join(", ")
            ));
        }
    }
    bad
}

/// Count the `#[test]` / `#[tokio::test]` attributes the README promises, and compare it with the number there.
fn check_readme_test_count(root: &Path) -> Vec<String> {
    let mut count = 0usize;
    let mut counted = Vec::new();
    rs_files(&root.join("crates"), &mut counted);
    // The gates crate is developer tooling (where `xtask` used to live), not shipped tests: like the old
    // workspace scan it is outside the README count.
    counted.retain(|path| !path.iter().any(|part| part == "freehand-gates"));
    counted.sort();
    // Same counting rule as `selfcheck::test_attributes` (F99): comment lines are dropped, parameterised
    // `#[tokio::test(...)]` attributes count.
    for path in counted {
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned();
        count += crate::selfcheck::test_attributes(&text);
    }
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap_or_default();
    let marker = "`#[test]` 函数 ";
    let Some(at) = readme.find(marker) else {
        return vec!["README.md does not state the test-function count (`#[test]` 函数 N 个)".to_string()];
    };
    let after = &readme[at + marker.len()..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit() || *c == ',').collect();
    let claimed: usize = digits.replace(',', "").parse().unwrap_or(0);
    if claimed != count {
        return vec![format!("README claims {claimed} test functions, tree has {count}")];
    }
    Vec::new()
}

/// The line ceiling for one production Rust file (AGENTS.md IT-13).
const FILE_LENGTH_LIMIT: usize = 1000;

/// The grandfathered files that were already over the ceiling when the gate was written, each with the line
/// count it had at that moment. The baseline is a ceiling, not a target: it may only go down.
const FILE_LENGTH_ALLOWLIST: &str = "crates/freehand-gates/file-length-allowlist.json";

/// SHA-256 of `crates/freehand-gates/file-length-allowlist.json` (line endings normalised to LF) as reviewed on
/// 2026-12-30. Changing an exemption needs an independent review: update the allowlist and this pin together; the
/// gate fails when the file differs (R4-09, docs/07 350).
const FILE_LENGTH_ALLOWLIST_SHA256: &str = "599d09cae9860692cad93173964a17bbb214a123c0f37b73f72f3018f8f74f8f";

/// A file the gate counts: `crates/**/*.rs` minus the `tests/` directories and the `tests.rs` modules, which are
/// fixtures rather than shipped code. `src/bin/` binaries stay in scope even when one of them is a test double
/// (e.g. the Copilot bridge binary): they are compiled into the crate, and excluding the whole
/// directory would let a real binary grow unnoticed.
fn is_production_file(relative: &str) -> bool {
    let file_name = relative.rsplit('/').next().unwrap_or(relative);
    file_name != "tests.rs" && !relative.split('/').any(|part| part == "tests")
}

/// `str::lines().count()`: the lines a reader sees. A file whose last line has no trailing newline counts that
/// last line once, and a trailing newline does not add an empty one.
fn line_count(path: &Path) -> usize {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes).lines().count()
}

/// IT-13: a new production file must not exceed 1,000 lines, and a file that was already over the ceiling is
/// registered in [`FILE_LENGTH_ALLOWLIST`] with the line count it had then — it may only shrink, and the entry
/// must be removed as soon as the file fits again (so the list cannot rot into a permission slip).
fn check_file_length(root: &Path, notes: &mut Vec<String>) -> Vec<String> {
    let mut problems = Vec::new();
    let text = std::fs::read_to_string(root.join(FILE_LENGTH_ALLOWLIST)).unwrap_or_default();
    if root.join(".git").exists() {
        let lf = char::from(10).to_string();
        let normalised = text.lines().collect::<Vec<_>>().join(&lf);
        if sha256_hex(normalised.as_bytes()) != FILE_LENGTH_ALLOWLIST_SHA256 {
            problems.push(format!(
                "[file-length] {FILE_LENGTH_ALLOWLIST} changed since it was reviewed; an exemption needs an independent review: update FILE_LENGTH_ALLOWLIST_SHA256 in check.rs to the reviewed file"
            ));
        }
    }
    let allowlist: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if !allowlist.is_object() {
        problems.push(format!(
            "[file-length] {FILE_LENGTH_ALLOWLIST} is missing or not valid JSON; the {FILE_LENGTH_LIMIT}-line ceiling cannot be checked"
        ));
        return problems;
    }
    match allowlist.get("limit").and_then(|value| value.as_u64()) {
        Some(limit) if limit as usize == FILE_LENGTH_LIMIT => {}
        other => problems.push(format!(
            "[file-length] {FILE_LENGTH_ALLOWLIST} states limit {other:?} but the gate enforces {FILE_LENGTH_LIMIT}; the file records the ceiling, it does not set it"
        )),
    }
    let baseline: std::collections::BTreeMap<String, usize> = allowlist
        .get("files")
        .and_then(|value| value.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(name, lines)| Some((name.clone(), lines.as_u64()? as usize)))
                .collect()
        })
        .unwrap_or_default();
    let mut grandfathered = 0usize;
    let mut over_baseline = 0usize;
    let mut new_over_limit = 0usize;
    for path in source_files(root) {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if !is_production_file(&relative) {
            continue;
        }
        let lines = line_count(&path);
        match baseline.get(&relative) {
            Some(&registered) => {
                grandfathered += 1;
                if lines > registered {
                    over_baseline += 1;
                    problems.push(format!(
                        "[file-length] {relative} is {lines} lines, above its grandfathered baseline of {registered}: a file over {FILE_LENGTH_LIMIT} lines may only shrink (AGENTS.md IT-13)"
                    ));
                }
                if lines <= FILE_LENGTH_LIMIT {
                    problems.push(format!(
                        "[file-length] {relative} is {lines} lines, back under the {FILE_LENGTH_LIMIT}-line ceiling: remove it from {FILE_LENGTH_ALLOWLIST}"
                    ));
                }
            }
            None if lines > FILE_LENGTH_LIMIT => {
                new_over_limit += 1;
                problems.push(format!(
                    "[file-length] {relative} is {lines} lines, over the {FILE_LENGTH_LIMIT}-line ceiling for a production file: split it (AGENTS.md IT-13)"
                ));
            }
            None => {}
        }
    }
    for (name, registered) in &baseline {
        if is_production_file(name) && !root.join(name).is_file() {
            problems.push(format!(
                "[file-length] {FILE_LENGTH_ALLOWLIST} lists {name} ({registered} lines) but that production file does not exist: remove the entry"
            ));
        }
    }
    notes.push(format!(
        "[file-length] {grandfathered} grandfathered, {over_baseline} over baseline, {new_over_limit} new over limit"
    ));
    problems
}

/// The vendored frontend must match `MANIFEST.json`, and every registered local patch file must be exactly
/// "upstream original + `patches/web-ui.patch`" (`docs/18` L-68).
fn check_web(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let web = root.join("crates/freehand-server/web");
    let Ok(manifest_text) = std::fs::read_to_string(web.join("MANIFEST.json")) else {
        return vec!["crates/freehand-server/web/MANIFEST.json is missing".to_string()];
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&manifest_text) else {
        return vec!["MANIFEST.json is not valid JSON".to_string()];
    };
    for row in manifest
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let name = row.get("path").and_then(|v| v.as_str()).unwrap_or_default();
        let Ok(bytes) = std::fs::read(web.join(name)) else {
            problems.push(format!("web/{name} is missing"));
            continue;
        };
        let expected = row.get("sha256").and_then(|v| v.as_str()).unwrap_or_default();
        if sha256_hex(&bytes) != expected {
            problems.push(format!(
                "web/{name} differs from MANIFEST.json (recompute the manifest)"
            ));
        }
        if row.get("bytes").and_then(|v| v.as_u64()) != Some(bytes.len() as u64) {
            problems.push(format!("web/{name} length differs from MANIFEST.json"));
        }
    }
    let registry_path = root.join("patches/web-ui.json");
    // The baseline directory follows `UPSTREAM.lock` (vendor/freehand-<version>), so an upgrade never leaves a
    // stale version string baked into the gate.
    let vendor_rel = std::fs::read_to_string(root.join("UPSTREAM.lock"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|lock| lock.get("version").and_then(|v| v.as_str()).map(str::to_string))
        .unwrap_or_else(|| "0.2.0".to_string());
    let vendor = root.join(format!("vendor/freehand-{vendor_rel}/src/freehand/web"));
    if !registry_path.is_file() {
        problems.push("patches/web-ui.json is missing; the web patch registry cannot be verified".to_string());
        return problems;
    }
    if !vendor.is_dir() {
        problems.push(format!(
            "vendor/freehand-{vendor_rel}/src/freehand/web is missing; the upstream web baseline cannot be verified"
        ));
        return problems;
    }
    let Ok(registry) =
        serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&registry_path).unwrap_or_default())
    else {
        problems.push("patches/web-ui.json is not valid JSON".to_string());
        return problems;
    };
    let patched: Vec<String> = registry
        .get("files")
        .and_then(|v| v.as_array())
        .map(|rows| rows.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let local_additions: Vec<String> = registry
        .get("local_additions")
        .and_then(|v| v.as_array())
        .map(|rows| rows.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let manifest_rows = manifest
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for name in &local_additions {
        if !web.join(name).is_file() {
            problems.push(format!(
                "{name} is registered in patches/web-ui.json local_additions but missing from web/"
            ));
        }
        if vendor.join(name).exists() {
            problems.push(format!(
                "{name} is registered as a local addition but exists in the vendor upstream web/"
            ));
        }
        if !manifest_rows
            .iter()
            .any(|row| row.get("path").and_then(|v| v.as_str()) == Some(name.as_str()))
        {
            problems.push(format!("{name} is a local addition but is not pinned in MANIFEST.json"));
        }
    }
    for name in &patched {
        let (a, b) = (web.join(name), vendor.join(name));
        match (std::fs::read(&a), std::fs::read(&b)) {
            (Ok(ours), Ok(theirs)) if ours == theirs => {
                problems.push(format!(
                    "{name} is registered in patches/web-ui.json but no longer differs from upstream"
                ));
            }
            (_, Err(_)) => problems.push(format!("{name} is registered but missing from vendor upstream")),
            _ => {}
        }
    }
    let patch_rel = registry
        .get("patch")
        .and_then(|v| v.as_str())
        .unwrap_or("patches/web-ui.patch");
    let tmp = std::env::temp_dir().join(format!("freehand-gates-web-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    if std::fs::create_dir_all(&tmp).is_err() {
        problems.push("could not create a temporary directory for the web patch check".to_string());
        return problems;
    }
    for name in &patched {
        if let Err(error) = std::fs::copy(vendor.join(name), tmp.join(name)) {
            problems.push(format!("could not stage {name} from vendor: {error}"));
        }
    }
    // Never let the patch name a path outside the registered files (F96): reading the headers is enough, and
    // `git apply` runs without `--unsafe-paths` as a second line of defence.
    let patch_path = root.join(patch_rel);
    let Ok(patch_text) = std::fs::read_to_string(&patch_path) else {
        problems.push(format!("{patch_rel} cannot be read"));
        return problems;
    };
    for line in patch_text.lines() {
        let Some(raw) = line.strip_prefix("+++ ").or_else(|| line.strip_prefix("--- ")) else {
            continue;
        };
        let raw = raw.split('\t').next().unwrap_or(raw).trim();
        let raw = raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/")).unwrap_or(raw);
        if raw == "/dev/null" {
            continue;
        }
        if raw.is_empty()
            || raw.starts_with('/')
            || raw.starts_with('\\')
            || raw.contains("..")
            || raw.contains(':')
            || raw.contains('\\')
            || !patched.iter().any(|name| name == raw)
        {
            problems.push(format!(
                "{patch_rel} names a path outside the registered patched files: {raw}"
            ));
            return problems;
        }
    }
    let status = Command::new("git")
        .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf", "apply"])
        .arg(&patch_path)
        .current_dir(&tmp)
        .env("GIT_CEILING_DIRECTORIES", tmp.parent().unwrap_or(&tmp))
        .status();
    match status {
        Ok(status) if status.success() => {
            for name in &patched {
                let (Ok(a), Ok(b)) = (std::fs::read(web.join(name)), std::fs::read(tmp.join(name))) else {
                    continue;
                };
                if a != b {
                    problems.push(format!(
                        "{name} differs from `upstream + {patch_rel}` (replay the patch)"
                    ));
                }
            }
        }
        Ok(_) | Err(_) => problems.push(format!("{patch_rel} does not apply to the vendor upstream web/ files")),
    }
    let _ = std::fs::remove_dir_all(&tmp);
    problems
}
/// The result of the static repository checks.
#[derive(Debug, Default)]
pub struct Outcome {
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

/// Run every static check (structure, upstream baseline, NUL bytes, Markdown controls, README test count,
/// production file length, web manifest + patch replay) and return the notes and problems.
/// Parse the first integer (commas allowed) after *marker* in *text*; `None` when the marker or number is absent.
fn number_after(text: &str, marker: &str) -> Option<usize> {
    let tail = text.get(text.find(marker)? + marker.len()..)?;
    let mut digits = String::new();
    let mut started = false;
    for ch in tail.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            started = true;
        } else if (ch == ',' && started) || (!started && matches!(ch, ' ' | '`' | '*')) {
            continue;
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// The `N/M` inside a `**...**` directly after *marker* (the README front-end and desktop suite lines). A later
/// mention of the same command without a bold ratio is skipped.
fn ratio_after(text: &str, marker: &str) -> Option<(usize, usize)> {
    let mut from = 0usize;
    while let Some(found) = text.get(from..)?.find(marker) {
        let after = from + found + marker.len();
        let tail = text.get(after..)?;
        if let Some(rest) = tail.trim_start().strip_prefix("**") {
            if let Some(close) = rest.find("**") {
                let mut parts = rest.get(..close)?.split('/');
                if let (Some(first), Some(second), None) = (parts.next(), parts.next(), parts.next()) {
                    if let (Ok(first), Ok(second)) = (first.trim().parse::<usize>(), second.trim().parse::<usize>()) {
                        return Some((first, second));
                    }
                }
            }
        }
        from = after;
    }
    None
}

/// Consume a leading decimal integer (commas allowed) followed by the literal *suffix*; yield the number and rest.
fn leading_number<'a>(text: &'a str, suffix: &str) -> Option<(usize, &'a str)> {
    if !text.starts_with(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
    let end = text
        .char_indices()
        .find(|(_, ch)| !(ch.is_ascii_digit() || *ch == ','))
        .map(|(at, _)| at)
        .unwrap_or(text.len());
    let digits: String = text[..end].chars().filter(|ch| *ch != ',').collect();
    let rest = text[end..].strip_prefix(suffix)?;
    Some((digits.parse().ok()?, rest))
}

/// The full-suite claim after *marker*: `<passed> passed / <failed> failed / <ignored> ignored` and the
/// `（<n> …结果集` count. Failed must be 0; ignored may be positive (a real full run can skip ignored helpers).
fn full_test_claim(text: &str, marker: &str) -> Option<(usize, usize)> {
    let tail = text.get(text.find(marker)? + marker.len()..)?;
    let tail = tail.trim_start_matches([' ', '*', '`']);
    let (passed, rest) = leading_number(tail, " passed / ")?;
    let (failed, rest) = leading_number(rest, " failed / ")?;
    if failed != 0 {
        return None;
    }
    let (_ignored, rest) = leading_number(rest, " ignored")?;
    let rest = rest.trim_start_matches([' ', '*', '`', '（', '(']);
    let (results, _) = leading_number(rest, "")?;
    Some((passed, results))
}

/// The newest `## ` section of the CHANGELOG (its lines joined with spaces).
fn latest_changelog_section(text: &str) -> Option<String> {
    let mut inside = false;
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.starts_with("## ") {
            if inside {
                break;
            }
            inside = true;
        }
        if inside {
            out.push(line);
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(out.join(" "))
}

/// Number of `test(` lines in the `.mjs` files directly under *dir* (Node's `node --test` suites).
fn node_test_count(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut total = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("mjs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        total += text.lines().filter(|line| line.starts_with("test(")).count();
    }
    total
}

/// Static cross-checks for the numbers the README states about tests: the freehand-gates count, the "including gates"
/// total, the front-end and desktop suite sizes, and the current full-suite result (which must also match the latest
/// CHANGELOG entry when that entry states one).
fn check_declared_counts(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap_or_default();
    let mut files = Vec::new();
    rs_files(&root.join("crates"), &mut files);
    let mut total = 0usize;
    let mut gates = 0usize;
    for path in &files {
        let n = crate::selfcheck::test_attributes(&std::fs::read_to_string(path).unwrap_or_default());
        total += n;
        if path.iter().any(|part| part == "freehand-gates") {
            gates += n;
        }
    }
    match (number_after(&readme, "不含 `freehand-gates` 的 "), number_after(&readme, "含 gates 全树 ")) {
        (Some(claimed_gates), Some(claimed_total)) => {
            if claimed_gates != gates {
                problems.push(format!("README claims {claimed_gates} freehand-gates tests, tree has {gates}"));
            }
            if claimed_total != total {
                problems.push(format!("README claims {claimed_total} tests including gates, tree has {total}"));
            }
        }
        _ => problems.push(
            "README.md does not state the freehand-gates / including-gates test counts (`不含 `freehand-gates` 的 N 个开发者工具测试，含 gates 全树 M`)".to_string(),
        ),
    }
    // Only the "当前状态" section: the same README keeps older runs as history on the following lines.
    let section = readme.get(readme.find("## 当前状态").unwrap_or(0)..).unwrap_or(&readme);
    let web = node_test_count(&root.join("tools/web-tests"));
    match ratio_after(section, "`node --test tools/web-tests/*.test.mjs`") {
        Some((passed, total)) if passed == web && total == web => {}
        Some((passed, total)) => problems.push(format!(
            "README claims the front-end suite at {passed}/{total}, tools/web-tests has {web} tests"
        )),
        None => problems.push(
            "README.md does not state the front-end suite result (`node --test tools/web-tests/*.test.mjs` **N/N**)"
                .to_string(),
        ),
    }
    let desktop = node_test_count(&root.join("desktop/test"));
    match ratio_after(section, "`npm test --prefix desktop`") {
        Some((passed, total)) if passed == desktop && total == desktop => {}
        Some((passed, total)) => problems.push(format!(
            "README claims the desktop suite at {passed}/{total}, desktop/test has {desktop} tests"
        )),
        None => problems.push(
            "README.md does not state the desktop suite result (`npm test --prefix desktop` **N/N**)".to_string(),
        ),
    }
    match full_test_claim(section, "全量 `cargo test --workspace --no-fail-fast` 实跑 ") {
        Some(claimed) => {
            let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap_or_default();
            if let Some(entry) = latest_changelog_section(&changelog) {
                let from_changelog = ["全量测试 ", "`no-fail-fast` 实跑 ", "`no-fail-fast` "]
                    .iter()
                    .find_map(|marker| full_test_claim(&entry, marker));
                if let Some(other) = from_changelog {
                    if other != claimed {
                        problems.push(format!(
                            "README claims the full suite at {}/{} while the latest CHANGELOG entry says {}/{}",
                            claimed.0, claimed.1, other.0, other.1
                        ));
                    }
                }
            }
        }
        None => problems.push(
            "README.md does not state the current full-suite result (`全量 `cargo test --workspace --no-fail-fast` 实跑 **N passed / 0 failed / I ignored**（M 个测试结果集）`)".to_string(),
        ),
    }
    problems
}

pub fn run(root: &Path) -> Outcome {
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    problems.extend(check_no_nul(root));
    problems.extend(check_markdown_controls(root));
    problems.extend(check_readme_test_count(root));
    problems.extend(check_file_length(root, &mut notes));
    problems.extend(check_web(root));
    problems.extend(check_declared_counts(root));
    crate::selfcheck::run(root, &mut notes, &mut problems);
    Outcome { notes, problems }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway repository root: `files` are `(relative path, line count)` production sources, `allowlist`
    /// is the grandfathered baseline written to `FILE_LENGTH_ALLOWLIST`.
    fn fixture(name: &str, files: &[(&str, usize)], allowlist: &[(&str, usize)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("fh-gates-length-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (relative, lines) in files {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "// line\n".repeat(*lines)).unwrap();
        }
        let registry = serde_json::json!({
            "limit": FILE_LENGTH_LIMIT,
            "files": allowlist
                .iter()
                .map(|(name, lines)| (name.to_string(), serde_json::json!(lines)))
                .collect::<serde_json::Map<String, serde_json::Value>>(),
        });
        let path = root.join(FILE_LENGTH_ALLOWLIST);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, registry.to_string()).unwrap();
        root
    }

    /// IT-13 负例自测：门禁不是恒真——新增超线、豁免文件超基线、豁免文件回落到线内、清单指向已删除文件都必须报。
    #[test]
    fn file_length_gate_holds_the_it13_ceiling() {
        // A tree that breaks every rule at once: `new.rs` is unregistered and over the ceiling, `grandfathered.rs`
        // grew past its baseline, `shrunk.rs` fits again and must leave the list, and `gone.rs` no longer exists.
        let root = fixture(
            "fail",
            &[
                ("crates/demo/src/new.rs", FILE_LENGTH_LIMIT + 1),
                ("crates/demo/src/grandfathered.rs", 1100),
                ("crates/demo/src/shrunk.rs", FILE_LENGTH_LIMIT),
            ],
            &[
                ("crates/demo/src/grandfathered.rs", 1050),
                ("crates/demo/src/shrunk.rs", 1010),
                ("crates/demo/src/gone.rs", 1001),
            ],
        );
        let mut notes = Vec::new();
        let problems = check_file_length(&root, &mut notes);
        let joined = problems.join("\n");
        assert!(
            problems
                .iter()
                .any(|line| line.contains("crates/demo/src/new.rs is 1001 lines, over the 1000-line ceiling")),
            "a new file over the ceiling must fail: {joined}"
        );
        assert!(
            problems
                .iter()
                .any(|line| line.contains("grandfathered.rs is 1100 lines, above its grandfathered baseline of 1050")),
            "a grandfathered file that grew must fail: {joined}"
        );
        assert!(
            problems
                .iter()
                .any(|line| line.contains("shrunk.rs is 1000 lines, back under the 1000-line ceiling")),
            "an allowance that is no longer needed must fail: {joined}"
        );
        assert!(
            problems.iter().any(|line| line.contains("gone.rs")),
            "an allowance for a deleted file must fail: {joined}"
        );
        assert_eq!(
            notes,
            vec!["[file-length] 2 grandfathered, 1 over baseline, 1 new over limit".to_string()]
        );
        let _ = std::fs::remove_dir_all(&root);

        // The same gate on a clean tree (a small new file, a grandfathered file at its baseline, tests ignored).
        let root = fixture(
            "pass",
            &[
                ("crates/demo/src/small.rs", 120),
                ("crates/demo/src/grandfathered.rs", 1050),
                ("crates/demo/tests/huge.rs", 4000),
                ("crates/demo/src/tests.rs", 4000),
            ],
            &[("crates/demo/src/grandfathered.rs", 1050)],
        );
        let mut notes = Vec::new();
        let problems = check_file_length(&root, &mut notes);
        assert!(problems.is_empty(), "clean tree reported: {}", problems.join("\n"));
        assert_eq!(
            notes,
            vec!["[file-length] 1 grandfathered, 0 over baseline, 0 new over limit".to_string()]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    /// The declared-counts gate reads the README suite numbers off the tree (gates, including-gates total, web,
    /// desktop, full suite) and reports drift instead of trusting the prose.
    #[test]
    fn declared_counts_gate_checks_readme_against_tree() {
        let root = std::env::temp_dir().join(format!("fh-gates-counts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let at = concat!("#[", "test]");
        let nl = char::from(10).to_string();
        let write = |relative: &str, text: &str| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "crates/demo/src/lib.rs",
            &[at, "fn a() {}", "", at, "fn b() {}"].join(&nl),
        );
        write(
            "crates/freehand-gates/src/lib.rs",
            &[
                r#"const NOTE: &str = "a mention of #[test] in a message";"#,
                at,
                "fn g() {}",
            ]
            .join(&nl),
        );
        write(
            "tools/web-tests/a.test.mjs",
            &["test('a', () => {});", "test('b', () => {});", ""].join(&nl),
        );
        write(
            "desktop/test/b.test.mjs",
            &[
                "test('a', () => {});",
                "test('b', () => {});",
                "test('c', () => {});",
                "",
            ]
            .join(&nl),
        );
        let readme_ok = [
            "# demo",
            "",
            "## 当前状态",
            "",
            "- 测试：树内 `#[test]` 函数 2 个（不含 `freehand-gates` 的 1 个开发者工具测试，含 gates 全树 3）；全量 `cargo test --workspace --no-fail-fast` 实跑 **10 passed / 0 failed / 0 ignored**（4 个测试结果集）；",
            "  前端 `node --test tools/web-tests/*.test.mjs` **2/2**；桌面 Electron + TypeScript `npm test --prefix desktop`",
            "  **3/3**（构建）；",
            "",
        ]
        .join(&nl);
        write("README.md", &readme_ok);
        let changelog_ok = [
            "# 变更记录",
            "",
            "## 1.0.0（2026-01-01）",
            "",
            "- 全量测试 10 passed / 0 failed / 0 ignored（4 结果集）。",
            "",
        ]
        .join(&nl);
        write("CHANGELOG.md", &changelog_ok);
        let problems = check_declared_counts(&root);
        assert!(problems.is_empty(), "clean tree reported: {}", problems.join(" | "));
        // A real full run may report ignored tests (re-exec helpers); only failures are rejected.
        assert_eq!(
            full_test_claim("实跑 **10 passed / 0 failed / 3 ignored**（4 个测试结果集）", "实跑 "),
            Some((10, 4))
        );
        assert_eq!(
            full_test_claim("实跑 **10 passed / 1 failed / 0 ignored**（4 个结果集）", "实跑 "),
            None
        );
        assert_eq!(
            full_test_claim("实跑 **10 passed / 0 failed**（4 个结果集）", "实跑 "),
            None
        );

        // Wrong gates numbers, a stale desktop ratio and a CHANGELOG that disagrees must all be reported.
        let readme_bad = [
            "# demo",
            "",
            "## 当前状态",
            "",
            "- 测试：树内 `#[test]` 函数 2 个（不含 `freehand-gates` 的 5 个开发者工具测试，含 gates 全树 9）；全量 `cargo test --workspace --no-fail-fast` 实跑 **10 passed / 0 failed / 0 ignored**（4 个测试结果集）；",
            "  前端 `node --test tools/web-tests/*.test.mjs` **2/2**；桌面 Electron + TypeScript `npm test --prefix desktop`",
            "  **4/3**（构建）；",
            "",
        ]
        .join(&nl);
        write("README.md", &readme_bad);
        let changelog_bad = [
            "# 变更记录",
            "",
            "## 1.0.0（2026-01-01）",
            "",
            "- 全量测试 11 passed / 0 failed / 0 ignored（4 结果集）。",
            "",
        ]
        .join(&nl);
        write("CHANGELOG.md", &changelog_bad);
        let problems = check_declared_counts(&root);
        let joined = problems.join(" | ");
        assert!(
            problems.iter().any(|line| line.contains("freehand-gates tests")),
            "{joined}"
        );
        assert!(
            problems.iter().any(|line| line.contains("tests including gates")),
            "{joined}"
        );
        assert!(problems.iter().any(|line| line.contains("desktop suite")), "{joined}");
        assert!(
            problems.iter().any(|line| line.contains("latest CHANGELOG")),
            "{joined}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The exemption list is pinned by a reviewed hash: editing it in the repository without touching the gate
    /// must fail, while unit-test fixtures outside a repository stay usable.
    #[test]
    fn allowlist_change_requires_the_review_pin() {
        let root = fixture(
            "pin",
            &[("crates/demo/src/grandfathered.rs", 1050)],
            &[("crates/demo/src/grandfathered.rs", 1050)],
        );
        let mut notes = Vec::new();
        assert!(
            check_file_length(&root, &mut notes).is_empty(),
            "fixture without .git must pass"
        );
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let problems = check_file_length(&root, &mut Vec::new());
        assert!(
            problems.iter().any(|line| line.contains("independent review")),
            "a changed allowlist inside a repository must fail: {problems:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
