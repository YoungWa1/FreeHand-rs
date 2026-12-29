//! 实判：真实 headless 运行的 `A-M4-01..05/08`（会话列表/删除、设置合并、context 块、截断、`--json` 事件流）。
//!
//! 沙箱、假模型与分派在 `checks_exec.rs`；`A-M3-*` 的实判在 `exec_headless.rs`。

use super::*;

use super::exec_headless::main_run_or_bad;
use freehand_core::keys as k;
use std::path::Path;

/// A-M4-01：`sessions list` 只列发过消息的会话，按最后消息时间从新到旧。
pub(super) fn exec_sessions_list(bin: &Path) -> Outcome {
    let sandbox = Sandbox::new("m4-01");
    let mut problems = Vec::new();
    let (output, _mock) = match model_run(
        &sandbox,
        bin,
        "say hello",
        &completed_reply("hello from mock", 10, 0, 4),
        &[],
    ) {
        Ok(pair) => pair,
        Err(error) => return bad(format!("真实 `-p` 运行起不来：{error}"), "runtime"),
    };
    if output.status.code() != Some(0) {
        return bad(
            format!(
                "真实 `-p say hello` 退出码 {:?}：{}",
                output.status.code(),
                stderr_of(&output).trim()
            ),
            "runtime",
        );
    }
    let Some(real_dir) = sandbox.only_session() else {
        return bad(
            format!("真实运行应留下一个会话目录，实际 {} 个", sandbox.session_dirs().len()),
            "runtime",
        );
    };
    let real_id = real_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // 两个发过消息的（一老一新）与一个从没发过消息的。
    for (id, asked, title) in [
        ("20260101-000000-aaaaaa", Some(1_000.0), "Past"),
        ("20960101-000000-bbbbbb", Some(4_000_000_000.0), "Future"),
        ("20260102-000000-cccccc", None, "Silent"),
    ] {
        if let Err(error) = sandbox.make_session(id, asked, title) {
            problems.push(error);
        }
    }
    match sandbox.run(bin, &["sessions", "list"]) {
        Ok(listed) => {
            if listed.status.code() != Some(0) {
                problems.push(format!("`sessions list` 退出码 {:?}", listed.status.code()));
            }
            if !stderr_of(&listed).is_empty() {
                problems.push(format!("`sessions list` 的 stderr 应为空：{:?}", stderr_of(&listed)));
            }
            let text = stdout_of(&listed);
            let lines: Vec<&str> = text.lines().collect();
            if lines.len() != 3 {
                problems.push(format!("`sessions list` 应有 3 行（没发过消息的不列），实际 {lines:?}"));
            } else {
                if !lines[0].starts_with("20960101-000000-bbbbbb") {
                    problems.push(format!("最新最后消息应排第一：{:?}", lines[0]));
                }
                if !lines[1].starts_with(&real_id) {
                    problems.push(format!("真实运行应排在中间：{:?} vs {real_id}", lines[1]));
                }
                if !lines[2].starts_with("20260101-000000-aaaaaa") {
                    problems.push(format!("最旧最后消息应排最后：{:?}", lines[2]));
                }
            }
            if text.contains("cccccc") || text.contains("Silent") {
                problems.push(format!("没发过消息的会话不该出现在列表里：{text}"));
            }
        }
        Err(error) => problems.push(error),
    }
    let evidence = format!(
        "真实进程：先跑一次 `-p say hello` 造出带消息的会话 {real_id}，再放两个带 `messages.json` 的会话与一个没消息的会话；`sessions list` 恰好 3 行且顺序为 Future/{real_id}/Past，没消息的不列"
    );
    problems_verdict("A-M4-01", problems, evidence, "runtime")
}

