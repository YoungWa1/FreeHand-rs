#!/usr/bin/env python3
"""Export the upstream layout's text, so `tests/layout.rs` can compare line for line.

Run with the FreeHand venv, from anywhere:

    PYTHONPATH=E:\\Agent\\FreeHand\\src E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe \
        crates/freehand-tui/tests/fixtures/layout/gen_layout_fixtures.py

What "text" means here is the same thing upstream's own tests mean by it: `plain(frags)`, the concatenation of a
`FormattedTextControl`'s fragments (`tests/test_tui_fixes.py:45-46`). prompt_toolkit draws those fragments; the
characters are what `tui.py` decides. The footer is one line, the menu and help carry their own newlines, and the
stage is four rows. Colours are dropped, because `layout.rs` only decides characters and cells.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path
from types import SimpleNamespace

FREEHAND = Path(r"E:\Agent\FreeHand")
sys.path.insert(0, str(FREEHAND / "src"))

from prompt_toolkit.data_structures import Size  # noqa: E402
from prompt_toolkit.history import InMemoryHistory  # noqa: E402
from prompt_toolkit.input import create_pipe_input  # noqa: E402
from prompt_toolkit.output import DummyOutput  # noqa: E402

from freehand import meter, style, tui  # noqa: E402
from freehand.ui import COMMANDS  # noqa: E402

DARK = style.PALETTES["dark"]
OUT = Path(__file__).resolve().parent

MODEL = ("gpt-6.1-sol", "high")
LEVEL = 0.42
TAIL = "\u2248$1.23"


class Sized(DummyOutput):
    """The size prompt_toolkit is told the terminal has (`tui.py:1234-1236` reads it back)."""

    def __init__(self, columns: int, rows: int) -> None:
        self.columns, self.rows = columns, rows

    def get_size(self) -> Size:
        return Size(rows=self.rows, columns=self.columns)


def plain(frags) -> str:
    return "".join(text for _, text in frags)


def area(columns: int, rows: int = 40) -> tuple[tui.InputArea, object]:
    inp = create_pipe_input()
    host = SimpleNamespace(busy=False, palette=DARK, activity=lambda: [],
                           footer_parts=lambda: (f"{MODEL[0]} \u00b7 {MODEL[1]}", LEVEL, TAIL))
    made = tui.InputArea(host, commands=COMMANDS, files=None, history=InMemoryHistory(),
                         style=style.pt_style(DARK), input=inp.__enter__(), output=Sized(columns, rows))
    made.bar_kind = "wide"
    return made, inp


def footer(columns: int) -> str:
    shown, _ = area(columns)
    return plain(shown._footer())


def menu(prefix: str, selected: int, columns: int = 80) -> str:
    shown, _ = area(columns)
    shown.menu, shown.menu_at = shown._suggest(prefix), selected
    return plain(shown._menu())


def help_screen(columns: int, rows: int, page: int = 0) -> str:
    shown, _ = area(columns, rows)
    shown.help, shown.help_page = True, page
    return plain(shown._help())


def stage(columns: int = 80) -> str:
    """One fixed keyframe of the slam: 80 frames in, waiting, before the slam's own frames start (no sparks yet)."""
    shown, _ = area(columns)
    shown._footer()                                     # sets bar_origin, which the stage travels from
    origin, kind = shown.bar_origin, shown.bar_kind
    slam = meter.Slam(LEVEL, 0.15, "48.2K \u2192 \u22489.6K tokens (-80%)", start=1000.0)
    rows = meter.stage(slam, columns, DARK, origin, now=1000.0 + 80 / meter.FPS, kind=kind)
    return "\n".join("".join(cell.ch for cell in row) for row in rows)


FIXTURES = [
    ("footer_40", "footer", {"columns": 40}),
    ("footer_80", "footer", {"columns": 80}),
    ("footer_120", "footer", {"columns": 120}),
    ("footer_30", "footer", {"columns": 30}),
    ("footer_20", "footer", {"columns": 20}),
    ("menu_80", "menu", {"prefix": "/", "selected": 0, "columns": 80}),
    ("menu_filter_80", "menu", {"prefix": "/co", "selected": 1, "columns": 80}),
    ("help_80", "help", {"columns": 80, "rows": 40}),
    ("help_120", "help", {"columns": 120, "rows": 40}),
    ("help_40", "help", {"columns": 40, "rows": 40}),
    ("help_12_paged", "help", {"columns": 80, "rows": 12}),
    ("stage_wait_80", "stage", {"columns": 80, "frame": 80}),
]


def main() -> int:
    rows = []
    for name, kind, args in FIXTURES:
        if kind == "footer":
            text = footer(args["columns"])
        elif kind == "menu":
            text = menu(args["prefix"], args["selected"], args["columns"])
        elif kind == "help":
            text = help_screen(args["columns"], args["rows"])
        else:
            text = stage(args["columns"])
        (OUT / f"{name}.txt").write_text(text + "\n", encoding="utf-8")
        rows.append({"name": name, "kind": kind, "file": f"{name}.txt", **args})
        print(f"{name}: {len(text.splitlines())} line(s), {sum(1 for _ in text)} chars")
    manifest = {"source": "freehand tui.py/InputArea._footer|_menu|_help, meter.stage",
                "model": MODEL[0], "effort": MODEL[1], "level": LEVEL, "tail": TAIL,
                "fixtures": rows}
    (OUT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
