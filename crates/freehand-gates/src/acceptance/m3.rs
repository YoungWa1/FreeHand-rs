//! A-M3-07..11：agent 循环运行时判据。先校验 M3 golden 夹具的清单与 sha256，再真正运行仓库里的集成测试
//! （`turn_loop` / `retry_budget` / `m3_end_to_end` / `bash_tool` / `agent_session`）。A-M3-01..06 的实判在
//! `exec_headless.rs`（真实 `freehand -p` 进程），A-M3-12 在 `verified.rs`（真实定价库函数）。

use super::*;

/// （判据, 目标测试文件, 必跑测试名）。
pub(super) const M3_TESTS: &[(&str, &str, &[&str])] = &[
    (
        "A-M3-07",
        "turn_loop",
        &["mid_turn_edit_replaces_the_saved_history_and_keeps_only_the_unsaved_tail"],
    ),
    (
        "A-M3-08",
        "turn_loop",
        &[
            "http_400_rolls_back_to_last_good_and_shows_the_error",
            "http_400_rollback_resaves_last_good_like_upstream",
        ],
    ),
    (
        "A-M3-09",
        "m3_end_to_end",
        &["cancelling_a_running_bash_kills_the_tree_and_ends_the_turn_cancelled"],
    ),
    (
        "A-M3-09",
        "bash_tool",
        &["cancelling_kills_the_whole_tree_and_returns_no_text"],
    ),
    (
        "A-M3-10",
        "m3_end_to_end",
        &["a_cancelled_headless_run_is_a_crash_and_the_command_is_dead"],
    ),
    ("A-M3-10", "agent_session", &["a_cancelled_headless_run_is_a_crash"]),
    (
        "A-M3-11",
        "retry_budget",
        &[
            "request_and_stream_retries_share_one_budget",
            "every_call_model_starts_with_a_full_budget",
        ],
    ),
    (
        "A-M3-11",
        "turn_loop",
        &["retry_budget_is_shared_and_reset_per_model_call"],
    ),
];

pub(super) fn check_m3(repo: &mut Repo, cid: &str) -> Outcome {
    let root = repo.root.clone();
    let summary = match check_group(&root, cid, "m3") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let rows: Vec<(&str, &[&str])> = M3_TESTS
        .iter()
        .filter(|(criterion, _, _)| *criterion == cid)
        .map(|(_, target, names)| (*target, *names))
        .collect();
    if rows.is_empty() {
        return bad(format!("未知 M3 判据：{cid}"), "static");
    }
    let mut parts = Vec::new();
    for (target, names) in rows {
        let run = repo.runner.cargo("freehand-agent", CargoTarget::Test(target), names);
        parts.push(RunPart { run, names });
    }
    let detail = format!("真实 agent 运行时测试（{summary}）");
    combine_runs(cid, &detail, parts)
}
