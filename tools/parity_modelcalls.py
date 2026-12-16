#!/usr/bin/env python3
"""Differential bench for the model-call layer: upstream Python vs the Rust port, on identical SSE bytes.

Why this exists
---------------
`parity/` covers the CLI, the HTTP surface and session files, but it had **no case that drives a model call**, which is
the layer where the port actually had defects (WebSocket framing, end-of-stream flush, interrupted-vs-failed streams).
The upstream runtime cannot be started as a CLI on Windows (`cli.py:1196` refuses `win32`), but its *pure* functions
import fine there:

    from freehand.runtime import providers
    providers.iter_sse(lines)            # (event, data) pairs
    providers.read_stream(lines)         # Responses assembly
    providers.Chat().read_stream(lines, agent)   # Chat assembly

So the comparison can be machine-driven on this machine, with no wincompat patch and no POSIX host.

What is compared
----------------
* `iter_sse`   — the (event, data) pairs, in order;
* `responses`  — the assembled reply, projected to the three fields the runtime reads (`items`, `usage`, `status`);
* `chat`       — the assistant message object `Chat.read_stream` returns;
* `ws`         — a real loopback WebSocket: the `response.create` frame the port sends, the events both sides relay,
                 and the assembled reply (upstream's `send_ws` is driven against a scripted socket);
* `anthropic_relay` — the Responses events and payloads `Anthropic.relay` produces for each SDK event;
* failures     — `kind` (failure vs interrupted), `code`, and the interruption message.

`anthropic` assembly itself is not compared here: upstream leaves it to the `anthropic` SDK's stream object, so the
port's equivalent is checked by `crates/freehand-providers/tests/anthropic_provider.rs` rather than differentially. The
same holds for a steer *chain* (a steered message that continues the response): the frame the port sends and the
accepted/failed bookkeeping are covered by unit tests, not by this scripted socket.

Corpus: every scene of `crates/freehand-providers/tests/replay/streams.json` that is a Responses or Chat stream, plus
synthetic edge cases (no trailing blank line, CRLF, BOM, keep-alive comments, multi-line `data:`, invalid JSON blocks,
`[DONE]` first, empty body).

Two documented differences are listed in `KNOWN_DIVERGENCES` and reported separately instead of failing the gate:
a registered divergence is still visible on every run, which is the point of registering it.

Usage
-----
    python tools/parity_modelcalls.py [--json] [-v]

Exit code 0 means every case matched. `PARITY_RUST_DUMP` points at a different build of the Rust dump
(`cargo build -p freehand-providers --example parity_stream`).
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import types
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
UPSTREAM = Path(os.environ.get("FREEHAND_UPSTREAM") or ROOT / "vendor" / "freehand-0.1.5")
SCENES = ROOT / "crates" / "freehand-providers" / "tests" / "replay" / "streams.json"
# Held-out inputs: cases written for the bench, kept apart from the recorded corpus (`parity/guard/heldout.jsonl`,
# one JSON object per line with `name`, `op` and the same payload fields a case uses). They are never used to derive
# the implementation; `tools/parity_guard.py` enforces that separation (see its docstring).
HELDOUT = ROOT / "parity" / "guard" / "heldout.jsonl"

# Cases where the port deliberately differs, with the reason. Everything else must match byte for byte.
KNOWN_DIVERGENCES = {}


def rust_dump() -> Path:
    override = os.environ.get("PARITY_RUST_DUMP")
    if override:
        return Path(override)
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
    name = "parity_stream.exe" if os.name == "nt" else "parity_stream"
    return target / "debug" / "examples" / name


# ---------------------------------------------------------------------------------------------------------------
# The upstream side


class _AgentStub:
    """`Chat.read_stream` only calls `agent._on_stream`; nothing else is needed for the comparison."""

    def __init__(self) -> None:
        self.events: list[tuple[str, dict]] = []
        # `send_ws` reads these: the timeout functions read `cfg`, the socket tracker sets attributes on the agent, and
        # `relay` calls `_check_cancel` on every event it does not recognise.
        self.cfg: dict = {}
        self._cancel = None
        self._steer = None
        self._resp = None
        self._last_transport = ""
        self._response_started = False

    def _on_stream(self, kind: str, data: dict) -> None:
        self.events.append((kind, data))

    def _check_cancel(self) -> None:
        return None

    def account(self, message: dict) -> None:
        return None


def _fake_wsclient(script: list[dict]):
    """The upstream WebSocket client, replaced by one that replays `script` and records what the call sent."""

    class Closed(Exception):
        pass

    class WebSocket:
        def __init__(self, url, headers, timeout=None, on_socket=None):
            self.url = url
            self.headers = headers
            self.sent: list[dict] = []
            self.steer_calls: list[str] = []
            self._frames = list(script)
            instances.append(self)

        def send_json(self, payload) -> None:
            self.sent.append(payload)

        def recv_json(self):
            if not self._frames:
                raise Closed("the script ended")
            return self._frames.pop(0)

        def close(self) -> None:
            self._frames.clear()

    instances: list = []
    return types.SimpleNamespace(WebSocket=WebSocket, Closed=Closed, instances=instances)


def _sdk_event(payload: dict) -> types.SimpleNamespace:
    """An SDK event as `Anthropic.relay` sees it: attribute access only (`event.type`, `event.delta.text`, …)."""

    def build(value):
        if isinstance(value, dict):
            return types.SimpleNamespace(**{key: build(item) for key, item in value.items()})
        if isinstance(value, list):
            return [build(item) for item in value]
        return value

    return build(payload)


def _lines(body: str) -> list[bytes]:
    # Upstream takes the transport's lines (`httpx.iter_lines`), each without its newline; splitting on `\n` and
    # keeping the `\r` (which `iter_sse` strips) reproduces exactly what a socket hands it.
    return body.encode("utf-8").split(b"\n")


def upstream_run(op: str, body: str) -> dict:
    from freehand.runtime import providers

    lines = _lines(body)
    try:
        if op == "iter_sse":
            return {"events": [[event, data] for event, data in providers.iter_sse(lines)]}
        if op == "responses":
            final = providers.read_stream(lines)
            return {
                "reply": {
                    "items": final.get("output"),
                    "usage": final.get("usage"),
                    "status": final.get("status"),
                }
            }
        if op == "chat":
            return {"reply": providers.Chat().read_stream(lines, _AgentStub())}
        if op == "anthropic_relay":
            raise RuntimeError("anthropic_relay is driven from upstream_run_case")
    except providers.StreamFailure as failure:  # the service named an error inside the stream
        return {"error": {"kind": "failure", "code": failure.code, "message": str(failure)}}
    except providers.StreamInterrupted as interrupted:
        return {"error": {"kind": "interrupted", "code": None, "message": str(interrupted)}}
    except Exception as error:  # noqa: BLE001 - surfaced as a difference, not hidden
        return {"error": {"kind": "crash", "code": type(error).__name__, "message": str(error)}}
    return {"error": {"kind": "bad-op", "code": None, "message": op}}


def upstream_run_case(case: dict) -> dict:
    """The upstream answer for one case, for the ops that need more than a body string."""

    from freehand.runtime import providers

    try:
        if case["op"] == "ws":
            fake = _fake_wsclient(case.get("frames") or [])
            original = providers._wsclient
            providers._wsclient = lambda: fake
            try:
                agent = _AgentStub()
                result = providers.Responses().send_ws(
                    agent, "http://127.0.0.1:9/v1/responses", {}, json.loads(case["body"])
                )
            finally:
                providers._wsclient = original
            sent = fake.instances[-1].sent if fake.instances else []
            return {
                "request": sent[0] if sent else None,
                "reply": {
                    "items": result.get("output"),
                    "usage": {
                        "input_tokens": (result.get("usage") or {}).get("input_tokens"),
                        "output_tokens": (result.get("usage") or {}).get("output_tokens"),
                    },
                },
                "events": [[kind, data] for kind, data in agent.events],
            }
        if case["op"] == "anthropic_relay":
            agent = _AgentStub()
            kinds: dict = {}
            for event in case.get("events") or []:
                providers.Anthropic.relay(agent, _sdk_event(event), kinds)
            return {"events": [[kind, data] for kind, data in agent.events]}
    except providers.StreamFailure as failure:
        return {"error": {"kind": "failure", "code": failure.code, "message": str(failure)}}
    except providers.StreamInterrupted as interrupted:
        return {"error": {"kind": "interrupted", "code": None, "message": str(interrupted)}}
    except Exception as error:  # noqa: BLE001
        return {"error": {"kind": "crash", "code": type(error).__name__, "message": str(error)}}
    return {"error": {"kind": "bad-op", "code": None, "message": case["op"]}}


# ---------------------------------------------------------------------------------------------------------------
# The corpus


def load_corpus() -> list[dict]:
    scenes = json.loads(SCENES.read_text(encoding="utf-8"))["scenes"]
    cases: list[dict] = []
    for name, scene in scenes.items():
        if name.startswith("responses_"):
            op = "responses"
        elif name.startswith("chat_"):
            op = "chat"
        else:
            # `anthropic_*`: upstream assembles those through the SDK's own stream objects, which this bench does not
            # drive yet (see the module note in the report).
            continue
        body = "".join(scene["chunks"])
        cases.append({"name": name, "op": op, "body": body, "split": "recorded"})
        # The same bytes, line by line, exercise the framing rules without any assembly on top.
        cases.append({"name": name + "/iter_sse", "op": "iter_sse", "body": body, "split": "recorded"})
    for case in synthetic_cases():
        cases.append({**case, "split": "recorded"})
    for case in websocket_cases():
        cases.append({**case, "split": "recorded"})
    for case in anthropic_relay_cases():
        cases.append({**case, "split": "recorded"})
    for case in load_heldout():
        cases.append({**case, "split": "heldout"})
    return cases


def load_heldout() -> list[dict]:
    """Read `parity/guard/heldout.jsonl`; a missing file means the bench runs on the recorded corpus alone."""
    if not HELDOUT.is_file():
        return []
    cases: list[dict] = []
    for number, line in enumerate(HELDOUT.read_text(encoding="utf-8").splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        try:
            case = json.loads(line)
        except json.JSONDecodeError as error:
            raise SystemExit(f"{HELDOUT}:{number}: {error}") from None
        if not isinstance(case, dict) or "name" not in case or "op" not in case:
            raise SystemExit(f"{HELDOUT}:{number}: a case needs `name` and `op`")
        if any(other["name"] == case["name"] for other in cases):
            raise SystemExit(f"{HELDOUT}:{number}: duplicate case name {case['name']!r}")
        cases.append(case)
    return cases


WS_ITEM = {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]}
WS_CALL = {
    "type": "function_call",
    "id": "call_1",
    "call_id": "call_1",
    "name": "bash",
    "arguments": '{"command":"ls"}',
}


def websocket_cases() -> list[dict]:
    """The `response.create` frame and the assembly of the frames that come back (`providers.py:389-503`)."""

    def completed(output: list, usage: dict) -> dict:
        return {
            "type": "response.completed",
            "response": {"id": "r1", "status": "completed", "usage": usage, "output": output},
        }

    text = [
        {"type": "response.created", "response": {"id": "r1", "status": "in_progress"}},
        {"type": "response.output_item.done", "output_index": 0, "item": WS_ITEM},
        completed([WS_ITEM], {"input_tokens": 3, "output_tokens": 2}),
    ]
    call = [
        {"type": "response.created", "response": {"id": "r2", "status": "in_progress"}},
        {"type": "response.output_item.done", "output_index": 0, "item": WS_CALL},
        completed([WS_CALL], {"input_tokens": 7, "output_tokens": 5}),
    ]
    steer = [
        {"type": "response.created", "response": {"id": "r3", "status": "in_progress"}},
        {"type": "response.output_item.done", "output_index": 0, "item": WS_ITEM},
        # A steer the service acknowledged although nothing was pending: both sides must ignore it and keep the reply.
        {"type": "response.steer.accepted"},
        completed([WS_ITEM], {"input_tokens": 1, "output_tokens": 1}),
    ]
    return [
        {
            "name": "ws/text",
            "op": "ws",
            "body": json.dumps({"model": "gpt-6.1", "stream": True, "input": [], "background": False}),
            "frames": text,
        },
        {
            "name": "ws/tool-call",
            "op": "ws",
            "body": json.dumps({"model": "gpt-6.1", "stream": True, "input": []}),
            "frames": call,
        },
        {
            "name": "ws/steer-accepted",
            "op": "ws",
            "body": json.dumps({"model": "gpt-6.1", "stream": True, "input": []}),
            "frames": steer,
        },
        {
            "name": "ws/error-frame",
            "op": "ws",
            "body": json.dumps({"model": "gpt-6.1", "stream": True, "input": []}),
            "frames": [{"type": "error", "code": "server_overloaded", "message": "busy"}],
        },
    ]


def anthropic_relay_cases() -> list[dict]:
    """`Anthropic.relay` (`providers.py:1370-1393`): which Responses events the display receives, and their payloads."""

    thinking_and_text = [
        {"type": "content_block_start", "index": 0, "content_block": {"type": "thinking"}},
        {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "think "}},
        {"type": "content_block_stop", "index": 0},
        {"type": "content_block_start", "index": 1, "content_block": {"type": "text"}},
        {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Hel"}},
        {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "lo"}},
        {"type": "content_block_stop", "index": 1},
        {"type": "message_stop"},
    ]
    tool_input = [
        {"type": "content_block_start", "index": 0,
         "content_block": {"type": "tool_use", "id": "tu_1", "name": "bash", "input": {}}},
        {"type": "content_block_delta", "index": 0,
         "delta": {"type": "input_json_delta", "partial_json": '{"command":'}},
        {"type": "content_block_delta", "index": 0,
         "delta": {"type": "input_json_delta", "partial_json": '"ls"}'}},
        {"type": "content_block_stop", "index": 0},
        {"type": "message_stop"},
    ]
    unknown = [
        {"type": "message_start", "message": {"id": "m1"}},
        {"type": "ping"},
        {"type": "message_stop"},
    ]
    return [
        {"name": "anthropic/thinking-then-text", "op": "anthropic_relay", "body": "", "events": thinking_and_text},
        {"name": "anthropic/tool-input", "op": "anthropic_relay", "body": "", "events": tool_input},
        {"name": "anthropic/unknown-events", "op": "anthropic_relay", "body": "", "events": unknown},
    ]


def _sse(*events: str, separator: str = "\n") -> str:
    return "".join(f"{event}{separator}{separator}" for event in events)


RESPONSES_DONE = (
    'event: response.completed\n'
    'data: {"type":"response.completed","response":{"id":"r","status":"completed",'
    '"usage":{"input_tokens":3,"output_tokens":2},"output":[{"type":"message","role":"assistant",'
    '"content":[{"type":"output_text","text":"hi"}]}]}}\n'
)

CHAT_DONE = 'data: {"id":"c","model":"m","choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}],'\
            '"usage":{"prompt_tokens":3,"completion_tokens":2}}\n\n'


def synthetic_cases() -> list[dict]:
    body_tail = RESPONSES_DONE
    return [
        # The tail frame has no blank line after it: `iter_sse` flushes it, so the reply is complete, not interrupted.
        {"name": "edge/responses-no-trailing-blank-line", "op": "responses", "body": body_tail.rstrip("\n")},
        {"name": "edge/responses-no-trailing-blank-line/iter_sse", "op": "iter_sse",
         "body": body_tail.rstrip("\n")},
        # CRLF everywhere.
        {"name": "edge/responses-crlf", "op": "responses", "body": body_tail.replace("\n", "\r\n")},
        {"name": "edge/responses-crlf/iter_sse", "op": "iter_sse", "body": body_tail.replace("\n", "\r\n")},
        # A UTF-8 BOM before the first field name.
        {"name": "edge/responses-bom", "op": "responses", "body": "\ufeff" + body_tail},
        {"name": "edge/responses-bom/iter_sse", "op": "iter_sse", "body": "\ufeff" + body_tail},
        # Keep-alive comments between frames (and inside one).
        {"name": "edge/responses-keepalive", "op": "responses",
         "body": ": keep-alive\n\n" + body_tail + ": ping\n\n"},
        # `data:` split over two lines is joined with a newline before parsing.
        {"name": "edge/responses-multiline-data", "op": "iter_sse",
         "body": 'event: response.output_text.delta\ndata: {"type":"response.output_text.delta",\ndata: "delta":"x"}\n\n'},
        # A block that is not JSON is skipped, not fatal.
        {"name": "edge/responses-bad-json", "op": "responses",
         "body": "data: {not json\n\n" + body_tail},
        {"name": "edge/responses-bad-json/iter_sse", "op": "iter_sse",
         "body": "data: {not json\n\n" + body_tail},
        # `[DONE]` ends the stream: nothing after it counts.
        {"name": "edge/responses-done-first", "op": "responses",
         "body": "data: [DONE]\n\n" + body_tail},
        # An empty body is an interruption, with upstream's exact sentence.
        {"name": "edge/responses-empty", "op": "responses", "body": ""},
        # Chat: the finish_reason in a tail frame with no blank line (the port used to call this an interruption).
        {"name": "edge/chat-no-trailing-blank-line", "op": "chat", "body": CHAT_DONE.rstrip("\n")},
        {"name": "edge/chat-no-trailing-blank-line/iter_sse", "op": "iter_sse",
         "body": CHAT_DONE.rstrip("\n")},
        {"name": "edge/chat-crlf", "op": "chat", "body": CHAT_DONE.replace("\n", "\r\n")},
        {"name": "edge/chat-keepalive", "op": "chat", "body": ": keep-alive\n\n" + CHAT_DONE},
        {"name": "edge/chat-done-marker-only", "op": "chat", "body": "data: [DONE]\n\n"},
        {"name": "edge/chat-empty", "op": "chat", "body": ""},
        {"name": "edge/chat-error-object", "op": "chat",
         "body": _sse('data: {"error":{"code":"server_overloaded","message":"busy"}}')},
        {"name": "edge/chat-no-finish", "op": "chat",
         "body": _sse('data: {"choices":[{"delta":{"content":"hi"}}]}')},
    ]


# ---------------------------------------------------------------------------------------------------------------
# Comparison


def run_rust(cases: list[dict], dump: Path) -> list[dict]:
    payload = "".join(
        json.dumps(
            {
                "op": case["op"],
                "body": case.get("body", ""),
                **({"events": case["events"]} if "events" in case else {}),
                **({"frames": case["frames"]} if "frames" in case else {}),
            },
            ensure_ascii=False,
        )
        + "\n"
        for case in cases
    )
    completed = subprocess.run(
        [str(dump)],
        input=payload.encode("utf-8"),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if completed.returncode != 0:
        raise SystemExit(f"the Rust dump failed ({completed.returncode}): {completed.stderr.decode('utf-8', 'replace')}")
    lines = [line for line in completed.stdout.decode("utf-8", "replace").splitlines() if line.strip()]
    if len(lines) != len(cases):
        raise SystemExit(f"the Rust dump answered {len(lines)} cases for {len(cases)} inputs")
    return [json.loads(line) for line in lines]


def normalise(value):
    """Ordering-insensitive, `None`-vs-missing-insensitive comparison form."""
    if isinstance(value, dict):
        return {key: normalise(item) for key, item in value.items() if item is not None}
    if isinstance(value, list):
        return [normalise(item) for item in value]
    return value


def first_difference(expected, actual, path: str = "") -> str | None:
    if isinstance(expected, dict) and isinstance(actual, dict):
        for key in sorted(set(expected) | set(actual)):
            if key not in expected:
                return f"{path}.{key}: unexpected {actual[key]!r}"
            if key not in actual:
                return f"{path}.{key}: missing (upstream {expected[key]!r})"
            found = first_difference(expected[key], actual[key], f"{path}.{key}")
            if found:
                return found
        return None
    if isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            return f"{path}: length {len(expected)} != {len(actual)}"
        for index, (left, right) in enumerate(zip(expected, actual)):
            found = first_difference(left, right, f"{path}[{index}]")
            if found:
                return found
        return None
    if expected != actual:
        return f"{path}: upstream {expected!r} != port {actual!r}"
    return None


def error_view(value: dict, ignore_message: bool) -> dict:
    error = value.get("error") or {}
    # The exception *class* is not compared (see compares); the code and, for interruptions, the sentence are.
    view = {"code": error.get("code")}
    if not ignore_message:
        view["message"] = error.get("message")
    return view


def compares(case: dict, upstream: dict, port: dict) -> str | None:
    # `iter_sse` is a sequence of `(event, data)` pairs upstream and an object per event here; compare the pairs.
    if case["op"] == "iter_sse":
        left = [list(pair) for pair in upstream.get("events", [])]
        right = [[item.get("event"), item.get("data")] for item in port.get("events", [])]
        return first_difference(left, right, "events")
    if case["op"] in ("ws", "anthropic_relay"):
        # The frames both sides sent and relayed, then the reply they assembled. `ws` compares three parts; the relay
        # op only has events.
        if "error" in upstream or "error" in port:
            return first_difference(
                normalise({"error": error_view(upstream, ignore_message=True)}),
                normalise({"error": error_view(port, ignore_message=True)}),
                "error",
            )
        difference = first_difference(normalise(upstream.get("events")), normalise(port.get("events")), "events")
        if difference:
            return difference
        if case["op"] == "ws":
            # The port observes the frame as the socket text it sent; upstream keeps the object it handed the client.
            sent = port.get("request")
            if isinstance(sent, str):
                try:
                    sent = json.loads(sent)
                except json.JSONDecodeError:
                    pass
            difference = first_difference(normalise(upstream.get("request")), normalise(sent), "request")
            if difference:
                return difference
            return first_difference(normalise(upstream.get("reply")), normalise(port.get("reply")), "reply")
        return None
    if "error" in upstream or "error" in port:
        if "error" not in upstream:
            return f"the port failed but upstream did not: {port['error']}"
        if "error" not in port:
            return f"upstream failed but the port did not: {upstream['error']}"
        # The service's code is what the retry gate reads, and it must match. The exception *class* is not compared:
        # `ModelError` keeps a status (200 for both a mid-stream failure and a cut connection) rather than upstream's
        # two classes, and `agent.py`'s retry policy treats both as stream-layer failures, so the class is not
        # behaviour anyone downstream can observe. The interruption sentence is compared when both agree it is one.
        interrupted = upstream["error"].get("kind") == "interrupted"
        left = error_view(upstream, ignore_message=not interrupted)
        right = error_view(port, ignore_message=not interrupted)
        return first_difference(normalise(left), normalise(right), "error")
    return first_difference(normalise(upstream), normalise(port))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--json", action="store_true", help="print the summary as JSON")
    parser.add_argument("--report", help="write the JSON report (summary, splits, differences) to this path")
    parser.add_argument("-v", "--verbose", action="store_true", help="print every case, not only differences")
    options = parser.parse_args(argv)

    if not (UPSTREAM / "src" / "freehand" / "runtime" / "providers.py").is_file():
        print(f"upstream runtime not found at {UPSTREAM}", file=sys.stderr)
        return 2
    sys.path.insert(0, str(UPSTREAM / "src"))
    dump = rust_dump()
    if not dump.is_file():
        print(f"Rust dump not found at {dump}; build it with: cargo build -p freehand-providers --example parity_stream",
              file=sys.stderr)
        return 2

    cases = load_corpus()
    answers = run_rust(cases, dump)
    differences = []
    expected = []
    for case, port in zip(cases, answers):
        if case["op"] in ("ws", "anthropic_relay"):
            upstream = upstream_run_case(case)
        else:
            upstream = upstream_run(case["op"], case["body"])
        difference = compares(case, upstream, port)
        if difference:
            if case["name"] in KNOWN_DIVERGENCES:
                expected.append({"case": case["name"], "difference": difference,
                                 "reason": KNOWN_DIVERGENCES[case["name"]]})
                print(f"known {case['name']} [{case['op']}]: {difference}")
            else:
                differences.append({"case": case["name"], "op": case["op"], "difference": difference})
                print(f"DIFF  {case['name']} [{case['op']}]: {difference}")
        elif options.verbose:
            print(f"ok    {case['name']} [{case['op']}]")

    split_names = sorted({case.get("split", "recorded") for case in cases})
    splits = {}
    for split in split_names:
        members = [case for case in cases if case.get("split", "recorded") == split]
        bad = {item["case"] for item in differences}
        splits[split] = {
            "cases": len(members),
            "differences": sum(1 for case in members if case["name"] in bad),
        }
    summary = {
        "cases": len(cases),
        "matched": len(cases) - len(differences) - len(expected),
        "known_divergences": len(expected),
        "differences": len(differences),
        "splits": splits,
    }
    report = {"summary": summary, "differences": differences, "known_divergences": expected}
    if options.report:
        report_path = Path(options.report)
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, indent=1, ensure_ascii=False), encoding="utf-8")
    if options.json:
        print(json.dumps(report, indent=1, ensure_ascii=False))
    else:
        held = splits.get("heldout")
        held_text = f", held-out {held['cases']} ({held['differences']} differing)" if held else ""
        print(f"{summary['matched']}/{summary['cases']} cases match upstream, "
              f"{summary['known_divergences']} registered divergence(s), "
              f"{summary['differences']} unexplained{held_text}")
    return 0 if not differences else 1


if __name__ == "__main__":
    raise SystemExit(main())
