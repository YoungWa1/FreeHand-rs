//! Tool-call execution for one model reply.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// One tool call, in the exact order of `agent.Agent.run_turn`.
///
/// `tool_calls` moves before the journal so a crash mid-command still shows the call was made. `bash_calls` is not
/// touched here: it belongs to `tool_bash` and only counts a command that actually produced output
/// (`agent.Agent.run_turn`), which is why a cancelled command is not counted (`docs/06-impl-agentloop.md` §1.5).
pub(super) async fn run_one_call(
    ctx: &mut TurnCtx<'_>,
    call: &Value,
    k: usize,
    subtask: Option<tokio::task::JoinHandle<Result<String, String>>>,
) -> Result<(), RunErr> {
    let name = call.get(ik::NAME).and_then(Value::as_str).unwrap_or("").to_string();
    let (args, invalid) = match parse_arguments(call.get(ik::ARGUMENTS)) {
        Ok(args) => {
            let invalid = call
                .get("invalid")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| invalid_arguments(&name, &args))
                .or_else(|| {
                    if name == "subtask" && crate::subtask::enabled() {
                        let ok = args
                            .get("task")
                            .and_then(Value::as_str)
                            .is_some_and(|task| !task.trim().is_empty());
                        (!ok).then(|| "subtask: missing or invalid argument task; nothing was run".to_string())
                    } else {
                        None
                    }
                });
            (args, invalid)
        }
        Err(error) => (
            json!({}),
            Some(format!("{name}: arguments are not valid JSON ({error})")),
        ),
    };

    bump(ctx.state.meta, meta::TOOL_CALLS, 1);
    journal_event(ctx, "tool_call", json!({"tool": name, "args": jsonpy::dumps(&args)}));

    let out_path = if name == "bash" && invalid.is_none() {
        Some(out_path(ctx, k))
    } else {
        None
    };
    observe(
        ctx,
        "tool_start",
        json!({
            "name": name,
            "args": args,
            "output": out_path.as_ref().map(|path| path.display().to_string()),
        }),
    );

    let result = match invalid {
        Some(text) => text,
        None if name == "bash" => match run_bash(ctx, &args, k).await {
            Ok(text) => text,
            Err(bash::BashFailure::Cancelled) => {
                // Tell the interface the running step is stopped before the turn ends cancelled: without it the
                // server black-box still thinks a tool is live (F85).
                observe(
                    ctx,
                    "tool_end",
                    json!({"name": name, "args": args, "result": "", "stopped": true}),
                );
                return Err(RunErr::Cancelled);
            }
            // `agent.Agent.run_turn`: a tool that raises is the model's to see, not a crash — the error text becomes
            // the result and the turn goes on.
            Err(bash::BashFailure::Tool(message)) => {
                journal_event(
                    ctx,
                    "tool_error",
                    json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                );
                message
            }
        },
        None if name == "subtask" => match (crate::subtask::enabled(), subtask) {
            (false, _) => "unknown tool subtask".to_string(),
            (true, Some(handle)) => match handle.await {
                Ok(Ok(text)) => text,
                Ok(Err(message)) => {
                    if ctx.io.cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return Err(RunErr::Cancelled);
                    }
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                    );
                    message
                }
                Err(error) => {
                    let message = format!("subtask task failed: {error}");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&message, 3000)}),
                    );
                    message
                }
            },
            (true, None) => "subtask: the sub-agent could not be started".to_string(),
        },
        // `agent.Agent.run_turn` (0.2.0): the interactive host's tool. A headless run, or a host that installed no
        // `Questions`, answers exactly as it did before the tool existed: `unknown tool request_user_input`.
        None if name == "request_user_input"
            && ctx.io.interactive
            && ctx.io.user_input.is_some()
            && matches!(ctx.env.cfg.get("request_user_input"), None | Some(Value::Bool(true))) =>
        {
            let questions = Arc::clone(ctx.io.user_input.as_ref().expect("checked above"));
            let question_args = args.clone();
            let cancel = ctx.io.cancel.clone();
            // `self._check_cancel`: the stop button is a question, so the blocked call can keep asking it.
            let cancelled: Arc<dyn Fn() -> bool + Send + Sync> =
                Arc::new(move || cancel.as_ref().is_some_and(|token| token.is_cancelled()));
            let checked = Arc::clone(&cancelled);
            // A `wait` call blocks until a person answers, so it never runs on the runtime's thread.
            let outcome = tokio::task::spawn_blocking(move || questions.call(&question_args, &*checked)).await;
            match outcome {
                Ok(Ok(result)) => {
                    journal_event(ctx, "tool_result", json!({"tool": name, "result": result}));
                    result
                }
                Ok(Err(crate::questions::QuestionError::Cancelled)) => {
                    observe(
                        ctx,
                        "tool_end",
                        json!({"name": name, "args": args, "result": "", "stopped": true}),
                    );
                    return Err(RunErr::Cancelled);
                }
                // `agent.Agent.run_turn`: a tool that raises is the model's to see, not a crash.
                Ok(Err(crate::questions::QuestionError::Invalid(message))) => {
                    let text = format!("{name}: the tool call failed (ValueError: {message})");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&text, 3000)}),
                    );
                    text
                }
                Err(error) => {
                    let text = format!("{name}: the tool call failed (RuntimeError: {error})");
                    journal_event(
                        ctx,
                        "tool_error",
                        json!({"tool": name, "error": truncate_chars(&text, 3000)}),
                    );
                    text
                }
            }
        }
        None => format!("unknown tool {name}"),
    };

    let call_id = call.get(ik::CALL_ID).and_then(Value::as_str);
    let item = ctx.env.client.tool_result(call_id, &result);
    if ctx.state.store.edited_pending {
        // An earlier tool in this batch edited the transcript: the result joins what a rejected edit keeps.
        let mut tail = edit_tail(ctx.state.meta);
        tail.push(item.clone());
        set_edit_tail(ctx.state.meta, Some(&tail));
    }
    ctx.state.store.items.push(item);
    save_mid_turn(ctx)?; // 0.2.2: and the result, before the next step or a crash
    observe(ctx, "tool_end", json!({"name": name, "args": args, "result": result}));
    Ok(())
}

