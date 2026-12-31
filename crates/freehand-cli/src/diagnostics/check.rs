//! `freehand check`: the live connectivity check (`cli.cmd_check`), from `diagnostics.rs`.

use super::*;

/// `cli.CHECK_MODEL`: live checks use this model by default, not the benchmark model (gpt-6-astra).
const CHECK_MODEL: &str = "gpt-6.1-sol";

/// `cli.CHECK_MODEL`: the tiny task the check run sends; it makes the model call `bash` and read a token file.
const CHECK_TASK: &str = "This is a connectivity check of the Freehand harness. Call the bash tool with command \
                          'echo freehand-check && cat check_token.txt' right now, then reply with its output.";

/// `cli.CHECK_MODEL`: the mark and the running verdict of one check line.
fn check_report(out: &mut dyn Write, ok: &mut bool, passed: bool, text: &str) {
    *ok = *ok && passed;
    let _ = writeln!(out, "  {} {text}", if passed { "✓" } else { "✗" });
}

/// `_tool_outputs` (`cli._tool_outputs`): the text each tool result carried, per provider transcript shape.
fn tool_outputs(items: &[Value], prov_name: &str) -> Vec<String> {
    if prov_name == freehand_providers::RESPONSES {
        return items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .map(|item| py_str(item.get("output").unwrap_or(&Value::Null)))
            .collect();
    }
    if prov_name == freehand_providers::ANTHROPIC {
        return items
            .iter()
            .filter(|item| item.get("role").and_then(Value::as_str) == Some("user"))
            .filter_map(|item| item.get("content").and_then(Value::as_array))
            .flat_map(|content| content.iter())
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
            .map(|block| py_str(block.get("content").unwrap_or(&Value::Null)))
            .collect();
    }
    items
        .iter()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|item| py_str(item.get("content").unwrap_or(&Value::Null)))
        .collect()
}

/// `reasoning_round_trip` (`cli.reasoning_round_trip`): ask for a reasoning item, send its encrypted content back with the
/// answer, and require the second streamed reply to complete. The heads-up is a plain `reqwest` call because this
/// is the diagnostic command, not the agent's request pipeline: it must not create a session or a call trace.
async fn reasoning_round_trip(token: &str, model: &str, api_base: &str) -> Result<(bool, String), String> {
    let url = format!("{}/responses", api_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|error| format!("could not build the check client: {error}"))?;

    let user = |text: &str| {
        serde_json::json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}]
        })
    };
    let call = |items: Value| {
        let client = client.clone();
        let url = url.clone();
        let token = token.to_string();
        let model = model.to_string();
        async move {
            let body = serde_json::json!({
                "model": model,
                "instructions": "You are a careful assistant.",
                "store": false,
                "stream": true,
                "reasoning": {"effort": "high"},
                "include": ["reasoning.encrypted_content"],
                "input": items
            });
            let response = client
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Authorization", format!("Bearer {token}"))
                .header("User-Agent", freehand_providers::transport::USER_AGENT)
                .json(&body)
                .send()
                .await
                .map_err(|error| format!("the reasoning check request failed: {error}"))?;
            let status = response.status();
            let bytes = response
                .bytes()
                .await
                .map_err(|error| format!("the reasoning check reply could not be read: {error}"))?;
            if !status.is_success() {
                return Err(format!(
                    "the reasoning check failed with HTTP {}: {}",
                    status.as_u16(),
                    String::from_utf8_lossy(&bytes)
                ));
            }
            let text = String::from_utf8_lossy(&bytes);
            let events = freehand_providers::sse::iter_sse(&text);
            freehand_providers::responses_stream::assemble(events.into_iter())
                .map_err(|error| format!("the reasoning check stream failed: {error}"))
        }
    };

    let task = "A train leaves at 09:47 and arrives at 14:12; a second leg takes 2h55m after a 38-minute wait. \
                At what time does the trip end? Answer with the time only.";
    let items = vec![user(task)];
    let first = call(serde_json::json!(items.clone())).await?;
    let kept: Vec<Value> = first
        .items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
        .filter_map(|item| {
            let encrypted = item.get("encrypted_content")?;
            let mut keep = Map::new();
            for key in ["type", "id", "summary", "encrypted_content"] {
                if let Some(value) = item.get(key) {
                    keep.insert(key.to_string(), value.clone());
                }
            }
            // `{"type": …, "encrypted_content": …}` is the only required shape; keep the rest when present.
            keep.get("type")?;
            keep.insert("encrypted_content".into(), encrypted.clone());
            Some(Value::Object(keep))
        })
        .collect();
    if kept.is_empty() {
        return Ok((false, "no encrypted reasoning item was returned".to_string()));
    }
    let answer: Vec<Value> = first
        .items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .map(|item| {
            serde_json::json!({
                "type": "message",
                "role": "assistant",
                "content": item.get("content").cloned().unwrap_or(Value::Array(Vec::new()))
            })
        })
        .collect();
    let mut second_items = items;
    second_items.extend(kept.iter().cloned());
    second_items.extend(answer);
    second_items.push(user("Add 1 hour 5 minutes to that. Time only."));
    let second = call(serde_json::json!(second_items)).await?;
    Ok((
        second.status.as_deref() == Some("completed"),
        format!("{} item(s) returned and accepted on the next request", kept.len()),
    ))
}

