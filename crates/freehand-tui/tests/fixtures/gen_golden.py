#!/usr/bin/env python3
"""Generate the TUI golden files from the upstream renderer (docs/06-impl-tui.md §4.4, A-M5-06).

Run from the workspace root with the upstream checkout on the path:

    set PYTHONPATH=E:\\Agent\\FreeHand\\src
    & E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe crates\\freehand-tui\\tests\\fixtures\\gen_golden.py

Each fixture is a scripted event stream plus the plain text upstream rich prints for it. The event streams are
written to ``manifest.json``; the Rust tests replay the same streams through ``Renderer`` and compare line by line,
so the expected text is never hand-written.

The text comes out of the log the same way ``Console(record=True).export_text()`` does: rich renders each print into
the log's file, and ``ScreenLog.lines`` is what that file held. ``LogConsole`` re-renders a block in place when it
changes, so the dump is the screen as it ends up, not a transcript of every print.
"""
from __future__ import annotations

import json
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
UPSTREAM = Path(os.environ.get("FREEHAND_SRC") or (HERE.parents[3].parent / "FreeHand" / "src")).resolve()
sys.path.insert(0, str(UPSTREAM))

from rich.console import Console  # noqa: E402
from rich.text import Text  # noqa: E402

from freehand import tui, ui  # noqa: E402


def make(width: int):
    log = tui.ScreenLog()
    console = Console(file=log, width=width, force_terminal=False, color_system=None)
    logc = tui.LogConsole(console, log)
    renderer = ui.Renderer(console, live=True, draw_spinner=False)
    renderer.logc = logc
    renderer.live_blocks = True
    return log, logc, renderer, console


def dispatch(renderer, event: dict) -> None:
    kind = event["type"]
    if kind == "user":
        renderer.user(event["text"])
    elif kind == "model_call":
        renderer("model_call", {"turn": event.get("turn", 1)})
    elif kind == "stream":
        renderer("stream", {"event": event["event"], "data": event.get("data", {})})
    elif kind == "tool_start":
        renderer("tool_start", {"name": event["name"], "args": event["args"], "output": None})
    elif kind == "tool_end":
        renderer("tool_end", {"name": event["name"], "args": event["args"], "result": event["result"]})
    elif kind == "turn_end":
        status = event.get("status", "replied")
        if status in ("replied", "done"):
            renderer.close_turn(Text.assemble(("✓ ", "ok"),
                                              (f"Worked for {tui.duration(float(event.get('elapsed_s', 0)))}", "dim")))
        elif status == "context_full":
            renderer.close_turn(Text(f"The conversation no longer fits: {event.get('summary', '')}.", style="err"))
        else:
            renderer.close_turn(Text(f"{status}: {event.get('summary', '')}", style="err"))
    else:
        raise SystemExit(f"unknown event type {kind!r}")


def screen(log) -> list[str]:
    """The lines the screen shows, without the empty sentinel the next print starts on."""
    lines = list(log.lines)
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def viewport(log, height: int) -> list[str]:
    return ["".join(text for _, text in fragments) for fragments in log.view(height)]


def write_lines(name: str, lines: list[str]) -> None:
    (HERE / name).write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8", newline="\n")


PLAIN_REPLY = [
    {"type": "user", "text": "What does the repo look like?"},
    {"type": "model_call", "turn": 1},
    {"type": "stream", "event": "response.output_text.delta", "data": {"delta": "It is a small Rust workspace:\n\n"}},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "- `freehand-core` holds the pricing\n- `freehand-tui` holds the screen\n\n"}},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "`cargo test` runs the **whole** workspace, and the [docs](https://example.com/docs) say so."}},
    {"type": "stream", "event": "response.completed", "data": {}},
    {"type": "turn_end", "status": "replied", "elapsed_s": 3.2},
]

BASH_REPLY = [
    {"type": "user", "text": "List the files and run the tests."},
    {"type": "model_call", "turn": 1},
    {"type": "tool_start", "name": "bash", "args": {"command": "ls -la"}},
    {"type": "tool_end", "name": "bash", "args": {"command": "ls -la"},
     "result": "total 0\ndrwxr-xr-x  a\n-rw-r--r--  b\n[exit 0, 0.1s]"},
    {"type": "tool_start", "name": "bash", "args": {"command": "cargo test --quiet"}},
    {"type": "tool_end", "name": "bash", "args": {"command": "cargo test --quiet"},
     "result": "\n".join([
         "running 12 tests", "test a ... ok", "test b ... FAILED", "test c ... ok", "test d ... ok",
         "test e ... ok", "test f ... ok", "test g ... ok", "test h ... ok", "test i ... FAILED",
         "failures:", "  b", "  i", "", "test result: FAILED",
     ]) + "\n[exit 1, 1.2s]"},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "Everything but `test b` and `test i` passes."}},
    {"type": "stream", "event": "response.completed", "data": {}},
    {"type": "turn_end", "status": "replied", "elapsed_s": 4.0},
]

