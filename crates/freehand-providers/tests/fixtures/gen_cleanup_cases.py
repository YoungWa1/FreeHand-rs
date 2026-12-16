"""Generate `cleanup_cases.json` from the Python runtime, never by hand.

Run with a Python that can import the upstream source:

    python gen_cleanup_cases.py

Every case names the provider class, the upstream method, and the exact input/output, so a Rust port that diverges
in a value or in object key order fails the fixture comparison.
"""

from __future__ import annotations

import copy
import json
import sys
from pathlib import Path

sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import providers as P  # noqa: E402

APIS = {"openai-responses": P.Responses, "openai-chat": P.Chat, "anthropic": P.Anthropic}
OUT = Path(r"E:\Agent\freehand-rs\crates\freehand-providers\tests\fixtures\cleanup_cases.json")

cases: list[dict] = []


def provider(api: str):
    return APIS[api]()


def digest_case(name: str, api: str, resp: dict, keep: bool = True) -> None:
    items, calls, text = provider(api).digest(copy.deepcopy(resp), keep)
    cases.append(
        {
            "name": name,
            "api": api,
            "op": "digest",
            "keep_reasoning": keep,
            "resp": resp,
            "want": {"items": items, "calls": calls, "text": text},
        }
    )


def strip_images_case(name: str, api: str, items: list) -> None:
    sent = copy.deepcopy(items)
    count = provider(api).strip_images(sent)
    cases.append(
        {
            "name": name,
            "api": api,
            "op": "strip_images",
            "items_in": items,
            "want": {"items": sent, "count": count},
        }
    )


def strip_reasoning_case(name: str, api: str, items: list) -> None:
    sent = copy.deepcopy(items)
    count = provider(api).strip_reasoning(sent)
    cases.append(
        {
            "name": name,
            "api": api,
            "op": "strip_reasoning",
            "items_in": items,
            "want": {"items": sent, "count": count},
        }
    )


def pair_calls_case(name: str, api: str, items: list, text: str) -> None:
    sent = copy.deepcopy(items)
    count = provider(api).pair_calls(sent, text)
    cases.append(
        {
            "name": name,
            "api": api,
            "op": "pair_calls",
            "items_in": items,
            "text": text,
            "want": {"items": sent, "count": count},
        }
    )


def open_calls_case(name: str, api: str, items: list) -> None:
    ids = provider(api).open_calls(copy.deepcopy(items))
    cases.append(
        {
            "name": name,
            "api": api,
            "op": "open_calls",
            "items_in": items,
            "want": {"ids": ids},
        }
    )


# --------------------------------------------------------------------------------------------------------------- #
# digest — Responses
# --------------------------------------------------------------------------------------------------------------- #

responses_plain = {
    "output": [
        {
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Hello"},
                {"type": "text", "text": " world"},
                {"type": "refusal", "refusal": "no"},
            ],
        }
    ],
    "status": "completed",
}
digest_case("responses_digest_plain_text", "openai-responses", responses_plain)
digest_case(
    "responses_digest_empty_output",
    "openai-responses",
    {"output": [], "status": "completed"},
)

responses_reasoning = {
    "output": [
        {
            "type": "reasoning",
            "id": "rs_1",
            "summary": [{"type": "summary_text", "text": "reason"}],
            "encrypted_content": "gAAA",
            "content": [{"type": "reasoning_text", "text": "r"}],
            "extra": "dropped",
        },
        {
            "type": "function_call",
            "id": "fc_1",
            "call_id": "call_1",
            "name": "bash",
            "arguments": '{"command": "ls"}',
            "status": "completed",
            "extra": 1,
        },
        {
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "done"}],
        },
    ],
}
digest_case("responses_digest_reasoning_kept", "openai-responses", responses_reasoning)
digest_case("responses_digest_reasoning_dropped", "openai-responses", responses_reasoning, keep=False)

digest_case(
    "responses_digest_steering_and_unknown_items",
    "openai-responses",
    {
        "output": [
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "steer"}],
                "id": "msg_user",
                "extra": True,
            },
            {"type": "web_search_call", "id": "ws_1", "status": "completed"},
            {"type": "function_call", "name": "bash", "arguments": ""},
        ]
    },
)

# --------------------------------------------------------------------------------------------------------------- #
# digest — Chat
# --------------------------------------------------------------------------------------------------------------- #

digest_case(
    "chat_digest_plain_text",
    "openai-chat",
    {"output": {"role": "assistant", "content": "Hi there"}},
)

chat_reasoning = {
    "output": {
        "role": "assistant",
        "content": None,
        "reasoning_content": "thinking",
        "reasoning_details": [{"type": "reasoning.text", "text": "detail", "index": 0}],
        "tool_calls": [
            {"id": "call_a", "type": "function", "function": {"name": "bash", "arguments": '{"x": 1}'}},
            {"id": "call_b", "type": "function", "function": {"name": "read"}},
        ],
    }
}
digest_case("chat_digest_reasoning_kept", "openai-chat", chat_reasoning)
digest_case("chat_digest_reasoning_dropped", "openai-chat", chat_reasoning, keep=False)
digest_case("chat_digest_missing_output", "openai-chat", {"status": "completed"})

