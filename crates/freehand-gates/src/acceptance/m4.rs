use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// M4：CLI 真二进制测试（tools/acceptance/m4.py）

pub(super) const M4_ACCEPTANCE: &str = "crates/freehand-cli/tests/m4_acceptance.rs";
pub(super) const M4_SURFACE: &str = "crates/freehand-cli/tests/cli_surface.rs";
pub(super) const M4_EXTRAS: &str = "crates/freehand-cli/tests/extras.rs";

pub(super) struct M4Test {
    file: &'static str,
    name: &'static str,
    prefix: bool,
    min_asserts: usize,
    must_contain: &'static [&'static str],
}

pub(super) fn m4_test(
    file: &'static str,
    name: &'static str,
    prefix: bool,
    min_asserts: usize,
    must_contain: &'static [&'static str],
) -> M4Test {
    M4Test {
        file,
        name,
        prefix,
        min_asserts,
        must_contain,
    }
}

pub(super) fn m4_criteria() -> Vec<(&'static str, Vec<M4Test>)> {
    vec![
        (
            "A-M4-01",
            vec![m4_test(
                "acceptance",
                "a_m4_01_sessions_list_shows_only_sessions_with_messages_newest_first",
                true,
                8,
                &[
                    "\"sessions\", \"list\"",
                    "messages.json",
                    "lines.len()",
                    "starts_with",
                    "stderr(&output)",
                ],
            )],
        ),
        (
            "A-M4-02",
            vec![m4_test(
                "acceptance",
                "a_m4_02_sessions_rm_deletes_the_session_and_its_trace_permanently",
                true,
                7,
                &["\"sessions\", \"rm\"", "\"-y\"", "\"Deleted ", "\"trash\""],
            )],
        ),
        (
            "A-M4-03",
            vec![
                m4_test(
                    "acceptance",
                    "a_m4_03_changed_provider_keeps_the_settings_gate_and_the_defaults_fall_back",
                    true,
                    2,
                    &["\"auth\": \"auto\"", "\"model_defaults\"", "written_config("],
                ),
                m4_test(
                    "acceptance",
                    "a_m4_03_the_default_context_window_comes_from_the_table_then_the_cache",
                    true,
                    4,
                    &["500000", "context_window", "written_config("],
                ),
                m4_test(
                    "acceptance",
                    "a_m4_03_gateway_route_names_the_api_and_the_address_in_config_json",
                    true,
                    10,
                    &["\"gateway\"", "\"api_key\"", "\"provider\"", "written_config(&"],
                ),
            ],
        ),
        (
            "A-M4-04",
            vec![
                m4_test(
                    "acceptance",
                    "a_m4_04_context_block_with_trusted_project_instructions_is_byte_exact",
                    true,
                    3,
                    &["<project_instructions path=", "AGENTS.md", "task.md"],
                ),
                m4_test(
                    "acceptance",
                    "context_block_without_project_instructions_is_byte_exact",
                    false,
                    3,
                    &["</context>", "task.md", "expected"],
                ),
            ],
        ),
        (
            "A-M4-05",
            vec![m4_test(
                "acceptance",
                "a_m4_05_the_40000_cut_counts_characters_not_bytes",
                true,
                8,
                &["40_001", "40_000", "20_001", "truncated; full file", "chars().count()"],
            )],
        ),
        (
            "A-M4-06",
            vec![
                m4_test(
                    "surface",
                    "update_reports_the_source_checkout_and_asks_for_git_pull",
                    false,
                    2,
                    &["git pull", "source checkout", "assert_exit(&output, 0)"],
                ),
                m4_test(
                    "surface",
                    "the_help_lists_the_fifteen_upstream_commands_in_order",
                    false,
                    3,
                    &["\"update\"", "\"check\"", "names"],
                ),
            ],
        ),
        (
            "A-M4-08",
            vec![m4_test(
                "acceptance",
                "a_m4_08_json_event_stream_is_ndjson_with_session_then_result",
                true,
                10,
                &[
                    "\"--json\"",
                    "serde_json::from_str",
                    "\"session\"",
                    "\"schema\"",
                    "\"result\"",
                ],
            )],
        ),
        (
            "A-M4-09",
            vec![m4_test(
                "acceptance",
                "a_m4_09_a_person_interrupting_a_headless_run_returns_130",
                true,
                11,
                &["FREEHAND_TEST_INTERRUPT_AFTER_MS", "130", "interrupted", "last_error"],
            )],
        ),
        (
            "A-M4-10",
            vec![
                m4_test(
                    "surface",
                    "a_bare_word_opens_the_interactive_session_not_a_headless_task",
                    false,
                    3,
                    &["TERMINAL_NEEDED", "assert_exit(&output, 1)", "sessions"],
                ),
                m4_test(
                    "extras",
                    "mcp_add_takes_a_multi_argument_command_after_the_double_dash",
                    false,
                    3,
                    &["mcp", "add", "--port", "mcp_servers"],
                ),
            ],
        ),
    ]
}

