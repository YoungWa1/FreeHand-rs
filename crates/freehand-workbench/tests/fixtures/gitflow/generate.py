#!/usr/bin/env python3
"""Generate the `quick_action` fixture from the upstream Python implementation.

    E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe generate.py

The cases are the ones `tests/test_gitflow.py:54-70` parametrizes; the expected `(label, action, hint)` triples are
whatever `gitflow.quick_action` produces for them, not something written down by hand.
"""
from __future__ import annotations

import json
from pathlib import Path

from freehand import gitflow

HERE = Path(__file__).resolve().parent

BASE = {
    "repo": True,
    "branch": "feature",
    "changes": 0,
    "remote": "origin",
    "upstream": "origin/x",
    "ahead": 0,
    "behind": 0,
    "default": "main",
    "pr": None,
}

CASES = [
    {"repo": False},
    {"branch": "", "changes": 1},
    {"changes": 2, "remote": ""},
    {"changes": 2, "behind": 1},
    {"changes": 2, "branch": "main"},
    {"changes": 2, "branch": "feature"},
    {"changes": 2, "branch": "feature", "pr": {"state": "OPEN"}},
    {"behind": 3},
    {"behind": 3, "ahead": 1},
    {"ahead": 1, "branch": "main"},
    {"ahead": 1, "branch": "feature"},
    {"branch": "feature", "pr": {"state": "OPEN"}},
    {"branch": "feature"},
    {"branch": "main"},
    # Two spellings the table itself does not cover but the code branches on: the state is compared upper-cased, and
    # an open pull request is a "View PR" even on the default branch.
    {"pr": {"state": "open"}},
    {"pr": {"state": "OPEN"}, "branch": "main", "changes": 0},
]


def main() -> None:
    rows = []
    for override in CASES:
        state = {**BASE, **override}
        found = gitflow.quick_action(state)
        rows.append({"state": state, "override": override, "label": found["label"],
                     "action": found["action"], "hint": found.get("hint")})
    (HERE / "expected-quick-action.json").write_text(
        json.dumps(rows, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(rows)} cases written to {HERE}")


if __name__ == "__main__":
    main()
