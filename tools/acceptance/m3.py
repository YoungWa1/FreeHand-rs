"""A-M3-01…A-M3-11 的机械判定：判据 → 真正执行该判据的测试 → 测试体内必须存在的断言。

`docs/11-acceptance.md` §5.4 的 11 条 M3 判据全部是运行时事实。本脚本不启动 agent、不跑 cargo（那是门命令
`cargo test --workspace --exclude freehand-desktop` 的职责），但它也不接受"有个名字像的测试"：每条判据都钉到
具体的测试函数，并要求函数体里出现**该判据点名的断言**——字节比对、sha、`# {status}\\n\\n{summary}\\n` 的
构造式、键集合比较、`pid_alive`、`bash_calls`、`last_error.txt` 等。缺测试、缺片段、缺夹具都算 `auto-fail`。

端到端那部分尤其不能降标准：`m3_end_to_end.rs` 里必须出现 `TcpListener::bind`（真的本地假 provider）与
`ReqwestHttp`（真的 HTTP 客户端），否则 A-M3-01/02/05 只剩一个返回固定值的 stub，什么也没证明。

判据与测试的对应关系：

| 判据 | 证据 |
|---|---|
| `A-M3-01` | 真实 TCP 假 provider 驱动 `Agent::run`；transcript 与 Python 黄金夹具逐字节相等（含 `1e-05`/`1e+16`） |
| `A-M3-02` | `meta.transcript_sha` == sha256(刚写下的字节)，且等于黄金 sha |
| `A-M3-03` | `log/result.md` == `# {status}\\n\\n{summary}\\n`，并等于黄金字节 |
| `A-M3-04` | journal 行数/事件顺序/每行键集合相等，归一化时间与输出路径后值相等 |
| `A-M3-05` | `meta.json` 的 23 个计数字段相等（不含 N2/N3 时间字段与 session_id） |
| `A-M3-06` | 状态行 6 组夹具逐字节相等；`cost_known=False` 时整段成本被省略 |
| `A-M3-07` | 中途编辑：编辑项在前、tail 在后，`saved_len` 未提前推进，告警文案一致 |
| `A-M3-08` | 400 回滚到 `last_good`；`good=false` 的保存不覆盖它；错误文本回给模型 |
| `A-M3-09` | 外部取消正在跑的命令：进程树全灭、turn 以取消结束、不计 `bash_calls`、无输出给模型 |
| `A-M3-10` | headless 取消：`crashes+1`、写 `last_error.txt`、退出码 1，且命令进程已死 |
| `A-M3-11` | 三层重试共用 `retry_budget_s`，每次 `call_model` 从零开始 |

`A-M3-11` 以文档原文为准（"三层重试预算"）。上下文压缩的预算与条数规则属于 `R-M3`，由
`crates/freehand-agent/tests/compaction.rs` 的夹具驱动用例覆盖，不是本条判据。
"""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path

def _squash(text: str) -> str:
    """Whitespace-insensitive comparison: `cargo fmt` may re-wrap an assertion without changing it."""
    return " ".join(text.split())

ROOT = Path(__file__).resolve().parent.parent.parent

ASSERT_RE = re.compile(r"\bassert(?:_eq|_ne)?!")
ATTR_RE = re.compile(r"#\[(?:tokio::)?test[^\]]*\]")

E2E = "crates/freehand-agent/tests/m3_end_to_end.rs"
HEADLESS = "crates/freehand-agent/tests/headless_parity.rs"
JOURNAL_PARITY = "crates/freehand-agent/tests/journal_parity.rs"
TURN_LOOP = "crates/freehand-agent/tests/turn_loop.rs"
BASH_TOOL = "crates/freehand-agent/tests/bash_tool.rs"
AGENT_SESSION = "crates/freehand-agent/tests/agent_session.rs"
RETRY = "crates/freehand-agent/tests/retry_budget.rs"
STATUSLINE = "crates/freehand-agent/tests/statusline.rs"
HEADLESS_FIXTURE = "crates/freehand-agent/tests/fixtures/headless"
STATUSLINE_FIXTURE = "crates/freehand-agent/tests/fixtures/statusline.json"