/// A-M4-02：`sessions rm <前缀> -y` 真删（连 trace），且不建 `trash/`。
pub(super) fn exec_sessions_rm(bin: &Path) -> Outcome {
    let sandbox = Sandbox::new("m4-02");
    let mut problems = Vec::new();
    let id = "20260101-000000-aaaaaa";
    let dir = match sandbox.make_session(id, Some(1_000.0), "Alpha") {
        Ok(dir) => dir,
        Err(error) => return bad(error, "runtime"),
    };
    if let Err(error) = sandbox.seed("sessions/20260101-000000-aaaaaa/log/journal.jsonl", b"{}\n") {
        problems.push(error);
    }
    let trace = sandbox.home.join("trace").join(id);
    if let Err(error) = std::fs::create_dir_all(&trace) {
        problems.push(format!("无法创建 trace 目录：{error}"));
    } else {
        let _ = std::fs::write(trace.join("requests.jsonl"), "{}\n");
    }
    match sandbox.run(bin, &["sessions", "rm", "20260101-000000", "-y"]) {
        Ok(output) => {
            if output.status.code() != Some(0) {
                problems.push(format!("`sessions rm` 退出码 {:?}", output.status.code()));
            }
            if stdout_of(&output) != format!("Deleted {id}\n") {
                problems.push(format!("`sessions rm` 的 stdout 不符：{:?}", stdout_of(&output)));
            }
            if !stderr_of(&output).is_empty() {
                problems.push(format!("`sessions rm` 的 stderr 应为空：{:?}", stderr_of(&output)));
            }
        }
        Err(error) => problems.push(error),
    }
    if dir.exists() {
        problems.push(format!("会话目录仍在：{}", dir.display()));
    }
    if sandbox.home.join("trash").exists() {
        problems.push("`sessions rm` 不该用 trash/（判据的口径与本树行为记在台账）".to_string());
    }
    if trace.exists() {
        problems.push(format!("call trace 没跟着删：{}", trace.display()));
    }
    match sandbox.run(bin, &["sessions", "list"]) {
        Ok(output) if stdout_of(&output) == "No sessions here yet.\n" => {}
        Ok(output) => problems.push(format!("删完后 `sessions list` 应为空：{:?}", stdout_of(&output))),
        Err(error) => problems.push(error),
    }
    let evidence = format!(
        "真实进程：`sessions rm 20260101-000000 -y` 打印 `Deleted {id}`、会话目录与 trace/{id} 都被删、不产生 trash/，随后 `sessions list` 输出 `No sessions here yet.`"
    );
    problems_verdict("A-M4-02", problems, evidence, "runtime")
}

/// A-M4-03：设置合并——`settings.json` 的值、命令行覆盖、以及"切换 provider 后 provider 级设置被跳过"。
pub(super) fn exec_settings_merge(repo: &mut Repo, bin: &Path, root: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4(repo, "A-M4-03"), "A-M4-03 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let run = merge_run(root, bin);
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(format!("真实 headless 运行（设置合并）失败：{error}"), "runtime"),
    };
    let mut problems = Vec::new();
    let text = run.text("config.json");
    let config: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => return bad(format!("会话 config.json 不是合法 JSON：{error}"), "runtime"),
    };
    // 命令行覆盖 settings 与默认值。
    for (key, want) in [
        ("provider", "openai-responses"),
        ("model", "m1"),
        ("reasoning_effort", "high"),
        ("connection_id", "current"),
    ] {
        if config.get(key).and_then(Value::as_str) != Some(want) {
            problems.push(format!("config.{key} 应为 {want}，实际 {:?}", config.get(key)));
        }
    }
    // settings 里与 provider 无关的键保留下来。
    for (key, want) in [("bash_timeout_s", 42), ("request_max_retries", 7)] {
        if config.get(key).and_then(Value::as_u64) != Some(want) {
            problems.push(format!("config.{key} 应为 {want}，实际 {:?}", config.get(key)));
        }
    }
    // provider 级设置（context_window）属于旧的 openai-chat，切到 openai-responses 后必须被跳过。
    if config
        .get("context_window")
        .map(|value| !value.is_null())
        .unwrap_or(false)
    {
        problems.push(format!(
            "config.context_window 应为空（provider 级设置随 provider 切换跳过），实际 {:?}",
            config.get(k::CONTEXT_WINDOW)
        ));
    }
    if text.contains("\"context_window\": 999") {
        problems.push("config.json 里出现了旧 provider 的 context_window 999".to_string());
    }
    if config
        .get(k::API_KEY_ENV)
        .map(|value| !value.is_null())
        .unwrap_or(false)
    {
        problems.push(format!(
            "config.api_key_env 应为 null，实际 {:?}",
            config.get(k::API_KEY_ENV)
        ));
    }
    let workdir = config.get(k::WORKDIR).and_then(Value::as_str).unwrap_or("");
    if !workdir.replace('/', "\\").eq_ignore_ascii_case(&run.work) && workdir != run.work {
        problems.push(format!("config.workdir 应为沙箱 cwd {}，实际 {workdir:?}", run.work));
    }
    let defaults = config.get(k::MODEL_DEFAULTS).cloned().unwrap_or(Value::Null);
    for (key, want) in [
        ("reasoning_effort", Value::String("high".to_string())),
        ("context_window", Value::Null),
        ("max_output_tokens", Value::Null),
    ] {
        if defaults.get(key) != Some(&want) {
            problems.push(format!(
                "config.model_defaults.{key} 应为 {want}，实际 {:?}",
                defaults.get(key)
            ));
        }
    }
    // 落盘格式：indent=1 且键序为上游顺序（provider 在最前）。
    if !text.starts_with("{\n \"provider\": \"openai-responses\",\n") {
        problems.push(format!(
            "config.json 的落盘格式不对：{:?}",
            text.lines().take(2).collect::<Vec<_>>()
        ));
    }
    let evidence = format!(
        "真实运行：settings 里写 `provider=openai-chat / bash_timeout_s=42 / context_window=999 / request_max_retries=7`，命令行给 `--provider openai-responses --model m1 --effort high`；落盘 config.json 里 provider/model/effort 被覆盖、bash_timeout_s/request_max_retries 保留、旧 provider 的 context_window 被跳过、model_defaults 生效；登记测试锚点：{anchor}"
    );
    problems_verdict("A-M4-03", problems, evidence, "runtime")
}

