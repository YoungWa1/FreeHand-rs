//! Search and listing routes: `G9`–`G13` and `G26`.
//!
//! | # | route | source |
//! |---|---|---|
//! | G9 | `GET /api/archived` | `server.Hub.commands` |
//! | G10 | `GET /api/commands` | `server.Hub.commands`, `usercommands.command_dirs`, `session.clean_title` |
//! | G12 | `GET /api/search?q=` | `server.Hub.commands`, `339-370`, `384-390` |
//! | G13 | `GET /api/files?q=` | `server.Hub.commands`, `574-593` |
//! | G26 | `GET /api/sessions/{sid}/models` | `server.Hub.commands`, `793-799` |
//!
//! What the five share is that they *read* the tree and never write it: archived sessions, the `/` menu, the
//! sidebar's search, the `@` mention list, and the model list of an open session.
//!
//! Three differences from `server.py`, each visible to a caller and recorded in the report:
//!
//! * **An open session's model list comes from the connection profile, not from its provider.** Upstream discovers
//!   from the session's own service and answers `502 discovery_*` when that cannot be reached. This web process
//!   does no discovery; without a saved list it answers the same `502 discovery_network` envelope. `GET /api/models`
//!   keeps the installation-wide public catalogue.
//! * **No timeout around `git`.** `G13` runs `git ls-files` with the same arguments as the source but without the
//!   ten-second timeout, for the reason `control::git_root` records: a timeout needs a thread and a kill this slice
//!   does not pay for. The walk fallback is streamed: it stops `FILES_MAX` entries in, so a huge tree is never held
//!   in memory.
//! * **`q` is cut by characters, not bytes.** Python's `q[:200]` counts code points; so does `truncate`, and the
//!   search excerpt is sliced the same way, so a Chinese query neither panics nor splits a character.
//!
//! Command `kind` is one of `"builtin"` (`/init`, `/review`), `"skill"` (a `SKILL.md` under one of the skill
//! directories) and `"file"` (a Markdown file under a `.freehand/commands/` directory), as `usercommands.available`
//! documents. Names the page itself owns (`PAGE_COMMANDS`, `server.PAGE_COMMANDS`) are left out.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Map, Value};

use crate::control::{self, Controller, RouteError};
use crate::http::auth::{AllowedGet, AllowedPost};
use crate::http::blocking;
use crate::http::body::JsonBody;
use crate::http::reply;
use crate::http::routes_settings::truthy;
use crate::hub::Hub;

// ---- the constants of `server.IMAGE_MAX` and `usercommands.NAME` --------------------------------------------------

/// `FILES_MAX` (`server.FILES_MAX`): files looked through for an `@` mention, before the 30 shown are picked.
pub const FILES_MAX: usize = 20_000;
/// `hits[:30]` (`server.IMAGE_MAX`): what the `@` menu shows.
pub const FILES_SHOWN: usize = 30;
/// `Hub.search(q, limit=40)` (`server.Hub.search`).
pub const SEARCH_LIMIT: usize = 40;
/// `q = str(query.get("q") or "")[:200]` (`server.Hub.search`), in characters.
pub const Q_MAX: usize = 200;
/// `found_projects(...)[:10]` (`server.Hub.search`).
pub const PROJECTS_SHOWN: usize = 10;
/// `PAGE_COMMANDS` (`server.PAGE_COMMANDS`): the page's own slash commands, which a file or skill may not take over.
/// 0.2.0 adds `add-dir` and `remove-dir` (`session.set_additional_directory`'s two commands).
pub const PAGE_COMMANDS: [&str; 19] = [
    "new",
    "model",
    "effort",
    "diff",
    "undo",
    "rewind",
    "context",
    "rename",
    "export",
    "copy",
    "mcp",
    "skills",
    "login",
    "settings",
    "help",
    "pin",
    "archive",
    "add-dir",
    "remove-dir",
];
/// `USERCOMMANDS.NAME` (`usercommands.NAME`): what a command file or a skill may be called.
const COMMAND_NAME_MAX: usize = 40;

// ---- G9: archived sessions ----------------------------------------------------------------------------------------

/// `GET /api/archived` (`server.Handler.reply`): a project's archived sessions, which the sidebar's list leaves out.
///
/// `no_project=1` selects the ones with no project; otherwise `path` names the project. The source compares
/// `project_path(s)` with `str(query.get("path") or "")`, so a missing `path` is the empty string — which matches no
/// session unless its `session.json` literally holds `"project": ""`. That is copied, not "fixed" to a working
/// default. Order is `all_sessions()`'s: the one written to last first.
pub(crate) async fn g_archived(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    let project = if query.get("no_project").map(String::as_str) == Some("1") {
        None
    } else {
        Some(query.get("path").cloned().unwrap_or_default())
    };
    let hub = Arc::clone(&hub);
    // `listed_sessions` walks every session folder (X D8).
    let hits = blocking::run(move || {
        let found = control::listed_sessions(&hub.sessions_root());
        let controllers = hub.controller_snapshot();
        let hits = found
            .iter()
            .filter(|info| {
                truthy(info.get("archived"))
                    && truthy(info.get("interactive"))
                    && control::project_path(info).as_deref() == project.as_deref()
            })
            .map(|info| control::row(info, &controllers))
            .collect::<Vec<Value>>();
        Ok::<_, RouteError>(hits)
    })
    .await?;
    Ok(reply::json(StatusCode::OK, json!({ "hits": hits })))
}

