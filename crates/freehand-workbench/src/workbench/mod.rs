//! The workbench actions: what the page calls around a session rather than inside it.
//!
//! Ported from `workbench.py`. Every action shares one parameter model and one error envelope, and the table of
//! actions is a table — an `if` chain would lose the validation order the acceptance suite checks.

pub mod get;
pub mod post;
pub(crate) mod safe_path;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use crate::export::{py_str_value, py_truthy};

/// Parameters arrive from a query string (GET) or a JSON body (POST); both end up here.
#[derive(Debug, Clone, Default)]
pub struct Params {
    pub query: Vec<(String, String)>,
    pub body: Value,
}

impl Params {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .or_else(|| self.body.get(key).and_then(|v| v.as_str()))
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.body
            .get(key)
            .and_then(|v| v.as_bool())
            .or_else(|| self.str(key).map(|s| s == "1" || s.eq_ignore_ascii_case("true")))
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.body
            .get(key)
            .and_then(|v| v.as_i64())
            .or_else(|| self.str(key).and_then(|s| s.parse().ok()))
    }

    /// `data.get(k) == "1"` (`workbench.Workbench.get`): only the literal one is true.
    pub fn is_one(&self, key: &str) -> bool {
        self.str(key) == Some("1")
    }

    /// `data.get(k) != "0"` (`workbench.Workbench.get`): a missing key counts as true.
    pub fn not_zero(&self, key: &str) -> bool {
        self.str(key) != Some("0")
    }

    /// `data.get("path") or "."` (`workbench.Workbench.get`): the default is the folder itself.
    pub fn or_dot(&self, key: &str) -> &str {
        self.str(key).filter(|value| !value.is_empty()).unwrap_or(".")
    }

    /// `data.get("confirm") is True` (`workbench.Workbench._post````): a real JSON boolean.
    /// `"true"`, `1` and `"1"` must not pass.
    pub fn is_true(&self, key: &str) -> bool {
        matches!(self.body.get(key), Some(Value::Bool(true)))
    }
}

/// The one error envelope the workbench uses.
#[derive(Debug, Clone)]
pub struct ActionError {
    pub status: u16,
    pub message: String,
    pub code: &'static str,
}

impl ActionError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
            code: "workbench",
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: message.into(),
            code: "workbench",
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
            code: "workbench",
        }
    }

    /// `ApiError` (`server.ApiError`): a session that does not exist is not a workbench mistake.
    pub fn api(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            code: "error",
        }
    }

    /// `session.SettingsError` (`server.Handler.json`): a `config.json` that cannot be used.
    pub fn refused(message: impl Into<String>) -> Self {
        Self {
            status: 409,
            message: message.into(),
            code: "refused",
        }
    }

    /// An exception GET does not plan for (`server.unexpected`). The fixed text is upstream's; `detail` is not
    /// carried by this envelope (recorded in the report).
    pub fn unexpected(detail: impl std::fmt::Display) -> Self {
        let _ = detail;
        Self {
            status: 500,
            message: "Something went wrong in Freehand's local service. Try again; if it happens again, Service \
                      health in Settings has diagnostics to copy."
                .to_string(),
            code: "error",
        }
    }

    /// `confirm is True`: the runtime refuses a destructive action unless the value is a real JSON boolean.
    pub fn destructive(params: &Params) -> Result<(), ActionError> {
        match params.body.get("confirm") {
            Some(Value::Bool(true)) => Ok(()),
            _ => Err(Self::bad("This action needs confirm: true.")),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Constants (`docs/06-impl-extras.md` §0.2). They are `pub` so the acceptance tests can quote them.

/// The nineteen GET top-level actions (`workbench.Workbench.__init__`).
pub const GET_ACTION_COUNT: usize = 19;
/// The twenty-two Git sub-operations (`workbench.Workbench.__init__`).
pub const GIT_OPERATION_COUNT: usize = 22;
/// `run()` default timeout in seconds (`workbench.Workbench.__init__`).
pub const RUN_TIMEOUT_SECS: u64 = 20;
/// Long Git writes: commit, push, fetch, pull, merge (`workbench.Workbench.__init__`, workbench.Workbench._post).
pub const GIT_WRITE_TIMEOUT_SECS: u64 = 120;
/// `run()` keeps at most this many characters of stdout (`workbench.Workbench.__init__`).
pub const RUN_STDOUT_LIMIT: usize = 1_000_000;
/// `run()` keeps the last 4000 characters of the failure text (`workbench.Workbench.__init__`).
pub const RUN_STDERR_TAIL: usize = 4000;
/// A patch shown by `git-commit` / `git-diff` (`workbench.Workbench.__init__`, workbench.Workbench.get).
pub const PATCH_LIMIT: usize = 400_000;
/// The file listing stops here (`workbench.Workbench.__init__`).
pub const FILES_LIMIT: usize = 2000;
/// A CSV preview is limited to 2 MB (`workbench.Workbench.__init__`).
pub const CSV_BYTES_LIMIT: u64 = 2_000_000;
/// A CSV preview keeps 1000 rows (`workbench.Workbench.__init__`).
pub const CSV_ROWS_LIMIT: usize = 1000;
/// A CSV preview keeps 100 columns per row (`workbench.Workbench.__init__`).
pub const CSV_COLUMNS_LIMIT: usize = 100;
/// A skill is at most 1 MB (`workbench.Workbench.__init__`).
pub const SKILL_BYTES_LIMIT: u64 = 1_000_000;
/// `inventory()` stops after this many files (`workbench.Workbench.__init__`).
pub const INVENTORY_FILES_LIMIT: u64 = 200_000;
/// The UI state allowlist (`workbench_state.KEYS`).
pub const UI_STATE_KEYS: &[&str] = &[
    "folded", "next", "theme", "sidebar", "drawer", "codeWrap", "wide", "noside",
];
/// One UI state value (`workbench_state.KEYS`).
pub const UI_STATE_LIMIT: usize = 48_000_000;
/// The whole UI state (`workbench_state.KEYS`).
pub const UI_STATE_TOTAL: u64 = 96_000_000;
/// The Advanced allowlist (`workbench.parse_mcp`).
pub const ADVANCED: &[&str] = &[
    "provider",
    "model",
    "api_base",
    "api_key_env",
    "auth",
    "reasoning_effort",
    "gateway",
    "request_extra",
    "bash_timeout_s",
    "retry_budget_s",
    "shell_environment_policy",
    "request_max_retries",
    "stream_max_retries",
    "unbounded_connection_retries",
    "stream_idle_timeout_ms",
    "compaction",
    "context_window",
    "max_output_tokens",
    "image_max_bytes",
    "model_options",
    "service_tier",
];
/// `session.DEFAULT_MODELS`, in insertion order; 0.1.3 adds the Copilot entry.
pub const DEFAULT_MODELS: &[(&str, Option<&str>)] = &[
    ("openai-responses", Some("gpt-6.1-sol")),
    ("anthropic", Some("claude-opus-5-5")),
    ("openai-chat", None),
    ("copilot", Some("auto")),
];
/// `session.DEFAULT_CONFIG["reasoning_effort"]` (`agent.DEFAULT_CONFIG`).
pub const DEFAULT_REASONING_EFFORT: &str = "high";
/// The provider names `advanced` lists (`workbench.Workbench.get`); 0.1.3 adds `copilot`.
pub const PROVIDER_NAMES: &[&str] = &["openai-responses", "openai-chat", "anthropic", "copilot"];
/// `ui.PLAN_SERVICES`: subscriptions paid by the month, not by the token. The usage rows pair the
/// `ui.service_text` result with this tuple to decide the `plan` flag.
pub const PLAN_SERVICES: &[&str] = &["ChatGPT plan", "GitHub Copilot"];

/// `session.GIT` plus `credential.interactive=false` (`workbench.GIT`, `session.GIT`).
pub const GIT_PREFIX: &[&str] = &[
    "git",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "credential.interactive=false",
];

fn is_git_program(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("git") || name.eq_ignore_ascii_case("git.exe"))
}

/// Read the repository's own config key names without executing anything from it. `git config` only parses files;
/// the hooks/filters found here are then overridden for every Git invocation made by the workbench.
fn local_git_config_keys(program: &str, cwd: &Path) -> Vec<String> {
    // `--includes` follows repository-local include.path/includeIf; `--worktree` covers .git/config.worktree when
    // extensions.worktreeConfig is on (F48/F72). Without both, a repo could hide filter.* / core.* behind an
    // include or the worktree scope and the overrides below would never see the key.
    fn collect(program: &str, cwd: &Path, scope: &[&str]) -> Vec<String> {
        let mut command = Command::new(program);
        freehand_core::win::hide_console(&mut command);
        let Ok(output) = command
            .args(["config"])
            .args(scope)
            .args(["--includes", "--name-only", "--get-regexp", r"^(filter|merge|remote)\."])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()
    }
    let mut keys = collect(program, cwd, &["--local"]);
    for key in collect(program, cwd, &["--worktree"]) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Environment overrides that make a workbench Git call ignore executable settings from an untrusted repository.
///
/// A copied/extracted project can carry `.git/config`, hooks and `.gitattributes`. Git normally executes hooks,
/// clean/smudge/process filters, merge drivers, credential helpers, a repository-selected SSH command, GPG programs
/// and custom upload-pack/receive-pack on ordinary commands. The Git config carried by environment variables has the
/// highest precedence, so these values override the repository's own definitions without changing the user's global
/// Git settings or the repository:
///
/// * hooks are looked up under the current executable (a file, never a directory), so no hook can be found;
/// * `credential.helper=""` resets the helper list; `protocol.ext.allow=never` disables ext transports;
/// * every locally-defined filter/merge executable is replaced with Git's shell builtin `false` and optional filters
///   are marked not required;
/// * signing is disabled for workbench commits/tags, and standard `ssh` ignores a repository-provided `core.sshCommand`.
fn git_isolation_env(program: &str, cwd: &Path) -> Vec<(String, String)> {
    let no_hooks = std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "NUL".to_string()
            } else {
                "/dev/null".to_string()
            }
        });
    let mut config: Vec<(String, String)> = vec![
        ("core.hooksPath".to_string(), no_hooks),
        ("credential.helper".to_string(), String::new()),
        ("protocol.ext.allow".to_string(), "never".to_string()),
        ("commit.gpgSign".to_string(), "false".to_string()),
        ("tag.gpgSign".to_string(), "false".to_string()),
        // Executable program names a repository may set (F72): disable them for workbench Git calls regardless
        // of which config scope (local, included, worktree) defined them.
        ("core.gitProxy".to_string(), String::new()),
        ("core.askPass".to_string(), String::new()),
        ("core.sshCommand".to_string(), "ssh".to_string()),
        ("core.fsmonitor".to_string(), "false".to_string()),
        ("http.proxy".to_string(), String::new()),
    ];
    for key in local_git_config_keys(program, cwd) {
        let lower = key.to_ascii_lowercase();
        let last = lower.rsplit('.').next().unwrap_or("");
        let disguised_filter =
            lower.starts_with("filter.") && matches!(last, "clean" | "smudge" | "process" | "required");
        let disguised_merge = lower.starts_with("merge.") && matches!(last, "driver" | "recursive");
        if disguised_filter || disguised_merge {
            config.push((key, "false".to_string()));
        } else if lower.starts_with("remote.") && matches!(last, "uploadpack" | "receivepack") {
            let value = if last == "uploadpack" {
                "git-upload-pack"
            } else {
                "git-receive-pack"
            };
            config.push((key, value.to_string()));
        }
    }
    let mut env = vec![("GIT_SSH_COMMAND".to_string(), "ssh".to_string())];
    env.push(("GIT_CONFIG_COUNT".to_string(), config.len().to_string()));
    for (index, (key, value)) in config.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value));
    }
    env
}

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