# 判据 → {文件级必须出现的字面量}、[(文件, 测试函数, 最少 assert 数, 必须出现的字面量)]。
# 文件级字面量证明"机制在"（真 socket、真进程存在性检查）；测试级字面量证明"断言就是这个判据点名的东西"。
CRITERIA: dict[str, dict] = {
    "A-M3-01": {
        "evidence": (
            "m3_end_to_end.rs 用真实 TCP 假 provider（`TcpListener::bind` + `ReqwestHttp`）驱动 `Agent::run`，"
            "把 transcript.json 与 Python 运行时写的黄金夹具逐字节比较（含 `1e-05` / `1e+16` 浮点拼写）；"
            "headless_parity.rs 另用录制的 SSE 字节经真实 send 层再比一次"
        ),
        "file_literals": {
            E2E: ["TcpListener::bind", "ReqwestHttp", "fn read_http_body", "fn write_sse"],
        },
        "tests": [
            (
                E2E,
                "a_local_fake_provider_headless_run_matches_the_golden_bytes",
                12,
                [
                    "A-M3-01 transcript.json",
                    "fixture_bytes(\"transcript.json\")",
                    "assert_bytes_equal",
                    "1e-05",
                    "1e+16",
                    "provider.request_bodies()",
                ],
            ),
            (
                HEADLESS,
                "headless_run_matches_the_python_golden_byte_for_byte",
                6,
                ["A-M3-01 transcript.json", "fixture_bytes(\"transcript.json\")", "assert_bytes_equal"],
            ),
        ],
    },
    "A-M3-02": {
        "evidence": (
            "m3_end_to_end.rs 断言 meta.transcript_sha == sha256(刚落盘的 transcript 字节)，并等于黄金 sha；"
            "headless_parity.rs 先验证黄金夹具自身的 sha 就是其字节的 sha256"
        ),
        "tests": [
            (
                E2E,
                "a_local_fake_provider_headless_run_matches_the_golden_bytes",
                12,
                [
                    "A-M3-02",
                    "sha256_hex(&actual_transcript)",
                    "transcript_sha",
                    "sha256_hex(&golden_transcript)",
                ],
            ),
            (
                HEADLESS,
                "the_golden_transcript_sha_is_the_hash_of_the_golden_bytes",
                2,
                ["A-M3-02", "sha256_hex(&transcript)"],
            ),
        ],
    },
    "A-M3-03": {
        "evidence": (
            "m3_end_to_end.rs 断言 log/result.md 恰为 `# done\\n\\n{summary}\\n` 并等于黄金字节；"
            "journal_parity.rs 对每种 status（空 summary、多行 summary）逐字节验证同一构造式"
        ),
        "tests": [
            (
                E2E,
                "a_local_fake_provider_headless_run_matches_the_golden_bytes",
                12,
                ["A-M3-03", "# done\\n\\n{summary}\\n", "fixture_bytes(\"result.md\")"],
            ),
            (
                JOURNAL_PARITY,
                "result_md_is_exactly_the_status_line_plus_summary",
                4,
                ["A-M3-03", "# {status}\\n\\n{summary}\\n", "fixture_bytes(\"result.md\")"],
            ),
        ],
    },
    "A-M3-04": {
        "evidence": (
            "m3_end_to_end.rs 逐行比较 journal：行数、kind 顺序、每行键集合相等，只归一化 ts/duration_s/output 路径；"
            "journal_parity.rs 用 `KNOWN_VALUE_DIFFS == 0` 对同一黄金 journal 复核键集合与值"
        ),
        "tests": [
            (
                E2E,
                "a_local_fake_provider_headless_run_matches_the_golden_bytes",
                12,
                ["A-M3-04", "keys(actual)", "normalised(actual)", "journal.jsonl"],
            ),
            (
                JOURNAL_PARITY,
                "every_journal_line_has_the_golden_key_set",
                3,
                ["A-M3-04", "keys(actual)", "keys(expected)", "difference(&expected_keys)"],
            ),
            (
                JOURNAL_PARITY,
                "journal_values_match_the_golden_after_normalisation",
                1,
                ["A-M3-04", "value_diffs", "KNOWN_VALUE_DIFFS"],
            ),
        ],
    },
    "A-M3-05": {
        "file_literals": {E2E: ["transcript_edit_pending"]},
        "evidence": (
            "m3_end_to_end.rs 与 headless_parity.rs 都按 META_FIELDS（23 个计数字段，排除 t0/elapsed_s/"
            "model_latency_s/throttle_wait_s 与 session_id）逐字段与黄金 meta.json 比较"
        ),
        "tests": [
            (
                E2E,
                "a_local_fake_provider_headless_run_matches_the_golden_bytes",
                12,
                ["A-M3-05", "META_FIELDS", "golden_meta.get(key)"],
            ),
            (
                HEADLESS,
                "headless_run_matches_the_python_golden_byte_for_byte",
                6,
                ["A-M3-05", "META_FIELDS", "golden_meta.get(key)"],
            ),
        ],
    },
    "A-M3-06": {
        "evidence": (
            "statusline.rs 的 6 组夹具（small / million_tokens / cost_unknown / zero / large_cost / "
            "context_near_limit）逐字节比较；另一条断言 cost_unknown 时整段成本（含 ` | ` 分隔符）被省略"
        ),
        "tests": [
            (
                STATUSLINE,
                "six_fixture_cases_match_upstream_byte_for_byte",
                2,
                [
                    "assert_eq!(cases.len(), 6",
                    "small,million_tokens,cost_unknown,zero,large_cost,context_near_limit",
                    "assert_bytes(name, \"status line\"",
                ],
            ),
            (
                STATUSLINE,
                "cost_segment_is_omitted_entirely_when_unknown",
                2,
                ["cost_unknown", "matches(\" | \").count(), 3"],
            ),
        ],
    },
    "A-M3-07": {
        "evidence": (
            "turn_loop.rs 在 turn 中途用真实 bash 重写 transcript.json：断言编辑项在前、本轮 tail（function_call）"
            "在后，`transcript_edits == 2` 证明 `saved_len` 没有被提前推进，告警文案出现在状态行之前"
        ),
        "tests": [
            (
                TURN_LOOP,
                "mid_turn_edit_puts_the_edit_first_and_keeps_the_tail",
                8,
                [
                    "transcript_edits\"]",
                    "edited-b",
                    "saved_len",
                    "loaded your edited transcript.json",
                    "flush_notes must precede",
                ],
            ),
        ],
    },
    "A-M3-08": {
        "evidence": (
            "turn_loop.rs 用 400 响应触发回滚：被拒绝的孤立 output 消失、last_good 仍只有原始 task、"
            "错误文本回给模型、journal 出现 transcript_revert；另一条用例复跑回滚后 last_good 的重存字节"
        ),
        "tests": [
            (
                TURN_LOOP,
                "http_400_rolls_back_to_last_good_and_shows_the_error",
                10,
                [
                    "last_good",
                    "orphan",
                    "No matching tool call for orphan",
                    "transcript_revert",
                    "good=false",
                ],
            ),
            (
                TURN_LOOP,
                "http_400_rollback_resaves_last_good_like_upstream",
                4,
                ["last_good", "400"],
            ),
        ],
    },
    "A-M3-09": {
        "evidence": (
            "m3_end_to_end.rs 在 agent 循环里跑一个真在运行的 shell + 长驻孙进程，等两者都出现在 tasklist 后从"
            "外部取消：断言 turn 以 Cancelled 结束、返回耗时远小于命令自身 sleep、`wait_until_dead` 证明进程树全灭、"
            "`bash_calls == 0` 且 transcript 里没有 function_call_output；bash_tool.rs 另有直接调 bash::run 的同款"
            "进程存在性用例"
        ),
        "file_literals": {
            E2E: [
                "fn pid_alive",
                "fn wait_until_dead",
                "fn long_running_command",
                "pids survived the cancel",
            ],
        },
        "tests": [
            (
                E2E,
                "cancelling_a_running_bash_kills_the_tree_and_ends_the_turn_cancelled",
                5,
                [
                    "RunOutcome::Cancelled",
                    "wait_until_dead",
                    "bash_calls\"]",
                    "function_call_output",
                    "returned_after",
                ],
            ),
            (
                BASH_TOOL,
                "cancelling_kills_the_whole_tree_and_returns_no_text",
                4,
                ["BashFailure::Cancelled", "pid_alive", "taskkill"],
            ),
        ],
    },
    "A-M3-10": {
        "evidence": (
            "m3_end_to_end.rs 在 headless 模式下取消真在运行的命令：断言退出码 1、`crashes == 1`、"
            "`last_error.txt` 内容为 `interrupted`、status 为 `error`，并用 `wait_until_dead` 证明命令进程已死；"
            "agent_session.rs 另有先取消再进入 headless run 的用例"
        ),
        "tests": [
            (
                E2E,
                "a_cancelled_headless_run_is_a_crash_and_the_command_is_dead",
                6,
                ["A-M3-10", "exit_code()", "crashes\"]", "last_error.txt", "wait_until_dead"],
            ),
            (
                AGENT_SESSION,
                "a_cancelled_headless_run_is_a_crash",
                3,
                ["A-M3-10", "exit_code(), 1", "crashes\"]", "last_error.txt"],
            ),
        ],
    },
    "A-M3-11": {
        "evidence": (
            "retry_budget.rs 用注入的 jitter 与短预算证明 request/stream 两层共用同一个 retry_budget_s"
            "（0.25 时第二层被拒，0.5 时两层各一次），并用同一 turn 的两次 call_model 证明每次从零开始；"
            "turn_loop.rs 在真实 turn 循环里复跑同一性质。上下文压缩预算属于 R-M3（compaction.rs 夹具用例）"
        ),
        "tests": [
            (
                RETRY,
                "request_and_stream_retries_share_one_budget",
                6,
                ["retry_budget_s", "tight.layers()", "roomy.layers()", "the sum exceeds the budget"],
            ),
            (
                RETRY,
                "every_call_model_starts_with_a_full_budget",
                5,
                ["retry_budget_s", "outcome.waits()", "two calls, each retried once"],
            ),
            (
                TURN_LOOP,
                "retry_budget_is_shared_and_reset_per_model_call",
                3,
                ["retry_budget_s", "TurnEnd::Replied"],
            ),
        ],
    },
}


