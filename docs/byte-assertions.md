# 字节断言的分布（codemod 前的测量）

> 由 `tools/measure_byte_assertions.py` 生成。**L4** 是可以安全改成语义比较的部分；**L2** 是磁盘/接口
> 格式契约，改它等于改产品行为，应留给 B 方案第 4 步（放开 L4）单独决定。

| 类别 | 含义 | 条数 |
|---|---|---|
| L4 | JSON 字面量按文本比较（只由缩进/键序决定成败） | 54 |
| L2 | 整文件字节比较（transcript/journal/session/夹具） | 1716 |
| semantic | 已经解析后比较 | 435 |
| other | 其它断言 | 5859 |

## L4：可改语义比较（54 条）

- `freehand-workbench/limits.rs`：9 条（例：L101 `serde_json::to_string(&missing).unwrap(), r#"{"source":"Codex CLI","manage":"htt`）
- `freehand-core/jsonpy.rs`：8 条（例：L271 `dumps(&v), r#"{"a": 1, "b": [1, 2]}"#`）
- `freehand-cli/oauth.rs`：6 条（例：L1329 `error_code(r#"{"error":{"code":"c","type":"t"}}"#), Some("c".to_string())`）
- `freehand-core/text.rs`：6 条（例：L181 `error_detail(r#"{"error": {"message": "boom", "type": "x"}}"#), "boom"`）
- `freehand-agent/turn.rs`：4 条（例：L2751 `!failure( 422, r#"{"error":{"message":"input[0].content is not accepted by this `）
- `freehand-providers/error.rs`：4 条（例：L346 `error_code(r#"{"error":{"code":"insufficient_quota"}}"#).as_deref(), Some("insuf`）
- `freehand-providers/chat_provider.rs`：4 条（例：L464 `error.body(), r#"{"error": {"message": "openai-chat needs api_base, e.g. https:/`）
- `freehand-core/tokens.rs`：3 条（例：L519 `py_json_dumps(&value), r#"{"a": 1, "b": [true, null], "c": "中–→"}"#`）
- `freehand-providers/retry.rs`：2 条（例：L436 `stream_failure_retryable(&StreamFailure::new( Some("server_overloaded".into()), `）
- `freehand-providers/send.rs`：2 条（例：L1943 `payload, r#"{"model": "gpt-6.1", "input": [{"role": "user", "content": "hi"}], "`）
- `freehand-providers/responses_stream.rs`：2 条（例：L315 `failure.message, concat!( "rate_limit_exceeded: ", r#"{"type": "error", "code": `）
- `freehand-agent/failure_text.rs`：1 条（例：L174 `failure_text( &failure(403, r#"{"error":{"message":"nope"}}"#), &cfg, "openai-re`）
- `freehand-providers/google.rs`：1 条（例：L727 `parse_credentials(r#"{"type":"not-a-kind"}"#).is_err()`）
- `freehand-providers/transport_retry.rs`：1 条（例：L385 `request.ends_with(r#"{"model":"m"}"#)`）
- `freehand-providers/ws_socket.rs`：1 条（例：L518 `steer_payload("resp_1", "hi \"there\""), r#"{"type": "response.steer", "previous`）

## L2：格式契约，先不动（1716 条）