# --------------------------------------------------------------------------------------------------------------- #
# digest — Anthropic
# --------------------------------------------------------------------------------------------------------------- #

anthropic_thinking = {
    "output": [
        {"type": "thinking", "thinking": "hmm", "signature": "sig", "budget_tokens": None},
        {"type": "redacted_thinking", "data": "opaque", "extra": None},
        {"type": "text", "text": "Answer: "},
        {"type": "text", "text": "42"},
        {"type": "tool_use", "id": "toolu_1", "name": "bash", "input": {"command": "ls", "flags": ["-l"]}},
        {"type": "server_tool_use", "id": "srv_1"},
    ],
    "stop_reason": "tool_use",
}
digest_case("anthropic_digest_thinking_kept", "anthropic", anthropic_thinking)
digest_case("anthropic_digest_thinking_dropped", "anthropic", anthropic_thinking, keep=False)
digest_case(
    "anthropic_digest_cut_off_call",
    "anthropic",
    {"output": [{"type": "tool_use", "id": "toolu_2", "name": "x", "input": {}}], "stop_reason": "max_tokens"},
)
digest_case(
    "anthropic_digest_null_input",
    "anthropic",
    {"output": [{"type": "tool_use", "id": "toolu_3", "name": "x", "input": None}], "stop_reason": "end_turn"},
)

# --------------------------------------------------------------------------------------------------------------- #
# strip_images
# --------------------------------------------------------------------------------------------------------------- #

strip_images_case(
    "responses_strip_images",
    "openai-responses",
    [
        {
            "type": "message",
            "role": "user",
            "content": [
                {"type": "input_text", "text": "look"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAA", "detail": "high"},
                {"type": "input_image", "image_url": "data:image/png;base64,BBB"},
            ],
        },
        {"type": "function_call_output", "call_id": "c1", "output": "a plain string stays"},
        {"type": "message", "role": "assistant", "content": "not a list stays"},
    ],
)
strip_images_case(
    "chat_strip_images",
    "openai-chat",
    [
        {
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAA"}},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,BBB"}},
            ],
        },
        {"role": "tool", "tool_call_id": "c1", "content": "plain"},
        {"role": "user", "content": [{"type": "text", "text": "no image"}]},
    ],
)
strip_images_case(
    "anthropic_strip_images_nested",
    "anthropic",
    [
        {
            "role": "assistant",
            "content": [
                {"type": "text", "text": "see"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}},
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
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "BBB"}},
                    ],
                },
                {"type": "text", "text": "after"},
            ],
        },
        {"role": "user", "content": "plain string"},
    ],
)
strip_images_case(
    "responses_strip_images_plain_text",
    "openai-responses",
    [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
)
strip_images_case(
    "chat_strip_images_plain_text",
    "openai-chat",
    [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
)
# R-06: 0.1.3 recognizes every image wrapper, not only Chat's own `image_url` (`providers.py:841-853`).
strip_images_case(
    "chat_strip_images_all_wrappers",
    "openai-chat",
    [
        {
            "role": "user",
            "content": [
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
                {"type": "input_image", "image_url": "https://example.com/b.png"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}},
                {"type": "text", "text": "after"},
            ],
        },
        {"role": "assistant", "content": [{"type": "input_image", "image_url": "x"}]},
        {"role": "user", "content": "plain string stays"},
    ],
)
strip_images_case(
    "anthropic_strip_images_plain_text",
    "anthropic",
    [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
)

# --------------------------------------------------------------------------------------------------------------- #
# strip_reasoning
# --------------------------------------------------------------------------------------------------------------- #

strip_reasoning_case(
    "responses_strip_reasoning",
    "openai-responses",
    [
        {"type": "reasoning", "id": "r1", "encrypted_content": "e"},
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
        {"type": "reasoning", "id": "r2"},
        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "a"}]},
    ],
)
strip_reasoning_case(
    "chat_strip_reasoning",
    "openai-chat",
    [
        {"role": "assistant", "content": "a", "reasoning_content": "r1", "reasoning_details": [{"type": "x"}]},
        {"role": "assistant", "content": "b", "reasoning": "r2", "extra": 1},
        {"role": "user", "content": "c"},
    ],
)
strip_reasoning_case(
    "anthropic_strip_reasoning",
    "anthropic",
    [
        {
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "t", "signature": "s"},
                {"type": "redacted_thinking", "data": "d"},
                {"type": "text", "text": "a"},
                {"type": "tool_use", "id": "t1", "name": "n", "input": {}},
            ],
        },
        {"role": "user", "content": [{"type": "thinking", "thinking": "not assistant"}]},
    ],
)

# --------------------------------------------------------------------------------------------------------------- #
# pair_calls
# --------------------------------------------------------------------------------------------------------------- #