// ---- G10: slash commands ------------------------------------------------------------------------------------------

/// `GET /api/commands` (`server.Hub.commands`): the page's `/` menu.
///
/// The 400 comes from `hub.location` before the 404 from `hub.controller`, in that order, exactly as the source's
/// argument evaluation does. `session=sid` is optional: without it the folder decides whether the project's own
/// commands are included, which is also the trust rule for its skills.
pub(crate) async fn g_commands(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    let location = query_location(&hub, &query)?;
    let sid = query.get("session").cloned().unwrap_or_default();
    let controller = if sid.is_empty() {
        None
    } else {
        Some(hub.controller_async(&sid).await?)
    };
    // `commands_for` reads user command/skill directories and config (X D8).
    let hub_for_work = Arc::clone(&hub);
    let commands = blocking::run(move || {
        Ok::<_, RouteError>(commands_for(&hub_for_work, location.as_deref(), controller.as_deref()))
    })
    .await?;
    Ok(reply::json(StatusCode::OK, json!({ "commands": commands })))
}

/// One row of `usercommands.available`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Command {
    name: String,
    description: String,
    kind: &'static str,
    path: String,
}

/// `Hub.commands` (`server.Hub.commands`) → `usercommands.available`.
fn commands_for(hub: &Hub, cwd: Option<&Path>, controller: Option<&Controller>) -> Vec<Value> {
    let base: PathBuf = match controller {
        Some(controller) => controller.cwd().to_path_buf(),
        None => cwd.map(Path::to_path_buf).unwrap_or_else(|| hub.freehand_home()),
    };
    let project = match controller {
        Some(controller) => !matches!(
            read_config(controller.dir()).get("project_instructions"),
            Some(Value::Bool(false))
        ),
        None => {
            let settings = control::load_settings(hub.settings_path.as_deref());
            cwd.map(|folder| control::trust_for(folder, &settings) == Some(true))
                .unwrap_or(false)
        }
    };
    let commands = usercommands(&hub.freehand_home(), &base, project);
    commands
        .into_iter()
        .map(|command| {
            json!({
                "name": command.name,
                "description": command.description,
                "kind": command.kind,
            })
        })
        .collect()
}

/// `usercommands.available`: built-ins, then skills, then command files, each replacing an
/// earlier one of the same name, less the page's own names, sorted by name.
fn usercommands(home: &Path, cwd: &Path, project: bool) -> Vec<Command> {
    let mut found: Vec<Command> = Vec::new();

    for (name, description, _) in BUILTIN {
        found.push(Command {
            name: name.to_string(),
            description: description.to_string(),
            kind: "builtin",
            path: String::new(),
        });
    }

    for skill in skills(home, cwd, project) {
        let name = skill.name.to_lowercase();
        if !command_name_ok(&name) {
            continue;
        }
        let description = truncate(&collapse(&skill.description), 200);
        let description = if description.is_empty() {
            "a skill".to_string()
        } else {
            description
        };
        upsert(
            &mut found,
            Command {
                name,
                description,
                kind: "skill",
                path: skill.path,
            },
        );
    }

    for root in command_dirs(home, cwd, project) {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().map(|ext| ext == "md").unwrap_or(false))
            .collect();
        files.sort();
        for file in files {
            let name = file
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !command_name_ok(&name) {
                continue;
            }
            let Some(text) = read_head(&file, 20_000) else {
                continue;
            };
            let about = front_matter(&text)
                .get("description")
                .filter(|text| !text.is_empty())
                .cloned()
                .unwrap_or_else(|| first_line(&text));
            let description = truncate(&collapse(&about), 200);
            upsert(
                &mut found,
                Command {
                    name,
                    description,
                    kind: "file",
                    path: file.to_string_lossy().into_owned(),
                },
            );
        }
    }

    let taken: HashSet<&str> = PAGE_COMMANDS.iter().copied().collect();
    let mut commands: Vec<Command> = found
        .into_iter()
        .filter(|command| !taken.contains(command.name.as_str()))
        .collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

/// `BUILTIN` (`usercommands.BUILTIN`): the two that come with Freehand. Only the first tuple element is shown.
const BUILTIN: [(&str, &str, &str); 2] = [
    (
        "init",
        "write an AGENTS.md for this repository",
        "Look through this repository and write an AGENTS.md at its root for coding agents that work here: how to \
         set it up, build, lint and run the tests (the exact commands), how the code is laid out, and the \
         conventions and rules that matter here. Keep it short and specific to this repository. If there is an \
         AGENTS.md already, improve it rather than starting over.\n\n$ARGUMENTS",
    ),
    (
        "review",
        "review the uncommitted changes",
        "Review my uncommitted changes (`git diff` and `git diff --staged`, and new files) as a careful reviewer \
         would: bugs, missed cases, and anything that does not do what it seems to mean, most important first, each \
         with the file and line. Do not change any file.\n\n$ARGUMENTS",
    ),
];

