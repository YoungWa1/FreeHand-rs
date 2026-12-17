//! `skills`: what is installed and what it does.
//!
//! Ported from `cli.cmd_skills` (`cmd_skills`), which leans on `session.skills` / `session.skill_dirs` /
//! `session.front_matter` / `session.trust` (`session.front_matter`, `857-864`, `786-791`). The output is an L2 string
//! contract: `name`, two spaces, the first 100 characters of the description, then the path indented four spaces. A
//! skill directory is one holding a `SKILL.md` whose opening `---` block names itself; a later directory (the
//! project's) replaces an earlier one (the person's), but keeps the earlier one's position.
//!
//! Nothing here writes: this command answers "what would a session started here be told about".

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use freehand_workbench::workbench::load_settings;
use serde_json::Value;

/// `GIT` (`session.GIT`): the repository's own config must not name a program to run (`core.fsmonitor=false`).
const GIT: [&str; 3] = ["git", "-c", "core.fsmonitor=false"];

/// How much of a `SKILL.md` the front matter is read from (`session.GIT`).
const FRONT_MATTER_CHARS: usize = 8000;

/// The description kept per skill (`session.GIT`), and the part of it the listing prints (`cli.parse`).
const DESCRIPTION_CHARS: usize = 500;
const LISTED_CHARS: usize = 100;

/// One installed skill, as the listing prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    /// `session._model_invocation` (`session._model_invocation`, 0.1.4): `disable-model-invocation: true|yes|1` keeps a
    /// skill out of the model's `<context>` block while leaving it available to the person.
    pub model_invocation: bool,
}

/// `cmd_skills` (`cli.cmd_skills`). Exit code is always 0: a folder with no skills is an answer, not a failure.
pub fn run() -> Result<i32, String> {
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let settings = load_settings(&freehand_session::home());
    let trusted = trust(&settings, &cwd) == Some(true);
    let found = skills(&cwd, trusted);
    for skill in &found {
        println!(
            "{}  {}\n    {}",
            skill.name,
            first_chars(&skill.description, LISTED_CHARS),
            skill.path.display()
        );
    }
    if found.is_empty() {
        println!("No skills. A skill is a directory with a SKILL.md that opens with `name:` and `description:`, in:");
        for dir in skill_dirs(&cwd, trusted) {
            println!("  {}", dir.display());
        }
    }
    if !trusted {
        println!("This folder is not trusted, so its own skills are left out.");
    }
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `session.skills` and the three helpers it stands on

/// `session.skills`: one entry per name, later directories replacing earlier ones in place.
pub fn skills(cwd: &Path, project: bool) -> Vec<Skill> {
    let mut order: Vec<String> = Vec::new();
    let mut found: Vec<Skill> = Vec::new();
    for root in skill_dirs(cwd, project) {
        if !root.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&root) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.path().join("SKILL.md"))
                .filter(|path| path.is_file())
                .collect(),
            Err(_) => continue,
        };
        // `sorted(root.glob("*/SKILL.md"))`: `Path` orders case-insensitively on Windows, which is where this
        // command normally runs (`PurePath._str_normcase`).
        files.sort_by_key(|path| path_text(path).to_lowercase());
        for file in files {
            let bytes = match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let text = decode_head(&bytes, FRONT_MATTER_CHARS);
            let meta = front_matter(&text);
            let name = match meta.get("name").filter(|name| !name.is_empty()) {
                Some(name) => name.clone(),
                // `meta.get("name") or f.parent.name`
                None => file
                    .parent()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            };
            let description = collapse(
                meta.get("description").map(String::as_str).unwrap_or(""),
                DESCRIPTION_CHARS,
            );
            let model_invocation = meta
                .get("disable-model-invocation")
                .map(|value| !matches!(value.trim().to_lowercase().as_str(), "true" | "yes" | "1"))
                .unwrap_or(true);
            let skill = Skill {
                name: name.clone(),
                description,
                path: file,
                model_invocation,
            };
            match order.iter().position(|known| *known == name) {
                Some(index) => found[index] = skill,
                None => {
                    order.push(name);
                    found.push(skill);
                }
            }
        }
    }
    found
}

/// `session.skill_dirs`: the person's own, then (in a folder they trust) the repository's
/// and cwd's. `dict.fromkeys` dedupes the two bases before both subdirectories are added for each.
pub fn skill_dirs(cwd: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![freehand_session::home().join("skills")];
    if !project {
        return dirs;
    }
    let resolved = resolve(cwd);
    let mut bases: Vec<PathBuf> = Vec::new();
    for base in [git_root(&resolved).unwrap_or_else(|| resolved.clone()), resolved] {
        if !bases.contains(&base) {
            bases.push(base);
        }
    }
    for base in bases {
        dirs.push(base.join(".agents").join("skills"));
        dirs.push(base.join(".freehand").join("skills"));
    }
    dirs
}

