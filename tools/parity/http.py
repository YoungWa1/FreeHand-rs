"""HTTP route cases: start both real `freehand web --background` servers, replay the same requests (docs/17 §2.3).

Each group starts from the same fixture state on each side, so a group's cases see the same session list, the
same settings file and the same MCP entries; mutating cases therefore line up. A case records status, semantic
headers, and a body chosen by strategy (JSON structure, text after normalisation, raw bytes, or SSE frames).
Transport headers (Date, Content-Length, Connection, Server) are recorded but not compared: they are properties
of the HTTP stack, not of the route, and the report notes them separately.
"""
from __future__ import annotations

import json
import shutil
import time
from pathlib import Path
from typing import Any

from . import config, fake, fixtures, util
from .normalize import Normalizer, first_json_diff, first_text_diff

TRANSPORT_HEADERS = {"date", "content-length", "connection", "server", "keep-alive", "transfer-encoding"}
JSON_HEADERS = {"application/json"}
PREFIX_PY = ["python"]
PREFIX_RS = ["rust"]


class HttpSuite:
    name = "HTTP"

    def __init__(self, python: Path, rust: Path, tool_python: Path, work: Path) -> None:
        self.python = python
        self.rust = rust
        self.tool_python = tool_python
        self.work = work
        self.spec = config.load_cases("http")
        self.source = {"upstream": self.spec.get("source", {}), "lock": config.upstream_lock()}
        self.built: dict[str, Any] | None = None

    # -- fixture / servers ------------------------------------------------------------------------------
    def _build(self) -> dict[str, Any]:
        self.built = fixtures.build(self.python, self.work / "http-fixture", self.tool_python)
        return self.built

    def _side(self, kind: str) -> dict[str, Any]:
        assert self.built is not None
        root = self.work / f"http-{kind}"
        util.rmtree(root)
        side = fixtures.materialize(self.built, root)
        side["kind"] = kind
        return side

    def _prefix(self, side: dict[str, Any]) -> list[str]:
        return config.upstream_prefix(self.python) if side["kind"] == "python" else [str(self.rust)]

    def _start(self, side: dict[str, Any]) -> dict[str, Any]:
        env = util.clean_env({"FREEHAND_HOME": str(side["home"])})
        # The upstream side runs `web --daemon` itself: its `web --background` cannot re-launch that daemon under
        # the embeddable interpreter this machine provides (see util.start_daemon_server).
        if side["kind"] == "python":
            started = util.start_daemon_server(self._prefix(side), side["work"], env)
        else:
            started = util.background_server(self._prefix(side), ["web", "--background"], side["work"], env)
        return {"port": started["port"], "token": started["token"], "state": started["state"],
                "env": env, "server": started, "process": started.get("process")}

    def _stop(self, side: dict[str, Any], server: dict[str, Any]) -> None:
        if server.get("process") is not None:
            util.stop_daemon_server(server["server"])
        else:
            util.stop_server(server["port"], server["token"], side["home"])

    # -- observation ------------------------------------------------------------------------------------
    def _observe(self, case: dict[str, Any], side: dict[str, Any], server: dict[str, Any],
                 provider: fake.FakeProvider | None) -> dict[str, Any]:
        # Session configs are written by the fixture build and keep its absolute paths (the copy rewrites only the
        # side roots it also passes in); map the build roots too so route bodies do not encode the scratch location.
        extra: dict[str, str] = {}
        if self.built is not None:
            extra[str(self.built["home"])] = "<HOME>"
            extra[str(self.built["work"])] = "<WORK>"
        norm = Normalizer(str(side["home"]), str(side["work"]), extra)
        if self.built is not None and ("@SID@" in str(case.get("path", ""))
                                       or "@SID@" in str(case.get("action_path", ""))):
            case = dict(case)
            sid = _sid(self.built, case)
            if "path" in case:
                case["path"] = case["path"].replace("@SID@", sid)
            if "action_path" in case:
                case["action_path"] = case["action_path"].replace("@SID@", sid)
        kind = case.get("kind", "http")
        if kind == "http":
            result = self._request(case, server, norm)
            return self._observe_http(case, result, norm)
        if kind == "sse":
            headers = case.get("headers") or {}
            status, raw_headers, frames = util.sse_open(server["port"], _path(case), server["token"],
                                                        headers=headers)
            return self._observe_sse(status, raw_headers, frames, norm)
        if kind == "sse_action":
            return self._observe_sse_action(case, server, norm)
        if kind == "agent_message":
            return self._observe_agent_message(case, side, server, norm, provider)
        if kind == "heartbeat":
            return self._observe_heartbeat(case, server, norm)
        if kind == "shutdown":
            return self._observe_shutdown(server)
        raise ValueError(f"unknown HTTP case kind {kind}")

    def _request(self, case: dict[str, Any], server: dict[str, Any], norm: Normalizer) -> util.HttpResult:
        method = case["method"]
        body = None
        if "json" in case:
            body = json.dumps(case["json"]).encode()
        elif "raw" in case:
            body = case["raw"].encode()
        headers = dict(case.get("headers") or {})
        auth = case.get("auth", "cookie")
        return util.http_request(server["port"], method, _path(case),
                                 None if auth == "none" else server["token"], body=body, headers=headers)

    def _observe_http(self, case: dict[str, Any], result: util.HttpResult, norm: Normalizer) -> dict[str, Any]:
        headers = _semantic_headers(result, norm)
        strategy = case.get("compare")
        content_type = (result.header_map().get("content-type") or [""])[0]
        if strategy is None:
            strategy = "json" if content_type.split(";")[0] in JSON_HEADERS else "text"
        if strategy == "json":
            try:
                body: Any = {"json": norm.json(json.loads(result.body or b"{}"))}
            except ValueError:
                body = {"json_error": norm.text(result.body)}
        elif strategy == "bytes":
            body = {"sha256": util.sha256(result.body), "bytes": len(result.body)}
        elif strategy == "status":
            body = {"bytes": len(result.body)}
        else:
            body = {"text": norm.text(result.body)}
        return {"status": result.status, "headers": headers, "body": body, "strategy": strategy,
                "transport_headers": _transport_headers(result, norm)}

    def _observe_sse(self, status: int, raw_headers: list[tuple[str, str]],
                     frames: list[dict[str, Any]], norm: Normalizer) -> dict[str, Any]:
        return {"status": status, "headers": _semantic_headers(util.HttpResult(status, raw_headers, b""), norm),
                "frames": [_frame(frame, norm) for frame in frames], "strategy": "sse"}

    def _observe_sse_action(self, case: dict[str, Any], server: dict[str, Any],
                            norm: Normalizer) -> dict[str, Any]:
        import http.client
        conn = http.client.HTTPConnection("127.0.0.1", server["port"], timeout=30)
        frames: list[dict[str, Any]] = []
        try:
            conn.request("GET", _path(case), headers={
                "Host": f"127.0.0.1:{server['port']}",
                "Authorization": f"Bearer {server['token']}",
            })
            response = conn.getresponse()
            action = util.http_request(server["port"], "POST", case["action_path"],
                                       server["token"], body=json.dumps(case.get("json") or {}).encode())
            buffer = ""
            deadline = time.monotonic() + float(case.get("max_seconds", 25))
            while time.monotonic() < deadline:
                chunk = response.read1(4096) if hasattr(response, "read1") else response.read(4096)
                if not chunk:
                    break
                buffer += chunk.decode("utf-8", "replace")
                while "\n\n" in buffer:
                    block, buffer = buffer.split("\n\n", 1)
                    frame = util.parse_sse_block(block)
                    frames.append(frame)
                    data = frame.get("data")
                    if isinstance(data, dict) and data.get("type") == "idle":
                        return {"status": response.status,
                                "action": {"status": action.status,
                                           "body": norm.json(json.loads(action.body or b"{}"))},
                                "frames": [_frame(frame, norm) for frame in frames], "strategy": "sse"}
            return {"status": response.status, "frames": [_frame(frame, norm) for frame in frames],
                    "strategy": "sse", "timed_out": True}
        except OSError as exc:
            return {"status": None, "error": type(exc).__name__, "frames": [_frame(f, norm) for f in frames],
                    "strategy": "sse"}
        finally:
            conn.close()

    def _observe_agent_message(self, case: dict[str, Any], side: dict[str, Any], server: dict[str, Any],
                               norm: Normalizer, provider: fake.FakeProvider | None) -> dict[str, Any]:
        sid = _sid(self.built, case)
        before = _session_state(server, sid)
        response = util.http_request(server["port"], "POST", f"/api/sessions/{sid}/message", server["token"],
                                     body=json.dumps(case.get("json") or {"text": "hello from parity"}).encode())
        state = before
        turn_seen = response.status != 200          # a rejected message never starts a turn: nothing to wait for
        deadline = time.monotonic() + float(case.get("max_seconds", 40))
        while time.monotonic() < deadline:
            state = _session_state(server, sid)
            if (state.get("busy")
                    or state.get("model_calls", 0) > before.get("model_calls", 0)
                    or state.get("items", 0) > before.get("items", 0)):
                # The POST answers "started" before the turn flips `busy`; sampling once was the race that made
                # this case drift (an early sample saw the pre-turn state and stopped waiting).
                turn_seen = True
            if turn_seen and not state.get("busy"):
                break
            time.sleep(0.2)
        if turn_seen:
            # After the turn reports idle, 0.1.3 starts its auto-title model call in a background thread
            # (control.Control.name). Reading state/journal right away is the second half of the same race, so
            # give the thread the fixed moment it needs and then require two quiet samples.
            time.sleep(float(case.get("settle_seconds", 0.8)))
            quiet_deadline = time.monotonic() + float(case.get("max_settle_seconds", 5.0))
            last: tuple[Any, ...] | None = None
            quiet = 0
            while time.monotonic() < quiet_deadline:
                state = _session_state(server, sid)
                snapshot = (state.get("model_calls"), state.get("items"), state.get("title"))
                if snapshot == last:
                    quiet += 1
                    if quiet >= 2:
                        break
                else:
                    quiet = 0
                    last = snapshot
                time.sleep(0.25)
        journal = _journal_state(side, sid, norm)
        keys = ("title", "model", "reasoning_effort", "provider", "model_calls", "items", "context_tokens",
                "context_window", "busy", "undo_off", "commands")
        return {
            "status": response.status,
            "response": norm.json(json.loads(response.body or b"{}")),
            "state": {key: norm.json(state.get(key), key) for key in keys if key in state},
            "journal": journal,
            "strategy": "agent",
        }

    def _observe_heartbeat(self, case: dict[str, Any], server: dict[str, Any], norm: Normalizer) -> dict[str, Any]:
        import http.client
        conn = http.client.HTTPConnection("127.0.0.1", server["port"], timeout=30)
        comments: list[str] = []
        try:
            conn.request("GET", _path(case), headers={
                "Host": f"127.0.0.1:{server['port']}",
                "Authorization": f"Bearer {server['token']}",
            })
            response = conn.getresponse()
            deadline = time.monotonic() + float(case.get("seconds", 17))
            buffer = ""
            while time.monotonic() < deadline:
                chunk = response.read1(4096) if hasattr(response, "read1") else response.read(4096)
                if not chunk:
                    break
                buffer += chunk.decode("utf-8", "replace")
            for line in buffer.split("\n"):
                if line.startswith(":"):
                    comments.append(line[1:].strip())
        except OSError as exc:
            return {"error": type(exc).__name__, "comments": comments}
        finally:
            conn.close()
        return {"status": 200, "comments": comments, "strategy": "heartbeat"}

    def _observe_shutdown(self, server: dict[str, Any]) -> dict[str, Any]:
        try:
            result = util.http_request(server["port"], "POST", "/api/shutdown", server["token"], body=b"{}",
                                       timeout=5.0)
            return {"status": result.status, "body": result.body.decode("utf-8", "replace")}
        except OSError as exc:
            return {"status": "connection-drop", "error": type(exc).__name__}

    # -- comparison -------------------------------------------------------------------------------------
    def diff(self, case: dict[str, Any], expected: dict[str, Any],
             actual: dict[str, Any]) -> tuple[list[str], dict[str, bool]]:
        fields: dict[str, bool] = {"status": True, "headers": True, "body": True}
        diffs: list[str] = []
        if expected.get("status") != actual.get("status"):
            fields["status"] = False
            diffs.append(f"status: {expected.get('status')} != {actual.get('status')}")
        exp_headers, act_headers = expected.get("headers") or {}, actual.get("headers") or {}
        for name in sorted(set(exp_headers) | set(act_headers)):
            left, right = exp_headers.get(name), act_headers.get(name)
            if left != right:
                fields["headers"] = False
                if left is None:
                    diffs.append(f"header {name}: only in port ({right})")
                elif right is None:
                    diffs.append(f"header {name}: missing in port (upstream {left})")
                else:
                    diffs.append(f"header {name}: {left} != {right}")
        strategy = expected.get("strategy")
        if strategy == "sse":
            diffs += _diff_frames(expected.get("frames") or [], actual.get("frames") or [])
        elif strategy == "agent":
            for field in ("status", "response", "state", "journal"):
                if expected.get(field) != actual.get(field):
                    fields["body"] = False
                    diffs += [f"{field}: {item}" for item in
                              first_json_diff(expected.get(field), actual.get(field), field)]
        elif strategy == "heartbeat":
            if bool(expected.get("comments")) != bool(actual.get("comments")):
                fields["body"] = False
                diffs.append(f"heartbeat: upstream {expected.get('comments')} != port {actual.get('comments')}")
        else:
            if expected.get("body") != actual.get("body"):
                fields["body"] = False
                for key in sorted(set(expected.get("body") or {}) | set(actual.get("body") or {})):
                    left = (expected.get("body") or {}).get(key)
                    right = (actual.get("body") or {}).get(key)
                    if left == right:
                        continue
                    if isinstance(left, str) and isinstance(right, str):
                        diffs += first_text_diff(left, right, f"body.{key}")
                    else:
                        diffs += [f"body.{key}: {item}" for item in first_json_diff(left, right, f"body.{key}")]
        return diffs, fields

    # -- driver -----------------------------------------------------------------------------------------
    def run(self, update: bool, case_filter: str | None) -> dict[str, Any]:
        if self.built is None:
            self._build()
        groups = self.spec["groups"]
        results: list[dict[str, Any]] = []
        wanted = config.wanted_cases(case_filter)
        for group in groups:
            cases = group["cases"]
            if wanted:
                cases = [case for case in cases if case["name"] in wanted]
                if not cases:
                    continue
            if update:
                observed = self._run_side(group, cases, "python")
                for case in cases:
                    record = {
                        "schema": 1, "suite": "http", "case": case["name"], "source": self.source,
                        "input": {"method": case.get("method"), "path": case.get("path"),
                                  "kind": case.get("kind", "http")},
                        "expect": observed[case["name"]],
                    }
                    if case.get("note"):
                        record["note"] = case["note"]
                    config.write_baseline(case["name"], record)
                if group.get("baseline_only"):
                    continue
                live_rust = self._run_side(group, cases, "rust")
                for case in cases:
                    name = case["name"]
                    diffs, fields = self.diff(case, observed[name], live_rust.get(name, {}))
                    results.append({"name": name, "suite": "http", "group": group["name"],
                                    "differences": diffs, "fields": fields, "baseline": "stored",
                                    "baseline_drift": [], "expected": observed[name],
                                    "actual": live_rust.get(name, {})})
                continue
            if group.get("baseline_only"):
                observed = self._run_side(group, cases, "rust")
                for case in cases:
                    baseline = config.read_baseline(case["name"])
                    if baseline is None:
                        results.append({"name": case["name"], "suite": "http", "group": group["name"],
                                        "differences": ["no baseline; run --update-baselines"], "fields": {}})
                        continue
                    diffs, fields = self.diff(case, baseline["expect"], observed[case["name"]])
                    results.append({"name": case["name"], "suite": "http", "group": group["name"],
                                    "differences": diffs, "fields": fields, "baseline": "stored",
                                    "baseline_drift": [], "expected": baseline["expect"],
                                    "actual": observed[case["name"]],
                                    "note": "upstream expectation captured by --update-baselines; the "
                                            f"{group.get('note', 'slow')} case is not re-run live"})
                continue
            live_python = self._run_side(group, cases, "python")
            live_rust = self._run_side(group, cases, "rust")
            for case in cases:
                name = case["name"]
                baseline = config.read_baseline(name)
                expected = live_python[name]
                drift: list[str] = []
                if baseline is not None and baseline["expect"] != expected:
                    drift, _ = self.diff(case, baseline["expect"], expected)
                diffs, fields = self.diff(case, expected, live_rust.get(name, {}))
                results.append({"name": name, "suite": "http", "group": group["name"],
                                "differences": diffs, "fields": fields,
                                "baseline": "stored" if baseline is not None else "live",
                                "baseline_drift": drift, "expected": expected,
                                "actual": live_rust.get(name, {})})
        return {"suite": "http", "title": self.name, "results": results, "update": update}

    def _run_side(self, group: dict[str, Any], cases: list[dict[str, Any]],
                  kind: str) -> dict[str, dict[str, Any]]:
        side = self._side(kind)
        provider = None
        if group.get("provider"):
            provider = fake.FakeProvider(group["provider"])
            provider.__enter__()
            for sid_name in group.get("patch_sessions", ["session_a"]):
                sid = _sid(self.built, {"sid": sid_name})
                fixtures.point_session_at_provider(side, sid, provider.url)
        if group.get("settings_patch"):
            _patch_settings(side, group["settings_patch"],
                            provider.url if provider is not None else "")
        server = self._start(side)
        observed: dict[str, dict[str, Any]] = {}
        try:
            for case in cases:
                try:
                    observed[case["name"]] = self._observe(case, side, server, provider)
                except OSError as exc:
                    observed[case["name"]] = {"status": None, "error": type(exc).__name__,
                                              "strategy": case.get("compare", "http")}
        finally:
            self._stop(side, server)
            if provider is not None:
                provider.__exit__(None, None, None)
        return observed