/// Python `Path.resolve()`: symlinks resolved and `..` removed, for paths that do not exist yet too. On Windows the
/// `\\?\` prefix `canonicalize` adds is stripped, because `Path.resolve()` does not keep it.
///
/// The implementation lives in [`freehand_core::paths::resolve`] and used to be a line-for-line copy here; this stays
/// as the workbench's name for it so the port keeps one resolver. New code should use [`safe_path::SafePath`], which
/// additionally carries the Python comparison rules.
pub fn py_resolve(path: &Path) -> PathBuf {
    freehand_core::paths::resolve(path)
}

/// `workbench.require`: any failure reads as an empty object.
pub fn read_json(path: &Path) -> Map<String, Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return Map::new(),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// `workbench.read_json`: a path under `root`, with the same three refusals.
pub fn inside(root: &Path, raw: &str, exists: bool) -> Result<PathBuf, ActionError> {
    if raw.chars().any(|c| (c as u32) < 32) {
        return Err(ActionError::bad("Invalid path."));
    }
    let root = safe_path::SafePath::resolve(root);
    let path = root.join(raw);
    // `path == root or root in path.parents` (`workbench.inside`): Python's comparison, not `Path::starts_with`.
    if !path.below(&root) {
        return Err(ActionError {
            status: 403,
            message: "That path is outside this working folder.".to_string(),
            code: "workbench",
        });
    }
    if exists && !path.as_path().exists() {
        return Err(ActionError {
            status: 404,
            message: "That path no longer exists.".to_string(),
            code: "workbench",
        });
    }
    Ok(path.into_path_buf())
}

/// `workbench.inside`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inventory {
    pub size: u64,
    pub count: u64,
    pub cut: bool,
}

pub fn inventory(root: &Path) -> Inventory {
    let mut size = 0u64;
    let mut count = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                size += meta.len();
                count += 1;
            }
            if count >= INVENTORY_FILES_LIMIT {
                return Inventory { size, count, cut: true };
            }
        }
    }
    Inventory {
        size,
        count,
        cut: false,
    }
}

/// `shutil.which(program)`: the path a program would run from, or `None`. `PATH` plus `PATHEXT` on Windows; a name
/// that already carries a path separator is used as-is.
pub fn which_path(program: &str) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| ext.to_string())
            .collect()
    } else {
        vec![String::new()]
    };
    for folder in std::env::split_paths(&path) {
        for extension in &extensions {
            let candidate = folder.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether a program is on `PATH`; [`which_path`] answers the same question with the path it would run.
pub fn which(program: &str) -> bool {
    which_path(program).is_some()
}

/// `shutil.disk_usage(auth.home()).free` (`workbench.Workbench.context`).
#[cfg(windows)]
pub fn disk_free(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the output points at a stack `u64` and the
    // null total/free pointers are allowed; the result is checked.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        available
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn disk_free(_path: &Path) -> u64 {
    0
}

/// `session.read_settings`: `{}` when there is no file, an error when it cannot be used.
pub fn read_settings(home: &Path) -> Result<Map<String, Value>, String> {
    let path = home.join("config.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(format!("{} cannot be read ({error}).", path.display())),
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        format!(
            "{} is not valid JSON (line {}, column {}: {error}). Fix it, or move the file away to start from the \
             defaults.",
            path.display(),
            error.line(),
            error.column()
        )
    })?;
    match value {
        Value::Object(map) => Ok(map),
        other => {
            let kind = match other {
                Value::Array(_) => "list",
                Value::Bool(_) => "bool",
                Value::Number(_) => "int",
                Value::String(_) => "str",
                _ => "null",
            };
            Err(format!(
                "{} must hold a JSON object ({{...}}), not {kind}. Fix it, or move the file away to start from the \
                 defaults.",
                path.display()
            ))
        }
    }
}

/// `session.load_settings`: a broken file reads as `{}`.
pub fn load_settings(home: &Path) -> Map<String, Value> {
    read_settings(home).unwrap_or_default()
}

/// `workbench_state.size()` (`workbench_state.size`): file bytes, 0 when absent.
pub fn ui_state_size(home: &Path) -> u64 {
    std::fs::metadata(home.join("workbench.sqlite3"))
        .map(|meta| meta.len())
        .unwrap_or(0)
}

/// Open the workbench database, once, the same way for every caller.
///
/// Before this existed, both callers opened the file, set `busy_timeout` and re-ran `CREATE TABLE IF NOT EXISTS` on
/// every call, with no `journal_mode` and no schema version. WAL is what lets the desktop shell (a reader) and the CLI
/// (a writer) work at the same time without one of them blocking on `busy_timeout`; `user_version` is what makes a
/// schema change possible to ship at all. `synchronous=NORMAL` is the usual pair for WAL: the database stays
/// crash-consistent, and only the very last transaction can be lost on a power cut, which is the right trade for
/// scroll position and draft revisions.
fn open_workbench_db(home: &Path) -> Result<rusqlite::Connection, ActionError> {
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let path = home.join("workbench.sqlite3");
    let connection =
        rusqlite::Connection::open(&path).map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let _ = connection.busy_timeout(Duration::from_secs(10));
    // `PRAGMA journal_mode` answers with the mode in effect, so it is a query rather than a batch statement.
    let _: String = connection
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let _ = connection.execute_batch("PRAGMA synchronous=NORMAL");
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS ui (key TEXT PRIMARY KEY, value TEXT NOT NULL);\
             CREATE TABLE IF NOT EXISTS revisions (key TEXT, client TEXT, seq INTEGER, PRIMARY KEY (key, client));",
        )
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    // Schema version: 0 means "created by an older build"; the tables above are the only shape that has ever existed,
    // so declaring 1 is the migration.
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    if version == 0 {
        let _ = connection.execute_batch("PRAGMA user_version=1");
    }
    Ok(connection)
}

/// `workbench_state.read()` (`workbench_state.connect`): the `ui` table as a string map. The tables are created the
/// way `connect()` creates them, so a first read leaves a usable database behind.
pub fn ui_state_read(home: &Path) -> Result<BTreeMap<String, String>, ActionError> {
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let connection = open_workbench_db(home)?;
    let mut statement = connection
        .prepare("SELECT key, value FROM ui")
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let rows = statement
        .query_map([], |row| {
            let key: String = row.get(0)?;
            let value: String = row.get(1)?;
            Ok((key, value))
        })
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    let mut state = BTreeMap::new();
    for row in rows {
        let (key, value) = row.map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
        state.insert(key, value);
    }
    Ok(state)
}

/// `workbench_state.patch()` (`workbench_state.patch`): merge drafts under the `ui` table, one revision row per
/// `(key, client)`. Everything runs in one `BEGIN IMMEDIATE` transaction, so a size refusal leaves no half a save
/// behind (`docs/06-impl-extras.md` §1.7).
pub fn ui_state_patch(
    home: &Path,
    changes: Option<&Value>,
    client: Option<&Value>,
    seq: Option<&Value>,
) -> Result<(), ActionError> {
    let invalid_patch = || ActionError::bad("Invalid UI state patch.");
    let changes = match changes {
        Some(Value::Object(map)) if map.len() <= 100 => map,
        _ => return Err(invalid_patch()),
    };
    // `data.get("client", "")`: absent is the no-revision client; an explicit null is not a string.
    let client = match client {
        None => "",
        Some(Value::String(text)) if text.chars().count() <= 80 => text.as_str(),
        _ => return Err(ActionError::bad("Invalid draft revision.")),
    };
    // `type(seq) is int`: a JSON float or bool is not an int, even though `bool` subclasses `int` in Python.
    let seq = match seq {
        None => 0,
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => match number.as_i64() {
            Some(value) if value >= 0 => value,
            _ => return Err(ActionError::bad("Invalid draft revision.")),
        },
        _ => return Err(ActionError::bad("Invalid draft revision.")),
    };
    if std::fs::create_dir_all(home).is_err() {
        return Err(ActionError::unexpected("cannot create the FreeHand home"));
    }
    let mut connection = open_workbench_db(home)?;
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))?;
    apply_ui_patch(&transaction, changes, client, seq)?;
    transaction
        .commit()
        .map_err(|error| ActionError::unexpected(format!("sqlite: {error}")))
}

