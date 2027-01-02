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
            // The live module is `live.rs` plus `live/*.rs`: the 2026-12-31 split moved `paste_image` into
            // `live/turn.rs`, so checking the single top file alone called a present function missing.
            let live_top = repo.text("crates/freehand-cli/src/live.rs");
            let live_sub = repo.source_text("crates/freehand-cli/src/live");
            let live = format!("{live_top}\n{live_sub}");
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

#[derive(Debug)]
struct ParitySummary {
    total: u64,
    cli: u64,
    http: u64,
    session: u64,
    fuzz: u64,
    generated_at: String,
    os: String,
}

fn required_str<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("缺少非空字符串字段 `{field}`"))
}

fn required_u64(value: &Value, field: &str) -> Result<u64, String> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("缺少无符号整数字段 `{field}`"))
}

fn is_hex_digest(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_m9_parity_report(
    latest: &str,
    report: &Value,
    lock: &Value,
    manifest: Option<&Value>,
    report_file_sha256: &str,
) -> Result<ParitySummary, String> {
    let lock_version = required_str(lock, "version")?;
    let lock_tree = required_str(lock, "tree_sha256")?;
    let generated_at = required_str(report, "generated_at")?.to_string();

    let source = report
        .get("source")
        .filter(|value| value.is_object())
        .ok_or_else(|| "缺少对象字段 `source`".to_string())?;
    let binary = required_str(source, "binary")?;
    let binary_sha256 = required_str(source, "binary_sha256")?;
    let git_commit = required_str(source, "git_commit")?;
    let source_digest = required_str(report, "source_digest")?;
    if !is_hex_digest(binary_sha256, 64) || !is_hex_digest(source_digest, 64) {
        return Err("`source.binary_sha256` / `source_digest` 必须是 64 位 SHA-256".to_string());
    }
    if source_digest != binary_sha256 {
        return Err("`source_digest` 与 `source.binary_sha256` 不一致".to_string());
    }
    if !is_hex_digest(git_commit, 40) {
        return Err("`source.git_commit` 必须是 40 位完整 Git commit".to_string());
    }
    if binary.trim().is_empty() {
        return Err("`source.binary` 不能为空".to_string());
    }
    let os = source
        .get("os")
        .or_else(|| report.get("os"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| "缺少非空 provenance 字段 `source.os`（或顶层 `os`）".to_string())?;
    let arch = source.get("arch").or_else(|| report.get("arch"));
    if !arch.and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty()) {
        return Err("缺少非空 provenance 字段 `source.arch`（或顶层 `arch`）".to_string());
    }
    if source
        .get("dirty")
        .or_else(|| report.get("dirty"))
        .and_then(Value::as_bool)
        .is_none()
    {
        return Err("缺少布尔 provenance 字段 `source.dirty`（或顶层 `dirty`）".to_string());
    }

    let upstream = report
        .get("upstream")
        .filter(|value| value.is_object())
        .ok_or_else(|| "缺少对象字段 `upstream`".to_string())?;
    let report_version = required_str(upstream, "version")?;
    let report_tree = required_str(upstream, "tree_sha256")?;
    if report_version != lock_version || report_tree != lock_tree {
        return Err(format!(
            "`upstream.version/tree_sha256` 与 UPSTREAM.lock 不一致（报告 {report_version}/{report_tree}，锁 {lock_version}/{lock_tree}）"
        ));
    }

    let totals = report
        .get("totals")
        .filter(|value| value.is_object())
        .ok_or_else(|| "缺少对象字段 `totals`".to_string())?;
    let pass = required_u64(totals, "pass")?;
    let total = required_u64(totals, "total")?;
    let fail = required_u64(totals, "fail")?;
    let drift = required_u64(totals, "baseline_drift")?;
    if total < 124 {
        return Err(format!("`totals.total`={total} 低于 124"));
    }
    if pass != total || fail != 0 || drift != 0 {
        return Err(format!(
            "totals 非零差异或不完整（pass={pass}, total={total}, fail={fail}, baseline_drift={drift}）"
        ));
    }

    let suites = report
        .get("suites")
        .and_then(Value::as_array)
        .ok_or_else(|| "缺少数组字段 `suites`".to_string())?;
    const EXPECTED: [&str; 4] = ["cli", "http", "session", "fuzz"];
    if suites.len() != EXPECTED.len() {
        return Err(format!("`suites` 必须恰好有 4 套，实际 {}", suites.len()));
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut sum_total = 0u64;
    let (mut cli, mut http, mut session, mut fuzz) = (0u64, 0u64, 0u64, 0u64);
    for row in suites {
        let name = required_str(row, "suite")?;
        if !EXPECTED.contains(&name) {
            return Err(format!("出现未知套件 `{name}`"));
        }
        if seen.contains(&name) {
            return Err(format!("套件 `{name}` 重复"));
        }
        seen.push(name);
        let suite_total = required_u64(row, "total")?;
        let suite_pass = required_u64(row, "pass")?;
        let suite_fail = required_u64(row, "fail")?;
        let suite_drift = required_u64(row, "baseline_drift")?;
        if suite_total == 0 || suite_pass != suite_total || suite_fail != 0 || suite_drift != 0 {
            return Err(format!(
                "套件 `{name}` 非零差异或数量无效（pass={suite_pass}, total={suite_total}, fail={suite_fail}, baseline_drift={suite_drift}）"
            ));
        }
        let cases = row
            .get("cases")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("套件 `{name}` 缺少 `cases` 数组"))?;
        if cases.len() as u64 != suite_total {
            return Err(format!(
                "套件 `{name}` cases 数量 {} 与 total={suite_total} 不一致",
                cases.len()
            ));
        }
        let mut case_names: Vec<&str> = Vec::new();
        for case in cases {
            let case_name = required_str(case, "name")?;
            if case_names.contains(&case_name) {
                return Err(format!("套件 `{name}` 用例 `{case_name}` 重复"));
            }
            case_names.push(case_name);
            if required_str(case, "status")? != "pass" {
                return Err(format!("套件 `{name}` 用例 `{case_name}` 状态不是 pass"));
            }
            for field in ["baseline_drift", "differences"] {
                if let Some(value) = case.get(field) {
                    if !value.as_array().is_some_and(Vec::is_empty) {
                        return Err(format!("套件 `{name}` 用例 `{case_name}` 的 `{field}` 非空"));
                    }
                }
            }
        }
        sum_total += suite_total;
        match name {
            "cli" => cli = suite_total,
            "http" => http = suite_total,
            "session" => session = suite_total,
            "fuzz" => fuzz = suite_total,
            _ => unreachable!(),
        }
    }
    if EXPECTED.iter().any(|name| !seen.contains(name)) {
        return Err("四套件不全（必须 cli/http/session/fuzz）".to_string());
    }
    if sum_total != total {
        return Err(format!("sum(suites.total)={sum_total} 与 totals.total={total} 不一致"));
    }

    let recorded_sha = manifest
        .and_then(|value| value.get("recorded"))
        .and_then(|value| value.get("files"))
        .and_then(|value| value.get(latest))
        .and_then(|value| value.get("sha256"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("报告未登记在 parity/guard/manifest.json recorded.files 中：{latest}"))?;
    if !is_hex_digest(recorded_sha, 64) || recorded_sha != report_file_sha256 {
        return Err(format!(
            "报告文件哈希与 parity/guard/manifest.json 不一致（manifest={recorded_sha}，实际={report_file_sha256}）"
        ));
    }

    Ok(ParitySummary {
        total,
        cli,
        http,
        session,
        fuzz,
        generated_at,
        os: os.to_string(),
    })
}

fn validate_m9_baselines(lock: &Value, records: &[(String, Value)], expected_count: u64) -> Result<usize, String> {
    let lock_version = required_str(lock, "version")?;
    let lock_tree = required_str(lock, "tree_sha256")?;
    if records.len() as u64 != expected_count {
        return Err(format!(
            "parity/baselines 应有 {expected_count} 个 record.json，实际 {}",
            records.len()
        ));
    }
    for (path, record) in records {
        let baseline_lock = record
            .pointer("/source/lock")
            .filter(|value| value.is_object())
            .ok_or_else(|| format!("{path} 缺少 `source.lock`"))?;
        let version = required_str(baseline_lock, "version")?;
        let tree = required_str(baseline_lock, "tree_sha256")?;
        if version != lock_version || tree != lock_tree {
            return Err(format!(
                "{path} 的 source.lock 与 UPSTREAM.lock 不一致（基线 {version}/{tree}，锁 {lock_version}/{lock_tree}）"
            ));
        }
    }
    Ok(records.len())
}

/// A-M9-06：Windows 原生 L1–L4 零回归——读取 `parity/reports/` 最新全量报告并核对来源、套件明细、基线锁与 guard 清单。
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
    let report_text = repo.text(latest);
    let Ok(report) = serde_json::from_str::<Value>(&report_text) else {
        return bad(format!("{latest} 不是合法 JSON"), "runtime");
    };
    let lock_text = repo.text("UPSTREAM.lock");
    let Ok(lock) = serde_json::from_str::<Value>(&lock_text) else {
        return bad("UPSTREAM.lock 不是合法 JSON", "static");
    };
    let manifest = serde_json::from_str::<Value>(&repo.text("parity/guard/manifest.json")).ok();
    let report_file_sha256 = crate::util::sha256_hex(report_text.as_bytes());
    let summary = match validate_m9_parity_report(latest, &report, &lock, manifest.as_ref(), &report_file_sha256) {
        Ok(summary) => summary,
        Err(error) => return bad(format!("{latest}：A-M9-06 报告校验失败：{error}"), "runtime"),
    };

    let mut files = Vec::new();
    walk(&repo.root.join("parity/baselines"), "json", &mut files);
    files.sort();
    let mut records = Vec::with_capacity(files.len());
    for path in files {
        let relative = path
            .strip_prefix(&repo.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(record) = serde_json::from_str::<Value>(&read_text(&path)) else {
            return bad(format!("{relative} 不是合法 JSON"), "runtime");
        };
        records.push((relative, record));
    }
    if let Err(error) = validate_m9_baselines(&lock, &records, summary.total) {
        return bad(format!("{latest}：A-M9-06 基线校验失败：{error}"), "runtime");
    }
    ok(
        format!(
            "{latest}（generated_at {}，os={}）：L1–L4 全量 {} 条、0 fail / 0 drift（cli {} / http {} / session {} / fuzz {}）；{} 个基线 record.json 与 UPSTREAM.lock {}（tree {}）一致，报告文件哈希 {} 已登记于 guard",
            summary.generated_at,
            summary.os,
            summary.total,
            summary.cli,
            summary.http,
            summary.session,
            summary.fuzz,
            records.len(),
            required_str(&lock, "version").unwrap_or("?"),
            required_str(&lock, "tree_sha256").unwrap_or("?"),
            report_file_sha256
        ),
        "runtime",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: &str = "parity/reports/parity-9.9.9-2026-12-31.json";
    const REPORT_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn suite(name: &str, total: usize) -> Value {
        let cases: Vec<Value> = (0..total)
            .map(|index| {
                serde_json::json!({
                    "name": format!("{name}-{index}"),
                    "status": "pass",
                    "baseline_drift": [],
                    "differences": []
                })
            })
            .collect();
        serde_json::json!({
            "suite": name,
            "total": total,
            "pass": total,
            "fail": 0,
            "baseline_drift": 0,
            "cases": cases
        })
    }

    fn fixture_lock() -> Value {
        serde_json::json!({
            "version": "0.2.2",
            "files": 62,
            "lines": 29785,
            "tree_sha256": "1111111111111111111111111111111111111111111111111111111111111111"
        })
    }

    fn fixture_report() -> Value {
        serde_json::json!({
            "generated_at": "2026-12-31T00:00:00+00:00",
            "source_digest": "2222222222222222222222222222222222222222222222222222222222222222",
            "source": {
                "binary": "E:\\target\\freehand.exe",
                "binary_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
                "git_commit": "3333333333333333333333333333333333333333",
                "arch": "x86_64",
                "os": "windows",
                "dirty": false
            },
            "upstream": {
                "version": "0.2.2",
                "tree_sha256": "1111111111111111111111111111111111111111111111111111111111111111"
            },
            "totals": {
                "pass": 124,
                "total": 124,
                "fail": 0,
                "baseline_drift": 0
            },
            "suites": [
                suite("cli", 31),
                suite("http", 31),
                suite("session", 31),
                suite("fuzz", 31)
            ]
        })
    }

    fn fixture_manifest() -> Value {
        serde_json::json!({
            "recorded": {
                "files": {
                    "parity/reports/parity-9.9.9-2026-12-31.json": { "sha256": REPORT_SHA }
                }
            }
        })
    }

    fn validate(report: &Value, manifest: &Value) -> Result<ParitySummary, String> {
        validate_m9_parity_report(LATEST, report, &fixture_lock(), Some(manifest), REPORT_SHA)
    }

    #[test]
    fn parity_report_validation_accepts_complete_evidence() {
        let summary = validate(&fixture_report(), &fixture_manifest()).expect("complete report");
        assert_eq!(summary.total, 124);
        assert_eq!(summary.cli + summary.http + summary.session + summary.fuzz, 124);
    }

    #[test]
    fn parity_report_validation_rejects_minimal_forgery_and_tampered_totals() {
        let minimal = serde_json::json!({
            "generated_at": "2026-12-31T00:00:00+00:00",
            "source_digest": "2222222222222222222222222222222222222222222222222222222222222222",
            "upstream": {
                "version": "0.2.2",
                "tree_sha256": "1111111111111111111111111111111111111111111111111111111111111111"
            }
        });
        let error = validate(&minimal, &fixture_manifest()).unwrap_err();
        assert!(error.contains("source"), "unexpected error: {error}");

        let mut no_arch = fixture_report();
        no_arch["source"].as_object_mut().unwrap().remove("arch");
        let error = validate(&no_arch, &fixture_manifest()).unwrap_err();
        assert!(error.contains("arch"), "unexpected error: {error}");

        let mut tampered = fixture_report();
        tampered["totals"]["pass"] = serde_json::json!(123);
        let error = validate(&tampered, &fixture_manifest()).unwrap_err();
        assert!(error.contains("totals"), "unexpected error: {error}");

        let mut missing_case = fixture_report();
        missing_case["suites"][0]["cases"].as_array_mut().unwrap().pop();
        let error = validate(&missing_case, &fixture_manifest()).unwrap_err();
        assert!(error.contains("cases 数量"), "unexpected error: {error}");
    }

    #[test]
    fn parity_report_validation_rejects_missing_suite_or_guard_record() {
        let mut report = fixture_report();
        report["suites"].as_array_mut().unwrap().pop();
        let error = validate(&report, &fixture_manifest()).unwrap_err();
        assert!(error.contains("恰好有 4 套"), "unexpected error: {error}");

        let no_record = serde_json::json!({ "recorded": { "files": {} } });
        let error = validate(&fixture_report(), &no_record).unwrap_err();
        assert!(error.contains("未登记"), "unexpected error: {error}");

        let wrong_hash = serde_json::json!({
            "recorded": { "files": { "parity/reports/parity-9.9.9-2026-12-31.json": { "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" } } }
        });
        let error = validate(&fixture_report(), &wrong_hash).unwrap_err();
        assert!(error.contains("哈希"), "unexpected error: {error}");
    }

    #[test]
    fn parity_report_validation_rejects_baseline_lock_mismatch() {
        let lock = fixture_lock();
        let mut record = serde_json::json!({
            "source": {
                "lock": {
                    "version": "0.2.2",
                    "tree_sha256": "1111111111111111111111111111111111111111111111111111111111111111"
                }
            }
        });
        assert_eq!(
            validate_m9_baselines(&lock, &[("record.json".to_string(), record.clone())], 1).unwrap(),
            1
        );
        record["source"]["lock"]["version"] = serde_json::json!("0.2.1");
        let error = validate_m9_baselines(&lock, &[("record.json".to_string(), record)], 1).unwrap_err();
        assert!(error.contains("不一致"), "unexpected error: {error}");
    }
}
