"""Two-way session interoperability (docs/17 §2.1).

A seed session is produced by one runtime, then *both* runtimes continue it from an identical copy; the
continuation the producing runtime writes is the expectation. Seeds cover the boundaries docs/17 names: edited
transcripts, a 400 that rolls an edit back, compaction, a crash mid-tool-call, oversized model output, and CJK.
The session's transcript is compared byte for byte (J1); journals/meta after normalisation.
"""
from __future__ import annotations

import json
import shutil
import subprocess
import time
from pathlib import Path
from typing import Any

from . import config, fake, fixtures, util
from .normalize import Normalizer, first_json_diff, first_text_diff

META_KEYS = (
    "turn", "status", "model_calls", "tool_calls", "bash_calls", "input_tokens", "cached_tokens",
    "output_tokens", "reasoning_tokens", "cost_usd", "cost_known", "transcript_edits", "crashes",
)


class SessionSuite:
    name = "SESSION"

    def __init__(self, python: Path, rust: Path, tool_python: Path, work: Path) -> None:
        self.python = python
        self.rust = rust
        self.tool_python = tool_python
        self.work = work
        self.spec = config.load_cases("session")
        self.source = {"upstream": self.spec.get("source", {}), "lock": config.upstream_lock()}

    def cases(self) -> list[dict[str, Any]]:
        return self.spec["cases"]

    def _prefix(self, kind: str) -> list[str]:
        return config.upstream_prefix(self.python) if kind == "python" else [str(self.rust)]

    # -- seed -------------------------------------------------------------------------------------------
    def _headless_argv(self, task: str, provider_url: str) -> list[str]:
        return ["-p", task, "--provider", "openai-chat", "--api-base", provider_url,
                "--api-key-env", util.KEY_ENV, "--model", "parity-model"]

    def _seed(self, case: dict[str, Any], root: Path) -> tuple[Path, Path, str]:
        producer = "python" if case["direction"] == "py2rs" else "rust"
        home = root / "seed-home"
        work = root / "seed-work"
        home.mkdir(parents=True, exist_ok=True)
        work.mkdir(parents=True, exist_ok=True)
        env = util.clean_env({"FREEHAND_HOME": str(home)})
        seed = case["seed"]
        provider = fake.FakeProvider(seed["script"])
        provider.__enter__()
        try:
            argv = self._headless_argv(seed.get("task", f"seed for {case['name']}"), provider.url)
            if seed.get("crash"):
                result = _run_until_tool_call(self._prefix(producer), argv, cwd=work, env=env)
            else:
                result = util.run(self._prefix(producer), argv, cwd=work, env=env, timeout=180)
        finally:
            provider.__exit__(None, None, None)
        if not seed.get("crash") and result["exit"] != 0:
            raise RuntimeError(f"seed run failed for {case['name']}: {result['stderr'][-2500:]}")
        session = util.newest_session(home)
        if session is None:
            raise RuntimeError(f"seed run wrote no session for {case['name']}")
        sid = session.name
        self._apply_inputs(case, home, work, sid)
        return home, work, sid

    def _apply_inputs(self, case: dict[str, Any], home: Path, work: Path, sid: str) -> None:
        session = home / "sessions" / sid
        if "edit" in case:
            path = session / "transcript.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            items = data.get("items") or []
            target = None
            for item in reversed(items):
                if item.get("role") == "assistant" and isinstance(item.get("content"), str):
                    target = item
                    break
            if target is None:
                raise RuntimeError(f"{case['name']}: seed transcript has no editable assistant item")
            target["content"] = case["edit"]["content"]
            path.write_bytes((json.dumps(data, indent=1, ensure_ascii=False) + "\n").encode())
            session_files = sorted((home / "sessions").iterdir())
            meta_path = session / ".state" / "meta.json"
            if meta_path.is_file():
                meta = json.loads(meta_path.read_text(encoding="utf-8"))
                meta["transcript_sha"] = util.sha256(path.read_bytes())
                meta_path.write_text(json.dumps(meta, indent=1) + "\n", encoding="utf-8")
            _ = session_files
        if "config_patch" in case:
            path = session / "config.json"
            data = json.loads(path.read_text(encoding="utf-8"))
            data.update(case["config_patch"])
            path.write_text(json.dumps(data, indent=1) + "\n", encoding="utf-8")

    # -- continuation -----------------------------------------------------------------------------------
    def _continue(self, kind: str, seed_home: Path, seed_work: Path, sid: str,
                  resume: dict[str, Any], root: Path) -> dict[str, Any]:
        side_home = root / f"continue-{kind}-home"
        util.copy_tree(seed_home, side_home, {str(seed_home): str(side_home)})
        env = util.clean_env({"FREEHAND_HOME": str(side_home)})
        provider = fake.FakeProvider(resume["script"])
        provider.__enter__()
        try:
            fixtures.point_session_at_provider({"home": side_home}, sid, provider.url)
            argv = ["-p", resume.get("text", "continue"), "--resume", sid]
            if resume.get("extra_argv"):
                argv += resume["extra_argv"]
            result = util.run(self._prefix(kind), argv, cwd=seed_work, env=env, timeout=180)
        finally:
            provider.__exit__(None, None, None)
        # The continuation starts from a copy of the seed home, but journal entries the seed already wrote (a
        # tool_result's output path, for instance) still carry the *seed* home's absolute path: map that root too,
        # or the baseline depends on where the scratch tree lived on the recording machine.
        norm = Normalizer(str(side_home), str(seed_work), {str(seed_home): "<HOME>"})
        session = side_home / "sessions" / sid
        observation: dict[str, Any] = {
            "exit": result["exit"], "timed_out": result["timed_out"],
            "stdout": norm.text(result["stdout"]), "stderr_last": norm.last_line(result["stderr"]),
            "_stderr_raw": norm.text(result["stderr"]),
            "session_exists": session.is_dir(),
        }
        if not session.is_dir():
            return observation
        transcript = session / "transcript.json"
        if transcript.is_file():
            raw = transcript.read_bytes()
            try:
                items = json.loads(raw).get("items") or []
            except ValueError:
                items = []
            observation["transcript"] = {"raw_sha256": util.sha256(raw),
                                         "items": len(items),
                                         "normalized": norm.json_bytes(raw)}
        result_md = session / "log" / "result.md"
        if result_md.is_file():
            observation["result_md"] = norm.text(result_md.read_bytes())
        meta = session / ".state" / "meta.json"
        if meta.is_file():
            data = norm.json(json.loads(meta.read_text(encoding="utf-8")))
            observation["meta"] = {key: data.get(key) for key in META_KEYS if key in data}
        journal = session / "log" / "journal.jsonl"
        if journal.is_file():
            observation["journal"] = [norm.json(json.loads(line))
                                      for line in journal.read_text(encoding="utf-8").splitlines()
                                      if line.strip()]
        return observation

    def _seed_summary(self, seed_home: Path, sid: str) -> dict[str, Any]:
        session = seed_home / "sessions" / sid
        transcript = session / "transcript.json"
        try:
            items = len(json.loads(transcript.read_text(encoding="utf-8")).get("items") or [])
        except (OSError, ValueError):
            items = 0
        return {"items": items}

    # -- comparison -------------------------------------------------------------------------------------
    def diff(self, case: dict[str, Any], expected: dict[str, Any],
             actual: dict[str, Any]) -> tuple[list[str], dict[str, Any]]:
        diffs: list[str] = []
        info: dict[str, Any] = {}
        if expected.get("exit") != actual.get("exit"):
            diffs.append(f"exit: {expected.get('exit')} != {actual.get('exit')} "
                         f"(timed out: {actual.get('timed_out')})")
        if expected.get("stdout") != actual.get("stdout"):
            diffs += first_text_diff(expected.get("stdout", ""), actual.get("stdout", ""), "stdout")
        if expected.get("stderr_last") != actual.get("stderr_last"):
            diffs.append(f"stderr last line: {expected.get('stderr_last')!r} != "
                         f"{actual.get('stderr_last')!r}")
        info["stderr_identical"] = expected.get("_stderr_raw") == actual.get("_stderr_raw")
        left, right = expected.get("transcript"), actual.get("transcript")
        if left is None or right is None:
            if (left is None) != (right is None):
                diffs.append("transcript.json: one side has no transcript")
        else:
            info["transcript_raw_equal"] = left.get("raw_sha256") == right.get("raw_sha256")
            if not info["transcript_raw_equal"]:
                diffs += first_text_diff(left.get("normalized", ""), right.get("normalized", ""),
                                         "transcript.json")
        for field in ("result_md", "meta"):
            exp_value = expected.get(field)
            act_value = actual.get(field)
            if exp_value != act_value:
                if field == "result_md":
                    diffs += first_text_diff(exp_value or "", act_value or "", "result.md")
                else:
                    diffs += [f"meta: {item}" for item in first_json_diff(exp_value, act_value, "meta")]
        exp_journal, act_journal = expected.get("journal") or [], actual.get("journal") or []
        if len(exp_journal) != len(act_journal):
            diffs.append(f"journal: {len(exp_journal)} lines != {len(act_journal)}")
        for index, (lvalue, rvalue) in enumerate(zip(exp_journal, act_journal)):
            if lvalue != rvalue:
                diffs += [f"journal line {index + 1}: {item}"
                          for item in first_json_diff(lvalue, rvalue)]
        info["continued"] = bool(actual.get("session_exists")) and actual.get("transcript") is not None
        return diffs, info

    # -- driver -----------------------------------------------------------------------------------------
    def run(self, update: bool, case_filter: str | None) -> dict[str, Any]:
        cases = self.cases()
        wanted = config.wanted_cases(case_filter)
        if wanted:
            cases = [case for case in cases if case["name"] in wanted]
            if not cases:
                raise SystemExit(f"no session case named {case_filter}")
        results: list[dict[str, Any]] = []
        for case in cases:
            root = self.work / f"session-{case['name']}"
            util.rmtree(root)
            root.mkdir(parents=True)
            seed_home, seed_work, sid = self._seed(case, root)
            seed_summary = self._seed_summary(seed_home, sid)
            producer = "python" if case["direction"] == "py2rs" else "rust"
            consumer = "rust" if producer == "python" else "python"
            resume = case["resume"]
            expected = self._continue(producer, seed_home, seed_work, sid, resume, root)
            if update:
                config.write_baseline(case["name"], {
                    "schema": 1, "suite": "session", "case": case["name"],
                    "direction": case["direction"], "producer": producer, "source": self.source,
                    "seed": {"script": case["seed"]["script"], "edit": case.get("edit"),
                             "config_patch": case.get("config_patch")},
                    "input": {"text": resume.get("text"), "script": resume.get("script")},
                    "expect": expected,
                }, side=producer)
            baseline = config.read_baseline(case["name"], producer)
            actual = self._continue(consumer, seed_home, seed_work, sid, resume, root)
            comparison_expectation = baseline["expect"] if baseline is not None else expected
            diffs, info = self.diff(case, comparison_expectation, actual)
            drift: list[str] = []
            if baseline is not None and baseline["expect"] != expected:
                drift, _ = self.diff(case, baseline["expect"], expected)
            info["seed_items"] = seed_summary["items"]
            info["consumer_session_items"] = (actual.get("transcript") or {}).get("items")
            results.append({
                "name": case["name"], "suite": "session", "direction": case["direction"],
                "producer": producer, "consumer": consumer,
                "differences": diffs, "info": info, "baseline": "stored" if baseline else "live",
                "baseline_drift": drift, "expected": expected, "actual": actual,
            })
        return {"suite": "session", "title": self.name, "results": results, "update": update}


def _run_until_tool_call(prefix: list[str], argv: list[str], cwd: Path, env: dict[str, str],
                         timeout: float = 90) -> dict[str, Any]:
    """Start a headless run, kill it once the journal records a tool_call (a crash mid-tool boundary)."""
    argv = [*prefix, *argv]
    started = time.monotonic()
    proc = subprocess.Popen(argv, cwd=str(cwd), env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    home = Path(env["FREEHAND_HOME"])
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        session = util.newest_session(home)
        if session is not None:
            journal = session / "log" / "journal.jsonl"
            if journal.is_file():
                try:
                    text = journal.read_text(encoding="utf-8", errors="replace")
                except OSError:
                    text = ""
                if '"kind": "tool_call"' in text or '"kind":"tool_call"' in text:
                    break
        time.sleep(0.05)
    subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
    out, err = proc.communicate(timeout=30)
    return {"exit": proc.returncode, "stdout": (out or b"").decode("utf-8", "replace"),
            "stderr": (err or b"").decode("utf-8", "replace"),
            "duration_s": round(time.monotonic() - started, 3), "timed_out": False}