pair_text = "[harness] no result was recorded"
pair_calls_case(
    "responses_pair_calls_complete",
    "openai-responses",
    [
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
        {"type": "function_call", "id": "fc1", "call_id": "c1", "name": "bash", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "c1", "output": "ok"},
    ],
    pair_text,
)
pair_calls_case(
    "responses_pair_calls_missing",
    "openai-responses",
    [
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
        {"type": "function_call", "id": "fc1", "call_id": "c1", "name": "bash", "arguments": "{}"},
        {"type": "function_call", "id": "fc2", "call_id": "c2", "name": "read", "arguments": "{}"},
        {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "done"}]},
    ],
    pair_text,
)
pair_calls_case(
    "responses_pair_calls_extra_result",
    "openai-responses",
    [
        {"type": "function_call", "call_id": "c1", "name": "bash", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "c1", "output": "ok"},
        {"type": "function_call", "call_id": "c2", "name": "read", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "c9", "output": "stale extra result"},
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "x"}]},
    ],
    pair_text,
)
pair_calls_case(
    "chat_pair_calls_complete",
    "openai-chat",
    [
        {"role": "user", "content": "hi"},
        {
            "role": "assistant",
            "content": None,
            "tool_calls": [{"id": "a", "type": "function", "function": {"name": "bash", "arguments": "{}"}}],
        },
        {"role": "tool", "tool_call_id": "a", "content": "ok"},
    ],
    pair_text,
)
pair_calls_case(
    "chat_pair_calls_missing",
    "openai-chat",
    [
        {"role": "user", "content": "hi"},
        {
            "role": "assistant",
            "content": None,
            "tool_calls": [
                {"id": "a", "type": "function", "function": {"name": "bash", "arguments": "{}"}},
                {"id": "b", "type": "function", "function": {"name": "read", "arguments": "{}"}},
            ],
        },
        {"role": "user", "content": "next"},
    ],
    pair_text,
)
pair_calls_case(
    "chat_pair_calls_partial",
    "openai-chat",
    [
        {
            "role": "assistant",
            "content": None,
            "tool_calls": [
                {"id": "a", "type": "function", "function": {"name": "bash", "arguments": "{}"}},
                {"id": "b", "type": "function", "function": {"name": "read", "arguments": "{}"}},
            ],
        },
        {"role": "tool", "tool_call_id": "a", "content": "ok"},
        {"role": "user", "content": "next"},
    ],
    pair_text,
)
pair_calls_case(
    "anthropic_pair_calls_complete",
    "anthropic",
    [
        {"role": "user", "content": [{"type": "text", "text": "hi"}]},
        {
            "role": "assistant",
            "content": [
                {"type": "text", "text": "x"},
                {"type": "tool_use", "id": "t1", "name": "bash", "input": {}},
            ],
        },
        {
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}],
        },
    ],
    pair_text,
)
pair_calls_case(
    "anthropic_pair_calls_missing_multi",
    "anthropic",
    [
        {"role": "user", "content": [{"type": "text", "text": "hi"}]},
        {
            "role": "assistant",
            "content": [
                {"type": "text", "text": "x"},
                {"type": "tool_use", "id": "t1", "name": "bash", "input": {}},
                {"type": "tool_use", "id": "t2", "name": "read", "input": {}},
            ],
        },
        {"role": "user", "content": [{"type": "text", "text": "next"}]},
    ],
    pair_text,
)
pair_calls_case(
    "anthropic_pair_calls_partial",
    "anthropic",
    [
        {
            "role": "assistant",
            "content": [
                {"type": "tool_use", "id": "t1", "name": "bash", "input": {}},
                {"type": "tool_use", "id": "t2", "name": "read", "input": {}},
            ],
        },
        {
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}],
        },
    ],
    pair_text,
)

# --------------------------------------------------------------------------------------------------------------- #
# open_calls
# --------------------------------------------------------------------------------------------------------------- #

open_calls_case(
    "responses_open_calls",
    "openai-responses",
    [
        {"type": "function_call", "call_id": "c1", "name": "bash", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "c1", "output": "ok"},
        {"type": "function_call", "call_id": "c2", "name": "read", "arguments": "{}"},
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "x"}]},
    ],
)
open_calls_case(
    "chat_open_calls",
    "openai-chat",
    [
        {
            "role": "assistant",
            "content": "x",
            "tool_calls": [{"id": "a", "type": "function"}, {"id": "b", "type": "function"}],
        },
        {"role": "tool", "tool_call_id": "a", "content": "ok"},
        {"role": "user", "content": "next"},
    ],
)
open_calls_case(
    "anthropic_open_calls",
    "anthropic",
    [
        {
            "role": "assistant",
            "content": [
                {"type": "tool_use", "id": "t1", "name": "bash", "input": {}},
                {"type": "tool_use", "id": "t2", "name": "read", "input": {}},
            ],
        },
        {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]},
    ],
)
open_calls_case(
    "responses_open_calls_extra_result",
    "openai-responses",
    [{"type": "function_call_output", "call_id": "zzz", "output": "stale"}],
)
open_calls_case("open_calls_empty", "openai-responses", [])

document = {
    "source": r"E:\Agent\FreeHand\src\freehand\runtime\providers.py",
    "image_removed": P.IMAGE_REMOVED,
    "cases": cases,
}
OUT.write_text(json.dumps(document, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
print(f"wrote {len(cases)} cases to {OUT}")
for case in cases:
    print(" ", case["op"], case["api"], case["name"])