def function_body(text: str, name: str) -> str | None:
    """One top-level test function, from its `fn` to the first column-0 `}` (integration tests are flat)."""
    match = re.search(rf"^(?:async )?fn {re.escape(name)}\s*\(", text, re.M)
    if not match:
        return None
    end = re.search(r"^\}", text[match.start():], re.M)
    if not end:
        return None
    return text[match.start(): match.start() + end.start() + 1]


def _preamble(repo) -> str | None:
    """Facts the whole M3 bench depends on; `None` when they all hold."""
    for rel in (E2E, HEADLESS_FIXTURE + "/transcript.json", HEADLESS_FIXTURE + "/meta.json",
                HEADLESS_FIXTURE + "/journal.jsonl", HEADLESS_FIXTURE + "/result.md",
                STATUSLINE_FIXTURE):
        if not repo.exists(rel):
            return f"M3 证据文件缺失：{rel}"
    e2e = repo.text(E2E)
    for literal in ("TcpListener::bind", "ReqwestHttp"):
        if literal not in e2e:
            return f"{E2E} 不再用真实本地假 provider（缺 `{literal}`），端到端证据失效"
    # The fixture must be self-consistent: its recorded sha is the hash of its own bytes.
    fixture_transcript = (ROOT / HEADLESS_FIXTURE / "transcript.json").read_bytes()
    fixture_meta = json.loads(repo.text(HEADLESS_FIXTURE + "/meta.json"))
    if fixture_meta.get("transcript_sha") != hashlib.sha256(fixture_transcript).hexdigest():
        return "headless 夹具的 transcript_sha 不等于其 transcript.json 字节的 sha256"
    # A-M3-06's six inputs are part of the criterion ("6 组输入").
    try:
        cases = json.loads(repo.text(STATUSLINE_FIXTURE)).get("cases", [])
    except json.JSONDecodeError as error:
        return f"statusline 夹具不是合法 JSON：{error}"
    if len(cases) != 6:
        return f"statusline 夹具应有 6 组输入，实际 {len(cases)} 组"
    return None