/// `session.front_matter`: `key: value` lines between the two `---` lines that open the file.
/// A value may be quoted, or run over the indented lines after `>` or `|`. Nothing else of YAML is read.
pub fn front_matter(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut lines = text.split('\n').map(strip_carriage);
    match lines.next() {
        Some(first) if first.trim() == "---" => {}
        _ => return out,
    }
    let mut key: Option<String> = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(open) = key.clone() {
            if line.starts_with(' ') || line.starts_with('\t') {
                let joined = format!("{} {}", out.get(&open).cloned().unwrap_or_default(), line.trim());
                out.insert(open, joined.trim().to_string());
                continue;
            }
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().is_empty() || name.trim_start().starts_with('#') {
            continue;
        }
        let name = name.trim().to_string();
        let value = value.trim();
        let stored = if matches!(value, ">" | "|" | ">-" | "|-") {
            String::new()
        } else {
            value.trim_matches(['"', '\'']).to_string()
        };
        key = Some(name.clone());
        out.insert(name, stored);
    }
    out
}

/// `session.trust`: `Some(true/false)` once the person said so for this project, else
/// `None`. A value edited by hand into something else reads as "not asked yet".
pub fn trust(settings: &serde_json::Map<String, Value>, cwd: &Path) -> Option<bool> {
    let projects = settings.get("projects")?.as_object()?;
    match projects.get(&project_key(cwd))?.as_str()? {
        "trusted" => Some(true),
        "untrusted" => Some(false),
        _ => None,
    }
}

fn project_key(cwd: &Path) -> String {
    let resolved = resolve(cwd);
    path_text(&git_root(&resolved).unwrap_or(resolved))
}

// ----------------------------------------------------------------------------------------------------------------------
// Small spellings borrowed from `session.py`

/// `Path.resolve()`: the absolute path with symlinks followed. Windows canonicalisation adds a `\\?\` prefix that
/// Python never prints, so it is dropped here rather than at every `display()`.
fn resolve(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match resolved.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped.to_string()),
        None => resolved,
    }
}

/// `str(path)` as Python spells it: no `\\?\` prefix, forward slashes turned back on Windows.
fn path_text(path: &Path) -> String {
    // Separators are only rewritten on Windows (X C3): on Unix a backslash is a legal file-name character, and
    // replacing '/' broke /commands, context blocks and trust keys.
    let text = path.to_string_lossy();
    let stripped = freehand_core::paths::strip_verbatim(&text);
    if cfg!(windows) {
        stripped.replace('/', "\\")
    } else {
        stripped
    }
}

/// `session.git_root`: the repository a folder is in, when it is in one. Shared with
/// `usercommands.command_dirs`, which looks for the project's slash commands beside the project's skills.
pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    let out = freehand_core::win::command(GIT[0])
        .args(&GIT[1..])
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return None;
    }
    // `Path(out.stdout.strip())` under CPython spells the result with backslashes on Windows; git prints forward
    // slashes there, so the separator is normalised before the path is ever joined and printed.
    if cfg!(windows) {
        text = text.replace('/', "\\");
    }
    Some(PathBuf::from(text))
}

fn strip_carriage(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// `f.read_text(encoding="utf-8", errors="replace")[:8000]`: the decoded head, never splitting a replacement.
fn decode_head(bytes: &[u8], limit: usize) -> String {
    String::from_utf8_lossy(bytes).chars().take(limit).collect()
}

/// `" ".join(text.split())[:500]`: whitespace collapsed, then cut to a character count, not a byte count.
fn collapse(text: &str, limit: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    first_chars(&joined, limit)
}

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[test]
    fn front_matter_reads_only_the_opening_block() {
        let meta = front_matter("---\nname: review\ndescription: >\n  a careful\n  read\n---\nname: body");
        assert_eq!(meta.get("name").map(String::as_str), Some("review"));
        assert_eq!(meta.get("description").map(String::as_str), Some("a careful read"));
        assert!(front_matter("name: no block").is_empty());
        assert_eq!(
            front_matter("---\nname: \"quoted\"\n---\n")
                .get("name")
                .map(String::as_str),
            Some("quoted")
        );
    }

    #[test]
    fn disable_model_invocation_accepts_yes_and_case() {
        let root = std::env::temp_dir().join(format!(
            "freehand-skills-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let skills_dir = root.join(".freehand").join("skills");
        for (name, value) in [
            ("plain", None),
            ("true", Some("true")),
            ("yes", Some("YES")),
            ("one", Some("1")),
            ("no", Some("no")),
        ] {
            let dir = skills_dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let flag = value
                .map(|value| {
                    format!(
                        "disable-model-invocation: {value}
"
                    )
                })
                .unwrap_or_default();
            std::fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---
name: {name}
description: test
{flag}---
"
                ),
            )
            .unwrap();
        }
        let found = skills(&root, true);
        let by_name: HashMap<&str, bool> = found
            .iter()
            .map(|skill| (skill.name.as_str(), skill.model_invocation))
            .collect();
        assert_eq!(by_name.get("plain"), Some(&true));
        assert_eq!(by_name.get("true"), Some(&false));
        assert_eq!(by_name.get("yes"), Some(&false));
        assert_eq!(by_name.get("one"), Some(&false));
        assert_eq!(by_name.get("no"), Some(&true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_listing_uses_the_first_hundred_characters_of_the_collapsed_description() {
        let long = "x".repeat(300);
        assert_eq!(
            first_chars(&collapse(&long, DESCRIPTION_CHARS), LISTED_CHARS)
                .chars()
                .count(),
            100
        );
        assert_eq!(collapse("  a \n b\tc ", DESCRIPTION_CHARS), "a b c");
    }
}
