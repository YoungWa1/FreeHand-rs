"""CLI cases: the same argv, stdin, environment and cwd handed to both runtimes (docs/17 §2.2).

Comparison modes (each recorded with its source line in ``parity/cases/cli.json``):

``text``      stdout/stderr/exit after docs/11 §2 normalisation. No help text and no rich rendering here.
``help``      the option/subcommand token sets of the help screen (docs/03 §0: clap's layout may differ);
              the raw screen of both sides is kept in the run report, not compared byte for byte.
``headless``  stdout, exit, the final status line on stderr, and the session the run wrote. The session's
              ``transcript.json`` must match upstream byte for byte; the other files are compared after
              normalisation (the activity stream's rich layout is not byte-compared, docs/03 §3.6).
"""
from __future__ import annotations

import json
import queue
import re
import shutil
import subprocess
import threading
import time
from pathlib import Path
from typing import Any

from . import config, fake, fixtures, util
from .normalize import Normalizer, first_json_diff, first_text_diff

HELP_OPTION = re.compile(r"(?<![\w-])(--?[A-Za-z][A-Za-z0-9-]*)")
# A top-level section heading: "positional arguments:", "Commands:", "options:" — column 0 and ending in a colon.
HELP_SECTION = re.compile(r"^([A-Za-z][A-Za-z -]*):\s*$")
HELP_BRACE_LIST = re.compile(r"^\{([^}]*)\}$")
HELP_COMMAND_ENTRY = re.compile(r"^([A-Za-z_][A-Za-z0-9_-]*)(?:,\s*[A-Za-z_][A-Za-z0-9_-]*)*\s{2,}\S")
HELP_COMMAND_ALONE = re.compile(r"^([A-Za-z_][A-Za-z0-9_-]*)(?:,\s*[A-Za-z_][A-Za-z0-9_-]*)*\s*$")
HELP_NOT_COMMANDS = {"usage", "options", "option", "command", "commands", "arguments"}

META_KEYS = (
    "status", "model_calls", "tool_calls", "bash_calls", "input_tokens", "cached_tokens",
    "cache_write_tokens", "output_tokens", "reasoning_tokens", "cost_usd", "cost_known",
    "transcript_edits", "crashes",
)