def check(repo) -> dict[str, tuple[bool, str]]:
    """Every M3 criterion as `(passed, evidence)`."""
    preamble = _preamble(repo)
    if preamble is not None:
        return {"*": (False, preamble)}

    results: dict[str, tuple[bool, str]] = {}
    for cid, entry in CRITERIA.items():
        gaps: list[str] = []
        details: list[str] = []
        for rel, literals in entry.get("file_literals", {}).items():
            if not repo.exists(rel):
                gaps.append(f"缺文件 {rel}")
                continue
            text = repo.text(rel)
            missing = [literal for literal in literals if _squash(literal) not in _squash(text)]
            if missing:
                gaps.append(f"{rel} 缺少机制字面量：" + "、".join(f"`{item}`" for item in missing))

        for rel, name, min_asserts, literals in entry["tests"]:
            if not repo.exists(rel):
                gaps.append(f"缺测试文件 {rel}")
                continue
            text = repo.text(rel)
            if not ATTR_RE.search(text):
                gaps.append(f"{rel} 没有任何 `#[test]` / `#[tokio::test]` 属性，测试不会被 cargo 收集")
                continue
            body = function_body(text, name)
            if body is None:
                gaps.append(f"{rel} 没有测试 `{name}`")
                continue
            count = len(ASSERT_RE.findall(body))
            if count < min_asserts:
                gaps.append(f"`{name}` 只有 {count} 条 assert，判据要求 ≥ {min_asserts}")
            missing = [literal for literal in literals if _squash(literal) not in _squash(body)]
            if missing:
                gaps.append(f"`{name}` 缺少断言片段：" + "、".join(f"`{item}`" for item in missing))
            details.append(f"`{name}`（{count} 条 assert）")

        if gaps:
            results[cid] = (False, "；".join(gaps))
        else:
            results[cid] = (
                True,
                f"{' + '.join(details)} 覆盖该判据；{entry['evidence']}",
            )
    return results


def verdict(repo, cid: str) -> tuple[bool, str]:
    """`repo` needs `.text(rel)` / `.exists(rel)` / `.root()`; `cid` is `A-M3-01` … `A-M3-11`."""
    if cid not in CRITERIA:
        raise ValueError(f"未知的 M3 判据：{cid}")
    problem = _preamble(repo)
    if problem is not None:
        return False, problem
    return check(repo)[cid]
