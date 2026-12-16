#!/usr/bin/env python3
"""M2 criteria as mechanically checkable facts about the replay bench.

`docs/11-acceptance.md` §5.3 lists twelve provider criteria (`A-M2-01` … `A-M2-12`)
whose evidence lives in `crates/freehand-providers/tests/replay.rs`: a fixture-driven
record/replay bench. `crates/freehand-providers/tests/replay/manifest.json` maps each
criterion to

* the integration test that discharges it (name carries the criterion id),
* the fixtures that test reads,
* the minimum number of `assert*!` macros its body must contain, and
* the exact assertion fragments that must appear in it.

This module checks that mapping against the tree, and that every listed fixture is
present and parseable. It is deliberately static (no cargo, no network, no clock):
the actual test run is part of the gate command
(`cargo test --workspace --exclude freehand-desktop`), while this check makes sure the
criterion cannot be claimed without its assertions and fixtures still being there.

A criterion that has no entry in the manifest, or whose entry is missing a test,
an assertion fragment or a fixture, is an `auto-fail` — that is a real regression in
the evidence, not a wording problem.
"""

from __future__ import annotations

import json
import os
import re

def _squash(text: str) -> str:
    """Whitespace-insensitive comparison: `cargo fmt` may re-wrap an assertion without changing it."""
    return " ".join(text.split())

MANIFEST = "crates/freehand-providers/tests/replay/manifest.json"
REPLAY = "crates/freehand-providers/tests/replay.rs"
FIXTURE_DIR = "crates/freehand-providers/tests/replay"
BUILDER = "crates/freehand-providers/tests/replay/build_fixtures.py"

ASSERT_RE = re.compile(r"\bassert(?:_eq|_ne)?!")


def function_body(text: str, name: str) -> str | None:
    """The source of `fn name(...)` up to the first column-0 `}`.

    Integration tests are top-level functions, so a closing brace in the first column
    ends the function; nested blocks are indented and cannot be mistaken for it.
    """
    match = re.search(rf"^(?:async )?fn {re.escape(name)}\s*\(", text, re.M)
    if not match:
        return None
    end = re.search(r"^\}", text[match.start():], re.M)
    if not end:
        return None
    return text[match.start(): match.start() + end.start() + 1]


def fixture_path(rel: str) -> str:
    joined = os.path.normpath(os.path.join(FIXTURE_DIR, rel))
    return joined.replace("\\", "/")


def _load_manifest(repo) -> dict:
    return json.loads(repo.text(MANIFEST))


def _fixture_ok(repo, rel: str) -> str | None:
    """`None` when the fixture is present and parseable, else the reason it is not."""
    path = fixture_path(rel)
    if not repo.exists(path):
        return f"夹具缺失：{path}"
    text = repo.text(path)
    if path.endswith(".json"):
        try:
            json.loads(text)
        except json.JSONDecodeError as error:
            return f"夹具不是合法 JSON：{path}（{error}）"
        return None
    if path.endswith(".jsonl"):
        lines = [line for line in text.splitlines() if line.strip()]
        if not lines:
            return f"夹具为空：{path}"
        for number, line in enumerate(lines, 1):
            try:
                json.loads(line)
            except json.JSONDecodeError as error:
                return f"夹具第 {number} 行不是合法 JSON：{path}（{error}）"
        return None
    return None


def _preamble(repo) -> str | None:
    """Facts the whole bench depends on; `None` when they all hold."""
    for rel in (MANIFEST, REPLAY, BUILDER):
        if not repo.exists(rel):
            return f"回放台文件缺失：{rel}"
    try:
        manifest = _load_manifest(repo)
    except json.JSONDecodeError as error:
        return f"manifest 不是合法 JSON：{error}"
    if manifest.get("replay_test") != REPLAY:
        return "manifest.replay_test 与实际的 replay.rs 路径不一致"
    replay = repo.text(REPLAY)
    if not replay.lstrip().startswith("//!"):
        return "replay.rs 缺少说明重放机制的模块文档（`//!`）"
    if "#[path = \"fake_server.rs\"]" not in replay or "mod fake_server;" not in replay:
        return "replay.rs 没有复用 tests/fake_server.rs 的本地假服务器"
    # Every recorded SSE scene must say where its expectation came from.
    try:
        streams = json.loads(repo.text(f"{FIXTURE_DIR}/streams.json"))
    except json.JSONDecodeError as error:
        return f"streams.json 不是合法 JSON：{error}"
    for name, scene in streams.get("scenes", {}).items():
        if not scene.get("source"):
            return f"streams.json 的场景 {name} 没有 `source`（期望值来源不可追溯）"
    return None


def check(repo) -> dict[str, tuple[bool, str]]:
    """Every M2 criterion in the manifest, as `(passed, evidence)`."""
    preamble = _preamble(repo)
    if preamble is not None:
        return {"*": (False, preamble)}

    manifest = _load_manifest(repo)
    entries = manifest.get("criteria", {})
    replay = repo.text(REPLAY)
    results: dict[str, tuple[bool, str]] = {}
    seen_tests: dict[str, str] = {}

    for cid, entry in entries.items():
        tests = entry.get("tests") or []
        if not tests:
            results[cid] = (False, f"{cid} 在 manifest 中没有测试")
            continue
        expected_prefix = "a_" + cid.split("-", 1)[1].lower().replace("-", "_") + "_"
        problems: list[str] = []
        details: list[str] = []
        asserts = 0
        for name in tests:
            if not name.startswith(expected_prefix):
                problems.append(f"测试 {name} 的名字不以 {expected_prefix} 开头（编号错配）")
            if name in seen_tests:
                problems.append(f"测试 {name} 同时登记给 {seen_tests[name]}")
            seen_tests[name] = cid
            body = function_body(replay, name)
            if body is None:
                problems.append(f"replay.rs 没有测试 {name}")
                continue
            count = len(ASSERT_RE.findall(body))
            asserts += count
            if count < int(entry.get("min_asserts", 1)):
                problems.append(f"{name} 只有 {count} 条 assert，判据要求 ≥ {entry['min_asserts']}")
            missing = [fragment for fragment in entry.get("must_contain", []) if _squash(fragment) not in _squash(body)]
            if missing:
                problems.append(f"{name} 缺少断言片段：" + "、".join(missing))
            details.append(f"`{name}`（{count} 条 assert）")

        fixture_reasons = [reason for rel in entry.get("fixtures", []) if (reason := _fixture_ok(repo, rel))]
        problems.extend(fixture_reasons)

        if problems:
            results[cid] = (False, "；".join(problems))
        else:
            fixtures = "、".join(entry.get("fixtures", []))
            results[cid] = (
                True,
                f"replay.rs 的 {' + '.join(details)} 共 {asserts} 条断言；夹具 {fixtures}；"
                f"请求体与 SSE 响应均按夹具回放（实跑由 `cargo test --test replay` 覆盖）",
            )

    return results
