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

/// `expand` (`usercommands.expand`): the message a `/name words` stands for, or the inline-skill expansion of an
/// ordinary message. `None` only when a leading `/name` names no command here (and the message is not a skill
/// mention).
pub fn expand(cwd: &Path, text: &str, project: bool, taken: &[String]) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (head, args) = match text.find(char::is_whitespace) {
        Some(index) => (&text[..index], text[index..].trim()),
        None => (text, ""),
    };
    if !head.starts_with('/') {
        return Some(expand_inline(cwd, text, project, taken));
    }
    let name = head[1..].to_lowercase();
    let commands = available(cwd, project, taken);
    let command = commands.iter().find(|command| command.name == name)?;
    let body = match command.kind {
        "builtin" => builtin(&name)?.1.to_string(),
        "skill" => return Some(with_skills(args, &inline_names(text), &commands, &name)),
        _ => {
            let bytes = std::fs::read(&command.path).ok()?;
            let text: String = String::from_utf8_lossy(&bytes).into_owned();
            without_front_matter(&text)
        }
    };
    let expanded = if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", args)
    } else if !args.is_empty() {
        format!("{}\n\n{}", body.trim_end(), args)
    } else {
        body
    };
    Some(expanded.trim().to_string())
}

/// `INLINE = re.compile(r"(?<!\S)/([a-z0-9][a-z0-9_-]{0,39})(?![\w/.-])", re.I)`: a skill named inside a message.
///
/// Rust's regex has no lookbehind/lookahead, so the boundaries are checked by hand around the same name shape.
pub fn inline_names(text: &str) -> Vec<String> {
    let visible = prose(text);
    let chars: Vec<(usize, char)> = visible.char_indices().collect();
    let mut names: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let (byte_at, ch) = chars[index];
        if ch != '/' {
            index += 1;
            continue;
        }
        // `(?<!\S)`: start of text or after whitespace.
        let preceded_by_space = index == 0 || chars[index - 1].1.is_whitespace();
        let next = chars.get(index + 1).map(|(_, ch)| *ch);
        let starts_name = next.is_some_and(|c| c.is_ascii_alphanumeric());
        if !preceded_by_space || !starts_name {
            index += 1;
            continue;
        }
        // Greedy `[a-z0-9][a-z0-9_-]{0,39}`, case-insensitive for the ASCII letters.
        let mut end = index + 1;
        while end < chars.len() && end < index + 41 {
            let c = chars[end].1;
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                end += 1;
            } else {
                break;
            }
        }
        let after = chars.get(end).map(|(_, ch)| *ch);
        let boundary = after.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '/' || c == '.' || c == '-'));
        if boundary {
            let name: String = chars[index + 1..end].iter().map(|(_, ch)| *ch).collect();
            let name = name.to_lowercase();
            if !names.contains(&name) {
                names.push(name);
            }
            index = end;
        } else {
            // Overlong name or a trailing word char: no match at this slash.
            index += 1;
        }
        let _ = byte_at;
    }
    names
}

