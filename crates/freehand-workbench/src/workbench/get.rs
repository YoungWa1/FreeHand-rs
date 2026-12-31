//! The nineteen GET actions (`workbench.Workbench.__init__`).
//!
//! The table is a table, not an `if` chain: the acceptance suite pins both the order (nine actions work before a
//! conversation exists, two more with a `folder`, six only with a session) and the exact text of each refusal.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::{export::py_truthy, limits, metadata};

use freehand_core::keys as k;

use super::flow;
use super::safe_path::SafePath;
use super::{
    all_records, config_of, disk_free, git_entry, git_root, git_status, head_chars, inside, inventory, label,
    load_settings, provider_defaults, read_git, read_json, read_settings, ui_state_read, ui_state_size, which,
    which_path, ActionError, GetHost, Params, SessionCtx, ADVANCED, CSV_BYTES_LIMIT, CSV_COLUMNS_LIMIT, CSV_ROWS_LIMIT,
    DEFAULT_MODELS, DEFAULT_REASONING_EFFORT, FILES_LIMIT, PATCH_LIMIT, PROVIDER_NAMES, RUN_TIMEOUT_SECS,
    SKILL_BYTES_LIMIT,
};

/// The nineteen GET actions, in source order (`workbench.Workbench.__init__`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GetAction {
    Connections,
    State,
    Health,
    Trash,
    Workspaces,
    Usage,
    Tasks,
    Limits,
    ModelMetadata,
    Advanced,
    Skills,
    GitSummary,
    Scripts,
    Files,
    Git,
    GitCommit,
    GitDiff,
    Terminals,
    Csv,
}

/// `("connections", GetAction::Connections), …` — 19 rows, the order `handle` checks them.
pub const GET_ACTIONS: &[(&str, GetAction)] = &[
    ("connections", GetAction::Connections),
    ("state", GetAction::State),
    ("health", GetAction::Health),
    ("trash", GetAction::Trash),
    ("workspaces", GetAction::Workspaces),
    ("usage", GetAction::Usage),
    ("tasks", GetAction::Tasks),
    ("limits", GetAction::Limits),
    ("model-metadata", GetAction::ModelMetadata),
    ("advanced", GetAction::Advanced),
    ("skills", GetAction::Skills),
    ("git-summary", GetAction::GitSummary),
    ("scripts", GetAction::Scripts),
    ("files", GetAction::Files),
    ("git", GetAction::Git),
    ("git-commit", GetAction::GitCommit),
    ("git-diff", GetAction::GitDiff),
    ("terminals", GetAction::Terminals),
    ("csv", GetAction::Csv),
];

/// Dispatch one GET action. Unknown actions are a 404 from the table (`workbench.Workbench.get`), not from a router.
pub fn handle<H: GetHost + ?Sized>(host: &H, action: &str, params: &Params) -> Result<Value, ActionError> {
    let Some((_name, chosen)) = GET_ACTIONS.iter().find(|(name, _)| *name == action) else {
        return Err(ActionError::not_found("Not found."));
    };
    match chosen {
        // Before `context()`: these work with no conversation (`workbench.Workbench.context`).
        GetAction::Connections => connections(host),
        GetAction::State => state(host),
        GetAction::Health => health(host),
        GetAction::Trash => trash(host),
        GetAction::Workspaces => workspaces(host),
        GetAction::Usage | GetAction::Tasks => {
            let action = if *chosen == GetAction::Tasks { "tasks" } else { "usage" };
            super::activity::run(host, action)
        }
        GetAction::Limits => plan_limits(host, params),
        GetAction::ModelMetadata => model_metadata(host, params),
        GetAction::Advanced => advanced(host),
        GetAction::Skills => skills(host),
        // `place()`: a conversation's folder, or a sidebar project before there is one.
        GetAction::GitSummary | GetAction::Scripts => {
            let (_session, cwd, project) = place(host, params)?;
            if *chosen == GetAction::Scripts {
                return Ok(json!({"items": scripts(host, project.as_deref()), "project": project}));
            }
            flow::summary(&cwd, params.not_zero("pr"))
        }
        // `context()`: the rest need a conversation (`workbench.Workbench.context`).
        GetAction::Files => files(host, params),
        GetAction::Git => git_detail(host, params),
        GetAction::GitCommit => git_commit(host, params),
        GetAction::GitDiff => git_diff(host, params),
        GetAction::Terminals => terminals(host, params),
        GetAction::Csv => csv(host, params),
    }
}