def _sid(built: dict[str, Any] | None, case: dict[str, Any]) -> str:
    assert built is not None
    key = case.get("sid", "session_a")
    return built[key]


def _patch_settings(side: dict[str, Any], patch: dict[str, Any], provider_url: str) -> None:
    """Merge a group's fixture settings into the side's config.json; ``@FAKE@`` becomes this side's provider URL.

    The models route reads the *home settings* (connections are saved there), so a group that needs a saved
    connection points it at its own scripted provider here, exactly as `point_session_at_provider` does for a
    session's config.
    """
    path = side["home"] / "config.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            data = {}
    except (OSError, ValueError):
        data = {}
    rendered = json.loads(json.dumps(patch).replace("@FAKE@", provider_url))
    for key, value in rendered.items():
        if isinstance(value, dict) and isinstance(data.get(key), dict):
            data[key].update(value)
        else:
            data[key] = value
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1) + "\n", encoding="utf-8")


def _path(case: dict[str, Any]) -> str:
    return case["path"]


def _semantic_headers(result: util.HttpResult, norm: Normalizer) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {}
    for name, value in result.header_map().items():
        if name in TRANSPORT_HEADERS:
            continue
        out[name] = [norm.text(item) for item in value]
    return out


def _transport_headers(result: util.HttpResult, norm: Normalizer) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {}
    for name, value in result.header_map().items():
        if name in TRANSPORT_HEADERS:
            out[name] = [norm.text(item) for item in value]
    return out


