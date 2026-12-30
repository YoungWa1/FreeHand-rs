//! A-M9-01..05：Windows 原生专项。每条都真正运行仓库里的集成测试（真实二进制/ConPTY/进程树/会话锁/
//! Win32 剪贴板）；需要 Windows 的测试在非 Windows 主机上明确记 `manual` 并写清平台依赖，不把“文件存在”算通过。

use super::*;

fn windows_only(cid: &str, need: &str) -> Outcome {
    manual(
        format!(
            "{cid} 需{need}；当前主机不是 Windows，相关测试在非 Windows 上不编译/不运行，不计为通过。所需环境：Windows 平台（Git for Windows bash / ConPTY / Win32 剪贴板）"
        ),
        "",
    )
}

pub(super) fn check_m9(repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "A-M9-01" => {
            let names: &[&str] = &[
                "m7_startup_contract_background_line_loopback_and_token",
                "entry_headless_answers_with_a_fake_provider",
                "entry_tui_runs_in_a_conpty_and_restores_the_screen",
                "entry_desktop_window_opens_and_the_backend_outlives_it",
            ];
            let suite = repo
                .runner
                .cargo_suite("freehand-cli", CargoTarget::Test("four_entry_smoke"));
            suite_outcome(
                cid,
                "四入口冒烟（headless / TUI ConPTY / web / desktop 真实二进制）",
                suite,
                names,
            )
        }
        "A-M9-02" => {
            if !cfg!(windows) {
                return windows_only(
                    cid,
                    "Windows 上 Git for Windows bash 的 `bash -lc` 引号/管道/退出码/环境语义",
                );
            }
            let names: &[&str] = &[
                "quoting_survives_the_windows_command_line_and_the_login_shell",
                "a_pipeline_runs_every_stage_and_reports_the_last_status",
                "exit_codes_are_reported_verbatim",
                "policy_environment_reaches_the_login_shell",
            ];
            let run = repo
                .runner
                .cargo("freehand-agent", CargoTarget::Test("bash_lc_semantics"), names);
            combine_runs(
                cid,
                "Windows `bash -lc` 语义（引号三层转义/管道/退出码/环境变量）",
                vec![RunPart { run, names }],
            )
        }
        "A-M9-03" => {
            if !cfg!(windows) {
                return windows_only(cid, "超时/取消后 `taskkill /F /T` 清理整棵进程树并用 tasklist 核对");
            }
            let names: &[&str] = &[
                "a_timeout_removes_the_whole_tree_including_the_grandchild",
                "cancellation_removes_the_whole_tree_including_the_grandchild",
                "killing_a_pid_that_is_already_gone_is_not_an_error",
            ];
            let run = repo
                .runner
                .cargo("freehand-agent", CargoTarget::Test("windows_process_tree"), names);
            combine_runs(
                cid,
                "Windows 进程树终止（三层 bash→原生进程→ping，超时与取消，tasklist 核对全灭）",
                vec![RunPart { run, names }],
            )
        }
        "A-M9-04" => {
            let lock = repo.text("crates/freehand-core/src/lock.rs");
            let mut problems = Vec::new();
            if !lock.contains("LockFileEx")
                || !lock.contains("LOCKFILE_EXCLUSIVE_LOCK")
                || !lock.contains("LOCKFILE_FAIL_IMMEDIATELY")
            {
                problems.push("lock.rs 缺少 Windows `LockFileEx` 独占/非阻塞标志".to_string());
            }
            if lock.contains("FREEHAND_LOCK") {
                problems.push("lock.rs 不应提供 `FREEHAND_LOCK` 运行期开关（判据：Windows 无条件加锁）".to_string());
            }
            if !problems.is_empty() {
                return bad(format!("A-M9-04：{}", problems.join("；")), "static");
            }
            let names: &[&str] = &[
                "a_second_process_is_refused_while_the_first_holds_the_session_lock",
                "a_freshly_started_process_is_refused_while_the_parent_holds_the_lock",
            ];
            let run = repo
                .runner
                .cargo("freehand-session", CargoTarget::Test("session_lock"), names);
            combine_runs(
                cid,
                "会话锁双进程真实互斥（LockFileEx/flock；WouldBlock/TimedOut/busy）；无 FREEHAND_LOCK 开关",
                vec![RunPart { run, names }],
            )
        }
        "A-M9-05" => {
            if !cfg!(windows) {
                return windows_only(cid, "Win32 剪贴板文本（CF_UNICODETEXT）与取图（CF_DIB/PNG）真机链路");
            }
            let live = repo.text("crates/freehand-cli/src/live.rs");
            let agent_rs = repo.text("crates/freehand-agent/src/agent.rs");
            let agent_submit = repo.text("crates/freehand-agent/src/agent/submit.rs");
            let mut problems = Vec::new();
            if !live.contains("fn paste_image") {
                problems.push("freehand-cli/src/live.rs 缺少 paste_image（图片附件入口）".to_string());
            }
            if !(agent_rs.contains("mod submit;") && agent_submit.contains("pub fn submit_with_images")) {
                problems.push("freehand-agent 缺少 submit_with_images（图片进入 transcript 的接线）".to_string());
            }
            if !problems.is_empty() {
                return bad(format!("A-M9-05：{}", problems.join("；")), "static");
            }
            let lib: &[&str] = &[
                "clipboard::tests::windows_text_round_trip_through_the_real_clipboard",
                "clipboard::tests::windows_image_round_trip_through_the_real_clipboard",
                "clipboard::tests::copy_uses_clip_exe_last_before_osc52",
                "clipboard::tests::the_png_encoder_writes_stored_zlib_and_valid_crcs",
                "clipboard::tests::a_dib_is_converted_to_top_down_rgba",
                "theme::tests::colorless_terminals_fall_back_to_colorfgbg_then_dark",
            ];
            let app: &[&str] = &["ctrl_v_inserts_the_token_the_driver_read_from_the_clipboard"];
            let lib_run = repo.runner.cargo("freehand-tui", CargoTarget::Lib, lib);
            let app_run = repo.runner.cargo("freehand-tui", CargoTarget::Test("app"), app);
            combine_runs(
                cid,
                "Win32 剪贴板文本与取图真机回环 + PNG/DIB 编解码 + TUI Ctrl+V 取图接线",
                vec![
                    RunPart {
                        run: lib_run,
                        names: lib,
                    },
                    RunPart {
                        run: app_run,
                        names: app,
                    },
                ],
            )
        }
        "A-M9-06" => check_m9_parity(repo),
        other => bad(format!("{other} 未登记在 M9 检查器中"), "static"),
    }
}