/// `workbench.context` (`workbench.Workbench.context`).
fn context<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<SessionCtx, ActionError> {
    let session = params.str("session").filter(|sid| !sid.is_empty());
    let Some(sid) = session else {
        return Err(ActionError {
            status: 409,
            message: "Open or create a conversation first.".to_string(),
            code: "workbench",
        });
    };
    let ctx = host
        .context(sid)
        .ok_or_else(|| ActionError::api(404, "No such session."))?;
    if !ctx.cwd.is_dir() {
        return Err(ActionError {
            status: 409,
            message: "The working folder is missing. Restore it or start a conversation in another folder.".to_string(),
            code: "workbench",
        });
    }
    Ok(ctx)
}

/// `workbench.place` (`workbench.Workbench.place`).
fn place<H: GetHost + ?Sized>(
    host: &H,
    params: &Params,
) -> Result<(Option<SessionCtx>, PathBuf, Option<String>), ActionError> {
    if params.str("session").filter(|sid| !sid.is_empty()).is_some() {
        let ctx = context(host, params)?;
        return Ok((Some(ctx.clone()), ctx.cwd.clone(), ctx.project.clone()));
    }
    let raw = params.str("folder").filter(|folder| !folder.is_empty());
    let Some(raw) = raw else {
        return Err(ActionError {
            status: 409,
            message: "Choose a project first.".to_string(),
            code: "workbench",
        });
    };
    let folder = SafePath::resolve(Path::new(&expand_user(raw)));
    let listed = host.projects();
    let found = listed.iter().any(|path| SafePath::resolve(path) == folder);
    if !found || !folder.as_path().is_dir() {
        return Err(ActionError::not_found("That folder is not a project of the sidebar."));
    }
    let project = folder.as_path().to_string_lossy().into_owned();
    Ok((None, folder.into_path_buf(), Some(project)))
}

/// `Path.expanduser()`: a leading `~` is the person's home, not `$FREEHAND_HOME`.
fn expand_user(raw: &str) -> String {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let user_home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = user_home {
            let rest = raw.trim_start_matches('~').trim_start_matches(['/', '\\']);
            return PathBuf::from(home).join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_string()
}

mod connections;
use connections::connections;
pub(super) use connections::plan_signs;

// ---------------------------------------------------------------------------------------------------------------
// G2 state, G3 health

fn state<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let state = ui_state_read(&host.home())?;
    Ok(Value::Object(
        state
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect(),
    ))
}

fn health<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let home = host.home();
    let (config_ok, config_error) = match read_settings(&home) {
        Ok(_) => (true, Value::Null),
        Err(message) => (false, Value::String(message)),
    };
    Ok(json!({
        "version": freehand_core::APP_VERSION,
        "pid": std::process::id(),
        "started": host.started(),
        "busy": host.busy(),
        "build": host.build(),
        "home": home.to_string_lossy(),
        "git": which("git"),
        "disk_free": disk_free(&home),
        "ui_bytes": ui_state_size(&home),
        "terminals": host.terminals().len(),
        "config_ok": config_ok,
        "config_error": config_error,
    }))
}

// ---------------------------------------------------------------------------------------------------------------
// G4 trash, G5 workspaces

