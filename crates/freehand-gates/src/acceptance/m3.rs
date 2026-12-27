use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// M3：agent 循环运行时判据（tools/acceptance/m3.py）

pub(super) const M3_E2E: &str = "crates/freehand-agent/tests/m3_end_to_end.rs";
pub(super) const M3_HEADLESS: &str = "crates/freehand-agent/tests/headless_parity.rs";
pub(super) const M3_JOURNAL: &str = "crates/freehand-agent/tests/journal_parity.rs";
pub(super) const M3_TURN_LOOP: &str = "crates/freehand-agent/tests/turn_loop.rs";
pub(super) const M3_BASH_TOOL: &str = "crates/freehand-agent/tests/bash_tool.rs";
pub(super) const M3_AGENT_SESSION: &str = "crates/freehand-agent/tests/agent_session.rs";
pub(super) const M3_RETRY: &str = "crates/freehand-agent/tests/retry_budget.rs";
pub(super) const M3_STATUSLINE: &str = "crates/freehand-agent/tests/statusline.rs";
pub(super) const M3_HEADLESS_FIXTURE: &str = "crates/freehand-agent/tests/fixtures/headless";
pub(super) const M3_STATUSLINE_FIXTURE: &str = "crates/freehand-agent/tests/fixtures/statusline.json";

pub(super) struct M3Test {
    rel: &'static str,
    name: &'static str,
    min_asserts: usize,
    literals: &'static [&'static str],
}

pub(super) struct M3Entry {
    evidence: &'static str,
    file_literals: &'static [(&'static str, &'static [&'static str])],
    tests: &'static [M3Test],
}

pub(super) fn m3_criteria_first() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-01", M3Entry {
            evidence: r#"m3_end_to_end.rs 用真实 TCP 假 provider（`TcpListener::bind` + `ReqwestHttp`）驱动 `Agent::run`，把 transcript.json 与 Python 运行时写的黄金夹具逐字节比较（含 `1e-05` / `1e+16` 浮点拼写）；headless_parity.rs 另用录制的 SSE 字节经真实 send 层再比一次"#,
            file_literals: &[(M3_E2E, &["TcpListener::bind", "ReqwestHttp", "fn read_http_body", "fn write_sse"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-01 transcript.json", r#"fixture_bytes("transcript.json")"#, "assert_bytes_equal", "1e-05", "1e+16", "provider.request_bodies()",
                ]},
                M3Test { rel: M3_HEADLESS, name: "headless_run_matches_the_python_golden_byte_for_byte", min_asserts: 6, literals: &[
                    "A-M3-01 transcript.json", r#"fixture_bytes("transcript.json")"#, "assert_bytes_equal",
                ]},
            ],
        }),
        ("A-M3-02", M3Entry {
            evidence: "m3_end_to_end.rs 断言 meta.transcript_sha == sha256(刚落盘的 transcript 字节)，并等于黄金 sha；headless_parity.rs 先验证黄金夹具自身的 sha 就是其字节的 sha256",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-02", "sha256_hex(&actual_transcript)", "transcript_sha", "sha256_hex(&golden_transcript)",
                ]},
                M3Test { rel: M3_HEADLESS, name: "the_golden_transcript_sha_is_the_hash_of_the_golden_bytes", min_asserts: 2, literals: &[
                    "A-M3-02", "sha256_hex(&transcript)",
                ]},
            ],
        }),
        ("A-M3-03", M3Entry {
            evidence: r#"m3_end_to_end.rs 断言 log/result.md 恰为 `# done\n\n{summary}\n` 并等于黄金字节；journal_parity.rs 对每种 status（空 summary、多行 summary）逐字节验证同一构造式"#,
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-03", r"# done\n\n{summary}\n", r#"fixture_bytes("result.md")"#,
                ]},
                M3Test { rel: M3_JOURNAL, name: "result_md_is_exactly_the_status_line_plus_summary", min_asserts: 4, literals: &[
                    "A-M3-03", r"# {status}\n\n{summary}\n", r#"fixture_bytes("result.md")"#,
                ]},
            ],
        }),
        ("A-M3-04", M3Entry {
            evidence: "m3_end_to_end.rs 逐行比较 journal：行数、kind 顺序、每行键集合相等，只归一化 ts/duration_s/output 路径；journal_parity.rs 用 `KNOWN_VALUE_DIFFS == 0` 对同一黄金 journal 复核键集合与值",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-04", "keys(actual)", "normalised(actual)", "journal.jsonl",
                ]},
                M3Test { rel: M3_JOURNAL, name: "every_journal_line_has_the_golden_key_set", min_asserts: 3, literals: &[
                    "A-M3-04", "keys(actual)", "keys(expected)", "difference(&expected_keys)",
                ]},
                M3Test { rel: M3_JOURNAL, name: "journal_values_match_the_golden_after_normalisation", min_asserts: 1, literals: &[
                    "A-M3-04", "value_diffs", "KNOWN_VALUE_DIFFS",
                ]},
            ],
        }),
    ]
}

