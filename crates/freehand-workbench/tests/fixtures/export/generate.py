#!/usr/bin/env python3
"""Generate the export fixtures from the upstream Python implementation.

Run with the FreeHand virtualenv and its source on the path:

    E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe generate.py

Each case becomes a directory holding the session tree (with `{{PROJECT}}` standing in for the temporary project
path) and the three expected artifacts: `expected.md`, `expected.html`, `expected-name.json`. The expected HTML's
footer clock is `{{NOW}}` so the Rust test can pin it; on Windows the one relative path the page shows uses `\\`
there, which the test maps back to `/` before comparing.
"""
from __future__ import annotations

import base64
import json
import re
import shutil
import tempfile
import time
from pathlib import Path

from freehand import export, session
from freehand import __version__

HERE = Path(__file__).resolve().parent
NOW_TOKEN = "{{NOW}}"
PROJECT_TOKEN = "{{PROJECT}}"

# 1x1 PNG, a tiny GIF and a WebP header: real signatures, so `image_mime` accepts them.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)
GIF = base64.b64decode("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7")
WEBP = b"RIFF\x00\x00\x00\x00WEBPVP8 " + b"\x00" * 16
NOT_AN_IMAGE = b"<html>not an image</html>"


def slash(path: Path) -> str:
    """A path as `/`-joined text, so a JSON string (or a Unix path) can hold it without escaping."""
    return str(path).replace("\\", "/")


