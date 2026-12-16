"""docs/11 §2 normalisation: N1-N7, plus the artefacts of running *two different runtimes on one host*.

One platform artefact is handled separately and is not an extra rule on content: Python text-mode writes on
Windows turn every ``\\n`` into ``\\r\\n`` (stdout, ``result.md``, ``task.md``), while the Rust side writes the
bytes the specification states. The M3 fixture documents the same artefact (``record/*.on-disk``), so every text
compared here is first decoded with universal newlines. That is also why the caller can hand in ``bytes``.

Beyond N1-N7 the comparison has to ignore values that cannot be equal *by construction*, never values the port
could get wrong:

* the ``(win32, Python 3.13.x)`` / ``(win32, Rust ...)`` runtime tag ``doctor`` prints — the two runtimes are the
  point of the harness, so their product names and versions are not comparable here;
* the per-build fingerprint (``build`` in ``/api/ping`` and ``/api/workbench/health``) — each side hashes its own
  build, and the hash changes with every compile;
* absolute Python interpreter paths (doctor/MCP ``target``, ``task.md``'s MCP hint) — the fixture records the
  interpreter that ran ``fixtures.build``, which differs between machines and between invocations;
* the ``git repository: ...`` line the task context gains when the scratch work dir happens to live inside a git
  checkout (the upstream expectations were recorded outside one) — it is a property of where the harness runs,
  not of the port;
* host metrics a case cannot control (``disk_free``, ``ui_bytes``, ``doctor``'s disk sizes, PIDs, the line numbers
  of ``<frozen ...>`` frames in a Python traceback) and the byte count of a crashed tool's result (its text is
  the host's, pid width included) — the baseline has to stay valid when the harness is re-run.
"""
from __future__ import annotations

import json
import re
from typing import Any

