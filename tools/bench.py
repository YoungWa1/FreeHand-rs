#!/usr/bin/env python3
"""Reproducible wall-clock and peak-memory benchmark for the Freehand binary.

What is measured (all through a loopback scripted provider, never a real API):

* `version`            — `freehand --version`, process start to exit;
* `headless_reply`     — `freehand -p "say hello"` against a scripted Responses endpoint (one model call, no tool);
* `headless_bash`      — the same with one `bash` tool call (`echo hi`) and a second model call;
* `web_start`          — `freehand web --background --json` until the one JSON line naming the URL is printed;
* `web_ping`           — one `GET /api/ping` on the running web daemon;
* `web_page`           — `GET /` (the page's first bytes) on the running web daemon;
* peak RSS for the headless run and for the web daemon, in MiB.

`--samples N` repeats every case `N` times after `--warmup` discarded runs; the report uses the median and prints the
minimum and maximum beside it. The JSON record keeps every sample.

Usage:
    python tools/bench.py [--bin PATH] [--samples 7] [--warmup 1] [--json PATH] [--label TEXT]
"""
from __future__ import annotations

import argparse
import ctypes
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def find_binary(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise SystemExit(f"no binary at {path}")
        return path
    candidates = []
    if os.environ.get("CARGO_TARGET_DIR"):
        candidates.append(Path(os.environ["CARGO_TARGET_DIR"]))
    candidates.append(ROOT / "target")
    for target in candidates:
        for profile in ("release", "debug"):
            name = "freehand.exe" if os.name == "nt" else "freehand"
            path = target / profile / name
            if path.is_file():
                return path
    raise SystemExit("no freehand binary found; pass --bin PATH or build one first")


# ---- the scripted provider -----------------------------------------------------------------------------------------

def completed_reply(text: str) -> dict:
    return {
        "id": "resp_bench",
        "object": "response",
        "status": "completed",
        "model": "gpt-bench",
        "output": [{"type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": text}]}],
        "usage": {"input_tokens": 10, "cached_tokens": 0, "output_tokens": 4, "total_tokens": 14},
    }


def bash_call_reply(command: str) -> dict:
    return {
        "id": "resp_bench_tool",
        "object": "response",
        "status": "completed",
        "model": "gpt-bench",
        "output": [{"type": "function_call", "call_id": "call_bench", "name": "bash",
                    "arguments": json.dumps({"command": command})}],
        "usage": {"input_tokens": 10, "cached_tokens": 0, "output_tokens": 4, "total_tokens": 14},
    }


class ScriptedProvider:
    """A loopback Responses endpoint: a bash call first (when `tool` is set), then a completed text reply."""

    def __init__(self, tool: bool) -> None:
        self.tool = tool
        self.requests = 0
        provider = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args) -> None:  # noqa: D401 - quiet
                return

            def do_POST(self) -> None:  # noqa: N802 - http.server naming
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length) if length else b""
                provider.requests += 1
                if provider.tool and b"function_call_output" not in body:
                    reply = bash_call_reply("echo hi")
                else:
                    reply = completed_reply("bench ok")
                payload = json.dumps(reply).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(payload)

            def do_GET(self) -> None:  # noqa: N802
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.url = f"http://127.0.0.1:{self.port}/v1"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


# ---- running a child and measuring wall time + peak RSS ------------------------------------------------------------

class RunResult:
    def __init__(self, code: int, stdout: bytes, stderr: bytes, seconds: float, peak_bytes: int | None) -> None:
        self.code = code
        self.stdout = stdout
        self.stderr = stderr
        self.seconds = seconds
        self.peak_bytes = peak_bytes