/// `NAME.fullmatch` (`usercommands.NAME`): `[a-z0-9][a-z0-9_-]{0,39}`, ASCII only.
fn command_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    if name.chars().count() > COMMAND_NAME_MAX {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `found[name] = ...`: a later entry replaces an earlier one of the same name (`usercommands.available`).
fn upsert(commands: &mut Vec<Command>, command: Command) {
    match commands.iter_mut().find(|entry| entry.name == command.name) {
        Some(existing) => *existing = command,
        None => commands.push(command),
    }
}

/// `command_dirs` (`usercommands.command_dirs`): the person's own, then the repository's and the folder's.
fn command_dirs(home: &Path, cwd: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![home.join("commands")];
    if project {
        for base in [control::git_root(cwd), Some(control::resolve_path(cwd))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .into_iter()
            .fold(Vec::new(), |mut unique: Vec<PathBuf>, path| {
                if !unique.contains(&path) {
                    unique.push(path);
                }
                unique
            })
        {
            dirs.push(base.join(".freehand").join("commands"));
        }
    }
    dirs
}

/// A skill as `session.skills` yields it.
#[derive(Debug, Clone)]
struct Skill {
    name: String,
    description: String,
    path: String,
}

/// `session.skills`: one entry per name, a later directory (the project's) winning.
fn skills(home: &Path, cwd: &Path, project: bool) -> Vec<Skill> {
    let mut found: Vec<Skill> = Vec::new();
    for root in skill_dirs(home, cwd, project) {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .map(|dir| dir.join("SKILL.md"))
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        for file in files {
            let Some(text) = read_head(&file, 8000) else {
                continue;
            };
            let meta = front_matter(&text);
            let name = meta
                .get("name")
                .filter(|name| !name.is_empty())
                .cloned()
                .unwrap_or_else(|| {
                    file.parent()
                        .and_then(Path::file_name)
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            let description = truncate(
                &collapse(meta.get("description").map(String::as_str).unwrap_or("")),
                500,
            );
            let skill = Skill {
                name: name.clone(),
                description,
                path: file.to_string_lossy().into_owned(),
            };
            match found.iter_mut().find(|entry| entry.name == name) {
                Some(existing) => *existing = skill,
                None => found.push(skill),
            }
        }
    }
    found
}

/// `skill_dirs` (`session.skill_dirs`): the person's own, then (in a trusted folder) the repository's and the
/// folder's, each `.agents/skills` then `.freehand/skills`.
fn skill_dirs(home: &Path, cwd: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![home.join("skills")];
    if project {
        let resolved = control::resolve_path(cwd);
        let mut bases: Vec<PathBuf> = Vec::new();
        for base in [
            control::git_root(&resolved).unwrap_or_else(|| resolved.clone()),
            resolved,
        ] {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
        for base in bases {
            dirs.push(base.join(".agents").join("skills"));
            dirs.push(base.join(".freehand").join("skills"));
        }
    }
    dirs
}

/// `session.front_matter`: the `key: value` lines between the two `---` lines that open a
/// skill or a command. Only that much YAML is read, because a skill needs its name and description only.
fn front_matter(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut lines = text.lines();
    match lines.next() {
        Some(first) if first.trim() == "---" => {}
        _ => return out,
    }
    let mut key: Option<String> = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(name) = key.clone() {
            if line.starts_with(' ') || line.starts_with('\t') {
                let existing = out.get(&name).cloned().unwrap_or_default();
                let joined = format!("{} {}", existing, line.trim());
                out.insert(name, joined.trim().to_string());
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
            value.trim_matches(|c| c == '"' || c == '\'').to_string()
        };
        key = Some(name.clone());
        out.insert(name, stored);
    }
    out
}

/// `_first_line` (`usercommands._first_line`): the first non-blank line after the front matter, without its `#`s.
fn first_line(text: &str) -> String {
    let body = without_front_matter(text);
    for line in body.lines() {
        if !line.trim().is_empty() {
            return line.trim().trim_start_matches('#').trim().to_string();
        }
    }
    String::new()
}

/// `_without_front_matter` (`usercommands._without_front_matter`).
fn without_front_matter(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|line| line.trim() == "---").unwrap_or(false) {
        for (index, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" {
                return lines[index + 1..].join("\n");
            }
        }
    }
    text.to_string()
}

// ---- G12: search --------------------------------------------------------------------------------------------------

/// `GET /api/search?q=` (`server.Hub.projects`): sessions whose name, project or conversation has `q`, and the
/// projects whose folder name has it. `q` is cut to 200 characters *before* either search runs.
pub(crate) async fn g_search(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    let q = truncate(query.get("q").map(String::as_str).unwrap_or(""), Q_MAX);
    let location = query_location(&hub, &query)?;
    // Both walks read journals and run `git rev-parse` for project identity; on a big folder that is seconds of
    // blocking work, and doing it on the reactor would stall every other request.
    let worker = Arc::clone(&hub);
    let needle = q.clone();
    let (hits, projects) = blocking::run(move || {
        let hits = search(&worker, &needle);
        let projects = found_projects(&worker, &needle, location.as_deref());
        Ok::<_, RouteError>((hits, projects))
    })
    .await
    .map_err(|_| reply::unexpected_error("the search worker failed"))?;
    Ok(reply::json(
        StatusCode::OK,
        json!({ "hits": hits, "projects": projects }),
    ))
}

/// `Hub.search` (`server.Hub.search`): newest first, with the line the match is in. A session archived out of the
/// sidebar is found here too, and says so in its `archived` flag.
fn search(hub: &Hub, q: &str) -> Vec<Value> {
    let needle = q.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let controllers = hub.controller_snapshot();
    let mut hits: Vec<Value> = Vec::new();
    for info in control::listed_sessions(&hub.sessions_root()) {
        if !(truthy(info.get("interactive")) && truthy(info.get("cwd"))) {
            continue;
        }
        let title = info.get("title").and_then(Value::as_str).unwrap_or("").to_lowercase();
        let project = control::row(&info, &controllers)
            .get("project")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let mut line = String::new();
        if !title.contains(&needle) && !project.contains(&needle) {
            // Most sessions are passed over without parsing: the journal is checked as one string first.
            let dir = hub
                .sessions_root()
                .join(info.get("id").and_then(Value::as_str).unwrap_or(""));
            let raw = match fs::read(freehand_session::paths::journal_jsonl(&dir)) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => continue,
            };
            if !raw.to_lowercase().contains(&needle) {
                continue;
            }
            let Some(found) = first_matching_line(&dir, &needle) else {
                continue;
            };
            line = excerpt(&found, &needle);
        }
        let mut row = control::row(&info, &controllers);
        row["line"] = Value::String(line);
        hits.push(row);
        if hits.len() >= SEARCH_LIMIT {
            break;
        }
    }
    hits
}

/// The first line of the person's messages and the replies that has *needle* in it, stripped
/// (`server.Hub.search`).
fn first_matching_line(dir: &Path, needle: &str) -> Option<String> {
    for (_, text) in timeline_texts(dir) {
        for line in text.lines() {
            if line.to_lowercase().contains(needle) {
                let stripped = line.trim();
                return Some(stripped.to_string());
            }
        }
    }
    None
}

/// The window around the match (`server.Hub.row`): `"…"` when the match is past 40 characters, then 40 before
/// and 80 from it — in characters, as Python's string slicing is.
fn excerpt(line: &str, needle: &str) -> String {
    // Map each lowered character back to its original index (X D14): a character whose lowercase expands to several
    // chars (İ -> i + combining dot) made the lowered index point at the wrong place in the original line.
    let mut lower = String::new();
    let mut map: Vec<usize> = Vec::new();
    for (index, ch) in line.chars().enumerate() {
        for lowered in ch.to_lowercase() {
            lower.push(lowered);
            map.push(index);
        }
    }
    let needle_lower: String = needle.chars().flat_map(|ch| ch.to_lowercase()).collect();
    let at_lower = char_index_of(&lower, &needle_lower).unwrap_or(0);
    let at = map.get(at_lower).copied().unwrap_or(0);
    let chars: Vec<char> = line.chars().collect();
    let start = at.saturating_sub(40);
    let end = (at + 80).min(chars.len());
    let mut out = String::new();
    if at > 40 {
        out.push('…');
    }
    out.extend(chars[start.min(chars.len())..end].iter());
    out
}

/// The character index of *needle* in *haystack*, both lowercase.
fn char_index_of(haystack: &str, needle: &str) -> Option<usize> {
    let hay: Vec<char> = haystack.chars().collect();
    let find: Vec<char> = needle.chars().collect();
    if find.is_empty() || find.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - find.len()).find(|&start| hay[start..start + find.len()] == find[..])
}

/// `export.timeline` cut to what search reads: the `user` and `assistant` texts, in order, with a rewind taking back
/// everything from the message it went back before (`export.timeline, 104-163`).
fn timeline_texts(dir: &Path) -> Vec<(bool, String)> {
    let raw = fs::read(freehand_session::paths::journal_jsonl(dir)).unwrap_or_default();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let known = known_assistant_texts(dir);
    let mut out: Vec<(bool, String, bool)> = Vec::new();
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match event.get("kind").and_then(Value::as_str) {
            Some("user") => {
                if truthy(event.get("context_only")) {
                    continue; // `shared`, not a message the person wrote
                }
                let body = event.get("text").and_then(Value::as_str).unwrap_or("");
                out.push((true, user_text(body), truthy(event.get("queued"))));
            }
            Some("assistant") => {
                let body = event.get("text").and_then(Value::as_str).unwrap_or("");
                let whole = if body.chars().count() == OLD_TEXT_CUT {
                    known.get(&format!("text:{body}")).cloned()
                } else {
                    None
                };
                out.push((false, whole.unwrap_or_else(|| body.to_string()), false));
            }
            Some("rewind") => {
                let starts: Vec<usize> = out
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| entry.0 && !entry.2)
                    .map(|(index, _)| index)
                    .collect();
                let n = event.get("users").and_then(Value::as_u64).unwrap_or(0) as usize;
                let cut = if n < starts.len() { starts[n] } else { out.len() };
                out.truncate(cut);
            }
            _ => {}
        }
    }
    out.into_iter().map(|(is_user, text, _)| (is_user, text)).collect()
}

