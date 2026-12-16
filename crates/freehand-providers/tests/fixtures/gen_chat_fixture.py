"""Generate `chat_request.json` from the Python runtime itself.

Run with a Python that can import the upstream source:

    python gen_chat_fixture.py

Every `expected` body comes from `providers.Chat().body(agent)`, never from hand-written JSON, so the fixture is the
upstream contract rather than a copy of my reading of it.
"""
from __future__ import annotations

import json
import os
import sys

sys.path.insert(0, os.environ.get("FREEHAND_SRC", r"E:\Agent\FreeHand\FreeHand-0.1.5\src"))
from freehand.runtime import providers  # noqa: E402

OUT = r"E:\Agent\freehand-rs\crates\freehand-providers\tests\fixtures\chat_request.json"


class Agent:
    """Just the attributes `Chat.body` reads: cfg, items, prompt, tools, meta, _no_stream_options."""


def case(name: str, cfg: dict, items: list, tools: list, no_stream_options: bool = False) -> dict:
    agent = Agent()
    agent.cfg = cfg
    agent.items = items
    agent.prompt = cfg["prompt"]
    agent.tools = tools
    agent.meta = {"session_id": cfg.get("session_id", "00000000-0000-0000-0000-000000000001")}
    agent._no_stream_options = no_stream_options

    body = providers.Chat().body(agent)
    host, raw, slug = providers._chat_target(cfg.get("api_base"), cfg.get("model"))
    return {
        "name": name,
        "cfg": {**cfg, "no_stream_options": no_stream_options},
        "items": items,
        "tools": tools,
        "target": {"host": host, "raw": raw, "slug": slug},
        "expected": body,
    }


TOOLS = [
    {
        "name": "read_file",
        "description": "Read a file from disk.",
        "parameters": {
            "type": "object",
            "properties": {"path": {"type": "string", "description": "Absolute path"}},
            "required": ["path"],
        },
    }
]