/// `freehand check [service]` (`cli.reasoning_round_trip`): a live check of a provider or the ChatGPT sign-in — model list, then a
/// tiny agent run that streams, calls `bash`, carries the harness status across requests, and finishes.
///
/// This is upstream's command, not the offline file validation an earlier build used (`doctor` is the offline one).
/// The one branch not ported is the ChatGPT plan's `encrypted reasoning round trip`, which needs two hand-built
/// `/responses` SSE calls; it reports `✗ … not implemented` instead of claiming a pass.
pub async fn check(args: CheckArgs) -> Result<i32, String> {
    let service = args.service.as_deref().unwrap_or("");
    let mut out = std::io::stdout();
    let mut ok = true;

    let mut preset: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    if let Some(entry) = crate::service::preset(service) {
        preset.insert("provider".to_string(), entry.provider.to_string());
        if let Some(env) = entry.api_key_env {
            preset.insert("api_key_env".to_string(), env.to_string());
        }
        if let Some(base) = entry.api_base {
            preset.insert("api_base".to_string(), base.to_string());
        }
        if let Some(model) = entry.model {
            preset.insert("model".to_string(), model.to_string());
        }
        if let Some(auth) = entry.auth {
            preset.insert("auth".to_string(), auth.to_string());
        }
    }
    match crate::service::service_settings(service, None, None) {
        Ok(extra) => preset.extend(extra),
        Err(problem) => {
            // `cli._tool_outputs`: an Azure resource (or any open place) can only be named by the person.
            if args.api_base.is_none() {
                eprintln!("{problem} Pass --api-base with the service's address.");
                return Ok(2);
            }
            preset.remove("api_base");
        }
    }

    let mut overrides = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            overrides.insert(key.to_string(), Value::String(value));
        }
    };
    put(
        "provider",
        args.provider.clone().or_else(|| preset.get("provider").cloned()),
    );
    put(
        "api_base",
        args.api_base.clone().or_else(|| preset.get("api_base").cloned()),
    );
    put(
        "api_key_env",
        args.api_key_env.clone().or_else(|| preset.get("api_key_env").cloned()),
    );
    put("model", args.model.clone().or_else(|| preset.get("model").cloned()));

    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let settings = headless_settings();
    let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
    let cfg = crate::headless::new_config(&cwd, false, &overrides, &settings, trusted);
    let prov_name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let store = Store::new();
    let account = store.active().map_err(|error| error.to_string())?;
    let responses_base = freehand_providers::provider::Provider::parse(freehand_providers::RESPONSES)
        .map(|provider| provider.api_base().trim_end_matches('/').to_string())
        .unwrap_or_default();
    let use_chatgpt = prov_name == freehand_providers::RESPONSES
        && py_str(cfg.get(k::API_BASE).unwrap_or(&Value::Null)).trim_end_matches('/') == responses_base
        && account
            .as_ref()
            .map(|account| py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)))
            .unwrap_or(false)
        && !overrides.contains_key("api_key_env");

    let mut chatgpt_token: Option<String> = None;
    let model = args.model.clone();
    let (run_cfg, model): (Map<String, Value>, String) = if use_chatgpt {
        let account = account.as_ref().expect("use_chatgpt implies an account");
        let _ = writeln!(
            out,
            "Freehand {PRODUCT_VERSION} check: Sign in with ChatGPT as {}",
            who(account)
        );
        let _ = writeln!(out, "  {}", crate::auth::plan_line());
        let _ = writeln!(out, "  This sends a few small requests on your ChatGPT plan.");
        let token = match store.access_token(false) {
            Ok(token) => token,
            Err(error) => {
                check_report(&mut out, &mut ok, false, &format!("listing models failed: {error}"));
                return Ok(1);
            }
        };
        chatgpt_token = Some(token.clone());
        let listed = match crate::auth::list_models(&token, &responses_base, freehand_providers::RESPONSES) {
            Ok(listed) => listed,
            Err(error) => {
                check_report(
                    &mut out,
                    &mut ok,
                    false,
                    &format!("listing models failed: {}", crate::auth::discovery_message(&error)),
                );
                return Ok(1);
            }
        };
        let slugs: Vec<String> = listed.into_iter().map(|model| model.slug).collect();
        check_report(
            &mut out,
            &mut ok,
            !slugs.is_empty(),
            &format!(
                "{} models available: {}",
                slugs.len(),
                if slugs.is_empty() {
                    "none".to_string()
                } else {
                    slugs.iter().take(12).cloned().collect::<Vec<_>>().join(", ")
                }
            ),
        );
        let model = model.unwrap_or_else(|| {
            if slugs.iter().any(|slug| slug == CHECK_MODEL) {
                CHECK_MODEL.to_string()
            } else {
                slugs.first().cloned().unwrap_or_default()
            }
        });
        if model.is_empty() {
            return Ok(1);
        }
        let mut run_cfg = Map::new();
        run_cfg.insert("model".into(), Value::String(model.clone()));
        run_cfg.insert("reasoning_effort".into(), Value::String(args.effort.clone()));
        run_cfg.insert("auth".into(), Value::String("chatgpt".into()));
        run_cfg.insert("max_turns".into(), Value::from(6));
        (run_cfg, model)
    } else {
        if let Some(problem) = credentials_problem(&cfg, &store) {
            eprintln!("{problem}");
            return Ok(1);
        }
        let base = py_str(cfg.get(k::API_BASE).unwrap_or(&Value::Null));
        let env = py_str(cfg.get(k::API_KEY_ENV).unwrap_or(&Value::Null));
        let key = match resolved_key(&cfg, &env) {
            Ok(key) => key,
            Err(message) => {
                eprintln!("{message}");
                return Ok(1);
            }
        };
        let _ = writeln!(out, "Freehand {PRODUCT_VERSION} check: {prov_name} at {base}");
        let mut slugs: Vec<String> = Vec::new();
        let listed = if prov_name == crate::copilot::PROVIDER {
            // `cli.cmd_check`: the bridge's list, and the display status it carries remembered for `status`.
            let home = paths::home();
            match crate::copilot::invoke(&home, "models", None, crate::copilot::DEFAULT_TIMEOUT) {
                Ok(result) => {
                    crate::copilot::remember(&home, result.get("status").unwrap_or(&Value::Null));
                    result
                        .get("models")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|model| {
                            let slug = model.get("slug")?.as_str()?.to_string();
                            Some(crate::auth::ModelEntry {
                                slug: slug.clone(),
                                name: slug,
                            })
                        })
                        .collect::<Vec<_>>()
                }
                Err(error) => {
                    let _ = writeln!(out, "  · model list skipped ({error})");
                    Vec::new()
                }
            }
        } else {
            match crate::auth::list_models(key.as_deref().unwrap_or(""), &base, &prov_name) {
                Ok(listed) => listed,
                Err(error) => {
                    let _ = writeln!(
                        out,
                        "  · model list skipped ({})",
                        crate::auth::discovery_message(&error)
                    );
                    Vec::new()
                }
            }
        };
        slugs.extend(listed.into_iter().map(|model| model.slug));
        check_report(
            &mut out,
            &mut ok,
            !slugs.is_empty(),
            &format!(
                "{} models listed (sample: {})",
                slugs.len(),
                if slugs.is_empty() {
                    "none".to_string()
                } else {
                    slugs.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
                }
            ),
        );
        let configured = py_str(cfg.get(k::MODEL).unwrap_or(&Value::Null));
        let model = model.unwrap_or_else(|| {
            if configured.is_empty() {
                slugs.first().cloned().unwrap_or_default()
            } else {
                configured
            }
        });
        if model.is_empty() {
            eprintln!("Pass --model MODEL (none configured and model list returned none).");
            return Ok(1);
        }
        let mut run_cfg = cfg.clone();
        run_cfg.insert("model".into(), Value::String(model.clone()));
        run_cfg.insert("reasoning_effort".into(), Value::String(args.effort.clone()));
        run_cfg.insert("max_turns".into(), Value::from(6));
        (run_cfg, model)
    };

    let _ = writeln!(out, "  model for the run: {model} (reasoning effort {})", args.effort);

    // `cli.cmd_check`: a throwaway session and work directory; the task makes the model read a file through bash.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("freehand-check-{}-{nanos}", std::process::id()));
    let sdir = root.join("session");
    let work = root.join("work");
    let setup = (|| -> Result<(), String> {
        fs::create_dir_all(&sdir).map_err(|error| format!("could not create the check session: {error}"))?;
        fs::create_dir_all(&work).map_err(|error| format!("could not create the check workdir: {error}"))?;
        fs::write(work.join("check_token.txt"), "ok\n")
            .map_err(|error| format!("could not write the check token: {error}"))?;
        fs::write(sdir.join("prompt.md"), freehand_core::prompt::TEMPLATE)
            .map_err(|error| format!("could not write prompt.md: {error}"))?;
        let task = format!("{}{CHECK_TASK}\n", crate::headless::context_block(&work, 40000, false));
        fs::write(sdir.join("task.md"), task).map_err(|error| format!("could not write task.md: {error}"))?;
        let mut config = run_cfg.clone();
        config.insert("workdir".into(), Value::String(path_text(&work)));
        fs::write(
            sdir.join("config.json"),
            serde_json::to_string(&Value::Object(config)).unwrap_or_default(),
        )
        .map_err(|error| format!("could not write the check config: {error}"))?;
        Ok(())
    })();
    if let Err(message) = setup {
        eprintln!("{message}");
        let _ = fs::remove_dir_all(&root);
        return Ok(1);
    }
    let run = crate::headless::run_check_agent(&sdir).await;
    let _ = fs::remove_dir_all(&root);
    let run = match run {
        Ok(run) => run,
        Err(message) => {
            eprintln!("{message}");
            return Ok(1);
        }
    };
    let rc = run.exit_code;
    let done = run.meta.get("status").and_then(Value::as_str) == Some("done");
    let model_calls = run.meta.get("model_calls").and_then(Value::as_u64).unwrap_or(0);
    let status = py_str(run.meta.get("status").unwrap_or(&Value::Null));
    let suffix = if done {
        String::new()
    } else {
        format!(
            " — {}",
            py_str(run.meta.get("finish_summary").unwrap_or(&Value::Null))
                .chars()
                .take(600)
                .collect::<String>()
        )
    };
    check_report(
        &mut out,
        &mut ok,
        done,
        &format!("agent run: status {status} after {model_calls} model calls{suffix}"),
    );
    let completed = run
        .events
        .get(EventKind::ResponseCompleted.as_str())
        .copied()
        .unwrap_or(0);
    let output_items = run
        .events
        .get(EventKind::ResponseOutputItemDone.as_str())
        .copied()
        .unwrap_or(0);
    let total: u64 = run.events.values().sum();
    check_report(
        &mut out,
        &mut ok,
        completed >= 1 && output_items >= 1,
        &format!("streaming: {completed} completed responses, {total} events"),
    );
    let outputs = tool_outputs(&run.items, &prov_name);
    check_report(
        &mut out,
        &mut ok,
        outputs.iter().any(|output| output.contains("freehand-check")),
        "function tool call (bash) accepted and executed",
    );
    if use_chatgpt {
        // `cli.reasoning_round_trip.call`: two direct `/responses` calls; the second must accept the first call's encrypted reasoning.
        let round_trip = match chatgpt_token.as_deref() {
            Some(token) => reasoning_round_trip(token, &model, &responses_base).await,
            None => Err("no ChatGPT access token is available".to_string()),
        };
        match round_trip {
            Ok((passed, detail)) => check_report(
                &mut out,
                &mut ok,
                passed,
                &format!("encrypted reasoning round trip: {detail}"),
            ),
            Err(error) => check_report(
                &mut out,
                &mut ok,
                false,
                &format!("encrypted reasoning round trip failed: {error}"),
            ),
        }
        let developer = run
            .items
            .iter()
            .filter(|item| item.get("role").and_then(Value::as_str) == Some("developer"))
            .count();
        check_report(
            &mut out,
            &mut ok,
            developer > 0 && done && model_calls >= 2,
            &format!("developer-role status messages accepted ({developer} in the transcript)"),
        );
    } else {
        check_report(
            &mut out,
            &mut ok,
            done && model_calls >= 2,
            &format!("multi-turn tool + status round trip accepted ({model_calls} model calls)"),
        );
    }
    let meta = &run.meta;
    let _ = writeln!(
        out,
        "  tokens: input {} (cached {}), output {}",
        thousands_u64(meta.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)),
        thousands_u64(meta.get("cached_tokens").and_then(Value::as_u64).unwrap_or(0)),
        thousands_u64(meta.get("output_tokens").and_then(Value::as_u64).unwrap_or(0)),
    );
    let _ = writeln!(
        out,
        "{}",
        if ok && rc == 0 {
            "All checks passed."
        } else {
            "Some checks failed."
        }
    );
    Ok(if ok && rc == 0 { 0 } else { 1 })
}