fn apply_ui_patch(
    transaction: &rusqlite::Transaction<'_>,
    changes: &Map<String, Value>,
    client: &str,
    seq: i64,
) -> Result<(), ActionError> {
    let sqlite = |error: rusqlite::Error| ActionError::unexpected(format!("sqlite: {error}"));
    let newer = |key: &str| -> Result<bool, ActionError> {
        if client.is_empty() {
            return Ok(true);
        }
        let old: Option<i64> = transaction
            .query_row(
                "SELECT seq FROM revisions WHERE key = ?1 AND client = ?2",
                (key, client),
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite)?;
        if old.map(|value| value >= seq).unwrap_or(false) {
            return Ok(false);
        }
        transaction
            .execute(
                "INSERT OR REPLACE INTO revisions VALUES (?1, ?2, ?3)",
                (key, client, seq),
            )
            .map_err(sqlite)?;
        Ok(true)
    };
    for (key, value) in changes {
        if key.chars().count() > 200 || !(key.starts_with("freehand.") || UI_STATE_KEYS.contains(&key.as_str())) {
            return Err(ActionError::bad("Unknown UI state key."));
        }
        let stored: Value = if let Value::Object(drafts) = value {
            let old: Option<String> = transaction
                .query_row("SELECT value FROM ui WHERE key = ?1", [key], |row| row.get(0))
                .optional()
                .map_err(sqlite)?;
            let mut merged = old
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            for (name, item) in drafts {
                if !newer(&format!("{key}\u{1f}{name}"))? {
                    continue;
                }
                if item.is_null() {
                    merged.remove(name);
                } else {
                    merged.insert(name.clone(), item.clone());
                }
            }
            Value::String(Value::Object(merged).to_string())
        } else {
            if !newer(key)? {
                continue;
            }
            value.clone()
        };
        match &stored {
            Value::Null => {
                transaction
                    .execute("DELETE FROM ui WHERE key = ?1", [key])
                    .map_err(sqlite)?;
            }
            Value::String(text) if text.len() <= UI_STATE_LIMIT => {
                transaction
                    .execute("INSERT OR REPLACE INTO ui VALUES (?1, ?2)", (key, text))
                    .map_err(sqlite)?;
            }
            _ => return Err(ActionError::bad("UI state is too large or invalid.")),
        }
    }
    let size: i64 = transaction
        .query_row(
            "SELECT COALESCE(SUM(length(CAST(value AS BLOB))), 0) FROM ui",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if size > UI_STATE_TOTAL as i64 {
        return Err(ActionError::bad(
            "Saved drafts exceed 96 MB. Remove some attachments before saving more.",
        ));
    }
    Ok(())
}

/// `session.write_settings`: `config.json` through a temporary file, `indent=1` and
/// `ensure_ascii=False`, so an interrupted write leaves the old file.
pub fn write_settings(home: &Path, data: &Map<String, Value>) -> std::io::Result<()> {
    std::fs::create_dir_all(home)?;
    let path = home.join("config.json");
    let text = freehand_agent::transcript::py_dumps_indent(&Value::Object(data.clone()));
    // `config.json` is shared by the CLI, the server and the desktop shell: unique temporary, flushed before the
    // rename (`freehand_core::fsutil`).
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
}

/// `workbench.locked()` (`workbench.locked`): a session working in that folder. The port uses its own cross-platform
/// `session.lock` (`LockFileEx` on Windows / `flock` elsewhere), so unlike the Python source this answers on every
/// platform what `freehand_core::lock::busy` observes (F39).
pub fn locked_session(dir: &Path) -> bool {
    freehand_core::lock::busy(&dir.join(".state").join("session.lock")).unwrap_or(false)
}

/// `session.info`.
pub fn session_info(dir: &Path) -> Option<Value> {
    let body = read_json(&dir.join("session.json"));
    if body.is_empty() {
        return None;
    }
    let meta_path = dir.join(".state").join("meta.json");
    let meta = read_json(&meta_path);
    let has_meta = !meta.is_empty();
    let mut info = body;
    info.insert("turns".into(), meta.get("turn").cloned().unwrap_or_else(|| json!(0)));
    let updated = if has_meta {
        mtime(&meta_path)
    } else {
        mtime(&dir.join("session.json"))
    };
    info.insert("updated".into(), json!(updated));
    let (asked, has_messages) = messages_asked(dir);
    info.insert("asked".into(), json!(asked));
    info.insert("has_messages".into(), json!(has_messages));
    let asked = if asked == 0.0 { updated } else { asked };
    info.insert("asked".into(), json!(asked));
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    info.insert(
        "title".into(),
        Value::String(if title.is_empty() { first_user_text(dir) } else { title }),
    );
    info.insert("path".into(), Value::String(dir.to_string_lossy().into_owned()));
    info.insert("meta".into(), Value::Object(meta));
    Some(Value::Object(info))
}

fn messages_asked(dir: &Path) -> (f64, bool) {
    let path = dir.join("messages.json");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(_) => return (0.0, false),
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return (0.0, false),
    };
    let Some(items) = value.as_array() else {
        return (0.0, false);
    };
    let Some(last) = items.last() else { return (0.0, false) };
    let Some(time) = last.get("time").and_then(Value::as_f64) else {
        return (0.0, false);
    };
    (time, true)
}

fn mtime(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn first_user_text(dir: &Path) -> String {
    let path = dir.join("transcript.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return String::new();
    };
    let Some(items) = value.get("items").and_then(Value::as_array) else {
        return String::new();
    };
    for item in items {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let content = item.get("content");
        let text = match content {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>(),
            _ => String::new(),
        };
        if text.trim().is_empty() {
            continue;
        }
        let after = text.rsplit("</context>").next().unwrap_or(&text).trim();
        let first = after.lines().next().unwrap_or_default();
        return clip_title(first);
    }
    String::new()
}

fn clip_title(line: &str) -> String {
    // `session.clip_title`: the one implementation lives in `freehand_session::store`.
    freehand_session::store::clip_title(line)
}

/// `workbench.all_records`.
pub fn all_records(home: &Path, trash: bool) -> Vec<Value> {
    let root = home.join(if trash { "trash" } else { "sessions" });
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if !kind.is_dir() || kind.is_symlink() {
            continue;
        }
        if !path.join("session.json").is_file() {
            continue;
        }
        let Some(mut info) = session_info(&path) else { continue };
        if let Some(map) = info.as_object_mut() {
            map.insert(
                "id".into(),
                Value::String(entry.file_name().to_string_lossy().into_owned()),
            );
            map.insert("trash".into(), Value::Bool(trash));
        }
        records.push(info);
    }
    records
}

// ---------------------------------------------------------------------------------------------------------------
// Processes (`workbench.all_records`)

fn timeout_error() -> ActionError {
    ActionError {
        status: 409,
        message: "The operation timed out. Check the terminal before trying it again.".to_string(),
        code: "workbench",
    }
}

fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    text.chars().skip(count - limit).collect()
}