def write(path: Path, data: bytes | str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        path.write_text(data, encoding="utf-8", newline="\n")
    else:
        path.write_bytes(data)


def journal_lines(events: list[dict]) -> str:
    return "".join(json.dumps(event, ensure_ascii=False) + "\n" for event in events)


def session_json(root: Path, **fields) -> None:
    body = {"id": "20250304-050607-abc123", "cwd": str(root.parent),
            "created": "2025-03-04T05:06:07+0800", "interactive": True}
    body.update(fields)
    write(root / "session.json", json.dumps(body, ensure_ascii=False, indent=1) + "\n")


def meta(root: Path, **fields) -> None:
    write(root / ".state" / "meta.json", json.dumps(fields, ensure_ascii=False, indent=1) + "\n")


def config(root: Path, **fields) -> None:
    write(root / "config.json", json.dumps(fields, ensure_ascii=False, indent=1) + "\n")


def bash_result(root: Path, name: str, lines: list[str], first: str | None = None) -> str:
    """A saved bash output file: the command's line first, then the body (`export.py:166`)."""
    body = (first if first is not None else "$ ls") + "\n" + "".join(line + "\n" for line in lines)
    write(root / "log" / name, body)
    return slash(root / "log" / name)


def build_basic(root: Path) -> None:
    session_json(root, title="重构导出的中文示例 · v2")
    config(root, provider="anthropic", model="claude-x", reasoning_effort="high")
    meta(root, turn=2, model_calls=4, tool_calls=2, input_tokens=12345, cached_tokens=2345,
         output_tokens=678, cost_usd=0.0123, cost_known=True, transcript_edits=1, auth="chatgpt")
    write(root / "images" / "0001.png", PNG)
    output = bash_result(root, "bash-1.txt", ["total 8", "drwxr-xr-x  src"], first="$ ls -la")
    assistant = (
        "## 报告标题\n"
        "\n"
        "第一段包含 `inline code`、**粗体**、*斜体*、~~删除线~~ 和链接 [文档](https://example.test/a?b=1&c=2)。\n"
        "\n"
        "- 第一项\n"
        "- 第二项\n"
        "\n"
        "1. 一步\n"
        "2. 二步\n"
        "\n"
        "| 名称 | 数值 |\n"
        "|------|------|\n"
        "| 甲   | 1    |\n"
        "\n"
        "```rust\n"
        "fn main() { println!(\"你好\"); }\n"
        "```\n"
    )
    write(root / "log" / "journal.jsonl", journal_lines([
        {"ts": 1.0, "turn": 1, "kind": "user", "text": "<context>项目上下文</context>请把这个脚本重构成模块。",
         "queued": False, "images": 1},
        {"ts": 2.0, "turn": 1, "kind": "assistant", "text": assistant},
        {"ts": 3.0, "turn": 1, "kind": "tool_call", "tool": "bash", "args": json.dumps({"command": "ls -la"})},
        {"ts": 4.0, "turn": 1, "kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 1.5,
         "killed": False, "output": output},
        {"ts": 5.0, "turn": 1, "kind": "assistant", "text": "继续。"},
        {"ts": 6.0, "turn": 2, "kind": "tool_call", "tool": "apply_patch",
         "args": json.dumps({"patch": "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-old line\n+new line\n*** End Patch"})},
        {"ts": 7.0, "turn": 2, "kind": "tool_result", "tool": "apply_patch", "ok": True,
         "files": [slash(root.parent / "src" / "main.rs")]},
        {"ts": 8.0, "turn": 2, "kind": "tool_call", "tool": "finish",
         "args": json.dumps({"summary": "已完成重构。"})},
        {"ts": 9.0, "turn": 2, "kind": "model_call", "model": "claude-x", "input_tokens": 12345,
         "cached_tokens": 2345, "output_tokens": 678},
        {"ts": 10.0, "turn": 2, "kind": "turn_end", "status": "done", "summary": "ok"},
    ]))


def build_tools(root: Path) -> None:
    session_json(root, title="工具与错误", cwd=str(root.parent))
    config(root, provider="openai-responses", model="gpt-x")
    meta(root, turn=3, model_calls=7, tool_calls=5, input_tokens=1000, cached_tokens=0, output_tokens=250,
         cost_usd=0.5, cost_known=False)
    write(root / "images" / "0001.png", PNG)
    write(root / "images" / "0002.gif", GIF)
    write(root / "images" / "0003.webp", WEBP)
    long_output = bash_result(root, "bash-long.txt", [f"line {i}" for i in range(1, 1001)],
                              first="$ seq 1 1000")
    bad_output = bash_result(root, "bash-bad.txt", ["thread 'main' panicked"], first="not a command")
    patch_fail = "*** Begin Patch\n*** Update File: missing.rs\n@@\n-a\n+b\n*** End Patch"
    write(root / "log" / "journal.jsonl", journal_lines([
        {"ts": 1.0, "turn": 1, "kind": "user", "text": "跑一下测试", "queued": False, "images": 1},
        {"ts": 2.0, "turn": 1, "kind": "tool_call", "tool": "bash", "args": json.dumps({"command": "seq 1 1000"})},
        {"ts": 3.0, "turn": 1, "kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 2,
         "killed": False, "output": long_output},
        {"ts": 4.0, "turn": 1, "kind": "tool_call", "tool": "bash", "args": json.dumps({"command": "./slow.sh"})},
        {"ts": 5.0, "turn": 1, "kind": "tool_result", "tool": "bash", "exit_code": -9, "duration_s": 30,
         "killed": True, "output": ""},
        {"ts": 6.0, "turn": 1, "kind": "tool_call", "tool": "bash", "args": json.dumps({"command": "cat"})},
        {"ts": 7.0, "turn": 1, "kind": "tool_result", "tool": "bash", "exit_code": 1, "duration_s": None,
         "killed": False, "output": bad_output},
        {"ts": 8.0, "turn": 2, "kind": "tool_call", "tool": "apply_patch", "args": json.dumps({"patch": patch_fail})},
        {"ts": 9.0, "turn": 2, "kind": "tool_result", "tool": "apply_patch", "ok": False,
         "error": "No such file: missing.rs"},
        {"ts": 10.0, "turn": 2, "kind": "tool_call", "tool": "view_image",
         "args": json.dumps({"path": slash(root / "images" / "0001.png")})},
        {"ts": 11.0, "turn": 2, "kind": "tool_result", "tool": "view_image", "ok": True,
         "path": slash(root / "images" / "0001.png")},
        {"ts": 12.0, "turn": 2, "kind": "tool_call", "tool": "view_image",
         "args": json.dumps({"path": slash(root / "images" / "0003.webp")})},
        {"ts": 13.0, "turn": 2, "kind": "tool_result", "tool": "view_image", "ok": False,
         "path": slash(root / "images" / "0003.webp")},
        {"ts": 14.0, "turn": 3, "kind": "transcript_edit", "when": "between turns", "items_before": 100,
         "items_after": 5, "tokens_before": 48200, "tokens_after_est": 9600, "images_before": 2,
         "images_after": 1},
        {"ts": 15.0, "turn": 3, "kind": "transcript_edit", "when": "mid turn",
         "viewed": [{"w": 1400, "h": 954}, {"kb": 12}]},
        {"ts": 16.0, "turn": 3, "kind": "compaction", "tokens_before": 1000, "estimated_tokens_after": 200},
        {"ts": 17.0, "turn": 3, "kind": "compaction_failed", "error": "model refused"},
        {"ts": 18.0, "turn": 3, "kind": "interrupt"},
        {"ts": 19.0, "turn": 3, "kind": "refusal", "details": {"reason": "policy"}},
    ]))


def build_legacy(root: Path) -> None:
    session_json(root, cwd=str(root.parent))
    config(root, provider="openai-responses", model="gpt-old")
    meta(root, turn=2, model_calls=3, tool_calls=2, input_tokens=0, cached_tokens=0, output_tokens=12,
         cost_usd=0.0, cost_known=True)
    old_cut = 4000
    long_whole = "全文" * 2500                      # the transcript keeps the reply whole
    long_text = long_whole[:old_cut]                # the journal kept only the first 4000 characters
    write(root / "transcript.json", json.dumps({"items": [
        {"role": "user", "content": [{"type": "input_text", "text": "<context>ctx</context>旧会话的第一句话"}]},
        {"role": "assistant", "content": [{"type": "output_text", "text": long_whole}]},
    ]}, ensure_ascii=False))
    no_prefix = bash_result(root, "bash-legacy.txt", ["body line"], first="echo hello")
    write(root / "log" / "journal.jsonl", journal_lines([
        {"ts": 1.0, "turn": 1, "kind": "user", "text": "<context>ctx</context>第一条用户消息", "images": 0},
        {"ts": 2.0, "turn": 1, "kind": "assistant", "text": long_text},
        {"ts": 3.0, "turn": 1, "kind": "assistant", "text": "c" * old_cut},
        {"ts": 4.0, "turn": 1, "kind": "tool_call", "tool": "bash",
         "args": '{"command": "echo hello'},
        {"ts": 5.0, "turn": 1, "kind": "tool_result", "tool": "bash", "exit_code": 0, "duration_s": 0.25,
         "killed": False, "output": no_prefix},
        {"ts": 6.0, "turn": 1, "kind": "rewind", "users": 1},
        {"ts": 7.0, "turn": 2, "kind": "user", "text": "重新开始", "queued": True, "images": 0},
        {"ts": 8.0, "turn": 2, "kind": "tool_call", "tool": "bash", "args": json.dumps({"command": "tail -n 5"})},
    ]))


def build_empty(root: Path) -> None:
    session_json(root, cwd=str(root.parent), title="")
    write(root / "log" / "journal.jsonl", "")


def build_long_title(root: Path) -> None:
    title = "中文标题" * 25 + ' A/B:C*D?E"F<G>H|I  \t..x  '
    session_json(root, cwd=str(root.parent), title=title)
    write(root / "log" / "journal.jsonl", "")


CASES = {
    "basic": build_basic,
    "tools": build_tools,
    "legacy": build_legacy,
    "empty": build_empty,
    "long-title": build_long_title,
}


def normalize(text: str, tmp: Path, root: Path) -> str:
    for value in (root.parent, root, tmp):
        for variant in path_variants(value):
            text = text.replace(variant, PROJECT_TOKEN)
    # The footer clock is the only part of the page that is not a function of the files.
    text = re.sub(r"on \d{4}-\d{2}-\d{2} \d{2}:\d{2}", f"on {NOW_TOKEN}", text)
    # `server.py` is not needed to recompute this; the page's only absolute path is the viewed image, which renders
    # relative to the session's cwd. Normalize the Windows spelling so the fixture compares on either platform.
    text = text.replace("session\\images", "session/images")
    return text


def path_variants(value: Path) -> list[str]:
    """Every spelling a path takes in the tree: plain, inside a JSON string, and `/`-joined as the fixture writes it."""
    plain = str(value)
    return [plain, plain.replace("\\", "\\\\"), plain.replace("\\", "/")]


def clean_tree(root: Path, tmp: Path) -> None:
    """Rewrite the temporary paths in the session files to the token the test substitutes."""
    variants: list[str] = []
    for value in (root.parent, root, tmp):
        variants.extend(path_variants(value))
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        raw = path.read_bytes()
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            continue
        replaced = text
        for variant in variants:
            replaced = replaced.replace(variant, PROJECT_TOKEN)
        if replaced != text:
            path.write_text(replaced, encoding="utf-8", newline="\n")


def filename_case(root: Path) -> dict:
    """`server.py:898-904`, recomputed here so the expected names come from the same rules the handler uses."""
    title = re.sub(r"[\s.]+", "-", re.sub(r'[\\/:*?"<>|\x00-\x1f]+', "", session.info(root).get("title") or "")
                   ).strip("-_")[:80]
    plain = re.sub(r"[^A-Za-z0-9_-]+", "", title).strip("-_") or root.name
    out = {}
    for ext in ("md", "html"):
        wide = re.sub(r"[^A-Za-z0-9_.~-]", lambda m: "".join(f"%{b:02X}" for b in m.group(0).encode()), 
                      f"freehand-{title or root.name}.{ext}")
        out[ext] = {
            "filename": f"freehand-{title or root.name}.{ext}",
            "ascii": f"freehand-{plain}.{ext}",
            "disposition": f'attachment; filename="freehand-{plain}.{ext}"; filename*=UTF-8\'\'{wide}',
        }
    return out


NAME_CASES = [
    ("session", "重构导出的中文示例 · v2"),
    ("session", 'a\\b/c:d*e?f"g<h>i|j\x01k'),
    ("session", "  a   b...c  "),
    ("session", "中文只此一个"),
    ("session", "x" * 80),
    ("session", "x" * 81),
    ("session", "a" * 79 + "-" + "b"),
    ("session", ""),
    ("session", "全角\u3000空白\u00a0与点."),
    ("abc123", ""),
]


def write_name_cases(target: Path) -> None:
    """The file-name rules exercised on their own, so the Rust side does not hand-write any expectation."""
    rows = []
    with tempfile.TemporaryDirectory(prefix="fh-names-") as tmp:
        tmp_path = Path(tmp)
        for index, (dir_name, title) in enumerate(NAME_CASES):
            root = tmp_path / f"c{index}" / dir_name
            root.mkdir(parents=True)
            session_json(root, cwd=str(root.parent), title=title)
            rows.append({"dir": dir_name, "title": title, **filename_case(root)})
    (target / "expected-names.json").write_text(
        json.dumps({"version": __version__, "cases": rows}, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")


MARKDOWN_CASES = [
    "",
    "hello *world* `x`",
    "hello *world* `x`\n\nsecond <b>x</b> & \"q\"",
    "```py\nprint(1)\n```\n\nafter",
    "~~~\nraw <x>\n~~~",
    "# H1\n## H2\n### H3",
    "- a\n- b\n\n1. one\n2. two",
    "- a\n  - b\n    - c",
    "| a | b |\n|---|---|\n| 1 | 2 |",
    "| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |",
    "> quoted\n> two",
    "> a\n>\n> b",
    "---",
    "line1  \nline2\nline3",
    "line1\\\nline2",
    "~~gone~~ and **bold** and _em_",
    "[t](https://x.test/a?b=1&c=2)",
    "[t](u \"title\")",
    "![alt](x.png)",
    '![a&b](u "t")',
    "`<&>`",
    "``a`b``",
    "<https://x.test>",
    "<div>x</div>",
    "a_b_c",
    "    code <x>\n    line2",
    "Title\n=====\n\nSub\n---",
    "- a\n\n- b",
    "- a\n  continued\n- b",
    "1. a\n   - b\n2. c",
    "1. a\n\n2. b",
    "- a\n\n  more text\n- b",
    "a | b\n--- | ---\n1 | 2",
    "\\*not em\\* and \\`x\\`",
    "&amp; &copy; &#65;",
    "## x ##",
    "***",
    "text with 中文 and emoji",
    "```rust,ignore\nx\n```",
    "`code with \"quotes\" and <tags>`",
    "a  \nb",
    "- item\n\n  ```js\n  x\n  ```",
]

ARGS_CASES = [
    ("", {}),
    ("{\"command\": \"ls\"}", {}),
    ("[]", {}),
    ("\"123\"", {}),
    ("{\"command\": \"echo hello", {}),
    ("{\"command\": \"echo hel\\", {}),
    ("{\"x\": 1", {"{\"x\": 1": {"x": 1, "y": 2}}),
    ("{\"cmd\": \"a\\\"b", {}),
    ("{\"note\": \"中文截断", {}),
    (r'{"a": "b", "c": 3}', {}),
]

TIMELINE_CASES = [
    ("basic pair", [
        {"kind": "user", "text": "hi", "images": 0},
        {"kind": "tool_call", "tool": "bash", "args": "{\"command\": \"ls\"}"},
        {"kind": "tool_result", "tool": "bash", "exit_code": 0},
    ]),
    ("rewind none kept", [
        {"kind": "user", "text": "one"},
        {"kind": "assistant", "text": "reply"},
        {"kind": "user", "text": "two"},
        {"kind": "rewind", "users": 0},
    ]),
    ("rewind keeps the first", [
        {"kind": "user", "text": "one"},
        {"kind": "assistant", "text": "reply"},
        {"kind": "user", "text": "two"},
        {"kind": "rewind", "users": 1},
    ]),
    ("rewind past the end", [
        {"kind": "user", "text": "one"},
        {"kind": "rewind", "users": 9},
    ]),
    ("dangling call", [
        {"kind": "user", "text": "go"},
        {"kind": "tool_call", "tool": "bash", "args": "{\"command\": \"sleep\"}"},
    ]),
    ("dangling call then interrupt", [
        {"kind": "user", "text": "go"},
        {"kind": "tool_call", "tool": "bash", "args": "{\"command\": \"sleep\"}"},
        {"kind": "interrupt"},
    ]),
    ("dangling call then user", [
        {"kind": "user", "text": "go"},
        {"kind": "tool_call", "tool": "bash", "args": "{\"command\": \"sleep\"}"},
        {"kind": "user", "text": "again"},
    ]),
    ("mismatched result", [
        {"kind": "tool_call", "tool": "bash", "args": "{\"command\": \"ls\"}"},
        {"kind": "tool_result", "tool": "apply_patch", "ok": True},
        {"kind": "assistant", "text": "done"},
    ]),
    ("finish", [
        {"kind": "tool_call", "tool": "finish", "args": "{\"summary\": \"all good\"}"},
    ]),
    ("shared and edit", [
        {"kind": "user", "text": "ctx", "context_only": True},
        {"kind": "transcript_edit", "viewed": [{"w": 1, "h": 2}]},
        {"kind": "transcript_edit", "tokens_before": 10, "tokens_after_est": 5},
        {"kind": "compaction", "tokens_before": 1, "estimated_tokens_after": 1},
        {"kind": "refusal", "details": {}},
        {"kind": "model_call", "input_tokens": 1},
        {"kind": "turn_end", "status": "done"},
        {"kind": "changes", "files": ["a"]},
        {"kind": "reasoning", "text": "think"},
    ]),
]


def write_probes(target: Path) -> None:
    """Cases the fixture documents cannot show as input/output pairs on their own."""
    markdown = [{"source": source, "html": export._md(source)} for source in MARKDOWN_CASES]
    (target / "expected-markdown.json").write_text(
        json.dumps(markdown, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    args = [{"raw": raw, "known": known, "args": export._args(raw, known)} for raw, known in ARGS_CASES]
    (target / "expected-args.json").write_text(
        json.dumps(args, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    rows = []
    with tempfile.TemporaryDirectory(prefix="fh-timeline-") as tmp:
        for index, (label, events) in enumerate(TIMELINE_CASES):
            root = Path(tmp) / f"case{index}" / "session"
            (root / "log").mkdir(parents=True)
            (root / "log" / "journal.jsonl").write_text(journal_lines(events), encoding="utf-8", newline="\n")
            kinds = [entry["kind"] for entry in export.timeline(root)]
            rows.append({"label": label, "kinds": kinds, "journal": journal_lines(events)})
    (target / "expected-timeline.json").write_text(
        json.dumps(rows, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")


def main() -> None:
    here = HERE
    for name in CASES:
        target = here / name
        if target.exists():
            shutil.rmtree(target)
    for name, build in CASES.items():
        with tempfile.TemporaryDirectory(prefix="fh-export-") as tmp:
            tmp_path = Path(tmp)
            project = tmp_path / "project"
            root = project / "session"
            root.mkdir(parents=True)
            build(root)
            md = session.export_markdown(root)
            html = export.export_html(root)
            names = filename_case(root)
            clean_tree(root, tmp_path)
            target = here / name
            shutil.copytree(root, target / "session")
            (target / "expected.md").write_text(normalize(md, tmp_path, root), encoding="utf-8", newline="\n")
            (target / "expected.html").write_text(normalize(html, tmp_path, root), encoding="utf-8", newline="\n")
            (target / "expected-name.json").write_text(
                json.dumps({"version": __version__, "names": names}, ensure_ascii=False, indent=1) + "\n",
                encoding="utf-8", newline="\n")
            print(f"{name}: md={len(md)} bytes, html={len(html)} bytes")
    write_name_cases(here)
    write_probes(here)
    print("fixtures written to", here)
    print("generated at", time.strftime("%Y-%m-%d %H:%M"))


if __name__ == "__main__":
    main()
