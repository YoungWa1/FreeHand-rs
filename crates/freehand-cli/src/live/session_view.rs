use freehand_core::keys as k;

use super::*;

impl SessionView for LiveSession {
    fn language(&self) -> Language {
        // Upstream's terminal messages are not translated (`web/i18n.js` covers the page only).
        Language::En
    }

    fn width(&self) -> usize {
        self.width.load(Ordering::Relaxed).max(1)
    }

    /// `tui._modal`: `inputs.FileIndex(self.cwd)` — the folder this session works in.
    fn files_root(&self) -> Option<PathBuf> {
        Some(self.shared().cwd.clone())
    }

    /// `int(cfg.get(k::IMAGE_MAX_BYTES) or 4_000_000)` through `attachments.budget` (`ui.Interactive.loop`).
    fn image_max_bytes(&self) -> usize {
        let cfg = self.shared().cfg.clone();
        freehand_core::attachments::budget(&Value::Object(cfg))
    }

    fn model(&self) -> String {
        self.shared().model.clone()
    }

    fn set_model(&mut self, name: &str) {
        let trigger = {
            let mut shared = self.shared();
            shared.model = name.to_string();
            shared.cfg.insert("model".into(), Value::String(name.to_string()));
            shared.status_cmd.clone()
        };
        self.persist_cfg();
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
    }

