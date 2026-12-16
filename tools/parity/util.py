"""Process, filesystem and HTTP helpers shared by the four suites."""
from __future__ import annotations

import hashlib
import http.client
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path
from typing import Any

TEXT_SUFFIXES = {".json", ".jsonl", ".md", ".txt", ".log", ".toml", ".yaml", ".yml", ".html", ".css", ".js"}
KEY_ENV = "PARITY_FAKE_KEY"


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def stable_json(value: Any) -> str:
    return json.dumps(value, indent=1, ensure_ascii=False, sort_keys=True) + "\n"


def write_json(path: Path, value: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(stable_json(value), encoding="utf-8")


def temp_root(tag: str) -> Path:
    return Path(tempfile.mkdtemp(prefix=f"fh-parity-{tag}-"))


def rmtree(path: Path) -> None:
    """Remove a tree, tolerating the moment a just-stopped server still holds a log file open."""
    for attempt in range(40):
        try:
            shutil.rmtree(path)
            return
        except FileNotFoundError:
            return
        except (PermissionError, OSError):
            if attempt == 39:
                return
            time.sleep(0.25)


def clean_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    """The environment both sides run under: no real API keys, no per-side differences."""
    env = dict(os.environ)
    for name in list(env):
        upper = name.upper()
        if "API_KEY" in upper or upper.endswith("_TOKEN") or "SECRET" in upper:
            env.pop(name, None)
    env.pop("FREEHAND_HOME", None)
    env.pop("FREEHAND_SESSION", None)
    env.pop("OPENAI_BASE_URL", None)
    # Keep the scratch tree out of the checkout it happens to live in: the task context gains a `git repository:`
    # line otherwise (and with it a different token/char count), so the same case would diff by where it is run.
    ceiling = os.environ.get("PARITY_GIT_CEILING")
    if ceiling:
        env["GIT_CEILING_DIRECTORIES"] = ceiling
    else:
        env.pop("GIT_CEILING_DIRECTORIES", None)
    env["PARITY_FAKE_KEY"] = "parity-not-a-real-key"
    # Upstream Python on a Windows console writes cp936 by default; its UTF-8 bytes are what the port writes and
    # what the model sees, so both sides are run with UTF-8 stdio.
    env["PYTHONUTF8"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    if extra:
        env.update(extra)
    return env


def executable(prefix: list[str]) -> list[str]:
    return list(prefix)


def run(prefix: list[str], args: list[str], cwd: Path, env: dict[str, str],
        stdin: str | None = None, timeout: float = 240.0) -> dict[str, Any]:
    """Run one side; capture raw bytes, decoded text and the exit code."""
    argv = [*prefix, *args]
    started = time.monotonic()
    try:
        proc = subprocess.run(argv, cwd=str(cwd), env=env, input=None if stdin is None else stdin.encode(),
                              capture_output=True, timeout=timeout)
        timed_out = False
    except subprocess.TimeoutExpired as exc:
        return {
            "argv": args, "exit": None, "timed_out": True,
            "stdout": force_text(exc.stdout), "stderr": force_text(exc.stderr),
            "duration_s": round(time.monotonic() - started, 3),
        }
    raw_out = proc.stdout or b""
    raw_err = proc.stderr or b""
    return {
        "argv": args,
        "exit": proc.returncode,
        "timed_out": timed_out,
        "stdout": raw_out.decode("utf-8", "replace"),
        "stderr": raw_err.decode("utf-8", "replace"),
        "stdout_sha": sha256(raw_out),
        "stderr_sha": sha256(raw_err),
        "duration_s": round(time.monotonic() - started, 3),
    }


def force_text(value: bytes | str | None) -> str:
    if value is None:
        return ""
    return value.decode("utf-8", "replace") if isinstance(value, bytes) else value


def copy_tree(src: Path, dst: Path, replacements: dict[str, str] | None = None) -> None:
    """Copy a fixture tree; text files get the absolute paths of the build root rewritten for the run root.

    File mtimes are preserved. They are part of what the upstream code reads (``sessions list --all`` orders by
    the session's last-message time and falls back to ``meta.json``'s mtime), and the copy order is alphabetical
    over paths, which is not the order the sessions were created in when their ids share a second.
    """
    replacements = replacements or {}
    if not src.exists():
        return
    for path in sorted(src.rglob("*")):
        relative = path.relative_to(src)
        target = dst / relative
        if path.is_dir():
            target.mkdir(parents=True, exist_ok=True)
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        data = path.read_bytes()
        if replacements and path.suffix in TEXT_SUFFIXES:
            text = data.decode("utf-8", "surrogateescape")
            for old, new in replacements.items():
                text = text.replace(old, new)
                text = text.replace(old.replace("\\", "/"), new.replace("\\", "/"))
            data = text.encode("utf-8", "surrogateescape")
        target.write_bytes(data)
        try:
            stat = path.stat()
            os.utime(target, (stat.st_atime, stat.st_mtime))
        except OSError:
            pass


def newest_session(home: Path) -> Path | None:
    sessions = home / "sessions"
    if not sessions.is_dir():
        return None
    found = [p for p in sessions.iterdir() if p.is_dir()]
    if not found:
        return None
    return max(found, key=lambda p: p.stat().st_mtime)


def find_session_by_prefix(home: Path, prefix: str) -> Path | None:
    sessions = home / "sessions"
    if not sessions.is_dir():
        return None
    hits = [p for p in sessions.iterdir() if p.is_dir() and p.name.startswith(prefix)]
    return hits[0] if len(hits) == 1 else None


# -- HTTP -----------------------------------------------------------------------------------------------
class HttpResult:
    def __init__(self, status: int, headers: list[tuple[str, str]], body: bytes) -> None:
        self.status = status
        self.headers = headers
        self.body = body

    def header_map(self) -> dict[str, list[str]]:
        out: dict[str, list[str]] = {}
        for name, value in self.headers:
            out.setdefault(name.lower(), []).append(value)
        return out


def http_request(port: int, method: str, path: str, token: str | None, body: bytes | None = None,
                 headers: dict[str, str] | None = None, timeout: float = 20.0) -> HttpResult:
    """Minimal HTTP/1.1 client: one request per connection (the servers close SSE themselves)."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    sent: dict[str, str] = {"Host": f"127.0.0.1:{port}"}
    if token:
        # 0.1.4: the page keeps the token in this origin's storage and sends Bearer; cookies are no longer read.
        sent["Authorization"] = f"Bearer {token}"
    if body is not None:
        sent["Content-Type"] = "application/json"
    if headers:
        sent.update(headers)
    try:
        conn.request(method, path, body=body, headers=sent)
        response = conn.getresponse()
        payload = response.read()
        return HttpResult(response.status, list(response.getheaders()), payload)
    finally:
        conn.close()


def sse_open(port: int, path: str, token: str | None, headers: dict[str, str] | None = None,
             timeout: float = 8.0) -> tuple[int, list[tuple[str, str]], list[dict[str, Any]]]:
    """Read the first few SSE frames, then hang up. Used for the hello frame / heartbeat shape."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    sent: dict[str, str] = {"Host": f"127.0.0.1:{port}"}
    if token:
        sent["Authorization"] = f"Bearer {token}"
    if headers:
        sent.update(headers)
    frames: list[dict[str, Any]] = []
    try:
        conn.request("GET", path, headers=sent)
        response = conn.getresponse()
        head = list(response.getheaders())
        buffer = ""
        deadline = time.monotonic() + 2.5
        while time.monotonic() < deadline:
            chunk = response.read1(4096) if hasattr(response, "read1") else response.read(4096)
            if not chunk:
                break
            buffer += chunk.decode("utf-8", "replace")
            while "\n\n" in buffer:
                block, buffer = buffer.split("\n\n", 1)
                frames.append(parse_sse_block(block))
                if len(frames) >= 3:
                    return response.status, head, frames
        return response.status, head, frames
    finally:
        conn.close()


def parse_sse_block(block: str) -> dict[str, Any]:
    event: dict[str, Any] = {"raw": block}
    data_lines: list[str] = []
    for line in block.split("\n"):
        if not line or line.startswith(":"):
            event.setdefault("comments", []).append(line[1:].strip()) if line.startswith(":") else None
            continue
        name, _, value = line.partition(":")
        value = value[1:] if value.startswith(" ") else value
        if name == "data":
            data_lines.append(value)
        else:
            event[name] = value
    if data_lines:
        joined = "\n".join(data_lines)
        try:
            event["data"] = json.loads(joined)
        except ValueError:
            event["data"] = joined
    return event


def wait_listening(port: int, timeout: float = 20.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=1.0)
        try:
            conn.request("GET", "/api/ping")
            conn.getresponse().read()
            return
        except OSError:
            time.sleep(0.05)
        finally:
            conn.close()
    raise TimeoutError(f"nothing listening on 127.0.0.1:{port} after {timeout}s")


_PORT_IN_URL = re.compile(r"127\.0\.0\.1:(\d+)")


def background_server(prefix: list[str], args: list[str], cwd: Path, env: dict[str, str],
                      timeout: float = 120.0) -> dict[str, Any]:
    """`freehand web --background`: parse the one JSON line it prints, keep the pid from the state file."""
    result = run(prefix, args, cwd, env, timeout=timeout)
    if result["exit"] != 0:
        raise RuntimeError(f"web --background failed on {prefix[0]}: {result['stderr'][-2000:]}")
    line = ""
    for candidate in result["stdout"].splitlines():
        candidate = candidate.strip()
        if candidate.startswith("{") and '"url"' in candidate:
            line = candidate
    if not line:
        raise RuntimeError(f"web --background printed no address: {result['stdout'][-1000:]}")
    state = json.loads(line)
    port = int(_PORT_IN_URL.search(state["url"]).group(1))
    token = re.search(r"[?&]token=([^&\s]+)", state["url"])
    return {"state": state, "port": port, "token": token.group(1) if token else "",
            "stdout": result["stdout"], "stderr": result["stderr"]}


def stop_server(port: int, token: str, home: Path, pid: int | None = None) -> str:
    """POST /api/shutdown (daemon mode); wait until the process is gone; fall back to a pid kill."""
    note = "shutdown"
    try:
        http_request(port, "POST", "/api/shutdown", token, body=b"{}", timeout=5.0)
    except OSError:
        note = "shutdown connection dropped"
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if not _port_open(port):
            return note
        time.sleep(0.1)
    if pid:
        subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True)
        note += " + taskkill"
    else:
        state_pid = _state_pid(home)
        if state_pid:
            subprocess.run(["taskkill", "/PID", str(state_pid), "/T", "/F"], capture_output=True)
            note += " + taskkill(state)"
    time.sleep(0.5)
    return note


def start_daemon_server(prefix: list[str], work: Path, env: dict[str, str],
                        timeout: float = 90.0) -> dict[str, Any]:
    """Start ``<prefix> web --daemon`` directly and wait for its ``web.json``.

    ``web --background`` is unusable for the upstream side here: it re-launches itself as
    ``[sys.executable, "-m", "freehand", "web", "--daemon"]``, and a child of the embeddable interpreter this
    machine provides cannot import the package (``._pth`` ignores PYTHONPATH). ``web --daemon`` is the very
    process that background mode spawns — same ``daemon.serve`` path, same ``build`` id in ``/api/ping``, same
    ``web.json`` and ``/api/shutdown`` — so the benchmark starts it itself instead.
    """
    home = Path(env["FREEHAND_HOME"])
    state_path = home / "web.json"
    try:
        state_path.unlink()
    except OSError:
        pass
    process = subprocess.Popen([*prefix, "web", "--daemon"], cwd=str(work), env=env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process.poll() is not None:
            break
        state: dict[str, Any] | None = None
        try:
            loaded = json.loads(state_path.read_text(encoding="utf-8"))
            state = loaded if isinstance(loaded, dict) and loaded.get("url") else None
        except (OSError, ValueError):
            state = None
        if state is not None:
            port = int(_PORT_IN_URL.search(state["url"]).group(1))
            try:
                wait_listening(port, timeout=5.0)
            except TimeoutError:
                time.sleep(0.1)
                continue
            token = re.search(r"[?&]token=([^&\s]+)", state["url"])
            return {"state": state, "port": port, "token": token.group(1) if token else "",
                    "stdout": "", "stderr": "", "process": process, "home": home}
        time.sleep(0.1)
    _kill_process_tree(process)
    raise RuntimeError(f"web --daemon did not publish an address (prefix {prefix[0]})")


def stop_daemon_server(server: dict[str, Any]) -> str:
    """POST /api/shutdown, then make sure the process itself is gone."""
    note = stop_server(server["port"], server["token"], server.get("home") or Path.cwd())
    process = server.get("process")
    if process is not None:
        try:
            process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            _kill_process_tree(process)
    return note


def _kill_process_tree(process: subprocess.Popen[Any]) -> None:
    subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True)
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        try:
            process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            pass


def _port_open(port: int) -> bool:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=0.5)
    try:
        conn.request("GET", "/api/ping")
        conn.getresponse().read()
        return True
    except OSError:
        return False
    finally:
        conn.close()


def _state_pid(home: Path) -> int | None:
    try:
        return int(json.loads((home / "web.json").read_text(encoding="utf-8"))["pid"])
    except (OSError, ValueError, KeyError, TypeError):
        return None