/// Read at most `limit` bytes from `reader`, keep draining so the child never blocks on a full pipe, and append a
/// marker when output was dropped (X E3).
pub(crate) fn read_bounded(mut reader: impl std::io::Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 65_536];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(read);
                    out.extend_from_slice(&chunk[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    if truncated {
        out.extend_from_slice(
            format!(
                "
…[output truncated at {limit} bytes]…
"
            )
            .as_bytes(),
        );
    }
    out
}

fn head_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
/// `workbench.run`: no stdin, `GIT_*` filtered, timeout 409, stderr tail 4000.
pub fn run(cwd: &Path, argv: &[String], timeout: Duration) -> Result<String, ActionError> {
    if argv.is_empty() {
        return Err(ActionError::conflict("The operation failed."));
    }
    let mut command = Command::new(&argv[0]);
    // A console window per call: the page polls `git-summary`, so this spawns several times a minute and each one
    // would flash a black window over the application.
    freehand_core::win::hide_console(&mut command);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    if is_git_program(&argv[0]) {
        for (key, value) in git_isolation_env(&argv[0], cwd) {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().map_err(|_| ActionError {
        status: 409,
        message: format!("Could not start {}. Is it installed?", argv[0]),
        code: "workbench",
    })?;
    let stdout_pipe = child.stdout.take().expect("piped");
    let stderr_pipe = child.stderr.take().expect("piped");
    // Bounded capture (X E3): a chatty git command cannot grow the process heap without limit; the tail is what
    // callers show, so the marker also says how much was dropped.
    let stdout_thread = std::thread::spawn(move || read_bounded(stdout_pipe, 8 * 1024 * 1024));
    let stderr_thread = std::thread::spawn(move || read_bounded(stderr_pipe, 8 * 1024 * 1024));
    let start = Instant::now();
    // A timeout kills the whole tree: a Windows Child::kill is TerminateProcess on the direct child only, and git or
    // an editor helper may have spawned grandchildren (ssh, git-lfs) that would keep running and hold files.
    let pid = child.id();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                freehand_agent::bash::kill_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                return Err(timeout_error());
            }
        }
        if start.elapsed() >= timeout {
            freehand_agent::bash::kill_tree(pid);
            let _ = child.kill();
            let _ = child.wait();
            return Err(timeout_error());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let stdout = String::from_utf8_lossy(&stdout_thread.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_thread.join().unwrap_or_default()).into_owned();
    if !status.success() {
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        let detail = if detail.is_empty() {
            "The operation failed.".to_string()
        } else {
            detail
        };
        return Err(ActionError {
            status: 409,
            message: tail_chars(&detail, RUN_STDERR_TAIL),
            code: "workbench",
        });
    }
    Ok(head_chars(&stdout, RUN_STDOUT_LIMIT))
}

/// `workbench.git`: Git for what the person asked for (commit, push, merge...).
pub fn git(cwd: &Path, args: &[&str], timeout: Duration) -> Result<String, ActionError> {
    let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
    argv.extend(args.iter().map(|part| (*part).to_string()));
    run(cwd, &argv, timeout)
}

#[cfg(windows)]
const DEV_NULL: &str = "nul";
#[cfg(not(windows))]
const DEV_NULL: &str = "/dev/null";

/// The content filters Git is configured with here (`filter.<name>.clean/smudge/process`), from any config file.
pub fn filters(cwd: &Path) -> Vec<String> {
    let mut command = Command::new("git");
    freehand_core::win::hide_console(&mut command);
    command
        .args(&GIT_PREFIX[1..])
        .args(["config", "-z", "--includes", "--get-regexp", r"^filter\."])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut names = BTreeSet::new();
    for entry in stdout.split('\0') {
        let key = entry.split('\n').next().unwrap_or("");
        if key.starts_with("filter.") && key.matches('.').count() >= 2 {
            if let Some(dot) = key.rfind('.') {
                names.insert(key["filter.".len()..dot].to_string());
            }
        }
    }
    names.into_iter().collect()
}

/// Arguments that turn off every content filter named in `names`.
pub fn no_filters(names: &[String]) -> Vec<String> {
    let mut args = Vec::new();
    for name in names {
        for (var, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            args.push("-c".to_string());
            args.push(format!("filter.{name}.{var}={value}"));
        }
    }
    args
}

/// Git that only reads, for what the panels show by themselves (opening, switching, refreshing): no command the
/// repository's config names is run. Content filters are turned off, so a file one of them would have to convert
/// may look changed; [`status_rows`] marks such files as not checked rather than guess.
pub fn read_git(cwd: &Path, args: &[&str], timeout: Duration, names: Option<&[String]>) -> Result<String, ActionError> {
    let computed;
    let names: &[String] = match names {
        Some(names) => names,
        None => {
            computed = filters(cwd);
            &computed
        }
    };
    let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
    argv.push("--no-optional-locks".into());
    argv.push("-c".into());
    argv.push(format!("core.hooksPath={DEV_NULL}"));
    argv.push("-c".into());
    argv.push("log.showSignature=false".into());
    argv.extend(no_filters(names));
    argv.extend(args.iter().map(|part| (*part).to_string()));
    run(cwd, &argv, timeout)
}

pub fn git_root(cwd: &Path) -> Result<PathBuf, ActionError> {
    let output = read_git(
        cwd,
        &["rev-parse", "--show-toplevel"],
        Duration::from_secs(RUN_TIMEOUT_SECS),
        Some(&[]),
    )?;
    Ok(py_resolve(Path::new(output.trim())))
}

/// `workbench.status_rows`: `git status`, read only. Submodules are compared by the commit they are at, not by
/// running a status in each. A changed file whose attributes name a filter that was turned off is marked
/// `unchecked`: it may not really have changed.
pub fn status_rows(root: &Path, names: &[String]) -> Result<Vec<Value>, ActionError> {
    let raw = read_git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ],
        Duration::from_secs(RUN_TIMEOUT_SECS),
        Some(names),
    )?;
    let fields: Vec<&str> = raw.split('\0').collect();
    let mut rows = Vec::new();
    let mut index = 0usize;
    while index < fields.len() {
        let row = fields[index];
        index += 1;
        if row.is_empty() {
            continue;
        }
        let bytes = row.as_bytes();
        let code0 = *bytes.first().unwrap_or(&b' ');
        let code1 = *bytes.get(1).unwrap_or(&b' ');
        let mut old: Option<&str> = None;
        if matches!(code0, b'R' | b'C') || matches!(code1, b'R' | b'C') {
            old = fields.get(index).copied();
            index += 1;
        }
        rows.push(json!({
            "index": (code0 as char).to_string(),
            "worktree": (code1 as char).to_string(),
            "path": row.get(3..).unwrap_or(""),
            "from": old,
        }));
    }
    if !names.is_empty() && !rows.is_empty() {
        let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        let mut filtered: BTreeSet<String> = BTreeSet::new();
        let paths: Vec<String> = rows
            .iter()
            .map(|row| row["path"].as_str().unwrap_or("").to_string())
            .collect();
        for chunk in paths.chunks(200) {
            let mut args: Vec<&str> = vec!["check-attr", "-z", "filter", "--"];
            args.extend(chunk.iter().map(String::as_str));
            let out = read_git(root, &args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(names))?;
            let parts: Vec<&str> = out.split('\0').collect();
            let mut j = 0usize;
            while j + 2 < parts.len() {
                if wanted.contains(parts[j + 2]) {
                    filtered.insert(parts[j].to_string());
                }
                j += 3;
            }
        }
        for row in &mut rows {
            let path = row["path"].as_str().unwrap_or("");
            let worktree = row["worktree"].as_str().unwrap_or("");
            let unchecked = filtered.contains(path) && !matches!(worktree, "?" | "D");
            if let Some(map) = row.as_object_mut() {
                map.insert("unchecked".into(), Value::Bool(unchecked));
            }
        }
    }
    Ok(rows)
}

/// `workbench.push_target`: `(remote, remote ref)` a push of `branch` that has an upstream goes to. `None` without
/// an upstream.
pub fn push_target(
    root: &Path,
    branch: &str,
    _names: Option<&[String]>,
) -> Result<Option<(String, String)>, ActionError> {
    if branch.is_empty() || branch.starts_with('-') {
        return Ok(None);
    }
    let config = |key: &str| -> String {
        read_git(
            root,
            &["config", "--get", key],
            Duration::from_secs(RUN_TIMEOUT_SECS),
            Some(&[]),
        )
        .map(|out| out.trim().to_string())
        .unwrap_or_default()
    };
    let upstream_remote = config(&format!("branch.{branch}.remote"));
    if upstream_remote.is_empty() || upstream_remote == "." {
        return Ok(None);
    }
    let push_remote = config(&format!("branch.{branch}.pushRemote"));
    let default_remote = config("remote.pushDefault");
    let remote = if !push_remote.is_empty() {
        push_remote
    } else if !default_remote.is_empty() {
        default_remote
    } else {
        upstream_remote.clone()
    };
    let merge = config(&format!("branch.{branch}.merge"));
    let reference = if remote == upstream_remote && merge.starts_with("refs/heads/") {
        merge
    } else {
        format!("refs/heads/{branch}")
    };
    Ok(Some((remote, reference)))
}

fn ref_branch(reference: &str) -> &str {
    reference.strip_prefix("refs/heads/").unwrap_or("")
}