pub(super) fn m3_criteria_more() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-05", M3Entry {
            evidence: "m3_end_to_end.rs 与 headless_parity.rs 都按 META_FIELDS（23 个计数字段，排除 t0/elapsed_s/model_latency_s/throttle_wait_s 与 session_id）逐字段与黄金 meta.json 比较",
            file_literals: &[(M3_E2E, &["transcript_edit_pending"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-05", "META_FIELDS", "golden_meta.get(key)",
                ]},
                M3Test { rel: M3_HEADLESS, name: "headless_run_matches_the_python_golden_byte_for_byte", min_asserts: 6, literals: &[
                    "A-M3-05", "META_FIELDS", "golden_meta.get(key)",
                ]},
            ],
        }),
        ("A-M3-06", M3Entry {
            evidence: "statusline.rs 的 6 组夹具（small / million_tokens / cost_unknown / zero / large_cost / context_near_limit）逐字节比较；另一条断言 cost_unknown 时整段成本（含 ` | ` 分隔符）被省略",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_STATUSLINE, name: "six_fixture_cases_match_upstream_byte_for_byte", min_asserts: 2, literals: &[
                    "assert_eq!(cases.len(), 6",
                    "small,million_tokens,cost_unknown,zero,large_cost,context_near_limit",
                    "assert_bytes(name, \"status line\"",
                ]},
                M3Test { rel: M3_STATUSLINE, name: "cost_segment_is_omitted_entirely_when_unknown", min_asserts: 2, literals: &[
                    "cost_unknown", "matches(\" | \").count(), 3",
                ]},
            ],
        }),
        ("A-M3-07", M3Entry {
            evidence: "turn_loop.rs 在 turn 中途用真实 bash 重写 transcript.json（0.2.0：采纳编辑把 saved_len 推进到文件所持有的长度，第二次采纳只拼接尚未保存的 tail）：断言最新编辑项 edited-c 在前、本轮 tail（function_call）在后、被新编辑移除的 edited-b 不回来，`transcript_edits == 2`，告警文案出现在状态行之前",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_TURN_LOOP, name: "mid_turn_edit_replaces_the_saved_history_and_keeps_only_the_unsaved_tail", min_asserts: 8, literals: &[
                    "transcript_edits\"]", "edited-b", "two adopted edits", "loaded your edited transcript.json", "flush_notes must precede",
                ]},
            ],
        }),
        ("A-M3-08", M3Entry {
            evidence: "turn_loop.rs 用 400 响应触发回滚：被拒绝的孤立 output 消失、last_good 仍只有原始 task、错误文本回给模型、journal 出现 transcript_revert；另一条用例复跑回滚后 last_good 的重存字节",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_TURN_LOOP, name: "http_400_rolls_back_to_last_good_and_shows_the_error", min_asserts: 10, literals: &[
                    "last_good", "orphan", "No matching tool call for orphan", "transcript_revert", "good=false",
                ]},
                M3Test { rel: M3_TURN_LOOP, name: "http_400_rollback_resaves_last_good_like_upstream", min_asserts: 4, literals: &[
                    "last_good", "400",
                ]},
            ],
        }),
    ]
}

