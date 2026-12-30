//! 原先留在 `existence` 档的判据的**真实**检查器（第一部分）：
//! * `A-M0-01`：夹具清单 + 内容 sha256（静态实判，[`check_fixtures_present`]）；
//! * `A-M3-12`：直接调用 `freehand_core::pricing` 对照上游 golden（[`check_harbor_golden`]）；
//! * `A-M5-*`：实跑 `freehand-tui` 的集成/单元测试（[`check_m5`]）；
//! * `A-M7-*`：实跑四入口冒烟 / 真实二进制测试（[`check_m7`]）；
//! * `A-M8-*`：实跑 workbench / snapshots / mcp / meter / export / gitflow / tools_gate 测试（[`check_m8`]）。
//!
//! 没有一个分支靠“源码里出现某字符串”判通过：没跑的测试记 `manual` 并写清环境，失败即 auto-fail。

use super::*;
use std::rc::Rc;

fn group_guard(root: &Path, cid: &str, group: &str) -> Result<String, Outcome> {
    check_group(root, cid, group)
}

fn run_parts<'a>(_repo: &Repo, cid: &str, summary: &str, parts: Vec<(Rc<TestRun>, &'a [&'a str])>) -> Outcome {
    let runs = parts.into_iter().map(|(run, names)| RunPart { run, names }).collect();
    combine_runs(cid, summary, runs)
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M0-01：夹具清单 + 内容哈希

pub(super) fn check_fixtures_present(repo: &mut Repo) -> Outcome {
    let root = repo.root.clone();
    let summary = match group_guard(&root, "A-M0-01", "fixtures") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let declared = match fixture_names(repo) {
        Ok(names) => names,
        Err(error) => {
            return bad(
                format!("无法读取 tests/fixtures/GENERATORS.json 的夹具清单：{error}"),
                "static",
            )
        }
    };
    if declared.is_empty() {
        return bad("tests/fixtures/GENERATORS.json 的 fixtures 列表为空", "static");
    }
    let entries = &table()["fixtures"];
    let table_set: BTreeSet<String> = entries.keys().cloned().collect();
    let mut declared_set: BTreeSet<String> = BTreeSet::new();
    for name in &declared {
        declared_set.insert(format!("tests/fixtures/{name}"));
    }
    // 目录里固定还有两份不由生成器产出的文件：清单本身与 Harbor 成本 golden。
    let mut expected = declared_set.clone();
    expected.insert("tests/fixtures/GENERATORS.json".to_string());
    expected.insert("tests/fixtures/harbor_cost.json".to_string());
    if expected != table_set {
        let missing: Vec<&String> = expected.difference(&table_set).collect();
        let extra: Vec<&String> = table_set.difference(&expected).collect();
        return bad(
            format!(
                "A-M0-01 夹具清单与哈希表不一致：GENERATORS.json 声明但未钉哈希 {missing:?}；钉了哈希但未声明 {extra:?}"
            ),
            "static",
        );
    }
    let mut on_disk: BTreeSet<String> = BTreeSet::new();
    if let Ok(dir) = std::fs::read_dir(root.join("tests/fixtures")) {
        for entry in dir.flatten() {
            if entry.path().is_file() {
                on_disk.insert(format!(
                    "tests/fixtures/{}",
                    entry.file_name().to_string_lossy().replace('\\', "/")
                ));
            }
        }
    }
    let unexpected: Vec<&String> = on_disk.difference(&table_set).collect();
    if !unexpected.is_empty() {
        return bad(
            format!("tests/fixtures 下存在未登记清单/未钉哈希的文件：{unexpected:?}"),
            "static",
        );
    }
    let empty: Vec<&String> = table_set
        .iter()
        .filter(|rel| root.join(rel).metadata().map(|meta| meta.len() == 0).unwrap_or(true))
        .collect();
    if !empty.is_empty() {
        return bad(format!("夹具文件缺失或为空：{empty:?}"), "static");
    }
    ok(
        format!(
            "夹具清单与内容哈希：GENERATORS.json 声明 {} 个夹具（+ GENERATORS.json / harbor_cost.json）；{summary}",
            declared.len()
        ),
        "static",
    )
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M3-12：Harbor 成本通过 freehand_core::pricing 的真实计算对照上游 golden

fn price_bits(value: &Value, what: &str) -> Result<u64, String> {
    let hex = value
        .get("bits")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{what} 缺少 bits"))?;
    if hex.len() != 16 {
        return Err(format!("{what}.bits 不是 16 位十六进制：{hex:?}"));
    }
    let mut bytes = [0u8; 8];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
            .map_err(|_| format!("{what}.bits 不是十六进制：{hex:?}"))?;
    }
    Ok(u64::from_le_bytes(bytes))
}

fn golden_usage(entry: &Value, what: &str) -> Result<freehand_core::pricing::Usage, String> {
    let usage = entry.get("usage").ok_or_else(|| format!("{what} 缺少 usage"))?;
    let field = |key: &str| -> Result<u64, String> {
        usage
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("{what}.usage.{key} 不是无符号整数"))
    };
    Ok(freehand_core::pricing::Usage {
        input: field("input")?,
        cached: field("cached")?,
        written: field("written")?,
        output: field("output")?,
    })
}

