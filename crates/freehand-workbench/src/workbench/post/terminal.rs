use super::*;
use crate::workbench::which_path;

// ---------------------------------------------------------------------------------------------------------------
// P12 `terminal` (`workbench.save_scripts`).

// H-1（2026-12-24）：终端动作的门统一放在 workbench 动作层（覆盖 `/api/workbench/terminal` 与
// `/api/workbench/%74erminal` 等所有路由形态），而不只在路由层。

pub(crate) fn approval_for<H: PostHost + ?Sized>(host: &H) -> Result<(bool, String, Vec<String>), ActionError> {
    let path = host.home().join("extras.json");
    let text = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((false, "deny".to_string(), Vec::new()))
        }
        Err(error) => {
            return Err(ActionError {
                status: 409,
                message: format!("extras.json cannot be read ({error})"),
                code: "workbench",
            })
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| ActionError {
        status: 409,
        message: format!("extras.json is not valid JSON ({error})"),
        code: "workbench",
    })?;
    let approval = value.get("approval");
    let enabled = approval
        .and_then(|item| item.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mode = approval
        .and_then(|item| item.get("mode"))
        .and_then(Value::as_str)
        .unwrap_or("deny")
        .to_string();
    if enabled && !matches!(mode.as_str(), "deny" | "ask" | "yolo" | "off") {
        return Err(ActionError {
            status: 409,
            message: format!(
                "extras.json has an unknown approval.mode `{mode}`; refusing to run commands without a known gate mode"
            ),
            code: "workbench",
        });
    }
    let extra_patterns = approval
        .and_then(|item| item.get("extra_patterns"))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    Ok((enabled, mode, extra_patterns))
}

pub(crate) fn gate_refusal<H: PostHost + ?Sized>(host: &H, command: &str) -> Result<Option<String>, ActionError> {
    let (enabled, mode, extra_patterns) = approval_for(host)?;
    let yolo = std::env::var("FREEHAND_EXTRAS_YOLO")
        .map(|value| value == "1")
        .unwrap_or(false);
    Ok(freehand_core::gate::refusal_without_confirm(
        enabled,
        &mode,
        &extra_patterns,
        command,
        yolo,
    ))
}

pub(crate) fn terminal_pending() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static PENDING: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        std::sync::OnceLock::new();
    PENDING.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(crate) fn fold_terminal_input(pending: &str, text: &str) -> (String, Vec<String>) {
    let mut current: Vec<char> = pending.chars().collect();
    let mut done = Vec::new();
    for ch in text.chars() {
        match ch {
            '\r' | '\n' => {
                done.push(current.iter().collect::<String>());
                current.clear();
            }
            '\u{7f}' | '\u{8}' => {
                current.pop();
            }
            '\u{3}' | '\u{15}' => current.clear(),
            ch if ch.is_control() => current.clear(),
            ch => current.push(ch),
        }
    }
    (current.into_iter().collect(), done)
}

pub(crate) fn check_terminal_input<H: PostHost + ?Sized>(host: &H, id: &str, text: &str) -> Result<(), ActionError> {
    let mut pending = terminal_pending().lock().unwrap_or_else(|error| error.into_inner());
    let previous = pending.remove(id).unwrap_or_default();
    let (rest, lines) = fold_terminal_input(&previous, text);
    let mut refusal = None;
    for line in &lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reason) = gate_refusal(host, line)? {
            refusal = Some(reason);
            break;
        }
    }
    if refusal.is_none() && !rest.is_empty() {
        pending.insert(id.to_string(), rest);
    }
    if let Some(reason) = refusal {
        return Err(ActionError {
            status: 403,
            message: format!("The approval gate refused this command ({reason}); it was not sent to the terminal."),
            code: "workbench",
        });
    }
    Ok(())
}