pub(super) fn m3_criteria_last() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-09", M3Entry {
            evidence: "m3_end_to_end.rs 在 agent 循环里跑一个真在运行的 shell + 长驻孙进程，等两者都出现在 tasklist 后从外部取消：断言 turn 以 Cancelled 结束、返回耗时远小于命令自身 sleep、`wait_until_dead` 证明进程树全灭、`bash_calls == 0` 且 transcript 里没有 function_call_output；bash_tool.rs 另有直接调 bash::run 的同款进程存在性用例",
            file_literals: &[(M3_E2E, &["fn pid_alive", "fn wait_until_dead", "fn long_running_command", "pids survived the cancel"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "cancelling_a_running_bash_kills_the_tree_and_ends_the_turn_cancelled", min_asserts: 5, literals: &[
                    "RunOutcome::Cancelled", "wait_until_dead", "bash_calls\"]", "function_call_output", "returned_after",
                ]},
                M3Test { rel: M3_BASH_TOOL, name: "cancelling_kills_the_whole_tree_and_returns_no_text", min_asserts: 4, literals: &[
                    "BashFailure::Cancelled", "pid_alive", "a pid survived the cancel",
                ]},
            ],
        }),
        ("A-M3-10", M3Entry {
            evidence: "m3_end_to_end.rs 在 headless 模式下取消真在运行的命令：断言退出码 1、`crashes == 1`、`last_error.txt` 内容为 `interrupted`、status 为 `error`，并用 `wait_until_dead` 证明命令进程已死；agent_session.rs 另有先取消再进入 headless run 的用例",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_cancelled_headless_run_is_a_crash_and_the_command_is_dead", min_asserts: 6, literals: &[
                    "A-M3-10", "exit_code()", "crashes\"]", "last_error.txt", "wait_until_dead",
                ]},
                M3Test { rel: M3_AGENT_SESSION, name: "a_cancelled_headless_run_is_a_crash", min_asserts: 3, literals: &[
                    "A-M3-10", "exit_code(), 1", "crashes\"]", "last_error.txt",
                ]},
            ],
        }),
        ("A-M3-11", M3Entry {
            evidence: "retry_budget.rs 用注入的 jitter 与短预算证明 request/stream 两层共用同一个 retry_budget_s（0.25 时第二层被拒，0.5 时两层各一次），并用同一 turn 的两次 call_model 证明每次从零开始；turn_loop.rs 在真实 turn 循环里复跑同一性质。上下文压缩预算属于 R-M3（compaction.rs 夹具用例）",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_RETRY, name: "request_and_stream_retries_share_one_budget", min_asserts: 6, literals: &[
                    "retry_budget_s", "tight.layers()", "roomy.layers()", "the sum exceeds the budget",
                ]},
                M3Test { rel: M3_RETRY, name: "every_call_model_starts_with_a_full_budget", min_asserts: 5, literals: &[
                    "retry_budget_s", "outcome.waits()", "two calls, each retried once",
                ]},
                M3Test { rel: M3_TURN_LOOP, name: "retry_budget_is_shared_and_reset_per_model_call", min_asserts: 3, literals: &[
                    "retry_budget_s", "TurnEnd::Replied",
                ]},
            ],
        }),
    ]
}

pub(super) fn m3_criteria() -> Vec<(&'static str, M3Entry)> {
    let mut all = m3_criteria_first();
    all.extend(m3_criteria_more());
    all.extend(m3_criteria_last());
    all
}