class CliSuite:
    name = "CLI"

    def __init__(self, python: Path, rust: Path, tool_python: Path, work: Path) -> None:
        self.python = python
        self.rust = rust
        self.tool_python = tool_python
        self.work = work
        self.spec = config.load_cases("cli")
        self.source = _source(self.spec, python, rust)
        self.shared_work_path: str | None = None
        self.built: dict[str, Any] | None = None

    def cases(self) -> list[dict[str, Any]]:
        return self.spec["cases"]

    # -- state ------------------------------------------------------------------------------------------
    def build_state(self) -> dict[str, Any]:
        build_root = self.work / "cli-fixture"
        built = fixtures.build(self.python, build_root, self.tool_python)
        return built

    def sides(self, built: dict[str, Any]) -> dict[str, dict[str, Any]]:
        # Both sides run in the same cwd, one after the other: the transcript stores absolute paths, so a shared
        # cwd is what makes the raw transcript bytes comparable instead of only their normalised form.
        return {
            "python": fixtures.materialize(built, self.work / "cli-python"),
            "rust": fixtures.materialize(built, self.work / "cli-rust"),
        }

    # -- one side ---------------------------------------------------------------------------------------
    def _work(self, case: dict[str, Any], side: dict[str, Any]) -> Path:
        """The cwd handed to the CLI.

        Most cases share the build tree's work dir, because the transcript stores absolute paths and both sides
        must see the same string for the byte comparison to mean anything. Cases that list sessions by cwd pass
        ``"cwd"`` (relative to the materialised work dir): their rows carry the side's own path, which the
        normaliser maps to ``<WORK>``.
        """
        relative = case.get("cwd")
        if relative is not None:
            base = Path(self.shared_work_path) if self.shared_work_path else side["work"]
            return (base / relative).resolve() if relative else base.resolve()
        return Path(self.shared_work_path) if self.shared_work_path else side["work"]

    def _expand(self, item: str) -> str:
        assert self.built is not None
        return item.replace("@SID@", self.built["session_a"]).replace("@SID_BARE@", self.built["session_bare"])

    def observe(self, case: dict[str, Any], side: dict[str, Any]) -> dict[str, Any]:
        prefix = config.upstream_prefix(self.python) if side["kind"] == "python" else [str(self.rust)]
        before = _session_names(side["home"])
        provider = None
        argv = [self._expand(str(item)) for item in case["argv"]]
        if case.get("script") is not None or "@FAKE@" in " ".join(argv):
            provider = fake.FakeProvider(case["script"] or [{"content": "parity reply"}])
            provider.__enter__()
        work = self._work(case, side)
        try:
            if provider is not None:
                argv = [item.replace("@FAKE@", provider.url) for item in argv]
            env = util.clean_env({"FREEHAND_HOME": str(side["home"])})
            env.update(case.get("env") or {})
            if case.get("kind") == "web":
                result = _run_web(prefix, argv, work, env, float(case.get("startup_timeout", 30)))
            else:
                result = util.run(prefix, argv, cwd=work, env=env,
                                  stdin=case.get("stdin"), timeout=case.get("timeout", 180))
        finally:
            if provider is not None:
                provider.__exit__(None, None, None)
        norm = Normalizer(str(side["home"]), str(work))
        mode = case.get("compare", "text")
        observation: dict[str, Any] = {"exit": result["exit"], "timed_out": result["timed_out"]}
        if case.get("kind") == "web":
            return {"started": result["started"], "line": norm.text(result["line"]),
                    "stderr_last": norm.last_line(result["stderr"])}
        if mode == "help":
            observation["options"] = _help_options(result["stdout"])
            observation["commands"] = _help_commands(result["stdout"])
            observation["stderr"] = norm.text(result["stderr"])
        elif mode == "headless":
            observation["stdout"] = norm.text(result["stdout"])
            observation["stderr_last"] = norm.last_line(result["stderr"])
            session = _new_session(side["home"], before)
            observation["session"] = self._session_files(session, norm) if session else None
            observation["_stderr_raw"] = norm.text(result["stderr"])
        else:
            observation["stdout"] = norm.text(result["stdout"])
            observation["stderr"] = norm.text(result["stderr"])
        if case.get("record_stderr"):
            observation["_stderr_raw"] = norm.text(result["stderr"])
        captured: dict[str, str] = {}
        for relative in case.get("capture_files") or []:
            path = work / relative
            if path.is_file():
                captured[relative] = norm.text(path.read_bytes())
        if captured:
            observation["files"] = captured
        return observation

    def _session_files(self, session: Path, norm: Normalizer) -> dict[str, Any]:
        files: dict[str, Any] = {}
        transcript = session / "transcript.json"
        if transcript.is_file():
            raw = transcript.read_bytes()
            files["transcript.json"] = {"raw_sha256": util.sha256(raw), "raw": raw.decode("utf-8", "replace"),
                                        "normalized": norm.json_bytes(raw)}
        result_md = session / "log" / "result.md"
        if result_md.is_file():
            files["log/result.md"] = {"normalized": norm.text(result_md.read_bytes())}
        meta = session / ".state" / "meta.json"
        if meta.is_file():
            data = norm.json(json.loads(meta.read_text(encoding="utf-8")))
            files["meta.json"] = {key: data.get(key) for key in META_KEYS if key in data}
        journal = session / "log" / "journal.jsonl"
        if journal.is_file():
            lines = [norm.json(json.loads(line)) for line in journal.read_text(encoding="utf-8").splitlines()
                     if line.strip()]
            files["log/journal.jsonl"] = lines
        for name in ("task.md", "prompt.md", "config.json", "session.json"):
            path = session / name
            if path.is_file():
                if name.endswith(".json"):
                    files[name] = {"normalized": norm.json_bytes(path.read_bytes())}
                else:
                    files[name] = {"normalized": norm.text(path.read_bytes())}
        return files

    # -- comparison -------------------------------------------------------------------------------------
    def diff(self, case: dict[str, Any], expected: dict[str, Any],
             actual: dict[str, Any]) -> tuple[list[str], dict[str, Any]]:
        mode = case.get("compare", "text")
        if case.get("kind") == "web":
            return self._diff_web(expected, actual)
        if mode == "exit":
            # A case whose console output is the *host interpreter's* behaviour (a non-TTY prompt_toolkit crash on
            # Windows), not the port's contract. Only the exit status is comparable; the note on the case says why.
            diffs: list[str] = []
            if expected.get("exit") != actual.get("exit"):
                diffs.append(f"exit: {expected.get('exit')} != {actual.get('exit')}")
            return diffs, {}
        if mode == "headless":
            return self._diff_headless(case, expected, actual)
        diffs: list[str] = []
        if expected.get("exit") != actual.get("exit"):
            diffs.append(f"exit: {expected.get('exit')} != {actual.get('exit')}")
        for field in ("stdout", "stderr"):
            if expected.get(field) != actual.get(field):
                diffs += first_text_diff(expected.get(field, ""), actual.get(field, ""), field)
        for name in sorted(set(expected.get("files") or {}) | set(actual.get("files") or {})):
            left = (expected.get("files") or {}).get(name)
            right = (actual.get("files") or {}).get(name)
            if left != right:
                diffs += first_text_diff(left or "", right or "", f"file {name}")
        if mode == "help":
            for field in ("options", "commands"):
                missing = sorted(set(expected.get(field, [])) - set(actual.get(field, [])))
                extra = sorted(set(actual.get(field, [])) - set(expected.get(field, [])))
                if missing:
                    diffs.append(f"{field}: upstream has, port does not: {', '.join(missing)}")
                if extra:
                    diffs.append(f"{field}: port adds: {', '.join(extra)}")
        extra_info = {}
        if "_stderr_raw" in expected:
            extra_info["stderr_identical"] = expected["_stderr_raw"] == actual.get("_stderr_raw", "")
        return diffs, extra_info

    def _diff_headless(self, case: dict[str, Any], expected: dict[str, Any],
                       actual: dict[str, Any]) -> tuple[list[str], dict[str, Any]]:
        diffs: list[str] = []
        info: dict[str, Any] = {}
        if expected.get("exit") != actual.get("exit"):
            diffs.append(f"exit: {expected.get('exit')} != {actual.get('exit')} (timed out: "
                         f"{actual.get('timed_out')})")
        if expected.get("stdout") != actual.get("stdout"):
            diffs += first_text_diff(expected.get("stdout", ""), actual.get("stdout", ""), "stdout")
        if expected.get("stderr_last") != actual.get("stderr_last"):
            diffs.append(f"stderr last line: {expected.get('stderr_last')!r} != {actual.get('stderr_last')!r}")
        info["stderr_identical"] = expected.get("_stderr_raw") == actual.get("_stderr_raw")
        left, right = expected.get("session"), actual.get("session")
        if left is None or right is None:
            if (left is None) != (right is None):
                diffs.append("session: one side wrote no session")
            return diffs, info
        for name in sorted(set(left) | set(right)):
            if name not in right:
                diffs.append(f"file {name}: missing in port")
                continue
            if name not in left:
                diffs.append(f"file {name}: only in port")
                continue
            exp, act = left[name], right[name]
            if name == "transcript.json":
                info["transcript_raw_equal"] = exp.get("raw_sha256") == act.get("raw_sha256")
                if exp.get("normalized") != act.get("normalized"):
                    diffs += first_text_diff(exp.get("normalized", ""), act.get("normalized", ""),
                                             "transcript.json")
                continue
            if isinstance(exp, list) and isinstance(act, list):
                if len(exp) != len(act):
                    diffs.append(f"file {name}: {len(exp)} lines != {len(act)}")
                for index, (lvalue, rvalue) in enumerate(zip(exp, act)):
                    if lvalue != rvalue:
                        diffs += [f"file {name} line {index + 1}: {d}"
                                  for d in first_json_diff(lvalue, rvalue, "$")]
                continue
            if isinstance(exp, dict) and "normalized" in exp:
                if exp["normalized"] != act.get("normalized"):
                    diffs += first_text_diff(exp["normalized"], act.get("normalized", ""), f"file {name}")
                continue
            if exp != act:
                diffs += [f"file {name}: {d}" for d in first_json_diff(exp, act)]
        return diffs, info

    def _diff_web(self, expected: dict[str, Any],
                  actual: dict[str, Any]) -> tuple[list[str], dict[str, Any]]:
        """`web --json` runs until interrupted: only the one line it prints (and how it started) is compared."""
        diffs: list[str] = []
        for field in ("started", "line", "stderr_last"):
            if expected.get(field) != actual.get(field):
                diffs.append(f"{field}: {expected.get(field)!r} != {actual.get(field)!r}")
        return diffs, {}

    # -- driver -----------------------------------------------------------------------------------------
    def run(self, update: bool, case_filter: str | None, json_out: bool) -> dict[str, Any]:
        built = self.build_state()
        self.built = built
        self.shared_work_path = str(built["work"])
        sides = self.sides(built)
        sides["python"]["kind"] = "python"
        sides["rust"]["kind"] = "rust"
        cases = self.cases()
        wanted = config.wanted_cases(case_filter)
        if wanted:
            cases = [case for case in cases if case["name"] in wanted]
            if not cases:
                raise SystemExit(f"no CLI case named {case_filter}")
        python_obs: dict[str, dict[str, Any]] = {}
        results: list[dict[str, Any]] = []
        for case in cases:
            python_obs[case["name"]] = self.observe(case, sides["python"])
        for case in cases:
            expected = python_obs[case["name"]]
            if update:
                record = {
                    "schema": 1, "suite": "cli", "case": case["name"], "source": self.source,
                    "input": {"argv": case["argv"], "stdin": case.get("stdin"),
                              "compare": case.get("compare", "text")},
                    "expect": expected,
                }
                if case.get("note"):
                    record["note"] = case["note"]
                config.write_baseline(case["name"], record)
            baseline = config.read_baseline(case["name"])
            actual = self.observe(case, sides["rust"])
            inspect_expected = baseline["expect"] if baseline is not None else expected
            diffs, info = self.diff(case, inspect_expected, actual)
            live_drift: list[str] = []
            if baseline is not None and expected != baseline["expect"]:
                live_drift, _ = self.diff(case, baseline["expect"], expected)
            results.append({
                "name": case["name"], "suite": "cli", "compare": case.get("compare", "text"),
                "argv": case["argv"], "differences": diffs, "info": info,
                "baseline": "stored" if baseline is not None else "live",
                "baseline_drift": live_drift,
                "expected": expected, "actual": actual,
            })
        shutil.rmtree(self.work / "cli-fixture", ignore_errors=True)
        return {"suite": "cli", "title": self.name, "results": results, "update": update}