/// A-M4-04：`task.md` 的 `<context>` 块逐字节（含受信任的用户级 `AGENTS.md`，不含未受信项目级）。
pub(super) fn exec_context_block(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let mut problems = Vec::new();
    let task = run.text("task.md");
    // 会话创建时间给出 context 里的 `date:`（同一次运行，跨文件对账）。
    let session: Value = run.json("session.json").unwrap_or(Value::Null);
    let date = match session.get("created") {
        Some(Value::String(stamp)) => stamp.split('T').next().unwrap_or("").to_string(),
        _ => String::new(),
    };
    if date.is_empty() {
        problems.push("session.json 缺 created 时间戳（context 的 date 无处对账）".to_string());
    }
    let lines: Vec<&str> = task.lines().collect();
    let expect: Vec<(usize, String)> = vec![
        (0, "<context>".to_string()),
        (1, "<environment>".to_string()),
        (2, format!("cwd: {}", run.work)),
        (6, "</environment>".to_string()),
        (
            7,
            format!(
                "<user_instructions path=\"{}{}AGENTS.md\">",
                run.home,
                std::path::MAIN_SEPARATOR
            ),
        ),
        (8, "user rules".to_string()),
        (9, "</user_instructions>".to_string()),
        (10, "</context>".to_string()),
        (11, String::new()),
        (12, "say hello".to_string()),
    ];
    for (index, want) in &expect {
        match lines.get(*index) {
            Some(got) if got == want => {}
            Some(got) => problems.push(format!("task.md 第 {} 行应为 {want:?}，实际 {got:?}", index + 1)),
            None => problems.push(format!("task.md 缺第 {} 行（应为 {want:?}）", index + 1)),
        }
    }
    for (index, prefix) in [(3usize, "os: "), (4, "shell: ")] {
        match lines.get(index) {
            Some(line) if line.starts_with(prefix) => {}
            Some(line) => problems.push(format!("task.md 第 {} 行应以 {prefix:?} 开头：{line:?}", index + 1)),
            None => problems.push(format!("task.md 缺第 {} 行（{prefix}）", index + 1)),
        }
    }
    match lines.get(5) {
        Some(line) if *line == format!("date: {date}") => {}
        Some(line) => problems.push(format!(
            "task.md 的 date 行应与 session.json 的 created 同日（{date}），实际 {line:?}"
        )),
        None => problems.push("task.md 缺 date 行".to_string()),
    }
    if task.matches("<context>").count() != 1 || task.matches("</context>").count() != 1 {
        problems.push(format!(
            "<context> 块应恰好一次：{} / {}",
            task.matches("<context>").count(),
            task.matches("</context>").count()
        ));
    }
    if task.contains("project rules") || task.contains("project_instructions") {
        problems.push("未受信目录的 AGENTS.md 不该进 context 块".to_string());
    }
    if !task.ends_with("</context>\n\nsay hello\n") {
        problems.push(format!(
            "task.md 应以 `</context>\\n\\nsay hello\\n` 结尾：{:?}",
            task.chars().rev().take(30).collect::<String>()
        ));
    }
    let evidence = format!(
        "真实运行的 task.md 逐行比对（{} 字节）：`<context>`/`<environment>`/`cwd: <沙箱 cwd>`/`os:`/`shell:`/`date: {date}`（与 session.json 同日）/`</environment>`/`<user_instructions path=\"<沙箱 home>/AGENTS.md\">`/`user rules`/`</user_instructions>`/`</context>`/空行/任务；未受信项目的 AGENTS.md 被排除",
        task.len()
    );
    problems_verdict("A-M4-04", problems, evidence, "runtime")
}

