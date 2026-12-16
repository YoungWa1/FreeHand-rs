"""Fixed-seed differential inputs (docs/17 §2.5).

Inputs are generated from a seed recorded in ``parity/cases/fuzz.json``, so the same 50+50 groups come out on
every run. Only the *behaviour class* is compared here, not bytes: HTTP compares status, the error shell's
``code``/``error`` keys and the top-level key set; CLI compares the exit code, which streams were written, and a
coarse outcome label. That is what docs/17 asks for in this class ("状态码/退出码/错误壳，不做逐字节").
"""
from __future__ import annotations

import json
import random
import re
from pathlib import Path
from typing import Any

from . import config, fake, fixtures, util
from .normalize import Normalizer

GET_ROUTES = [
    "/api/state", "/api/models", "/api/settings", "/api/archived", "/api/commands", "/api/search?q={q}",
    "/api/files?q={q}", "/api/mcp/{mcp}/tools", "/api/workbench/bootstrap.js", "/api/workbench/state",
    "/api/workbench/health", "/api/workbench/trash", "/api/workbench/workspaces", "/api/workbench/usage",
    "/api/workbench/tasks", "/api/workbench/advanced", "/api/workbench/skills", "/api/workbench/scripts",
    "/api/workbench/files", "/api/workbench/git-summary", "/api/workbench/terminals", "/api/workbench/csv",
    "/api/model-icons/{icon}.svg", "/api/ping", "/api/sessions/{sid}", "/api/sessions/{sid}/context",
    "/api/sessions/{sid}/changes", "/api/sessions/{sid}/rewind-preview", "/api/sessions/{sid}/models",
]
POST_ROUTES = [
    "/api/settings", "/api/trust", "/api/projects", "/api/model-icons", "/api/login", "/api/logout",
    "/api/provider", "/api/mcp", "/api/sessions", "/api/sessions/{sid}/flag", "/api/sessions/{sid}/title",
    "/api/sessions/{sid}/config", "/api/sessions/{sid}/interrupt", "/api/sessions/{sid}/suggestion",
    "/api/sessions/{sid}/unqueue", "/api/sessions/{sid}/undo", "/api/sessions/{sid}/rewind",
    "/api/sessions/{sid}/revert-files",
]
Q_VALUES = ["", "a", "x" * 40, "%00", "../..", "中文查询", "a b", "?&=", "<script>"]
BODIES = [
    ("empty", b"{}"),
    ("null", b"null"),
    ("array", b"[1,2,3]"),
    ("bad-json", b"{not json"),
    ("binary", b"\x00\x01\x02"),
    ("unknown-keys", b'{"nope": 1, "more": [true, null]}'),
    ("wrong-types", b'{"key": 12, "value": {"nested": []}}'),
    ("long-text", b'{"text": "' + b"a" * 3000 + b'"}'),
    ("cjk", '{"title": "中文标题"}'.encode()),
    ("bad-confirm", b'{"confirm": "true"}'),
]
TOKENS = [
    token for token in (
        "login", "logout", "status", "models", "sessions", "sessions list", "sessions export", "sessions rm",
        "trace", "skills", "mcp", "mcp list", "mcp add", "mcp remove", "mcp tools", "mcp call", "stats",
        "doctor", "gc", "update", "check", "web", "--version", "--help", "-p", "--json", "-c", "--resume",
        "--model", "--effort", "--provider", "--api-base", "--api-key-env", "--days", "--all", "--limit",
        "--dry-run", "--provider openai-chat", "--provider nope", "--effort bogus", "sessions bogus",
        "mcp bogus", "mcp tools missing", "mcp remove missing", "sessions export missing", "trace missing",
        "--request 9", "--verify", "openai", "chatgpt", "nonexistentcommand", "--port", "--no-open",
        "--key-env", "--default", "--unknown-flag", "rm", "add", "call", "tools", "list", "export",
        "bogus value", "definitely-missing", "", "-", "--", "{bad json", "a=b",
    )
]

CLASSES = [
    (re.compile(r"invalid choice|unrecognized|unexpected argument|no such subcommand|invalid subcommand"),
     "parse-error"),
    (re.compile(r"the following arguments are required|missing|requires? (a|an) "), "missing-argument"),
    (re.compile(r"no single session|no session|no earlier session"), "session-missing"),
    (re.compile(r"no mcp server|no such mcp"), "mcp-missing"),
    (re.compile(r"cannot be read|not valid json|must hold a json object|unknown compaction"),
     "settings-error"),
    (re.compile(r"no api key|not signed in|credentials|api key|set .*_API_KEY"), "credentials"),
    (re.compile(r"nothing to clean|no sessions"), "empty-state"),
    (re.compile(r"error:"), "error"),
]


