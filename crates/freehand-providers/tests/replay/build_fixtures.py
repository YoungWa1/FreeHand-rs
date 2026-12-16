#!/usr/bin/env python3
"""Build the M2 record/replay fixtures under `tests/replay/`.

The provider *request* fixtures were already dumped from the Python runtime
(`tests/fixtures/{providers_responses_request,chat_request,anthropic_request}.json`);
this script only adds the pieces those fixtures never carried:

* `streams.json` — SSE bodies (chunked the way a socket delivers them) plus the
  exact reply the runtime assembles from them.  Every expectation is the one
  already pinned by `tests/responses_stream.rs`, `tests/chat_provider.rs` and
  `tests/anthropic_provider.rs`, which cite `providers.py` line by line; the
  chunks below keep the same events, only split across socket writes.
* `retry.json` — 429/500 reply scripts and the waits/budgets the transport and
  the call layer must produce (`providers.py:153-166`, `agent.py:1147-1178`).
* `headers.json` — the headers each provider sends (`providers.py:313`, `:891`,
  `:1056-1063`) for the A-M2-11 whitelist comparison.
* `ws.json` — the WebSocket gate/fallback script for A-M2-12
  (`providers.py:326-335`, `agent.py:1119-1123`, `:1311-1319`).

Run from the repository root:

    .venv\\Scripts\\python.exe crates/freehand-providers/tests/replay/build_fixtures.py

The output is deterministic (no clock, no randomness), so re-running it is a
no-op; `--check` reports whether the files on disk still match.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parent / "fixtures"


def event(name: str, payload: dict) -> str:
    return f"event: {name}\ndata: {json.dumps(payload, ensure_ascii=False, separators=(',', ':'))}\n\n"


# ----------------------------------------------------------------------------------------------------------------------
# Responses: one complete text stream and one complete function-call stream.
# Every event below is the shape `read_stream` reads (providers.py:100-127); the
# chunks cut mid-`data:` line on purpose, so the replay has to join socket writes
# before parsing.  The reply is what `response.completed` carried, with `output`
# overridden by the kept `output_item.done` item.


def responses_text() -> dict:
    message_item = {
        "type": "message",
        "role": "assistant",
        "id": "msg_1",
        "status": "completed",
        "content": [{"type": "output_text", "text": "Hello, world", "annotations": []}],
    }
    usage = {
        "input_tokens": 31,
        "input_tokens_details": {"cached_tokens": 8},
        "output_tokens": 7,
        "output_tokens_details": {"reasoning_tokens": 2},
        "total_tokens": 38,
    }
    first = event(
        "response.created",
        {"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}},
    ) + event(
        "response.output_item.added",
        {
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {"type": "message", "role": "assistant", "id": "msg_1", "content": []},
        },
    )
    # Cut inside the JSON string: "Hel" | "lo, world".
    second = (
        'event: response.output_text.delta\ndata: {"type":"response.output_text.delta",'
        '"item_id":"msg_1","output_index":0,"delta":"Hel'
    )
    third = (
        'lo, world"}\n\n'
        + event(
            "response.output_item.done",
            {"type": "response.output_item.done", "output_index": 0, "item": message_item},
        )
        + event(
            "response.completed",
            {
                "type": "response.completed",
                "response": {
                    "id": "resp_1",
                    "object": "response",
                    "status": "completed",
                    "model": "gpt-6-astra",
                    "output": [message_item],
                    "usage": usage,
                },
            },
        )
    )
    return {
        "source": "tests/responses_stream.rs::a_text_stream_becomes_one_message_item_and_its_usage "
        "(providers.py:100-127, the same events split across three socket writes)",
        "chunks": [first, second, third],
        "expect": {"items": [message_item], "usage": usage, "status": "completed"},
        "send_expect": {"items": [message_item], "usage": usage, "status": "completed"},
    }


def responses_tool_call() -> dict:
    item = {
        "type": "function_call",
        "id": "fc_1",
        "call_id": "call_1",
        "name": "bash",
        "arguments": '{"cmd":"ls"}',
    }
    usage = {"input_tokens": 12, "output_tokens": 5, "total_tokens": 17}
    chunks = [
        event(
            "response.created",
            {"type": "response.created", "response": {"id": "resp_2", "status": "in_progress"}},
        )
        + event(
            "response.output_item.added",
            {
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "type": "function_call",
                    "id": "fc_1",
                    "call_id": "call_1",
                    "name": "bash",
                    "arguments": "",
                },
            },
        ),
        # The fragments are display-only: the reply takes the finished item.
        event(
            "response.function_call_arguments.delta",
            {
                "type": "response.function_call_arguments.delta",
                "item_id": "fc_1",
                "output_index": 0,
                "delta": '{"cmd":',
            },
        )
        + event(
            "response.function_call_arguments.delta",
            {
                "type": "response.function_call_arguments.delta",
                "item_id": "fc_1",
                "output_index": 0,
                "delta": '"ls"}',
            },
        ),
        event(
            "response.output_item.done",
            {"type": "response.output_item.done", "output_index": 0, "item": item},
        )
        + event(
            "response.completed",
            {
                "type": "response.completed",
                "response": {"id": "resp_2", "status": "completed", "output": [item], "usage": usage},
            },
        ),
    ]
    return {
        "source": "tests/responses_stream.rs::function_call_arguments_are_a_complete_json_string "
        "(providers.py:115-116)",
        "chunks": chunks,
        "expect": {"items": [item], "usage": usage, "status": "completed"},
        "send_expect": {"items": [item], "usage": usage, "status": "completed"},
    }


def responses_truncated() -> dict:
    text = responses_text()
    # Two events only: response.created and output_item.added, no finishing event.
    return {
        "source": "providers.py:127: a stream that stops before response.completed is StreamInterrupted",
        "chunks": [text["chunks"][0]],
        "expect_error": {
            "kind": "interrupted",
            "message": "the stream ended before response.completed",
        },
    }


def responses_missing_completed() -> dict:
    """Every event is intact, but `response.completed` never arrives (A-M2-06)."""
    message_item = {"type": "message", "role": "assistant", "id": "msg_1", "content": [{"type": "output_text", "text": "Hi"}]}
    body = event(
        "response.created",
        {"type": "response.created", "response": {"id": "resp_3", "status": "in_progress"}},
    ) + event(
        "response.output_item.done",
        {"type": "response.output_item.done", "output_index": 0, "item": message_item},
    )
    return {
        "source": "providers.py:127 via A-M2-06: complete events without the final event",
        "chunks": [body],
        "expect_error": {
            "kind": "interrupted",
            "message": "the stream ended before response.completed",
        },
    }


def responses_error_event() -> dict:
    data = '{"type":"error","error":{"code":"rate_limit_exceeded","message":"slow down"}}'
    return {
        "source": "providers.py:125-126: `StreamFailure(d.get('code') or d['error']['code'], data)`",
        "chunks": [f"event: error\ndata: {data}\n\n"],
        "expect_error": {
            "kind": "failure",
            "code": "rate_limit_exceeded",
            "message": f"rate_limit_exceeded: {data}",
        },
    }


def responses_failed_event() -> dict:
    err = {"code": "server_error", "message": "boom"}
    payload = {"type": "response.failed", "response": {"id": "resp_4", "status": "failed", "error": err}}
    return {
        "source": "providers.py:122-124: body is json.dumps({'error': err})",
        "chunks": [event("response.failed", payload)],
        "expect_error": {
            "kind": "failure",
            "code": "server_error",
            "message": 'server_error: {"error": {"code": "server_error", "message": "boom"}}',
        },
    }


# ----------------------------------------------------------------------------------------------------------------------
# Chat: no [DONE], but a finish_reason (A-M2-07), plus reasoning_content deltas.


def chat_completion() -> dict:
    chunks = [
        'data: {"model":"meta/llama-4-70b","choices":[{"index":0,"delta":{"reasoning_content":"think "}}]}\n\n',
        # Both spellings in one delta: reasoning_content must win (providers.py:974-975).
        'data: {"choices":[{"index":0,"delta":{"reasoning_content":"hard","reasoning":"ignored"}}]}\n\n',
        'data: {"choices":[{"index":0,"delta":{"content":"Hel"}}]}\n\n',
        'data: {"choices":[{"index":0,"delta":{"content":"lo"},"finish_reason":null}]}\n\n',
        # The final chunk: finish_reason, no [DONE] marker at all.
        'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],'
        '"usage":{"prompt_tokens":11,"completion_tokens":8,"total_tokens":19,'
        '"prompt_tokens_details":{"cached_tokens":4},"completion_tokens_details":{"reasoning_tokens":2},"cost":0.5}}\n\n',
    ]
    return {
        "source": "providers.py:941-1012 (Chat.read_stream); tests/chat_provider.rs::"
        "a_finish_reason_completes_a_stream_without_done",
        "chunks": chunks,
        "expect": {
            "content": "Hello",
            "reasoning": "think hard",
            "finish_reason": "stop",
            "done": False,
            "ended": "ok",
        },
        "send_expect": {
            "items": [{"role": "assistant", "content": "Hello", "reasoning_content": "think hard"}],
            "usage": chat_usage_expect(),
            "status": "completed",
            "model": "meta/llama-4-70b",
        },
    }


def chat_usage_expect() -> dict:
    """`Chat.usage(u)` (`providers.py:925-939`): prompt/completion renamed, details kept."""
    return {
        "input_tokens": 11,
        "input_tokens_details": {"cached_tokens": 4, "cache_write_tokens": 0},
        "output_tokens": 8,
        "output_tokens_details": {"reasoning_tokens": 2},
        "cost_usd": 0.5,
    }


def chat_tool_call() -> dict:
    """Function-call fragments arriving one piece per chunk (providers.py:997-1003)."""
    chunks = [
        'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1",'
        '"type":"function","function":{"name":"bash","arguments":""}}]}}]}\n\n',
        'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,'
        '"function":{"arguments":"{\\"cmd\\":"}}]}}]}\n\n',
        'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,'
        '"function":{"arguments":"\\"ls\\"}"}}]}}]}\n\n',
        'data: {"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}\n\n',
    ]
    return {
        "source": "providers.py:997-1003: delta tool_calls accumulate per index; no [DONE] needed",
        "chunks": chunks,
        "send_expect": {
            "items": [
                {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        {
                            "id": "call_1",
                            "type": "function",
                            "function": {"name": "bash", "arguments": '{"cmd":"ls"}'},
                        }
                    ],
                }
            ],
            "usage": {
                "input_tokens": 0,
                "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
                "output_tokens": 0,
                "output_tokens_details": {"reasoning_tokens": 0},
            },
            "status": "completed",
        },
    }


def chat_missing_finish() -> dict:
    chunks = [
        'data: {"choices":[{"index":0,"delta":{"content":"half"}}]}\n\n',
    ]
    return {
        "source": "providers.py:999-1001: neither [DONE] nor finish_reason is interrupted",
        "chunks": chunks,
        "expect_error": {"kind": "interrupted", "message": "the stream ended before its final chunk"},
    }


# ----------------------------------------------------------------------------------------------------------------------
# Anthropic: message_start / content blocks / message_delta, and the error event.


def anthropic_blocks() -> dict:
    events = [
        (
            "message_start",
            {
                "type": "message_start",
                "message": {
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "model": "claude-opus-5-5",
                    "content": [],
                    "stop_reason": None,
                    "usage": {
                        "input_tokens": 10,
                        "cache_read_input_tokens": 5,
                        "cache_creation_input_tokens": 3,
                        "output_tokens": 1,
                    },
                },
            },
        ),
        (
            "content_block_start",
            {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
        ),
        (
            "content_block_delta",
            {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hi"}},
        ),
        ("content_block_stop", {"type": "content_block_stop", "index": 0}),
        (
            "content_block_start",
            {
                "type": "content_block_start",
                "index": 1,
                "content_block": {"type": "tool_use", "id": "toolu_1", "name": "bash", "input": {}},
            },
        ),
        # The JSON fragments split mid-key and mid-value, as the API streams them.
        (
            "content_block_delta",
            {
                "type": "content_block_delta",
                "index": 1,
                "delta": {"type": "input_json_delta", "partial_json": '{"cmd":"l'},
            },
        ),
        (
            "content_block_delta",
            {
                "type": "content_block_delta",
                "index": 1,
                "delta": {"type": "input_json_delta", "partial_json": 's"}'},
            },
        ),
        ("content_block_stop", {"type": "content_block_stop", "index": 1}),
        (
            "message_delta",
            {
                "type": "message_delta",
                "delta": {"stop_reason": "tool_use"},
                "usage": {"output_tokens": 7},
            },
        ),
        ("message_stop", {"type": "message_stop"}),
    ]
    items = [
        {
            "role": "assistant",
            "content": [
                {"type": "text", "text": "Hi"},
                {"type": "tool_use", "id": "toolu_1", "name": "bash", "input": {"cmd": "ls"}},
            ],
        }
    ]
    usage = {
        "input_tokens": 18,
        "input_tokens_details": {"cached_tokens": 5, "cache_write_tokens": 3},
        "output_tokens": 7,
        "output_tokens_details": {"reasoning_tokens": 0},
    }
    return {
        "source": "providers.py:1328-1349; tests/anthropic_provider.rs::a_text_stream_assembles_into_one_text_block "
        "and ::input_json_delta_fragments_are_joined_and_parsed",
        "events": events,
        "expect": {"items": items, "usage": usage, "stop_reason": "tool_use"},
        "send_expect": {"items": items, "usage": usage, "status": "completed"},
    }


def anthropic_error() -> dict:
    payload = {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}
    return {
        "source": "providers.py:1305-1307; tests/anthropic_provider.rs::"
        "an_error_event_is_a_retryable_failure_with_both_type_and_message",
        "events": [["error", payload]],
        "expect_error": {"kind": "failure", "code": "overloaded_error", "message": "overloaded_error: Overloaded"},
    }


STREAMS = {
    "generated_by": "crates/freehand-providers/tests/replay/build_fixtures.py",
    "note": "SSE bodies split across socket writes; expectations mirror the per-test sources cited in `source`.",
    "scenes": {
        "responses_text": responses_text(),
        "responses_tool_call": responses_tool_call(),
        "responses_truncated": responses_truncated(),
        "responses_missing_completed": responses_missing_completed(),
        "responses_error_event": responses_error_event(),
        "responses_failed_event": responses_failed_event(),
        "chat_completion": chat_completion(),
        "chat_tool_call": chat_tool_call(),
        "chat_missing_finish": chat_missing_finish(),
        "anthropic_blocks": anthropic_blocks(),
        "anthropic_error": anthropic_error(),
    },
}

# ----------------------------------------------------------------------------------------------------------------------
# Retry scripts.  `post_json_with` retries 5xx (agent.py:1155) with the skeleton
# `0.2 * 2**attempt` scaled down for the test; the 429 cases belong to the call
# layer (`agent.py:1263-1277`), which the replay checks through `retry::*`.

RETRY = {
    "generated_by": "crates/freehand-providers/tests/replay/build_fixtures.py",
    "note": "`index` orders replies per connection; the last reply repeats.",
    "scenes": {
        "a_429_is_not_retried_by_the_request_loop": {
            "source": "agent.py:1155: `if exc.status < 500 ... raise`",
            "replies": [
                {"status": 429, "headers": [], "body": '{"error": {"code": "rate_limit_exceeded"}}'},
                {"status": 200, "headers": [], "body": '{"ok": true}'},
            ],
            "policy": {"max_retries": 4, "scale": 0.001, "jitter": False},
            "expect": {"requests": 1, "waits": [], "error_status": 429, "error_code": "rate_limit_exceeded"},
        },
        "a_429_retries_at_the_call_layer_with_the_skeleton": {
            "source": "agent.py:1263-1277 + L1157: `retry_delay(attempt)` = 0.2 * 2**attempt",
            "status": 429,
            "code": "rate_limit_exceeded",
            "expect": {"retryable": True, "delays": [0.2, 0.4, 0.8, 1.6], "max_retries": 4},
        },
        "a_500_retries_after_retry_after": {
            "source": "providers.py:153-166 (`_retry_after`) and agent.py:1157",
            "replies": [
                {"status": 500, "headers": [["Retry-After", "2"]], "body": "boom"},
                {"status": 200, "headers": [], "body": '{"ok": true}'},
            ],
            "policy": {"max_retries": 4, "scale": 0.001, "jitter": False},
            "expect": {"requests": 2, "waits": [2.0], "ok": True},
        },
        "a_500_spends_exactly_request_max_retries": {
            "source": "agent.py:1155: `attempt == limit` raises; limit is `request_max_retries` = 4",
            "replies": [{"status": 500, "headers": [], "body": "boom"}],
            "policy": {"max_retries": 4, "scale": 0.001, "jitter": False},
            "expect": {
                "requests": 5,
                "waits": [0.0002, 0.0004, 0.0008, 0.0016],
                "error_status": 500,
            },
        },
        "a_500_with_a_final_code_fails_at_once": {
            "source": "agent.py:1155: `err.code in NON_RETRYABLE_CODES` raises immediately",
            "replies": [
                {"status": 500, "headers": [], "body": '{"error": {"code": "insufficient_quota"}}'},
                {"status": 200, "headers": [], "body": '{"ok": true}'},
            ],
            "policy": {"max_retries": 4, "scale": 0.001, "jitter": False},
            "expect": {"requests": 1, "waits": [], "error_status": 500, "error_code": "insufficient_quota"},
        },
        "a_400_is_never_retried": {
            "source": "agent.py:1155: every status below 500 is final in the request loop",
            "replies": [
                {"status": 400, "headers": [], "body": '{"error": {"code": "bad_request"}}'},
                {"status": 200, "headers": [], "body": '{"ok": true}'},
            ],
            "policy": {"max_retries": 4, "scale": 0.001, "jitter": False},
            "expect": {"requests": 1, "waits": [], "error_status": 400},
        },
    },
}

# ----------------------------------------------------------------------------------------------------------------------
# Header expectations.  `whitelist` names what is transport-owned (Host, length,
# compression); everything else is compared field by field, in order.

HEADERS = {
    "generated_by": "crates/freehand-providers/tests/replay/build_fixtures.py",
    "source": ("providers.py:329 (Responses), :952 (Chat), :613-617 (_post's User-Agent), "
               ":1056-1063 (Anthropic SDK headers)"),
    # `accept` is a reqwest artifact (`ClientBuilder::new` seeds `Accept: */*` and cannot remove it through its
    # public API), kept here as a transport-owned header with the deviation documented in `tests/replay.rs`.
    "whitelist": ["host", "content-length", "accept-encoding", "accept"],
    "note": ("0.1.3 deleted `Accept` from both provider header lists and moved the `User-Agent` to `_post` "
             "(`if not req.has_header(\"User-agent\")`), so it is not in a provider's header list but is on the "
             "wire; urllib sends no Accept-Encoding by default (docs/06-impl-providers.md §3.2), so reqwest must "
             "not add one."),
    # What the providers themselves build. The transport adds `User-Agent: freehand/0.1.3`; `Accept` is gone.
    "common": [
        ["Content-Type", "application/json"],
    ],
    "cases": {
        "responses": {
            "provider": "openai-responses",
            "api_base": "https://api.openai.com/v1",
            "api_key": "sk-test",
            "session": "00000000-0000-0000-0000-0000000000aa",
            "expect": [
                ["Content-Type", "application/json"],
                ["Authorization", "Bearer sk-test"],
                ["session_id", "00000000-0000-0000-0000-0000000000aa"],
            ],
        },
        "chat_openrouter": {
            "provider": "openai-chat",
            "api_base": "https://openrouter.ai/api/v1",
            "api_key": "sk-test",
            "session": "00000000-0000-0000-0000-0000000000aa",
            "expect": [
                ["Content-Type", "application/json"],
                ["Authorization", "Bearer sk-test"],
                ["x-session-id", "00000000-0000-0000-0000-0000000000aa"],
            ],
        },
        "chat_opencode": {
            "provider": "openai-chat",
            "api_base": "https://opencode.ai/zen/v1",
            "api_key": "sk-test",
            "session": "00000000-0000-0000-0000-0000000000aa",
            "expect": [
                ["Content-Type", "application/json"],
                ["Authorization", "Bearer sk-test"],
                ["x-opencode-session", "00000000-0000-0000-0000-0000000000aa"],
            ],
        },
        "anthropic": {
            "provider": "anthropic",
            "api_base": "https://api.anthropic.com",
            "api_key": "sk-ant-test",
            "session": None,
            "expect": [
                ["Content-Type", "application/json"],
                ["x-api-key", "sk-ant-test"],
                ["anthropic-version", "2023-06-01"],
            ],
        },
    },
}

# ----------------------------------------------------------------------------------------------------------------------
# WebSocket gate/fallback scripts.

WS = {
    "generated_by": "crates/freehand-providers/tests/replay/build_fixtures.py",
    "source": "providers.py:326-335 (fallback reasons), agent.py:1119-1123, :1311-1319 (counters)",
    "scenes": {
        "a_refused_upgrade_falls_back": {
            "ws": {"kind": "refused", "status": 403},
            "setting": "on",
            "expect": {
                "transport": "http",
                "ws_off": True,
                "fallbacks": 1,
                "ws_connects": 1,
                "ws_exchanges": 0,
                "http_calls": 1,
                "event": "Falling back from WebSockets to HTTPS transport. WebSocket mode refused (HTTP 403).",
            },
        },
        "a_connection_failure_falls_back": {
            "ws": {"kind": "io", "detail": "the connection could not be made"},
            "setting": "on",
            "expect": {
                "transport": "http",
                "ws_off": True,
                "fallbacks": 1,
                "ws_connects": 1,
                "ws_exchanges": 0,
                "http_calls": 1,
                "event": "Falling back from WebSockets to HTTPS transport. WebSocket connection failed (the connection could not be made).",
            },
        },
        "an_auth_status_keeps_the_websocket": {
            "ws": {"kind": "refused", "status": 401},
            "setting": "on",
            "expect": {
                "transport": "error",
                "status": 401,
                "ws_off": False,
                "fallbacks": 0,
                "ws_connects": 1,
                "ws_exchanges": 0,
                "http_calls": 0,
            },
        },
        "a_sticky_session_stays_on_http": {
            "ws": {"kind": "io", "detail": "the socket closed"},
            "setting": "on",
            "expect": {
                "transport": "http",
                "ws_off": True,
                "fallbacks": 1,
                "ws_connects": 1,
                "ws_exchanges": 0,
                "http_calls": 1,
                "second_events_empty": True,
                "session_http_calls": 2,
            },
        },
    },
}


def dump(name: str, payload: dict) -> str:
    return json.dumps(payload, ensure_ascii=False, indent=2) + "\n"


def main(argv: list[str]) -> int:
    check = "--check" in argv
    targets = {
        "streams.json": STREAMS,
        "retry.json": RETRY,
        "headers.json": HEADERS,
        "ws.json": WS,
    }
    stale = []
    for name, payload in targets.items():
        path = HERE / name
        text = dump(name, payload)
        if check:
            if not path.is_file() or path.read_text(encoding="utf-8") != text:
                stale.append(name)
            continue
        path.write_text(text, encoding="utf-8", newline="\n")
        print(f"wrote {path.relative_to(HERE.parent.parent.parent.parent)}")
    if check and stale:
        print("stale: " + ", ".join(stale), file=sys.stderr)
        return 1
    if check:
        print("replay fixtures are up to date")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
