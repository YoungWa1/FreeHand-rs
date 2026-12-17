"""Draft the behaviour contract (L1-L3) from the tests that already exist.

The review's §10.3(a): instead of writing a contract from scratch, mine the existing assertions and sort them by the
equivalence layer they actually pin down:

* L1 — what the person observes: CLI text, exit codes, rendered TUI lines;
* L2 — the interface contract: HTTP status codes, JSON fields, event names, on-disk field sets;
* L3 — internal decisions that are externally visible: retry counts/waits, compaction, recovery branch order;
* L4 — byte form: JSON key order, indentation, float spelling, ANSI bytes, golden files.

The classification is heuristic by design: it produces a *draft* (`contract.draft.md`) whose rows name the source
test, so a human confirms each line instead of reading 4,700 assertions. It does not decide anything by itself and is
not wired into CI.

Run: python tools/contract_extract.py [--write]
"""

from __future__ import annotations

import argparse
import sys
import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"
OUTPUT = ROOT / "docs" / "contract.draft.md"

TEST_ATTR = re.compile(r"#\[(?:tokio::)?test\]")
FN_START = re.compile(r"^\s*(?:pub )?(?:async )?fn\s+(\w+)")

L4_MARKERS = [
    "as_bytes()",
    "String::from_utf8",
    "include_bytes!",
    "include_str!",
    "golden",
    "record.json",
    "byte for byte",
    "逐字节",
]
L2_MARKERS = [
    "StatusCode::",
    "assert_eq!(body[",
    'body[',
    '.get("',
    '"events"',
    '"code"',
    '"detail"',
    '"error"',
    "json_of(",
    "session.json",
    "transcript.json",
]
L3_MARKERS = [
    "retry",
    "attempt",
    "wait_s",
    "backoff",
    "compact",
    "recovery",
    "overflow",
    "turn",
    "steer",
]
L1_MARKERS = [
    "stdout",
    "stderr",
    "exit_code",
    "exit code",
    "renderer.lines()",
    "help",
    "usage",
]


def test_functions(text: str):
    """Yield (name, body) for every test function, by slicing from its attribute to the next one."""
    positions = [match.start() for match in TEST_ATTR.finditer(text)]
    for index, start in enumerate(positions):
        end = positions[index + 1] if index + 1 < len(positions) else len(text)
        body = text[start:end]
        name = FN_START.search(body[body.find("fn "):] if "fn " in body else "")
        if name is None:
            continue
        yield name.group(1), body


def layer_of(body: str) -> str:
    if any(marker in body for marker in L4_MARKERS):
        return "L4"
    if any(marker in body for marker in L3_MARKERS):
        return "L3"
    if any(marker in body for marker in L2_MARKERS):
        return "L2"
    if any(marker in body for marker in L1_MARKERS):
        return "L1"
    return "L?"


def collect():
    rows = []
    for path in sorted(CRATES.rglob("*.rs")):
        if "src" not in path.parts and "tests" not in path.parts:
            continue
        text = path.read_text(encoding="utf-8", errors="ignore")
        if "#[" not in text:
            continue
        for name, body in test_functions(text):
            rows.append(
                {
                    "crate": path.parts[path.parts.index("crates") + 1],
                    "file": path.name,
                    "test": name,
                    "layer": layer_of(body),
                    "asserts": len(re.findall(r"assert(?:_eq|_ne)?!", body)),
                }
            )
    return rows


def render(rows) -> str:
    counts = Counter(row["layer"] for row in rows)
    per_layer = {layer: sorted((r for r in rows if r["layer"] == layer), key=lambda r: -r["asserts"]) for layer in counts}
    lines = [
        "# 行为契约（草案）",
        "",
        "> 由 `tools/contract_extract.py` 从现有测试自动归纳，**未经人工确认**。每行指向一条已有断言；",
        "> 确认后应搬到 `docs/contract.md` 并在 CI 里跑语义比较。L4 = 字节级，可按 B 方案放开。",
        "",
        "## 分层统计",
        "",
        "| 层 | 含义 | 测试数 | 断言数 |",
        "|---|---|---|---|",
    ]
    meaning = {
        "L1": "用户可观察（文案、退出码、渲染行）",
        "L2": "接口契约（状态码、JSON 字段、事件名、磁盘字段）",
        "L3": "内部决策（重试、压缩、恢复顺序）",
        "L4": "字节形式（键序、缩进、浮点、golden）",
        "L?": "未能归类，需人工",
    }
    for layer in ["L1", "L2", "L3", "L4", "L?"]:
        if layer not in counts:
            continue
        lines.append(
            f"| {layer} | {meaning[layer]} | {counts[layer]} | {sum(r['asserts'] for r in per_layer[layer])} |"
        )
    lines.append("")
    for layer in ["L1", "L2", "L3", "L4", "L?"]:
        if layer not in per_layer:
            continue
        lines += [f"## {layer}", "", "| crate | 文件 | 测试 | 断言数 |", "|---|---|---|---|"]
        for row in per_layer[layer]:
            lines.append(f"| {row['crate']} | {row['file']} | `{row['test']}` | {row['asserts']} |")
        lines.append("")
    lines += [
        "## 人工确认清单",
        "",
        "- L4 行：逐条判断是否真的只是字节形式；磁盘格式互操作的那几条要升级成 L2。",
        "- L? 行：分类器没认出，需要人读一遍。",
        "- 每个 L1/L2/L3 行：补一句「不变的部分是什么」，这才构成契约条目。",
    ]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true", help="write docs/contract.draft.md")
    args = parser.parse_args()
    rows = collect()
    if not rows:
        print("no Rust sources found under crates/ (run from the repository root)", file=sys.stderr)
        return 1
    text = render(rows)
    counts = Counter(row["layer"] for row in rows)
    print(f"tests={len(rows)} lines={len(text.splitlines())} layers={dict(counts)}")
    if args.write:
        OUTPUT.write_text(text, encoding="utf-8")
        print("written", OUTPUT)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