class FuzzSuite:
    name = "FUZZ"

    def __init__(self, python: Path, rust: Path, tool_python: Path, work: Path) -> None:
        self.python = python
        self.rust = rust
        self.tool_python = tool_python
        self.work = work
        self.spec = config.load_cases("fuzz")
        self.source = {"upstream": self.spec.get("source", {}), "lock": config.upstream_lock()}
        self.http_cases, self.cli_cases = self._generate()

    # -- generation -------------------------------------------------------------------------------------
    def _generate(self) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
        rng = random.Random(int(self.spec["seed"]))
        http_cases: list[dict[str, Any]] = []
        for index in range(int(self.spec["http"]["count"])):
            if index % 4 == 0:
                route = rng.choice(POST_ROUTES)
                method = "POST"
            else:
                route = rng.choice(GET_ROUTES)
                method = "GET"
            path = route.format(
                q=rng.choice(Q_VALUES), mcp=rng.choice(["missing", "fake", "remote-cat"]),
                icon=rng.choice(["openai", "nope", "bad name", "../x"]),
                sid=rng.choice(["@SID@", "@SID@", "no-such-session", ".."]),
            )
            body_name, body = rng.choice(BODIES)
            auth = rng.choices(["cookie", "none", "bearer"], weights=[6, 3, 1])[0]
            headers: dict[str, str] = {}
            if rng.random() < 0.15:
                headers["Origin"] = rng.choice(["http://127.0.0.1:1", "http://evil.example"])
            if rng.random() < 0.15:
                headers["Content-Type"] = rng.choice(["text/plain", "application/json; charset=utf-8",
                                                      "application/x-www-form-urlencoded"])
            http_cases.append({
                "name": f"fuzz-http-{index:02d}", "method": method, "path": path,
                "body_name": body_name, "raw_body": body, "auth": auth, "headers": headers,
            })
        cli_cases: list[dict[str, Any]] = []
        for index in range(int(self.spec["cli"]["count"])):
            length = rng.randint(1, 4)
            argv = [rng.choice(TOKENS) for _ in range(length)]
            cli_cases.append({
                "name": f"fuzz-cli-{index:02d}", "argv": [item for item in argv if item != ""],
                "stdin": rng.choice([None, None, "", "n\n"]),
            })
        return http_cases, cli_cases

    # -- HTTP half --------------------------------------------------------------------------------------
    def _http_side(self, kind: str) -> dict[str, dict[str, Any]]:
        built = self._fixture()
        root = self.work / f"fuzz-http-{kind}"
        util.rmtree(root)
        side = fixtures.materialize(built, root)
        env = util.clean_env({"FREEHAND_HOME": str(side["home"])})
        prefix = config.upstream_prefix(self.python) if kind == "python" else [str(self.rust)]
        started = (util.start_daemon_server(prefix, side["work"], env) if kind == "python"
                   else util.background_server(prefix, ["web", "--background"], side["work"], env))
        norm = Normalizer(str(side["home"]), str(side["work"]))
        observed: dict[str, dict[str, Any]] = {}
        try:
            for case in self.http_cases:
                path = case["path"].replace("@SID@", built["session_a"])
                token = None
                headers = dict(case["headers"])
                if case["auth"] == "cookie":
                    headers["Cookie"] = f"freehand_token_{started['port']}={started['token']}"
                elif case["auth"] == "bearer":
                    headers["Authorization"] = f"Bearer {started['token']}"
                try:
                    result = util.http_request(started["port"], case["method"], path, None,
                                               body=case["raw_body"], headers=headers)
                    observed[case["name"]] = _http_class(result, norm)
                except OSError as exc:
                    observed[case["name"]] = {"transport_error": type(exc).__name__}
        finally:
            if started.get("process") is not None:
                util.stop_daemon_server(started)
            else:
                util.stop_server(started["port"], started["token"], side["home"])
        return observed

    # -- CLI half ---------------------------------------------------------------------------------------
    def _cli_side(self, kind: str) -> dict[str, dict[str, Any]]:
        built = self._fixture()
        root = self.work / f"fuzz-cli-{kind}"
        util.rmtree(root)
        side = fixtures.materialize(built, root)
        env = util.clean_env({"FREEHAND_HOME": str(side["home"])})
        prefix = config.upstream_prefix(self.python) if kind == "python" else [str(self.rust)]
        norm = Normalizer(str(side["home"]), str(side["work"]))
        observed: dict[str, dict[str, Any]] = {}
        for case in self.cli_cases:
            result = util.run(prefix, case["argv"], cwd=side["work"], env=env, stdin=case["stdin"],
                              timeout=120)
            observed[case["name"]] = _cli_class(result, norm)
        return observed

    def _fixture(self) -> dict[str, Any]:
        if not hasattr(self, "_built"):
            self._built = fixtures.build(self.python, self.work / "fuzz-fixture", self.tool_python)
        return self._built

    # -- driver -----------------------------------------------------------------------------------------
    def run(self, update: bool, case_filter: str | None) -> dict[str, Any]:
        results: list[dict[str, Any]] = []
        wanted = config.wanted_cases(case_filter)
        if wanted:
            http_cases = [case for case in self.http_cases if case["name"] in wanted]
            cli_cases = [case for case in self.cli_cases if case["name"] in wanted]
            if not http_cases and not cli_cases:
                raise SystemExit(f"no fuzz case named {case_filter}")
            if http_cases:
                self.http_cases = http_cases
            if cli_cases:
                self.cli_cases = cli_cases
        python_http = self._http_side("python")
        if update:
            for case in self.http_cases:
                config.write_baseline(case["name"], {"schema": 1, "suite": "fuzz", "section": "http",
                                                     "source": self.source,
                                                     "input": {"method": case["method"], "path": case["path"],
                                                               "body": case["body_name"],
                                                               "auth": case["auth"]},
                                                     "expect": python_http[case["name"]]})
        rust_http = self._http_side("rust")
        for case in self.http_cases:
            baseline = config.read_baseline(case["name"])
            expected = python_http[case["name"]]
            diffs = _class_diff(expected, rust_http.get(case["name"], {}))
            drift = [] if baseline is None else _class_diff(baseline["expect"], expected)
            if update:
                drift = []
            results.append({"name": case["name"], "suite": "fuzz", "section": "http",
                            "differences": diffs, "baseline": "stored" if baseline else "live",
                            "baseline_drift": drift, "expected": expected,
                            "actual": rust_http.get(case["name"], {}),
                            "input": {"method": case["method"], "path": case["path"],
                                      "body": case["body_name"], "auth": case["auth"]}})
        python_cli = self._cli_side("python")
        if update:
            for case in self.cli_cases:
                config.write_baseline(case["name"], {"schema": 1, "suite": "fuzz", "section": "cli",
                                                     "source": self.source, "input": {"argv": case["argv"]},
                                                     "expect": python_cli[case["name"]]})
        rust_cli = self._cli_side("rust")
        for case in self.cli_cases:
            baseline = config.read_baseline(case["name"])
            expected = python_cli[case["name"]]
            diffs = _class_diff(expected, rust_cli.get(case["name"], {}))
            drift = [] if baseline is None else _class_diff(baseline["expect"], expected)
            if update:
                drift = []
            results.append({"name": case["name"], "suite": "fuzz", "section": "cli",
                            "differences": diffs, "baseline": "stored" if baseline else "live",
                            "baseline_drift": drift, "expected": expected,
                            "actual": rust_cli.get(case["name"], {}),
                            "input": {"argv": case["argv"]}})
        return {"suite": "fuzz", "title": self.name, "results": results, "update": update}