    fn models(&self) -> Vec<String> {
        // `ui.Interactive.models`: the connection's saved list first, then a live listing; the bundled catalogue is only
        // the fallback when the service cannot answer.
        let dir = self.shared().dir.clone();
        let cfg = self.shared().cfg.clone();
        if let Some(saved) = saved_models(&cfg) {
            return saved;
        }
        let store = crate::auth::Store::new();
        let provider = cfg
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(freehand_providers::RESPONSES);
        let base = cfg
            .get("api_base")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| {
                freehand_providers::provider::Provider::get(Some(provider))
                    .map(|kind| kind.api_base())
                    .unwrap_or("")
            });
        let env = freehand_providers::send::key_env(
            &Value::Object(cfg.clone()),
            freehand_providers::provider::Provider::get(Some(provider))
                .unwrap_or(freehand_providers::provider::Provider::Responses),
        )
        .unwrap_or_default();
        let token = if plan_signs(&cfg) {
            store.access_token(false).ok()
        } else {
            crate::auth::request_key(
                &store,
                freehand_providers::provider::Provider::get(Some(provider))
                    .unwrap_or(freehand_providers::provider::Provider::Responses),
                if env.is_empty() { None } else { Some(&env) },
            )
            .ok()
            .flatten()
        };
        if let Some(token) = token {
            if let Ok(found) = crate::auth::list_models(&token, base, provider) {
                let slugs: Vec<String> = found.into_iter().map(|entry| entry.slug).collect();
                if !slugs.is_empty() {
                    return slugs;
                }
            }
        }
        let settings = read_settings();
        let _ = dir;
        freehand_workbench::catalog::ensure_slugs(&paths::home(), &settings)
    }

    /// `Agent.switch_api` through `/model` (`ui.Deferred.changed`): a gateway route that names another API converts the
    /// transcript before the model name is saved. The API's display name comes back when it changed.
    fn switch_api(&mut self, name: &str) -> Result<Option<String>, String> {
        let shared = self.shared();
        let current = string_field(&shared.cfg, "provider");
        let gateway = shared
            .cfg
            .get("gateway")
            .and_then(Value::as_object)
            .filter(|gw| gw.get("api_base").and_then(Value::as_str).is_some());
        let route = gateway
            .map(|gateway| crate::headless::gateway_route(name, gateway))
            .unwrap_or_default();
        let target = route
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(&current)
            .to_string();
        if target == current {
            return Ok(None);
        }
        let mut cfg = Value::Object(shared.cfg.clone());
        let format = freehand_agent::agent::switch_api_in_dir(&shared.dir, &mut cfg, name, &target, route)?;
        let mut shared = self.shared();
        if let Some(map) = cfg.as_object() {
            shared.cfg = map.clone();
        }
        shared.provider = target;
        shared.model = name.to_string();
        let trigger = shared.status_cmd.clone();
        drop(shared);
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
        Ok(format)
    }

    fn has_items(&self) -> bool {
        let dir = self.shared().dir.clone();
        transcript_items(&dir).is_some_and(|items| !items.is_empty())
    }

    /// `adopt_credentials` (`ui.Interactive.adopt_credentials`): after a sign-in, a session that has said nothing and was made for
    /// another provider gives way to one for the provider new sessions now use, in the same folder.
    fn adopt_credentials(&mut self) -> Option<String> {
        if !self.credentials_problem() {
            return None;
        }
        if self.has_items() {
            return None;
        }
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let cfg = crate::headless::new_config(&cwd, true, &Map::new(), &settings, trusted);
        if freehand_agent::send_client::credentials_problem(&cfg, &crate::auth::Store::new().path()).is_some() {
            return None;
        }
        let root = paths::sessions_dir();
        let created = store::create(&root, &cwd, "").ok()?;
        let dir = created.dir.clone();
        let provider = string_field(&cfg, "provider");
        crate::headless::write_session_files(&dir, &provider, &cfg, true);
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        Some(format!(
            "This session now uses {} ({}).",
            string_field(&cfg, "model"),
            provider
        ))
    }

    /// `ui.Interactive.messages`: the person's messages, newest last, each with the files its turn changed and whether the
    /// transcript can still be cut before it. `messages.json` lines up with the newest messages.
    fn rewind_points(&self) -> Vec<RewindPoint> {
        let dir = self.shared().dir.clone();
        let users = user_timeline(&dir);
        let records = message_records(&dir);
        let offset = users.len() as i64 - records.len() as i64;
        let items = transcript_items(&dir).unwrap_or_default();
        let store = self.snapshots().ok();
        let firsts: Vec<String> = users
            .iter()
            .map(|entry| entry.0.trim().lines().next().unwrap_or("").to_string())
            .collect();
        let mut out = Vec::new();
        for (index, user) in users.iter().enumerate() {
            let at = index as i64 - offset;
            let record = if at >= 0 { records.get(at as usize) } else { None };
            let nth = firsts[..index].iter().filter(|first| **first == firsts[index]).count();
            let cut = freehand_control::control::cut_point(&items, record, &user.0, nth);
            let files = record
                .and_then(|record| record.get("commit"))
                .and_then(Value::as_str)
                .and_then(|commit| {
                    store.as_ref().and_then(|store| {
                        freehand_workbench::snapshots::changes(store, Some(commit), None)
                            .ok()
                            .and_then(|report| report.get("files").and_then(Value::as_array).map(Vec::len))
                    })
                })
                .unwrap_or(0);
            out.push(RewindPoint {
                first: user.0.clone(),
                when: ago(user.1),
                files,
                can_talk: cut.is_some(),
            });
        }
        out
    }

    fn rewind_apply(
        &mut self,
        index: usize,
        code: bool,
        talk: bool,
        force: bool,
    ) -> Result<(String, Vec<String>), String> {
        let dir = self.shared().dir.clone();
        let users = user_timeline(&dir);
        if index >= users.len() {
            return Err("There is no such message to go back to.".to_string());
        }
        let records = message_records(&dir);
        let offset = users.len() as i64 - records.len() as i64;
        let at = index as i64 - offset;
        let record = if at >= 0 {
            records.get(at as usize).cloned()
        } else {
            None
        };
        let text = users[index].0.clone();
        let commit = record
            .as_ref()
            .and_then(|record| record.get("commit"))
            .and_then(Value::as_str)
            .filter(|commit| !commit.is_empty())
            .map(str::to_string);
        let mut files: Vec<freehand_workbench::snapshots::Change> = Vec::new();
        if code {
            let Some(commit) = commit.as_deref() else {
                return Err("There is no checkpoint to put these files back to.".to_string());
            };
            let store = self.snapshots()?;
            match freehand_workbench::snapshots::restore_to(&store, commit, false, force) {
                Ok(changes) => files = changes,
                Err(freehand_workbench::ExtrasError::Conflict(_)) => return Err("conflict".to_string()),
                Err(error) => return Err(error.to_string()),
            }
        }
        if talk {
            let mut items = transcript_items(&dir).unwrap_or_default();
            let firsts: Vec<String> = users
                .iter()
                .map(|entry| entry.0.trim().lines().next().unwrap_or("").to_string())
                .collect();
            let nth = firsts[..index].iter().filter(|first| **first == firsts[index]).count();
            let Some(cut) = freehand_control::control::cut_point(&items, record.as_ref(), &text, nth) else {
                return Err(
                    "A context edit took this message out of the transcript; only the files can go back.".to_string(),
                );
            };
            items.truncate(cut);
            if !code && !files.is_empty() {
                let listing = files
                    .iter()
                    .take(20)
                    .map(|change| change.path.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                let note = format!(
                    "[harness] the user rewound the conversation to before one of their messages; the files kept                      the changes made after it: {listing}."
                );
                let provider = freehand_core::config::Config::load(&dir)
                    .0
                    .to_value()
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("openai-responses")
                    .to_string();
                items.push(if provider == "anthropic" {
                    json!({"role": "user", "content": [{"type": "text", "text": note}]})
                } else if provider == "openai-chat" || provider == "copilot" {
                    json!({"role": "user", "content": note})
                } else {
                    freehand_core::tokens::dev_message(&note)
                });
            }
            freehand_session::store::atomic_write_json(&paths::transcript_json(&dir), &json!({"items": items}))
                .map_err(|error| error.to_string())?;
            let turn = read_meta(&dir).get("turn").and_then(Value::as_u64).unwrap_or(0);
            let _ = freehand_agent::journal::journal_event(&dir, "rewind", json!({"users": index, "turn": turn}));
            let keep = (index as i64 - offset).max(0) as usize;
            write_message_records(&dir, &records.iter().take(keep).cloned().collect::<Vec<_>>());
            {
                let mut shared = self.shared();
                shared.fresh = shared.fresh || cut == 0;
                shared.context_used = 0;
            }
        }
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        Ok((text, Vec::new()))
    }

    fn edit_input(&mut self, text: &str, cursor: usize) -> Result<Option<String>, String> {
        let editor = std::env::var("VISUAL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| std::env::var("EDITOR").ok().filter(|value| !value.trim().is_empty()))
            .ok_or_else(|| "$EDITOR is not set".to_string())?;
        let mut parts = editor.split_whitespace();
        let program = parts.next().ok_or_else(|| "$EDITOR is empty".to_string())?;
        let path = std::env::temp_dir().join(format!("freehand-input-{}.txt", std::process::id()));
        std::fs::write(&path, text).map_err(|error| error.to_string())?;
        let mut command = freehand_core::win::command(program);
        if let Some(place) = editor_place(program, text, cursor) {
            command.arg(place);
        }
        command.args(parts).arg(&path);
        let status = command
            .status()
            .map_err(|error| format!("Could not start the editor: {error}"))?;
        let edited = freehand_core::fsutil::read_text(&path).ok();
        let _ = std::fs::remove_file(&path);
        if !status.success() {
            return Err("The editor exited with an error".to_string());
        }
        Ok(edited)
    }

    /// `!command` / `!!command` (`ui.Interactive.command`, `control.shell`): one line in the person's shell, in the working
    /// folder; shared output becomes a user-context item for the next model call unless `share` is false.
    fn shell(&mut self, command: &str, share: bool) -> Result<Vec<String>, String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("There is no command.".to_string());
        }
        match approval_refusal_in(&paths::home(), command, live_yolo()) {
            Ok(Some(reason)) => {
                return Err(format!(
                    "The approval gate refused this command ({reason}); rerun with `freehand-rs --yolo ...` if it is intended."
                ));
            }
            Ok(None) => {}
            Err(error) => return Err(error),
        }
        let shared = self.shared();
        let cwd = shared.cwd.clone();
        let dir = shared.dir.clone();
        drop(shared);
        let (rc, output) = freehand_control::shells::run_shell(command, &cwd)
            .map_err(|error| format!("Could not start the shell: {error}"))?;
        if share {
            let text = format!(
                "I ran this command myself:
$ {command}
{}
[exit {rc}]",
                output.trim_end()
            );
            let cfg = freehand_core::config::Config::load(&dir).0.to_value();
            let provider = cfg
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("openai-responses");
            let item = if provider == "anthropic" {
                json!({"role": "user", "content": [{"type": "text", "text": text}]})
            } else if provider == "openai-chat" || provider == "copilot" {
                json!({"role": "user", "content": text})
            } else {
                freehand_core::tokens::user_message(vec![json!({"type": "input_text", "text": text})])
            };
            let mut items = transcript_items(&dir).unwrap_or_default();
            items.push(item);
            let _ = freehand_session::store::atomic_write_json(&paths::transcript_json(&dir), &json!({"items": items}));
            let turn = read_meta(&dir).get("turn").and_then(Value::as_u64).unwrap_or(0);
            let _ = freehand_agent::journal::journal_event(
                &dir,
                "user",
                json!({"text": text, "context_only": true, "turn": turn}),
            );
        }
        let mut lines = vec![format!("$ {command}")];
        lines.extend(output.trim_end().lines().map(str::to_string));
        lines.push(format!("[exit {rc}]"));
        Ok(lines)
    }

    fn effort(&self) -> String {
        self.shared().effort.clone()
    }

    fn set_effort(&mut self, value: &str) {
        let trigger = {
            let mut shared = self.shared();
            shared.effort = value.to_string();
            shared
                .cfg
                .insert("reasoning_effort".into(), Value::String(value.to_string()));
            shared.status_cmd.clone()
        };
        self.persist_cfg();
        if let Some(cmd) = trigger {
            cmd.trigger();
        }
    }

    fn thinking(&self) -> String {
        self.shared().thinking.clone()
    }

    fn set_thinking(&mut self, mode: &str) {
        self.shared().thinking = mode.to_string();
        save_setting("show_thinking", Value::String(mode.to_string()));
    }

    fn theme(&self) -> String {
        self.shared().theme.clone()
    }

    fn set_theme(&mut self, name: &str) {
        self.shared().theme = name.to_string();
        save_setting("theme", Value::String(name.to_string()));
    }

    fn vim(&self) -> bool {
        self.shared().vim
    }

    fn set_vim(&mut self, on: bool) {
        self.shared().vim = on;
        save_setting(
            "editor_mode",
            Value::String(if on { "vim" } else { "emacs" }.to_string()),
        );
    }

    fn mouse(&self) -> bool {
        self.shared().mouse
    }

    fn set_mouse(&mut self, on: bool) {
        self.shared().mouse = on;
        save_setting("mouse", Value::Bool(on));
    }

    fn session_name(&self) -> String {
        self.shared()
            .dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn rename(&mut self, title: &str) {
        let dir = self.shared().dir.clone();
        let _ = store::set_title(&dir, title);
        let _ = store::mark_user_title(&dir);
    }

    fn new_session(&mut self) -> String {
        let cwd = self.shared().cwd.clone();
        let root = paths::sessions_dir();
        let created = match store::create(&root, &cwd, "") {
            Ok(session) => session,
            Err(error) => return format!("(could not be created: {error})"),
        };
        let dir = created.dir.clone();
        // The same three files the CLI's interactive entry writes before the first turn: the prompt with the
        // interactive note, and the settings a session started here would get. `write_prompt`/`new_config` are the
        // headless path's, reused so the two entries can never drift.
        let provider = string_field(&self.shared().cfg, "provider");
        crate::headless::write_session_files(&dir, &provider, &self.shared().cfg, true);
        self.switch_to(&dir, false);
        self.queue_reset(&dir);
        created.meta.id.clone()
    }

    fn fork(&mut self) -> Option<Fork> {
        // `/fork` (`ui.Interactive.fork`): the conversation so far is copied into a new session and this one goes on
        // there; the old session stays exactly as it was.
        let dir = self.shared().dir.clone();
        if transcript_items(&dir).map(|items| items.is_empty()).unwrap_or(true) {
            return None;
        }
        let old = dir.file_name()?.to_string_lossy().into_owned();
        let copy = match store::fork(&dir) {
            Ok(copy) => copy,
            Err(error) => {
                return Some(Fork {
                    new: String::new(),
                    old,
                    problem: Some(error.to_string()),
                });
            }
        };
        let new = copy.dir.clone();
        self.switch_to(&new, false);
        self.queue_reset(&new);
        Some(Fork {
            new: copy.meta.id.clone(),
            old,
            problem: None,
        })
    }

    fn diff(&mut self, all: bool, path: Option<&str>) -> DiffState {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(reason) => return DiffState::Disabled(reason),
        };
        if let Some(reason) = store.disabled_reason() {
            return DiffState::Disabled(reason);
        }
        let entries = match store.entries() {
            Ok(entries) => entries,
            Err(error) => return DiffState::Disabled(error.to_string()),
        };
        if entries.is_empty() {
            return DiffState::NoEntries;
        }
        let commit = if all && entries.len() > 1 {
            entries[0].commit.clone()
        } else {
            entries[entries.len() - 1].commit.clone()
        };
        let label = if all && entries.len() > 1 {
            entries[0].label.clone()
        } else {
            entries[entries.len() - 1].label.clone()
        };
        let narrow = path.unwrap_or("");
        let report = match freehand_workbench::snapshots::diff(&store, &commit, None, DIFF_PATCH_CHARS, narrow) {
            Ok(report) => report,
            Err(error) => return DiffState::Disabled(error.to_string()),
        };
        let files = report
            .get("files")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(file_change).collect())
            .unwrap_or_default();
        let patch = report.get("patch").and_then(Value::as_str).unwrap_or("").to_string();
        DiffState::Compared(DiffReport {
            files,
            patch,
            label,
            entries: entries.len(),
        })
    }

    fn undo(&mut self) -> UndoState {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(reason) => return UndoState::Disabled(reason),
        };
        if let Some(reason) = store.disabled_reason() {
            return UndoState::Disabled(reason);
        }
        match freehand_workbench::snapshots::changes(&store, None, None) {
            Ok(report) => {
                let label = report.get("label").and_then(Value::as_str).unwrap_or("").to_string();
                let files: Vec<(char, String)> = report
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                let change = file_change(row)?;
                                Some((change.status, change.path))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if files.is_empty() {
                    if label.is_empty() {
                        UndoState::Nothing
                    } else {
                        UndoState::NoChanges { label }
                    }
                } else {
                    UndoState::Changes { label, files }
                }
            }
            // 0.2.2 (`ui.Interactive.undo`): a snapshot that cannot check the files is said, not a crash.
            Err(error) => UndoState::Disabled(format!("The files could not be checked: {error}")),
        }
    }

    fn restore(&mut self) -> Vec<String> {
        let store = match self.snapshots() {
            Ok(store) => store,
            Err(_) => return Vec::new(),
        };
        match freehand_workbench::snapshots::undo(&store, true, false) {
            Ok(Some((_checkpoint, changes))) => changes.into_iter().map(|change| change.path).collect(),
            Ok(None) | Err(_) => Vec::new(),
        }
    }

    fn replies(&self) -> Vec<String> {
        let dir = self.shared().dir.clone();
        assistant_texts(&dir)
    }

    fn sessions(&self) -> Vec<SessionRow> {
        self.session_rows()
            .into_iter()
            .map(|(_dir, title, detail)| SessionRow { title, detail })
            .collect()
    }

    fn resume(&mut self, index: usize) -> Option<Resumed> {
        let rows = self.session_rows();
        let (dir, _title, _detail) = rows.get(index)?.clone();
        let current = self.shared().cwd.clone();
        self.switch_to(&dir, true);
        self.queue_reset(&dir);
        let path = self.shared().cwd.display().to_string();
        let moved = !same_path(&self.shared().cwd.to_string_lossy(), &current);
        Some(Resumed { path, moved })
    }

    fn mcp_servers(&self) -> Vec<McpServer> {
        let settings = read_settings();
        let Some(servers) = settings.get(k::MCP_SERVERS).and_then(Value::as_object) else {
            return Vec::new();
        };
        servers
            .iter()
            .map(|(name, spec)| {
                let how = spec
                    .get("url")
                    .and_then(Value::as_str)
                    .map(|url| url.to_string())
                    .unwrap_or_else(|| {
                        let mut parts = vec![spec.get("command").and_then(Value::as_str).unwrap_or("").to_string()];
                        parts.extend(
                            spec.get("args")
                                .and_then(Value::as_array)
                                .map(|args| args.iter().filter_map(Value::as_str).map(str::to_string).collect())
                                .unwrap_or_else(Vec::new),
                        );
                        parts.join(" ")
                    });
                McpServer {
                    name: name.clone(),
                    description: how,
                }
            })
            .collect()
    }

    fn mcp_tools(&mut self, _name: &str) -> Result<Vec<McpTool>, String> {
        // Reaching a server from the interface needs a live client and a kept connection; `freehand mcp tools`
        // already does it from the command line, and until the TUI owns a client this is the honest answer.
        Err("the interface does not hold an MCP connection; `freehand mcp tools NAME` reaches one".to_string())
    }

    fn status(&self) -> Status {
        // Both of these lock the shared numbers, so they are read before the guard below is taken.
        let credentials = self.credentials();
        let skills = self.skills().len();
        let shared = self.shared();
        let plan = crate::auth::plan_line();
        let auth = shared
            .cfg
            .get(k::AUTH)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let settings = read_settings();
        let mcp_servers = settings
            .get("mcp_servers")
            .and_then(Value::as_object)
            .map(|map| map.len())
            .unwrap_or(0);
        Status {
            model: shared.model.clone(),
            effort: shared.effort.clone(),
            provider: shared.provider.clone(),
            plan: plan.clone(),
            credentials,
            context_used: shared.context_used,
            context_window: shared.context_window,
            model_calls: shared.model_calls,
            tool_calls: shared.tool_calls,
            transcript_edits: shared.transcript_edits,
            input_tokens: shared.input_tokens,
            output_tokens: shared.output_tokens,
            cached_tokens: shared.cached_tokens,
            cost: cost_text(
                shared.cost_usd,
                shared.cost_known,
                shared.cfg.get(k::AUTH).and_then(Value::as_str).unwrap_or(""),
                shared.input_tokens,
                true,
            ),
            mcp_servers,
            skills,
            session_path: short_path(&shared.dir),
            auth,
        }
    }

    fn credentials(&self) -> Vec<String> {
        // `ui.Interactive.secret`: the sign-in and the keys saved or in the environment, by name, the one signing this
        // session's requests marked. No secret is ever part of the text.
        let store = crate::auth::Store::new();
        let mut found = Vec::new();
        let plan = plan_signs(&self.shared().cfg);
        if let Ok(Some(account)) = store.active() {
            if account
                .get("refresh_token")
                .and_then(Value::as_str)
                .is_some_and(|token| !token.is_empty())
            {
                let who = account
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| account.get("subject").and_then(Value::as_str))
                    .unwrap_or("");
                let enabled = account.get("plan_usage").is_some_and(truthy);
                let used = if plan { " (in use)" } else { "" };
                found.push(format!(
                    "ChatGPT sign-in ({who}){}{used}",
                    if enabled { "" } else { ", plan usage not enabled" }
                ));
            }
        }
        let api_key_env = string_field(&self.shared().cfg, "api_key_env");
        let saved = store.api_keys();
        let mut names: Vec<String> = key_services().iter().map(|service| service.2.to_string()).collect();
        names.extend(saved.keys().cloned());
        names.sort();
        names.dedup();
        for name in names {
            let used = if name == api_key_env && !plan { " (in use)" } else { "" };
            if std::env::var_os(&name).is_some_and(|value| !value.is_empty()) {
                found.push(format!("{name} in the environment{used}"));
            } else if saved.contains_key(&name) {
                found.push(format!("{name} saved{used}"));
            }
        }
        found
    }

    fn credentials_problem(&self) -> bool {
        let shared = self.shared();
        credentials_problem(&shared.cfg, &paths::auth_json()).is_some()
    }

    fn interaction(&self) -> Option<Arc<Interaction>> {
        Some(Arc::clone(&self.interaction))
    }

    fn ask(&mut self, question: Question) -> Option<Answer> {
        // The production path: record the question for the interface, which answers by re-running the command line.
        self.interaction.ask(question)
    }

    fn take_screen_reset(&mut self) -> Option<ScreenReset> {
        self.screen.lock().unwrap_or_else(|error| error.into_inner()).take()
    }

    fn export(&mut self, path: Option<&str>) -> Result<String, String> {
        // `ui.Renderer.write`: the default is `freehand-{session}.html` in the working directory; `.md`/`.markdown`
        // write Markdown instead. The body comes from the same renderer the HTTP export uses.
        let (dir, cwd, name) = {
            let shared = self.shared();
            let name = shared
                .dir
                .file_name()
                .map(|part| part.to_string_lossy().into_owned())
                .unwrap_or_default();
            (shared.dir.clone(), shared.cwd.clone(), name)
        };
        let target = match path {
            Some(text) if !text.trim().is_empty() => PathBuf::from(expand_home(text.trim())),
            _ => cwd.join(format!("freehand-{name}.html")),
        };
        let markdown = target
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| matches!(extension.to_ascii_lowercase().as_str(), "md" | "markdown"));
        let format = if markdown { "md" } else { "html" };
        let (content, _suggested) =
            freehand_workbench::export::render(&dir, format).map_err(|error| error.to_string())?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&target, content).map_err(|error| error.to_string())?;
        Ok(short_path(&target))
    }

    fn skills(&self) -> Vec<Skill> {
        // `session.skills`, the same walk `freehand skills` prints: a later directory (the
        // project's) replaces an earlier one, and a project's skills are left out while it is untrusted.
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        crate::skills::skills(&cwd, trusted)
            .into_iter()
            .map(|skill| Skill {
                name: skill.name,
                description: skill.description,
            })
            .collect()
    }

    fn message_commands(&self) -> Vec<(String, String)> {
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let taken = crate::headless::taken_commands();
        crate::usercommands::available(&cwd, trusted, &taken)
            .into_iter()
            .map(|command| {
                let about = if command.kind == "skill" {
                    format!("{} (skill)", command.description)
                } else {
                    command.description
                };
                (format!("/{}", command.name), about)
            })
            .collect()
    }

    fn status_line_text(&self) -> Option<String> {
        let cmd = self.shared().status_cmd.clone();
        cmd.and_then(|cmd| cmd.line())
    }

    fn expand_message(&mut self, text: &str) -> Option<String> {
        let cwd = self.shared().cwd.clone();
        let settings = crate::headless::load_settings();
        let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
        let taken = crate::headless::taken_commands();
        let literal = text.starts_with(char::is_whitespace);
        let trimmed = text.trim();
        if !literal && trimmed.starts_with('/') {
            // A command of your own, a skill by name, /init or /review: its text is the message.
            return crate::usercommands::expand(&cwd, trimmed, trusted, &taken);
        }
        let expanded = crate::usercommands::expand_inline(&cwd, text, trusted, &taken);
        (expanded != text).then_some(expanded)
    }

    fn removable_credentials(&self) -> Vec<Credential> {
        // `ui.Interactive.command`: the ChatGPT sign-in and every saved key; an environment variable is not Freehand's.
        let store = crate::auth::Store::new();
        let mut found = Vec::new();
        if let Ok(Some(account)) = store.active() {
            if account
                .get("refresh_token")
                .and_then(Value::as_str)
                .is_some_and(|token| !token.is_empty())
            {
                let email = account
                    .get("email")
                    .and_then(Value::as_str)
                    .or_else(|| account.get("subject").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                found.push(Credential::ChatGpt { email });
            }
        }
        for name in store.api_keys().keys() {
            let label = key_services()
                .iter()
                .find(|service| service.2 == name)
                .map(|service| format!("{} API key", service.1))
                .unwrap_or_else(|| format!("API key {name}"));
            found.push(Credential::ApiKey {
                label,
                name: name.clone(),
            });
        }
        found
    }

    fn logout(&mut self, pick: LogoutPick) -> Vec<Removed> {
        let store = crate::auth::Store::new();
        let found = self.removable_credentials();
        let chosen: Vec<Credential> = match pick {
            LogoutPick::All => found,
            LogoutPick::One(index) => found.into_iter().nth(index).into_iter().collect(),
        };
        let mut removed = Vec::new();
        for credential in chosen {
            match credential {
                Credential::ChatGpt { .. } => {
                    // `auth.py`'s local sign-out; this build has no token revocation endpoint yet, which is exactly
                    // Revoke the refresh token, then clear it, exactly as `freehand logout` does; the pair is what
                    // the interface prints (`ui.Renderer.output_lines.build`).
                    let (done, revoked) = crate::auth::tui_logout_chatgpt(&store);
                    removed.push(Removed::ChatGpt { done, revoked });
                }
                Credential::ApiKey { label, name } => {
                    let _ = store.set_api_key(&name, None);
                    let env_name = std::env::var_os(&name).filter(|value| !value.is_empty()).map(|_| name);
                    removed.push(Removed::ApiKey { label, env_name });
                }
            }
        }
        removed
    }

    fn login(&mut self, pick: usize) -> LoginResult {
        // `ui.Interactive.secret`. The ChatGPT row opens the browser and completes the PKCE sign-in through `auth::oauth`;
        // the other rows save one API key, which the secret prompt never echoes.
        match pick {
            0 => self.start_chatgpt_login(),
            1 | 2 => {
                let service = if pick == 1 { "openai" } else { "anthropic" };
                self.login_key(service, false)
            }
            3 => {
                // Another service: a second picker with the gateway row last (`ui.Interactive.login`).
                let other: Vec<KeyService> = key_services()
                    .into_iter()
                    .chain(google_services())
                    .filter(|service| !matches!(service.0, "openai" | "anthropic"))
                    .collect();
                let mut rows: Vec<freehand_tui::commands::Choice> = other
                    .iter()
                    .map(|service| freehand_tui::commands::Choice::new(service.1, ""))
                    .collect();
                rows.push(freehand_tui::commands::Choice::new(
                    "A gateway or a local server",
                    "LiteLLM, Ollama, vLLM: how to set one up",
                ));
                let choice = match self.ask(Question::select("Which service?", &rows)) {
                    None => return LoginResult::Asked,
                    Some(Answer::Picked(index)) => index,
                    Some(_) => return LoginResult::Cancelled,
                };
                if choice >= other.len() {
                    return LoginResult::Gateway {
                        settings_path: short_path(&paths::settings_path()),
                    };
                }
                let service = other[choice].0;
                if crate::service::google_services()
                    .iter()
                    .any(|(name, _)| *name == service)
                {
                    self.login_google(service)
                } else {
                    self.login_key(service, true)
                }
            }
            4 => {
                // `ui.Interactive.login`: the storage question comes before any device code is shown.
                let rows = [
                    freehand_tui::commands::Choice::new("Continue", "shows a GitHub device code next"),
                    freehand_tui::commands::Choice::new("Cancel", "nothing is saved"),
                ];
                match self.ask(Question::confirm("Keep the GitHub sign-in in a file?", &rows)) {
                    None => return LoginResult::Asked,
                    Some(Answer::Picked(0)) => {}
                    Some(_) => {
                        return LoginResult::Lines {
                            lines: vec!["Copilot sign-in cancelled; nothing was saved.".to_string()],
                            failed: false,
                        }
                    }
                }
                self.start_copilot_login()
            }
            _ => LoginResult::Cancelled,
        }
    }

    fn poll_login(&mut self) -> Option<LoginUpdate> {
        let received = self.login_rx.as_ref()?.try_recv();
        match received {
            Ok(update) => {
                if matches!(&update, LoginUpdate::Done(_)) {
                    self.login_rx = None;
                }
                Some(update)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.login_rx = None;
                Some(LoginUpdate::Done(LoginResult::Failed(
                    "Sign-in stopped before it finished.".to_string(),
                )))
            }
        }
    }

    fn login_pending(&self) -> bool {
        self.login_rx.is_some()
    }
}
