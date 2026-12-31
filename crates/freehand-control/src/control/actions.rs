//! Session actions: undo, rewind, revert-files, put-back, branch and configure.

use freehand_core::keys as k;

use super::*;

/// An in-flight idle-required action (F86). Dropping it releases the `send` gate.
pub struct IdleLease<'a> {
    controller: &'a Controller,
}

impl Drop for IdleLease<'_> {
    fn drop(&mut self) {
        let mut runtime = self.controller.lock_runtime();
        runtime.idle_ops = runtime.idle_ops.saturating_sub(1);
    }
}

impl Controller {
    /// `idle()` (`control.Controller.turn`): a turn in flight refuses every one of these with the same sentence.
    ///
    /// The returned lease keeps `idle_ops` raised until the action finishes, so a `send` that arrives in the window
    /// between the check and the disk work is refused instead of starting a turn under it (F86).
    pub fn idle_guard(&self) -> Result<IdleLease<'_>, RouteError> {
        let mut runtime = self.lock_runtime();
        if runtime.busy {
            return Err(control_error("This waits until the model is done."));
        }
        runtime.idle_ops += 1;
        Ok(IdleLease { controller: self })
    }
    /// `self.agent.notes.append(...)`: what the model is told with the next message.
    pub(super) fn note(&self, text: String) {
        if let Some(agent) = self.lock_runtime().agent.as_mut() {
            agent.notes.push(text);
        }
    }

    /// `undo()` (`control.Controller.undo`): put every file back as it was before the person's last message.
    ///
    /// `require_end` is on: a checkpoint whose turn never recorded `end` cannot prove the files are its work, so it is
    /// refused rather than restored (`A-M8-03`).
    pub fn undo(&self, store: &snapshots::Store) -> Result<Value, RouteError> {
        let _idle = self.idle_guard()?;
        // A `!command` shell is still writing in this folder: restoring under it would race the command.
        if crate::shells::is_running(&self.dir.to_string_lossy()) {
            return Err(control_error(
                "A shell command is still running in this session. Stop it before undoing.",
            ));
        }
        // `control.Controller.work`: an unfinished snapshot means the entries below are not the turn's yet.
        self.wait_snapshot(true);
        if let Some(reason) = store.disabled_reason() {
            return Err(control_error(reason));
        }
        let entries = store.entries().map_err(|error| control_error(error.to_string()))?;
        if entries.is_empty() {
            return Err(control_error("Nothing to undo in this session."));
        }
        // `self.snaps.undo(require_end=True) or (entries[-1], [])`
        let fallback = entries[entries.len() - 1].clone();
        let (last, done) = match snapshots::undo(store, true, false) {
            Ok(Some((checkpoint, changes))) => (checkpoint, changes),
            Ok(None) => (fallback, Vec::new()),
            Err(error) => return Err(control_error(format!("The files could not be restored: {error}"))),
        };
        if !done.is_empty() {
            self.note(format!(
                "[harness] the user undid the file changes made since their message “{}”; these files are back to \
                 their earlier state: {}.",
                last.label,
                listing(&done)
            ));
        }
        Ok(json!({ "label": last.label, "files": files_json(&done) }))
    }

    /// `revert_files()` (`control.Controller.revert_files`, 0.2.0): put back only `paths`, keeping the checkpoint.
    ///
    /// Unlike `undo`, the whole selected files are restored, including edits made after the turn. `commit` is the
    /// checkpoint the person reviewed: when the newest one is a different one, the restore is refused instead of
    /// putting back files from a checkpoint nobody looked at. `to` is the snapshot that review showed, which
    /// [`snapshots::restore_selected`] compares against the files as they are now.
    ///
    /// The reply carries `recovery`, the snapshot taken just before the restore, which `put-back` accepts: the
    /// recovery lives in this controller, never in the forced rewind's own slot.
    pub fn revert_files(
        &self,
        store: &snapshots::Store,
        paths: &[String],
        commit: Option<&str>,
        to: Option<&str>,
    ) -> Result<Value, RouteError> {
        let _idle = self.idle_guard()?;
        if let Some(reason) = store.disabled_reason() {
            return Err(control_error(reason));
        }
        let entries = store.entries().map_err(|error| control_error(error.to_string()))?;
        let Some(last) = entries.last().cloned() else {
            return Err(control_error("There is no checkpoint to put these files back to."));
        };
        if let Some(commit) = commit {
            if last.commit != commit {
                return Err(control_error(
                    "The checkpoint changed. Review the latest changes and try again.",
                ));
            }
        }
        // `control.ControlError`: `ControlError(f"The files could not be restored: {exc}")`, with no `detail`.
        let (before, done) = snapshots::restore_selected(store, &last.commit, paths, to)
            .map_err(|error| control_error(format!("The files could not be restored: {error}")))?;
        if !done.is_empty() {
            self.remember_file_revert(&before, &last.commit, &done);
            self.note(format!(
                "[harness] the user undid the file changes made since their message “{}”; these files are back to \
                 their earlier state: {}.",
                last.label,
                listing(&done)
            ));
        }
        Ok(json!({
            "label": last.label,
            "files": files_json(&done),
            "recovery": if done.is_empty() { Value::Null } else { json!(before) },
        }))
    }

    /// `self._file_reverts[before] = (commit, paths)` (`control.Controller.revert_files`, 0.2.0): keep what one
    /// single-file revert replaced, so `put-back` can restore exactly that. Insertion-ordered and capped at 16, the
    /// oldest dropped first, exactly like the source's `dict`.
    fn remember_file_revert(&self, before: &str, commit: &str, done: &[Change]) {
        let entry = (
            before.to_string(),
            (
                commit.to_string(),
                done.iter().map(|change| change.path.clone()).collect::<Vec<_>>(),
            ),
        );
        let mut reverts = lock_or_recover(&self.file_reverts);
        match reverts.iter_mut().find(|(key, _)| key == before) {
            Some(slot) => slot.1 = entry.1,
            None => reverts.push(entry),
        }
        while reverts.len() > 16 {
            reverts.remove(0);
        }
    }

    /// `rewind()` (`control.Controller.rewind`): back to before the person's message number `n` — the conversation, the
    /// code, or both.
    ///
    /// `store` is `None` when the checkpoint repository could not be opened; the conversation half still works, which
    /// is what the source's `snaps.disabled` branch does. The reply is the source's `{text, files, conversation}`;
    /// the route adds `pictures`, `state` and `history`.
    pub fn rewind(
        &self,
        store: Option<&snapshots::Store>,
        n: i64,
        what: &str,
        force: bool,
    ) -> Result<Value, RouteError> {
        let _idle = self.idle_guard()?;
        // A `!command` shell is still writing in this folder: rewinding under it would race the command.
        if crate::shells::is_running(&self.dir.to_string_lossy()) {
            return Err(control_error(
                "A shell command is still running in this session. Stop it before rewinding.",
            ));
        }
        self.invalidate_suggestion();
        let code = matches!(what, "code" | "both");
        let talk = matches!(what, "conversation" | "both");
        // `control.Controller.rewind` (0.2.1): only a rewind that restores files waits for the checkpoint thread.
        if code {
            self.wait_snapshot(true);
        }
        let asked = asked_messages(&self.dir);
        if n < 0 || what.is_empty() {
            return Err(control_error("There is no such message to go back to."));
        }
        let index = n as usize;
        if index >= asked.len() || !matches!(what, "conversation" | "code" | "both") {
            return Err(control_error("There is no such message to go back to."));
        }
        let records = read_messages(&self.dir);
        let offset = asked.len() as i64 - records.len() as i64;
        let at = index as i64 - offset;
        let record = if at >= 0 && (at as usize) < records.len() {
            records.get(at as usize).cloned()
        } else {
            None
        };
        let firsts: Vec<String> = asked
            .iter()
            .map(|entry| entry.text.trim().lines().next().unwrap_or("").to_string())
            .collect();
        let text = asked[index].text.clone();
        let nth = firsts[..index].iter().filter(|first| **first == firsts[index]).count();
        let cut = {
            let runtime = self.lock_runtime();
            let items = runtime
                .agent
                .as_ref()
                .map(|agent| agent.store.items.clone())
                .unwrap_or_default();
            cut_point(&items, record.as_ref(), &text, nth)
        };
        if talk && cut.is_none() {
            return Err(control_error(
                "A context edit took this message out of the transcript; only the files can go back.",
            ));
        }
        let commit = record
            .as_ref()
            .and_then(|record| record.get("commit"))
            .and_then(Value::as_str)
            .filter(|commit| !commit.is_empty())
            .map(str::to_string);
        let mut changes: Vec<Change> = Vec::new();
        let mut overwritten = json!([]);
        if code {
            if let (Some(store), Some(commit)) = (store, commit.as_deref()) {
                if store.disabled_reason().is_none() && store.has_checkpoint(commit).unwrap_or(false) {
                    changes = snapshots::restore_to(store, commit, true, force)
                        .map_err(|error| control_error(format!("The files could not be restored: {error}")))?;
                    overwritten = snapshots::overwritten(store)
                        .map(|(_, paths)| Value::Array(paths.into_iter().map(Value::String).collect()))
                        .unwrap_or_else(|| json!([]));
                }
            }
        }
        if !talk && changes.is_empty() {
            return Err(control_error("The files have not changed since this message."));
        }
        if talk {
            // `cut` is `Some` here: the `talk && cut.is_none()` branch above refused.
            let cut = cut.unwrap_or_default();
            {
                // Truncate under the same `messages_lock` as `record()`: a background checkpoint may just have
                // filled in an earlier message's placeholder, and the fresh read keeps it.
                let _messages = lock_or_recover(&self.messages_lock);
                let mut runtime = self.lock_runtime();
                if let Some(agent) = runtime.agent.as_mut() {
                    agent.cut_items(cut);
                    let _ = save_transcript(&mut agent.store, &agent.dir.clone(), &mut agent.meta, true);
                    if let Some(map) = agent.meta.as_object_mut() {
                        map.insert("status".into(), json!("idle"));
                        map.insert("finish_summary".into(), Value::Null);
                    }
                    let turn = agent.meta.get("turn").cloned().unwrap_or(json!(0));
                    let _ = freehand_agent::journal::journal_event(
                        &agent.dir.clone(),
                        "rewind",
                        json!({ "turn": turn, "users": n }),
                    );
                    let t0 = agent.meta.get("t0").and_then(Value::as_f64).unwrap_or_else(now_secs);
                    let _ = save_meta(&agent.dir.clone(), &mut agent.meta, t0);
                }
                drop(runtime);
                let current = read_messages(&self.dir);
                let keep = at.max(0) as usize;
                let _ = write_messages(&self.dir, &current[..keep.min(current.len())]);
            }
            self.mark_journal();
            // `self.questions.clear()`: outside the runtime lock, because clearing notifies the page, whose
            // `state()` reads the runtime again (upstream's `RLock` is reentrant; this one is not).
            if let Some(questions) = self.questions.get() {
                questions.clear();
            }
        } else if code && !changes.is_empty() {
            self.note(format!(
                "[harness] the user put the files back as they were before their message “{}”: {}.",
                firsts[index].chars().take(80).collect::<String>(),
                listing(&changes)
            ));
        }
        Ok(json!({
            "text": if talk { Value::String(text) } else { Value::String(String::new()) },
            "files": if code { changes.len() } else { 0 },
            "conversation": talk,
            "overwritten": overwritten,
        }))
    }

    /// `put_back()` (`control.Controller.put_back`, 0.2.0): restore the person's own files that a forced rewind
    /// replaced — or, with `recovery`, the files one single-file revert replaced.
    ///
    /// `recovery` is the snapshot name [`Controller::revert_files`] answered with. It is looked up in
    /// [`Controller::file_reverts`] (the forced rewind's own slot, `snapshots.overwritten`, is a different one) and
    /// the restore is checked against the commit that revert recorded, so a file edited since is refused rather
    /// than overwritten.
    pub fn put_back(&self, store: &snapshots::Store, recovery: Option<&str>) -> Result<Value, RouteError> {
        let _idle = self.idle_guard()?;
        let done = match recovery {
            Some(before) => {
                let entry = lock_or_recover(&self.file_reverts)
                    .iter()
                    .find(|(key, _)| key == before)
                    .map(|(_, entry)| entry.clone());
                let Some((expected, paths)) = entry else {
                    return Err(control_error("This file recovery is no longer available."));
                };
                let (_, done) = snapshots::restore_selected(store, before, &paths, Some(expected.as_str()))
                    .map_err(|error| control_error(format!("The files could not be restored: {error}")))?;
                // `self._file_reverts.pop(recovery, None)` — only after the restore went through.
                lock_or_recover(&self.file_reverts).retain(|(key, _)| key != before);
                done
            }
            // `elif self.snaps.overwritten:` — the forced rewind's own recovery slot, cleared as it is used.
            None => snapshots::put_back(store)
                .map_err(|error| control_error(format!("The files could not be restored: {error}")))?,
        };
        if !done.is_empty() {
            let files = done
                .iter()
                .take(20)
                .map(|change| change.path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.note(format!(
                "[harness] the user put back their own changes to these files: {files}."
            ));
        }
        Ok(json!({
            "files": done.iter().map(|change| json!({"status": change.status, "path": change.path})).collect::<Vec<_>>(),
        }))
    }

    /// `branch()` (`control.Controller.shell.started`): a new session holding this one up to the end of the turn the person's
    /// message number `n` started.
    ///
    /// The new folder is left to be opened lazily by the next request, exactly like `session.create`'s: nothing is
    /// registered on the hub here, and this session and the files in its folder are left alone.
    pub fn branch(&self, root: &Path, n: i64) -> Result<PathBuf, RouteError> {
        let _idle = self.idle_guard()?;
        let shown = asked_messages(&self.dir);
        if n < 0 || n as usize >= shown.len() {
            return Err(control_error("There is no such reply to branch from."));
        }
        let index = n as usize;
        let records = read_messages(&self.dir);
        let offset = shown.len() as i64 - records.len() as i64;
        // `records[:max(n + 1 - offset, 0)]`: records line up with the newest messages.
        let kept = records[..((index as i64 + 1 - offset).max(0) as usize).min(records.len())].to_vec();
        let mut items = {
            let runtime = self.lock_runtime();
            runtime
                .agent
                .as_ref()
                .map(|agent| agent.store.items.clone())
                .unwrap_or_else(|| {
                    read_json(&freehand_session::paths::transcript_json(&self.dir))
                        .and_then(|value| value.get("items").and_then(Value::as_array).cloned())
                        .unwrap_or_default()
                })
        };
        if index + 1 < shown.len() {
            // A reply before the last: cut before the next message, as a rewind cuts it.
            let next = index + 1;
            let at = next as i64 - offset;
            let record = if at >= 0 && (at as usize) < records.len() {
                records.get(at as usize).cloned()
            } else {
                None
            };
            let firsts: Vec<String> = shown
                .iter()
                .map(|entry| entry.text.trim().lines().next().unwrap_or("").to_string())
                .collect();
            let nth = firsts[..next].iter().filter(|first| **first == firsts[next]).count();
            let cut = cut_point(&items, record.as_ref(), &shown[next].text, nth).ok_or_else(|| {
                control_error(
                    "A context edit took the next message out of the transcript, so the conversation cannot be \
                     cut after this reply.",
                )
            })?;
            items.truncate(cut);
        }

        let info = read_session(&self.dir).unwrap_or_else(|| json!({}));
        let cwd = info
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.cwd.clone());
        let created = freehand_session::store::LocalTime::now();
        let session = freehand_session::store::create_at(
            root,
            freehand_session::store::CreateOptions {
                cwd,
                project: project_path(&info).map(PathBuf::from),
                interactive: true,
                created,
                suffix: freehand_session::store::random_suffix(),
                worktree: None,
                title: String::new(),
                preview: String::new(),
            },
        )
        .map_err(io_refusal)?;
        let fresh = session.dir;

        for name in ["config.json", "prompt.md", "snapshots.json"] {
            let from = self.dir.join(name);
            if from.is_file() {
                fs::copy(&from, fresh.join(name)).map_err(io_refusal)?;
            }
        }
        for name in ["images", freehand_core::imagefiles::DIRECTORY, "snapshots.git"] {
            let from = self.dir.join(name);
            if from.is_dir() {
                copy_dir(&from, &fresh.join(name)).map_err(io_refusal)?;
            }
        }
        fs::create_dir_all(fresh.join("log")).map_err(io_refusal)?;
        // `session.copy_journal(self.dir, d)` (0.2.0): whole lines only, written in one step — another process may be
        // appending to the source journal, and a half-written last line would join the next record written here.
        freehand_session::store::copy_journal(&self.dir, &fresh).map_err(io_refusal)?;
        if index + 1 < shown.len() {
            // What came after is taken back as a rewind takes it back, so the page shows the same cut.
            let turn = read_json(&freehand_session::paths::meta_json(&self.dir))
                .and_then(|meta| meta.get("turn").cloned())
                .unwrap_or_else(|| json!(0));
            let line = json!({
                "ts": round1(now_secs()),
                "turn": turn,
                "kind": "rewind",
                "users": index + 1,
            });
            let mut text = fs::read_to_string(fresh.join("log/journal.jsonl")).unwrap_or_default();
            text.push_str(&serde_json::to_string(&line).unwrap_or_default());
            text.push('\n');
            fs::write(fresh.join("log/journal.jsonl"), text).map_err(io_refusal)?;
        }
        write_messages(&fresh, &kept).map_err(io_refusal)?;
        fs::create_dir_all(fresh.join(".state")).map_err(io_refusal)?;
        let old_meta = read_json(&freehand_session::paths::meta_json(&self.dir))
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        let mut meta = old_meta;
        meta.insert("status".into(), json!("idle"));
        meta.insert("finish_summary".into(), Value::Null);
        // `control.Controller.branch`: `session._atomic_write_json(path, meta)`.
        freehand_session::store::atomic_write_json(&freehand_session::paths::meta_json(&fresh), &Value::Object(meta))
            .map_err(io_refusal)?;

        // `copy = Agent(d); copy.start(); copy.items = items; copy.save_transcript(); copy.save_meta()`.
        let config = read_json(&freehand_session::paths::config_json(&fresh)).unwrap_or_else(|| json!({}));
        let mut copy = Agent::open(&fresh, config).map_err(io_refusal)?;
        copy.store.items = items;
        save_transcript(&mut copy.store, &fresh, &mut copy.meta, true).map_err(io_refusal)?;
        let t0 = copy.meta.get("t0").and_then(Value::as_f64).unwrap_or_else(now_secs);
        save_meta(&fresh, &mut copy.meta, t0).map_err(io_refusal)?;

        // `session.info(...)["title"]` falls back to the first words of the transcript (`session.info`).
        let title = info
            .get("title")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| freehand_session::store::transcript_preview(&self.dir));
        let title = if title.is_empty() {
            "Untitled".to_string()
        } else {
            title
        };
        let title = if title.ends_with("(branch)") {
            title
        } else {
            format!("{title} (branch)")
        };
        freehand_session::store::set_title(&fresh, &title).map_err(io_refusal)?;
        Ok(fresh)
    }

    /// `configure()` (`control.Controller.configure`): the model or the reasoning effort of this session.
    ///
    /// The key set and every message are the source's. Chosen while a turn runs, the value waits in `pending` and is
    /// applied by [`finish_work`], because a turn does not change model halfway. `settings_path` is the document the
    /// choice is saved to outside the session (`None` leaves it unsaved, as a test hub has no settings file).
    ///
    /// 0.2.0 adds two parameters. `connection` names a *saved connection* the model belongs to: a model of this
    /// session's own connection is not a move, and no other key carries one at all. `between_turns` is
    /// `apply_pending`'s call, which must set the value now even though the worker still holds `busy`.
    ///
    /// **Divergence** (`move`): upstream hands a model of another saved connection to `connections.session_route` /
    /// `move_session` / `write_session_route`, which this port does not have (they live unported in `connections.py`).
    /// Such a switch is refused with the source's 409 envelope instead of being applied to the wrong service.
    pub fn configure(
        &self,
        key: &str,
        value: Value,
        connection: Option<&str>,
        between_turns: bool,
        settings_path: Option<&Path>,
    ) -> Result<(), RouteError> {
        let value = validate_setting(key, value)?;
        // `control.Controller.configure` (0.2.1): a conversation preference is saved to the user settings only —
        // never to the session's config.json — and pushed to every open conversation at once.
        if CONVERSATION_DEFAULTS.iter().any(|(name, _)| *name == key) {
            if let Some(path) = settings_path {
                save_setting(path, key, value.clone())?;
            }
            self.refresh_conversation_settings();
            if settings_path.is_none() || self.settings_path.as_deref() != settings_path {
                // The preference was saved to a document other than the one this controller reads (or there is
                // none): apply it to the live conversation too, exactly as the refresh above would have.
                if !self.closed() && !self.busy() {
                    let changed = {
                        let mut runtime = self.lock_runtime();
                        match runtime.agent.as_mut() {
                            Some(agent) => {
                                let map = agent.cfg.as_object_mut();
                                let before = map.as_ref().and_then(|map| map.get(key).cloned());
                                if let Some(map) = map {
                                    map.insert(key.to_string(), value.clone());
                                }
                                before != Some(value.clone())
                            }
                            None => false,
                        }
                    };
                    if changed {
                        if key == "progress_updates" || key == "request_user_input" {
                            let mut runtime = self.lock_runtime();
                            if let Some(agent) = runtime.agent.as_mut() {
                                agent.reload_prompt();
                            }
                        }
                        if self.listeners() > 0 {
                            let state = self.state();
                            self.emit(json!({"type": "flags", "state": state}));
                        }
                    }
                }
            }
            return Ok(());
        }
        // `control.Controller.configure` (0.2.0): `if key != "model" or connection == (cfg.connection_id or
        // "current"): connection = None` — a model of this session's own connection is not a move.
        let current = config_of(&self.dir)
            .get("connection_id")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .unwrap_or("current")
            .to_string();
        let connection = connection.filter(|cid| key == "model" && *cid != current);
        // `control.Controller.turn`: an effort is only settable when the model's service offers it, and the refusal names
        // the levels it does offer. The model is the one a running turn already chose (`self.pending`), else this
        // session's.
        if key == "reasoning_effort" {
            let config = config_of(&self.dir);
            let pending_model = {
                let runtime = self.lock_runtime();
                runtime
                    .pending
                    .iter()
                    .find(|(name, _)| name == "model")
                    .map(|(_, value)| value.clone())
                    .filter(|value| truthy(Some(value)))
            };
            let model_value = pending_model
                .or_else(|| config.get(k::MODEL).cloned())
                .unwrap_or(Value::Null);
            let model = (!model_value.is_null()).then(|| py_str_of_value(&model_value));
            let cache = freehand_session::models::models_cache_under(&self.home);
            let offered = freehand_session::models::model_efforts_with(&config, model.as_deref(), &cache);
            let wanted = value.as_str().unwrap_or("");
            if !offered.iter().any(|level| level == wanted) {
                let shown = model.clone().unwrap_or_else(|| "None".to_string());
                return Err(control_error(if offered.is_empty() {
                    format!("The reasoning effort of {shown} cannot be set.")
                } else {
                    format!("{shown} takes the effort {}.", efforts_text(&offered))
                }));
            }
        }
        {
            let mut runtime = self.lock_runtime();
            if runtime.busy && !between_turns {
                // `control.Controller.configure`: remember it, and let `finish_work` apply it. The connection
                // belongs to the model chosen last, so a new model drops the connection parked with the old one.
                match runtime.pending.iter_mut().find(|(name, _)| name == key) {
                    Some(slot) => slot.1 = value,
                    None => runtime.pending.push((key.to_string(), value)),
                }
                if key == "model" {
                    runtime.pending.retain(|(name, _)| name != "connection");
                    if let Some(connection) = connection {
                        runtime
                            .pending
                            .push(("connection".to_string(), Value::String(connection.to_string())));
                    }
                }
                return Ok(());
            }
        }
        // `self.suggestions.cancel()`: a prediction for a model the person is leaving is worthless.
        self.cancel_suggestion(None);
        if let Some(connection) = connection {
            return Err(control_error(format!(
                "Moving this conversation to the connection “{connection}” is not available in this build. Set the \
                 model from a session of that connection, or change the default connection in Settings."
            )));
        }
        self.apply_setting(key, value, settings_path)
    }

    /// The part of `configure` that runs with no turn in flight (`control.Controller.configure`).
    pub(super) fn apply_setting(
        &self,
        key: &str,
        value: Value,
        settings_path: Option<&Path>,
    ) -> Result<(), RouteError> {
        let config = config_of(&self.dir);
        let mut changes = Map::new();
        changes.insert(key.to_string(), value.clone());
        if key == "model" {
            // `agent.use` (`agent.Agent`): switching the model resets `request_ends`, so the first request on the
            // new model starts a fresh prompt-cache history.
            self.request_ends
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clear();
            let model = value.as_str().unwrap_or("").to_string();
            let settings = load_settings(settings_path);
            let gateway = settings
                .get("gateway")
                .and_then(Value::as_object)
                .filter(|gw| gw.get("api_base").and_then(Value::as_str).is_some());
            if let Some(gateway) = gateway {
                for (name, route) in gateway_route(&model, gateway) {
                    changes.insert(name, route);
                }
            }
            // `control.Controller.changes`: a gateway route that names another provider changes the transcript's format;
            // convert it before `model_changes` is applied, or the next call would send Responses items to Anthropic.
            let current_provider = config
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or(freehand_providers::RESPONSES);
            let target_provider = changes
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or(current_provider);
            if target_provider != current_provider && !model.is_empty() {
                let settings: Map<String, Value> = changes
                    .iter()
                    .filter(|(name, _)| name.as_str() != "model")
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                // A live agent owns the in-memory transcript; converting only the files would leave it sending the
                // old format on the next turn. No agent between turns falls back to the files.
                let mut switched_live = false;
                {
                    let mut runtime = self.lock_runtime();
                    if let Some(agent) = runtime.agent.as_mut() {
                        agent
                            .switch_api(&model, target_provider, settings.clone())
                            .map_err(|message| RouteError::Settings { message })?;
                        switched_live = true;
                    }
                }
                if !switched_live {
                    let mut switched = Value::Object(config.clone());
                    freehand_agent::agent::switch_api_in_dir(
                        &self.dir,
                        &mut switched,
                        &model,
                        target_provider,
                        settings,
                    )
                    .map_err(|message| RouteError::Settings { message })?;
                }
            }
            for (name, changed) in model_changes(&config, &model) {
                changes.insert(name, changed);
            }
        }
        let mut body = Value::Object(config.clone());
        if let Value::Object(map) = &mut body {
            for (name, changed) in &changes {
                map.insert(name.clone(), changed.clone());
            }
        }
        // `control.Controller.context`: `session._atomic_write_json(self.dir / "config.json", cfg)`.
        freehand_session::store::atomic_write_json(&freehand_session::paths::config_json(&self.dir), &body)
            .map_err(io_refusal)?;
        {
            let mut runtime = self.lock_runtime();
            if let Some(agent) = runtime.agent.as_mut() {
                if let Value::Object(map) = &mut agent.cfg {
                    for (name, changed) in &changes {
                        map.insert(name.clone(), changed.clone());
                    }
                }
                // `control.Controller.context`: the prompt is rebuilt when what it says changed.
                if key == "progress_updates" || key == "request_user_input" {
                    agent.reload_prompt();
                }
            }
        }
        let Some(path) = settings_path else {
            return Ok(());
        };
        if matches!(key, "model" | "reasoning_effort") {
            save_session_setting(path, &Value::Object(config), key, value)
        } else {
            save_setting(path, key, value)
        }
    }
}