- `freehand-server/upstream_server.rs`：279 条（例：L400 `send(&app, request(&fixture, Method::GET, "/api/state")).await.status(), StatusC`）
- `freehand-server/session_routes.rs`：138 条（例：L240 `response.status(), StatusCode::OK`）
- `freehand-server/settings_routes.rs`：136 条（例：L198 `response.status(), StatusCode::OK`）
- `freehand-server/turn_engine.rs`：71 条（例：L409 `!recorded.is_empty(), "the factory must have been called"`）
- `freehand-server/file_routes.rs`：67 条（例：L275 `reply.status, StatusCode::OK`）
- `freehand-server/rewind_actions.rs`：65 条（例：L276 `fixture.index(&session).len(), 2, "initial + the turn's"`）
- `freehand-server/session_actions.rs`：64 条（例：L234 `response.status(), StatusCode::OK`）
- `freehand-server/extras_routes.rs`：63 条（例：L203 `response.status(), StatusCode::OK`）
- `freehand-server/search_routes.rs`：60 条（例：L237 `status, StatusCode::OK, "{body}"`）
- `freehand-server/suggestion.rs`：59 条（例：L362 `response.status(), StatusCode::OK`）
- `freehand-server/misc_routes.rs`：58 条（例：L154 `status, StatusCode::OK`）
- `freehand-server/terminal_routes.rs`：50 条（例：L266 `is_hex32(&id), "uuid4().hex is 32 lowercase hex digits, got {id}"`）
- `freehand-providers/convert.rs`：45 条（例：L105 `actual.is_none(), "{name}: same-format conversion must be None (upstream returns`）
- `freehand-core/parity.rs`：40 条（例：L78 `table.len(), 52, "Python PRICING has 52 models"`）
- `freehand-server/copilot_signin.rs`：34 条（例：L304 `response.status(), StatusCode::OK, "the consent answer is not an error"`）
- `freehand-server/workbench_routes.rs`：31 条（例：L164 `response.status(), StatusCode::OK`）
- `freehand-server/models_catalog.rs`：29 条（例：L272 `status, StatusCode::OK, "{body}"`）
- `freehand-workbench/snapshots.rs`：27 条（例：L149 `output.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out`）
- `freehand-core/harbor_pricing.rs`：19 条（例：L106 `rates().input.to_bits(), float_bits(&prices["input"], "pricing_per_token.input")`）
- `freehand-providers/anthropic_provider.rs`：18 条（例：L80 `cases.len(), 10, "text, tool_use, system_note, 3 effort cases, 4 image cases"`）
- `freehand-providers/chat_provider.rs`：18 条（例：L70 `cases.len(), 18, "6 legacy cases plus R-03 tool parts, 5 R-04 image cases and 6 `）
- `freehand-agent/transcript_store.rs`：17 条（例：L81 `cases.len() >= 8, "the fixture must cover every shape"`）
- `freehand-cli/credentials.rs`：17 条（例：L281 `String::from_utf8(err).unwrap(), "No key given; nothing was saved.\n"`）
- `freehand-core/modelmetadata.rs`：17 条（例：L72 `source.contains("modelmetadata.py"), "unexpected fixture source: {source}"`）
- `freehand-server/workbench_get.rs`：17 条（例：L105 `response.status(), StatusCode::OK`）
- `freehand-session/derived.rs`：17 条（例：L81 `presets::DEFAULT_MODEL, constants["default_model"].as_str().unwrap()`）
- `freehand-session/session_store.rs`：16 条（例：L277 `time.stamp(), case["stamp"].as_str().unwrap()`）
- `freehand-workbench/catalog.rs`：16 条（例：L185 `slugs.len(), 16, "{slugs:?}"`）
- `freehand-workbench/workbench_post.rs`：14 条（例：L242 `output.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&output.s`）
- `freehand-server/google_settings.rs`：13 条（例：L191 `response.status(), StatusCode::OK`）
- `freehand-agent/journal.rs`：12 条（例：L103 `events.len(), 27, "fixture should cover every call site"`）
- `freehand-agent/statusline.rs`：11 条（例：L55 `got, want, "\n{what} byte mismatch (case {case_name})\n expected: {want:?}\n act`）
- `freehand-providers/responses_request.rs`：11 条（例：L66 `cases.len() >= 2, "at least the default and the request_extra cases"`）
- `freehand-cli/web_command.rs`：9 条（例：L286 `output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr)`）
- `freehand-providers/cleanup.rs`：9 条（例：L80 `selected.len() >= 5, "digest coverage"`）
- `freehand-server/workbench_post.rs`：9 条（例：L99 `response.status(), StatusCode::BAD_REQUEST, "{body}"`）
- `freehand-agent/compaction.rs`：8 条（例：L80 `cases.len() >= 12, "fixture should cover scalars, images, skipped keys, nesting `）
- `freehand-agent/headless_parity.rs`：8 条（例：L252 `meta.get("transcript_sha").and_then(Value::as_str), Some(sha256_hex(&transcript)`）
- `freehand-providers/anthropic_cache.rs`：8 条（例：L68 `cache_points(&ends, &messages), expected, "cache_points diverged for {:?}", name`）
- `freehand-agent/bash_tool.rs`：7 条（例：L276 `read.contains(&format!("…[{omitted} bytes omitted here; full output: ")), "marke`）
- `freehand-cli/four_entry_smoke.rs`：7 条（例：L347 `output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr)`）
- `freehand-tui/golden.rs`：7 条（例：L84 `checked >= 6, "at least six golden fixtures, found {checked}"`）
- `freehand-workbench/export.rs`：7 条（例：L153 `actual, want, "Markdown for `{case}` differs: {}", first_difference(&actual, &wa`）
- `freehand-cli/diagnostics.rs`：6 条（例：L353 `code(&output), 0, "{}", stderr(&output)`）
- `freehand-agent/m3_end_to_end.rs`：5 条（例：L415 `transcript_text.contains(needle), "A-M3-01: the float spelling {needle} must sur`）
- `freehand-cli/auth.rs`：5 条（例：L2178 `String::from_utf8(err).unwrap(), "GitHub Copilot sign-in was not completed.\n"`）
- `freehand-cli/m4_acceptance.rs`：5 条（例：L298 `output.status.code(), Some(0)`）
- `freehand-cli/oauth_login.rs`：5 条（例：L403 `fs::read_to_string(store.path()).unwrap(), expected`）
- `freehand-providers/calltrace_files.rs`：5 条（例：L469 `requests.is_empty(), "every blob line precedes the request lines"`）
- `freehand-server/request_pipeline.rs`：5 条（例：L141 `text_of(refused).await, String::from_utf8_lossy(auth::GET_DENIED)`）
- `freehand-workbench/gitflow.rs`：5 条（例：L32 `cases.len() >= 14, "the upstream table has fourteen rows, the fixture has {}", c`）
- `freehand-agent/journal_parity.rs`：4 条（例：L93 `!line.is_empty(), "the golden journal has a blank line at {}", index + 1`）
- `freehand-agent/runtime_features.rs`：4 条（例：L615 `item_text(&seen[0]).starts_with("task")`）
- `freehand-agent/turn_loop.rs`：4 条（例：L304 `String::from_utf8_lossy(&on_disk), String::from_utf8_lossy(&expected_bytes), "tr`）
- `freehand-providers/replay.rs`：4 条（例：L323 `parsed.body.as_bytes(), sent.as_slice(), "{file}#{case_name}: wire body"`）
- `freehand-agent/agent_session.rs`：3 条（例：L284 `String::from_utf8(read(&dir.path().join("log").join("result.md"))).unwrap(), "# `）
- `freehand-providers/responses_stream.rs`：3 条（例：L342 `got, expected`）
- `freehand-tui/layout.rs`：3 条（例：L161 `checked >= 6, "at least six golden fixtures, found {checked}"`）
- `freehand-workbench/meter.rs`：3 条（例：L174 `cases.len(), 6, "the upstream fixture has six cases"`）
- `freehand-workbench/workbench_get.rs`：3 条（例：L1224 `fs::read_to_string(repo.join("tracked.txt")).unwrap().trim(), "one"`）
- `freehand-cli/tui.rs`：2 条（例：L1059 `keys("hi".as_bytes()), vec![Incoming::Key(Key::parse("h")), Incoming::Key(Key::p`）
- `freehand-cli/headless_cli.rs`：2 条（例：L382 `std::fs::read_to_string(dir.join("log").join("result.md")).unwrap(), "# done\n\n`）
- `freehand-providers/send_layer.rs`：2 条（例：L139 `a_keys, b_keys, "keys or their order differ at {path}"`）
- `freehand-server/sse_timing.rs`：2 条（例：L158 `response.status(), StatusCode::OK`）
- `freehand-tui/clipboard.rs`：2 条（例：L933 `base64("中文".as_bytes()), "5Lit5paH"`）
- `freehand-agent/interrupt.rs`：1 条（例：L126 `std::fs::read_to_string(dir.path().join("log").join("result.md")).unwrap(), "# i`）
- `freehand-agent/windows_process_tree.rs`：1 条（例：L103 `Instant::now() < deadline, "the tree never reported its pids (tree.txt={:?}, gc.`）
- `freehand-core/hash.rs`：1 条（例：L34 `sha256_hex("中文".as_bytes()).len(), 64`）
- `freehand-providers/transport_retry.rs`：1 条（例：L469 `String::from_utf8(collected).expect("UTF-8"), body`）
- `freehand-server/tools_gate.rs`：1 条（例：L366 `controller .send("snapshot this tree", Vec::new(), "steer") .expect("started"), `）
- `freehand-workbench/gitflow_worktree.rs`：1 条（例：L73 `String::from_utf8_lossy(&head.stdout).trim(), "feature/login"`）