pub(super) fn m4_preamble(repo: &mut Repo) -> Vec<String> {
    let files: [(&str, &str, &[(&str, &str)]); 3] = [
        (
            "acceptance",
            M4_ACCEPTANCE,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                (
                    "env_remove(\"OPENAI_API_KEY\")",
                    "没有清掉开发者的 API key，结果可能被外部环境改变",
                ),
                ("temp_dir()", "没有在临时目录搭沙箱"),
                ("impl Drop for Sandbox", "沙箱用完不清理"),
                ("GIT_CEILING_DIRECTORIES", "没有阻止 git 找到沙箱外的仓库"),
            ],
        ),
        (
            "surface",
            M4_SURFACE,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                ("env_remove(\"OPENAI_API_KEY\")", "没有清掉开发者的 API key"),
                ("temp_dir()", "没有在临时目录搭沙箱"),
            ],
        ),
        (
            "extras",
            M4_EXTRAS,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                ("temp_dir()", "没有在临时目录搭沙箱"),
            ],
        ),
    ];
    let mut problems: BTreeMap<&str, String> = BTreeMap::new();
    for (key, rel, needed) in files {
        if !repo.exists(rel) {
            problems.insert(key, format!("M4 实跑测试文件缺失：{rel}"));
            continue;
        }
        let text = repo.text(rel);
        for (fragment, reason) in needed {
            if !text.contains(fragment) {
                problems.insert(key, format!("{rel}: {reason}（缺 `{fragment}`）"));
                break;
            }
        }
    }
    problems.into_values().collect()
}

pub(super) fn m4_ignored_before(text: &str, name: &str) -> bool {
    let Ok(re) = Regex::new(&format!(r"(?m)^(?:async )?fn {}\s*\(", regex::escape(name))) else {
        return false;
    };
    let Some(m) = re.find(text) else { return false };
    let start = m.start().saturating_sub(200);
    text[start..m.start()].contains("#[ignore")
}

pub(super) fn m4_file(key: &str) -> &'static str {
    match key {
        "acceptance" => M4_ACCEPTANCE,
        "surface" => M4_SURFACE,
        _ => M4_EXTRAS,
    }
}

pub(super) fn check_m4(repo: &mut Repo, cid: &str) -> Outcome {
    let preamble = m4_preamble(repo);
    if !preamble.is_empty() {
        return bad(preamble.join("；"), "existence");
    }
    let Some((_, tests)) = m4_criteria().into_iter().find(|(c, _)| *c == cid) else {
        return bad(format!("{cid} 未登记在 M4 检查器中（M4 覆盖回退）"), "existence");
    };
    let expected_prefix = format!(
        "a_{}_",
        cid.split_once('-')
            .map(|(_, r)| r)
            .unwrap_or("")
            .to_lowercase()
            .replace('-', "_")
    );
    let mut problems: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    let mut asserts = 0usize;
    let mut seen_tests: BTreeMap<String, String> = BTreeMap::new();
    for test in tests {
        let rel = m4_file(test.file);
        let text = repo.text(rel);
        if test.prefix && !test.name.starts_with(&expected_prefix) {
            problems.push(format!(
                "测试 {} 的名字不以 {expected_prefix} 开头（编号错配）",
                test.name
            ));
        }
        if let Some(prev) = seen_tests.get(test.name) {
            problems.push(format!("测试 {} 同时登记给 {prev}", test.name));
        }
        seen_tests.insert(test.name.to_string(), cid.to_string());
        let Some(body) = function_body(&text, test.name) else {
            problems.push(format!("{rel} 没有测试 {}", test.name));
            continue;
        };
        if m4_ignored_before(&text, test.name) {
            problems.push(format!("{} 带 `#[ignore]`，gate 不会执行它", test.name));
            continue;
        }
        let count = assert_count(&body);
        asserts += count;
        if count < test.min_asserts {
            problems.push(format!(
                "{} 只有 {count} 条 assert，判据要求 ≥ {}",
                test.name, test.min_asserts
            ));
        }
        let squashed = squash(&body);
        let missing: Vec<&str> = test
            .must_contain
            .iter()
            .copied()
            .filter(|f| !squashed.contains(&squash(f)))
            .collect();
        if !missing.is_empty() {
            problems.push(format!("{} 缺少断言片段：{}", test.name, missing.join("、")));
        }
        let file_name = rel.rsplit('/').next().unwrap_or(rel);
        details.push(format!("`{file_name}::{}`（{count} 条 assert）", test.name));
    }
    if !problems.is_empty() {
        return bad(problems.join("；"), "existence");
    }
    ok(
        format!("的 {} 共 {asserts} 条断言，逐条起真实进程并检查 stdout/stderr/退出码与落盘结果（实跑由 `cargo test -p freehand-cli` 覆盖）", details.join(" + ")),
        "existence",
    )
}