/// `OLD_TEXT_CUT` (`export.OLD_TEXT_CUT`): before 0.1 the journal kept this many characters of a reply.
const OLD_TEXT_CUT: usize = 4000;

/// `export._known_calls`, text part (`export.OLD_TEXT_CUT`): replies still in `transcript.json`, keyed the way the old
/// journal cut them, so a 4000-character entry can be restored whole.
fn known_assistant_texts(dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read(freehand_session::paths::transcript_json(dir)) else {
        return out;
    };
    let Ok(data) = serde_json::from_slice::<Value>(&raw) else {
        return out;
    };
    let items = match &data {
        Value::Object(map) => map.get("items").and_then(Value::as_array).cloned(),
        other => other.as_array().cloned(),
    }
    .unwrap_or_default();
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(blocks) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        let text: String = blocks
            .iter()
            .map(|block| block.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect();
        if text.chars().count() > OLD_TEXT_CUT {
            let cut: String = text.chars().take(OLD_TEXT_CUT).collect();
            out.insert(format!("text:{cut}"), text);
        }
    }
    out
}

/// `export.user_text`: a message without the context block Freehand put before the first one.
fn user_text(text: &str) -> String {
    let body = match text.strip_prefix("<context>") {
        Some(rest) => rest.split_once("</context>").map(|(_, after)| after).unwrap_or(""),
        None => text,
    };
    body.trim().to_string()
}