if os.name == "nt":
    class _ProcessMemoryCounters(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_uint32),
            ("PageFaultCount", ctypes.c_uint32),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    def _peak_rss_from_handle(handle: int) -> int | None:
        counters = _ProcessMemoryCounters()
        counters.cb = ctypes.sizeof(counters)
        try:
            ok = ctypes.windll.kernel32.K32GetProcessMemoryInfo(
                ctypes.c_void_p(handle), ctypes.byref(counters), counters.cb
            )
        except Exception:  # noqa: BLE001 - a missing API must not break the benchmark
            return None
        return int(counters.PeakWorkingSetSize) if ok else None

    def _peak_rss_from_pid(pid: int) -> int | None:
        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        PROCESS_VM_READ = 0x0010
        open_process = ctypes.windll.kernel32.OpenProcess
        open_process.restype = ctypes.c_void_p
        handle = open_process(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
        if not handle:
            return None
        try:
            return _peak_rss_from_handle(handle)
        finally:
            ctypes.windll.kernel32.CloseHandle(ctypes.c_void_p(handle))

    def run_measured(argv: list[str], env: dict, cwd: str, timeout: float = 120.0) -> RunResult:
        started = time.perf_counter()
        process = subprocess.Popen(argv, env=env, cwd=cwd, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            out, err = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            process.kill()
            out, err = process.communicate()
            raise RuntimeError(f"{argv[0]} timed out after {timeout}s") from None
        seconds = time.perf_counter() - started
        peak = _peak_rss_from_handle(int(process._handle))  # noqa: SLF001 - the documented way to reach the handle
        process.stdout.close()
        process.stderr.close()
        return RunResult(process.returncode, out, err, seconds, peak)

    def peak_rss_of_pid(pid: int) -> int | None:
        return _peak_rss_from_pid(pid)

else:
    def run_measured(argv: list[str], env: dict, cwd: str, timeout: float = 120.0) -> RunResult:
        out_file = tempfile.TemporaryFile()
        err_file = tempfile.TemporaryFile()
        actions = [(os.POSIX_SPAWN_DUP2, out_file.fileno(), 1), (os.POSIX_SPAWN_DUP2, err_file.fileno(), 2)]
        started = time.perf_counter()
        pid = os.posix_spawn(argv[0], argv, env, file_actions=actions)
        deadline = time.monotonic() + timeout
        while True:
            done, status, usage = os.wait4(pid, os.WNOHANG)
            if done == pid:
                break
            if time.monotonic() > deadline:
                os.kill(pid, 9)
                os.wait4(pid, 0)
                raise RuntimeError(f"{argv[0]} timed out after {timeout}s")
            time.sleep(0.002)
        seconds = time.perf_counter() - started
        code = os.waitstatus_to_exitcode(status)
        out_file.seek(0)
        err_file.seek(0)
        raw = usage.ru_maxrss
        peak = raw if sys.platform == "darwin" else raw * 1024
        return RunResult(code, out_file.read(), err_file.read(), seconds, peak)

    def peak_rss_of_pid(pid: int) -> int | None:
        try:
            status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8", errors="replace")
        except OSError:
            return None
        for line in status.splitlines():
            if line.startswith("VmHWM:"):
                return int(line.split()[1]) * 1024
        return None


def child_env(home: Path, cwd: Path) -> dict:
    env = os.environ.copy()
    env["FREEHAND_HOME"] = str(home)
    env.pop("OPENAI_API_KEY", None)
    env.pop("ANTHROPIC_API_KEY", None)
    env.pop("FREEHAND_API_KEY", None)
    env["NO_COLOR"] = "1"
    return env


# ---- the workloads -----------------------------------------------------------------------------------------------

import hashlib  # noqa: E402 - only used by the report header
import urllib.parse  # noqa: E402


def no_keys(env: dict) -> dict:
    return env


def run_headless(binary: Path, provider_url: str, tool: bool, env: dict, cwd: Path) -> RunResult:
    argv = [str(binary), "-p", "say hello", "--api-base", provider_url, "--model", "gpt-bench"]
    result = run_measured(argv, env, str(cwd))
    if result.code != 0:
        raise RuntimeError(f"headless run exited {result.code}: {result.stderr.decode('utf-8', 'replace')[-400:]}")
    if b"bench ok" not in result.stdout:
        raise RuntimeError(f"headless run did not print the scripted reply: {result.stdout[:200]!r}")
    return result


def shutdown_web(port: int, token: str, origin: str) -> None:
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}/api/shutdown", data=b"{}", method="POST",
        headers={"Authorization": f"Bearer {token}", "Origin": origin, "Content-Type": "application/json"},
    )
    try:
        urllib.request.urlopen(request, timeout=5).read()
    except Exception:  # noqa: BLE001 - the daemon may already be gone
        pass
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/api/ping", timeout=0.5).read()
        except Exception:  # noqa: BLE001 - refused means it is down
            return
        time.sleep(0.02)


def run_web(binary: Path, env: dict, cwd: Path, home: Path) -> dict:
    started = run_measured([str(binary), "web", "--background", "--json"], env, str(cwd))
    if started.code != 0:
        raise RuntimeError(f"web --background exited {started.code}: {started.stderr.decode('utf-8', 'replace')[-400:]}")
    lines = [line for line in started.stdout.decode("utf-8", "replace").splitlines() if line.strip().startswith("{")]
    if not lines:
        raise RuntimeError(f"web --background printed no JSON: {started.stdout[:200]!r}")
    url = json.loads(lines[-1])["url"]
    parts = urllib.parse.urlsplit(url)
    port = parts.port
    token = urllib.parse.parse_qs(parts.query).get("token", [""])[0]
    origin = f"http://127.0.0.1:{port}"
    headers = {"Authorization": f"Bearer {token}"}
    out: dict = {"web_start": started.seconds, "web_start_peak": started.peak_bytes}
    try:
        ping = urllib.request.Request(f"{origin}/api/ping", headers=headers)
        t0 = time.perf_counter()
        urllib.request.urlopen(ping, timeout=10).read()
        out["web_ping"] = time.perf_counter() - t0

        page = urllib.request.Request(f"{origin}/", headers=headers)
        t0 = time.perf_counter()
        with urllib.request.urlopen(page, timeout=10) as response:
            response.read(1)
        out["web_page"] = time.perf_counter() - t0

        state = json.loads((home / "web.json").read_text(encoding="utf-8"))
        out["web_daemon_peak"] = peak_rss_of_pid(int(state["pid"]))
    finally:
        shutdown_web(port, token, origin)
    return out


