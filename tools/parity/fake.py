"""The only model API these cases contact: a scripted, offline Chat Completions SSE server.

Same wire shape as the upstream test double (``tests/fake_providers.py`` ``FakeChat``): every POST to
``/v1/chat/completions`` consumes the next script entry. Entries are JSON objects:

    {"content": "text"}                       a text reply
    {"content": "", "tool_calls": [["bash", {...}]]}
    {"error": {"status": 400, "body": {...}}}  an HTTP error instead of a stream

No real provider is reachable from here: the base URL the CLIs are given points at this thread.
"""
from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

DEFAULT_USAGE = {
    "prompt_tokens": 1234,
    "completion_tokens": 56,
    "prompt_tokens_details": {"cached_tokens": 1000},
    "completion_tokens_details": {"reasoning_tokens": 7},
}


def sse_body(chunks: list[Any], done: bool = True) -> bytes:
    out = bytearray()
    for chunk in chunks:
        payload = chunk if isinstance(chunk, str) else json.dumps(chunk)
        out += f"data: {payload}\n\n".encode()
    if done:
        out += b"data: [DONE]\n\n"
    return bytes(out)


def _chunks(entry: dict[str, Any], index: int, model: str, usage: dict[str, Any]) -> list[Any]:
    chunks: list[Any] = []
    if entry.get("reasoning"):
        chunks.append({"choices": [{"index": 0, "delta": {"reasoning_content": entry["reasoning"]}}]})
    if entry.get("content"):
        chunks.append({"choices": [{"index": 0, "delta": {"role": "assistant", "content": entry["content"]}}]})
    for n, call in enumerate(entry.get("tool_calls") or []):
        name, args = call[0], call[1]
        raw = json.dumps(args)
        chunks.append({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": n, "id": f"call_{index}_{n}", "type": "function",
             "function": {"name": name, "arguments": raw[:5]}}]}}]})
        chunks.append({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": n, "function": {"arguments": raw[5:]}}]}}]})
    finish = "tool_calls" if entry.get("tool_calls") else "stop"
    chunks.append({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})
    chunks.append({"choices": [], "usage": usage, "model": model})
    return chunks


class FakeProvider:
    """`url` is the value the CLI receives as `--api-base` (it already carries the /v1 suffix)."""

    def __init__(self, script: list[dict[str, Any]], usage: dict[str, Any] | None = None) -> None:
        self.script = list(script)
        self.usage = usage or DEFAULT_USAGE
        self.requests: list[dict[str, Any]] = []
        self.responses: list[bytes] = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args: Any) -> None:
                pass

            def do_GET(self) -> None:  # noqa: N802 - http.server spelling
                """The model list of an OpenAI-compatible service; `GET /api/models` discovers through it."""
                if self.path.split("?", 1)[0].rstrip("/").endswith("/models"):
                    payload = json.dumps({"data": [
                        {"id": "parity-model", "name": "Parity Model", "context_window": 128000},
                        {"id": "parity-mini", "name": "Parity Mini", "context_window": 64000},
                    ]}).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                    return
                payload = b'{"error": "not found"}'
                self.send_response(404)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def do_POST(self) -> None:  # noqa: N802 - http.server spelling
                length = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(length) or b"{}")
                index = len(server.requests)
                server.requests.append(body)
                entry = server.script[index] if index < len(server.script) else {"content": "script exhausted"}
                if "error" in entry:
                    error = entry["error"]
                    payload = json.dumps(error.get("body", {"error": {"message": "scripted failure"}})).encode()
                    self.send_response(int(error.get("status", 500)))
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(payload)))
                    self.end_headers()
                    self.wfile.write(payload)
                    return
                payload = sse_body(_chunks(entry, index, str(body.get("model")), server.usage))
                server.responses.append(payload)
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

    def __enter__(self) -> "FakeProvider":
        self._thread.start()
        return self

    def __exit__(self, *exc: Any) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self._thread.join(timeout=5)


# A deterministic stdio MCP server; its line-delimited JSON framing is the one the upstream test double uses.
FAKE_MCP = r'''import json, sys

def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    m = json.loads(line)
    method = m.get("method")
    params = m.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": params.get("protocolVersion"),
              "capabilities": {"tools": {}}, "serverInfo": {"name": "parity-fake", "version": "1"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"tools": [
            {"name": "echo", "description": "Say it back.", "inputSchema": {
                "type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
            {"name": "fail", "description": "Always fails."}]}})
    elif method == "tools/call":
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "echo":
            send({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [
                {"type": "text", "text": "echo: " + str(args.get("text"))}]}})
        elif name == "fail":
            send({"jsonrpc": "2.0", "id": m["id"], "result": {"isError": True, "content": [
                {"type": "text", "text": "it broke"}]}})
        else:
            send({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32602,
                  "message": "Unknown tool: " + str(name)}})
'''