/// `Hub.found_projects` (`server.Hub.found_projects`): the sidebar's projects whose folder name has `q` in it.
fn found_projects(hub: &Hub, q: &str, cwd: Option<&Path>) -> Vec<Value> {
    let needle = q.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let settings = control::load_settings(hub.settings_path.as_deref());
    let found = control::listed_sessions(&hub.sessions_root());
    let controllers = hub.controller_snapshot();
    control::projects(cwd, usize::MAX, &[], &found, &controllers, &settings)
        .into_iter()
        .filter(|project| {
            project
                .get("name")
                .and_then(Value::as_str)
                .map(|name| name.to_lowercase().contains(&needle))
                .unwrap_or(false)
                && !truthy(project.get("missing"))
        })
        .take(PROJECTS_SHOWN)
        .map(|project| {
            json!({
                "path": project.get("path").cloned().unwrap_or(Value::Null),
                "name": project.get("name").cloned().unwrap_or(Value::Null),
                "count": project.get("count").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

/// `auth.home()` for the settings document this hub reads: `set_additional_directory` writes
/// `<home>/config.json`, so it must be the folder of the settings file the same hub reads — a test hub injects
/// `settings_path` without necessarily injecting `freehand_home`.
fn settings_home(hub: &Hub) -> PathBuf {
    hub.settings_path
        .as_ref()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| hub.freehand_home())
}

// ---- the sidebar page and the additional folders (0.2.0) ----------------------------------------------------------

/// `GET /api/sidebar?kind=…` (`server.Handler.get`, `server.Hub.sidebar`, 0.2.0): one sidebar list, paged
/// independently of the polled overview.
///
/// `kind=projects` answers the project rows of `hub.location(query)`; `kind=conversations` every live conversation
/// with the pinned ones first; `kind=sessions&path=…` the same list of one project. Anything else is a **400**
/// `Choose a sidebar list.` — the source raises before reading `q`, so a bad `kind` answers 400 even with a needle.
pub(crate) async fn g_sidebar(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    // Walking every session folder and asking git for each project is file work (X D8).
    let sidebar_hub = Arc::clone(&hub);
    let body = blocking::run(move || control::sidebar(&sidebar_hub, &query)).await?;
    Ok(reply::json(StatusCode::OK, body))
}

/// `GET /api/additional-directories` (`server.Handler.get`, 0.2.0): the folders the person added for the `@` picker
/// of this project, as full paths.
///
/// The project comes from `hub.file_search_location(query)`: a `?session=` names it through the session's
/// `session.json`, else the folder is its own project. Without one the answer is `[]`.
pub(crate) async fn g_additional_directories(
    _: AllowedGet,
    State(hub): State<Arc<Hub>>,
    uri: Uri,
) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    let sid = query.get("session").cloned();
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".to_string(), Value::String(cwd.clone()));
    }
    if query.get("no_project").map(String::as_str) == Some("1") {
        data.insert("project".to_string(), Value::Null);
    }
    let lookup_hub = Arc::clone(&hub);
    let (_, project) = blocking::run(move || control::file_search_location(&lookup_hub, sid.as_deref(), &data)).await?;
    let settings = control::load_settings(hub.settings_path.as_deref());
    let directories = match project {
        Some(project) => freehand_session::settings::additional_directories(&settings, &project)
            .into_iter()
            .map(|path| Value::String(path.to_string_lossy().into_owned()))
            .collect(),
        None => Vec::new(),
    };
    Ok(reply::json(StatusCode::OK, json!({ "directories": directories })))
}

/// `POST /api/additional-directories` (`server.Handler.post`, 0.2.0): add or remove one folder of the `@` picker
/// for a project. `{"session"|"cwd", "path", "remove"}` in, `{"directories": [str, …]}` out.
///
/// No project (`"project": null` or `no_project`) is a 400 `Open a project to manage additional folders.`, a `path`
/// that is not a string or a `remove` that is not a boolean a 400 `Which folder?`, and every refusal out of
/// `session.set_additional_directory` ("is not a folder.", "That is already the project folder.", …) its own 400.
pub(crate) async fn p_additional_directories(
    _: AllowedPost,
    State(hub): State<Arc<Hub>>,
    JsonBody(data): JsonBody,
) -> Result<Response, RouteError> {
    let sid = data.get("session").and_then(Value::as_str).map(str::to_string);
    let lookup_hub = Arc::clone(&hub);
    let location_data = data.clone();
    let (cwd, project) = blocking::run(move || {
        // `hub.file_search_location(data)`: the session's `cwd` and its project, else the folder and itself.
        control::file_search_location(&lookup_hub, sid.as_deref(), &location_data)
    })
    .await?;
    let (Some(cwd), Some(project)) = (cwd, project) else {
        return Err(RouteError::api(
            StatusCode::BAD_REQUEST,
            "Open a project to manage additional folders.",
        ));
    };
    let raw = data.get("path").and_then(Value::as_str).map(str::to_string);
    let remove = match data.get("remove") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(RouteError::api(StatusCode::BAD_REQUEST, "Which folder?"));
        }
    };
    let Some(raw) = raw else {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, "Which folder?"));
    };
    let home = settings_home(&hub);
    let directories = blocking::run(move || {
        freehand_session::settings::set_additional_directory_under(&home, &project, &cwd, &raw, remove)
            .map_err(|error| RouteError::api(StatusCode::BAD_REQUEST, error.to_string()))
    })
    .await?;
    Ok(reply::json(
        StatusCode::OK,
        json!({
            "directories": directories
                .iter()
                .map(|path| Value::String(path.to_string_lossy().into_owned()))
                .collect::<Vec<_>>(),
        }),
    ))
}

