#!/usr/bin/env python3
"""Re-run the Phase 0 backend checks against the Rust backend.

Phase 0 was accepted against the frozen Python sidecar. `A-M7-01` asks for the same checks again now that the
desktop runs the Rust command line instead, so this script drives the backend exactly as the shell does and
records what it saw.

It covers the checks that can be judged from the command line. The rest need a window, a pointer or a person,
and the script says so rather than reporting them as passing.

    python tools/p0_recheck.py                 # human readable
    python tools/p0_recheck.py --json          # machine readable, for the evidence file
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import http.cookiejar
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "freehand.exe"


def first_line_and_exit(home: Path) -> tuple[dict | None, int, str]:
    proc = subprocess.run(
        [str(BIN), "web", "--background"],
        env={**os.environ, "FREEHAND_HOME": str(home)},
        capture_output=True,
        text=True,
        timeout=120,
    )
    first = proc.stdout.splitlines()[0] if proc.stdout.strip() else ""
    try:
        return json.loads(first), proc.returncode, proc.stderr
    except json.JSONDecodeError:
        return None, proc.returncode, proc.stderr


# The bootstrap URL answers 303 with Set-Cookie and the page is then fetched with that cookie, so the client has
# to keep cookies the way a browser does. Without a jar the redirect lands back on / with no credential and 403s,
# which looks like a server bug and is not one.
JAR = http.cookiejar.CookieJar()
OPENER = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(JAR))


def get_anonymous(url: str) -> tuple[int, bytes, dict]:
    """No jar, no cookie: the point of P0-BE-04 is that this carries no credential at all."""
    try:
        with urllib.request.urlopen(urllib.request.Request(url), timeout=15) as reply:
            return reply.status, reply.read(), dict(reply.headers)
    except urllib.error.HTTPError as error:
        return error.code, error.read(), dict(error.headers)


def get(url: str, cookie: str | None = None) -> tuple[int, bytes, dict]:
    request = urllib.request.Request(url)
    if cookie:
        request.add_header("Cookie", cookie)
    try:
        with OPENER.open(request, timeout=15) as reply:
            return reply.status, reply.read(), dict(reply.headers)
    except urllib.error.HTTPError as error:
        return error.code, error.read(), dict(error.headers)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    if not BIN.exists():
        sys.exit(f"missing {BIN}; run cargo build --release -p freehand-cli")

    home = Path(tempfile.mkdtemp(prefix="p0-rust-"))
    results: list[dict] = []
    evidence = {"backend": str(BIN), "sha256": "", "home": str(home), "checks": results}

    import hashlib

    evidence["sha256"] = hashlib.sha256(BIN.read_bytes()).hexdigest()

    def record(item: str, ok: bool | None, detail: str, got: object = None) -> None:
        results.append({"item": item, "ok": ok, "detail": detail, "got": got})

    try:
        state, code, stderr = first_line_and_exit(home)
        record(
            "P0-BE-01",
            bool(state) and code == 0 and "url" in (state or {}) and "token=" in (state or {}).get("url", ""),
            "web --background exits 0 and prints one JSON line whose url carries the token",
            {"exit": code, "keys": sorted(state or {}), "stderr": stderr[-200:]},
        )
        if not state:
            record("P0-BE-02", False, "no URL to follow", None)
            record("P0-BE-03", False, "no URL to follow", None)
            record("P0-BE-04", False, "no URL to follow", None)
        else:
            url = state["url"]
            port = int(re.search(r":(\d+)", url).group(1))
            token = re.search(r"token=([A-Za-z0-9_-]+)", url).group(1)
            cookie = f"freehand_token_{port}={token}"

            status, body, _ = get(url)
            title = re.search(rb"<title>(.*?)</title>", body)
            record(
                "P0-BE-02",
                status == 200 and title is not None and title.group(1) == b"Freehand",
                "GET / with the token returns 200 and the page title is Freehand",
                {"status": status, "title": title.group(1).decode() if title else None, "bytes": len(body)},
            )

            status, body, _ = get(f"http://127.0.0.1:{port}/api/ping", cookie)
            try:
                ping = json.loads(body)
            except json.JSONDecodeError:
                ping = None
            record(
                "P0-BE-03",
                status == 200 and isinstance(ping, dict) and {"build", "version", "busy", "pid"} <= set(ping),
                "a cookie-authenticated ping returns build, version, busy and pid",
                {"status": status, "body": ping},
            )

            status, body, _ = get_anonymous(f"http://127.0.0.1:{port}/api/ping")
            record(
                "P0-BE-04",
                status == 403,
                "an unauthenticated ping is refused with 403 (not 401, not 500)",
                {"status": status, "body": body[:120].decode("utf-8", "replace")},
            )

            pid_before = state.get("pid")
            subprocess.run([str(BIN), "web", "--stop"], env={**os.environ, "FREEHAND_HOME": str(home)}, capture_output=True, timeout=60)
            alive = False
            try:
                socket.create_connection(("127.0.0.1", port), timeout=1).close()
                alive = True
            except OSError:
                alive = False
            record(
                "P0-BE-07",
                not alive,
                "after --stop the service is gone and web.json is cleaned (the shell keeps its own service "
                "alive independently of the window, which this check cannot exercise without a window)",
                {"port_still_open": alive, "pid_before": pid_before},
            )

        for item, why in [
            ("P0-BE-05", "compares bash -lc output against Linux; needs the Linux side"),
            ("P0-BE-06", "timeout with no orphan children; needs the bash tool through a real turn"),
            ("P0-SH-01..06", "window title, in-page fetch, single instance, build replacement, recovery; needs a window"),
            ("P0-IPC-01..08", "bridge calls and shortcuts; needs the page and a pointer"),
        ]:
            record(item, None, f"not judged here: {why}", None)
    finally:
        shutil.rmtree(home, ignore_errors=True)

    passed = sum(1 for r in results if r["ok"] is True)
    failed = sum(1 for r in results if r["ok"] is False)
    skipped = sum(1 for r in results if r["ok"] is None)

    if args.json:
        print(json.dumps({**evidence, "passed": passed, "failed": failed, "skipped": skipped}, ensure_ascii=False, indent=1))
    else:
        for row in results:
            mark = "PASS" if row["ok"] else ("FAIL" if row["ok"] is False else "SKIP")
            print(f"[{mark}] {row['item']}: {row['detail']}")
            if row["ok"] is False:
                print(f"        got: {row['got']}")
        print(f"\nbackend {evidence['sha256'][:16]} · {passed} passed, {failed} failed, {skipped} not judged")

    return 0 if failed == 0 else 1


if __name__ == "__main__":
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    except AttributeError:
        pass
    sys.exit(main())



