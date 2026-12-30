//! 实判：真实 headless 运行的 `A-M3-01..06`（transcript / sha / result.md / journal / meta / 状态行）。
//!
//! 沙箱、假模型与分派在 `checks_exec.rs`；`A-M4-*` 的实判在 `exec_session.rs`。

use super::*;

use std::path::Path;
use std::sync::Arc;

/// 共用那一次真实运行；失败时把理由带成 `bad`。
pub(super) fn main_run_or_bad(root: &Path, bin: &Path) -> Result<Arc<Result<Headless, String>>, Outcome> {
    let run = main_run(root, bin);
    match &*run {
        Ok(_) => Ok(run),
        Err(error) => Err(bad(format!("真实 headless 运行失败：{error}"), "runtime")),
    }
}

/// A-M3-01：`transcript.json` 的条目顺序、内容与落盘格式。
pub(super) fn exec_transcript(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let mut problems = Vec::new();
    let raw = run.bytes("transcript.json");
    let text = run.text("transcript.json");
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => {
            return bad(format!("transcript.json 不是合法 JSON：{error}"), "runtime");
        }
    };
    let items = parsed
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.len() != 3 {
        problems.push(format!(
            "transcript.json 应有 3 条目（user/assistant/harness），实际 {}",
            items.len()
        ));
    }
    let roles: Vec<&str> = items
        .iter()
        .map(|item| item.get("role").and_then(Value::as_str).unwrap_or(""))
        .collect();
    if roles != vec!["user", "assistant", "developer"] {
        problems.push(format!("条目角色顺序应为 user/assistant/developer，实际 {roles:?}"));
    }
    // 第一条：user 的 input_text 就是 task.md 的字节（context 块 + 任务）。
    let user_text = items
        .first()
        .and_then(|item| item.get("content"))
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let task = run.text("task.md");
    if user_text.is_empty() || user_text != task {
        problems.push(format!(
            "transcript 里 user 的 input_text 与 task.md 不逐字节相等（{} vs {} 字节）",
            user_text.len(),
            task.len()
        ));
    }
    if !user_text.starts_with("<context>\n<environment>\n") {
        problems.push("user 的 input_text 没有以上游的 `<context>` 块开头".to_string());
    }
    // 第二条：assistant 的 output_text 就是模型回复的字节。
    let assistant_text = items
        .get(1)
        .and_then(|item| item.get("content"))
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if assistant_text != "hello from mock" {
        problems.push(format!(
            "assistant 的 output_text 应为 \"hello from mock\"，实际 {assistant_text:?}"
        ));
    }
    let assistant_type = items
        .get(1)
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if assistant_type != "message" {
        problems.push(format!("assistant 条目的 type 应为 message，实际 {assistant_type:?}"));
    }
    // 第三条：`[harness] turn 1 | …` 状态行（developer 角色）。
    let harness_text = items
        .get(2)
        .and_then(|item| item.get("content"))
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !harness_text.starts_with("[harness] turn 1 | context ") {
        problems.push(format!("第三条不是状态行：{harness_text:?}"));
    }
    // 落盘格式：indent=1、`ensure_ascii=False`、顶层键 `items` 在最前。
    if !text.starts_with("{\n \"items\": [\n  {\n") {
        problems.push(format!(
            "transcript.json 的落盘格式不对：{:?}",
            text.chars().take(24).collect::<String>()
        ));
    }
    if raw.is_empty() {
        problems.push("transcript.json 为空".to_string());
    }
    let evidence = format!(
        "真实 headless 运行的 transcript.json：{} 字节、3 条目（user 的 input_text == task.md 逐字节；assistant 的 output_text == 模型回复；developer 为 `[harness]` 状态行）；indent=1 落盘；模型端点被调用 {} 次",
        raw.len(),
        run.requests
    );
    problems_verdict("A-M3-01", problems, evidence, "runtime")
}

/// A-M3-02：`meta.transcript_sha` 等于对 `transcript.json` 字节的 sha256。
pub(super) fn exec_transcript_sha(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let meta = match run.json("meta.json") {
        Ok(value) => value,
        Err(error) => return bad(error, "runtime"),
    };
    let recorded = meta
        .get("transcript_sha")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let bytes = run.bytes("transcript.json");
    if bytes.is_empty() {
        return bad("transcript.json 缺失或为空，无法核对 transcript_sha", "runtime");
    }
    let actual = sha256_hex(bytes);
    if recorded != actual {
        return bad(
            format!(
                "meta.transcript_sha={recorded}（{} 位）与 transcript.json 的 sha256={actual} 不符",
                recorded.len()
            ),
            "runtime",
        );
    }
    ok(
        format!(
            "真实运行的 meta.transcript_sha == sha256(transcript.json {} 字节) = {actual}…（来源：本进程算出的哈希，不是读文档）",
            bytes.len()
        ),
        "runtime",
    )
}

