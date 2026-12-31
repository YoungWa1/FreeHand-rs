//! `tool_bash` execution and cache keep-alive handling.
//!
//! Moved out of `turn.rs` unchanged.

use super::*;

/// `tool_bash` (`agent.Agent.tool_bash`) minus the two hooks, whose injection points are in the control plane.
///
/// The two knobs upstream reads from the config are read here and passed down: `shell_environment_policy` and
/// `tool_output_max_chars` (`agent.Agent.tool_bash`, `1555`).
pub(super) async fn run_bash(ctx: &mut TurnCtx<'_>, args: &Value, k: usize) -> Result<String, bash::BashFailure> {
    // `agent.Agent.tool_bash`: `while gate is not None and not gate.wait(0.2): self._check_cancel()`. The wait is the
    // first thing `tool_bash` does — before the command is even read — so no command can start before the snapshot
    // it could be undone to exists. A cancel during the wait raises `Cancelled` upstream (`agent.Agent.tool_bash`)
    // instead of being answered as a tool error, which is the [`bash::BashFailure::Cancelled`] path here: the turn
    // ends cancelled and **the command never runs**.
    if let Some(gate) = ctx.io.tools_gate.clone() {
        if !wait_for_tools_gate(ctx, &gate).await {
            return Err(bash::BashFailure::Cancelled);
        }
    }

    let command = args.get("command").and_then(Value::as_str).unwrap_or("").to_string();

    // `agent.Agent.compact_context`: two validation errors come back as tool text, not as a failed turn.
    let raw_timeout = match args.get("timeout_s") {
        Some(value) if !value.is_null() => value.clone(),
        _ => ctx
            .env
            .cfg
            .get("bash_timeout_s")
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| json!(120)),
    };
    let timeout = match int_float(&raw_timeout) {
        Some(seconds) => seconds,
        None => {
            return Ok(format!(
                "bash: timeout_s must be a number of seconds, got {}; the command was not run",
                truncate_chars(&jsonpy::dumps(&raw_timeout), 200)
            ))
        }
    };
    if !(1..=86_400).contains(&timeout) {
        return Ok(format!(
            "bash: timeout_s must be between 1 and 86400 seconds, got {timeout}; the command was not run"
        ));
    }

    // `agent.Agent.tool_bash`: before the shell is started, a configured `pre_bash` hook may refuse the command.
    // Its reason is the source's text (`bash: blocked by hook: …`) and is answered as tool output, not a failed turn.
    // `agent.Agent.tool_bash`: before the shell is started, a configured `pre_bash` hook may refuse the command.
    // Hooks spawn a child and wait on it (up to their timeout); run them on the blocking pool so they do not
    // stall the async runtime thread (F84).
    if let Some(hooks) = ctx.io.hooks.as_ref() {
        let hooks = Arc::clone(hooks);
        let hook_command = command.clone();
        let reason = tokio::task::spawn_blocking(move || hooks.pre_bash(&hook_command))
            .await
            .ok()
            .flatten();
        if let Some(reason) = reason {
            return Ok(format!("bash: blocked by hook: {reason}"));
        }
    }

    let cwd = workdir(ctx);
    let outfile = out_path(ctx, k);
    if let Some(parent) = outfile.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            bash::BashFailure::Tool(format!(
                "bash: the tool call failed (cannot create {}: {error})",
                parent.display()
            ))
        })?;
    }
    let token = ctx.io.cancel.clone().unwrap_or_default();
    let options = bash::BashOptions {
        env_policy: ctx
            .env
            .cfg
            .get("shell_environment_policy")
            .filter(|value| !value.is_null()),
        session: ctx.env.dir,
        // `int(self.cfg.get(k::TOOL_OUTPUT_MAX_CHARS) or 40000)` (`agent.Agent.tool_bash`): a zero or missing budget means
        // the default, and the signature carries no negative length.
        max_chars: ctx
            .env
            .cfg
            .get("tool_output_max_chars")
            .and_then(int_float)
            .filter(|value| *value > 0)
            .map(|value| value as usize)
            .unwrap_or(bash::DEFAULT_OUTPUT_MAX_CHARS),
    };
    let mut keepalive_events: Vec<KeepaliveEvent> = Vec::new();
    let outcome = {
        let client = ctx.env.client;
        let cfg_ka = ctx.env.cfg.clone();
        let model_ka = freehand_core::py::py_str(cfg_ka.get("model").unwrap_or(&Value::Null));
        let interval = keepalive_interval(&cfg_ka);
        let last_tokens = ctx.state.keepalive_tokens;
        let rates = interval
            .and_then(|_| keepalive_rates(&cfg_ka, &model_ka, meta_u64(ctx.state.meta, meta::LAST_CONTEXT_TOKENS)));
        let max_refreshes = match cfg_ka.get("cache_keepalive_max") {
            Some(Value::Number(number)) => number.as_i64().unwrap_or(200).max(0) as usize,
            _ => 200usize,
        };
        let mut wire = ctx.state.keepalive_wire.clone();
        let mut start = ctx.state.keepalive_t0;
        let mut cost_now = meta_f64(ctx.state.meta, meta::COST_USD);
        let stop_at = cost_now + last_tokens as f64 * rates.map(|(read, write)| write - read).unwrap_or(0.0);
        let budget = cfg_ka.get("max_cost_usd").and_then(Value::as_f64);
        let mut refreshes = 0usize;
        let run = bash::run(
            &command,
            &cwd,
            &outfile,
            Duration::from_secs(timeout as u64),
            token.clone(),
            &options,
        );
        tokio::pin!(run);
        let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout as f64);
        'keep: loop {
            let can_refresh =
                interval.is_some() && rates.is_some() && wire.is_some() && start.is_some() && refreshes < max_refreshes;
            if !can_refresh {
                break 'keep run.await;
            }
            let (Some(interval_s), Some((read, _)), Some(start_at)) = (interval, rates, start) else {
                break 'keep run.await;
            };
            let due = start_at + interval_s - now(ctx);
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if Duration::from_secs_f64(due.max(0.0)) >= remaining {
                break 'keep run.await;
            }
            if due > 0.0 {
                tokio::select! {
                    result = &mut run => break 'keep result,
                    _ = tokio::time::sleep(Duration::from_secs_f64(due)) => {}
                }
            }
            let now_s = now(ctx);
            let after = cost_now + last_tokens as f64 * read;
            if after >= stop_at || budget.is_some_and(|limit| after > limit) {
                break 'keep run.await;
            }
            if now_s - start_at >= 300.0 || token.is_cancelled() {
                break 'keep run.await;
            }
            let Some(request_wire) = wire.clone() else {
                break 'keep run.await;
            };
            let mut refresh = Box::pin(client.cache_keepalive(&request_wire));
            let result = tokio::select! {
                result = &mut run => break 'keep result,
                result = &mut refresh => result,
            };
            refreshes += 1;
            match result {
                Ok(usage) => {
                    let reported = ReportedUsage::from_wire(usage.as_object());
                    let (cost, known) = usage_cost(&cfg_ka, &model_ka, &reported, usage.as_object());
                    if known {
                        cost_now += cost;
                    }
                    let hit =
                        reported.cached.max(0) as u64 >= last_tokens && reported.written == 0 && reported.output == 0;
                    keepalive_events.push(KeepaliveEvent::Ok {
                        usage,
                        hit,
                        cost,
                        known,
                    });
                    if !hit {
                        wire = None;
                    }
                    start = Some(now(ctx));
                }
                Err(failure) => {
                    let status = if failure.status == 0 {
                        None
                    } else {
                        Some(failure.status)
                    };
                    keepalive_events.push(KeepaliveEvent::Failed { status });
                    wire = None;
                }
            }
        }
    };
    for event in keepalive_events {
        apply_keepalive(ctx, event);
    }
    // 0.2.2.3: keep-alive state outlives this command. A hit refreshed `keepalive_t0` in `apply_keepalive`; a miss or
    // failure cleared it there. It is cleared when the next model call begins (`call_model_with`).
    let outcome = outcome?;

    // `agent.Agent.tool_bash`: observational, after the command has finished; a hook failure never fails the turn.
    if let Some(hooks) = ctx.io.hooks.as_ref() {
        let hooks = Arc::clone(hooks);
        let hook_command = command.clone();
        let (rc, duration_s) = (outcome.rc, outcome.duration_s);
        let _ = tokio::task::spawn_blocking(move || hooks.post_bash(&hook_command, rc, duration_s)).await;
    }

    // `agent.Agent.tool_bash`: the counter and the journal line live inside `tool_bash`.
    bump(ctx.state.meta, meta::BASH_CALLS, 1);
    journal_event(
        ctx,
        "tool_result",
        json!({
            "tool": "bash",
            "exit_code": outcome.rc,
            "killed": outcome.killed,
            // `round(dur, 1)`: ties to even on the exact decimal expansion, like Python's `round(x, 1)`.
            "duration_s": round1(outcome.duration_s),
            "chars": outcome.chars,
            "output": outfile.display().to_string(),
        }),
    );
    Ok(outcome.text)
}