fn trash<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let items: Vec<Value> = all_records(&host.home(), true)
        .into_iter()
        .map(|record| {
            json!({
                "id": record.get("id").cloned().unwrap_or(Value::Null),
                "title": record.get("title").cloned().unwrap_or(Value::Null),
                "cwd": record.get("cwd").cloned().unwrap_or(Value::Null),
                "updated": record.get("updated").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok(json!({"items": items}))
}

fn workspaces<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let home = host.home();
    let mut records = all_records(&home, false);
    records.extend(all_records(&home, true));
    let root = home.join("workspaces");
    let mut folders: Vec<PathBuf> = match std::fs::read_dir(&root) {
        Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
        Err(_) => Vec::new(),
    };
    folders.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    let mut items = Vec::new();
    for path in folders {
        let file_type = match std::fs::symlink_metadata(&path) {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let inventory = inventory(&path);
        let resolved = SafePath::resolve(&path);
        let owners: Vec<Value> = records
            .iter()
            .filter(|record| {
                record
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(|cwd| SafePath::resolve(Path::new(cwd)) == resolved)
                    .unwrap_or(false)
            })
            .map(|record| {
                json!({
                    "id": record.get("id").cloned().unwrap_or(Value::Null),
                    "title": record.get("title").cloned().unwrap_or(Value::Null),
                    "trash": record.get("trash").cloned().unwrap_or(Value::Bool(false)),
                })
            })
            .collect();
        items.push(json!({
            "id": path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            "path": path.to_string_lossy(),
            "bytes": inventory.size,
            "files": inventory.count,
            "partial": inventory.cut,
            "owners": owners,
        }));
    }
    Ok(json!({"items": items, "free": disk_free(&home)}))
}

// ---------------------------------------------------------------------------------------------------------------
// G8 advanced, G9 skills

/// GET `limits` (`workbench.Workbench.get`): one row per credential a reader can report on, and no row for any other.
fn plan_limits<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let fresh = params.is_one("fresh");
    let mut rows = Vec::new();
    for cred in host.credentials() {
        // A service nothing can report on has no row: none is made up.
        if !py_truthy(cred.get("present")) {
            continue;
        }
        let id = cred.get("id").and_then(Value::as_str).unwrap_or_default();
        let Some(found) = limits::read(id, fresh) else {
            continue;
        };
        let mut row = Map::new();
        row.insert("id".into(), cred.get("id").cloned().unwrap_or(Value::Null));
        row.insert("name".into(), cred.get("name").cloned().unwrap_or(Value::Null));
        if let Value::Object(found) = found {
            for (key, value) in found {
                row.insert(key, value);
            }
        }
        rows.push(Value::Object(row));
    }
    Ok(json!({"items": rows}))
}

/// GET `model-metadata` (`workbench.Workbench.get`): a pure local lookup, no network and no session.
fn model_metadata<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let model = params.str("model").unwrap_or("");
    // `require(isinstance(model, str) and len(model) <= 500, "Invalid model ID.")`; the GET query is always text, so
    // the length is the only refusal left.
    if model.chars().count() > 500 {
        return Err(ActionError::bad("Invalid model ID."));
    }
    Ok(json!({
        "model": model,
        "metadata": metadata::model_metadata_at(&host.home(), model),
    }))
}

fn advanced<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let settings = read_settings(&host.home()).map_err(ActionError::refused)?;
    let mut values = Map::new();
    for key in ADVANCED {
        if let Some(value) = settings.get(*key) {
            values.insert((*key).to_string(), value.clone());
        }
    }
    let models: Map<String, Value> = DEFAULT_MODELS
        .iter()
        .map(|(name, model)| {
            let value = match model {
                Some(text) => Value::String((*text).to_string()),
                None => Value::Null,
            };
            ((*name).to_string(), value)
        })
        .collect();
    Ok(json!({
        "values": Value::Object(values),
        "defaults": {"models": Value::Object(models), "reasoning_effort": DEFAULT_REASONING_EFFORT},
        "providers": PROVIDER_NAMES,
    }))
}

fn skills<H: GetHost + ?Sized>(host: &H) -> Result<Value, ActionError> {
    let root = host.home().join("skills");
    let mut found: Vec<PathBuf> = match std::fs::read_dir(&root) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path().join("SKILL.md"))
            .filter(|path| path.is_file())
            .collect(),
        Err(_) => Vec::new(),
    };
    found.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    let mut items = Vec::new();
    for path in found {
        let file_type = std::fs::symlink_metadata(&path).map(|meta| meta.file_type()).ok();
        let parent_link = path
            .parent()
            .and_then(|parent| std::fs::symlink_metadata(parent).ok())
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if file_type.map(|kind| kind.is_symlink()).unwrap_or(false) || parent_link {
            continue;
        }
        let Some(size) = std::fs::metadata(&path).ok().map(|meta| meta.len()) else {
            continue;
        };
        if size > SKILL_BYTES_LIMIT {
            continue;
        }
        // One unreadable or non-UTF-8 SKILL.md is skipped instead of failing the whole list (X E15).
        let Ok(text) = freehand_core::fsutil::read_text(&path) else {
            continue;
        };
        items.push(json!({
            "name": path.parent().and_then(|parent| parent.file_name()).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            "text": text,
            "path": path.to_string_lossy(),
        }));
    }
    Ok(json!({"items": items}))
}

// ---------------------------------------------------------------------------------------------------------------
// G11 scripts (`workbench.scripts`)

