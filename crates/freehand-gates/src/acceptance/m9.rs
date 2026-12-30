use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// M9：Windows 专项六条（tools/acceptance/m9.py）

pub(super) fn m9_missing(repo: &mut Repo, rel: &str, wanted: &[(&str, &str)]) -> Vec<String> {
    if !repo.exists(rel) {
        return vec![format!("缺文件 {rel}")];
    }
    let text = repo.text(rel);
    wanted
        .iter()
        .filter(|(token, _)| !text.contains(token))
        .map(|(token, why)| format!("{rel} 缺{why}（`{token}`）"))
        .collect()
}

pub(super) fn m9_verdict(gaps: Vec<String>, evidence: impl Into<String>) -> Outcome {
    if gaps.is_empty() {
        return ok(evidence, "existence");
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for gap in gaps {
        if seen.insert(gap.clone()) {
            out.push(gap);
        }
    }
    bad(out.join("；"), "existence")
}

pub(super) fn check_m9(repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "A-M9-01" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-core/src/paths.rs",
                &[
                    ("pub fn strip_verbatim(", "`verbatim drive prefix 剥离"),
                    ("VERBATIM_UNC_PREFIX", "`verbatim UNC prefix → `server/share`"),
                    ("pub fn normalize_path_for(", "分隔符/重复分隔符/尾分隔符归一"),
                    ("pub fn compare_key_for(", "大小写无关比较键"),
                    ("pub fn is_drive_relative(", "盘符相对识别"),
                    ("pub fn absolute_from_drive_relative(", "盘符相对拼接（注入 cwd，可测）"),
                    ("pub fn resolve(", "`Path.resolve()` 语义（存在前缀 + 缺失尾巴）"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-core/tests/paths.rs",
                &[
                    (
                        "fn the_verbatim_drive_prefix_is_stripped",
                        "`verbatim drive prefix 用例",
                    ),
                    ("fn the_verbatim_unc_prefix_becomes_a_plain_unc_path", "UNC 用例"),
                    ("fn comparison_ignores_case_and_separator_spelling", "大小写用例"),
                    ("fn drive_relative_paths_are_recognised_and_joined", "盘符相对用例"),
                ],
            ));
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-core/tests/paths_fs.rs",
                &[
                    (
                        "fn canonicalize_really_adds_the_verbatim_prefix_and_resolve_removes_it",
                        "真实 canonicalize 的 `verbatim drive prefix 用例",
                    ),
                    (
                        "fn the_verbatim_unc_form_and_the_plain_unc_form_are_the_same_path",
                        "真实 UNC 拼写用例",
                    ),
                    (
                        "fn a_lower_cased_spelling_reaches_the_real_directory_and_compares_equal",
                        "真实大小写用例",
                    ),
                    (
                        "fn a_drive_relative_name_lands_on_its_own_drive_not_on_the_process_drive",
                        "真实盘符相对用例",
                    ),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-core/src/paths.rs 有四类规则；crates/freehand-core/tests/paths.rs 与 crates/freehand-core/tests/paths_fs.rs 各含 `verbatim drive prefix/UNC/大小写/盘符相对的断言，后者用真实 `canonicalize` 与真实目录，而不只是字符串字面量（由 cargo test 执行）")
        }
        "A-M9-02" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-agent/src/bash.rs",
                &[
                    (".args([\"-lc\", command])", "真实 `bash -lc` 调用"),
                    ("CREATE_NEW_PROCESS_GROUP", "子进程独立进程组（`taskkill /T` 的前提）"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/bash_lc_semantics.rs",
                &[
                    (
                        "fn quoting_survives_the_windows_command_line_and_the_login_shell",
                        "引号用例（三层转义）",
                    ),
                    (
                        "fn a_pipeline_runs_every_stage_and_reports_the_last_status",
                        "管道用例（含 pipefail）",
                    ),
                    ("fn exit_codes_are_reported_verbatim", "退出码用例（含 127）"),
                    (
                        "fn policy_environment_reaches_the_login_shell",
                        "环境变量用例（含 FREEHAND_SESSION）",
                    ),
                    ("a b|c d|e'f", "引号期望字节"),
                    ("pipefail", "管道语义断言"),
                    ("assert_eq!(outcome.rc, 127", "命令不存在退出码断言"),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-agent/src/bash.rs 以 `-lc` 启动真实 bash；crates/freehand-agent/tests/bash_lc_semantics.rs 覆盖引号/管道/退出码/环境变量四类并断言字节（cargo test 执行）；与上游的跨实现逐项对账登记在 A-M9-06（Windows 上的 parity 报告）")
        }
        "A-M9-03" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-agent/src/bash.rs",
                &[
                    (".args([\"/F\", \"/T\", \"/PID\"", "`taskkill /F /T /PID`（遍历后代树）"),
                    ("pub fn kill_tree(", "统一的进程树终止入口"),
                    ("CREATE_NEW_PROCESS_GROUP", "子进程独立进程组"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/windows_bash.rs",
                &[
                    ("fn a_timeout_kills_the_grandchild_too", "超时后子进程消失（已有用例）"),
                    ("pid_alive", "`tasklist` 存活判定"),
                ],
            ));
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/windows_process_tree.rs",
                &[
                    (
                        "fn a_timeout_removes_the_whole_tree_including_the_grandchild",
                        "孙进程超时用例",
                    ),
                    (
                        "fn cancellation_removes_the_whole_tree_including_the_grandchild",
                        "孙进程取消用例",
                    ),
                    ("wait_for_tree", "三层 pid 就绪（先证明活着）"),
                    ("wait_until_gone", "kill 之后逐个消失"),
                    ("vec![false, false, false]", "三个 pid 全消失的断言"),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-agent/src/bash.rs 的 `kill_tree` 走 `taskkill /F /T /PID`；crates/freehand-agent/tests/windows_bash.rs 覆盖子进程，crates/freehand-agent/tests/windows_process_tree.rs 用 shell → 原生 python → ping 三层树，先断言三层都活着、再断言 `tasklist` 三个 pid 全消失（超时与取消两条路径；MSYS fork 的嵌套 shell 边界写在测试头）")
        }
        _ => check_m9_rest(repo, cid),
    }
}

pub(super) fn check_m9_rest(repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "A-M9-04" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-core/src/lock.rs",
                &[
                    ("LockFileEx", "Windows `LockFileEx` 独占锁"),
                    ("LOCKFILE_EXCLUSIVE_LOCK", "独占标志"),
                    ("LOCKFILE_FAIL_IMMEDIATELY", "非阻塞探测"),
                    ("pub fn acquire(", "带期限的获取"),
                    ("pub fn try_acquire(", "非阻塞获取"),
                    ("pub fn busy(", "独立探测"),
                    ("session_lock_path", "`.state/session.lock` 的会话路径"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-session/tests/session_lock.rs",
                &[
                    (
                        "fn a_second_process_is_refused_while_the_first_holds_the_session_lock",
                        "先持锁后第二个进程被拒",
                    ),
                    (
                        "fn a_freshly_started_process_is_refused_while_the_parent_holds_the_lock",
                        "反向顺序（父先持锁）",
                    ),
                    ("fn session_lock_helper_holds_the_lock", "第一进程 helper"),
                    ("fn session_lock_helper_tries_once", "第二进程 helper"),
                    ("std::env::current_exe", "真的再起一个进程（不是第二条句柄）"),
                    ("\"--exact\"", "只跑 helper 测试"),
                    ("std::env::var(\"FH_LOCK_SESSION\")", "helper 无环境变量时默认不跑"),
                    ("io::ErrorKind::WouldBlock", "非阻塞获取被拒"),
                    ("io::ErrorKind::TimedOut", "带期限获取超时"),
                    ("lock::busy", "独立探测看到他人持锁"),
                ],
            ));
            let has_freehand_lock = repo.exists("crates/freehand-core/src/lock.rs")
                && repo.text("crates/freehand-core/src/lock.rs").contains("FREEHAND_LOCK");
            let note = if has_freehand_lock {
                "`FREEHAND_LOCK` 在场"
            } else {
                "实现未提供 `FREEHAND_LOCK` 变量（锁是 `.state/session.lock` + `LockFileEx`）"
            };
            m9_verdict(gaps, format!("crates/freehand-core/src/lock.rs 用 `LockFileEx` 实现 `acquire`/`try_acquire`/`busy`；crates/freehand-session/tests/session_lock.rs 用 `current_exe()` 再起一个真实进程跑同一 `lock::acquire`，断言第二端 `WouldBlock`/`TimedOut`、持锁者退出后锁可再取（双向顺序）；{note}"))
        }
        "A-M9-05" => {
            let file = "crates/freehand-tui/src/clipboard.rs";
            if !repo.exists(file) {
                return bad(format!("{file} 不存在"), "existence");
            }
            // 2026-12-22 文件拆分：真机回环用例在 `clipboard/tests.rs`（`mod tests;`），两处一起读。
            let tests_file = "crates/freehand-tui/src/clipboard/tests.rs";
            let mut source = repo.text(file);
            if repo.exists(tests_file) {
                source.push('\n');
                source.push_str(&repo.text(tests_file));
            }
            let anchors: [(&str, bool); 7] = [
                (
                    "文本写入：Win32 CF_UNICODETEXT",
                    source.contains("fn set_text(") && source.contains("CF_UNICODETEXT"),
                ),
                ("文本回退：OSC 52", source.contains("fn osc52(")),
                (
                    "取图：Win32 PNG/CF_DIB 解码",
                    source.contains("fn image_png(") && source.contains("fn dib_to_rgba("),
                ),
                ("取图编码：PNG（存储块 + CRC/Adler）", source.contains("fn encode_png(")),
                ("取图回退：PowerShell CF_DIB", source.contains("fn windows_script(")),
                (
                    "真机回环用例：文本",
                    source.contains("windows_text_round_trip_through_the_real_clipboard"),
                ),
                (
                    "真机回环用例：图片",
                    source.contains("windows_image_round_trip_through_the_real_clipboard"),
                ),
            ];
            let missing: Vec<&str> = anchors
                .iter()
                .filter(|(_, found)| !found)
                .map(|(name, _)| *name)
                .collect();
            if !missing.is_empty() {
                return bad(format!("缺：{}", missing.join("、")), "existence");
            }
            let attached = repo.exists("crates/freehand-cli/src/live.rs")
                && repo.text("crates/freehand-cli/src/live.rs").contains("fn paste_image");
            // 0.2.1 refactor: `submit_with_images` lives in `agent/submit.rs` (declared by `mod submit;` in agent.rs).
            let agent_rs = "crates/freehand-agent/src/agent.rs";
            let agent_submit = "crates/freehand-agent/src/agent/submit.rs";
            let images = repo.exists(agent_rs)
                && repo.text(agent_rs).contains("mod submit;")
                && repo.exists(agent_submit)
                && repo.text(agent_submit).contains("pub fn submit_with_images");
            if !attached || !images {
                return manual(
                    "两条链路已有代码锚点，但图片附件（paste_image → submit_with_images）尚未接线",
                    "",
                );
            }
            ok("文本与取图各有 Win32 API 链路（`CF_UNICODETEXT`；`PNG`/`CF_DIB`→PNG，零依赖 PNG 编码器），保留 pbcopy/wl-copy/xclip/clip 与 OSC 52 回退；图片经 `[Image #n]` → `submit_with_images` 进入 transcript。两条真机剪贴板回环用例 2026-12-05 在本机通过（台账第 176 条）", "existence")
        }
        "A-M9-06" => {
            let dir = repo.root.join("parity/reports");
            let mut reports: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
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
            // Provenance (F95): a report only proves anything if it names when it ran, which upstream baseline it
            // ran against, and a digest of the tree that produced it. The pre-2026-12-18 report is a byte copy of the
            // 0.1.4 report and carries none of these, so it can no longer auto-pass.
            let generated_at = report.get("generated_at").and_then(Value::as_str).unwrap_or_default();
            let upstream = report.get("upstream").cloned().unwrap_or(Value::Null);
            let report_tree = upstream.get("tree_sha256").and_then(Value::as_str).unwrap_or_default();
            let report_version = upstream.get("version").and_then(Value::as_str).unwrap_or_default();
            let source_digest = report.get("source_digest").and_then(Value::as_str).unwrap_or_default();
            if generated_at.is_empty()
                || source_digest.is_empty()
                || report_tree != lock_tree
                || report_version != lock_version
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
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let get_suite = |name: &str| {
                suites
                    .iter()
                    .find(|r| r.get("suite").and_then(|v| v.as_str()) == Some(name))
                    .cloned()
            };
            let missing: Vec<&str> = ["cli", "http", "session", "fuzz"]
                .iter()
                .filter(|s| get_suite(s).is_none())
                .copied()
                .collect();
            if !missing.is_empty() {
                return bad(
                    format!("{latest} 缺少套件 {missing:?}；A-M9-06 要求 L1–L4（cli/http/session/fuzz）全覆盖"),
                    "runtime",
                );
            }
            let fail = totals.get("fail").and_then(|v| v.as_u64()).unwrap_or(0);
            let drift = totals.get("baseline_drift").and_then(|v| v.as_u64()).unwrap_or(0);
            let total = totals.get("total").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            if fail != 0 || drift != 0 {
                return bad(
                    format!("{latest}：fail={fail} / baseline_drift={drift}（共 {total} 条），Windows 上的 L1–L4 与上游并非零差异"),
                    "runtime",
                );
            }
            let n = |s: &str| {
                get_suite(s)
                    .and_then(|r| r.get("total").map(|v| v.to_string()))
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
        other => bad(format!("{other} 未登记在 M9 检查器中"), "existence"),
    }
}
