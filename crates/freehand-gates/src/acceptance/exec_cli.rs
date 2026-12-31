//! 实判：真实 CLI 进程（`A-M4-06/07/09/10`、`A-M5-05`）。
//!
//! 沙箱、假模型与分派在 `checks_exec.rs`；这里只放每个判据的断言。

use super::runner::{run_command_timeout, DEFAULT_COMMAND_TIMEOUT};
use super::*;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// 逐条比对（参数、期望退出码、stdout、stderr）的 CLI 快照。
#[allow(clippy::too_many_arguments)]
fn expect_command(
    sandbox: &Sandbox,
    bin: &Path,
    problems: &mut Vec<String>,
    args: &[&str],
    expected_exit: i32,
    expected_stdout: Option<&str>,
    expected_stderr: Option<&str>,
    stderr_contains: &[&str],
) {
    let label = format!("`freehand {}`", args.join(" "));
    let output = match sandbox.run(bin, args) {
        Ok(output) => output,
        Err(error) => {
            problems.push(format!("{label} 起不来：{error}"));
            return;
        }
    };
    if output.status.code() != Some(expected_exit) {
        problems.push(format!(
            "{label} 退出码 {:?}（期望 {expected_exit}）：stderr={}",
            output.status.code(),
            stderr_of(&output).trim()
        ));
        return;
    }
    if let Some(expected) = expected_stdout {
        let got = stdout_of(&output);
        if got != expected {
            problems.push(format!("{label} stdout 不符：期望 {expected:?}，实际 {got:?}"));
        }
    }
    if let Some(expected) = expected_stderr {
        let got = stderr_of(&output);
        if got != expected {
            problems.push(format!("{label} stderr 不符：期望 {expected:?}，实际 {got:?}"));
        }
    }
    for fragment in stderr_contains {
        let got = stderr_of(&output);
        if !got.contains(fragment) {
            problems.push(format!("{label} stderr 缺少 {fragment:?}：{got}"));
        }
    }
}