impl Controller {
    /// `control.Controller.questions.report_drafts` (0.2.1): a live form reported the requests it holds text for.
    pub fn report_question_drafts(&self, check: &str, ids: &[String]) {
        if let Some(questions) = self.questions.get() {
            questions.report_drafts(check, ids);
        }
    }

    /// `server.Handler.events` + `control.Controller` (0.2.1): open one event stream, and while it is open make
    /// this controller ask it for its question drafts when a turn finishes (`questions.watch(inbox.put)`). The
    /// cleanup runs when the stream ends, matching `finally: c.questions.unwatch(inbox.put)`.
    pub fn subscribe_hello(&self, after: Option<u64>) -> (crate::sse::Subscription, Value) {
        let _gate = lock_or_recover(&self.question_gate);
        let log = Arc::clone(&self.log);
        let hook: Option<Box<dyn FnOnce() -> Box<dyn FnOnce() + Send + Sync> + Send>> =
            self.questions.get().cloned().map(|questions| {
                let hook: Box<dyn FnOnce() -> Box<dyn FnOnce() + Send + Sync> + Send> = Box::new(move || {
                    let session = Arc::clone(&log);
                    let notify = Arc::new(move |event: Value| session.broadcast(event));
                    let id = questions.watch(notify);
                    Box::new(move || questions.unwatch(id))
                });
                hook
            });
        self.log.subscribe_hello_with(after, hook)
    }

    pub fn subscribe(&self, after: Option<u64>) -> crate::sse::Subscription {
        self.subscribe_hello(after).0
    }

    /// `questions.finish_turn` (0.2.1): serialized against a stream subscribing (so a new form cannot miss the
    /// check that ends its turn) and called on every exit of a turn.
    pub fn finish_question_turn(&self, success: bool) {
        let _gate = lock_or_recover(&self.question_gate);
        if let Some(questions) = self.questions.get() {
            questions.finish_turn(success);
        }
    }

    /// `self.asked_at`: when the person last sent a message that started a turn (`Hub.listed_sessions`).
    pub fn asked_at(&self) -> f64 {
        self.lock_runtime().asked_at
    }

    /// `self.elsewhere`: another Freehand process was running this session at the last look.
    pub fn elsewhere(&self) -> bool {
        self.elsewhere.load(Ordering::SeqCst)
    }
}