// ---- G13: the `@` file list ---------------------------------------------------------------------------------------

/// `GET /api/files?q=` (`server.Hub.files`) → `Hub.files` (`574-593`). Without a folder (No project) there is
/// nothing to list, and the answer is `[]`, not a 400.
pub(crate) async fn g_files(_: AllowedGet, State(hub): State<Arc<Hub>>, uri: Uri) -> Result<Response, RouteError> {
    let query = crate::server::query_first(&uri);
    // `hub.file_search_location(query)` (0.2.0): a session searches its own worktree and shares the extra folders
    // of its *project*; a plain folder search is its own project.
    let sid = query.get("session").cloned();
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".to_string(), Value::String(cwd.clone()));
    }
    if query.get("no_project").map(String::as_str) == Some("1") {
        data.insert("project".to_string(), Value::Null);
    }
    let search_hub = Arc::clone(&hub);
    let (cwd, project) =
        blocking::run(move || control::file_search_location(&search_hub, sid.as_deref(), &data)).await?;
    let q = query.get("q").cloned().unwrap_or_default();
    let settings = control::load_settings(hub.settings_path.as_deref());
    // `git ls-files` or a 20,000-entry walk: seconds on a big tree, so not on the reactor.
    let files = match cwd {
        Some(cwd) => blocking::run(move || Ok::<_, RouteError>(files_in(&cwd, &q, project.as_deref(), &settings)))
            .await
            .map_err(|_| reply::unexpected_error("the file-list worker failed"))?,
        None => Vec::new(),
    };
    Ok(reply::json(StatusCode::OK, json!({ "files": files })))
}

/// `Hub._files_in` (`server.Hub._files_in`, 0.2.0): every file of one folder — git's own list where there is one,
/// else a walk that stops at `FILES_MAX` entries. Names are `/`-separated on every platform, as git spells them.
fn files_in_root(cwd: &Path) -> Vec<String> {
    match git_files(cwd) {
        Some(names) => names.into_iter().take(FILES_MAX).collect(),
        None => walk_files(cwd, FILES_MAX),
    }
}

