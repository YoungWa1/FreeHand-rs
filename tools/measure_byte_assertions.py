"""How much of the test suite really pins bytes (L4), as opposed to disk-format contracts (L2)?

The review's §10.5 step 3 says "codemod the byte assertions into semantic comparisons". Before rewriting anything,
this measures what those assertions actually are:

* **L4-incidental** — a JSON literal compared as *text* (`assert_eq!(text, r#"{"a": 1}"#)`), where only the
  serializer's spacing/key order makes the comparison pass;
* **L2-format** — a whole file compared byte for byte (transcript.json, journal.jsonl, session.json), which is a
  contract with anything else that reads those files, not an accident of formatting;
* **semantic already** — parsed values compared (`json!` on both sides, or `serde_json::from_str` first).

Run: python tools/measure_byte_assertions.py [--write docs/byte-assertions.md]
"""

from __future__ import annotations

import argparse
import sys
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"

ASSERT = re.compile(r"assert(?:_eq|_ne)?!\((.{0,400}?)\)\s*;", re.S)
JSON_LITERAL = re.compile(r'r?#+"\s*\{')

FILE_COMPARE = re.compile(
    r"read_to_string|read\(&|\.as_bytes\(\)|String::from_utf8|include_bytes!|include_str!"
)


def classify(call: str, context: str) -> str:
    """L4 / L2 / semantic, from the assertion text and a little surrounding context."""
    has_json_literal = bool(JSON_LITERAL.search(call))
    compares_file = bool(FILE_COMPARE.search(call))
    if has_json_literal and not compares_file:
        return "L4"
    if compares_file or "fixture" in context.lower():
        return "L2"
    if "json!" in call or "serde_json::from_str" in call:
        return "semantic"
    return "other"


def collect():
    rows = []
    for path in sorted(CRATES.rglob("*.rs")):
        if "tests" not in path.parts and "src" not in path.parts:
            continue
        text = path.read_text(encoding="utf-8", errors="ignore")
        for match in ASSERT.finditer(text):
            call = match.group(1)
            start = max(0, match.start() - 400)
            context = text[start : match.start()]
            rows.append(
                {
                    "crate": path.parts[path.parts.index("crates") + 1],
                    "file": path.name,
                    "line": text.count("\n", 0, match.start()) + 1,
                    "kind": classify(call, context),
                    "text": " ".join(call.split())[:120],
                }
            )
    return rows


def render(rows) -> str:
    counts = {}
    for row in rows:
        counts[row["kind"]] = counts.get(row["kind"], 0) + 1
    lines = [
        "# 字节断言的分布（codemod 前的测量）",
        "",
        "> 由 `tools/measure_byte_assertions.py` 生成。**L4** 是可以安全改成语义比较的部分；**L2** 是磁盘/接口",
        "> 格式契约，改它等于改产品行为，应留给 B 方案第 4 步（放开 L4）单独决定。",
        "",
        "| 类别 | 含义 | 条数 |",
        "|---|---|---|",
        f"| L4 | JSON 字面量按文本比较（只由缩进/键序决定成败） | {counts.get('L4', 0)} |",
        f"| L2 | 整文件字节比较（transcript/journal/session/夹具） | {counts.get('L2', 0)} |",
        f"| semantic | 已经解析后比较 | {counts.get('semantic', 0)} |",
        f"| other | 其它断言 | {counts.get('other', 0)} |",
        "",
    ]
    for kind, title in (("L4", "L4：可改语义比较"), ("L2", "L2：格式契约，先不动")):
        selected = [row for row in rows if row["kind"] == kind]
        lines += [f"## {title}（{len(selected)} 条）", ""]
        by_file = {}
        for row in selected:
            by_file.setdefault((row["crate"], row["file"]), []).append(row)
        for (crate, file), items in sorted(by_file.items(), key=lambda pair: -len(pair[1])):
            lines.append(f"- `{crate}/{file}`：{len(items)} 条（例：L{items[0]['line']} `{items[0]['text'][:80]}`）")
        lines.append("")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    rows = collect()
    if not rows:
        print("no assertion rows found under crates/ (run from the repository root)", file=sys.stderr)
        return 1
    text = render(rows)
    counts = {}
    for row in rows:
        counts[row["kind"]] = counts.get(row["kind"], 0) + 1
    print("assertions:", len(rows), counts)
    if args.write:
        (ROOT / "docs" / "byte-assertions.md").write_text(text, encoding="utf-8")
        print("written docs/byte-assertions.md")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
