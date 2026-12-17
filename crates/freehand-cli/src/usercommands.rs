//! Slash commands that are messages: the person's own (a Markdown file each), the skills by name, and the two that
//! come with Freehand (`/init`, `/review`).
//!
//! Ported from `usercommands.command_dirs`. Typed as `/name more words`, they are sent as the text they stand for, with
//! the words put in at `$ARGUMENTS` (or appended). They decide nothing for the model: they are what the person would
//! have typed, kept. 0.1.3 applies the same expansion to `-p` (`cli.reasoning_round_trip.call`) and to the interactive submit
//! (`ui.diff_view`); the headless paths here call [`expand`] before writing `task.md`, exactly as upstream does.
//!
//! Where they are looked for, a later one replacing an earlier one of the same name:
//!   `~/.freehand/commands/NAME.md`              the person's own
//!   `<repository>/.freehand/commands/NAME.md`   the project's, in a folder the person trusts (as its skills)
//!
//! A file may open with `---` lines holding `description: ...`, shown in the `/` menu.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::skills::{front_matter, git_root, skills};

/// `NAME = re.compile(r"[a-z0-9][a-z0-9_-]{0,39}")` (`usercommands.NAME`).
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    rest.len() <= 39
        && rest
            .iter()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '_' || *ch == '-')
}

/// `BUILTIN` (`usercommands.BUILTIN`): the two commands that come with Freehand, descriptions and bodies verbatim.
fn builtin(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "init" => Some((
            "write an AGENTS.md for this repository",
            "Look through this repository and write an AGENTS.md at its root for coding agents that work here: how \
             to set it up, build, lint and run the tests (the exact commands), how the code is laid out, and the \
             conventions and rules that matter here. Keep it short and specific to this repository. If there is an \
             AGENTS.md already, improve it rather than starting over.\n\n$ARGUMENTS",
        )),
        "review" => Some((
            "review the uncommitted changes",
            "Review my uncommitted changes (`git diff` and `git diff --staged`, and new files) as a careful reviewer \
             would: bugs, missed cases, and anything that does not do what it seems to mean, most important first, \
             each with the file and line. Do not change any file.\n\n$ARGUMENTS",
        )),
        _ => None,
    }
}

/// One command as the `/` menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: String,
    /// `"builtin"`, `"file"` or `"skill"`.
    pub kind: &'static str,
    pub path: String,
}

/// `command_dirs` (`usercommands.command_dirs`): the person's own, then the repository's and the cwd's under `.freehand`.
pub fn command_dirs(cwd: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![freehand_session::home().join("commands")];
    if project {
        let cwd = resolve(cwd);
        let mut bases: Vec<PathBuf> = Vec::new();
        for base in [git_root(&cwd).unwrap_or_else(|| cwd.clone()), cwd] {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
        for base in bases {
            dirs.push(base.join(".freehand").join("commands"));
        }
    }
    dirs
}

/// `available` (`usercommands.available`): one entry per name, in name order, with the names in `taken` (Freehand's own
/// page commands) left out because those keep their meaning.
pub fn available(cwd: &Path, project: bool, taken: &[String]) -> Vec<Command> {
    let mut found: BTreeMap<String, Command> = BTreeMap::new();
    for name in ["init", "review"] {
        let (about, _) = builtin(name).expect("both builtins exist");
        found.insert(
            name.to_string(),
            Command {
                name: name.to_string(),
                description: about.to_string(),
                kind: "builtin",
                path: String::new(),
            },
        );
    }
    for skill in skills(cwd, project) {
        let name = skill.name.to_lowercase();
        if !valid_name(&name) {
            continue;
        }
        let description = if skill.description.is_empty() {
            "a skill".to_string()
        } else {
            first_chars(&skill.description, 200)
        };
        found.insert(
            name.clone(),
            Command {
                name,
                description,
                kind: "skill",
                path: path_text(&skill.path),
            },
        );
    }
    for root in command_dirs(cwd, project) {
        if !root.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&root) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .extension()
                            .map(|ext| ext.eq_ignore_ascii_case("md"))
                            .unwrap_or(false)
                })
                .collect(),
            Err(_) => continue,
        };
        // `sorted(root.glob("*.md"))`: `Path` orders case-insensitively on Windows, which is where this normally runs.
        files.sort_by_key(|path| path_text(path).to_lowercase());
        for file in files {
            let Some(stem) = file.file_stem().map(|stem| stem.to_string_lossy().to_lowercase()) else {
                continue;
            };
            if !valid_name(&stem) {
                continue;
            }
            let bytes = match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let text: String = String::from_utf8_lossy(&bytes).chars().take(20_000).collect();
            let about = front_matter(&text)
                .get("description")
                .cloned()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| first_line(&text));
            found.insert(
                stem.clone(),
                Command {
                    name: stem,
                    description: first_chars(&collapse(&about), 200),
                    kind: "file",
                    path: path_text(&file),
                },
            );
        }
    }
    found
        .into_values()
        .filter(|command| !taken.iter().any(|name| name.trim_start_matches('/') == command.name))
        .collect()
}

/// `expand` (`usercommands.expand`): the message a `/name words` stands for, or `None` when no such command is here.
pub fn expand(cwd: &Path, text: &str, project: bool, taken: &[String]) -> Option<String> {
    let text = text.trim();
    let (head, rest) = match text.split_once(' ') {
        Some((head, rest)) => (head, rest.trim()),
        None => (text, ""),
    };
    let name = head.strip_prefix('/')?;
    let name = name.to_lowercase();
    let command = available(cwd, project, taken)
        .into_iter()
        .find(|command| command.name == name)?;
    let body = match command.kind {
        "builtin" => builtin(&name)?.1.to_string(),
        "skill" => format!(
            "Use the `{name}` skill: read {} first and follow it.\n\n$ARGUMENTS",
            command.path
        ),
        _ => {
            let bytes = std::fs::read(&command.path).ok()?;
            let text: String = String::from_utf8_lossy(&bytes).into_owned();
            without_front_matter(&text)
        }
    };
    let expanded = if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", rest)
    } else if !rest.is_empty() {
        format!("{}\n\n{}", body.trim_end(), rest)
    } else {
        body
    };
    Some(expanded.trim().to_string())
}

/// `_without_front_matter` (`usercommands._without_front_matter`).
fn without_front_matter(text: &str) -> String {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if lines.first().map(|line| line.trim()) == Some("---") {
        for (index, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" {
                return lines[index + 1..].join("\n");
            }
        }
    }
    text.to_string()
}

/// `_first_line` (`usercommands._first_line`): the first non-blank line without its leading `#`s.
fn first_line(text: &str) -> String {
    for line in without_front_matter(text).split('\n') {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_start_matches('#').trim().to_string();
        }
    }
    String::new()
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `Path.resolve()` without Python's spelling difference: Windows canonicalisation adds a `\\?\` prefix that never
/// reaches the paths printed here.
fn resolve(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match resolved.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped.to_string()),
        None => resolved,
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_regex_upstream_uses() {
        assert!(valid_name("init"));
        assert!(valid_name("my_cmd-2"));
        assert!(!valid_name("Init"));
        assert!(!valid_name("_x"));
        assert!(!valid_name(""));
        assert!(!valid_name(&"a".repeat(41)));
    }

    #[test]
    fn front_matter_is_skipped_and_arguments_replace_the_marker() {
        assert_eq!(without_front_matter("---\na: b\n---\nbody"), "body");
        assert_eq!(without_front_matter("body"), "body");
        assert_eq!(first_line("---\nd: x\n---\n\n# Title here\nbody"), "Title here");
    }
}