/// `Hub.files` (`server.Hub.files`, 0.2.0): the matches of `q` over `cwd` and the folders the person added for the
/// project, best first, at most 30.
///
/// A file of an added folder is shown by its full path (`C:/docs/a.md`) and matched by the name the person sees in
/// the picker (`docs/a.md`), unless `q` is absolute, in which case the path itself is searched — that is what
/// `session.file_search_roots` and this ranking were added for (#968). One file appears once, under the first
/// spelling of its path (`os.path.normcase`).
fn files_in(cwd: &Path, q: &str, project: Option<&Path>, settings: &Map<String, Value>) -> Vec<String> {
    let needle = q.to_lowercase();
    let absolute = Path::new(&needle).is_absolute();
    // `names.setdefault(os.path.normcase(path), (shown, name))`: insertion-ordered, first spelling wins.
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut names: Vec<(String, String)> = Vec::new();
    for root in freehand_session::settings::file_search_roots_with(settings, cwd, project) {
        let outside = root != cwd;
        let prefix = if outside {
            format!(
                "{}/",
                root.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )
        } else {
            String::new()
        };
        // `root.as_posix().rstrip("/")`
        let base = root.to_string_lossy().replace('\\', "/");
        let base = base.trim_end_matches('/').to_string();
        for name in files_in_root(&root) {
            let path = format!("{base}/{name}");
            let shown = if outside { path.clone() } else { name.clone() };
            let matched = if absolute {
                shown.clone()
            } else {
                format!("{prefix}{name}")
            };
            let key = normcase(&path);
            if let std::collections::hash_map::Entry::Vacant(slot) = seen.entry(key) {
                slot.insert(names.len());
                names.push((shown, matched));
            }
        }
    }
    let mut hits: Vec<(String, String)> = names
        .into_iter()
        .filter(|(_, name)| name.to_lowercase().contains(&needle))
        .collect();
    // `(q not in basename, not basename.startswith(q), len(name))`, stable: a shorter name wins a tie.
    hits.sort_by_key(|left| rank(&left.1, &needle));
    hits.truncate(FILES_SHOWN);
    hits.into_iter().map(|(shown, _)| shown).collect()
}