pub(crate) fn terminal<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let operation = params.body.get("action").and_then(Value::as_str).unwrap_or_default();
    if operation == "start" {
        if host.terminal_count() >= 12 {
            return Err(ActionError::conflict(
                "Close a terminal before opening another (maximum 12).",
            ));
        }
        let command = match params.body.get("command") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if text.chars().count() <= 4000 => Some(text.as_str()),
            _ => return Err(py_bad("A script is one command line of up to 4000 characters.")),
        };
        if let Some(cmd) = command {
            if let Some(reason) = gate_refusal(host, cmd)? {
                return Err(ActionError {
                    status: 403,
                    message: format!("The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."),
                    code: "workbench",
                });
            }
        }
        let name = match params.body.get("name") {
            Some(Value::String(text)) => text.chars().take(60).collect::<String>(),
            _ => String::new(),
        };
        let owner = ctx
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let started = host.terminal_start(&ctx.cwd, &owner, command, &name);
        if started.is_null() {
            // `Terminal(cwd, owner)` raising (`terminals.Terminal`) is a `ValueError` the server turns into a 400
            // with the workbench envelope (`server.Handler.get`).
            return Err(ActionError {
                status: 400,
                message: "The terminal could not be started.".to_string(),
                code: "workbench",
            });
        }
        return Ok(started);
    }
    let id = params.body.get("id").map(py_str_value).unwrap_or_default();
    let owner = ctx
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if operation == "input" {
        if let Some(text) = params.body.get("text").and_then(Value::as_str) {
            check_terminal_input(host, &id, text)?;
        }
    }
    if host.terminal_owner(&id).as_deref() != Some(owner.as_str()) {
        return Err(ActionError::not_found("No such terminal in this session."));
    }
    match operation {
        "input" => {
            let Some(text) = params.body.get("text").and_then(Value::as_str) else {
                return Err(py_bad("Terminal input must be text."));
            };
            host.terminal_input(&id, text);
        }
        "resize" => {
            let rows = int_or(params.body.get("rows"), 30)?;
            let cols = int_or(params.body.get("cols"), 100)?;
            // `terminals.Terminal.resize` clamps a real size; a non-positive one is a page that has not laid out yet and is
            // refused here instead of becoming a 2x10 terminal.
            if rows <= 0 || cols <= 0 {
                return Err(py_bad("Invalid terminal size."));
            }
            host.terminal_resize(&id, rows, cols);
        }
        "close" => host.terminal_close(&id),
        _ => return Err(py_bad("Unknown terminal operation.")),
    }
    Ok(json!({"ok": true}))
}

/// Python `int(data.get(key, default))`. A missing or null value takes the default; a string is parsed.
pub(crate) fn int_or(value: Option<&Value>, default: i64) -> Result<i64, ActionError> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(i64::from(*flag)),
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value.trunc() as i64))
            .ok_or_else(|| py_bad("Invalid number.")),
        Some(Value::String(text)) => text.trim().parse().map_err(|_| py_bad("Invalid number.")),
        Some(_) => Err(py_bad("Invalid number.")),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// P13 `open-folder` (`workbench.Workbench._post`).

pub(crate) fn open_folder<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    // The host owns the platform opener: Windows needs `ShellExecuteW` (there is no `xdg-open`), and the opener must
    // not be awaited (see `PostHost::shell_open`).
    host.shell_open(&ctx.cwd)?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P14 `editor` (`workbench.Workbench._post`).

/// `workbench.windows_editor_command`: how to start an editor's command on Windows, where it is a `.cmd` file
/// (`code.cmd`) that `cmd.exe` runs.
///
/// `cmd.exe` reads `& | < > ^` in an unquoted argument as its own syntax, so the path is always quoted; a quote
/// cannot occur in a Windows file name, and `%` (which is expanded even inside quotes) is refused.
pub fn windows_editor_command(editor: &str, path: &Path, line: Option<i64>) -> Result<Vec<String>, ActionError> {
    let program = which_path(editor).ok_or_else(|| ActionError {
        status: 409,
        message: format!("The {editor} command was not found. Add it to PATH and restart Freehand."),
        code: "workbench",
    })?;
    windows_editor_argv(&program.to_string_lossy(), editor, path, line)
}