/// A-M4-05：40000 的截断按**字符**算（`"a"×40001` 被截、`"中"×20001` 不截）。
pub(super) fn exec_forty_thousand_cut(bin: &Path) -> Outcome {
    let mut problems = Vec::new();
    // ASCII 40001 个字符：留 40000 + 截断说明。
    let ascii: Vec<u8> = vec![b'a'; 40_001];
    let ascii_run = match headless(
        bin,
        "m4-05-ascii",
        "say hello",
        &completed_reply("hello from mock", 10, 0, 4),
        &[("AGENTS.md", &ascii)],
        &[],
    ) {
        Ok(run) => run,
        Err(error) => return bad(format!("ASCII 截断用例的真实运行失败：{error}"), "runtime"),
    };
    let task = ascii_run.text("task.md");
    let open = format!(
        "<user_instructions path=\"{}{}AGENTS.md\">\n",
        ascii_run.home,
        std::path::MAIN_SEPARATOR
    );
    let suffix = format!(
        "\n…[truncated; full file: {}{}AGENTS.md]",
        ascii_run.home,
        std::path::MAIN_SEPARATOR
    );
    match between(&task, &open, "\n</user_instructions>") {
        Some(body) => {
            let want = format!("{}{suffix}", "a".repeat(40_000));
            if body != want {
                problems.push(format!(
                    "ASCII 用例的正文不符：{} 字符（期望 40000 + 说明 {} 字符）",
                    body.chars().count(),
                    suffix.chars().count()
                ));
            }
        }
        None => problems.push("ASCII 用例的 task.md 里找不到 <user_instructions> 块".to_string()),
    }
    if !task.ends_with("</context>\n\nsay hello\n") {
        problems.push("ASCII 用例的 task.md 结尾不对".to_string());
    }
    // 中文 20001 个字符：按字符计低于 40000，一个都不截。
    let chinese: Vec<u8> = "中".repeat(20_001).into_bytes();
    let chinese_run = match headless(
        bin,
        "m4-05-cjk",
        "say hello",
        &completed_reply("hello from mock", 10, 0, 4),
        &[("AGENTS.md", &chinese)],
        &[],
    ) {
        Ok(run) => run,
        Err(error) => return bad(format!("中文截断用例的真实运行失败：{error}"), "runtime"),
    };
    let task = chinese_run.text("task.md");
    let open = format!(
        "<user_instructions path=\"{}{}AGENTS.md\">\n",
        chinese_run.home,
        std::path::MAIN_SEPARATOR
    );
    match between(&task, &open, "\n</user_instructions>") {
        Some(body) => {
            let count = body.chars().count();
            if count != 20_001 {
                problems.push(format!("中文用例的正文应是 20001 个字符，实际 {count}"));
            }
            if body.chars().any(|ch| ch != '中') {
                problems.push("中文用例的正文被改动了".to_string());
            }
        }
        None => problems.push("中文用例的 task.md 里找不到 <user_instructions> 块".to_string()),
    }
    if task.contains("truncated") {
        problems.push("中文用例（20001 字符 < 40000 字符）不该出现截断说明".to_string());
    }
    let evidence = "两次真实运行：`AGENTS.md` = 40001 个 `a` → 正文恰好 40000 个 `a` + `…[truncated; full file: <路径>]`；`AGENTS.md` = 20001 个 `中`（40002 字节）→ 正文 20001 个字符原样不截（截断按字符不按字节）".to_string();
    problems_verdict("A-M4-05", problems, evidence, "runtime")
}

