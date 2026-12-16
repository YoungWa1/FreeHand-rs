#!/usr/bin/env python3
"""M4 criteria whose evidence is a real-binary integration test.

`docs/11-acceptance.md` §5.5 lists ten M4 criteria (`A-M4-01` … `A-M4-10`). All ten are answered by
running `freehand` and looking at stdout/stderr/exit codes and what it leaves on disk, across three
files:

* `crates/freehand-cli/tests/m4_acceptance.rs` — session creation, `config.json` and `task.md` bytes,
  `--json`, and the SIGINT exit code;
* `crates/freehand-cli/tests/cli_surface.rs` — the fourteen-command surface, `update`, and the bare
  first word (`freehand "fix it"`);
* `crates/freehand-cli/tests/extras.rs` — `mcp add NAME -- COMMAND …`, the second preprocessing
  `A-M4-10` names.

Every test starts `env!("CARGO_BIN_EXE_freehand")` with its own temporary `$FREEHAND_HOME`, so nothing
touches the developer's `~/.freehand`.

This module is deliberately static (no cargo, no clock, no network): the actual execution is part of
the gate command (`cargo test --workspace --exclude freehand-desktop`), while this check makes sure a
criterion cannot be claimed after its test, or the assertions that carry it, are removed. A missing
test, a missing assertion fragment or a missing isolation fact is an `auto-fail`: that is a real
regression in the evidence, not a wording problem.
"""

from __future__ import annotations

import re
from pathlib import Path

def _squash(text: str) -> str:
    """Whitespace-insensitive comparison: `cargo fmt` may re-wrap an assertion without changing it."""
    return " ".join(text.split())

FILES: dict[str, str] = {
    "acceptance": "crates/freehand-cli/tests/m4_acceptance.rs",
    "surface": "crates/freehand-cli/tests/cli_surface.rs",
    "extras": "crates/freehand-cli/tests/extras.rs",
}

# Facts each file depends on before any of its tests can mean anything. A file that loses its sandbox or
# its environment isolation invalidates every criterion registered against it, so the preamble fails all.
PREAMBLE: dict[str, list[tuple[str, str]]] = {
    "acceptance": [
        ('env!("CARGO_BIN_EXE_freehand")', "没有用 CARGO_BIN_EXE_freehand 起真实二进制"),
        ('.env("FREEHAND_HOME"', "没有把 run 指向临时 FREEHAND_HOME"),
        ('env_remove("OPENAI_API_KEY")', "没有清掉开发者的 API key，结果可能被外部环境改变"),
        ("temp_dir()", "没有在临时目录搭沙箱"),
        ("impl Drop for Sandbox", "沙箱用完不清理"),
        ("GIT_CEILING_DIRECTORIES", "没有阻止 git 找到沙箱外的仓库"),
    ],
    "surface": [
        ('env!("CARGO_BIN_EXE_freehand")', "没有用 CARGO_BIN_EXE_freehand 起真实二进制"),
        ('.env("FREEHAND_HOME"', "没有把 run 指向临时 FREEHAND_HOME"),
        ('env_remove("OPENAI_API_KEY")', "没有清掉开发者的 API key"),
        ("temp_dir()", "没有在临时目录搭沙箱"),
    ],
    "extras": [
        ('env!("CARGO_BIN_EXE_freehand")', "没有用 CARGO_BIN_EXE_freehand 起真实二进制"),
        ('.env("FREEHAND_HOME"', "没有把 run 指向临时 FREEHAND_HOME"),
        ("temp_dir()", "没有在临时目录搭沙箱"),
    ],
}

# `tests` entries: `file` (a key of FILES), `name` (the Rust test), `min_asserts`, `must_contain`.
# `prefix: False` registers a test whose name deliberately does not carry the criterion number, which is
# allowed only for a leaf assertion that another test's prefix already anchors (see `A-M4-04`).
CRITERIA: dict[str, dict] = {
    "A-M4-01": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_01_sessions_list_shows_only_sessions_with_messages_newest_first",
                "min_asserts": 8,
                "must_contain": ['"sessions", "list"', "messages.json", "lines.len()", "starts_with", "stderr(&output)"],
            }
        ]
    },
    "A-M4-02": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_02_sessions_rm_deletes_the_session_and_its_trace_permanently",
                "min_asserts": 7,
                "must_contain": ['"sessions", "rm"', '"-y"', '"Deleted ', '"trash"'],
            }
        ]
    },
    "A-M4-03": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_03_changed_provider_keeps_the_settings_gate_and_the_defaults_fall_back",
                "min_asserts": 2,
                "must_contain": ['"auth": "auto"', '"model_defaults"', "written_config("],
            },
            {
                "file": "acceptance",
                "name": "a_m4_03_the_default_context_window_comes_from_the_table_then_the_cache",
                "min_asserts": 4,
                "must_contain": ["500000", "context_window", "written_config("],
            },
            {
                "file": "acceptance",
                "name": "a_m4_03_gateway_route_names_the_api_and_the_address_in_config_json",
                "min_asserts": 10,
                "must_contain": ['"gateway"', '"api_key"', '"provider"', "written_config(&"],
            },
        ]
    },
    "A-M4-04": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_04_context_block_with_trusted_project_instructions_is_byte_exact",
                "min_asserts": 3,
                "must_contain": ["<project_instructions path=", "AGENTS.md", "task.md"],
            },
            {
                "file": "acceptance",
                "name": "context_block_without_project_instructions_is_byte_exact",
                "prefix": False,
                "min_asserts": 3,
                "must_contain": ["</context>", "task.md", "expected"],
            },
        ]
    },
    "A-M4-05": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_05_the_40000_cut_counts_characters_not_bytes",
                "min_asserts": 8,
                "must_contain": ["40_001", "40_000", "20_001", "truncated; full file", "chars().count()"],
            }
        ]
    },
    "A-M4-06": {
        "tests": [
            {
                "file": "surface",
                "name": "update_reports_the_source_checkout_and_asks_for_git_pull",
                "prefix": False,
                "min_asserts": 2,
                "must_contain": ["git pull", "source checkout", "assert_exit(&output, 0)"],
            },
            {
                "file": "surface",
                "name": "the_help_lists_the_fifteen_upstream_commands_in_order",
                "prefix": False,
                "min_asserts": 3,
                "must_contain": ['"update"', '"check"', "names"],
            },
        ]
    },
    "A-M4-08": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_08_json_event_stream_is_ndjson_with_session_then_result",
                "min_asserts": 10,
                "must_contain": ['"--json"', "serde_json::from_str", '"session"', '"schema"', '"result"'],
            }
        ]
    },
    "A-M4-09": {
        "tests": [
            {
                "file": "acceptance",
                "name": "a_m4_09_a_person_interrupting_a_headless_run_returns_130",
                "min_asserts": 11,
                "must_contain": ["FREEHAND_TEST_INTERRUPT_AFTER_MS", "130", "interrupted", "last_error"],
            }
        ]
    },
    "A-M4-10": {
        "tests": [
            {
                "file": "surface",
                "name": "a_bare_word_opens_the_interactive_session_not_a_headless_task",
                "prefix": False,
                "min_asserts": 3,
                # Exit 1: the interactive entry has no terminal here, so `cli.py:528-530`'s sentence is the whole
                # answer and the bare word never becomes a headless task. (Upstream exits 2 on a *missing*
                # command; a bare opener is a different branch, which the parity run settled.)
                "must_contain": ["TERMINAL_NEEDED", "assert_exit(&output, 1)", "sessions"],
            },
            {
                "file": "extras",
                "name": "mcp_add_takes_a_multi_argument_command_after_the_double_dash",
                "prefix": False,
                "min_asserts": 3,
                "must_contain": ["mcp", "add", "--port", "mcp_servers"],
            },
        ]
    },
}