def _new_session(home: Path, before: set[str]) -> Path | None:
    sessions = home / "sessions"
    if not sessions.is_dir():
        return None
    fresh = [p for p in sessions.iterdir() if p.is_dir() and p.name not in before]
    if not fresh:
        return None
    return max(fresh, key=lambda p: p.stat().st_mtime)


def _session_names(home: Path) -> set[str]:
    sessions = home / "sessions"
    if not sessions.is_dir():
        return set()
    return {p.name for p in sessions.iterdir() if p.is_dir()}


def _help_options(text: str) -> list[str]:
    return sorted({match.group(1) for match in HELP_OPTION.finditer(text)})


def _help_commands(text: str) -> list[str]:
    """The *top-level* subcommand names of a help screen.

    Both help libraries wrap long lines, so every line-based scan has to be restricted to the section that
    actually declares commands: argparse's ``positional arguments:`` block and clap's ``Commands:`` block. The
    usage block is deliberately not scanned by itself: ``usage: freehand [--effort {none,low,...}] ...`` holds
    option choices in braces that are not subcommands, and argparse also folds plain words onto their own lines
    when the usage wraps. Reading the sections instead keeps ``{none,low,...}`` out of the command set.
    """
    names: set[str] = set()
    for title, lines in _help_sections(text):
        if title in ("commands", "subcommands"):
            names |= _clap_commands(lines)
        elif title in ("positional arguments", "arguments", "positional arguments"):
            names |= _argparse_commands(lines)
    return sorted(name for name in names if name not in HELP_NOT_COMMANDS)