/// The settings `check` builds its config from; the CLI's own reader, so the two commands cannot drift.
fn headless_settings() -> Map<String, Value> {
    crate::headless::load_settings()
}

/// The API key this config would send: the explicit `api_key_env` first, then the provider's own variable, validated
/// like `providers.request_key`.
fn resolved_key(cfg: &Map<String, Value>, env: &str) -> Result<Option<String>, String> {
    let provider = freehand_providers::provider::Provider::parse(
        cfg.get(k::PROVIDER)
            .and_then(Value::as_str)
            .unwrap_or(freehand_providers::RESPONSES),
    )
    .unwrap_or(freehand_providers::provider::Provider::Responses);
    let name = if env.is_empty() {
        freehand_session::presets::key_env(
            cfg,
            cfg.get(k::PROVIDER)
                .and_then(Value::as_str)
                .unwrap_or(freehand_providers::RESPONSES),
        )
        .unwrap_or_default()
    } else {
        env.to_string()
    };
    if name.is_empty() {
        return Ok(None);
    }
    let store = Store::new();
    let key = crate::auth::resolve_api_key(&store, provider, None, Some(&name));
    crate::auth::validate_api_key(key, &name)
}

/// `f"{n:,}"`.
fn thousands_u64(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `str(path)` as Python spells it: no `\\?\` prefix (see `freehand-session`'s reader for the same rule).
fn path_text(path: &Path) -> String {
    path.to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// `acct.get("email") or acct["subject"]` (`cli.remote_sign_in`).
fn who(account: &Value) -> String {
    match account.get("email") {
        Some(email) if py_truthy(email) => py_str(email),
        _ => account
            .get("subject")
            .map(py_str)
            .unwrap_or_else(|| "(unknown)".to_string()),
    }
}