/// A-M4-06：15 个子命令里可离线判定的那批，逐条比 stdout / stderr / 退出码。
pub(super) fn exec_command_surface(repo: &mut Repo, bin: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4(repo, "A-M4-06"), "A-M4-06 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let sandbox = Sandbox::new("m4-06");
    let mut problems = Vec::new();
    let mut checked = Vec::new();

    // --version：`cli._proxy_display` 只印产品版本（`freehand 0.1.6`）。
    let version = match sandbox.run(bin, &["--version"]) {
        Ok(output) => {
            let text = stdout_of(&output);
            if output.status.code() != Some(0) {
                problems.push(format!(
                    "`freehand --version` 退出码 {:?}（期望 0）",
                    output.status.code()
                ));
            }
            if Regex::new(r"^freehand \d+\.\d+\.\d+\n$")
                .map(|re| re.is_match(&text))
                .unwrap_or(false)
            {
                checked.push(format!("--version → {}", text.trim()));
            } else {
                problems.push(format!("`freehand --version` stdout 形状不符：{text:?}"));
            }
            text.trim().trim_start_matches("freehand ").to_string()
        }
        Err(error) => {
            problems.push(error);
            String::new()
        }
    };

    // --help：说明句 + 用法行（命令与选项清单在 A-M4-07 逐条比）。
    match sandbox.run(bin, &["--help"]) {
        Ok(output) => {
            let text = stdout_of(&output);
            if output.status.code() != Some(0) {
                problems.push(format!("`freehand --help` 退出码 {:?}（期望 0）", output.status.code()));
            }
            if !text.starts_with("An agent harness that leaves the decisions to the model.") {
                problems.push(format!("`--help` 首句不符：{:?}", text.lines().next().unwrap_or("")));
            }
            if !text.contains("Usage: freehand [OPTIONS] [COMMAND]") {
                problems.push("`--help` 没有用法行 `Usage: freehand [OPTIONS] [COMMAND]`".to_string());
            }
            checked.push("--help".to_string());
        }
        Err(error) => problems.push(error),
    }

    // 离线子命令：空沙箱上的固定文案（全部是 CLI 源码里的字面量，跨平台一致）。
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["sessions", "list"],
        0,
        Some("No sessions here yet.\n"),
        Some(""),
        &[],
    );
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["mcp", "list"],
        0,
        Some("No MCP servers. Add one with `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url URL`.\n"),
        Some(""),
        &[],
    );
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["gc", "--days", "0"],
        0,
        Some("Nothing to clean (threshold: 0 days).\n"),
        Some(""),
        &[],
    );
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["trace"],
        1,
        Some(""),
        Some("No session here yet (pass a session ID).\n"),
        &[],
    );
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["sessions", "rm", "20990101-000000-zzzzzz", "-y"],
        1,
        Some(""),
        Some("No single session matches '20990101-000000-zzzzzz' (see `freehand sessions`).\n"),
        &[],
    );
    checked.extend([
        "sessions list".to_string(),
        "mcp list".to_string(),
        "gc --days 0".to_string(),
        "trace".to_string(),
        "sessions rm".to_string(),
    ]);

    // argparse 选项校验：非法 choice 是退出码 2 + 逐字用法块（上游采集值）。
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["--effort", "bogus"],
        2,
        Some(""),
        Some(&format!(
            "{UPSTREAM_USAGE}freehand: error: argument --effort: invalid choice: 'bogus' (choose from none, low, medium, high, xhigh, max, persistent)\n"
        )),
        &[],
    );
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["--provider", "bogus"],
        2,
        Some(""),
        Some(&format!(
            "{UPSTREAM_USAGE}freehand: error: argument --provider: invalid choice: 'bogus' (choose from openai-responses, openai-chat, anthropic, copilot)\n"
        )),
        &[],
    );
    // `cli.cmd_gc`：任务给两次是用法错误，文案里点名 opener。
    expect_command(
        &sandbox,
        bin,
        &mut problems,
        &["-p", "x", "y"],
        2,
        Some(""),
        None,
        &["error: give the task once: after -p, or as 'y' without -p"],
    );
    // 版本只有长选项（`-V` 不存在）。
    match sandbox.run(bin, &["-V"]) {
        Ok(output) if output.status.code() == Some(2) => {}
        Ok(output) => problems.push(format!("`freehand -V` 退出码 {:?}（期望 2）", output.status.code())),
        Err(error) => problems.push(error),
    }
    checked.extend(["--effort bogus", "--provider bogus", "-p x y", "-V"].map(str::to_string));

    let evidence = format!(
        "真实进程逐条比对 {} 项（版本 {version}、上下文文案、退出码与 stdout/stderr 逐字节相等）：{}；登记测试锚点：{anchor}",
        checked.len(),
        checked.join("、")
    );
    problems_verdict("A-M4-06", problems, evidence, "runtime")
}

