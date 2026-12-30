//! `session.skills` / `session.skill_dirs` / `session.front_matter` / `session.git_root` and the `<context>`
//! block that lists them (moved here from `freehand-cli` so the CLI, the web server and ACP share one
//! implementation; F87/F111).

use freehand_core::keys as k;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::paths;

/// `GIT` (`session.GIT`): the repository's own config must not name a program to run (`core.fsmonitor=false`).
const GIT: [&str; 3] = ["git", "-c", "core.fsmonitor=false"];

/// How many bytes of a `SKILL.md` the header is read from (`session._skill_lines`, 0.2.0: 64 KiB).
const HEADER_BYTES: usize = 64 * 1024;

/// The description kept per skill (`session.GIT`), and the part of it the listing prints (`cli.parse`).
pub const DESCRIPTION_CHARS: usize = 500;
const LISTED_CHARS: usize = 100;

/// `PROJECT_FILES` (`session.PROJECT_FILES`): the instruction files looked for from the repository root to cwd.
pub const PROJECT_FILES: (&str, &str) = ("AGENTS.md", "CLAUDE.md");

/// `session.INSTRUCTION_FALLBACKS`: read when a directory has no `AGENTS.md` (0.1.6).
pub const INSTRUCTION_FALLBACKS: [&str; 1] = ["CLAUDE.md"];

/// One installed skill, as the listing prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    /// `source` (`session.skills`, 0.2.0): where the skill was found — `shared` (`~/.agents/skills`),
    /// `freehand` (`$FREEHAND_HOME/skills`) or `project` (the repository's or cwd's own).
    pub source: &'static str,
    /// `session._model_invocation` (`session._model_invocation`, 0.1.4): `disable-model-invocation: true|yes|1` keeps a
    /// skill out of the model's `<context>` block while leaving it available to the person. A header that was cut
    /// short by the scan budget never disables it: the line may have been outside what was read.
    pub model_invocation: bool,
}

/// `session.skills`: one entry per name, later directories replacing earlier ones in place.
pub fn skills(cwd: &Path, project: bool) -> Vec<Skill> {
    let mut order: Vec<String> = Vec::new();
    let mut found: Vec<Skill> = Vec::new();
    for (root, source) in skill_roots(cwd, project) {
        let mut entries: Vec<PathBuf> = match std::fs::read_dir(&root) {
            Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
            Err(_) => continue,
        };
        // `sorted(root.iterdir())`: `Path` orders case-insensitively on Windows, which is where this command
        // normally runs (`PurePath._str_normcase`).
        entries.sort_by_key(|path| path_text(path).to_lowercase());
        for entry in entries {
            let file = entry.join("SKILL.md");
            if !file.is_file() {
                continue;
            }
            let bytes = match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let lines = skill_lines(&bytes);
            let (meta, complete) = parse_header(lines.iter().map(String::as_str));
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
            let model_invocation = complete
                && meta
                    .get("disable-model-invocation")
                    .map(|value| !matches!(value.trim().to_lowercase().as_str(), "true" | "yes" | "1"))
                    .unwrap_or(true);
            let skill = Skill {
                name: name.clone(),
                description,
                path: file,
                source,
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

/// `_skill_lines` (`session._skill_lines`, 0.2.0): the lines of a `SKILL.md` within the scan budget.
///
/// The read stops at the budget even in the middle of a line, and a last line that was cut short is dropped: a
/// truncated field could give the skill a different name. The first line is decoded as UTF-8 with a byte-order mark
/// removed, the rest as plain UTF-8; invalid bytes are replaced, as Python's `errors="replace"` does.
fn skill_lines(bytes: &[u8]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut remaining = HEADER_BYTES;
    let mut rest = bytes;
    let mut first = true;
    while remaining > 0 && !rest.is_empty() {
        let chunk = &rest[..remaining.min(rest.len())];
        let (line, used, newline) = match chunk.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&chunk[..=at], at + 1, true),
            None => (chunk, chunk.len(), false),
        };
        remaining -= used;
        rest = &rest[used..];
        if !newline && remaining == 0 {
            break;
        }
        let text = String::from_utf8_lossy(line).into_owned();
        let text = if first {
            text.trim_start_matches('\u{feff}').to_string()
        } else {
            text
        };
        first = false;
        lines.push(text);
    }
    lines
}

/// `session.skill_dirs`: the person's own, then (in a folder they trust) the repository's and cwd's.
pub fn skill_dirs(cwd: &Path, project: bool) -> Vec<PathBuf> {
    skill_roots(cwd, project).into_iter().map(|(dir, _)| dir).collect()
}

/// `session.skill_dirs` (0.2.0): the skill roots in increasing order of precedence, with their source for Settings.
///
/// The shared `~/.agents/skills` is the person's own as well, but only when FreeHand's home *is* `~/.freehand`: an
/// isolated profile (`FREEHAND_HOME` pointing elsewhere) keeps to its own directory.
pub fn skill_roots(cwd: &Path, project: bool) -> Vec<(PathBuf, &'static str)> {
    let home = paths::user_home();
    let managed = paths::home();
    let mut dirs: Vec<(PathBuf, &'static str)> = Vec::new();
    if managed == home.join(".freehand") {
        dirs.push((home.join(".agents").join("skills"), "shared"));
    }
    dirs.push((managed.join("skills"), "freehand"));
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
        // A trusted home is not a project override, even when using an isolated profile.
        if base == resolve(&home) {
            continue;
        }
        for folder in [".agents", ".freehand"] {
            let path = base.join(folder).join("skills");
            if !dirs.iter().any(|(known, _)| *known == path) {
                dirs.push((path, "project"));
            }
        }
    }
    dirs
}

/// `Path.resolve()` as this file uses it: the canonical path, without the `\\?\` prefix Windows adds.
fn resolve(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match resolved.to_string_lossy().strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped.to_string()),
        None => resolved,
    }
}