/// A-M9-06：Windows 原生 L1–L4 零回归——读取 `parity/reports/` 最新全量报告并核对来源与零差异。
fn check_m9_parity(repo: &mut Repo) -> Outcome {
    let dir = repo.root.join("parity/reports");
    let mut reports: Vec<String> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name.starts_with("parity-") && name.ends_with(".json")).then(|| format!("parity/reports/{name}"))
        })
        .collect();
    // Sort by parsed (version, date), not lexicographically (F95): "0.1.10" must sort after "0.1.5".
    let key = |path: &str| -> (Vec<u64>, String) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let stem = name.trim_start_matches("parity-").trim_end_matches(".json");
        let mut parts = stem.splitn(2, '-');
        let version = parts
            .next()
            .unwrap_or("")
            .split('.')
            .filter_map(|part| part.parse::<u64>().ok())
            .collect::<Vec<_>>();
        (version, parts.next().unwrap_or("").to_string())
    };
    reports.sort_by_key(|path| key(path));
    let Some(latest) = reports.last() else {
        return manual(
            "仓库里没有 parity 报告（parity/reports/parity-*.json 不存在）；需要真实上游重录后才能判定",
            "",
        );
    };
    let Ok(report) = serde_json::from_str::<Value>(&repo.text(latest)) else {
        return bad(format!("{latest} 不是合法 JSON"), "runtime");
    };
    let lock: Value = serde_json::from_str(&repo.text("UPSTREAM.lock")).unwrap_or(Value::Null);
    let lock_tree = lock.get("tree_sha256").and_then(Value::as_str).unwrap_or_default();
    let lock_version = lock.get("version").and_then(Value::as_str).unwrap_or_default();
    // Provenance (F95): a report only proves anything if it names when it ran, which upstream baseline it ran
    // against, and a digest of the tree that produced it.
    let generated_at = report.get("generated_at").and_then(Value::as_str).unwrap_or_default();
    let upstream = report.get("upstream").cloned().unwrap_or(Value::Null);
    let report_tree = upstream.get("tree_sha256").and_then(Value::as_str).unwrap_or_default();
    let report_version = upstream.get("version").and_then(Value::as_str).unwrap_or_default();
    let source_digest = report.get("source_digest").and_then(Value::as_str).unwrap_or_default();
    if generated_at.is_empty() || source_digest.is_empty() || report_tree != lock_tree || report_version != lock_version
    {
        return manual(
            format!(
                "{latest} 缺少可校验的来源信息（generated_at / upstream.version / upstream.tree_sha256 / \
                 source_digest 必须与 UPSTREAM.lock 一致：锁为 {lock_version} / {lock_tree}）；需用真实 \
                 {lock_version} 上游重录基线并重新生成报告后，A-M9-06 才能自动判定（F95，见 docs/17、docs/16 §6.3）"
            ),
            "",
        );
    }
    let totals = report.get("totals").cloned().unwrap_or(Value::Null);
    let suites = report
        .get("suites")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let get_suite = |name: &str| {
        suites
            .iter()
            .find(|row| row.get("suite").and_then(Value::as_str) == Some(name))
            .cloned()
    };
    let missing: Vec<&str> = ["cli", "http", "session", "fuzz"]
        .iter()
        .filter(|suite| get_suite(suite).is_none())
        .copied()
        .collect();
    if !missing.is_empty() {
        return bad(
            format!("{latest} 缺少套件 {missing:?}；A-M9-06 要求 L1–L4（cli/http/session/fuzz）全覆盖"),
            "runtime",
        );
    }
    let fail = totals.get("fail").and_then(Value::as_u64).unwrap_or(0);
    let drift = totals.get("baseline_drift").and_then(Value::as_u64).unwrap_or(0);
    let total = totals
        .get("total")
        .map(|value| value.to_string())
        .unwrap_or_else(|| "?".into());
    if fail != 0 || drift != 0 {
        return bad(
            format!(
                "{latest}：fail={fail} / baseline_drift={drift}（共 {total} 条），Windows 上的 L1–L4 与上游并非零差异"
            ),
            "runtime",
        );
    }
    let n = |suite: &str| {
        get_suite(suite)
            .and_then(|row| row.get("total").map(|value| value.to_string()))
            .unwrap_or_else(|| "?".into())
    };
    ok(
        format!(
            "{latest}（generated_at {generated_at}）：Windows 上 L1–L4 全量 {total} 条、0 fail / 0 drift（cli {} / http {} / session {} / fuzz {}）；上游为 UPSTREAM.lock 锁定的 {lock_version}（tree {lock_tree}）",
            n("cli"),
            n("http"),
            n("session"),
            n("fuzz")
        ),
        "runtime",
    )
}