/// A-M3-03：`log/result.md` 等于 `# {status}\n\n{summary}\n`。
pub(super) fn exec_result_md(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let result = run.text("result.md");
    let expected = "# done\n\nhello from mock\n";
    if result != expected {
        return bad(
            format!("log/result.md 不符：期望 {expected:?}，实际 {result:?}"),
            "runtime",
        );
    }
    if run.code != Some(0) {
        return bad(format!("`-p say hello` 退出码 {:?}（期望 0）", run.code), "runtime");
    }
    ok(
        "真实运行（退出码 0）的 log/result.md 逐字节等于 `# done\\n\\nhello from mock\\n`（状态行 + 空行 + 摘要）"
            .to_string(),
        "runtime",
    )
}

/// A-M3-04：`journal.jsonl` 每行的键集合与值。
pub(super) fn exec_journal(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let mut problems = Vec::new();
    let text = run.text("journal.jsonl");
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    if lines.len() != 4 {
        problems.push(format!(
            "journal.jsonl 应有 4 行（user/model_call/assistant/finish），实际 {}",
            lines.len()
        ));
    }
    let expected: [(&str, &[&str]); 4] = [
        ("user", &["ts", "turn", "kind", "text"]),
        (
            "model_call",
            &[
                "ts",
                "turn",
                "kind",
                "request",
                "model",
                "request_model",
                "status",
                "input_tokens",
                "cached_tokens",
                "cache_write_tokens",
                "output_tokens",
                "reasoning_tokens",
                "cost_usd",
                "latency_s",
                "incomplete",
            ],
        ),
        ("assistant", &["ts", "turn", "kind", "text"]),
        ("finish", &["ts", "turn", "kind", "status", "summary"]),
    ];
    for (index, line) in lines.iter().enumerate() {
        let parsed: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                problems.push(format!("journal 第 {} 行不是 JSON：{error}", index + 1));
                continue;
            }
        };
        let Some((kind, keys)) = expected.get(index) else {
            continue;
        };
        if parsed.get("kind").and_then(Value::as_str) != Some(*kind) {
            problems.push(format!(
                "journal 第 {} 行 kind 应为 {kind}，实际 {:?}",
                index + 1,
                parsed.get("kind")
            ));
        }
        let got = json_keys(&parsed);
        let want = key_set(keys);
        if got != want {
            let missing: Vec<&String> = want.difference(&got).collect();
            let extra: Vec<&String> = got.difference(&want).collect();
            problems.push(format!(
                "journal 第 {} 行键集合不符：缺 {missing:?} 多 {extra:?}",
                index + 1
            ));
        }
    }
    if let Some(first) = lines.get(1).and_then(|line| serde_json::from_str::<Value>(line).ok()) {
        for (key, want) in [
            ("model", "gpt-test"),
            ("status", "completed"),
            ("request_model", "gpt-6.1-sol"),
        ] {
            if first.get(key).and_then(Value::as_str) != Some(want) {
                problems.push(format!("journal 第 1 行 {key} 应为 {want}，实际 {:?}", first.get(key)));
            }
        }
        // 假模型的 usage（input 10 / output 4）必须原样落到 journal。
        for (key, want) in [("input_tokens", 10), ("output_tokens", 4), ("cached_tokens", 0)] {
            if first.get(key).and_then(Value::as_u64) != Some(want) {
                problems.push(format!("journal 第 1 行 {key} 应为 {want}，实际 {:?}", first.get(key)));
            }
        }
    }
    if let Some(last) = lines.last().and_then(|line| serde_json::from_str::<Value>(line).ok()) {
        for (key, want) in [("status", "done"), ("summary", "hello from mock")] {
            if last.get(key).and_then(Value::as_str) != Some(want) {
                problems.push(format!("journal 末行 {key} 应为 {want}，实际 {:?}", last.get(key)));
            }
        }
    }
    let evidence = format!(
        "真实运行的 journal.jsonl：{} 行，逐行键集合与值（model_call 的 input/output/cached tokens 等于假模型回报的 10/4/0；assistant 的 text 是摘要；finish 的 status=done）",
        lines.len()
    );
    problems_verdict("A-M3-04", problems, evidence, "runtime")
}