fn scripts<H: GetHost + ?Sized>(host: &H, project: Option<&str>) -> Vec<Value> {
    let settings = load_settings(&host.home());
    let saved = settings.get(k::PROJECT_SCRIPTS).and_then(Value::as_object);
    let Some(project) = project else { return Vec::new() };
    match saved.and_then(|saved| saved.get(project)).and_then(Value::as_array) {
        Some(items) => items.iter().filter(|item| item.is_object()).cloned().collect(),
        None => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// G12 files

fn files<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let base = if params.str("root") == Some("session") {
        ctx.dir.clone()
    } else {
        ctx.cwd.clone()
    };
    let folder = inside(&base, params.or_dot("path"), true)?;
    if !folder.is_dir() {
        return Err(ActionError::bad("Select a directory."));
    }
    let base_resolved = SafePath::resolve(&base);
    let mut entries: Vec<(PathBuf, bool)> = match std::fs::read_dir(&folder) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| {
                let path = entry.path();
                // Python's `p.is_dir()` follows symlinks, so a link to a folder sorts as a folder.
                let is_dir = path.is_dir();
                (path, is_dir)
            })
            .collect(),
        Err(error) => return Err(ActionError::unexpected(format!("{error}"))),
    };
    entries.sort_by(|(left, left_dir), (right, right_dir)| {
        (!*left_dir).cmp(&(!*right_dir)).then_with(|| {
            let left_name = left
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let right_name = right
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            left_name.cmp(&right_name)
        })
    });
    let mut rows = Vec::new();
    let mut cut = false;
    for (path, is_dir) in entries {
        if rows.len() >= FILES_LIMIT {
            // Only a list that actually stopped early is "cut" (X E16): exactly FILES_LIMIT entries is complete.
            cut = true;
            break;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name == ".git" {
            continue;
        }
        // `workbench.Workbench.get`: a row outside the folder is dropped, with Python's containment rules — not
        // `Path::starts_with`, which on Windows treats a different case as a different folder.
        if !SafePath::resolve(&path).below(&base_resolved) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let symlink = std::fs::symlink_metadata(&path)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        rows.push(json!({
            "name": name,
            "path": path.to_string_lossy(),
            "directory": is_dir,
            "bytes": meta.len(),
            "modified": meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|value| value.as_secs_f64()).unwrap_or(0.0),
            "symlink": symlink,
        }));
    }
    Ok(json!({
        "root": base.to_string_lossy(),
        "folder": folder.to_string_lossy(),
        "items": rows,
        "cut": cut,
    }))
}

// ---------------------------------------------------------------------------------------------------------------
// G13 git (`workbench.Workbench.get`)