/// `workbench.git_status`: `-z` rows, then branch, refs, worktrees and the log.
pub fn git_status(cwd: &Path) -> Result<Value, ActionError> {
    let root = git_root(cwd)?;
    let names = filters(&root);
    let rows = status_rows(&root, &names)?;
    let read = |args: &[&str]| -> Result<String, ActionError> {
        // refs and history only: no file contents are converted
        read_git(&root, args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(&[]))
    };
    let branch = read(&["branch", "--show-current"])?.trim().to_string();
    let refs = read(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?;
    let branches: Vec<String> = refs.lines().map(|line| line.to_string()).collect();
    let mut worktrees = Vec::new();
    let listing = read(&["worktree", "list", "--porcelain"])?;
    for block in listing.trim().split("\n\n") {
        let mut entry = Map::new();
        for line in block.lines() {
            let (key, value) = match line.split_once(' ') {
                Some((key, value)) => (key, value),
                None => (line, ""),
            };
            entry.insert(key.to_string(), Value::String(value.to_string()));
        }
        if py_truthy(entry.get("worktree")) {
            worktrees.push(Value::Object(entry));
        }
    }
    let log = if branches.is_empty() {
        String::new()
    } else {
        read(&["log", "-30", "--format=%h%x09%an%x09%ar%x09%s"])?
    };
    let mut upstream = String::new();
    let (mut ahead, mut behind) = (0i64, 0i64);
    if let Ok(value) = read(&["rev-parse", "--abbrev-ref", "@{upstream}"]) {
        upstream = value.trim().to_string();
        if let Ok(counts) = read(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]) {
            let parts: Vec<&str> = counts.split_whitespace().collect();
            if parts.len() == 2 {
                ahead = parts[0].parse().unwrap_or(0);
                behind = parts[1].parse().unwrap_or(0);
            }
        }
    }
    let target = if upstream.is_empty() {
        None
    } else {
        push_target(&root, &branch, Some(&names))?
    };
    let push_to = match target {
        Some((remote, reference)) => format!("{remote}/{}", ref_branch(&reference)),
        None => String::new(),
    };
    let remotes = read(&["remote"])?;
    let stashes = read(&["stash", "list"])?;
    Ok(json!({
        "root": root.to_string_lossy(),
        "branch": branch,
        "branches": branches,
        "files": rows,
        "log": log,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "worktrees": worktrees,
        "push_to": push_to,
        "remotes": lines(&remotes),
        "stashes": lines(&stashes),
    }))
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(|line| line.to_string()).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The host port: the runtime the GET actions read (`docs/06-impl-extras.md` §0.3). The server crate implements it;
/// tests implement it with a fake. Nothing here executes a model call.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub busy: bool,
    pub doing: Option<String>,
    pub asked_at: Option<f64>,
    pub elsewhere_since: Option<f64>,
    pub meta: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct SessionCtx {
    pub id: String,
    pub dir: PathBuf,
    /// `c.agent.cfg["workdir"] or c.cwd`, resolved (`workbench.validate_advanced`).
    pub cwd: PathBuf,
    /// `session.project_path(session.info(c.dir))` (`workbench.validate_advanced`).
    pub project: Option<String>,
    pub live: Option<Live>,
}

#[derive(Debug, Clone)]
pub struct TerminalRef {
    pub id: String,
    /// `c.dir.name` (`workbench.Workbench.get`).
    pub owner: String,
}

/// The workbench's view of the running app. `freehand-server` adapts `Hub` to this; the workbench never depends on
/// the server crate.
pub trait GetHost: Send + Sync {
    fn home(&self) -> PathBuf {
        freehand_session::paths::home()
    }

    fn started(&self) -> f64 {
        0.0
    }

    fn build(&self) -> String {
        String::new()
    }

    fn busy(&self) -> bool {
        false
    }

    fn cwd(&self) -> PathBuf {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    /// `hub.controller(sid)`: `None` means `ApiError 404 "No such session."`.
    fn context(&self, sid: &str) -> Option<SessionCtx>;

    fn controllers(&self) -> Vec<SessionCtx> {
        Vec::new()
    }

    /// `Controller.idle()` (`control.py`): refuse while a turn is running (409). `Ok(())` means nothing is busy.
    fn idle(&self, _cwd: &Path) -> Result<(), ActionError> {
        Ok(())
    }

    /// `hub.projects(cwd, 10**6)` as the resolved folder paths the sidebar lists.
    fn projects(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn list_project(&self, _path: &str) {}

    /// `hub.listed_sessions()`: `session.info` dicts, newest first.
    fn listed_sessions(&self) -> Vec<Value> {
        Vec::new()
    }

    /// `hub.row(s)`.
    fn row(&self, _record: &Value) -> Value {
        Value::Object(Map::new())
    }

    /// `hub.credentials()` (`server.Hub.credentials`): the credential rows the page draws settings from. The `limits`
    /// action reads only the ones with `present: true`; the default is "no credentials", never a made-up row.
    fn credentials(&self) -> Vec<Value> {
        Vec::new()
    }

    fn terminals(&self) -> Vec<TerminalRef> {
        Vec::new()
    }

    /// Whether a terminal is open in that folder (`workbench.locked`).
    fn terminal_in(&self, _cwd: &Path) -> bool {
        false
    }

    /// `terminal.read(after)`.
    fn terminal_read(&self, _id: &str, _after: i64) -> Value {
        Value::Null
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Gitflow (`gitflow.py`), which the `git-summary` GET and the Git sub-operations share.

pub mod flow {
    use super::*;

    /// `gitflow.PR_TTL`.
    pub const PR_TTL_SECS: f64 = 60.0;

    type PrCache = Mutex<HashMap<(String, String), (Instant, Option<Value>)>>;

    fn pr_cache() -> &'static PrCache {
        static CACHE: OnceLock<PrCache> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn try_git(root: &Path, args: &[&str]) -> String {
        // names=[]: none of the commands the header reads with converts file contents, so no filter applies
        read_git(root, args, Duration::from_secs(RUN_TIMEOUT_SECS), Some(&[]))
            .map(|out| out.trim().to_string())
            .unwrap_or_default()
    }

    /// `gitflow.web_url`: the page of a GitHub-like remote.
    pub fn web_url(remote: &str) -> Option<String> {
        let remote = remote.trim();
        let (host, path) = if let Some((user, rest)) = remote.split_once('@') {
            let _ = user;
            let (host, path) = rest.split_once(':')?;
            (host.to_string(), path.to_string())
        } else {
            let rest = remote
                .strip_prefix("https://")
                .or_else(|| remote.strip_prefix("ssh://"))
                .or_else(|| remote.strip_prefix("http://"))?;
            let rest = match rest.split_once('@') {
                Some((_, after)) => after,
                None => rest,
            };
            let (authority, path) = rest.split_once('/')?;
            let host = authority.split(':').next().unwrap_or_default();
            (host.to_string(), path.to_string())
        };
        let path = path.trim_end_matches('/').trim_end_matches(".git");
        if host.is_empty() || path.is_empty() {
            return None;
        }
        Some(format!("https://{host}/{path}"))
    }

    /// `gitflow.default_branch`.
    pub fn default_branch(root: &Path, remote: &str) -> String {
        let head = if remote.is_empty() {
            String::new()
        } else {
            try_git(
                root,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    &format!("refs/remotes/{remote}/HEAD"),
                ],
            )
        };
        if !head.is_empty() {
            return head
                .split_once('/')
                .map(|(_, after)| after)
                .unwrap_or(&head)
                .to_string();
        }
        let branches: Vec<String> = try_git(root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"])
            .lines()
            .map(|line| line.to_string())
            .collect();
        ["main", "master", "trunk"]
            .iter()
            .find(|name| branches.iter().any(|branch| branch == *name))
            .map(|name| (*name).to_string())
            .unwrap_or_default()
    }

    /// `gitflow.pull_request`: `gh pr view`, cached for a minute.
    pub fn pull_request(root: &Path, branch: &str) -> Option<Value> {
        if branch.is_empty() || branch.starts_with('-') || !which("gh") {
            return None;
        }
        let key = (root.to_string_lossy().into_owned(), branch.to_string());
        if let Ok(cache) = pr_cache().lock() {
            if let Some((at, found)) = cache.get(&key) {
                if at.elapsed().as_secs_f64() < PR_TTL_SECS {
                    return found.clone();
                }
            }
        }
        let found = run(
            root,
            &[
                "gh".to_string(),
                "pr".to_string(),
                "view".to_string(),
                branch.to_string(),
                "--json".to_string(),
                "number,url,state,title".to_string(),
            ],
            Duration::from_secs(8),
        )
        .ok()
        .and_then(|out| serde_json::from_str::<Value>(&out).ok())
        .and_then(|data| {
            if !py_truthy(data.get("url")) {
                return None;
            }
            let mut map = Map::new();
            for key in ["number", "url", "state", "title"] {
                map.insert(key.to_string(), data.get(key).cloned().unwrap_or(Value::Null));
            }
            Some(Value::Object(map))
        });
        if let Ok(mut cache) = pr_cache().lock() {
            cache.insert(key, (Instant::now(), found.clone()));
        }
        found
    }

    pub fn forget_pull_request(root: &Path, branch: &str) {
        if let Ok(mut cache) = pr_cache().lock() {
            cache.remove(&(root.to_string_lossy().into_owned(), branch.to_string()));
        }
    }

    /// `gitflow.main_worktree`.
    pub fn main_worktree(root: &Path) -> PathBuf {
        let listing = try_git(root, &["worktree", "list", "--porcelain"]);
        let first = listing.split('\n').next().unwrap_or_default();
        match first.strip_prefix("worktree ") {
            Some(path) => py_resolve(Path::new(path)),
            None => root.to_path_buf(),
        }
    }

    /// `gitflow.summary`.
    pub fn summary(cwd: &Path, pr: bool) -> Result<Value, ActionError> {
        let root = match git_root(cwd) {
            Ok(root) => root,
            Err(_) => return Ok(json!({"repo": false})),
        };
        let branch = try_git(&root, &["branch", "--show-current"]);
        let files: Vec<String> = status_rows(&root, &filters(&root))?
            .iter()
            .map(|row| row["path"].as_str().unwrap_or("").to_string())
            .collect();
        let remotes: Vec<String> = try_git(&root, &["remote"])
            .lines()
            .map(|line| line.to_string())
            .collect();
        let upstream = try_git(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
        let (mut ahead, mut behind) = (0i64, 0i64);
        if !upstream.is_empty() {
            let counts = try_git(&root, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
            let parts: Vec<&str> = counts.split_whitespace().collect();
            if parts.len() == 2 {
                ahead = parts[0].parse().unwrap_or(0);
                behind = parts[1].parse().unwrap_or(0);
            }
        } else if !branch.is_empty() {
            ahead = try_git(&root, &["rev-list", "--count", "HEAD"]).parse().unwrap_or(0);
        }
        let remote = if !upstream.is_empty() {
            upstream.split('/').next().unwrap_or_default().to_string()
        } else if remotes.iter().any(|name| name == "origin") {
            "origin".to_string()
        } else {
            remotes.first().cloned().unwrap_or_default()
        };
        let base = default_branch(&root, &remote);
        let main = main_worktree(&root);
        let changed: Vec<String> = files.iter().take(20).cloned().collect();
        let web = if remote.is_empty() {
            None
        } else {
            web_url(&try_git(&root, &["remote", "get-url", &remote])).map(Value::String)
        };
        let pr_value = if pr && !remote.is_empty() && !branch.is_empty() && branch != base {
            pull_request(&root, &branch).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let target = if upstream.is_empty() {
            None
        } else {
            push_target(&root, &branch, None)?
        };
        let push_to = match target {
            Some((remote, reference)) => format!("{remote}/{}", ref_branch(&reference)),
            None if !remote.is_empty() && !branch.is_empty() && upstream.is_empty() => {
                format!("{remote}/{branch}")
            }
            None => String::new(),
        };
        let quick = crate::gitflow::quick_action(&json!({
            "repo": true,
            "branch": branch,
            "changes": files.len(),
            "remote": remote,
            "upstream": upstream,
            "ahead": ahead,
            "behind": behind,
            "default": base,
            "pr": pr_value.clone(),
        }));
        let mut quick_value = Map::new();
        quick_value.insert("label".into(), Value::String(quick.label));
        quick_value.insert("action".into(), quick.action.map(Value::String).unwrap_or(Value::Null));
        if let Some(hint) = quick.hint {
            quick_value.insert("hint".into(), Value::String(hint));
        }
        Ok(json!({
            "repo": true,
            "root": root.to_string_lossy(),
            "branch": branch,
            "changes": files.len(),
            "upstream": upstream,
            "changed": changed,
            "ahead": ahead,
            "behind": behind,
            "remote": remote,
            "default": base,
            "web": web.unwrap_or(Value::Null),
            "worktree": main != root,
            "main": main.to_string_lossy(),
            "gh": which("gh"),
            "branches": try_git(&root, &["for-each-ref", "--sort=-committerdate",
                "--format=%(refname:short)", "refs/heads"]).lines().map(|line| line.to_string()).collect::<Vec<_>>(),
            "push_to": push_to,
            "pr": pr_value,
            "quick": Value::Object(quick_value),
        }))
    }

    /// `gitflow.commit_all`.
    pub fn commit_all(root: &Path, message: Option<&Value>) -> Result<String, ActionError> {
        let message = match message.and_then(Value::as_str) {
            Some(text) if !text.trim().is_empty() => text,
            _ => return Err(ActionError::bad("Write a commit message.")),
        };
        git(root, &["add", "--all"], Duration::from_secs(RUN_TIMEOUT_SECS))?;
        git(
            root,
            &["commit", "-m", &head_chars(message, 10_000)],
            Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
        )
    }

    /// `gitflow.remote_name`: a remote the repository has configured, by its exact name: never an option, an empty
    /// or an unknown name.
    pub fn remote_name(raw: &Value, remotes: &[String]) -> Result<String, ActionError> {
        let Some(name) = raw.as_str() else {
            return Err(ActionError::bad("Invalid remote name."));
        };
        let mut chars = name.chars();
        let shape_ok = matches!(chars.next(), Some(first) if first.is_ascii_alphanumeric() || first == '_')
            && name.chars().count() <= 200
            && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
            && !name.contains("..");
        if !shape_ok {
            return Err(ActionError::bad("Invalid remote name."));
        }
        if !remotes.iter().any(|remote| remote == name) {
            return Err(ActionError::bad("Choose a configured remote."));
        }
        Ok(name.to_string())
    }

    fn valid_branch(root: &Path, name: &str) -> bool {
        !name.is_empty() && !name.starts_with('-') && try_git(root, &["check-ref-format", "--branch", name]) == name
    }

    /// `gitflow.push_plan`: where a push of the current branch goes: `(branch, remote, remote branch, set upstream)`.
    pub fn push_plan(root: &Path, upstream: Option<&Value>) -> Result<(String, String, String, bool), ActionError> {
        let branch = try_git(root, &["branch", "--show-current"]);
        if branch.is_empty() {
            return Err(ActionError::bad("Switch to a branch before pushing."));
        }
        if !valid_branch(root, &branch) {
            return Err(ActionError::bad("Invalid branch name."));
        }
        let remotes: Vec<String> = try_git(root, &["remote"])
            .lines()
            .map(|line| line.to_string())
            .collect();
        if remotes.is_empty() {
            return Err(ActionError::bad("Add a remote in the Git panel before pushing."));
        }
        if let Some(raw) = upstream.filter(|value| !value.is_null()) {
            let remote = remote_name(raw, &remotes)?;
            return Ok((branch.clone(), remote, branch, true));
        }
        if !try_git(root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_empty() {
            let Some((remote, reference)) = push_target(root, &branch, None)? else {
                return Err(ActionError {
                    status: 409,
                    message: "Git's configuration does not name one branch this push would update. Push from a \
                              terminal."
                        .to_string(),
                    code: "workbench",
                });
            };
            let remote = remote_name(&Value::String(remote), &remotes)?;
            return Ok((branch, remote, ref_branch(&reference).to_string(), false));
        }
        let default = if remotes.iter().any(|name| name == "origin") {
            "origin".to_string()
        } else {
            remotes[0].clone()
        };
        let remote = remote_name(&Value::String(default), &remotes)?;
        Ok((branch.clone(), remote, branch, true))
    }

    /// `gitflow.push` with no upstream selection and no confirmation target.
    pub fn push(root: &Path) -> Result<String, ActionError> {
        push_with(root, None, None)
    }

    /// `gitflow.push`: push the current branch to the one remote branch [`push_plan`] names, as one explicit refspec
    /// after `--`. `expect` (`"remote/branch"`) must still be the target, or nothing is pushed.
    pub fn push_with(root: &Path, upstream: Option<&Value>, expect: Option<&Value>) -> Result<String, ActionError> {
        let (branch, remote, into, track) = push_plan(root, upstream)?;
        if let Some(expect) = expect.filter(|value| !value.is_null()) {
            let wanted = format!("{remote}/{into}");
            let matches = expect.as_str().map(|text| text == wanted).unwrap_or(false);
            if !matches {
                return Err(ActionError {
                    status: 409,
                    message: format!(
                        "The push target changed to {wanted} after you confirmed. Nothing was pushed; check the \
                         branch and remote, then push again."
                    ),
                    code: "workbench",
                });
            }
        }
        if !valid_branch(root, &into) {
            return Err(ActionError::bad("Invalid remote branch name."));
        }
        // The repository's config does not choose the program run on the other side of a local or SSH remote (a
        // command-line --receive-pack wins over remote.<name>.receivepack; a -c one would not), nor an ext:: transport.
        let mut argv: Vec<String> = GIT_PREFIX.iter().map(|part| (*part).to_string()).collect();
        argv.extend([
            "-c".to_string(),
            "protocol.ext.allow=never".to_string(),
            "push".to_string(),
            "--receive-pack=git-receive-pack".to_string(),
        ]);
        if track {
            argv.push("--set-upstream".to_string());
        }
        argv.extend([
            "--".to_string(),
            remote,
            format!("refs/heads/{branch}:refs/heads/{into}"),
        ]);
        run(root, &argv, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))
    }

    /// `gitflow.create_pr`.
    pub fn create_pr(root: &Path, title: &str, body: &str) -> Result<Value, ActionError> {
        create_pr_with(root, title, body, None)
    }

    /// `gitflow.create_pr` with the confirmation target passed to the push it may make.
    pub fn create_pr_with(root: &Path, title: &str, body: &str, expect: Option<&Value>) -> Result<Value, ActionError> {
        let state = summary(root, false)?;
        let branch = state
            .get("branch")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let default = state
            .get("default")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if branch.is_empty() || branch == default {
            return Err(ActionError::bad(format!(
                "Create a branch for this work first: pull requests go into {}.",
                if default.is_empty() {
                    "the default branch"
                } else {
                    &default
                }
            )));
        }
        let upstream = state
            .get("upstream")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let ahead = state.get("ahead").and_then(Value::as_i64).unwrap_or(0);
        if upstream.is_empty() || ahead > 0 {
            push_with(root, None, expect)?;
        }
        forget_pull_request(root, &branch);
        let gh = state.get("gh").and_then(Value::as_bool).unwrap_or(false);
        if gh {
            let mut args = vec![
                "gh".to_string(),
                "pr".to_string(),
                "create".to_string(),
                "--head".to_string(),
                branch.clone(),
            ];
            if !default.is_empty() {
                args.push("--base".to_string());
                args.push(default.clone());
            }
            if !title.trim().is_empty() {
                args.push("--title".to_string());
                args.push(head_chars(title, 300));
                args.push("--body".to_string());
                args.push(head_chars(body, 20_000));
            } else {
                args.push("--fill".to_string());
            }
            let output = run(root, &args, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?;
            let url = output
                .split_whitespace()
                .rev()
                .find(|word| word.starts_with("https://"))
                .unwrap_or_default()
                .to_string();
            return Ok(json!({"url": url, "output": output, "created": true}));
        }
        let web = state.get("web").and_then(Value::as_str).unwrap_or_default().to_string();
        if web.is_empty() {
            return Err(ActionError::bad(
                "Install the GitHub CLI (gh), or add a GitHub remote, to open a pull request from here.",
            ));
        }
        let base = if default.is_empty() {
            "main".to_string()
        } else {
            default
        };
        Ok(json!({
            "url": format!("{web}/compare/{}...{}?expand=1", quote_component(&base), quote_component(&branch)),
            "created": false,
        }))
    }

    fn quote_component(text: &str) -> String {
        let mut out = String::new();
        for byte in text.as_bytes() {
            let ch = *byte as char;
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
                out.push(ch);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    /// `gitflow.branch_name`: the name as given, or the two refusals.
    pub fn branch_name(raw: Option<&Value>) -> Result<String, ActionError> {
        let Some(text) = raw.and_then(Value::as_str) else {
            return Err(ActionError::bad("Name the branch."));
        };
        let name = text.trim();
        if name.is_empty() {
            return Err(ActionError::bad("Name the branch."));
        }
        if name.starts_with('-') || name.chars().count() > 200 {
            return Err(ActionError::bad("Invalid branch name."));
        }
        Ok(name.to_string())
    }

    /// `gitflow.new_worktree`: a worktree of *project*'s repository on a new *branch*, in
    /// `~/.freehand/worktrees/<repository>/`.
    ///
    /// The order is the source's: resolve the root, validate the name, `check-ref-format`, refuse an existing branch
    /// (409), validate `base` and its commit, then `worktree add -b`. The target name is the branch's slug cut to 60
    /// characters plus six hex digits, so two conversations started on one branch cannot collide.
    pub fn new_worktree(project: &Path, branch: &Value, base: &str) -> Result<PathBuf, ActionError> {
        new_worktree_under(&freehand_session::paths::home(), project, branch, base)
    }

    /// [`new_worktree`](Self::new_worktree) with the home directory injected: `Hub::create` passes its own
    /// `freehand_home` so a test never writes under the machine's `~/.freehand`.
    pub fn new_worktree_under(home: &Path, project: &Path, branch: &Value, base: &str) -> Result<PathBuf, ActionError> {
        let root = git_root(project)?;
        let branch = branch_name(Some(branch))?;
        // A ref name git rejects is the source's 400 (`WorkbenchError` default status), not a 409.
        git(
            &root,
            &["check-ref-format", "--branch", &branch],
            Duration::from_secs(RUN_TIMEOUT_SECS),
        )
        .map_err(|error| ActionError::bad(error.message))?;
        let branches = try_git(&root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
        if branches.lines().any(|name| name == branch) {
            return Err(ActionError::conflict(format!(
                "A branch named {branch} already exists. Choose another name."
            )));
        }
        if !base.is_empty() {
            if base.starts_with('-') {
                return Err(ActionError::bad("Invalid base branch."));
            }
            // `rev-parse --verify --quiet <base>^{commit}`: a missing base is git's own 400.
            let revision = format!("{base}^{{commit}}");
            git(
                &root,
                &["rev-parse", "--verify", "--quiet", &revision],
                Duration::from_secs(RUN_TIMEOUT_SECS),
            )
            .map_err(|error| ActionError::bad(error.message))?;
        }
        let repository = root
            .file_name()
            .map(|name| super::slug(&name.to_string_lossy()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "repository".to_string());
        let parent = home.join("worktrees").join(repository);
        std::fs::create_dir_all(&parent).map_err(ActionError::unexpected)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let short: String = super::slug(&branch).chars().take(60).collect();
        let target = parent.join(format!("{short}-{:06x}", nanos % 0x100_0000));
        let target_text = target.to_string_lossy().into_owned();
        let mut args = vec!["worktree", "add", "-b", &branch, &target_text];
        if !base.is_empty() {
            args.push(base);
        }
        git(&root, &args, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?;
        Ok(freehand_core::paths::resolve(&target))
    }

    /// `workbench.in_related_worktree` (0.1.4, `workbench.py`): whether *path* is inside another **live, registered**
    /// worktree of *cwd*'s repository.
    ///
    /// A reply image may live in a sibling worktree the person is working in. It must not let a link in a reply read
    /// arbitrary files: the path must be under a worktree git lists for this repository (not bare, not prunable), and
    /// that worktree must report the same common git dir.
    pub fn in_related_worktree(cwd: &Path, path: &Path) -> bool {
        fn identity(folder: &Path) -> Option<(PathBuf, PathBuf)> {
            let output = git(
                folder,
                &["rev-parse", "--show-toplevel", "--git-common-dir"],
                Duration::from_secs(2),
            )
            .ok()?;
            let mut lines = output.lines();
            let root = lines.next()?.trim();
            let common = lines.next()?.trim();
            if root.is_empty() || common.is_empty() {
                return None;
            }
            Some((
                freehand_core::paths::resolve(&folder.join(root)),
                freehand_core::paths::resolve(&folder.join(common)),
            ))
        }
        let Some(source) = identity(cwd) else {
            return false;
        };
        let Ok(listing) = git(cwd, &["worktree", "list", "--porcelain", "-z"], Duration::from_secs(2)) else {
            return false;
        };
        if !listing.ends_with("\0\0") {
            return false;
        }
        for block in listing.split("\0\0") {
            let mut fields: Vec<(&str, &str)> = Vec::new();
            for field in block.split('\0') {
                if field.is_empty() {
                    continue;
                }
                match field.split_once(' ') {
                    Some((key, value)) => fields.push((key, value)),
                    None => fields.push((field, "")),
                }
            }
            let raw = fields
                .iter()
                .find(|(key, _)| *key == "worktree")
                .map(|(_, value)| *value)
                .unwrap_or_default();
            if raw.is_empty() || fields.iter().any(|(key, _)| *key == "bare" || *key == "prunable") {
                continue;
            }
            let root = freehand_core::paths::resolve(Path::new(raw));
            if !path.starts_with(&root) || root == source.0 {
                continue;
            }
            if identity(&root) == Some((root.clone(), source.1.clone())) {
                return true;
            }
        }
        false
    }
    /// `gitflow.merge_back`.
    pub fn merge_back(worktree: &Path) -> Result<Value, ActionError> {
        let root = git_root(worktree)?;
        let main = main_worktree(&root);
        if main == root {
            return Err(ActionError::bad("This conversation is not in a linked worktree."));
        }
        let branch = try_git(&root, &["branch", "--show-current"]);
        if branch.is_empty() {
            return Err(ActionError::bad("The worktree is not on a branch."));
        }
        if branch.starts_with('-') {
            return Err(ActionError::bad("Invalid branch name."));
        }
        if !git(
            &root,
            &["status", "--porcelain=v1", "--untracked-files=no"],
            Duration::from_secs(RUN_TIMEOUT_SECS),
        )?
        .trim()
        .is_empty()
        {
            return Err(ActionError {
                status: 409,
                message: "Commit the worktree's changes first: only commits are merged.".to_string(),
                code: "workbench",
            });
        }
        let target = try_git(&main, &["branch", "--show-current"]);
        if target.is_empty() {
            return Err(ActionError {
                status: 409,
                message: "The main folder is not on a branch.".to_string(),
                code: "workbench",
            });
        }
        if target == branch {
            return Err(ActionError {
                status: 409,
                message: "The main folder has this branch checked out already.".to_string(),
                code: "workbench",
            });
        }
        if !git(
            &main,
            &["status", "--porcelain=v1", "--untracked-files=no"],
            Duration::from_secs(RUN_TIMEOUT_SECS),
        )?
        .trim()
        .is_empty()
        {
            return Err(ActionError {
                status: 409,
                message: format!(
                    "The main folder ({}) has uncommitted changes. Commit or stash them, then merge again.",
                    main.display()
                ),
                code: "workbench",
            });
        }
        match git(
            &main,
            &["merge", "--no-ff", "--no-edit", &branch],
            Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
        ) {
            Ok(output) => Ok(json!({
                "output": output,
                "into": target,
                "main": main.to_string_lossy(),
                "branch": branch,
            })),
            Err(error) => {
                let _ = git(&main, &["merge", "--abort"], Duration::from_secs(RUN_TIMEOUT_SECS));
                Err(ActionError {
                    status: 409,
                    message: format!(
                        "The merge into {target} conflicts, so it was undone; nothing changed in {}. Merge in a \
                         terminal to resolve it.\n\n{}",
                        main.display(),
                        error.message
                    ),
                    code: "workbench",
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The Git sub-operations (`workbench.git`). Upstream they hang off the POST `git` action; the engine lives
// here so `get.rs` (and the POST workstream) share one implementation and one set of checks.

pub mod gitops {
    use super::*;

    /// Every operation name, in source order (`docs/06-impl-extras.md` §1.4.1).
    pub const OPERATIONS: &[&str] = &[
        "stage",
        "unstage",
        "discard",
        "commit-all",
        "commit-push",
        "push-auto",
        "create-pr",
        "merge-back",
        "commit",
        "remote-add",
        "remote-remove",
        "branch-delete",
        "fetch",
        "pull",
        "push",
        "switch",
        "branch",
        "merge",
        "worktree-add",
        "worktree-remove",
        "stash",
        "stash-pop",
    ];

    fn require_bool(params: &Params, message: &str) -> Result<(), ActionError> {
        if params.is_true("confirm") {
            Ok(())
        } else {
            Err(ActionError::bad(message))
        }
    }

    fn sanitize(name: &str) -> String {
        name.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                    ch
                } else {
                    '-'
                }
            })
            .collect()
    }

    fn now_ns() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    }

    /// `workbench.Workbench.context`. `cwd` is the conversation's working folder (`context(cwd)` upstream).
    pub fn run<H: GetHost + ?Sized>(host: &H, params: &Params, cwd: &Path) -> Result<Value, ActionError> {
        idle_folder(host, cwd, false)?;
        let root = git_root(cwd)?;
        let operation = params.str("action").unwrap_or_default().to_string();
        let paths: Vec<String> = match params.body.get("paths") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    match item.as_str() {
                        Some(text) => out.push(text.to_string()),
                        None => return Err(ActionError::bad("Invalid paths.")),
                    }
                }
                out
            }
            Some(_) => return Err(ActionError::bad("Invalid paths.")),
        };
        let paths: Vec<String> = paths
            .iter()
            .map(|path| {
                let absolute = inside(&root, path, false)?;
                Ok::<String, ActionError>(relative(&absolute, &root))
            })
            .collect::<Result<_, _>>()?;
        let reference = match params.body.get("branch") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => py_str_value(other),
        };
        let output = match operation.as_str() {
            "stage" | "unstage" | "discard" => {
                if paths.is_empty() {
                    return Err(ActionError::bad("Select at least one file."));
                }
                if operation == "stage" {
                    let mut args: Vec<&str> = vec!["add", "--"];
                    args.extend(paths.iter().map(String::as_str));
                    git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                } else if operation == "unstage" {
                    if git(
                        &root,
                        &["rev-parse", "--verify", "HEAD"],
                        Duration::from_secs(RUN_TIMEOUT_SECS),
                    )
                    .is_ok()
                    {
                        let mut args: Vec<&str> = vec!["restore", "--staged", "--"];
                        args.extend(paths.iter().map(String::as_str));
                        git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                    } else {
                        let mut args: Vec<&str> = vec!["rm", "--cached", "--"];
                        args.extend(paths.iter().map(String::as_str));
                        git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                    }
                } else {
                    require_bool(params, "Confirm discarding these unstaged changes.")?;
                    let mut args: Vec<&str> = vec!["restore", "--worktree", "--"];
                    args.extend(paths.iter().map(String::as_str));
                    git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
                }
            }
            "commit-all" | "commit-push" | "push-auto" | "create-pr" | "merge-back" => {
                if operation != "commit-all" {
                    require_bool(params, "Confirm the push.")?;
                }
                let mut accumulated = String::new();
                if matches!(operation.as_str(), "commit-all" | "commit-push") {
                    accumulated = flow::commit_all(&root, params.body.get("message"))?;
                }
                let expect = params.body.get("expect").filter(|value| !value.is_null());
                if matches!(operation.as_str(), "commit-push" | "push-auto") {
                    accumulated.push_str(&flow::push_with(&root, None, expect)?);
                }
                if operation == "create-pr" {
                    if params
                        .body
                        .get("message")
                        .and_then(Value::as_str)
                        .map(|text| !text.trim().is_empty())
                        .unwrap_or(false)
                    {
                        accumulated = flow::commit_all(&root, params.body.get("message"))?;
                    }
                    let title = params.body.get("title").and_then(Value::as_str).unwrap_or_default();
                    let body = params.body.get("body").and_then(Value::as_str).unwrap_or_default();
                    let mut result = flow::create_pr_with(&root, title, body, expect)?;
                    if let Some(map) = result.as_object_mut() {
                        map.insert("commit".into(), Value::String(accumulated));
                    }
                    return Ok(result);
                }
                if operation == "merge-back" {
                    return flow::merge_back(&root);
                }
                return Ok(json!({"output": accumulated}));
            }
            "commit" => {
                let message = params
                    .body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if message.trim().is_empty() {
                    return Err(ActionError::bad("Write a commit message."));
                }
                git(
                    &root,
                    &["commit", "-m", &head_chars(&message, 10_000)],
                    Duration::from_secs(GIT_WRITE_TIMEOUT_SECS),
                )?
            }
            "remote-add" | "remote-remove" => {
                let name = params.str("name").unwrap_or_default().to_string();
                if !valid_remote_name(&name) {
                    return Err(ActionError::bad("Choose a valid remote name."));
                }
                require_bool(params, "Confirm the remote configuration change.")?;
                if operation == "remote-add" {
                    let url = params.str("url").unwrap_or_default().to_string();
                    if !valid_remote_url(&url) {
                        return Err(ActionError::bad("Use an HTTPS or user@host:repository Git URL."));
                    }
                    if url.starts_with("https://") {
                        endpoint(&Value::String(url.clone()))?;
                    }
                    git(
                        &root,
                        &["remote", "add", &name, &url],
                        Duration::from_secs(RUN_TIMEOUT_SECS),
                    )?
                } else {
                    git(
                        &root,
                        &["remote", "remove", &name],
                        Duration::from_secs(RUN_TIMEOUT_SECS),
                    )?
                }
            }
            "branch-delete" => {
                git(
                    &root,
                    &["check-ref-format", "--branch", &reference],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?;
                if !params.is_true("confirm") || reference.starts_with('-') {
                    return Err(ActionError::bad("Confirm deleting the merged branch."));
                }
                git(
                    &root,
                    &["branch", "--delete", "--", &reference],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?
            }
            "fetch" | "pull" | "push" => {
                require_bool(params, "Confirm the remote operation.")?;
                if operation == "push" {
                    let upstream = params.body.get("upstream").filter(|value| py_truthy(Some(*value)));
                    let expect = params.body.get("expect").filter(|value| !value.is_null());
                    flow::push_with(&root, upstream, expect)?
                } else {
                    let extra: Vec<String> = if operation == "pull" {
                        vec!["--ff-only".into()]
                    } else {
                        Vec::new()
                    };
                    let mut args: Vec<String> = vec![operation.clone()];
                    args.extend(extra);
                    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
                    git(&root, &borrowed, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?
                }
            }
            "switch" | "branch" | "merge" | "worktree-add" => {
                git(
                    &root,
                    &["check-ref-format", "--branch", &reference],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?;
                if reference.starts_with('-') {
                    return Err(ActionError::bad("Invalid branch."));
                }
                if operation == "worktree-add" {
                    let parent = host.home().join("worktrees");
                    std::fs::create_dir_all(&parent).ok();
                    let target = parent.join(format!("{}-{}", truncate_chars(&sanitize(&reference), 60), now_ns()));
                    let target_text = target.to_string_lossy().into_owned();
                    let out = git(
                        &root,
                        &["worktree", "add", "-b", &reference, &target_text],
                        Duration::from_secs(RUN_TIMEOUT_SECS),
                    )?;
                    host.list_project(&target_text);
                    return Ok(json!({"output": out, "path": target_text}));
                }
                let command: Vec<&str> = match operation.as_str() {
                    "switch" => vec!["switch", &reference],
                    "branch" => vec!["switch", "-c", &reference],
                    _ => vec!["merge", "--no-edit", &reference],
                };
                git(&root, &command, Duration::from_secs(GIT_WRITE_TIMEOUT_SECS))?
            }
            "worktree-remove" => {
                let raw = params
                    .str("path")
                    .ok_or_else(|| ActionError::bad("Select a worktree."))?;
                let target = safe_path::SafePath::resolve(Path::new(raw));
                let status = git_status(&root)?;
                let listed = status
                    .get("worktrees")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items.iter().any(|item| {
                            item.get("worktree")
                                .and_then(Value::as_str)
                                .map(|path| safe_path::SafePath::resolve(Path::new(path)) == target)
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false);
                if !listed {
                    return Err(ActionError::bad("Unknown worktree."));
                }
                if target == safe_path::SafePath::resolve(&root) {
                    return Err(ActionError::bad("Cannot remove the current worktree."));
                }
                require_bool(params, "Confirm removing the clean worktree.")?;
                idle_folder(host, target.as_path(), true)?;
                let active = all_records(&host.home(), false).iter().any(|record| {
                    record
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(|cwd| safe_path::SafePath::resolve(Path::new(cwd)) == target)
                        .unwrap_or(false)
                });
                if active {
                    return Err(ActionError {
                        status: 409,
                        message: "Move active conversations to Trash before removing their worktree.".to_string(),
                        code: "workbench",
                    });
                }
                git(
                    &root,
                    &["worktree", "remove", "--", &target.to_string_lossy()],
                    Duration::from_secs(RUN_TIMEOUT_SECS),
                )?
            }
            "stash" | "stash-pop" => {
                let args: Vec<&str> = if operation == "stash" {
                    vec!["stash", "push", "-u"]
                } else {
                    vec!["stash", "pop"]
                };
                git(&root, &args, Duration::from_secs(RUN_TIMEOUT_SECS))?
            }
            _ => return Err(ActionError::bad("Unknown Git operation.")),
        };
        Ok(json!({"output": output}))
    }

    fn relative(path: &Path, root: &Path) -> String {
        path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned()
    }

    fn truncate_chars(text: &str, limit: usize) -> String {
        text.chars().take(limit).collect()
    }

    fn valid_remote_name(name: &str) -> bool {
        let mut chars = name.chars();
        match chars.next() {
            Some(first) if first.is_ascii_alphanumeric() => {}
            _ => return false,
        }
        chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
    }

    fn valid_remote_url(url: &str) -> bool {
        if url.starts_with("https://") {
            return true;
        }
        // `[A-Za-z0-9_.-]+@[A-Za-z0-9_.-]+:[A-Za-z0-9_./-]+`
        let Some((user, rest)) = url.split_once('@') else {
            return false;
        };
        let Some((host, repo)) = rest.split_once(':') else {
            return false;
        };
        !user.is_empty()
            && !host.is_empty()
            && !repo.is_empty()
            && user
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            && host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
            && repo
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
    }

    /// `workbench.idle_folder` (`workbench.Workbench.idle_folder`). Terminals are the host's; conversations are on disk.
    pub fn idle_folder<H: GetHost + ?Sized>(host: &H, cwd: &Path, terminals: bool) -> Result<(), ActionError> {
        let resolved = safe_path::SafePath::resolve(cwd);
        if terminals && host.terminal_in(resolved.as_path()) {
            return Err(ActionError {
                status: 409,
                message: "Close terminals in this working folder before moving or removing it.".to_string(),
                code: "workbench",
            });
        }
        for controller in host.controllers() {
            if safe_path::SafePath::resolve(&controller.cwd) == resolved {
                host.idle(resolved.as_path())?;
            }
        }
        for record in all_records(&host.home(), false) {
            let matches = record
                .get("cwd")
                .and_then(Value::as_str)
                .map(|path| safe_path::SafePath::resolve(Path::new(path)) == resolved)
                .unwrap_or(false);
            if !matches {
                continue;
            }
            let dir = record
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_default();
            if locked_session(&dir) {
                return Err(ActionError {
                    status: 409,
                    message: "A session is working in this folder.".to_string(),
                    code: "workbench",
                });
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// `endpoint()` (`workbench.endpoint`), needed by the Git remote check.

/// A bare-bones `urlsplit` for the endpoint rules: no crate dependency, and the three refusals are the contract.
pub fn endpoint(value: &Value) -> Result<String, ActionError> {
    let Some(text) = value.as_str() else {
        return Err(ActionError::bad("An endpoint must be a URL."));
    };
    let Some((scheme, rest)) = text.split_once("://") else {
        return Err(ActionError::bad("Invalid endpoint URL."));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    if let Some((userinfo, _host)) = authority.rsplit_once('@') {
        let (user, password) = match userinfo.split_once(':') {
            Some((user, password)) => (user, password),
            None => (userinfo, ""),
        };
        if !user.is_empty() || !password.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    if let Some(query) = tail.split_once('?').map(|(_, query)| query) {
        let query = query.split('#').next().unwrap_or("");
        if !query.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    if let Some(fragment) = tail.split_once('#').map(|(_, fragment)| fragment) {
        if !fragment.is_empty() {
            return Err(ActionError::bad(
                "Use an http(s) endpoint without credentials, query parameters or fragments.",
            ));
        }
    }
    let host = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    let host = match host.rfind(']') {
        Some(end) => &host[..=end],
        None => host.split(':').next().unwrap_or(""),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if host.is_empty() {
        return Err(ActionError::bad(
            "Use an http(s) endpoint without credentials, query parameters or fragments.",
        ));
    }
    if scheme != "https" && !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(ActionError::bad(
            "Remote endpoints must use HTTPS. HTTP is allowed only on loopback.",
        ));
    }
    Ok(text.trim_end_matches('/').to_string())
}

// ---------------------------------------------------------------------------------------------------------------
// The connections layer (`connections.py`), shared by the GET and POST actions.

/// `session.CONNECTION_SETTINGS`: the keys a profile carries, in upstream's order.
pub(crate) const CONNECTION_SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "reasoning_effort",
    "model",
    "api_base",
    "auth",
    "api_key_env",
    "request_extra",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
    "compaction",
];

/// `providers.get(name)`: the default address and key variable of a known provider (`connections.identity` needs
/// them). An unknown name gets the Responses defaults, which is what upstream's `providers.get` raises past — the
/// callers below only use it for a provider they have already accepted.
pub(crate) fn provider_defaults(name: &str) -> (&'static str, &'static str) {
    match name {
        "anthropic" => ("https://api.anthropic.com", "ANTHROPIC_API_KEY"),
        "openai-chat" => ("", "OPENAI_API_KEY"),
        "copilot" => ("https://api.githubcopilot.com", "COPILOT_GITHUB_TOKEN"),
        _ => ("https://api.openai.com/v1", "OPENAI_API_KEY"),
    }
}

/// `connections.config_of`: the connection-shaped keys as they stand.
pub(crate) fn config_of(settings: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in CONNECTION_SETTINGS {
        if let Some(value) = settings.get(*key) {
            out.insert((*key).to_string(), value.clone());
        }
    }
    out
}

/// `connections.identity`: the five fields that say which connection a config names.
pub(crate) fn identity(config: &Map<String, Value>) -> (String, String, String, String, Value) {
    let name = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses")
        .to_string();
    let (default_base, default_env) = provider_defaults(&name);
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_base)
        .trim_end_matches('/')
        .to_string();
    let mut mode = config
        .get("auth")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("auto")
        .to_string();
    if mode == "auto" && (name != "openai-responses" || base != default_base.trim_end_matches('/')) {
        mode = "api_key".to_string();
    }
    let env = config
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(default_env)
        .to_string();
    (
        name,
        base,
        env,
        mode,
        config.get("gateway").cloned().unwrap_or(Value::Null),
    )
}

/// `connections.label`: the service's own label where its address and key match a preset of
/// `session.SERVICES`, else "Current connection". The address is matched through `service_of`, so a region or resource
/// the preset leaves open does not stop it being that service.
pub(crate) fn label(config: &Map<String, Value>) -> String {
    if py_truthy(config.get("gateway")) {
        return "Gateway".to_string();
    }
    if config.get("provider").and_then(Value::as_str) == Some("copilot") {
        return "GitHub Copilot".to_string();
    }
    let mine = identity(config);
    let Some(found) = freehand_session::presets::service_of(&mine.0, &mine.1) else {
        return "Current connection".to_string();
    };
    let Some(preset) = freehand_session::presets::service(found) else {
        return "Current connection".to_string();
    };
    // `identity(session.SERVICES[found])[2]`: the preset's own variable, or the provider's when it stores none
    // (the two Google-signed presets).
    let preset_env = preset
        .api_key_env
        .unwrap_or_else(|| freehand_session::presets::provider_api_key_env(preset.provider));
    if mine.2 == preset_env {
        return preset.label.to_string();
    }
    "Current connection".to_string()
}

/// `re.sub(r"[^A-Za-z0-9_.-]", "-", text)`: every character outside the POSIX-safe set becomes a dash.
fn slug(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}