def _help_sections(text: str) -> list[tuple[str, list[str]]]:
    """Split a help screen into ``(lowercased heading, body lines)`` pairs, in order."""
    sections: list[tuple[str, list[str]]] = []
    title: str | None = None
    body: list[str] = []
    for line in text.splitlines():
        heading = HELP_SECTION.match(line)
        if heading:
            if title is not None:
                sections.append((title, body))
            title = heading.group(1).strip().lower()
            body = []
        elif title is not None:
            body.append(line)
    if title is not None:
        sections.append((title, body))
    return sections


def _clap_commands(lines: list[str]) -> set[str]:
    """clap lists ``  name  description`` at a two-space indent; deeper lines are wrapped description text."""
    names: set[str] = set()
    for line in lines:
        if not line.strip() or len(line) - len(line.lstrip()) > 4:
            continue
        stripped = line.strip()
        entry = HELP_COMMAND_ENTRY.match(stripped) or HELP_COMMAND_ALONE.match(stripped)
        if entry:
            names.add(entry.group(1))
    return names


def _argparse_commands(lines: list[str]) -> set[str]:
    """argparse lists subparsers as four-space-indented entries under the metavar brace list.

    A plain choices positional (``[{chatgpt,copilot,...}]`` for ``login``) is printed as one two-space entry
    with its help text wrapped far to the right, so it yields no four-space entries and is not a command list.
    ``sessions`` is the one shape without per-subcommand help lines: its metavar brace line is followed by the
    next two-space positional entry, and that is what marks the brace list as subcommands.
    """
    names: set[str] = set()
    braces: list[int] = []
    for index, line in enumerate(lines):
        stripped = line.strip()
        if not stripped:
            continue
        indent = len(line) - len(line.lstrip())
        if indent >= 4:
            entry = HELP_COMMAND_ENTRY.match(stripped)
            if entry:
                names.add(entry.group(1))
            continue
        brace = HELP_BRACE_LIST.match(stripped)
        if brace:
            braces.append(index)
    if names:
        return names
    for index in braces:
        for following in lines[index + 1:]:
            if not following.strip():
                continue
            indent = len(following) - len(following.lstrip())
            # The next positional after the subparser metavar proves the brace list is a command table;
            # a choices list's help text continues at the description column (far deeper than two spaces).
            if indent == 2 and HELP_COMMAND_ENTRY.match(following.strip()):
                names.update(part.strip() for part in HELP_BRACE_LIST.match(lines[index].strip()).group(1).split(",")
                             if part.strip())
            break
    return names