/// `prose`: hide code (fenced blocks and inline backticks) from completion and expansion, including unfinished
/// examples while typing.
pub fn prose(text: &str) -> String {
    if !text.contains('`') && !text.contains("~~~") {
        return text.to_string();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut ticks: Option<String> = None;
    for line in text.split('\n') {
        if let Some((ch, count)) = fence {
            let marker = line.trim();
            if marker.chars().count() >= count && marker.chars().all(|c| c == ch) {
                fence = None;
            }
            lines.push(String::new());
            continue;
        }
        if let Some(opened) = fence_open(line) {
            fence = Some(opened);
            lines.push(String::new());
            continue;
        }
        let mut out = String::new();
        let chars: Vec<char> = line.chars().collect();
        let mut at = 0usize;
        while at < chars.len() {
            if chars[at] == '`' {
                let mut end = at;
                while end < chars.len() && chars[end] == '`' {
                    end += 1;
                }
                let part: String = chars[at..end].iter().collect();
                ticks = match ticks {
                    Some(ref open) if *open == part => None,
                    Some(open) => Some(open),
                    None => Some(part),
                };
                out.push_str(&chars[at..end].iter().collect::<String>());
                at = end;
            } else {
                let mut end = at;
                while end < chars.len() && chars[end] != '`' {
                    end += 1;
                }
                if ticks.is_none() {
                    out.extend(&chars[at..end]);
                }
                at = end;
            }
        }
        lines.push(out);
    }
    lines.join("\n")
}

/// The opening fence of `\s*(`{3,}|~{3,})`, as its character and length.
fn fence_open(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    (count >= 3).then_some((ch, count))
}

/// `_with_skills`: leading-skill note prepended to *text*, inline-skill notes appended at the end.
fn with_skills(text: &str, names: &[String], commands: &[Command], leading: &str) -> String {
    let skill_path = |name: &str| -> Option<&str> {
        commands
            .iter()
            .find(|command| command.kind == "skill" && command.name == name)
            .map(|command| command.path.as_str())
    };
    let note = |name: &str| -> String {
        format!(
            "Use the `{name}` skill: read {} first and follow it.",
            skill_path(name).unwrap_or("")
        )
    };
    let notes: Vec<String> = names
        .iter()
        .filter(|name| skill_path(name).is_some() && name.as_str() != leading)
        .map(|name| note(name))
        .collect();
    let mut text = text.to_string();
    if !leading.is_empty() && skill_path(leading).is_some() {
        text = format!("{}\n\n{}", note(leading), text);
        text = text.trim_end().to_string();
    }
    if notes.is_empty() {
        text
    } else {
        format!("{}\n\n{}", text.trim_end(), notes.join("\n"))
    }
}

/// `expand_inline`: add the skill notes for `/skill` mentions inside an ordinary message.
pub fn expand_inline(cwd: &Path, text: &str, project: bool, taken: &[String]) -> String {
    let names = if text.contains('/') {
        inline_names(text)
    } else {
        Vec::new()
    };
    if names.is_empty() {
        return text.to_string();
    }
    if !names.iter().any(|name| {
        available(cwd, project, taken)
            .iter()
            .any(|command| command.kind == "skill" && command.name == *name)
    }) {
        // `_with_skills` would return the text unchanged; avoid reading directories twice more.
        return text.to_string();
    }
    let commands = available(cwd, project, taken);
    with_skills(text, &names, &commands, "")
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

    fn skill_project(tag: &str, names: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freehand-usercommands-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for name in names {
            let skill = dir.join(".agents").join("skills").join(name);
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: demo\n---\nSteps\n"),
            )
            .unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_skill_named_in_the_middle_of_a_message_is_expanded() {
        let dir = skill_project("inline", &["deploy"]);
        let out = expand(&dir, "please /deploy staging", true, &[]).unwrap();
        assert!(out.starts_with("please /deploy staging"), "{out}");
        assert!(out.contains("Use the `deploy` skill"), "{out}");
        let untouched = expand(&dir, "see /nothing and a/deploy and /usr/bin", true, &[]).unwrap();
        assert_eq!(untouched, "see /nothing and a/deploy and /usr/bin");
        let fenced = expand(&dir, "x\n```\n/deploy\n```", true, &[]).unwrap();
        assert_eq!(fenced, "x\n```\n/deploy\n```");
        assert_eq!(inline_names("a /deploy /Deploy\n`b` /x-y"), vec!["deploy", "x-y"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skill_combinations_and_code_examples() {
        let dir = skill_project("combo", &["audit", "deploy"]);
        for text in [
            "/audit then /deploy and /audit",
            "/audit\n/deploy",
            "check /audit\n/deploy",
        ] {
            let out = expand(&dir, text, true, &[]).unwrap();
            assert_eq!(out.matches("Use the `audit` skill").count(), 1, "{text} -> {out}");
            assert_eq!(out.matches("Use the `deploy` skill").count(), 1, "{text} -> {out}");
        }
        for text in [
            "show `run /deploy now`",
            "``code ` /deploy ` ``",
            "example\n~~~~\n```\n /deploy\n~~~~",
        ] {
            assert!(inline_names(text).is_empty(), "{text:?}");
        }
        assert_eq!(prose("show `run /deploy now`"), "show ``");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leading_skill_with_other_inline_skills_gets_one_note_each() {
        let dir = skill_project("leading", &["audit", "deploy"]);
        let out = expand(&dir, "/audit then /deploy", true, &[]).unwrap();
        assert!(out.starts_with("Use the `audit` skill:"), "{out}");
        assert!(out.contains("then /deploy"), "{out}");
        assert_eq!(out.matches("Use the `deploy` skill:").count(), 1, "{out}");
        let leading_skill = expand(&dir, "/deploy staging", true, &[]).unwrap();
        assert!(leading_skill.starts_with("Use the `deploy` skill:"), "{leading_skill}");
        assert!(leading_skill.ends_with("staging"), "{leading_skill}");
        assert_eq!(leading_skill.matches("Use the `deploy` skill").count(), 1);
        assert_eq!(expand(&dir, "/nothing here", true, &[]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