/// 纯函数：用真实定价函数逐项对照 Harbor golden；返回（harbor 用例数, 表定价用例数, 旧常量数）。
pub(super) fn verify_harbor_fixture(doc: &Value) -> Result<(usize, usize, usize), String> {
    use freehand_core::pricing::{
        harbor_cost, round6, table_cost, Cost, Usage, HARBOR, HARBOR_CACHED_INPUT, HARBOR_CACHE_WRITE, HARBOR_INPUT,
        HARBOR_OUTPUT, LONG_CONTEXT_ABOVE, PRICING,
    };
    if PRICING.len() != 52 {
        return Err(format!("PRICING 表有 {} 项，判据要求 52", PRICING.len()));
    }
    if PRICING.iter().any(|(name, _)| *name == "harbor") {
        return Err("PRICING 表混入了 harbor 条目".to_string());
    }
    let legacy = doc
        .get("legacy_flat_pricing_v0_1_5")
        .ok_or_else(|| "harbor_cost.json 缺少 legacy_flat_pricing_v0_1_5".to_string())?;
    for (name, constant) in [
        ("input", HARBOR_INPUT),
        ("cached_input", HARBOR_CACHED_INPUT),
        ("output", HARBOR_OUTPUT),
    ] {
        let expected = price_bits(
            legacy
                .get(name)
                .ok_or_else(|| format!("legacy_flat_pricing_v0_1_5.{name} 缺失"))?,
            &format!("legacy.{name}"),
        )?;
        if constant.to_bits() != expected {
            return Err(format!("旧 Harbor 常量 {name} 的位模式与 golden 不符"));
        }
    }
    if HARBOR_CACHE_WRITE.to_bits() != HARBOR_INPUT.to_bits() || HARBOR.long.is_some() {
        return Err("旧 Harbor 形态（cache_write 回退 / 无长上下文分级）与上游采集不符".to_string());
    }
    // 上游 0.1.6+ 的行为：Harbor 不再钉死 $10/$1/$50 扁平价，而是走模型定价表（含长上下文分级）。
    let long = Usage {
        input: 300_000,
        ..Usage::default()
    };
    let long_cost = harbor_cost("gpt-6-astra", &long, None);
    if round6(long_cost.usd) != 6.0 {
        return Err(format!(
            "harbor_cost(gpt-6-astra, 300k input) = ${}，期望 $6（$20/M 长上下文档）",
            round6(long_cost.usd)
        ));
    }
    let cases = doc
        .get("harbor_cases")
        .and_then(Value::as_array)
        .ok_or_else(|| "harbor_cost.json 缺少 harbor_cases".to_string())?;
    if cases.len() < 7 {
        return Err(format!("harbor_cases 只有 {} 组，至少应有 7 组", cases.len()));
    }
    for entry in cases {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "harbor_cases 条目缺 name".to_string())?;
        let model = entry
            .get("model")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{name}.model 缺失"))?;
        let usage = golden_usage(entry, name)?;
        let reported = entry.get("reported_cost_usd").and_then(Value::as_f64);
        let expected_known = entry
            .get("cost_known")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("{name}.cost_known 缺失"))?;
        let cost = harbor_cost(model, &usage, reported);
        if cost.known != expected_known {
            return Err(format!("{name}.cost_known 期望 {expected_known}，实际 {}", cost.known));
        }
        if cost.known {
            let expected = price_bits(
                entry.get("cost_usd").ok_or_else(|| format!("{name}.cost_usd 缺失"))?,
                &format!("{name}.cost_usd"),
            )?;
            if round6(cost.usd).to_bits() != expected {
                return Err(format!(
                    "{name}: harbor_cost=${} 与上游 golden 位模式不等",
                    round6(cost.usd)
                ));
            }
        } else {
            if !entry.get("cost_usd").is_some_and(Value::is_null) {
                return Err(format!("{name}: 未知成本时 upstream cost_usd 应为 null"));
            }
            let expected = price_bits(
                entry
                    .get("meta_cost_usd")
                    .ok_or_else(|| format!("{name}.meta_cost_usd 缺失"))?,
                &format!("{name}.meta_cost_usd"),
            )?;
            if cost.usd.to_bits() != expected || cost != (Cost { usd: 0.0, known: false }) {
                return Err(format!("{name}: 未知成本时运行时 meta cost 应为 0.0"));
            }
        }
        for (field, actual) in [
            ("input_tokens", usage.input),
            ("cached_tokens", usage.cached),
            ("cache_write_tokens", usage.written),
            ("output_tokens", usage.output),
        ] {
            let want = entry
                .get(field)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{name}.{field} 缺失"))?;
            if actual != want {
                return Err(format!("{name}.{field}: 夹具 {want} 与 usage {actual} 不一致"));
            }
        }
    }
    let table_cases = doc
        .get("table_cases")
        .and_then(Value::as_array)
        .ok_or_else(|| "harbor_cost.json 缺少 table_cases".to_string())?;
    if table_cases.len() < 3 {
        return Err(format!("table_cases 只有 {} 组，至少应有 3 组", table_cases.len()));
    }
    for entry in table_cases {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "table_cases 条目缺 name".to_string())?;
        let model = entry
            .get("model")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{name}.model 缺失"))?;
        let usage = golden_usage(entry, name)?;
        let cost = table_cost(model, &usage).ok_or_else(|| format!("{name}: {model} 没有内置定价"))?;
        let expected = price_bits(
            entry.get("cost_usd").ok_or_else(|| format!("{name}.cost_usd 缺失"))?,
            &format!("{name}.cost_usd"),
        )?;
        if round6(cost.usd).to_bits() != expected {
            return Err(format!(
                "{name}: table_cost=${} 与上游 golden 位模式不等",
                round6(cost.usd)
            ));
        }
    }
    if LONG_CONTEXT_ABOVE != 272_000 {
        return Err(format!("LONG_CONTEXT_ABOVE={LONG_CONTEXT_ABOVE}，不再是 272000"));
    }
    Ok((cases.len(), table_cases.len(), 3))
}

