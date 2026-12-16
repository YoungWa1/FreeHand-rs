#!/usr/bin/env python3
"""R1 probe: does a remote loopback page get IPC in a Tauri v2 shell?

Serves one page that calls `window.__TAURI__.core.invoke("ping")` and reports the answer back to
`/report`. Prints the port on the first stdout line so the shell can navigate to it.

Verdict is written to the file named by --out:
  ipc-ok           the command ran and returned "pong" through the remote origin
  ipc-missing      no window.__TAURI__ at all (API not injected for this origin)
  ipc-denied       invoke threw (capability / remote urls rejected)
  no-answer        20s passed without a report
"""
from __future__ import annotations

import argparse
import http.server
import json
import socketserver
import sys
import threading
import time
from pathlib import Path

PAGE = """<!doctype html>
<html><head><meta charset="utf-8"><title>R1 probe</title></head>
<body><h1>R1 probe</h1><pre id="out">running…</pre>
<script>
  const out = document.getElementById("out");
  function report(kind, detail) {
    return fetch("/report", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ kind, detail })
    });
  }
  (async () => {
    const api = window.__TAURI__;
    if (!api || !api.core) { out.textContent = "ipc-missing"; await report("ipc-missing", "no __TAURI__"); return; }
    try {
      const answer = await api.core.invoke("ping");
      out.textContent = "ipc-ok: " + answer;
      await report("ipc-ok", String(answer));
    } catch (e) {
      out.textContent = "ipc-denied: " + e;
      await report("ipc-denied", String(e));
    }
  })();
</script></body></html>
"""


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):  # quiet
        pass

    def do_GET(self):
        body = PAGE.encode()
        self.send_response(200)
        self.send_header("content-type", "text/html; charset=utf-8")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(length) if length else b"{}"
        try:
            data = json.loads(raw)
        except ValueError:
            data = {"kind": "bad-json", "detail": raw.decode("utf-8", "replace")}
        Path(self.server.out_path).write_text(json.dumps(data), encoding="utf-8")
        self.send_response(204)
        self.end_headers()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="r1-report.json")
    ap.add_argument("--timeout", type=float, default=20.0)
    args = ap.parse_args()

    with socketserver.TCPServer(("127.0.0.1", 0), Handler) as httpd:
        httpd.out_path = args.out
        port = httpd.server_address[1]
        print(port, flush=True)
        t = threading.Thread(target=httpd.serve_forever, daemon=True)
        t.start()
        deadline = time.time() + args.timeout
        while time.time() < deadline:
            if Path(args.out).exists():
                return 0
            time.sleep(0.2)
        Path(args.out).write_text(json.dumps({"kind": "no-answer", "detail": ""}), encoding="utf-8")
        return 0


if __name__ == "__main__":
    sys.exit(main())
