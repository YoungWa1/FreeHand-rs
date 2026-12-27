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

/// A file the gate counts: `crates/**/*.rs` minus the `tests/` directories and the `tests.rs` modules, which are
/// fixtures rather than shipped code. `src/bin/` binaries stay in scope even when one of them is a test double
/// (`freehand-superagent/src/bin/fake_worker.rs`): they are compiled into the crate, and excluding the whole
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
pub fn run(root: &Path) -> Outcome {
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    problems.extend(check_no_nul(root));
    problems.extend(check_markdown_controls(root));
    problems.extend(check_readme_test_count(root));
    problems.extend(check_file_length(root, &mut notes));
    problems.extend(check_web(root));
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
}