/// `session.front_matter`: `key: value` lines between the two `---` lines that open the file.
/// A value may be quoted, or run over the indented lines after `>` or `|`. Nothing else of YAML is read.
pub fn front_matter(text: &str) -> HashMap<String, String> {
    parse_header(text.split('\n').map(strip_carriage)).0
}

/// `_parse_header` (`session._parse_header`, 0.2.0): the fields, and whether a complete header was seen (or there
/// was no header at all). A header that runs past the lines given is reported incomplete, so that the caller can
/// keep the slash command and leave the model invocation alone.
pub fn parse_header<'a, I: Iterator<Item = &'a str>>(mut lines: I) -> (HashMap<String, String>, bool) {
    let mut out = HashMap::new();
    match lines.next() {
        Some(first) if first.trim() == "---" => {}
        _ => return (out, true),
    }
    let mut key: Option<String> = None;
    for line in lines {
        if line.trim_end() == "---" {
            return (out, true);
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
        let value = strip_carriage(value).trim();
        let stored = if matches!(value, ">" | "|" | ">-" | "|-") {
            String::new()
        } else if let Some(inner) = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')))
        {
            // A matching pair of quotes is removed; anything else is taken as written.
            inner.to_string()
        } else {
            value.to_string()
        };
        key = Some(name.clone());
        out.insert(name, stored);
    }
    // A later `disable-model-invocation` may be outside the scan budget. Keep the slash command only.
    (out, false)
}

/// `session.trust`: `Some(true/false)` once the person said so for this project, else
/// `None`. A value edited by hand into something else reads as "not asked yet".
pub fn trust(settings: &serde_json::Map<String, Value>, cwd: &Path) -> Option<bool> {
    trust_with(settings, cwd, None)
}

/// `trust(cwd, key)` (`session.trust`, 0.2.0): *key* is [`project_key`] from a caller that has it already —
/// finding it starts a git process.
pub fn trust_with(settings: &serde_json::Map<String, Value>, cwd: &Path, key: Option<&str>) -> Option<bool> {
    let projects = settings.get(k::PROJECTS)?.as_object()?;
    let key = match key {
        Some(key) => key.to_string(),
        None => project_key(cwd),
    };
    match projects.get(&key)?.as_str()? {
        "trusted" => Some(true),
        "untrusted" => Some(false),
        _ => None,
    }
}

/// `session.project_key`: the repository root, or the folder itself when it is not in one.
pub fn project_key(cwd: &Path) -> String {
    let resolved = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = git_root(&resolved).unwrap_or(resolved);
    path_text(&root)
}

/// `session.git_root`: the repository a folder is in, when it is in one.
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

/// `str(path)` as Python spells it: no `\\?\` prefix, forward slashes turned back on Windows.
pub fn path_text(path: &Path) -> String {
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

fn strip_carriage(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// `" ".join(text.split())[:500]`: whitespace collapsed, then cut to a character count, not a byte count.
pub fn collapse(text: &str, limit: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    first_chars(&joined, limit)
}

/// The listing's 100-character cut (`cli.parse`), kept public for `freehand-cli skills`.
pub fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `LISTED_CHARS` (`100`), exported for the CLI listing.
pub const LISTED_CHARS_EXPORT: usize = LISTED_CHARS;

/// `session.CUSTOM_CONTEXT_MAX` (0.2.1): characters kept of the `custom_context` setting (removed upstream in
/// 0.2.2; kept for 0.2.1 callers).
pub const CUSTOM_CONTEXT_MAX: usize = 20_000;

/// `session.custom_context` (0.2.1): the person's `custom_context` setting, trimmed; empty when unset.
pub fn custom_context(settings: &Map<String, Value>) -> String {
    settings
        .get("custom_context")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

/// `session.custom_context_block` (0.2.1): the setting as the block put in front of a later message, or "".
///
/// Upstream 0.2.2 removed the `custom_context` setting and this block from `session.context_block`; the helper is
/// kept so 0.2.1 callers in this workspace still build, and no longer feeds [`context_block`].
pub fn custom_context_block(settings: &Map<String, Value>) -> String {
    let text = custom_context(settings);
    if text.is_empty() {
        String::new()
    } else {
        format!("<custom_context>\n{text}\n</custom_context>\n\n")
    }
}

/// `session.context_block` (0.2.2): environment, user/project instruction files, skills and the MCP server names.
///
/// `mcp_names` is what the caller knows (the person's settings plus, for ACP, the session's private servers);
/// `own_command` is how the model's bash reaches them. Settings are loaded only when `mcp_names` is `None`; the
/// 0.2.1 `custom_context` prefix is gone.
pub fn context_block(
    cwd: &Path,
    max_chars: usize,
    project: bool,
    mcp_names: Option<&[String]>,
    own_command: &str,
) -> String {
    match mcp_names {
        Some(names) => context_block_with_names(cwd, max_chars, project, names, own_command),
        None => {
            let settings = crate::settings::load_settings();
            let names = mcp_server_names(&settings);
            context_block_with_names(cwd, max_chars, project, &names, own_command)
        }
    }
}

/// [`context_block`] with the settings injected, so callers that already hold them skip the disk read and tests can
/// check the block without touching `$FREEHAND_HOME`. `mcp_names` still wins when given; `settings` only supplies
/// the server names. The `custom_context` setting is ignored (removed upstream in 0.2.2).
pub fn context_block_with_settings(
    cwd: &Path,
    max_chars: usize,
    project: bool,
    mcp_names: Option<&[String]>,
    own_command: &str,
    settings: &Map<String, Value>,
) -> String {
    match mcp_names {
        Some(names) => context_block_with_names(cwd, max_chars, project, names, own_command),
        None => {
            let names = mcp_server_names(settings);
            context_block_with_names(cwd, max_chars, project, &names, own_command)
        }
    }
}

fn context_block_with_names(
    cwd: &Path,
    max_chars: usize,
    project: bool,
    names: &[String],
    own_command: &str,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("<environment>\n{}\n</environment>", environment(cwd)));
    let mut files: Vec<(PathBuf, &str)> = Vec::new();
    if let Some(user) = user_file() {
        files.push((user, "user_instructions"));
    }
    if project {
        files.extend(
            project_files(cwd)
                .into_iter()
                .map(|path| (path, "project_instructions")),
        );
    }
    for (path, tag) in files {
        let shown = path_text(&path);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // `len(text)` is a Python character count, so the cut is by `char`, never by byte.
        let text = if text.chars().count() > max_chars {
            let kept: String = text.chars().take(max_chars).collect();
            format!("{kept}\n…[truncated; full file: {shown}]")
        } else {
            text
        };
        parts.push(format!("<{tag} path=\"{shown}\">\n{}\n</{tag}>", text.trim()));
    }
    parts.extend(skills_section(cwd, project));
    if !names.is_empty() {
        parts.push(mcp_note(names, own_command));
    }
    format!("<context>\n{}\n</context>\n\n", parts.join("\n"))
}

fn skills_section(cwd: &Path, project: bool) -> Vec<String> {
    // `session.skills` (0.1.4): a skill with `disable-model-invocation` stays out of the model's context.
    let listed: Vec<_> = skills(cwd, project)
        .into_iter()
        .filter(|skill| skill.model_invocation)
        .collect();
    if listed.is_empty() {
        return Vec::new();
    }
    let rows = listed
        .iter()
        .map(|skill| format!("- {}: {} ({})", skill.name, skill.description, path_text(&skill.path)))
        .collect::<Vec<_>>()
        .join("\n");
    vec![format!(
        "<skills>\nInstructions the person keeps for particular kinds of task, one file each. Read a file when your \
         task matches its description.\n{rows}\n</skills>"
    )]
}

/// `mcp.note`: the names and how bash reaches each server.
pub fn mcp_note(names: &[String], command: &str) -> String {
    format!(
        "<mcp_servers>\nMCP servers the person has set up, reached from bash: `{command} tools <server>` lists a \
         server's tools, `{command} tools <server> <tool>` shows one with its input schema, and `{command} call \
         <server> <tool> '<JSON arguments>'` calls it.\n{}\n</mcp_servers>",
        names
            .iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn environment(cwd: &Path) -> String {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|value| !value.is_empty())
        .and_then(|value| {
            Path::new(&value)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "sh".to_string());
    let now = crate::store::LocalTime::now();
    let mut lines = vec![
        format!("cwd: {}", path_text(cwd)),
        format!("os: {} ({})", os_name(), machine()),
        format!("shell: {shell} (commands run in bash -lc)"),
        format!("date: {:04}-{:02}-{:02}", now.year, now.month, now.day),
    ];
    if let Some(root) = git_root(cwd) {
        lines.push(format!("git repository: {}", path_text(&root)));
    }
    lines.join("\n")
}

fn os_name() -> String {
    if cfg!(windows) {
        // `platform.release()` on Windows 10 and 11 is "10" (`platform.system()` is "Windows").
        "Windows 10".to_string()
    } else if cfg!(target_os = "macos") {
        "macOS".to_string()
    } else {
        "Linux".to_string()
    }
}

fn machine() -> String {
    // `platform.machine()`: the Windows spelling is the environment's, the Unix one is `uname -m`.
    std::env::var("PROCESSOR_ARCHITECTURE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

/// `session.user_file`: the person's own AGENTS.md in `$FREEHAND_HOME`.
fn user_file() -> Option<PathBuf> {
    let path = paths::home().join("AGENTS.md");
    path.is_file().then_some(path)
}

/// `session.project_files`: AGENTS.md (or CLAUDE.md) from the repository root to cwd.
pub fn project_files(cwd: &Path) -> Vec<PathBuf> {
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let root = git_root(&cwd).unwrap_or_else(|| cwd.clone());
    let mut dirs: Vec<PathBuf> = vec![cwd.clone()];
    for parent in cwd.ancestors().skip(1) {
        if parent == root {
            dirs.push(parent.to_path_buf());
            break;
        }
        if root.starts_with(parent) {
            // A parent of the repository root is not part of it.
            break;
        }
        dirs.push(parent.to_path_buf());
    }
    let mut names: Vec<String> = vec!["AGENTS.md".to_string()];
    // An unreadable setting may have disabled optional instructions, so nothing but AGENTS.md applies then
    // (`session.instructions`, 0.2.0). A key that is not a list is read as the default, as `isinstance` does.
    let fallbacks: Vec<Value> = match crate::settings::read_settings() {
        Ok(settings) => match settings.get(k::INSTRUCTION_FALLBACKS) {
            Some(Value::Array(list)) => list.clone(),
            _ => INSTRUCTION_FALLBACKS
                .iter()
                .map(|name| Value::String((*name).to_string()))
                .collect(),
        },
        Err(_) => Vec::new(),
    };
    for fallback in fallbacks {
        let Some(name) = fallback.as_str() else { continue };
        let plain = !name.is_empty()
            && !name.starts_with('.')
            && !name.contains('\\')
            && !name.contains('/')
            && Path::new(name).file_name().and_then(|value| value.to_str()) == Some(name)
            && !names.iter().any(|existing| existing == name);
        if plain {
            names.push(name.to_string());
        }
    }
    let mut found = Vec::new();
    for dir in dirs.into_iter().rev() {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                found.push(candidate);
                break;
            }
        }
    }
    found
}

/// `shlex.quote`: bare when every character is safe, otherwise single-quoted with `'\''`.
pub fn shlex_quote(text: &str) -> String {
    let safe = |ch: char| ch.is_alphanumeric() || "@%+=:,./-_".contains(ch);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// `shutil.which` (`cli._dir_bytes`) for one name: `PATH`, plus `PATHEXT` suffixes on Windows.
fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let mut extensions = vec![String::new()];
    if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        extensions.extend(pathext.split(';').filter(|part| !part.is_empty()).map(str::to_string));
    }
    for directory in std::env::split_paths(&path) {
        for extension in &extensions {
            let candidate = directory.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// `session.own_command`: `freehand` when that name on PATH is this installation, else the
/// quoted executable (upstream: the interpreter plus `-m freehand`).
pub fn own_command() -> String {
    if let Some(found) = which("freehand") {
        if let (Some(found_dir), Ok(exe)) = (found.parent(), std::env::current_exe()) {
            if exe.parent().is_some_and(|dir| dir == found_dir) {
                return "freehand".to_string();
            }
        }
    }
    match std::env::current_exe() {
        Ok(exe) => shlex_quote(&exe.to_string_lossy()),
        Err(_) => "freehand".to_string(),
    }
}

/// `mcp.servers`: the settings entries that say how to start (an object with `command` or `url`), in order.
pub fn mcp_server_names(settings: &serde_json::Map<String, Value>) -> Vec<String> {
    let truthy = |value: Option<&Value>| match value {
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        _ => false,
    };
    settings
        .get("mcp_servers")
        .and_then(Value::as_object)
        .map(|servers| {
            servers
                .iter()
                .filter(|(_, spec)| {
                    spec.as_object()
                        .is_some_and(|object| truthy(object.get("command")) || truthy(object.get("url")))
                })
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}