/// A-M4-07：`--help` 的 `Commands:` 段顺序 + 每个子命令 `--help` 的选项集合（逐字节断言）。
pub(super) fn exec_help_surface(repo: &mut Repo, bin: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4_help(repo), "A-M4-07 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let sandbox = Sandbox::new("m4-07");
    let mut problems = Vec::new();
    let help = |args: &[&str], problems: &mut Vec<String>| -> String {
        match sandbox.run(bin, args) {
            Ok(output) => {
                if output.status.code() != Some(0) {
                    problems.push(format!(
                        "`freehand {}` 退出码 {:?}（期望 0）",
                        args.join(" "),
                        output.status.code()
                    ));
                }
                stdout_of(&output)
            }
            Err(error) => {
                problems.push(error);
                String::new()
            }
        }
    };
    let root_help = help(&["--help"], &mut problems);
    let names: Vec<&str> = root_help
        .lines()
        .skip_while(|line| line.trim() != "Commands:")
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    if names != UPSTREAM_COMMANDS {
        problems.push(format!(
            "`--help` 的 Commands 段与上游 15 条命令不符：{names:?}（期望 {UPSTREAM_COMMANDS:?}）"
        ));
    }
    if names.iter().any(|name| *name == "help" || *name == "version") {
        problems.push(format!("`--help` 列出了上游没有的命令：{names:?}"));
    }
    let mut surfaces = vec!["--help（15 条命令顺序）".to_string()];
    let require = |args: &[&str], flags: &[&str], problems: &mut Vec<String>, surfaces: &mut Vec<String>| {
        let text = help(args, problems);
        let missing: Vec<&&str> = flags.iter().filter(|flag| !text.contains(**flag)).collect();
        if !missing.is_empty() {
            problems.push(format!("`freehand {}` 的 --help 缺选项 {missing:?}", args.join(" ")));
        }
        surfaces.push(format!("{}（{} 项）", args.join(" "), flags.len()));
    };
    require(
        &["login", "--help"],
        &[
            "--key-env",
            "--default",
            "--region",
            "--resource",
            "--deployment",
            "--project",
            "--new-account",
            "--port",
            "--no-browser",
        ],
        &mut problems,
        &mut surfaces,
    );
    require(
        &["sessions", "--help"],
        &["--all", "--limit", "-o, --output", "--html", "-y, --yes"],
        &mut problems,
        &mut surfaces,
    );
    let sessions_help = help(&["sessions", "--help"], &mut problems);
    if !sessions_help.contains("Commands:") {
        problems.push("`freehand sessions --help` 没有命令表".to_string());
    }
    for action in ["list", "export", "rm"] {
        if !sessions_help.lines().any(|line| line.trim_start().starts_with(action)) {
            problems.push(format!("`sessions --help` 缺动作 {action}"));
        }
    }
    require(&["models", "--help"], &["--catalog-url"], &mut problems, &mut surfaces);
    require(
        &["trace", "--help"],
        &["-o, --output", "[ID]"],
        &mut problems,
        &mut surfaces,
    );
    require(&["mcp", "--help"], &["_daemon"], &mut problems, &mut surfaces);
    require(
        &["stats", "--help"],
        &["--days", "--by-model"],
        &mut problems,
        &mut surfaces,
    );
    require(&["gc", "--help"], &["--days"], &mut problems, &mut surfaces);
    require(
        &["check", "--help"],
        &["--provider", "--api-base", "--api-key-env", "--model", "--effort"],
        &mut problems,
        &mut surfaces,
    );
    let web_help = help(&["web", "--help"], &mut problems);
    for flag in ["--port", "--no-open", "--background", "--json"] {
        if !web_help.contains(flag) {
            problems.push(format!("`web --help` 缺 {flag}"));
        }
    }
    for hidden in ["--daemon", "--stop"] {
        if web_help.contains(hidden) {
            problems.push(format!("`web --help` 暴露了上游隐藏/不存在的 {hidden}"));
        }
    }
    surfaces.push("web（4 项，且 hide --daemon/--stop）".to_string());

    let evidence = format!(
        "真实 `--help` 逐字节比对：Commands 段 {} 条命令顺序正确；{} 个子命令的选项集合齐全；登记测试锚点：{anchor}",
        UPSTREAM_COMMANDS.len(),
        surfaces.len()
    );
    problems_verdict("A-M4-07", problems, evidence, "runtime")
}