BASH_LONG = [
    {"type": "user", "text": "Run the long build."},
    {"type": "model_call", "turn": 1},
    {"type": "tool_start", "name": "bash", "args": {"command": "cargo build --verbose"}},
    {"type": "tool_end", "name": "bash", "args": {"command": "cargo build --verbose"},
     "result": "\n".join(f"compiling crate_{n:03d}" for n in range(1, 521)) + "\n[exit 1, 12.0s]"},
    {"type": "stream", "event": "response.output_text.delta", "data": {"delta": "The build failed early on."}},
    {"type": "stream", "event": "response.completed", "data": {}},
    {"type": "turn_end", "status": "replied", "elapsed_s": 12.0},
]

WIDE_REPLY = [
    {"type": "user", "text": "请解释一下这个函数的用途"},
    {"type": "model_call", "turn": 1},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "这个函数负责把配置读进来。\n\n"}},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "它遍历每一个键，中文很长的段落需要在这里被正确地折行显示，"
                       "不能按字符数硬切 🚀 emoji 也要占两格。\n\n"}},
    {"type": "stream", "event": "response.output_text.delta",
     "data": {"delta": "- 第一项：中文\n- 第二项：emoji 🚀"}},
    {"type": "stream", "event": "response.completed", "data": {}},
    {"type": "turn_end", "status": "replied", "elapsed_s": 3.0},
]

RESIZE_REPLY = []
for _turn in range(4):
    RESIZE_REPLY += [
        {"type": "user", "text": f"Question {_turn} about the repository layout"},
        {"type": "model_call", "turn": _turn + 1},
        {"type": "stream", "event": "response.output_text.delta",
         "data": {"delta": f"Answer {_turn}: a fairly long sentence that will be wrapped differently once the pane "
                           "gets narrower, which is exactly what the anchor has to survive."}},
        {"type": "stream", "event": "response.completed", "data": {}},
        {"type": "turn_end", "status": "replied", "elapsed_s": 2.0},
    ]

FIXTURES = [
    {"name": "reply_basic", "width": 100, "events": PLAIN_REPLY},
    {"name": "tool_long_output", "width": 100, "events": BASH_LONG, "expanded": True},
    {"name": "tool_collapsed", "width": 100, "events": BASH_REPLY, "expanded": False},
    {"name": "tool_expanded", "width": 100, "events": BASH_REPLY, "expanded": True},
    {"name": "empty_session", "width": 80, "events": []},
    {"name": "wide_chars", "width": 40, "events": WIDE_REPLY},
    {
        "name": "resize",
        "width": 100,
        "events": RESIZE_REPLY,
        "view_height": 12,
        "scroll_before_resize": 6,
        "resize_to": 60,
    },
]


def main() -> None:
    manifest = []
    for fixture in FIXTURES:
        log, logc, renderer, console = make(fixture["width"])
        for event in fixture["events"]:
            dispatch(renderer, event)
        if fixture.get("expanded"):
            renderer.expanded = True
            logc.reflow(console.width, force=True)
        lines = screen(log)
        write_lines(f"{fixture['name']}.txt", lines)
        entry = {
            "name": fixture["name"],
            "width": fixture["width"],
            "lines": f"{fixture['name']}.txt",
            "events": fixture["events"],
            "expanded": bool(fixture.get("expanded")),
        }
        if fixture.get("view_height"):
            height = fixture["view_height"]
            viewport(log, height)
            log.scroll(fixture["scroll_before_resize"])
            before = viewport(log, height)
            write_lines(f"{fixture['name']}_before.txt", before)
            logc.reflow(fixture["resize_to"])
            after = viewport(log, height)
            write_lines(f"{fixture['name']}_after.txt", after)
            entry.update({
                "view_height": height,
                "scroll_before_resize": fixture["scroll_before_resize"],
                "resize_to": fixture["resize_to"],
                "before": f"{fixture['name']}_before.txt",
                "after": f"{fixture['name']}_after.txt",
            })
        manifest.append(entry)
    (HERE / "manifest.json").write_text(json.dumps({"fixtures": manifest}, indent=1, ensure_ascii=False) + "\n",
                                        encoding="utf-8", newline="\n")
    print(f"wrote {len(manifest)} fixtures to {HERE}")


if __name__ == "__main__":
    main()
