//! Python-free repository checks: `cargo xtask check` (`docs/28` §2/§4).
//!
//! These are the static gates that used to live only in `tools/selfcheck.py`, which needs a Python interpreter the
//! build hosts do not have. They read the same files and enforce the same contracts; since 2026-12-18 the Python
//! tools are archived outside the repository and this crate is the single implementation (`docs/18` L-87).

use std::path::{Path, PathBuf};
use std::process::Command;

mod acceptance;
mod guard;
mod selfcheck;
mod util;

use crate::util::sha256_hex;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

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
    for rel in ["crates", "desktop/src-tauri/src", "xtask/src"] {
        rs_files(&root.join(rel), &mut out);
    }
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
    rs_files(&root.join("desktop/src-tauri/src"), &mut counted);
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
    let vendor = root.join("vendor/freehand-0.1.6/src/freehand/web");
    if !registry_path.is_file() {
        problems.push("patches/web-ui.json is missing; the web patch registry cannot be verified".to_string());
        return problems;
    }
    if !vendor.is_dir() {
        problems.push(
            "vendor/freehand-0.1.6/src/freehand/web is missing; the upstream web baseline cannot be verified"
                .to_string(),
        );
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
    let tmp = std::env::temp_dir().join(format!("freehand-xtask-web-{}", std::process::id()));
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
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let action = args.get(1).cloned().unwrap_or_else(|| "check".to_string());
    let root = root();
    if action == "acceptance" {
        let code = acceptance::run(&root, &args[2..]);
        std::process::exit(code);
    }
    if action == "guard" {
        let code = guard::run(&root, &args[2..]);
        std::process::exit(code);
    }
    if action != "check" {
        eprintln!("usage: cargo xtask <check|acceptance|guard> [--strict] [--json] [--out FILE]");
        std::process::exit(2);
    }
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    problems.extend(check_no_nul(&root));
    problems.extend(check_markdown_controls(&root));
    problems.extend(check_readme_test_count(&root));
    problems.extend(check_web(&root));
    selfcheck::run(&root, &mut notes, &mut problems);
    if !notes.is_empty() {
        println!("notes:");
        for note in &notes {
            println!("  {note}");
        }
    }
    if problems.is_empty() {
        println!("\nxtask check: ok (structure + upstream checks, NUL bytes, Markdown controls, README test count, web manifest + patch replay)");
    } else {
        println!("\nproblems:");
        for problem in &problems {
            println!("  {problem}");
        }
        eprintln!("\n{} problem(s)", problems.len());
        std::process::exit(1);
    }
}