/// What [`run_tool_calls`] decided.
pub(super) enum ToolPhase {
    /// Every call ran; the turn loop carries on to its teardown.
    Done,
    /// The stop button (or a cancelled tool) ended the turn; the subtask guard already waited for its children.
    Cancelled,
}

/// Run this reply's tool calls one at a time, in the model's order (`agent.Agent.run_turn`).
///
/// Optional subtasks (`FREEHAND_SUBTASKS=1`): every `subtask` call of this reply starts together before the
/// loop records results in the model's order, so sibling subtasks really overlap.
pub(super) async fn run_tool_calls(ctx: &mut TurnCtx<'_>, calls: &[Value]) -> Result<ToolPhase, ModelFailure> {
    // `agent.Agent.run_turn` — tool calls run one at a time, in the order the model asked for them.
    // Optional subtasks (`FREEHAND_SUBTASKS=1`): every `subtask` call of this reply starts together before
    // the loop records results in the model's order, so sibling subtasks really overlap.
    // The guard owns a child token: when a turn returns early (cancel or an error from another tool), the
    // token is cancelled and every spawned task gets to run its own `kill_tree` cleanup before this turn ends.
    let mut subtask_handles = SubtaskGuard::default();
    if crate::subtask::enabled() {
        if let Some(binary) = crate::subtask::resolve_binary() {
            let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(crate::subtask::concurrency()));
            let depth = crate::subtask::depth();
            let cwd = workdir(ctx);
            let cancel = ctx.io.cancel.clone().unwrap_or_default().child_token();
            subtask_handles.cancel = cancel.clone();
            let default_timeout = crate::subtask::default_timeout_s();
            for (index, call) in calls.iter().enumerate() {
                if call.get(ik::NAME).and_then(Value::as_str) != Some("subtask") {
                    continue;
                }
                let Ok(args) = parse_arguments(call.get(ik::ARGUMENTS)) else {
                    continue;
                };
                let Some(task) = args
                    .get("task")
                    .and_then(Value::as_str)
                    .filter(|task| !task.trim().is_empty())
                else {
                    continue;
                };
                let timeout_s = args
                    .get("timeout_s")
                    .and_then(int_float)
                    .filter(|seconds| (1..=3600).contains(seconds))
                    .map(|seconds| seconds as u64)
                    .unwrap_or(default_timeout);
                let cfg = ctx.env.cfg.clone();
                let task = task.to_string();
                let cwd = cwd.clone();
                let cancel = cancel.clone();
                let binary = binary.clone();
                let semaphore = std::sync::Arc::clone(&semaphore);
                let observer = ctx.io.observer.clone();
                let slot = index + 1;
                let progress: Option<std::sync::Arc<dyn Fn(&str, Value) + Send + Sync>> = observer.map(|observer| {
                    std::sync::Arc::new(move |kind: &str, data: Value| {
                        observer(kind, json!({"slot": slot, "data": data}));
                    }) as std::sync::Arc<dyn Fn(&str, Value) + Send + Sync>
                });
                subtask_handles.handles.insert(
                    index,
                    tokio::spawn(async move {
                        crate::subtask::run(
                            &cfg,
                            &task,
                            &cwd,
                            Duration::from_secs(timeout_s),
                            &cancel,
                            semaphore,
                            &binary,
                            depth,
                            index + 1,
                            progress,
                        )
                        .await
                    }),
                );
            }
        }
    }
    for (index, call) in calls.iter().enumerate() {
        if is_cancelled(ctx) {
            subtask_handles.cancel_and_wait().await;
            return Ok(ToolPhase::Cancelled);
        }
        match run_one_call(ctx, call, index + 1, subtask_handles.handles.remove(&index)).await {
            Ok(()) => {}
            Err(RunErr::Cancelled) => {
                subtask_handles.cancel_and_wait().await;
                return Ok(ToolPhase::Cancelled);
            }
            Err(RunErr::Failed(failure)) => {
                subtask_handles.cancel_and_wait().await;
                return Err(failure);
            }
        }
    }

    Ok(ToolPhase::Done)
}