/// `workbench.Workbench.get`: the Git panel's whole state.
///
/// A folder outside any repository is an ordinary place to talk: the page says so with `{"repo": false}`, where
/// Git's own "fatal: not a git repository" read as something broken that trying again might mend. A failure that is
/// not that — Git missing, or a repository Git itself refused — is still an error.
fn git_detail<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    match git_status(&ctx.cwd) {
        Ok(status) => Ok(status),
        Err(error) => {
            if which_path("git").is_none() || git_root(&ctx.cwd).is_ok() {
                return Err(error);
            }
            Ok(json!({"repo": false}))
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// G14 git-commit, G15 git-diff

fn git_commit<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let revision = params.str("commit").unwrap_or("");
    if !valid_revision(revision) {
        return Err(ActionError::bad("Invalid commit ID."));
    }
    let root = git_root(&ctx.cwd)?;
    let patch = read_git(
        &root,
        &["show", "--no-ext-diff", "--no-textconv", "--no-color", revision, "--"],
        std::time::Duration::from_secs(RUN_TIMEOUT_SECS),
        None,
    )?;
    let cut = patch.chars().count() > PATCH_LIMIT;
    Ok(json!({"patch": head_chars(&patch, PATCH_LIMIT), "cut": cut}))
}

fn valid_revision(revision: &str) -> bool {
    (4..=64).contains(&revision.len()) && revision.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn git_diff<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let root = git_root(&ctx.cwd)?;
    // `workbench.git_entry` (0.2.0): Git tracks the link at the selected path, and its target may be missing or
    // outside the repository — so the entry itself is not resolved, and `inside`'s symlink check does not apply.
    let file = git_entry(&root, params.or_dot("path"))?;
    let path = file.strip_prefix(&root).unwrap_or(&file).to_string_lossy().into_owned();
    let staged = params.is_one("staged");
    // `file.is_symlink()` is an lstat: the entry itself, never what it points at.
    let symlink = std::fs::symlink_metadata(&file)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false);
    let patch = if params.is_one("untracked") && symlink {
        // A link that was changed is shown as the link it now is, not as its target's bytes.
        match std::fs::read_link(&file) {
            Ok(target) => format!("+{}", target.to_string_lossy()),
            Err(error) => return Err(ActionError::unexpected(format!("{error}"))),
        }
    } else if params.is_one("untracked") {
        if !file.exists() {
            return Err(ActionError::not_found("That path no longer exists."));
        }
        let meta = std::fs::metadata(&file).map_err(|error| ActionError::unexpected(format!("{error}")))?;
        if !meta.is_file() || meta.len() > 1_000_000 {
            return Err(ActionError::bad("This file is too large to show as a diff."));
        }
        let bytes = std::fs::read(&file).map_err(|error| ActionError::unexpected(format!("{error}")))?;
        match String::from_utf8(bytes) {
            Ok(text) => text
                .lines()
                .map(|line| format!("+{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
            Err(_) => "Binary file. Open the file preview instead.".to_string(),
        }
    } else {
        let mut args: Vec<&str> = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        args.push("--ignore-submodules=dirty");
        if staged {
            args.push("--cached");
        }
        args.push("--");
        args.push(&path);
        read_git(&root, &args, std::time::Duration::from_secs(RUN_TIMEOUT_SECS), None)?
    };
    let cut = patch.chars().count() > PATCH_LIMIT;
    Ok(json!({"patch": head_chars(&patch, PATCH_LIMIT), "cut": cut, "path": path}))
}

// ---------------------------------------------------------------------------------------------------------------
// G16 terminals, G17 csv

fn terminals<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let after = match params.str("after") {
        Some(text) if !text.is_empty() => text
            .parse::<i64>()
            .map_err(|_| ActionError::unexpected("invalid literal for int()"))?,
        _ => 0,
    };
    let wanted = params.str("id").filter(|id| !id.is_empty());
    let owner = ctx
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut items = Vec::new();
    for terminal in host.terminals() {
        if terminal.owner != owner {
            continue;
        }
        if let Some(id) = wanted {
            if id != terminal.id {
                continue;
            }
        }
        items.push(host.terminal_read(&terminal.id, after));
    }
    Ok(json!({"items": items}))
}

fn csv<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let path = inside(&ctx.cwd, params.str("path").unwrap_or(""), true)?;
    let meta = std::fs::metadata(&path).map_err(|error| ActionError::unexpected(format!("{error}")))?;
    if !meta.is_file() || meta.len() > CSV_BYTES_LIMIT {
        return Err(ActionError::bad("CSV preview is limited to 2 MB."));
    }
    let bytes = std::fs::read(&path).map_err(|error| ActionError::unexpected(format!("{error}")))?;
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| ActionError::bad("CSV must be UTF-8 encoded."))?;
    let delimiter = if path.extension().map(|ext| ext.to_string_lossy().to_lowercase()) == Some("tsv".to_string()) {
        '\t'
    } else {
        ','
    };
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in parse_csv(&text, delimiter) {
        rows.push(row.into_iter().take(CSV_COLUMNS_LIMIT).collect());
        if rows.len() > CSV_ROWS_LIMIT {
            break;
        }
    }
    let cut = rows.len() > CSV_ROWS_LIMIT;
    rows.truncate(CSV_ROWS_LIMIT);
    Ok(json!({"rows": rows, "cut": cut, "path": path.to_string_lossy()}))
}

/// `csv.reader` with the `excel` dialect: quotes only open a field, `""` is a quote, and a blank line is an empty row.
pub fn parse_csv(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut line_has_chars = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if ch == '"' && field.is_empty() {
            in_quotes = true;
            line_has_chars = true;
        } else if ch == delimiter {
            row.push(std::mem::take(&mut field));
            line_has_chars = true;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if line_has_chars || !field.is_empty() {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            } else {
                rows.push(Vec::new());
            }
            line_has_chars = false;
        } else {
            field.push(ch);
            line_has_chars = true;
        }
    }
    if line_has_chars || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

// `session_info` is re-exported for tests of the record shape.
pub use super::session_info as record_info;
