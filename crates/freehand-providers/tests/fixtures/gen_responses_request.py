"""Generate `providers_responses_request.json` from the Python runtime itself.

Run with a Python that can import the upstream source (a venv, or the embedded interpreter with the path
inserted below):

    python gen_responses_request.py

Every `expected` body comes from `providers.Responses().body(agent, plan)`, never from hand-written JSON.
`plan` rides in `cfg["plan"]` because the Rust signature is `(items, cfg, tools)`.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import providers  # noqa: E402

OUT = Path(__file__).resolve().parent / "providers_responses_request.json"

TOOLS = [
    {
        "type": "function",
        "name": "bash",
        "description": "run a shell",
        "parameters": {
            "type": "object",
            "properties": {"command": {"type": "string"}},
            "required": ["command"],
        },
    },
    {
        "type": "function",
        "name": "read",
        "description": "read a file",
        "parameters": {
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"],
        },
    },
]

ITEMS = [
    {
        "type": "message",
        "role": "user",
        "id": "msg_1",
        "content": [{"type": "input_text", "text": "hello"}],
    },
    {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAA"},
    {
        "type": "reasoning",
        "id": "rs_2",
        "summary": [],
        "content": "cut off without encryption",
    },
    {
        "type": "function_call",
        "id": "fc_1",
        "call_id": "call_a",
        "name": "bash",
        "arguments": '{"command":"ls"}',
    },
    {"type": "function_call_output", "call_id": "call_a", "output": "a.txt"},
    {
        "type": "message",
        "role": "assistant",
        "id": "msg_2",
        "content": [{"type": "output_text", "text": "done"}],
    },
]

ONE_USER = [
    {
        "type": "message",
        "role": "user",
        "id": "msg_1",
        "content": [{"type": "input_text", "text": "hello"}],
    }
]

CASES = [
    {
        "name": "default",
        "plan": False,
        "cfg": {
            "model": "gpt-6-astra",
            "prompt": "You are FreeHand.",
            "session_id": "sess-0001",
        },
        "items": ITEMS,
        "tools": TOOLS,
    },
    {
        "name": "request_extra_and_max_output_tokens",
        "plan": False,
        "cfg": {
            "model": "gw-gpt-6-astra",
            "accounts": {"gw-": "team-a"},
            "prompt": "You are FreeHand.",
            "session_id": "sess-extra",
            "max_output_tokens": 4096,
            "reasoning_effort": "high",
            "reasoning_summary": "auto",
            "parallel_tool_calls": False,
            "stream": False,
            "request_extra": {"temperature": 0.2, "tool_choice": "required"},
        },
        "items": ONE_USER,
        "tools": TOOLS,
    },
    {
        "name": "chatgpt_plan",
        "plan": True,
        "cfg": {
            "model": "gpt-6-astra",
            "prompt": "You are FreeHand.",
            "session_id": "sess-plan",
            "stream": False,
            "max_output_tokens": 4096,
        },
        "items": ITEMS,
        "tools": TOOLS,
    },
    {
        "name": "prompt_cache_key_off",
        "plan": False,
        "cfg": {
            "model": "gpt-6-astra",
            "prompt": "You are FreeHand.",
            "session_id": "sess-nocache",
            "prompt_cache_key": False,
        },
        "items": ITEMS,
        "tools": [],
    },
    # R-02: `service_tier` is sent verbatim and sits between `stream` and `prompt_cache_key`
    # (`providers.py:316-317`).
    {
        "name": "service_tier_priority",
        "plan": False,
        "cfg": {
            "model": "gpt-6-astra",
            "prompt": "You are FreeHand.",
            "session_id": "sess-tier",
            "service_tier": "priority",
            "reasoning_summary": "auto",
        },
        "items": ONE_USER,
        "tools": [],
    },
    # ...and a null value means "do not send the field" (`is not None`, not truthiness).
    {
        "name": "service_tier_null",
        "plan": False,
        "cfg": {
            "model": "gpt-6-astra",
            "prompt": "You are FreeHand.",
            "session_id": "sess-tier-null",
            "service_tier": None,
        },
        "items": ONE_USER,
        "tools": [],
    },
]


class Agent:
    """Only the attributes `Responses.body` reads."""


def build() -> dict:
    cases = []
    for case in CASES:
        agent = Agent()
        agent.cfg = {**case["cfg"], "plan": case["plan"]}
        agent.items = json.loads(json.dumps(case["items"]))  # body must not touch the fixture copy
        agent.prompt = case["cfg"]["prompt"]
        agent.tools = case["tools"]
        agent.meta = {"session_id": case["cfg"]["session_id"]}
        expected = providers.Responses().body(agent, case["plan"])
        cases.append(
            {
                "name": case["name"],
                "plan": case["plan"],
                "cfg": agent.cfg,
                "items": case["items"],
                "tools": case["tools"],
                "expected": expected,
            }
        )
    return {
        "generated_by": "E:/Agent/FreeHand/src/freehand/runtime/providers.py:284-322 (class Responses.body)",
        "how": (
            "crates/freehand-providers/tests/fixtures/gen_responses_request.py, with a duck-typed agent; "
            "see tests/responses_request.rs header"
        ),
        "cases": cases,
    }


def main() -> int:
    data = build()
    text = json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT} ({len(data['cases'])} cases)")
    for case in data["cases"]:
        print(" ", case["name"], list(case["expected"].keys()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