/// `os.path.normcase`: lowercase with `\` separators on Windows, unchanged elsewhere. Used only to fold two
/// spellings of one path into one row.
fn normcase(path: &str) -> String {
    #[cfg(windows)]
    {
        path.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

/// The three-part sort key of `server.Hub.sign_out`.
fn rank(name: &str, needle: &str) -> (bool, bool, usize) {
    let base = Path::new(name)
        .file_name()
        .map(|part| part.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| name.to_lowercase());
    (!base.contains(needle), !base.starts_with(needle), name.chars().count())
}

/// `[*session.GIT, "ls-files", "-z", "--cached", "--others", "--exclude-standard"]` (`server.Hub.files`).
///
/// `-z` is the contract, not an optimisation: with it Git neither quotes nor backslash-escapes a name that holds
/// non-ASCII bytes, a quote, a backslash or a tab — the bytes are the filename. `None` means git is missing, failed,
/// or timed out upstream; the caller walks instead.
fn git_files(cwd: &Path) -> Option<Vec<String>> {
    use std::io::Read;
    // L-5（2026-12-24）：流式读到 FILES_MAX 条或 4 MiB 即终止子进程，不再整份 output() 进内存。
    let mut search_git = ProcessCommand::new("git");
    freehand_core::win::hide_console(&mut search_git);
    let mut child = search_git
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(cwd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    const BYTE_CAP: usize = 4 * 1024 * 1024;
    let mut names: Vec<String> = Vec::new();
    let mut item: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut total = 0usize;
    loop {
        let read = stdout.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        total += read;
        for &byte in &chunk[..read] {
            if byte == 0 {
                if !item.is_empty() {
                    names.push(String::from_utf8_lossy(&item).into_owned());
                    item.clear();
                    if names.len() >= FILES_MAX {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Some(names);
                    }
                }
            } else if item.len() < 4096 {
                item.push(byte);
            }
        }
        if total >= BYTE_CAP {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
    }
    if !item.is_empty() && names.len() < FILES_MAX {
        names.push(String::from_utf8_lossy(&item).into_owned());
    }
    let status = child.wait().ok()?;
    if !status.success() && names.is_empty() {
        return None;
    }
    Some(names)
}

/// `os.walk` fallback (`server.Hub.files`), streamed: it stops once *max* names are in hand, so a tree of a million
/// files is never held in memory. Dot-directories and the two build caches are skipped, as upstream does.
fn walk_files(root: &Path, max: usize) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = Vec::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            // os.walk(followlinks=False) (F46): never descend through a symlink or junction, or a link pointing at
            // an ancestor turns the walk into an endless loop and a link out of the tree enumerates foreign paths.
            // A symlink itself is listed like a file, as Python's walk lists it under filenames.
            let kind = entry.file_type();
            let is_dir = kind.as_ref().map(|ft| ft.is_dir()).unwrap_or(false);
            if is_dir {
                if name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                    continue;
                }
                dirs.push(path);
            } else {
                files.push(path);
            }
        }
        files.sort();
        dirs.sort();
        for file in files {
            if let Ok(relative) = file.strip_prefix(root) {
                // `server.Hub.files` (0.2.0): `.replace(os.sep, "/")  # as git` — a walked name is spelled the way
                // git spells it, so the `@` picker shows one form on every platform.
                names.push(relative.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
            }
            if names.len() > max {
                return names;
            }
        }
        for dir in dirs.into_iter().rev() {
            stack.push(dir);
        }
    }
    names
}

// ---- G26: an open session's models --------------------------------------------------------------------------------

/// `GET /api/sessions/{sid}/models` (`server.Handler.get`): the models an open session can switch to.
///
/// Upstream calls `ui.models_reply(cfg)`, which discovers from the session's own service; a service that cannot be
/// reached becomes a 502 whose `code` and sentence are `connections.discovery_error`'s (`routes_settings` owns that
/// classification, and the catalogue fallback for a config that cannot list models at all).
pub(crate) async fn g_session_models(
    _: AllowedGet,
    AxumPath(sid): AxumPath<String>,
    State(hub): State<Arc<Hub>>,
) -> Result<Response, RouteError> {
    let controller = hub.controller_async(&sid).await?;
    let dir = controller.dir().to_path_buf();
    let settings_path = hub.settings_path.clone();
    // Reading the session config and the settings file is blocking disk IO (X D8).
    let (config, settings) = blocking::run(move || {
        Ok::<_, RouteError>((read_config(&dir), control::load_settings(settings_path.as_deref())))
    })
    .await?;
    let body = crate::http::routes_settings::models_reply(&hub, &config, &settings, true).await?;
    Ok(reply::json(StatusCode::OK, body))
}

// ---- small shared helpers ------------------------------------------------------------------------------------------

/// `hub.location(query)` for a GET (`server.Hub.location`): `no_project=1` is No project, otherwise the query's `cwd`
/// (or the launch folder). A folder that does not exist, or is not one, is the documented 400.
fn query_location(hub: &Hub, query: &HashMap<String, String>) -> Result<Option<PathBuf>, RouteError> {
    let mut data = Map::new();
    if let Some(cwd) = query.get("cwd") {
        data.insert("cwd".into(), Value::String(cwd.clone()));
    }
    let no_project = query.get("no_project").map(String::as_str) == Some("1");
    control::location(hub, no_project, &data)
}

/// `(d / "config.json")` as an object, for the two handlers that read a session's own settings.
fn read_config(dir: &Path) -> Map<String, Value> {
    fs::read(freehand_session::paths::config_json(dir))
        .ok()
        .and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// `text.strip()` for a string that may be absent.
fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `" ".join(text.split())`: runs of whitespace become one space, ends dropped.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `f.read_text(encoding="utf-8", errors="replace")[:limit]`, or `None` when the file cannot be read at all
/// (upstream's `OSError` branch, which skips the entry).
fn read_head(path: &Path, limit: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some(text.chars().take(limit).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        // `CARGO_TARGET_TMPDIR` is defined for integration tests only; a unit test falls back to the usual temp dir.
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("fh-search-{tag}-{}", Hub::token()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn q_is_cut_by_characters_not_bytes() {
        let q = "中".repeat(250);
        let cut = truncate(&q, Q_MAX);
        assert_eq!(cut.chars().count(), Q_MAX);
        assert_eq!(cut, "中".repeat(200));
        // A byte cut would have produced 200 bytes = 66 characters and possibly a broken sequence.
        assert_eq!(cut.len(), 200 * "中".len());
    }

    #[test]
    fn the_walk_stops_one_past_its_limit() {
        let root = temp_dir("walk");
        let deep = root.join("deep").join("deeper");
        fs::create_dir_all(&deep).unwrap();
        for index in 0..8 {
            fs::write(root.join(format!("a{index}.txt")), b"x").unwrap();
            fs::write(deep.join(format!("b{index}.txt")), b"x").unwrap();
        }
        let names = walk_files(&root, 5);
        assert_eq!(names.len(), 6, "one past the limit is enough to stop");
        // Dot-directories are skipped, and so are the two build caches.
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git").join("config"), b"x").unwrap();
        let names = walk_files(&root, FILES_MAX);
        assert!(names.iter().all(|name| !name.contains(".git")), "{names:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn files_are_ranked_by_basename_then_length() {
        let root = temp_dir("rank");
        for name in ["other.txt", "dir/long-name.txt", "a.txt", "b.txt", "README.md"] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        // No git in this folder? Either path must still rank `a.txt` and `b.txt` first (short, basename starts).
        let hits = files_in(&root, "txt", None, &Map::new());
        if !hits.is_empty() {
            assert_eq!(&hits[..2], &["a.txt".to_string(), "b.txt".to_string()], "{hits:?}");
        }
        let names: Vec<String> = ["other.txt", "dir/long-name.txt", "a.txt", "b.txt", "README.md"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|left| rank(left, "txt"));
        assert_eq!(sorted[0], "a.txt");
        assert_eq!(sorted[1], "b.txt");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn front_matter_reads_only_the_opening_block() {
        let meta = front_matter("---\nname: review\ndescription: >\n  a careful\n  read\n---\nbody");
        assert_eq!(meta.get("name").unwrap(), "review");
        assert_eq!(meta.get("description").unwrap(), "a careful read");
        assert!(front_matter("no front matter").is_empty());
        assert_eq!(
            first_line("---\na: b\n---\n\n## Doing the thing\nmore"),
            "Doing the thing"
        );
        assert_eq!(without_front_matter("---\na: b\n---\nbody"), "body");
    }

    #[test]
    fn the_command_name_rule_is_ascii_and_bounded() {
        assert!(command_name_ok("review"));
        assert!(command_name_ok("a"));
        assert!(command_name_ok("a-1_b"));
        assert!(!command_name_ok(""));
        assert!(!command_name_ok("-a"));
        assert!(!command_name_ok("Review"));
        assert!(!command_name_ok(&"a".repeat(41)));
        assert!(!command_name_ok("名字"));
    }
}