def _http_class(result: util.HttpResult, norm: Normalizer) -> dict[str, Any]:
    headers = result.header_map()
    content_type = (headers.get("content-type") or [""])[0]
    outcome: dict[str, Any] = {"status": result.status, "content_type": content_type.split(";")[0]}
    try:
        body = json.loads(result.body or b"{}")
    except ValueError:
        body = None
    if isinstance(body, dict):
        outcome["keys"] = sorted(body)
        if "code" in body:
            outcome["code"] = norm.text(str(body.get("code")))
        outcome["error"] = "error" in body
        if "detail" in body:
            outcome["has_detail"] = True
    elif isinstance(body, list):
        outcome["list"] = True
    return outcome


def _cli_class(result: dict[str, Any], norm: Normalizer) -> dict[str, Any]:
    stderr = norm.text(result["stderr"])
    stdout = norm.text(result["stdout"])
    combined = (stderr + "\n" + stdout)
    label = "other"
    for pattern, name in CLASSES:
        if pattern.search(combined.lower() if name == "credentials" else combined):
            label = name
            break
    if result["exit"] == 0:
        label = "ok"
    return {
        "exit": result["exit"],
        "stdout_empty": not stdout.strip(),
        "stderr_empty": not stderr.strip(),
        "label": label,
        "timed_out": result["timed_out"],
    }


def _class_diff(expected: dict[str, Any], actual: dict[str, Any]) -> list[str]:
    diffs: list[str] = []
    for key in sorted(set(expected) | set(actual)):
        left, right = expected.get(key), actual.get(key)
        if left != right:
            diffs.append(f"{key}: {left!r} != {right!r}")
    return diffs[:12]
