"""A scripted, offline Chat Completions SSE server for the M3 headless parity fixture.

This is the same shape as the upstream test double (`FreeHand/tests/fake_providers.py` `FakeChat`): every POST to
`/v1/chat/completions` consumes the next entry of a script and answers with a fixed SSE stream. Two things are added
because the golden fixture needs evidence rather than just a passing test:

* every response body is written out byte for byte (`record/turn-N.response.sse`), so the Rust side replays the exact
  bytes Python saw instead of a re-rendering of the same script;
* every request body and header set is recorded (`record/turn-N.request.json`).

The script entry shapes are the ones `FakeChat` documents: `{"content": str, "tool_calls": [[name, args], ...]}` or
`("error", status, payload)`.
"""
from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any


def _chunks(entry: dict[str, Any], index: int, model: str, usage: dict[str, Any]) -> list[Any]:
    """The streamed increments for one scripted reply, in the order `FakeChat` emits them."""
    chunks: list[Any] = []
    if entry.get("content"):
        chunks.append({"choices": [{"index": 0, "delta": {"role": "assistant", "content": entry["content"]}}]})
    for n, call in enumerate(entry.get("tool_calls") or []):
        name, args = call[0], call[1]
        raw = json.dumps(args)
        chunks.append({
            "choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": n, "id": f"call_{index}_{n}", "type": "function",
                 "function": {"name": name, "arguments": raw[:5]}}]}}]
        })
        chunks.append({
            "choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": n, "function": {"arguments": raw[5:]}}]}}]
        })
    finish = "tool_calls" if entry.get("tool_calls") else "stop"
    chunks.append({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})
    chunks.append({"choices": [], "usage": usage, "model": model})
    return chunks


def sse_body(chunks: list[Any], done: bool = True) -> bytes:
    """`text/event-stream` bytes: one `data:` line per payload, a blank line after each, `[DONE]` last."""
    out = bytearray()
    for chunk in chunks:
        payload = chunk if isinstance(chunk, str) else json.dumps(chunk)
        out += f"data: {payload}\n\n".encode()
    if done:
        out += b"data: [DONE]\n\n"
    return bytes(out)


DEFAULT_USAGE = {
    "prompt_tokens": 1234,
    "completion_tokens": 56,
    "prompt_tokens_details": {"cached_tokens": 1000},
    "completion_tokens_details": {"reasoning_tokens": 7},
}


class FakeChat:
    """A `ThreadingHTTPServer` on `127.0.0.1:0`; `url` is its base (`http://127.0.0.1:<port>/v1`)."""

    def __init__(self, script: list[dict[str, Any]], record_dir: Path | None = None,
                 usage: dict[str, Any] | None = None) -> None:
        self.script = list(script)
        self.usage = usage or DEFAULT_USAGE
        self.record_dir = record_dir
        self.requests: list[dict[str, Any]] = []
        self.headers: list[dict[str, str]] = []
        self.responses: list[bytes] = []
        if record_dir is not None:
            record_dir.mkdir(parents=True, exist_ok=True)
        server = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args: Any) -> None:  # keep the test output clean
                pass

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(length) or b"{}")
                index = len(server.requests)
                server.requests.append(body)
                server.headers.append({k.lower(): v for k, v in self.headers.items()})
                entry = server.script[index] if index < len(server.script) else {"content": "script exhausted"}
                payload = sse_body(_chunks(entry, index, str(body.get("model")), server.usage))
                server.responses.append(payload)
                if server.record_dir is not None:
                    (server.record_dir / f"turn-{index + 1}.request.json").write_text(
                        json.dumps({"path": self.path, "headers": server.headers[-1], "body": body},
                                   indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
                    (server.record_dir / f"turn-{index + 1}.response.sse").write_bytes(payload)
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                self.wfile.flush()

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.httpd.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}/v1"
        self._thread = threading.Thread(target=self.httpd.serve_forever, kwargs={"poll_interval": 0.01},
                                        daemon=True)

    def __enter__(self) -> "FakeChat":
        self._thread.start()
        return self

    def __exit__(self, *exc: Any) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self._thread.join(timeout=5)