/// A-M3-05：`meta.json` 的计数字段与本次运行一致（不含归一化项之外的手改）。
pub(super) fn exec_meta(bin: &Path, root: &Path) -> Outcome {
    let run = match main_run_or_bad(root, bin) {
        Ok(run) => run,
        Err(outcome) => return outcome,
    };
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(error.clone(), "runtime"),
    };
    let meta = match run.json("meta.json") {
        Ok(value) => value,
        Err(error) => return bad(error, "runtime"),
    };
    let mut problems = Vec::new();
    for (key, want) in [
        ("turn", 1),
        ("model_calls", 1),
        ("tool_calls", 0),
        ("bash_calls", 0),
        ("crashes", 0),
    ] {
        if meta.get(key).and_then(Value::as_u64) != Some(want) {
            problems.push(format!("meta.{key} 应为 {want}，实际 {:?}", meta.get(key)));
        }
    }
    for (key, want) in [
        ("input_tokens", 10),
        ("cached_tokens", 0),
        ("cache_write_tokens", 0),
        ("output_tokens", 4),
        ("reasoning_tokens", 0),
        ("transcript_edits", 0),
    ] {
        if meta.get(key).and_then(Value::as_u64) != Some(want) {
            problems.push(format!("meta.{key} 应为 {want}，实际 {:?}", meta.get(key)));
        }
    }
    for (key, want) in [("status", "done"), ("finish_summary", "hello from mock")] {
        if meta.get(key).and_then(Value::as_str) != Some(want) {
            problems.push(format!("meta.{key} 应为 {want}，实际 {:?}", meta.get(key)));
        }
    }
    if meta.get("cost_known").and_then(Value::as_bool) != Some(true) {
        problems.push(format!("meta.cost_known 应为 true，实际 {:?}", meta.get("cost_known")));
    }
    let version = meta.get("version").and_then(Value::as_str).unwrap_or("");
    if !Regex::new(r"^\d+\.\d+\.\d+$")
        .map(|re| re.is_match(version))
        .unwrap_or(false)
    {
        problems.push(format!("meta.version 不是产品版本形状：{version:?}"));
    }
    if meta.get("session_id").and_then(Value::as_str).map(|id| id.len()) != Some(32) {
        problems.push(format!("meta.session_id 应是 32 位 hex：{:?}", meta.get("session_id")));
    }
    if meta.get("elapsed_s").and_then(Value::as_f64).is_none() {
        problems.push("meta 缺 elapsed_s".to_string());
    }
    let evidence = format!(
        "真实运行的 meta.json：turn=1 / model_calls=1 / tool_calls=0 / input_tokens=10 / output_tokens=4 / status=done / finish_summary 等于模型回复 / crashes=0 / cost_known=true / version={version}（计数字段与假模型回报逐项相等）"
    );
    problems_verdict("A-M3-05", problems, evidence, "runtime")
}

/// A-M3-06：状态行渲染（千分位、`cost_known` 省略规则之外的部分）+ 成本 `.2f`。
pub(super) fn exec_status_line(bin: &Path, root: &Path) -> Outcome {
    let run = big_usage_run(root, bin);
    let run = match &*run {
        Ok(run) => run,
        Err(error) => return bad(format!("真实 headless 运行（大 usage）失败：{error}"), "runtime"),
    };
    let transcript: Value = match run.json("transcript.json") {
        Ok(value) => value,
        Err(error) => return bad(error, "runtime"),
    };
    let harness = transcript
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.last())
        .and_then(|item| item.get("content"))
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut problems = Vec::new();
    // `[harness] turn 1 | context 1,234,567 / 500,000 tokens | total in 1,234,567 (cached 0) out 56 | $4.94 | 0.0 min elapsed`
    let pattern = Regex::new(
        r"^\[harness\] turn 1 \| context 1,234,567 / 500,000 tokens \| total in 1,234,567 \(cached 0\) out 56 \| \$(\d+\.\d{2}) \| \d+\.\d min elapsed$",
    )
    .unwrap();
    match pattern.captures(&harness) {
        Some(captures) => {
            let cost = &captures[1];
            // 成本不是 0：6 位输入 token 的模型调用必须有非零美元值，且两位小数（`.2f`）。
            if cost == "0.00" {
                problems.push(format!("大 usage 的成本仍是 $0.00：{harness:?}"));
            }
        }
        None => problems.push(format!("状态行与期望形状不符：{harness:?}")),
    }
    // meta 里的计数字段来自同一次运行（大数不得被截断成整数溢出值）。
    match run.json("meta.json") {
        Ok(meta) => {
            if meta.get("input_tokens").and_then(Value::as_u64) != Some(1_234_567) {
                problems.push(format!(
                    "meta.input_tokens 应为 1234567，实际 {:?}",
                    meta.get("input_tokens")
                ));
            }
            if meta.get("output_tokens").and_then(Value::as_u64) != Some(56) {
                problems.push(format!(
                    "meta.output_tokens 应为 56，实际 {:?}",
                    meta.get("output_tokens")
                ));
            }
        }
        Err(error) => problems.push(error),
    }
    let evidence = format!(
        "真实运行（假模型回报 input 1234567 / output 56）的状态行逐字符匹配：`context 1,234,567 / 500,000 tokens`、`total in 1,234,567 (cached 0) out 56`、成本两位小数且非零 —— 千分位与 `.2f` 都是实际渲染出来的：{harness}"
    );
    problems_verdict("A-M3-06", problems, evidence, "runtime")
}