# ---------------------------------------------------------------- 1. default: OpenRouter, auto send_reasoning
DEFAULT_ITEMS = [
    {
        "role": "user",
        "content": [
            {"type": "input_text", "text": "look at "},
            {"type": "input_text", "text": "this"},
        ],
    },
    {
        "role": "assistant",
        "content": "",
        "reasoning_content": "I should read the file first.",
        "tool_calls": [
            {
                "id": "call_abc123",
                "type": "function",
                "function": {"name": "read_file", "arguments": '{"path":"C:/x.txt"}'},
            }
        ],
    },
    {"role": "tool", "tool_call_id": "call_abc123", "content": "line 1"},
    # A cut-off reply with nothing in it: dropped by `providers.py:858-859`.
    {"role": "assistant", "content": ""},
    # An image part passes through untouched: `body` never calls `Chat.user`.
    {
        "role": "user",
        "content": [
            {"type": "text", "text": "and this screenshot"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
        ],
    },
]

cases = [
    case(
        "default",
        {
            "model": "meta/llama-4-70b",
            "api_base": "https://openrouter.ai/api/v1",
            "prompt": "You are a coding agent.",
            "session_id": "00000000-0000-0000-0000-0000000000aa",
        },
        DEFAULT_ITEMS,
        TOOLS,
    ),
    # ------------------------------------------------------------ 2. request_extra wins, and overrides stream
    case(
        "request_extra",
        {
            "model": "gw-gpt-6-astra",
            "accounts": {"gw-": "team-a"},
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
            "stream": True,
            "max_output_tokens": 4096,
            "request_extra": {"temperature": 0.2, "top_p": 0.9, "stream": False, "tools": []},
        },
        [
            {"role": "user", "content": "hello"},
            # null content with tool_calls: kept, and `content` becomes "" (`providers.py:860-861`).
            {
                "role": "assistant",
                "content": None,
                "tool_calls": [
                    {
                        "id": "call_gw_1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{}"},
                    }
                ],
            },
        ],
        TOOLS,
    ),
    # ------------------------------------------------------------ 3. reasoning: DeepSeek v4 + fill_empty
    case(
        "reasoning_deepseek_v4",
        {
            "model": "deepseek-v4-flash",
            "api_base": "https://api.deepseek.com/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "high",
            "stream": True,
        },
        [
            {"role": "user", "content": "read it"},
            {
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    {
                        "id": "call_ds_1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": '{"path":"C:/y.txt"}'},
                    }
                ],
            },
            {"role": "tool", "tool_call_id": "call_ds_1", "content": "ok"},
        ],
        TOOLS,
    ),
    # ------------------------------------------------------------ 4. reasoning off on a model that cannot stop
    case(
        "reasoning_off_glm53",
        {
            "model": "glm-5.3",
            "api_base": "https://open.bigmodel.cn/api/paas/v4",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "off",
            "send_reasoning": "on",
        },
        [
            {"role": "user", "content": "hi"},
            {
                "role": "assistant",
                "content": "done",
                "reasoning": "thinking text",
            },
        ],
        [],
    ),
    # ------------------------------------------------------------ 5. Mistral: id rewrite and the "Done." filler
    case(
        "mistral_ids",
        {
            "model": "mistral-large-4",
            "api_base": "https://api.mistral.ai/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "medium",
            "stream": False,
            "max_output_tokens": 2048,
        },
        [
            {"role": "user", "content": "read a.txt"},
            {
                "role": "assistant",
                "content": "",
                "tool_calls": [
                    # Short id: `_mistral_id` falls back to (clean + sha256)[:9].
                    {
                        "id": "c1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": '{"path":"a.txt"}'},
                    },
                    # No id at all: the same path, from the empty string.
                    {
                        "type": "function",
                        "function": {"name": "read_file", "arguments": '{"path":"b.txt"}'},
                    },
                ],
            },
            {"role": "tool", "tool_call_id": "c1", "content": "aaa"},
            {"role": "tool", "content": "bbb"},
            # A user turn right after tool messages: Mistral needs an assistant turn in between.
            {"role": "user", "content": "thanks"},
        ],
        TOOLS,
    ),
    # ------------------------------------------------------------ 6. OpenRouter + Anthropic cache breakpoints
    case(
        "openrouter_anthropic_cache",
        {
            "model": "anthropic/claude-sonnet-5-5",
            "api_base": "https://openrouter.ai/api/v1",
            "prompt": "You are a coding agent.",
            "stream": True,
            "max_output_tokens": 8192,
            "no_stream_options": True,
        },
        [
            {"role": "user", "content": "first"},
            {
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "looking"},
                    {"type": "image_url", "image_url": {"url": "https://x/y.png"}},
                ],
            },
            {"role": "user", "content": "second"},
        ],
        TOOLS,
        no_stream_options=True,
    ),
    # ------------------------------------------------------------ R-03: a tool result the model wrote as parts
    # (`providers.py:931-933`): the wire copy becomes `_plain(content)`, the transcript is untouched.
    case(
        "tool_content_parts",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
            {"role": "user", "content": "read it"},
            {
                "role": "assistant",
                "content": None,
                "tool_calls": [
                    {
                        "id": "call_parts",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{}"},
                    }
                ],
            },
            {
                "role": "tool",
                "tool_call_id": "call_parts",
                "content": [
                    {"type": "text", "text": "a"},
                    {"type": "input_text", "text": "b"},
                    {"type": "output_text", "text": "c"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
                ],
            },
        ],
        TOOLS,
    ),
    # ------------------------------------------------------------ R-04: normalize_images (`providers.py:869-905`)
    # A correct `image_url` wrapper is passed through untouched (`image_url` inside `image_url` is not a wrapper
    # upstream repairs: only the block's own field is inspected).
    case(
        "normalize_legal_image_url",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
            {
                "role": "user",
                "content": [
                    {
                        "type": "image_url",
                        "image_url": {"url": "data:image/png;base64,AAAA"},
                        "detail": "high",
                        "extra": "kept",
                    },
                    {"type": "text", "text": "after"},
                ],
            }
        ],
        [],
    ),
    # An `input_image` whose `image_url` is a plain string gets wrapped, `cache_control` included.
    case(
        "normalize_input_image_url",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
            {
                "role": "user",
                "content": [
                    {
                        "type": "input_image",
                        "image_url": "https://example.com/x.png",
                        "cache_control": {"type": "ephemeral"},
                    }
                ],
            }
        ],
        [],
    ),
    # An Anthropic `image` block with a valid source becomes the same data URL; an invalid one becomes the note.
    case(
        "normalize_image_source",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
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
                        "source": {"type": "url", "url": "https://example.com/y.png"},
                    },
                    {
                        "type": "image",
                        "source": {"type": "base64", "media_type": "text/plain", "data": "x"},
                        "cache_control": {"type": "ephemeral"},
                    },
                ],
            }
        ],
        [],
    ),
    # A model that pasted a whole image block into its own `image_url` field: the wrapper is peeled, the last
    # `detail` seen wins, and a detail outside auto/low/high is dropped.
    case(
        "normalize_image_url_embedded",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
            {
                "role": "user",
                "content": [
                    {
                        "type": "input_image",
                        "image_url": {
                            "type": "image_url",
                            "image_url": {"url": "https://example.com/z.png", "detail": "low"},
                            "detail": "high",
                        },
                    },
                    {
                        "type": "image_url",
                        "image_url": {"url": "https://example.com/w.png"},
                        "detail": "medium",
                    },
                ],
            }
        ],
        [],
    ),
    # A block with no usable URL at all becomes the note, verbatim (`providers.py:899`).
    case(
        "normalize_image_invalid_url",
        {
            "model": "gateway-model",
            "api_base": "https://gateway.example.com/v1",
            "prompt": "You are a coding agent.",
        },
        [
            {
                "role": "user",
                "content": [
                    {"type": "input_image"},
                    {"type": "input_image", "image_url": ""},
                    {"type": "input_image", "image_url": {"detail": "high"}},
                    {"type": "image_url", "image_url": None},
                    {"type": "text", "text": "stays"},
                ],
            }
        ],
        [],
    ),
    # ------------------------------------------------------------ R-05: GLM / MiniMax effort (`providers.py:695-710`)
    case(
        "effort_glm54_high",
        {
            "model": "glm-5.4",
            "api_base": "https://open.bigmodel.cn/api/paas/v4",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "high",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
    case(
        "effort_glm52_off",
        {
            "model": "glm-5.2",
            "api_base": "https://open.bigmodel.cn/api/paas/v4",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "off",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
    case(
        "effort_minimax_m4_high",
        {
            "model": "minimax-m4",
            "api_base": "https://api.minimax.io/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "high",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
    case(
        "effort_minimax_m4_none",
        {
            "model": "minimax-m4",
            "api_base": "https://api.minimaxi.com/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "none",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
    case(
        "effort_minimax_m31_medium",
        {
            "model": "minimax-m3.1-flash",
            "api_base": "https://api.minimax.io/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "medium",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
    case(
        "effort_minimax_m31_none",
        {
            "model": "minimax-m3.1-flash",
            "api_base": "https://api.minimax.cn/v1",
            "prompt": "You are a coding agent.",
            "reasoning_effort": "none",
        },
        [{"role": "user", "content": "hi"}],
        [],
    ),
]

payload = {"cases": cases}
with open(OUT, "w", encoding="utf-8") as fh:
    json.dump(payload, fh, ensure_ascii=False, indent=2)
    fh.write("\n")

print(f"wrote {len(cases)} cases to {OUT}")
for c in cases:
    body = c["expected"]
    print(f"  {c['name']}: keys={list(body)} target={c['target']}")