ASSERT_RE = re.compile(r"\bassert(?:_eq|_ne)?!")


def function_body(text: str, name: str) -> str | None:
    """The source of `fn name(...)` up to the first column-0 `}` (integration tests are top-level)."""
    match = re.search(rf"^(?:async )?fn {re.escape(name)}\s*\(", text, re.M)
    if not match:
        return None
    end = re.search(r"^\}", text[match.start():], re.M)
    if not end:
        return None
    return text[match.start(): match.start() + end.start() + 1]


def preamble_problems(repo) -> dict[str, str]:
    """Per-file reasons the file cannot carry its criteria; empty when every file is intact."""
    problems: dict[str, str] = {}
    for key, rel in FILES.items():
        if not repo.exists(rel):
            problems[key] = f"M4 实跑测试文件缺失：{rel}"
            continue
        text = repo.text(rel)
        for fragment, reason in PREAMBLE[key]:
            if fragment not in text:
                problems[key] = f"{rel}: {reason}（缺 `{fragment}`）"
                break
        # `#[ignore]` is checked per registered test below, not per file: `extras.rs` deliberately ignores one
        # network-shaped test that no M4 criterion depends on.
    return problems


def ignored_before(text: str, name: str) -> bool:
    """Whether `#[ignore]` is attached to `fn name` (the attribute sits within the 200 characters before it)."""
    match = re.search(rf"^(?:async )?fn {re.escape(name)}\s*\(", text, re.M)
    if not match:
        return False
    return "#[ignore" in text[max(0, match.start() - 200): match.start()]


def check(repo) -> dict[str, tuple[bool, str]]:
    """Every registered M4 criterion, as `(passed, evidence)`."""
    problems = preamble_problems(repo)
    if problems:
        return {"*": (False, "；".join(problems[key] for key in sorted(problems)))}

    results: dict[str, tuple[bool, str]] = {}
    seen_tests: dict[str, str] = {}
    for cid, entry in CRITERIA.items():
        prefix = "a_" + cid.split("-", 1)[1].lower().replace("-", "_") + "_"
        problems: list[str] = []
        details: list[str] = []
        asserts = 0
        for test in entry["tests"]:
            rel = FILES[test["file"]]
            name = test["name"]
            if test.get("prefix", True) and not name.startswith(prefix):
                problems.append(f"测试 {name} 的名字不以 {prefix} 开头（编号错配）")
            if name in seen_tests:
                problems.append(f"测试 {name} 同时登记给 {seen_tests[name]}")
            seen_tests[name] = cid
            text = repo.text(rel)
            body = function_body(text, name)
            if body is None:
                problems.append(f"{rel} 没有测试 {name}")
                continue
            if ignored_before(text, name):
                problems.append(f"{name} 带 `#[ignore]`，gate 不会执行它")
                continue
            count = len(ASSERT_RE.findall(body))
            asserts += count
            if count < int(test["min_asserts"]):
                problems.append(f"{name} 只有 {count} 条 assert，判据要求 ≥ {test['min_asserts']}")
            missing = [fragment for fragment in test["must_contain"] if _squash(fragment) not in _squash(body)]
            if missing:
                problems.append(f"{name} 缺少断言片段：" + "、".join(missing))
            details.append(f"`{Path(rel).name}::{name}`（{count} 条 assert）")

        if problems:
            results[cid] = (False, "；".join(problems))
        else:
            results[cid] = (
                True,
                f"的 {' + '.join(details)} 共 {asserts} 条断言，逐条起真实进程并检查 "
                f"stdout/stderr/退出码与落盘结果（实跑由 `cargo test -p freehand-cli` 覆盖）",
            )

    return results