/// A-M4-08：`-p --json` 是每行一个 JSON 对象的 NDJSON，`session`（schema 1）首、`result` 末。
pub(super) fn exec_json_events(repo: &mut Repo, bin: &Path, root: &Path) -> Outcome {
    let anchor = match anchor_gate(check_m4(repo, "A-M4-08"), "A-M4-08 的登记测试锚点不成立") {
        Ok(evidence) => evidence,
        Err(outcome) => return outcome,
    };
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let mut problems = Vec::new();
    let stdout = &run.stdout;
    // `--json` 把事件全部写成 stdout 的 NDJSON；stderr 只允许是普通提示（例如未受信目录的提醒），
    // 不许出现任何事件对象（否则下游按行解析会漏事件）。
    for line in run.stderr.lines() {
        if line.trim_start().starts_with('{') && serde_json::from_str::<Value>(line).is_ok() {
            problems.push(format!("stderr 泄漏了 JSON 事件：{line}"));
        }
    }
    if !stdout.ends_with('\n') {
        problems.push(format!("stdout 没有以换行结尾：{stdout:?}"));
    }
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.len() < 2 {
        problems.push(format!("--json 至少两行（session + result），实际 {lines:?}"));
    }
    let mut events: Vec<Value> = Vec::new();
    for line in &lines {
        match serde_json::from_str::<Value>(line) {
            Ok(value) => events.push(value),
            Err(error) => problems.push(format!("stdout 出现非 JSON 行（{error}）：{line}")),
        }
    }
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        if first.get("type").and_then(Value::as_str) != Some("session") {
            problems.push(format!("首行不是 session 事件：{first}"));
        }
        if first.get("schema").and_then(Value::as_u64) != Some(1) {
            problems.push(format!("session 事件的 schema 应为 1：{first}"));
        }
        let want = key_set(&["type", "schema", "id", "path", "resumed", "version"]);
        if json_keys(first) != want {
            problems.push(format!(
                "session 事件的字段集不符：{:?}",
                json_keys(first).difference(&want).collect::<Vec<_>>()
            ));
        }
        if first.get("resumed").and_then(Value::as_bool) != Some(false) {
            problems.push(format!("session.resumed 应为 false：{first}"));
        }
        if first.get("id").and_then(Value::as_str) != Some(run.id.as_str()) {
            problems.push(format!(
                "session.id 应为会话目录名 {}，实际 {:?}",
                run.id,
                first.get("id")
            ));
        }
        if first.get("path").and_then(Value::as_str) != Some(run.session_path().as_str()) {
            problems.push(format!(
                "session.path 应为 {}，实际 {:?}",
                run.session_path(),
                first.get("path")
            ));
        }
        if last.get("type").and_then(Value::as_str) != Some("result") {
            problems.push(format!("末行不是 result 事件：{last}"));
        }
        let want = key_set(&["type", "status", "summary", "session", "model", "usage"]);
        if json_keys(last) != want {
            problems.push(format!("result 事件的字段集不符：{:?}", json_keys(last)));
        }
        if last.get("status").and_then(Value::as_str) != Some("done") {
            problems.push(format!("result.status 应为 done：{last}"));
        }
        if last.get("summary").and_then(Value::as_str) != Some("hello from mock") {
            problems.push(format!("result.summary 应为模型回复：{last}"));
        }
        let usage_keys = key_set(&[
            "model_calls",
            "tool_calls",
            "input_tokens",
            "cached_tokens",
            "cache_write_tokens",
            "output_tokens",
            "cost_usd",
        ]);
        if let Some(usage) = last.get("usage") {
            if json_keys(usage) != usage_keys {
                problems.push(format!("result.usage 的七个键不符：{usage}"));
            }
            if usage.get("model_calls").and_then(Value::as_u64) != Some(1) {
                problems.push(format!("result.usage.model_calls 应为 1：{usage}"));
            }
            if usage.get("input_tokens").and_then(Value::as_u64) != Some(10)
                || usage.get("output_tokens").and_then(Value::as_u64) != Some(4)
            {
                problems.push(format!("result.usage 的 token 数应为假模型回报的 10/4：{usage}"));
            }
        } else {
            problems.push("result 事件缺 usage".to_string());
        }
        for event in events.iter().skip(1).take(events.len().saturating_sub(2)) {
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            if !JSON_EVENT_KINDS.contains(&kind) {
                problems.push(format!("出现 §3.7 之外的事件种类 {kind:?}：{event}"));
            }
        }
    }
    let kinds: Vec<String> = events
        .iter()
        .map(|event| event.get("type").and_then(Value::as_str).unwrap_or("?").to_string())
        .collect();
    let evidence = format!(
        "--json 的 {} 行全部是 JSON 对象（种类 {:?}）：首行 session（schema=1、字段集与 id/path 对得上本次会话）、末行 result（status=done、summary 是模型回复、usage 七键齐全且 token 数与假模型回报一致）；登记测试锚点：{anchor}",
        lines.len(),
        kinds
    );
    problems_verdict("A-M4-08", problems, evidence, "runtime")
}