def _run_web(prefix: list[str], argv: list[str], cwd: Path, env: dict[str, str],
             startup_timeout: float) -> dict[str, Any]:
    """Start a foreground `freehand web --json`, take the one JSON line it prints, then stop the server.

    The line carries the loopback URL, so it also proves the server started; no browser is opened because the
    case passes `--no-open`. The process is killed as a tree: the point is the startup contract, not a server.
    """
    process = subprocess.Popen([*prefix, *argv], cwd=str(cwd), env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8",
                               errors="replace")
    lines: queue.Queue[str | None] = queue.Queue()

    def pump() -> None:
        assert process.stdout is not None
        for line in process.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=pump, daemon=True).start()
    line = ""
    deadline = time.monotonic() + startup_timeout
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        try:
            candidate = lines.get(timeout=remaining)
        except queue.Empty:
            break
        if candidate is None:
            break
        if candidate.strip().startswith("{"):
            line = candidate.strip()
            break
    subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True)
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=15)
    stderr = process.stderr.read() if process.stderr is not None else ""
    for stream in (process.stdout, process.stderr):
        if stream is not None:
            stream.close()
    return {"started": bool(line), "line": line, "stderr": stderr or "", "stdout": "", "exit": None,
            "timed_out": not bool(line)}


def _source(spec: dict[str, Any], python: Path, rust: Path) -> dict[str, Any]:
    return {
        "upstream": spec.get("source", {}),
        "lock": config.upstream_lock(),
        "generated_by": "python tools/parity.py --update-baselines",
        "upstream_python": _version(python, ["--version"]),
        "port_binary": _version(rust, ["--version"]),
    }


def _version(exe: Path, args: list[str]) -> str:
    result = util.run(config.upstream_prefix(exe), args, cwd=Path.cwd(), env=util.clean_env(), timeout=120)
    return (result["stdout"] or result["stderr"]).strip()