def _frame(frame: dict[str, Any], norm: Normalizer) -> dict[str, Any]:
    data = frame.get("data")
    return {
        "id": norm.text(str(frame.get("id", ""))),
        "data": norm.json(data) if isinstance(data, (dict, list)) else norm.text(str(data)),
        "comments": frame.get("comments", []),
    }


def _diff_frames(expected: list[dict[str, Any]], actual: list[dict[str, Any]]) -> list[str]:
    diffs: list[str] = []
    exp_types = [_frame_type(frame) for frame in expected]
    act_types = [_frame_type(frame) for frame in actual]
    if exp_types != act_types:
        diffs.append(f"sse frame types: {exp_types} != {act_types}")
    for index in range(min(len(expected), len(actual))):
        if expected[index].get("data") != actual[index].get("data"):
            diffs += [f"sse frame {index + 1}: {item}"
                      for item in first_json_diff(expected[index].get("data"), actual[index].get("data"))]
    return diffs[:20]


def _frame_type(frame: dict[str, Any]) -> str:
    data = frame.get("data")
    if isinstance(data, dict):
        return str(data.get("type", "?"))
    return "comment" if frame.get("comments") else "?"


def _session_state(server: dict[str, Any], sid: str) -> dict[str, Any]:
    try:
        current = util.http_request(server["port"], "GET", f"/api/sessions/{sid}", server["token"])
        loaded = json.loads(current.body or b"{}")
    except (OSError, ValueError):
        return {}
    state = loaded.get("state") if isinstance(loaded, dict) else None
    return state if isinstance(state, dict) else {}


def _journal_state(side: dict[str, Any], sid: str, norm: Normalizer) -> list[dict[str, Any]]:
    path = side["home"] / "sessions" / sid / "log" / "journal.jsonl"
    if not path.is_file():
        return []
    out: list[dict[str, Any]] = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.strip():
            continue
        try:
            item = json.loads(line)
        except ValueError:
            out.append({"unparsable": norm.text(line)})
            continue
        kind = item.get("kind")
        if kind in {"model_call", "tool_call", "tool_result", "assistant", "finish"}:
            out.append(norm.json(item))
    return out