_SESSION_DIR = re.compile(r"(?:(?<=<HOME>)|(?<=<HOME>/))[\\/]sessions[\\/][^\\/\s\"']+")
_SESSION_ID = re.compile(r"\b\d{8}-\d{6}-[0-9a-f]{6}\b")
_UUID = re.compile(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
_HEX32 = re.compile(r"\b[0-9a-f]{32}\b")
_ISO = re.compile(r"\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?")
_DATE = re.compile(r"\b\d{4}-\d{2}-\d{2}\b")
_CLOCK = re.compile(r"\b\d{2}:\d{2}:\d{2}\b|\b\d{2}:\d{2}\b")
# HTTP `Date` headers: the weekday and day move every run while the header remains the same artefact.
_HTTP_DATE = re.compile(
    r"(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), \d{2} "
    r"(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) \d{4} \d{2}:\d{2}:\d{2} GMT"
)
_EPOCH = re.compile(r"\b1[6-9]\d{8}(?:\.\d+)?\b")
_DURATION = re.compile(r"\b\d+(?:\.\d+)?\s?(?:ms|s|min|h)\b")
_HOST_PORT = re.compile(r"\b((?:127\.0\.0\.1|localhost|\[::1\])):\d+\b")
_TOKEN = re.compile(r"(token=)[A-Za-z0-9_\-]{8,}")
# A read-only preview document URL: `http://127.0.0.1:<port>/<secrets token_urlsafe(24)>/<name>`. The port is
# N5's business and both the port and the grant are minted per server start, so the whole origin+grant is volatile.
_PREVIEW_URL = re.compile(r"https?://127\.0\.0\.1:(?:\d+|<PORT>)/[A-Za-z0-9_-]{16,}/")
_PID_JSON = re.compile(r'("pid"\s*:\s*)\d+')
_PID_TEXT = re.compile(r"\bpid[=: ]+\d+", re.IGNORECASE)
# A pid inside a message (cygwin prints `bash (16460) C:\...`): digits only, in parentheses, after a word.
_PID_PAREN = re.compile(r"(?<=[A-Za-z0-9] )\(\d{2,}\)")
# `doctor` line 1: the runtime that produced the report. Python vs Rust is the harness's subject, not a diff.
_RUNTIME_TAG = re.compile(r"\((win32|linux|darwin|freebsd|openbsd), [^)\n]*\)")
_PRODUCT_VERSION = re.compile(r"0\.1\.(?:4\.1|5(?:\.\d+)?)")  # downstream build label, not a protocol version
# The task context's repository line is added because the scratch dir is inside a git checkout; it is not part of
# the port's contract (and the checkout differs between machines), so the whole line goes.
_GIT_REPO_LINE = re.compile(r"(?m)^git repository: .*(?:\n|$)")
# `doctor`'s disk report: byte counts include the absolute interpreter path stored in the fixture's MCP entry.
_DISK_LINE = re.compile(r"(?m)^(\s*[✓✗]\s+disk\s+).*$")
# An absolute Python interpreter path (`E:\Agent\.py-embed\python.exe`, `...\Scripts\python.exe`, `.../bin/python3`).
_PYTHON_EXE = re.compile(
    r"(?:[A-Za-z]:)?(?:[\\/][^\\/\s'\"]+)+[\\/]python(?:w)?(?:\d+(?:\.\d+)*)?(?:\.exe)?"
)
# The stdlib frame line numbers of a Python traceback move with the interpreter's patch release.
_FROZEN_FRAME = re.compile(r'(File "<frozen [^"]*>", line )\d+')
# The MCP hint in `task.md` names the command a server is reached with. Upstream uses `'<python>' -m freehand mcp`
# while the port is one binary (`'<path>\freehand.exe' mcp`); the executable is a property of how each side is
# installed, not of the prompt text. Both spellings collapse to one placeholder.
_MCP_PYTHON = re.compile(r"'<PYTHON>' -m freehand mcp")
_MCP_BINARY = re.compile(r"'[^'\n]*[\\/]freehand(?:\.exe)?' mcp")
# The MSYS2 runtime prefixes a crash report with a per-process counter (`0 [main] bash ...`), which differs even
# between two runs of the same binary; only the report text is a contract.
_MSYS_MAIN = re.compile(r"(?m)^(\s*)\d+( \[main\] )")

_TIME_KEYS = {"ts", "t0", "started", "updated", "asked", "created", "at", "when", "seen", "since", "expires_at"}
_DURATION_KEYS = {"duration_s", "elapsed_s", "model_latency_s", "throttle_wait_s", "wait_s", "started_in_s"}
# numeric fields that are real payload and must compare exactly
_KEEP_NUMERIC = {
    "turn", "model_calls", "tool_calls", "bash_calls", "patches", "images", "restarts", "crashes",
    "transcript_edits", "config_reloads", "prompt_reloads", "input_tokens", "cached_tokens",
    "cache_write_tokens", "output_tokens", "reasoning_tokens", "last_context_tokens", "throttle_waits",
    "cost_usd", "seq", "request", "n", "rc", "files", "conversation", "items", "chars", "tokens",
    "images_count", "total", "context_tokens", "context_window",
}


def _is_crash_code(code: int) -> bool:
    """Windows surfaces a process that died before main() as an NTSTATUS in the 0xC0000000 range."""
    return (code & 0xFFFFFFFF) >= 0xC0000000


def _decode(value: bytes | str) -> str:
    if isinstance(value, bytes):
        return value.decode("utf-8", "replace")
    return value


class Normalizer:
    """Replaces the seven volatile things docs/11 §2 names, and the given absolute roots."""

    def __init__(self, home: str | None = None, work: str | None = None,
                 extra_roots: dict[str, str] | None = None) -> None:
        self.pairs: list[tuple[str, str]] = []
        if home:
            self.pairs.append((str(home), "<HOME>"))
        if work:
            self.pairs.append((str(work), "<WORK>"))
        for old, new in (extra_roots or {}).items():
            self.pairs.append((str(old), new))

    # -- text -------------------------------------------------------------------------------------------
    def text(self, value: bytes | str) -> str:
        s = _decode(value).replace("\r\n", "\n").replace("\r", "\n")
        for old, new in self.pairs:
            if old:
                s = s.replace(old, new)
                s = s.replace(old.replace("\\", "/"), new)
        # Runtime / host artefacts (not content): see the module docstring. These run first so the value they
        # replace (e.g. `(win32, Python 3.13.9)`) cannot be touched by a later rule.
        s = _PRODUCT_VERSION.sub("0.1.4", s)
        s = _RUNTIME_TAG.sub(lambda match: f"({match.group(1)}, <RUNTIME>)", s)
        s = _GIT_REPO_LINE.sub("", s)
        s = _PYTHON_EXE.sub("<PYTHON>", s)
        s = _MCP_PYTHON.sub("'<MCP>'", s)
        s = _MCP_BINARY.sub("'<MCP>'", s)
        s = _MSYS_MAIN.sub(r"\1<MAIN>\2", s)
        s = _DISK_LINE.sub(r"\1<SIZES>", s)
        s = _FROZEN_FRAME.sub(r"\1<LINE>", s)
        s = _PID_PAREN.sub("(<PID>)", s)
        # N1: session directories, also after the home prefix became a placeholder
        s = _SESSION_DIR.sub("<SESSION>", s)
        # N2: timestamps
        s = _ISO.sub("<TIME>", s)
        s = _HTTP_DATE.sub("<TIME>", s)
        s = _CLOCK.sub("<TIME>", s)
        s = _DATE.sub("<TIME>", s)
        s = _EPOCH.sub("<TIME>", s)
        # N3: durations / latencies
        s = _DURATION.sub("<DURATION>", s)
        # N4: UUID / session ids
        s = _SESSION_ID.sub("<UUID>", s)
        s = _UUID.sub("<UUID>", s)
        s = _HEX32.sub("<UUID>", s)
        # N5: ports
        s = _HOST_PORT.sub(r"\1:<PORT>", s)
        # N6: tokens
        s = _TOKEN.sub(r"\1<TOKEN>", s)
        s = _PREVIEW_URL.sub("<PREVIEW_URL>/", s)
        # N7: pids
        s = _PID_JSON.sub(r'\1<PID>', s)
        s = _PID_TEXT.sub("pid <PID>", s)
        return s

    # -- JSON -------------------------------------------------------------------------------------------
    def json(self, value: Any, key: str = "") -> Any:
        """Normalise every string in a parsed JSON value; volatile numeric fields become placeholders."""
        if isinstance(value, dict):
            normalised = {k: self.json(v, k) for k, v in sorted(value.items())}
            # A context row carries `preview` plus the length of the *unnormalised* text. The preview's length is a
            # function of the absolute cwd/home paths, so the number moves with where the harness runs even though
            # every visible byte matches; only the preview text is the contract.
            if isinstance(value.get("preview"), str):
                if "chars" in value:
                    normalised["chars"] = "<CHARS>"
                if "tokens" in value:
                    normalised["tokens"] = "<TOKENS>"
            # A transcript edit's byte counts include the absolute `cwd` written into the first user item, so the
            # number moves with the scratch directory's length even when every normalised transcript byte matches.
            # The transcript itself is compared separately; keep the event/items/tail fields exact.
            if value.get("kind") == "transcript_edit":
                for field in ("bytes_before", "bytes_after"):
                    if field in value:
                        normalised[field] = "<BYTES>"
            # An exit status in the NTSTATUS crash range is the same value whether the host prints it signed
            # (-1073741502) or unsigned (3221225794); the spawn failure is the host's, not the port's contract.
            for field in ("exit_code", "rc"):
                code = value.get(field)
                if isinstance(code, int) and not isinstance(code, bool) and _is_crash_code(code):
                    normalised[field] = "<CRASH>"
            code = value.get("exit_code")
            # A tool that crashed before it ran (bash could not create its signal pipe under the harness sandbox)
            # leaves host text in `output`; its byte count depends on the pid's digit width. For a crashed tool only
            # the status is a contract, so the size becomes a placeholder.
            if (value.get("kind") == "tool_result" and isinstance(code, int) and not isinstance(code, bool)
                    and _is_crash_code(code)):
                normalised["chars"] = "<CHARS>"
            return normalised
        if isinstance(value, list):
            return [self.json(v, key) for v in value]
        if isinstance(value, str):
            if key == "models_scope":
                # a sha256 over the picker identity, which includes the per-side loopback api_base of a fixture
                return "<SCOPE>"
            if key == "build":
                # a per-build fingerprint: each side hashes its own build, so the two can never be equal
                return "<BUILD>"
            if key in ("asset_ticket", "ticket"):
                # 0.1.4 GET tickets are random per issue; only their presence and scope are contract.
                return "<TICKET>"
            return self.text(value)
        if isinstance(value, bool) or value is None:
            return value
        if isinstance(value, (int, float)):
            if key == "pid":
                return "<PID>"
            if key == "disk_free":
                return "<DISK_FREE>"
            if key == "ui_bytes":
                return "<BYTES>"
            if key in _TIME_KEYS:
                return "<TIME>"
            if key in _DURATION_KEYS:
                return "<DURATION>"
            if key in _KEEP_NUMERIC:
                return value
            if key.endswith("_at") or key.endswith("_ts"):
                return "<TIME>"
            return value
        return value

    def json_bytes(self, value: bytes | str) -> str:
        """Canonical text for a JSON document, after normalisation (separators neutralised)."""
        raw = json.loads(_decode(value))
        return json.dumps(self.json(raw), indent=1, ensure_ascii=False, sort_keys=True)

    # -- convenience ------------------------------------------------------------------------------------
    def last_line(self, value: bytes | str, nonempty: bool = True) -> str:
        lines = [line for line in self.text(value).split("\n") if line.strip() or not nonempty]
        return lines[-1] if lines else ""


def canonical_json(value: Any) -> str:
    return json.dumps(value, indent=1, ensure_ascii=False, sort_keys=True)


def first_json_diff(expected: Any, actual: Any, path: str = "$", out: list[str] | None = None) -> list[str]:
    """Field-level differences between two JSON values (docs/17 §4 asks for the location, not 'not equal')."""
    out = [] if out is None else out
    if len(out) >= 20:
        return out
    if type(expected) is not type(actual) and not (isinstance(expected, (int, float))
                                                   and isinstance(actual, (int, float))):
        out.append(f"{path}: type {type(expected).__name__} != {type(actual).__name__}")
        return out
    if isinstance(expected, dict):
        for key in sorted(set(expected) | set(actual)):
            if key not in actual:
                out.append(f"{path}.{key}: missing in port")
            elif key not in expected:
                out.append(f"{path}.{key}: only in port")
            else:
                first_json_diff(expected[key], actual[key], f"{path}.{key}", out)
    elif isinstance(expected, list):
        if len(expected) != len(actual):
            out.append(f"{path}: length {len(expected)} != {len(actual)}")
        for index, (left, right) in enumerate(zip(expected, actual)):
            first_json_diff(left, right, f"{path}[{index}]", out)
    elif expected != actual:
        out.append(f"{path}: {_short(expected)} != {_short(actual)}")
    return out


def _short(value: Any, limit: int = 120) -> str:
    text = value if isinstance(value, str) else repr(value)
    text = text.replace("\n", "\\n")
    return text if len(text) <= limit else text[:limit] + "…"


def first_text_diff(expected: str, actual: str, label: str) -> list[str]:
    """Line-level differences for text fields."""
    out: list[str] = []
    left = expected.split("\n")
    right = actual.split("\n")
    for index in range(max(len(left), len(right))):
        lv = left[index] if index < len(left) else "<missing line>"
        rv = right[index] if index < len(right) else "<missing line>"
        if lv != rv:
            out.append(f"{label} line {index + 1}: {_short(lv)!r} != {_short(rv)!r}")
    return out[:20]