/// [`windows_editor_command`] once the program has been found: the arguments, without the PATH lookup.
///
/// Split out so the two refusals and the `--goto` rule can be pinned without a machine that has the editor
/// installed.
pub fn windows_editor_argv(
    program: &str,
    editor: &str,
    path: &Path,
    line: Option<i64>,
) -> Result<Vec<String>, ActionError> {
    let goto = line.is_some() && editor != "zed";
    let target = match line {
        Some(line) if goto => format!("{}:{}", path.to_string_lossy(), line.max(1)),
        _ => path.to_string_lossy().into_owned(),
    };
    let lower = program.to_ascii_lowercase();
    if !lower.ends_with(".cmd") && !lower.ends_with(".bat") {
        return Ok(if goto {
            vec![program.to_string(), "--goto".to_string(), target]
        } else {
            vec![program.to_string(), target]
        });
    }
    // A `.cmd` goes through `cmd.exe`: the command runner quotes each argument as it writes the command line, and
    // the two refusals below are what it cannot make safe.
    let shown = path.to_string_lossy();
    if shown.contains('%') || shown.contains('"') {
        return Err(ActionError {
            status: 415,
            message: "This name cannot be passed to the editor on Windows. Use Copy path instead.".to_string(),
            code: "workbench",
        });
    }
    Ok(if goto {
        vec![program.to_string(), "--goto".to_string(), target]
    } else {
        vec![program.to_string(), target]
    })
}

pub(crate) fn editor<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let chosen = match params.body.get("editor") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => String::new(),
        },
        _ => "code".to_string(),
    };
    if !matches!(chosen.as_str(), "code" | "cursor" | "windsurf" | "zed") {
        return Err(py_bad("Choose a supported editor."));
    }
    let raw = match params.body.get("path") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => return Err(py_bad("Invalid path.")),
        },
        _ => ".".to_string(),
    };
    let target = inside(&ctx.cwd, &raw, true)?;
    let line = match params.body.get("line") {
        None | Some(Value::Null) => 1,
        Some(value) if !py_truthy(Some(value)) => 1,
        Some(value) => int_or(Some(value), 1)?,
    };
    let target_text = target.to_string_lossy().into_owned();
    let argv = if cfg!(windows) {
        // `workbench.Workbench._post` (0.2.0): on Windows the editor is a `.cmd` that `cmd.exe` runs, which needs
        // the path quoted and cannot take `%`. `line` is given only for a file, as upstream does.
        windows_editor_command(&chosen, &target, target.is_file().then_some(line))?
    } else if target.is_file() && chosen != "zed" {
        vec![chosen, "--goto".to_string(), format!("{target_text}:{}", line.max(1))]
    } else {
        vec![chosen, target_text]
    };
    host.run_command(&ctx.cwd, &argv, Duration::from_secs(RUN_TIMEOUT_SECS))?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P15 `save-as`, P16 `promote` (`workbench.Workbench._post`).

