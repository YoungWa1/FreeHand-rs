use super::*;

// ---------------------------------------------------------------------------------------------------------------
// `context()` / `place()` (`workbench.Workbench.context`), repeated here because `get.rs` keeps its copies private.

pub(crate) fn context<H: GetHost + ?Sized>(host: &H, params: &Params) -> Result<SessionCtx, ActionError> {
    let Some(sid) = params
        .body
        .get("session")
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
    else {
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

pub(crate) fn place<H: GetHost + ?Sized>(
    host: &H,
    params: &Params,
) -> Result<(Option<SessionCtx>, PathBuf, Option<String>), ActionError> {
    if let Some(sid) = params
        .body
        .get("session")
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
    {
        let ctx = host
            .context(sid)
            .ok_or_else(|| ActionError::api(404, "No such session."))?;
        if !ctx.cwd.is_dir() {
            return Err(ActionError {
                status: 409,
                message: "The working folder is missing. Restore it or start a conversation in another folder."
                    .to_string(),
                code: "workbench",
            });
        }
        return Ok((Some(ctx.clone()), ctx.cwd.clone(), ctx.project.clone()));
    }
    let Some(raw) = params
        .body
        .get("folder")
        .and_then(Value::as_str)
        .filter(|folder| !folder.is_empty())
    else {
        return Err(ActionError {
            status: 409,
            message: "Choose a project first.".to_string(),
            code: "workbench",
        });
    };
    let folder = SafePath::resolve(Path::new(&expand_user(raw)));
    let listed = host.projects();
    if !listed.iter().any(|path| SafePath::resolve(path) == folder) || !folder.as_path().is_dir() {
        return Err(ActionError::not_found("That folder is not a project of the sidebar."));
    }
    let project = folder.as_path().to_string_lossy().into_owned();
    Ok((None, folder.into_path_buf(), Some(project)))
}

/// `Path.expanduser()` for the destination rule (`workbench.Workbench.place`): only a leading `~` is home.
pub(crate) fn expand_user(raw: &str) -> String {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = home {
            let rest = raw.trim_start_matches('~').trim_start_matches(['/', '\\']);
            return PathBuf::from(home).join(rest).to_string_lossy().into_owned();
        }
    }
    raw.to_string()
}

pub(crate) fn py_bad(message: impl Into<String>) -> ActionError {
    ActionError::bad(message)
}

pub(crate) fn unexpected_io(error: std::io::Error) -> ActionError {
    ActionError::unexpected(error)
}

// ---------------------------------------------------------------------------------------------------------------
// P3 `state` (`workbench.Workbench.get`).

pub(crate) fn state<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    ui_state_patch(
        &host.home(),
        params.body.get("changes"),
        params.body.get("client"),
        params.body.get("seq"),
    )?;
    // `workbench.Workbench._post` (0.2.0): the follow-up events (`returned`) the page saved with this state are
    // forgotten now that the save went through. A failed save must leave them available on the next open, which is
    // why this runs only after the patch returned.
    if let Some(Value::Object(receipts)) = params.body.get("returns") {
        for (return_id, sid) in receipts {
            if let Some(sid) = sid.as_str() {
                host.forget_pending_return(sid, return_id);
            }
        }
    }
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------------------------------------------
// P4 `restore`, P5 `cleanup`, P6 `purge` (`workbench.Workbench.get`).

pub(crate) fn valid_entry(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

pub(crate) fn body_string_or_empty(params: &Params, key: &str) -> Result<String, ActionError> {
    match params.body.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(py_bad("Invalid path.")),
    }
}

pub(crate) fn restore<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("id") {
        Some(Value::String(text)) if valid_entry(text) => text.clone(),
        _ => return Err(py_bad("Invalid trash entry.")),
    };
    let home = host.home();
    let source = inside(&home.join("trash"), &name, true)?;
    if !source.is_dir() || !source.join("session.json").is_file() {
        return Err(py_bad("Not a session."));
    }
    let target = home.join("sessions").join(&name);
    if target.exists() {
        return Err(ActionError::conflict(
            "A session already has this name; nothing was overwritten.",
        ));
    }
    std::fs::create_dir_all(home.join("sessions")).map_err(unexpected_io)?;
    move_path(&source, &target)?;
    Ok(json!({"id": name}))
}

pub(crate) fn cleanup<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let home = host.home();
    let root = home.join("workspaces");
    let raw = body_string_or_empty(params, "id")?;
    let path = inside(&root, &raw, true)?;
    if SafePath::resolve(&path).parent() != Some(SafePath::resolve(&root)) || !path.is_dir() {
        return Err(py_bad("Select a workspace."));
    }
    let confirmed = matches!(params.body.get("confirm"), Some(Value::String(text)) if *text == path_name(&path));
    if !confirmed {
        return Err(py_bad("Type the workspace ID to confirm removal."));
    }
    let references = records_for(&home, &path);
    if !references.is_empty() {
        return Err(ActionError::conflict(
            "This workspace is still owned by sessions (including Trash). Restore or remove them first.",
        ));
    }
    gitops::idle_folder(host, &path, true)?;
    // By its own name under the folder, not the resolved path: a link there is removed, never followed.
    let target = root.join(path_name(&path));
    freehand_core::safepath::remove(&root, &target).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

pub(crate) fn purge<H: PostHost + ?Sized>(host: &H, params: &Params) -> Result<Value, ActionError> {
    let name = match params.body.get("id") {
        Some(Value::String(text)) if valid_entry(text) => text.clone(),
        _ => return Err(py_bad("Invalid trash entry.")),
    };
    let confirmed = matches!(params.body.get("confirm"), Some(Value::String(text)) if *text == name);
    if !confirmed {
        return Err(py_bad("Type the session ID to permanently delete it."));
    }
    let trash = host.home().join("trash");
    let path = inside(&trash, &name, true)?;
    if !path.join("session.json").is_file() {
        return Err(py_bad("Not a session."));
    }
    let entry = trash.join(&name);
    if std::fs::symlink_metadata(&entry)
        .map(|meta| freehand_core::safepath::is_link(&meta))
        .unwrap_or(false)
    {
        return Err(py_bad("Not a session."));
    }
    freehand_core::safepath::remove(&trash, &entry).map_err(unexpected_io)?;
    Ok(json!({"ok": true}))
}

pub(crate) fn path_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn records_for(home: &Path, folder: &Path) -> Vec<Value> {
    let wanted = SafePath::resolve(folder);
    let mut found = all_records(home, false);
    found.extend(all_records(home, true));
    found
        .into_iter()
        .filter(|record| {
            record
                .get("cwd")
                .and_then(Value::as_str)
                .map(|cwd| SafePath::resolve(Path::new(cwd)) == wanted)
                .unwrap_or(false)
        })
        .collect()
}

/// `shutil.move` for a directory on the same volume: rename, falling back to copy-and-remove across volumes.
pub(crate) fn move_path(source: &Path, target: &Path) -> Result<(), ActionError> {
    match std::fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(source, target, false)?;
            match std::fs::remove_dir_all(source) {
                Ok(()) => Ok(()),
                Err(error) => {
                    // Roll the copy back so a retry is not refused with "destination exists" (X E9).
                    let _ = std::fs::remove_dir_all(target);
                    Err(unexpected_io(error))
                }
            }
        }
    }
}