pub(super) fn m3_preamble(repo: &mut Repo) -> Option<String> {
    for rel in [
        M3_E2E,
        "crates/freehand-agent/tests/fixtures/headless/transcript.json",
        "crates/freehand-agent/tests/fixtures/headless/meta.json",
        "crates/freehand-agent/tests/fixtures/headless/journal.jsonl",
        "crates/freehand-agent/tests/fixtures/headless/result.md",
        M3_STATUSLINE_FIXTURE,
    ] {
        if !repo.exists(rel) {
            return Some(format!("M3 证据文件缺失：{rel}"));
        }
    }
    let e2e = repo.text(M3_E2E);
    for literal in ["TcpListener::bind", "ReqwestHttp"] {
        if !e2e.contains(literal) {
            return Some(format!(
                "{M3_E2E} 不再用真实本地假 provider（缺 `{literal}`），端到端证据失效"
            ));
        }
    }
    let fixture_transcript =
        std::fs::read(repo.root.join(M3_HEADLESS_FIXTURE).join("transcript.json")).unwrap_or_default();
    let fixture_meta: Value =
        serde_json::from_str(&repo.text(&format!("{M3_HEADLESS_FIXTURE}/meta.json"))).unwrap_or(Value::Null);
    if fixture_meta.get("transcript_sha").and_then(|v| v.as_str()) != Some(sha256_hex(&fixture_transcript).as_str()) {
        return Some("headless 夹具的 transcript_sha 不等于其 transcript.json 字节的 sha256".to_string());
    }
    let statusline: Value = serde_json::from_str(&repo.text(M3_STATUSLINE_FIXTURE)).unwrap_or(Value::Null);
    let cases = statusline
        .get("cases")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    if cases != 6 {
        return Some(format!("statusline 夹具应有 6 组输入，实际 {cases} 组"));
    }
    None
}

pub(super) fn check_m3(repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(problem) = m3_preamble(repo) {
        return bad(problem, "existence");
    }
    let Some((_, entry)) = m3_criteria().into_iter().find(|(c, _)| *c == cid) else {
        return bad(format!("未知的 M3 判据：{cid}"), "existence");
    };
    let attr_re = Regex::new(r"#\[(?:tokio::)?test[^\]]*\]").unwrap();
    let mut gaps: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    for (rel, literals) in entry.file_literals {
        if !repo.exists(rel) {
            gaps.push(format!("缺文件 {rel}"));
            continue;
        }
        let text = repo.text(rel);
        let squashed = squash(&text);
        let missing: Vec<&&str> = literals.iter().filter(|l| !squashed.contains(&squash(l))).collect();
        if !missing.is_empty() {
            gaps.push(format!(
                "{rel} 缺少机制字面量：{}",
                missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join("、")
            ));
        }
    }
    for test in entry.tests {
        if !repo.exists(test.rel) {
            gaps.push(format!("缺测试文件 {}", test.rel));
            continue;
        }
        let text = repo.text(test.rel);
        if !attr_re.is_match(&text) {
            gaps.push(format!(
                "{} 没有任何 `#[test]` / `#[tokio::test]` 属性，测试不会被 cargo 收集",
                test.rel
            ));
            continue;
        }
        let Some(body) = function_body(&text, test.name) else {
            gaps.push(format!("{} 没有测试 `{}`", test.rel, test.name));
            continue;
        };
        let count = assert_count(&body);
        if count < test.min_asserts {
            gaps.push(format!(
                "`{}` 只有 {count} 条 assert，判据要求 ≥ {}",
                test.name, test.min_asserts
            ));
        }
        let squashed = squash(&body);
        let missing: Vec<&&str> = test
            .literals
            .iter()
            .filter(|l| !squashed.contains(&squash(l)))
            .collect();
        if !missing.is_empty() {
            gaps.push(format!(
                "`{}` 缺少断言片段：{}",
                test.name,
                missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join("、")
            ));
        }
        details.push(format!("`{}`（{count} 条 assert）", test.name));
    }
    if !gaps.is_empty() {
        return bad(gaps.join("；"), "existence");
    }
    ok(
        format!("{} 覆盖该判据；{}", details.join(" + "), entry.evidence),
        "existence",
    )
}