pub(crate) fn save_as<H: PostHost + ?Sized>(host: &H, params: &Params, promote: bool) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    let cwd = &ctx.cwd;
    gitops::idle_folder(host, cwd, false)?;
    let raw_source = match params.body.get("path") {
        Some(value) if py_truthy(Some(value)) => match value.as_str() {
            Some(text) => text.to_string(),
            None => return Err(py_bad("Invalid path.")),
        },
        _ => ".".to_string(),
    };
    let source = inside(cwd, &raw_source, true)?;
    // `save-as` and `promote` are given the path a folder picker returned. Upstream is POSIX-only, where that is
    // `/…` or `~…`; on Windows the picker returns `C:\\…` (or a UNC path), which `Path::is_absolute` recognises — the
    // two checks together keep the source's rule without rejecting every Windows destination.
    let raw_target = match params.body.get("destination") {
        Some(Value::String(text))
            if text.starts_with('/') || text.starts_with('~') || Path::new(text).is_absolute() =>
        {
            text
        }
        _ => return Err(py_bad("Choose an absolute destination path.")),
    };
    let target = SafePath::resolve(Path::new(&expand_user(raw_target)));
    if target.as_path().exists() {
        return Err(ActionError::conflict(
            "The destination already exists. Choose a new name; nothing was overwritten.",
        ));
    }
    let parent_ok = target.parent().map(|parent| parent.as_path().is_dir()).unwrap_or(false);
    if !parent_ok {
        return Err(py_bad("The destination's parent folder does not exist."));
    }
    if target.below(&SafePath::resolve(&source)) {
        return Err(py_bad("Choose a destination outside the source."));
    }
    if promote {
        if ctx.project.is_some() {
            return Err(py_bad("Only No project workspaces can be moved here."));
        }
        if SafePath::resolve(&source) != SafePath::resolve(cwd) {
            return Err(py_bad("Move the whole workspace, not a subdirectory."));
        }
    }
    if promote && py_truthy(params.body.get("move")) {
        gitops::idle_folder(host, cwd, true)?;
        if !params.is_true("confirm") {
            return Err(py_bad("Confirm moving the files; the old conversation stays in place."));
        }
        if records_for(&host.home(), cwd).len() != 1 {
            return Err(ActionError::conflict(
                "This workspace is shared with another conversation or Trash entry. Copy it instead, so the other \
                 conversation keeps its files.",
            ));
        }
        if cwd.join(".git").is_file() {
            return Err(py_bad("This is a linked worktree. Manage its location in Git instead."));
        }
        move_path(cwd, target.as_path())?;
        std::fs::create_dir_all(cwd).map_err(unexpected_io)?;
        host.list_project(&target.to_string_lossy());
        return Ok(json!({
            "path": target.to_string_lossy(),
            "needs_trust": true,
            "original_kept": false,
        }));
    }
    if source.is_dir() {
        copy_tree(&source, target.as_path(), true)?;
    } else {
        std::fs::copy(&source, target.as_path()).map_err(unexpected_io)?;
    }
    if promote {
        host.list_project(&target.to_string_lossy());
        return Ok(json!({
            "path": target.to_string_lossy(),
            "needs_trust": true,
            "original_kept": true,
        }));
    }
    Ok(json!({"path": target.to_string_lossy()}))
}

/// `shutil.copytree(..., symlinks=True, ignore=ignore_patterns(".git"))`, with `copy2` for the leaves.
pub(crate) fn copy_tree(source: &Path, target: &Path, ignore_git: bool) -> Result<(), ActionError> {
    std::fs::create_dir_all(target).map_err(unexpected_io)?;
    let entries = std::fs::read_dir(source).map_err(unexpected_io)?;
    for entry in entries {
        let entry = entry.map_err(unexpected_io)?;
        let name = entry.file_name();
        if ignore_git && name == std::ffi::OsStr::new(".git") {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        let kind = entry.file_type().map_err(unexpected_io)?;
        if kind.is_symlink() {
            if link_path(&from, &to).is_err() {
                // Creating a link can need a privilege Windows does not grant; a file target is copied as bytes.
                // A directory symlink is refused rather than followed: a link cycle would recurse forever (X E5).
                if from.is_dir() {
                    return Err(ActionError {
                        status: 409,
                        message: "Cannot copy a folder that contains a directory symbolic link here.".to_string(),
                        code: "workbench",
                    });
                }
                std::fs::copy(&from, &to).map_err(unexpected_io)?;
            }
        } else if kind.is_dir() {
            copy_tree(&from, &to, ignore_git)?;
        } else {
            std::fs::copy(&from, &to).map_err(unexpected_io)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn link_path(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
}

#[cfg(windows)]
pub(crate) fn link_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let original = std::fs::read_link(from)?;
    if from.is_dir() {
        std::os::windows::fs::symlink_dir(original, to)
    } else {
        std::os::windows::fs::symlink_file(original, to)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// P17 `git` (`workbench.git`): all twenty-two sub-operations live in `gitops`.

pub(crate) fn git<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let ctx = context(host, params)?;
    gitops::run(host, params, &ctx.cwd)
}