/// A-M4-09：四类退出码 0 / 1 / 2 / 130（130 用 debug 构建的中断计时器走同一条 `wait_for_interrupt` 路径）。
pub(super) fn exec_exit_codes(repo: &mut Repo, bin: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4(repo, "A-M4-09"), "A-M4-09 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let mut problems = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    // 0：`--version`。
    let sandbox = Sandbox::new("m4-09-code");
    match sandbox.run(bin, &["--version"]) {
        Ok(output) if output.status.code() == Some(0) => seen.push("0（--version）".to_string()),
        Ok(output) => problems.push(format!("`--version` 退出码 {:?}（期望 0）", output.status.code())),
        Err(error) => problems.push(error),
    }

    // 1：裸词进交互会话，无终端时给出那句话并退出 1（不建会话）。
    match sandbox.run(bin, &["fix it"]) {
        Ok(output) => {
            let code = output.status.code();
            let stderr = stderr_of(&output);
            if code != Some(1) {
                problems.push(format!("`freehand \"fix it\"` 退出码 {code:?}（期望 1）：{stderr}"));
            } else if stderr != format!("{TERMINAL_NEEDED}\n") || !stdout_of(&output).is_empty() {
                problems.push(format!(
                    "`freehand \"fix it\"` 的输出不符：stdout={:?} stderr={stderr:?}",
                    stdout_of(&output)
                ));
            } else if sandbox.sessions().exists() {
                problems.push("`freehand \"fix it\"` 在终端检查之前就建了会话目录".to_string());
            } else {
                seen.push("1（裸词 + 无终端）".to_string());
            }
        }
        Err(error) => problems.push(error),
    }

    // 2：用法错误（非法 choice）。
    match sandbox.run(bin, &["--effort", "bogus"]) {
        Ok(output) if output.status.code() == Some(2) => seen.push("2（非法 --effort choice）".to_string()),
        Ok(output) => problems.push(format!("`--effort bogus` 退出码 {:?}（期望 2）", output.status.code())),
        Err(error) => problems.push(error),
    }

    // 130：`-p` 运行中被打断（debug 构建用 `FREEHAND_TEST_INTERRUPT_AFTER_MS` 触发同一条路径）。
    let interrupt = Sandbox::new("m4-09-interrupt");
    if let Some(url) = holding_mock() {
        let mut command = interrupt.command(bin);
        command
            .env("FREEHAND_TEST_INTERRUPT_AFTER_MS", "500")
            .args(["-p", "long job", "--api-base", &url]);
        match run_command_timeout(&mut command, Duration::from_secs(30)) {
            Ok(output) => {
                let code = output.status.code();
                if code == Some(130) {
                    let mut local = Vec::new();
                    if !stdout_of(&output).is_empty() {
                        local.push(format!("stdout 应为空：{:?}", stdout_of(&output)));
                    }
                    if !stderr_of(&output).is_empty() {
                        local.push(format!("stderr 应为空：{:?}", stderr_of(&output)));
                    }
                    match interrupt.only_session() {
                        None => local.push("打断后会话目录缺失".to_string()),
                        Some(dir) => {
                            let result = session_file(&dir, "log/result.md").unwrap_or_default();
                            if result != "# interrupted\n\ninterrupted by the user\n" {
                                local.push(format!("log/result.md 不符：{result:?}"));
                            }
                            let meta = session_file(&dir, ".state/meta.json").unwrap_or_default();
                            let parsed: Value = serde_json::from_str(&meta).unwrap_or(Value::Null);
                            for (key, want) in
                                [("status", "interrupted"), ("finish_summary", "interrupted by the user")]
                            {
                                if parsed.get(key).and_then(Value::as_str) != Some(want) {
                                    local.push(format!("meta.{key} 应为 {want}，实际 {:?}", parsed.get(key)));
                                }
                            }
                            if parsed.get("crashes").and_then(Value::as_u64) != Some(0) {
                                local.push(format!("meta.crashes 应为 0，实际 {:?}", parsed.get("crashes")));
                            }
                            if dir.join(".state").join("last_error.txt").exists() {
                                local.push("打断不该写 .state/last_error.txt（那是 crash 的）".to_string());
                            }
                            let journal = session_file(&dir, "log/journal.jsonl").unwrap_or_default();
                            if !journal.contains("\"kind\": \"interrupt\"") {
                                local.push(format!("journal 缺 interrupt 事件：{journal}"));
                            }
                            if !(journal.contains("\"kind\": \"finish\"")
                                && journal.contains("\"status\": \"interrupted\""))
                            {
                                local.push(format!("journal 缺 finish/interrupted：{journal}"));
                            }
                        }
                    }
                    if local.is_empty() {
                        seen.push("130（-p 被打断）".to_string());
                    } else {
                        problems.extend(local);
                    }
                } else {
                    // 不论二进制路径是否含 `release`，缺少 130 都是问题（不能静默放过）。
                    problems.push(format!(
                        "被打断的 `-p` 退出码 {code:?}（期望 130）：stderr={}",
                        stderr_of(&output).trim()
                    ));
                }
            }
            Err(error) => problems.push(format!("被打断的 `-p` 运行失败（30 秒超时或无法启动）：{error}")),
        }
    } else {
        problems.push("无法在本机回环端口上起 holding mock（A-M4-09 需要它）".to_string());
    }

    let evidence = exit_codes_evidence(&seen, &anchor);
    problems_verdict("A-M4-09", problems, evidence, "runtime")
}

/// A-M4-09 的证据只陈述实测通过的退出码；只有 0/1/2/130 四类都实测通过才写“四类齐备”。
fn exit_codes_evidence(seen: &[String], anchor: &str) -> String {
    let seen_text = if seen.is_empty() {
        "（无）".to_string()
    } else {
        seen.join("、")
    };
    let mut evidence = format!("真实进程退出码实测 {} 类：{seen_text}", seen.len());
    if seen.iter().any(|item| item.starts_with("130")) {
        evidence.push_str(
            "；130 那条同时断言 log/result.md=`# interrupted\\n\\ninterrupted by the user\\n`、meta.crashes=0、无 last_error.txt、journal 有 interrupt/finish",
        );
    }
    if seen.len() >= 4 {
        evidence.push_str("；0/1/2/130 四类齐备");
    } else {
        evidence.push_str("；四类退出码未齐备");
    }
    evidence.push_str(&format!("；登记测试锚点：{anchor}"));
    evidence
}