def sample_once(binary: Path, samples_provider: ScriptedProvider, samples_tool_provider: ScriptedProvider,
                root: Path) -> dict:
    values: dict = {}
    version = run_measured([str(binary), "--version"], os.environ.copy(), str(root))
    if version.code != 0:
        raise RuntimeError(f"--version exited {version.code}")
    values["version"] = version.seconds

    base = Path(tempfile.mkdtemp(prefix="bench-", dir=str(root)))
    try:
        (base / "h1").mkdir()
        (base / "w1").mkdir()
        env = child_env(base / "h1", base / "w1")
        reply = run_headless(binary, samples_provider.url, False, env, base / "w1")
        values["headless_reply"] = reply.seconds
        values["headless_reply_peak"] = reply.peak_bytes

        (base / "h2").mkdir()
        (base / "w2").mkdir()
        env2 = child_env(base / "h2", base / "w2")
        tool = run_headless(binary, samples_tool_provider.url, True, env2, base / "w2")
        values["headless_bash"] = tool.seconds
        values["headless_bash_peak"] = tool.peak_bytes

        (base / "h3").mkdir()
        (base / "w3").mkdir()
        env3 = child_env(base / "h3", base / "w3")
        values.update(run_web(binary, env3, base / "w3", base / "h3"))
    finally:
        shutil.rmtree(base, ignore_errors=True)
    return values


METRICS = [
    ("version", "s", "ms"),
    ("headless_reply", "s", "ms"),
    ("headless_bash", "s", "ms"),
    ("web_start", "s", "ms"),
    ("web_ping", "s", "ms"),
    ("web_page", "s", "ms"),
    ("headless_reply_peak", "bytes", "MiB"),
    ("headless_bash_peak", "bytes", "MiB"),
    ("web_daemon_peak", "bytes", "MiB"),
]


def summary(samples: list[float], kind: str) -> dict:
    clean = [value for value in samples if value is not None]
    return {"samples": clean, "n": len(clean), "median": statistics.median(clean) if clean else None,
            "min": min(clean) if clean else None, "max": max(clean) if clean else None, "unit": kind}


def format_value(value: float | None, kind: str, display: str) -> str:
    if value is None:
        return "n/a"
    if display == "ms":
        return f"{value * 1000:.1f} ms"
    return f"{value / (1024 * 1024):.1f} MiB"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--bin", help="freehand executable (default: CARGO_TARGET_DIR or target, release then debug)")
    parser.add_argument("--samples", type=int, default=7, help="measured repetitions per case (default 7)")
    parser.add_argument("--warmup", type=int, default=1, help="discarded runs before measuring (default 1)")
    parser.add_argument("--json", help="write the full record (every sample) to this path")
    parser.add_argument("--label", default="", help="free text kept in the record, e.g. the date or commit")
    args = parser.parse_args()
    if args.samples < 1:
        raise SystemExit("--samples must be at least 1")

    binary = find_binary(args.bin)
    provider = ScriptedProvider(tool=False)
    tool_provider = ScriptedProvider(tool=True)
    root = Path(tempfile.mkdtemp(prefix="freehand-bench-"))
    per_metric: dict[str, list[float]] = {name: [] for name, _, _ in METRICS}
    try:
        for index in range(args.warmup + args.samples):
            values = sample_once(binary, provider, tool_provider, root)
            if index >= args.warmup:
                for name in per_metric:
                    per_metric[name].append(values[name])
    finally:
        provider.close()
        tool_provider.close()
        shutil.rmtree(root, ignore_errors=True)

    record = {
        "label": args.label,
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "platform": platform.platform(),
        "machine": platform.machine(),
        "processor": platform.processor(),
        "python": platform.python_version(),
        "binary": str(binary),
        "binary_bytes": binary.stat().st_size,
        "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "samples_per_case": args.samples,
        "warmup": args.warmup,
        "results": {name: summary(per_metric[name], kind) for name, kind, _ in METRICS},
    }
    print(f"binary: {binary} ({record['binary_bytes']} bytes, sha256 {record['binary_sha256'][:16]}…)")
    print(f"host:   {record['platform']}")
    print(f"runs:   {args.warmup} warmup + {args.samples} measured per case\n")
    print("| workload | median | min | max | unit |")
    print("|---|---:|---:|---:|---|")
    for name, _, display in METRICS:
        result = record["results"][name]
        print(f"| {name} | {format_value(result['median'], result['unit'], display)} | "
              f"{format_value(result['min'], result['unit'], display)} | "
              f"{format_value(result['max'], result['unit'], display)} | {display} |")
    if args.json:
        target = Path(args.json)
        target.write_text(json.dumps(record, indent=2), encoding="utf-8")
        print(f"\nrecord: {target}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
