"""Generate `anthropic_request.json` from the Python original.

Run from the crate root (`crates/freehand-providers`) with a Python that can import the upstream source:

    python tests/fixtures/gen_anthropic_fixture.py

Only inputs are written here; every expected value is computed by the upstream `Anthropic.params`.
`Anthropic` has no `body()`, so the harness object is built the way `send` builds it (`cfg`, `items`, `prompt`,
`tools`, `request_ends`), and the SDK's own `stream=True` kwarg is appended last, which is where
`client.beta.messages.stream(**wire)` puts it in the wire body.

The image cases read `tests/fixtures/images/one.png` (a real file) and use paths that are resolved the same way by
the Rust test: a relative path against `cfg["workdir"]` (here `"."`), which Cargo makes the crate root for a test
binary. `gen_...()` changes to the crate root for that reason.
"""
from __future__ import annotations

import json
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CRATE = HERE.parent.parent
sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import providers  # noqa: E402

OUT = HERE / "anthropic_request.json"

# The fixture's `workdir` is `.` and its inputs use crate-relative paths, so generate from the crate root.
os.chdir(CRATE)
ABSOLUTE_IMAGE = str((HERE / "images" / "one.png").resolve())

CASES = [
    {
        "name": "text",
        "cfg": {
            "model": "gw-claude-opus-5-5",
            "accounts": {"gw-": "team-a"},
            "prompt": "You are a coding agent.",
            "reasoning_effort": "high",
            "reasoning_summary": "auto",
        },
        "items": [
            {"role": "user", "content": [{"type": "text", "text": "hello"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "hi"}]},
            {"role": "user", "content": [{"type": "text", "text": "what is 2+2?"}]},
        ],
        "tools": [],
    },
    {
        "name": "tool_use",
        "cfg": {
            "model": "claude-haiku-4-5-20251001",
            "prompt": "You are a coding agent.",
            "parallel_tool_calls": False,
        },
        "items": [
            {"role": "user", "content": [{"type": "text", "text": "read a.txt"}]},
            {
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "Reading."},
                    {
                        "type": "tool_use",
                        "id": "toolu_01",
                        "name": "read",
                        "input": {"path": "a.txt"},
                    },
                    # sendable() drops an empty text block and a thinking block without its signature.
                    {"type": "text", "text": ""},
                    {"type": "thinking", "thinking": "hmm", "signature": None},
                ],
            },
            {
                "role": "user",
                "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_01", "content": "body"},
                ],
            },
        ],
        "tools": [
            {
                "name": "read",
                "description": "Read a file",
                "parameters": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"],
                },
            }
        ],
    },
    {
        "name": "system_note",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "max_output_tokens": 4096,
        },
        "items": [
            {"role": "user", "content": [{"type": "text", "text": "one"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "two"}]},
            # followed by a user message, so it is projected to user text
            {"role": "system", "content": "note before user"},
            {"role": "user", "content": [{"type": "text", "text": "three"}]},
            # ends the list, so it stays a system message on the wire
            {"role": "system", "content": "note at the end"},
        ],
        "tools": [],
    },
    # R-08: `none`/`off` disable thinking instead of naming an effort (`providers.py:1398-1401`); the effort is
    # also absent when the key is missing, which keeps the "medium" default (`providers.py:1398`).
    {
        "name": "effort_none",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "none",
        },
        "items": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "tools": [],
    },
    {
        "name": "effort_off",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "off",
            "reasoning_summary": "auto",
        },
        "items": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "tools": [],
    },
    {
        "name": "effort_missing",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
        },
        "items": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "tools": [],
    },
    # R-07: a source that already satisfies the schema is sent as it is (`valid_image_source`).
    {
        "name": "images_passthrough",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "workdir": ".",
        },
        "items": [
            {
                "role": "user",
                "content": [
                    {
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": "image/png",
                            "data": "AAAA",
                        },
                    },
                    {
                        "type": "image",
                        "source": {"type": "url", "url": "https://example.com/a.png"},
                    },
                    {
                        "type": "image",
                        "source": {"type": "base64", "media_type": "text/plain", "data": "x"},
                        "cache_control": {"type": "ephemeral"},
                    },
                ],
            },
            {
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "t1",
                        "content": [
                            {"type": "text", "text": "inner"},
                            {
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": "image/gif",
                                    "data": "BBBB",
                                },
                            },
                        ],
                    }
                ],
            },
        ],
        "tools": [],
    },
    # R-07: local paths are materialized on the wire; every failure mode becomes the upstream note verbatim.
    {
        "name": "images_paths",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "workdir": ".",
        },
        "items": [
            {
                "role": "user",
                "content": [
                    # A real PNG, relative to `workdir`.
                    {"type": "image", "path": "tests/fixtures/images/one.png"},
                    # The same file with `cache_control`, kept after `source`.
                    {
                        "type": "image",
                        "path": "tests/fixtures/images/one.png",
                        "cache_control": {"type": "ephemeral"},
                    },
                    # Nothing to read from and no path.
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": ""}},
                    # A path naming no file.
                    {"type": "image", "path": "tests/fixtures/images/missing.png"},
                    # A file that is not a supported image.
                    {"type": "image", "path": "tests/fixtures/images/not_image.txt"},
                    # A NUL byte is called out before any filesystem call.
                    {"type": "image", "path": "tests/fixtures/images/one\u0000.png"},
                    # A path stating a NUL byte, with a cache breakpoint.
                    {
                        "type": "image",
                        "path": "\u0000",
                        "cache_control": {"type": "ephemeral"},
                    },
                ],
            },
            {
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "t1",
                        "content": [
                            {"type": "text", "text": "inner"},
                            # The nested walk materializes an inner image too.
                            {"type": "image", "path": "tests/fixtures/images/one.png"},
                            {"type": "image", "path": "tests/fixtures/images/not_image.txt"},
                        ],
                    },
                    {"type": "image", "path": "tests/fixtures/images/missing.png"},
                ],
            },
        ],
        "tools": [],
    },
    # An absolute path ignores `workdir` (`Path(raw).is_absolute()`), resolved at generation time.
    {
        "name": "images_absolute_path",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
            "workdir": "ignored-because-the-path-is-absolute",
        },
        "items": [
            {
                "role": "user",
                "content": [{"type": "image", "path": ABSOLUTE_IMAGE}],
            }
        ],
        "tools": [],
    },
    # `cfg["workdir"]` absent means `/app` (`providers.py:1390`), so a crate-relative path is not found there.
    {
        "name": "images_default_workdir",
        "cfg": {
            "model": "claude-sonnet-5-5",
            "prompt": "You are a coding agent.",
        },
        "items": [
            {
                "role": "user",
                "content": [
                    {"type": "image", "path": "tests/fixtures/images/one.png"},
                    # A bare `image` block that is not the first type still goes through the path branch.
                    {"type": "image", "path": ""},
                ],
            }
        ],
        "tools": [],
    },
]


class Agent:
    pass


def build() -> dict:
    cases = []
    for case in CASES:
        agent = Agent()
        agent.cfg = case["cfg"]
        agent.items = json.loads(json.dumps(case["items"]))  # params must not touch the fixture copy
        agent.prompt = case["cfg"]["prompt"]
        agent.tools = case["tools"]
        agent.request_ends = []
        expected = providers.Anthropic().params(agent)
        # `client.beta.messages.stream(**wire)` adds stream=True after every wire field.
        expected["stream"] = True
        cases.append({**case, "expected": expected})
    return {"cases": cases}


def main() -> int:
    data = build()
    text = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(text.encode("utf-8"))
    print(f"wrote {OUT} ({len(data['cases'])} cases)")
    for case in data["cases"]:
        print(" ", case["name"], list(case["expected"].keys()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