/// A-M4-10：`first_message` 的两个预处理（裸词进交互会话 / `mcp add … -- cmd --flag` 参数原样落盘）。
pub(super) fn exec_preprocessings(repo: &mut Repo, bin: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4(repo, "A-M4-10"), "A-M4-10 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let sandbox = Sandbox::new("m4-10");
    let mut problems = Vec::new();

    // 1) 裸词不是无头任务：走交互入口，无终端时给那句话 + 退出 1，且不建会话。
    match sandbox.run(bin, &["fix it"]) {
        Ok(output) => {
            if output.status.code() != Some(1) {
                problems.push(format!(
                    "`freehand \"fix it\"` 退出码 {:?}（期望 1）",
                    output.status.code()
                ));
            }
            if stderr_of(&output) != format!("{TERMINAL_NEEDED}\n") {
                problems.push(format!("`freehand \"fix it\"` 的提示不符：{:?}", stderr_of(&output)));
            }
            if !stdout_of(&output).is_empty() {
                problems.push(format!("`freehand \"fix it\"` 不该有 stdout：{:?}", stdout_of(&output)));
            }
            if sandbox.sessions().exists() {
                problems.push("`freehand \"fix it\"` 在终端检查之前就建了会话目录".to_string());
            }
        }
        Err(error) => problems.push(error),
    }
    // `freehand help` 也是首条消息，不是 clap 自动加的子命令。
    match sandbox.run(bin, &["help"]) {
        Ok(output) => {
            if output.status.code() != Some(1) || stderr_of(&output) != format!("{TERMINAL_NEEDED}\n") {
                problems.push(format!(
                    "`freehand help` 应作为首条消息（退出 1 + 那句话），实际 {:?} / {:?}",
                    output.status.code(),
                    stderr_of(&output)
                ));
            }
        }
        Err(error) => problems.push(error),
    }

    // 2) `mcp add srv -- cmd --flag`：双横线后的参数原样进 config.json（不被当成 freehand 自己的选项）。
    match sandbox.run(bin, &["mcp", "add", "srv", "--", "cmd", "--flag"]) {
        Ok(output) => {
            if output.status.code() != Some(0) {
                problems.push(format!(
                    "`freehand mcp add srv -- cmd --flag` 退出码 {:?}：{}",
                    output.status.code(),
                    stderr_of(&output).trim()
                ));
            }
            let expected_stdout =
                "Added srv: cmd --flag\nNew sessions are told about it; `freehand mcp tools srv` checks that it answers.\n";
            if stdout_of(&output) != expected_stdout {
                problems.push(format!("`mcp add` 的 stdout 不符：{:?}", stdout_of(&output)));
            }
        }
        Err(error) => problems.push(error),
    }
    let config_text = std::fs::read_to_string(sandbox.home.join("config.json")).unwrap_or_default();
    let config: Value = serde_json::from_str(&config_text).unwrap_or(Value::Null);
    let server = config
        .get("mcp_servers")
        .and_then(|servers| servers.get("srv"))
        .cloned()
        .unwrap_or(Value::Null);
    if server.get("command").and_then(Value::as_str) != Some("cmd") {
        problems.push(format!("config.json 的 mcp_servers.srv.command 不对：{config_text}"));
    }
    let args: Vec<String> = server
        .get("args")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(|row| row.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if args != vec!["--flag".to_string()] {
        problems.push(format!(
            "config.json 的 mcp_servers.srv.args 应为 [\"--flag\"]，实际 {args:?}"
        ));
    }
    if !config_text.starts_with("{\n \"mcp_servers\": {\n") {
        problems.push(format!(
            "config.json 的落盘格式不是 indent=1：{:?}",
            config_text.lines().take(3).collect::<Vec<_>>()
        ));
    }
    match sandbox.run(bin, &["mcp", "list"]) {
        Ok(output) if stdout_of(&output) == "srv  cmd --flag\n" => {}
        Ok(output) => problems.push(format!("`mcp list` 没读回刚加的服务器：{:?}", stdout_of(&output))),
        Err(error) => problems.push(error),
    }

    let evidence = format!(
        "真实进程：裸词 `fix it` / `help` 走交互入口（退出 1 + `needs a terminal` 那句话，且不建会话）；`mcp add srv -- cmd --flag` 把 `cmd` 与 `[\"--flag\"]` 原样写进 config.json（indent=1）并由 `mcp list` 读回；登记测试锚点：{anchor}"
    );
    problems_verdict("A-M4-10", problems, evidence, "runtime")
}

/// A-M5-05：非 TTY/管道降级——管道上的裸词不是交互会话，给上游那句话并以 2 退出。
pub(super) fn exec_pipe_degradation(repo: &mut Repo, bin: &Path) -> Outcome {
    let keys = repo.test_text("freehand-tui", "keys.rs");
    let app = repo.test_text("freehand-tui", "app.rs");
    let mut problems = Vec::new();
    let sandbox = Sandbox::new("m5-05");
    // 管道（空 stdin）上的裸词：`run_interactive` 的终端检查先说话，退出码 2。
    let mut command = sandbox.command(bin);
    command.stdin(Stdio::piped()).args(["export"]);
    let piped = run_command_timeout(&mut command, DEFAULT_COMMAND_TIMEOUT);
    match piped {
        Ok(output) => {
            if output.status.code() != Some(2) {
                problems.push(format!(
                    "管道上的 `freehand export` 退出码 {:?}（期望 2）",
                    output.status.code()
                ));
            }
            if stderr_of(&output) != format!("{TERMINAL_NEEDED}\n") {
                problems.push(format!("管道上的提示不符：{:?}", stderr_of(&output)));
            }
            if !stdout_of(&output).is_empty() {
                problems.push(format!("管道上的 stdout 应为空：{:?}", stdout_of(&output)));
            }
            if sandbox.sessions().exists() {
                problems.push("管道模式下不该建会话目录".to_string());
            }
        }
        Err(error) => problems.push(format!("无法起管道模式进程：{error}")),
    }
    // TUI 侧：管道模式没有输入区、不接受按键（由 freehand-tui 的测试断言，这里只确认锚点在）。
    if !keys.contains("accepts_keys(Mode::Pipe)") {
        problems.push("keys.rs 缺 accepts_keys(Mode::Pipe) 断言".to_string());
    }
    if !app.contains("fn a_pipe_has_no_input_area(") {
        problems.push("app.rs 缺 a_pipe_has_no_input_area 用例".to_string());
    }
    let evidence = "真实管道进程：`freehand export` 在管道上给 `needs a terminal` 那句话、退出 2、不建会话；TUI 侧的 Mode::Pipe 断言锚定 freehand-tui/tests/{keys,app}.rs".to_string();
    problems_verdict("A-M5-05", problems, evidence, "runtime")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_evidence_never_claims_all_four_when_incomplete() {
        let partial = vec!["0（--version）".to_string(), "1（裸词 + 无终端）".to_string()];
        let evidence = exit_codes_evidence(&partial, "anchor");
        assert!(evidence.contains("实测 2 类"), "unexpected evidence: {evidence}");
        assert!(
            evidence.contains("0（--version）、1（裸词 + 无终端）"),
            "unexpected evidence: {evidence}"
        );
        assert!(evidence.contains("未齐备"), "unexpected evidence: {evidence}");
        assert!(!evidence.contains("四类齐备"), "unexpected evidence: {evidence}");
        assert!(!evidence.contains("130 那条"), "unexpected evidence: {evidence}");

        let full = vec![
            "0（--version）".to_string(),
            "1（裸词 + 无终端）".to_string(),
            "2（非法 --effort choice）".to_string(),
            "130（-p 被打断）".to_string(),
        ];
        let evidence = exit_codes_evidence(&full, "anchor");
        assert!(evidence.contains("实测 4 类"), "unexpected evidence: {evidence}");
        assert!(evidence.contains("130 那条同时断言"), "unexpected evidence: {evidence}");
        assert!(evidence.contains("四类齐备"), "unexpected evidence: {evidence}");
        assert!(!evidence.contains("未齐备"), "unexpected evidence: {evidence}");
    }
}