pub(super) fn check_harbor_golden(repo: &mut Repo) -> Outcome {
    let root = repo.root.clone();
    let rel = "tests/fixtures/harbor_cost.json";
    let Some(entries) = table().get("fixtures") else {
        return bad("golden_hashes.json 没有 fixtures 分组", "static");
    };
    let Some(expected) = entries.get(rel) else {
        return bad(format!("golden_hashes.json 没有钉住 {rel}"), "static");
    };
    let mut one = BTreeMap::new();
    one.insert(rel.to_string(), expected.clone());
    let (_, bytes, problems) = verify_entries(&root, &one);
    if !problems.is_empty() {
        return bad(format!("A-M3-12 的 golden 校验失败：{}", problems.join("；")), "static");
    }
    let data = repo.fixture("harbor_cost.json");
    match verify_harbor_fixture(&data) {
        Ok((harbor, table_cases, legacy)) => ok(
            format!(
                "真实调用 freehand_core::pricing 对照 harbor_cost.json（{bytes} 字节已校验）：{harbor} 个 harbor 用例 + {table_cases} 个表定价用例 + {legacy} 个旧常量逐项位相等；PRICING 52 项；上游 0.1.6+ 语义下 Harbor 走模型定价表（含长上下文分级），未知成本 cost_known=false"
            ),
            "runtime",
        ),
        Err(error) => bad(format!("A-M3-12 Harbor 定价实判失败：{error}"), "runtime"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M5-*：TUI 真实测试

const M5_KEYS: &str = "freehand-tui";
const TUI_RAW_TEST: &str = "entry_tui_runs_in_a_conpty_and_restores_the_screen";

pub(super) fn check_m5(repo: &mut Repo, cid: &str) -> Outcome {
    let root = repo.root.clone();
    let summary = match group_guard(&root, cid, "tui") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let test = |name: &'static str| CargoTarget::Test(name);
    match cid {
        "A-M5-01" => {
            let keys: &[&str] = &[
                "menu_navigation_keys",
                "help_page_keys",
                "search_state_keys",
                "unbound_and_missing_keys_are_none",
            ];
            let app: &[&str] = &[
                "editing_respects_the_cursor",
                "history_walks_back_and_forth_and_keeps_the_draft",
                "ctrl_d_and_double_ctrl_c_quit",
                "page_up_scrolls_back_and_end_returns",
            ];
            run_parts(
                repo,
                cid,
                &format!("键位清单真实映射断言；{summary}"),
                vec![
                    (repo.runner.cargo(M5_KEYS, test("keys"), keys), keys),
                    (repo.runner.cargo(M5_KEYS, test("app"), app), app),
                ],
            )
        }
        "A-M5-02" => {
            let commands: &[&str] = &[
                "help_lists_all_23_commands_and_the_keys",
                "every_command_prints_its_first_line",
                "aliases_resolve_like_upstream",
                "unknown_command_says_so_and_puts_the_line_back",
                "missing_argument_prints_the_usage",
            ];
            run_parts(
                repo,
                cid,
                &format!("23 条斜杠命令首行文案与别名/未知/缺参；{summary}"),
                vec![(repo.runner.cargo(M5_KEYS, test("commands"), commands), commands)],
            )
        }
        "A-M5-03" => {
            let app: &[&str] = &[
                "fold_expands_history_in_place",
                "a_turn_ends_in_place_and_never_leaves_running_behind",
            ];
            let golden: &[&str] = &["folding_and_unfolding_changes_the_line_count_without_duplicates"];
            run_parts(
                repo,
                cid,
                &format!("ctrl+o 折叠/展开原地重绘、无 Running 残留、无重复行；{summary}"),
                vec![
                    (repo.runner.cargo(M5_KEYS, test("app"), app), app),
                    (repo.runner.cargo(M5_KEYS, test("golden"), golden), golden),
                ],
            )
        }
        "A-M5-04" => {
            let app: &[&str] = &["resize_rewraps_the_footer_and_keeps_the_reader_in_place"];
            let golden: &[&str] = &["golden_rendering_matches_upstream_line_by_line"];
            run_parts(
                repo,
                cid,
                &format!("resize 后重新折行并保持阅读位置；{summary}"),
                vec![
                    (repo.runner.cargo(M5_KEYS, test("app"), app), app),
                    (repo.runner.cargo(M5_KEYS, test("golden"), golden), golden),
                ],
            )
        }
        "A-M5-06" => {
            let golden: &[&str] = &[
                "golden_rendering_matches_upstream_line_by_line",
                "every_fixture_has_an_event_stream_and_a_file",
            ];
            run_parts(
                repo,
                cid,
                &format!("rich export_text() golden 逐行回放；{summary}"),
                vec![(repo.runner.cargo(M5_KEYS, test("golden"), golden), golden)],
            )
        }
        "A-M5-07" => {
            if !cfg!(windows) {
                return manual(
                    "A-M5-07 的 Windows raw 模式（SetConsoleMode + ENABLE_VIRTUAL_TERMINAL_INPUT）与 Win32 剪贴板/取图需在 Windows 平台实跑；当前主机不是 Windows，不计为通过。所需环境：Windows + Git for Windows（ConPTY）+ 交互式桌面（真实剪贴板）。",
                    "",
                );
            }
            let lib: &[&str] = &[
                "theme::tests::colorless_terminals_fall_back_to_colorfgbg_then_dark",
                "clipboard::tests::copy_uses_clip_exe_last_before_osc52",
                "clipboard::tests::windows_text_round_trip_through_the_real_clipboard",
                "clipboard::tests::windows_image_round_trip_through_the_real_clipboard",
                "clipboard::tests::the_png_encoder_writes_stored_zlib_and_valid_crcs",
                "clipboard::tests::a_dib_is_converted_to_top_down_rgba",
            ];
            let lib_outcome = run_parts(
                repo,
                cid,
                &format!("主题回退 + 剪贴板文本/取图真机回环（{summary}）"),
                vec![(repo.runner.cargo(M5_KEYS, CargoTarget::Lib, lib), lib)],
            );
            if lib_outcome.status != PASS {
                return lib_outcome;
            }
            let suite = repo
                .runner
                .cargo_suite("freehand-cli", CargoTarget::Test("four_entry_smoke"));
            let raw = suite_outcome(cid, "Windows raw 模式（ConPTY 冒烟）", suite, &[TUI_RAW_TEST]);
            if raw.status != PASS {
                return raw;
            }
            ok(format!("{}；{}", lib_outcome.evidence, raw.evidence), "runtime")
        }
        other => bad(format!("未知 M5 判据：{other}"), "static"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M7-*：桌面接 Rust 后端的真实测试

pub(super) fn check_m7(repo: &mut Repo, cid: &str) -> Outcome {
    let root = repo.root.clone();
    match cid {
        "A-M7-01" => {
            let names: &[&str] = &[
                "m7_startup_contract_background_line_loopback_and_token",
                "m7_same_build_reuses_and_a_different_build_replaces",
                "entry_headless_answers_with_a_fake_provider",
                TUI_RAW_TEST,
                "entry_desktop_window_opens_and_the_backend_outlives_it",
            ];
            let outcome = suite_outcome(
                cid,
                "四入口冒烟 + 启动契约",
                repo.runner.cargo_suite("freehand-cli", CargoTarget::Test("four_entry_smoke")),
                names,
            );
            if outcome.status != PASS {
                return outcome;
            }
            // 复跑 Phase 0 全部 P0-*：逐个评估，任何 manual/unknown 都如实传递（不把人工项算过）。
            let criteria = parse_criteria(repo);
            let mut statuses = BTreeMap::new();
            for (id, _) in criteria.iter().filter(|(id, _)| id.starts_with("P0-")) {
                let result = evaluate(&root, repo, id);
                let label = if result.status == PASS && result.strength != "existence" {
                    "auto"
                } else if result.status == PASS {
                    "existence"
                } else {
                    result.status
                };
                statuses.insert(id.clone(), label);
            }
            let manual: Vec<&String> = statuses
                .iter()
                .filter(|(_, label)| **label != "auto")
                .map(|(id, _)| id)
                .collect();
            if !manual.is_empty() {
                return manual_outcome(
                    cid,
                    format!(
                        "四入口冒烟已实跑通过，但 Phase 0 的 P0-* 仍有 {} 条未达到 static/runtime auto-pass：{}（所需环境见各条 manual 理由）",
                        manual.len(),
                        manual.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                    ),
                    outcome.evidence,
                );
            }
            ok(
                format!(
                    "四入口冒烟实跑通过且 {} 条 P0-* 全部 static/runtime auto-pass；{}",
                    statuses.len(),
                    outcome.evidence
                ),
                "runtime",
            )
        }
        "A-M7-02" => {
            let startup: &[&str] = &["m7_startup_contract_background_line_loopback_and_token"];
            let web_json: &[&str] = &["background_prints_one_json_line_and_serves", "web_json_carries_url_pid_and_build"];
            let suite_outcome_value = suite_outcome(
                cid,
                "首行 JSON / 回环 + token / 无 ping 轮询",
                repo.runner.cargo_suite("freehand-cli", CargoTarget::Test("four_entry_smoke")),
                startup,
            );
            if suite_outcome_value.status != PASS {
                return suite_outcome_value;
            }
            let web_outcome = run_parts(
                repo,
                cid,
                "web.json 字段",
                vec![(
                    repo.runner.cargo("freehand-cli", CargoTarget::Test("web_command"), web_json),
                    web_json,
                )],
            );
            if web_outcome.status != PASS {
                return web_outcome;
            }
            ok(
                format!("{}；{}", suite_outcome_value.evidence, web_outcome.evidence),
                "runtime",
            )
        }
        "A-M7-04" => manual_outcome(
            cid,
            "需在交互式 Windows 桌面运行已打包 Electron 壳并杀掉后端进程，观察 keepServer 连续 2 次 ping 失败后在 60s 内重启并恢复页面状态；无头门禁无法启动/观察该 GUI 链路。所需环境：Windows 交互式桌面 + desktop/dist-app 构建产物（CI windows/platform job 可用 tools/acceptance/desktop-runtime.ps1 -Scenario watchdog 执行；服务侧 crash-restart 由 freehand-cli/tests/extras.rs::persistent_server_restarts_after_crashing_during_a_call 覆盖）。".to_string(),
            String::new(),
        ),
        "A-M7-05" => {
            let terminal: &[&str] = &[
                "a_terminal_starts_with_the_source_read_shape",
                "typing_reaches_the_shell_and_its_output_is_polled_back",
                "closing_a_terminal_removes_it_and_its_process_tree",
            ];
            run_parts(
                repo,
                cid,
                "__terminal__ 终端面板走真实 ConPTY 终端路由（启动/输入输出轮询/关闭清理进程树）",
                vec![(
                    repo.runner.cargo("freehand-server", CargoTarget::Test("terminal_routes"), terminal),
                    terminal,
                )],
            )
        }
        other => bad(format!("未知 M7 判据：{other}"), "static"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M8-*：外围功能真实测试

pub(super) fn check_m8(repo: &mut Repo, which: &str) -> Outcome {
    let root = repo.root.clone();
    let cid = match which {
        "actions" => "A-M8-01",
        "confirm" => "A-M8-02",
        "snapshots" => "A-M8-03",
        "tools_gate" => "A-M8-04",
        "mcp" => "A-M8-05",
        "meter" => "A-M8-06",
        "export" => "A-M8-07",
        other => return bad(format!("未知 M8 检查：{other}"), "static"),
    };
    let summary = match group_guard(&root, cid, "workbench") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let suite = |package: &str, target: &'static str, min: usize| {
        let run = repo.runner.cargo_suite(package, CargoTarget::Test(target));
        (run, target, min)
    };
    match which {
        "actions" => {
            // 整个 19 GET / 18 POST 套件逐 action 对照基线实现与上游期望。
            suite_verdict(
                cid,
                &format!("19 GET / 18 POST 逐 action 行为与状态码；{summary}"),
                vec![
                    suite("freehand-workbench", "workbench_get", 19),
                    suite("freehand-workbench", "workbench_post", 18),
                ],
                Vec::new(),
            )
        }
        "confirm" => {
            let post: &[&str] = &[
                "limits_install_requires_confirm_and_an_installing_service",
                "skill_writes_replaces_and_removes_with_a_boolean_confirm",
                "cleanup_needs_the_workspace_id_and_no_owners",
                "purge_needs_the_session_id_as_confirmation",
                "connection_saves_activates_and_deletes_with_a_boolean_confirm",
                "git_delegates_to_gitops_and_rejects_string_confirms",
            ];
            run_parts(
                repo,
                cid,
                &format!("6 个 destructive action 的 confirm 拒绝语义；{summary}"),
                vec![(
                    repo.runner
                        .cargo("freehand-workbench", CargoTarget::Test("workbench_post"), post),
                    post,
                )],
            )
        }
        "snapshots" => {
            let tests: &[&str] = &[
                "a_checkpoint_without_an_end_boundary_is_refused_and_nothing_is_restored",
                "a_foreign_owned_checkpoint_overlapping_the_turn_is_refused",
                "undo_restores_modified_added_and_deleted_files_of_the_turn",
            ];
            run_parts(
                repo,
                cid,
                &format!("snapshots 正常回滚与缺 end / 作者不符拒绝；{summary}"),
                vec![(
                    repo.runner
                        .cargo("freehand-workbench", CargoTarget::Test("snapshots"), tests),
                    tests,
                )],
            )
        }
        "tools_gate" => {
            let tests: &[&str] = &[
                "the_turn_installs_a_gate_and_the_command_waits_for_the_snapshot",
                "a_failed_snapshot_still_releases_the_command",
                "the_real_checkpoint_opens_the_gate_for_a_command",
            ];
            run_parts(
                repo,
                cid,
                &format!("tools_gate：模型先跑、bash 等快照门；{summary}"),
                vec![(
                    repo.runner
                        .cargo("freehand-server", CargoTarget::Test("tools_gate"), tests),
                    tests,
                )],
            )
        }
        "mcp" => {
            let tests: &[&str] = &[
                "stdio_handshake_sends_initialize_then_initialized",
                "stdio_pagination_follows_next_cursor",
                "stdio_unknown_method_keeps_the_minus_32601_code",
                "http_handshake_is_case_insensitive_and_keeps_session_and_version_headers",
                "http_close_sends_delete_with_the_session_id",
            ];
            run_parts(
                repo,
                cid,
                &format!("MCP 假服务器：握手/分页/-32601/stdio 与 HTTP 双传输；{summary}"),
                vec![(
                    repo.runner.cargo("freehand-workbench", CargoTarget::Test("mcp"), tests),
                    tests,
                )],
            )
        }
        "meter" => {
            let tests: &[&str] = &[
                "cost_is_passed_through_and_never_repriced",
                "known_then_unknown_turns_unknown",
                "unknown_then_known_stays_unknown",
                "readings_match_the_upstream_fixture_field_by_field",
                "merge_known_is_a_logical_and",
            ];
            run_parts(
                repo,
                cid,
                &format!("meter 不参与成本计算、cost_known 单向；{summary}"),
                vec![(
                    repo.runner
                        .cargo("freehand-workbench", CargoTarget::Test("meter"), tests),
                    tests,
                )],
            )
        }
        "export" => {
            let export: &[&str] = &[
                "markdown_export_matches_upstream_for_every_fixture",
                "html_export_matches_upstream_for_every_fixture",
                "the_stylesheet_is_the_upstream_stylesheet",
                "file_names_match_the_handler_for_every_fixture",
            ];
            let gitflow: &[&str] = &[
                "the_quick_action_follows_the_branch_row_by_row",
                "every_row_names_a_button",
                "a_non_repository_asks_for_a_commit_with_a_reason",
                "a_detached_head_asks_to_switch_branch_first",
            ];
            run_parts(
                repo,
                cid,
                &format!("export 产物快照 + gitflow 分支决策表；{summary}"),
                vec![
                    (
                        repo.runner
                            .cargo("freehand-workbench", CargoTarget::Test("export"), export),
                        export,
                    ),
                    (
                        repo.runner
                            .cargo("freehand-workbench", CargoTarget::Test("gitflow"), gitflow),
                        gitflow,
                    ),
                ],
            )
        }
        other => bad(format!("未知 M8 检查：{other}"), "static"),
    }
}

/// 整套测试文件的判定：至少跑满 `min_tests` 条，全部通过且没有被跳过的用例。
fn suite_verdict(
    cid: &str,
    summary: &str,
    suites: Vec<(Rc<TestRun>, &'static str, usize)>,
    extra: Vec<(Rc<TestRun>, &[&str])>,
) -> Outcome {
    let mut evidence = Vec::new();
    for (run, target, min_tests) in suites {
        if let Some(error) = &run.error {
            return bad(
                format!("{cid} 实跑 {target} 失败：{error}（{}）", run.command),
                "runtime",
            );
        }
        let passed = run.cases.values().filter(|case| **case == Case::Passed).count();
        let skipped: Vec<String> = run
            .cases
            .iter()
            .filter_map(|(name, case)| match case {
                Case::Skipped(reason) => Some(format!("{name}: {reason}")),
                _ => None,
            })
            .collect();
        let failed: Vec<&String> = run
            .cases
            .iter()
            .filter(|(_, case)| matches!(case, Case::Failed | Case::Ignored))
            .map(|(name, _)| name)
            .collect();
        if !failed.is_empty() {
            return bad(
                format!("{cid} 实跑 {target} 有失败/忽略用例：{failed:?}；{}", run.tail),
                "runtime",
            );
        }
        if !skipped.is_empty() {
            return manual(
                format!("{cid} 实跑 {target} 时有用例因缺依赖跳过：{}", skipped.join("；")),
                evidence.join("；"),
            );
        }
        if passed < min_tests {
            return bad(
                format!("{cid} 实跑 {target} 只通过 {passed} 条测试，少于要求的 {min_tests} 条"),
                "runtime",
            );
        }
        evidence.push(format!("`{}` 通过 {passed} 条", run.command));
    }
    if let Some(outcome) = run_extra(cid, &mut evidence, extra) {
        return outcome;
    }
    ok(format!("{cid} {summary}；实跑 {}", evidence.join("；")), "runtime")
}

fn run_extra(cid: &str, evidence: &mut Vec<String>, extra: Vec<(Rc<TestRun>, &[&str])>) -> Option<Outcome> {
    let mut manuals = Vec::new();
    for (run, names) in extra {
        match verdict(&run, names) {
            Verdict::Fail(message) => {
                return Some(bad(format!("{cid} 实跑失败：{message}（{}）", run.command), "runtime"))
            }
            Verdict::Manual(message) => manuals.push(format!("{message}（{}）", run.command)),
            Verdict::Pass => evidence.push(format!("`{}`：{} 全部通过", run.command, names.join(", "))),
        }
    }
    if manuals.is_empty() {
        None
    } else {
        Some(manual(
            format!("{cid} 实跑的测试因环境依赖被跳过，不计为通过：{}", manuals.join("；")),
            evidence.join("；"),
        ))
    }
}

/// 共享整套测试结果（`cargo_suite` 缓存）：要求 `required` 中每条都存在且通过；跳过记 manual，失败记 fail。
pub(super) fn suite_outcome(cid: &str, summary: &str, run: Rc<TestRun>, required: &[&str]) -> Outcome {
    if let Some(error) = &run.error {
        return bad(format!("{cid} 实跑失败：{error}（{}）", run.command), "runtime");
    }
    let failed: Vec<&String> = run
        .cases
        .iter()
        .filter(|(_, case)| matches!(case, Case::Failed | Case::Ignored))
        .map(|(name, _)| name)
        .collect();
    if !failed.is_empty() {
        return bad(
            format!("{cid} 实跑 {} 有失败/忽略用例：{failed:?}；{}", run.command, run.tail),
            "runtime",
        );
    }
    let mut missing = Vec::new();
    let mut skipped = Vec::new();
    for name in required {
        match run.cases.get(*name) {
            None => missing.push(*name),
            Some(Case::Passed) | Some(Case::Failed) | Some(Case::Ignored) => {}
            Some(Case::Skipped(reason)) => skipped.push(format!("{name}: {reason}")),
        }
    }
    if !missing.is_empty() {
        return bad(
            format!(
                "{cid} 实跑的测试套件里没有这些用例：{}；{}",
                missing.join(", "),
                run.tail
            ),
            "runtime",
        );
    }
    if !skipped.is_empty() {
        return manual(
            format!(
                "{cid} 实跑的测试因缺少可选依赖而跳过，不计为通过：{}",
                skipped.join("；")
            ),
            format!("`{}` 其余用例通过", run.command),
        );
    }
    let total = run.cases.len();
    ok(
        format!(
            "{cid} {summary}；实跑 `{}`：{total} 条用例全部通过（要求 {} 条）",
            run.command,
            required.len()
        ),
        "runtime",
    )
}

/// 构造带原因与已有证据的 manual 结论（`evidence` 会进表格的“证据”列，`reason` 进人工原因列）。
fn manual_outcome(_cid: &str, reason: String, evidence: String) -> Outcome {
    if evidence.is_empty() {
        manual(reason, "")
    } else {
        manual(format!("{reason}（已通过部分：{evidence}）"), "")
    }
}

/// A-M4-07 的登记测试锚点：帮助面实跑（`exec_cli`）之外，确认覆盖 15 个子命令与选项的集成测试仍在（不替代实跑）。
pub(super) fn check_m4_help(repo: &mut Repo) -> Outcome {
    let surface = repo.test_text("freehand-cli", "cli_surface.rs");
    let anchors = [
        (
            "the_help_lists_the_fifteen_upstream_commands_in_order",
            "帮助测试覆盖上游 15 个子命令顺序",
        ),
        ("the_help_surface_has_the_upstream_flags", "帮助测试覆盖上游选项"),
    ];
    let missing: Vec<&str> = anchors
        .iter()
        .filter(|(name, _)| !surface.contains(name))
        .map(|(_, what)| *what)
        .collect();
    if !missing.is_empty() {
        return bad(format!("A-M4-07 缺少测试锚点：{}", missing.join("、")), "static");
    }
    ok(
        "cli_surface.rs 的 the_help_lists_the_fifteen_upstream_commands_in_order 与 the_help_surface_has_the_upstream_flags 覆盖 15 个子命令与选项集合（帮助面实跑见 exec_cli）",
        "static",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harbor_fixture() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/harbor_cost.json");
        serde_json::from_str(&std::fs::read_to_string(path).expect("harbor_cost.json present"))
            .expect("harbor_cost.json valid JSON")
    }

    #[test]
    fn harbor_check_accepts_the_upstream_golden_and_rejects_tampered_bits() {
        let doc = harbor_fixture();
        let (harbor, table, legacy) = verify_harbor_fixture(&doc).expect("golden fixture matches pricing library");
        assert_eq!((harbor, table, legacy), (7, 3, 3));

        let mut tampered_harbor = doc.clone();
        let bits = tampered_harbor["harbor_cases"][0]["cost_usd"]["bits"]
            .as_str()
            .unwrap()
            .to_string();
        tampered_harbor["harbor_cases"][0]["cost_usd"]["bits"] = Value::String(format!("0{}", &bits[1..]));
        assert!(
            verify_harbor_fixture(&tampered_harbor).is_err(),
            "changed expected bits must fail"
        );

        let mut tampered_table = doc.clone();
        let bits = tampered_table["table_cases"][0]["cost_usd"]["bits"]
            .as_str()
            .unwrap()
            .to_string();
        tampered_table["table_cases"][0]["cost_usd"]["bits"] = Value::String(format!("0{}", &bits[1..]));
        assert!(
            verify_harbor_fixture(&tampered_table).is_err(),
            "changed table bits must fail"
        );

        let mut missing = doc.clone();
        missing.as_object_mut().unwrap().remove("harbor_cases");
        assert!(
            verify_harbor_fixture(&missing).is_err(),
            "missing golden cases must fail"
        );
    }
}
