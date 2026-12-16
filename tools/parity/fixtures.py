"""Build the starting state both sides are given, by running the *upstream* runtime (`python -m freehand`).

Nothing here is hand-written behaviour: sessions, traces, ``auth.json``, ``config.json`` and the MCP server entry
are produced by real upstream commands against the scripted provider in ``fake.py``. The builder runs once per
``tools/parity.py`` invocation; each side then gets a byte-identical copy with the build paths rewritten.
"""
from __future__ import annotations

import base64
import json
import time
from pathlib import Path
from typing import Any

from . import config, fake, util

# A valid 1x1 PNG; file routes sniff image types from the bytes, so this is what makes G16/G18 predictable.
ONE_PX_PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)
NOT_A_REAL_KEY = "sk-parity-not-a-real-key"


def _write_work(work: Path) -> None:
    work.mkdir(parents=True, exist_ok=True)
    (work / "README.md").write_text("# parity work\n\nthe fixture working directory\n", encoding="utf-8")
    (work / "notes.txt").write_text("first line\nsecond line\n", encoding="utf-8")
    (work / "data.csv").write_text("name,value\nalpha,1\nbeta,2\n", encoding="utf-8")
    (work / "image.png").write_bytes(ONE_PX_PNG)
    (work / "doc.pdf").write_bytes(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\ntrailer\n<<>>\n%%EOF\n")
    (work / "fake_mcp.py").write_text(fake.FAKE_MCP, encoding="utf-8")
    # A document the file routes classify as HTML (can_browse / preview_url): 0.1.3 serves it from the separate
    # read-only preview origin, so the preview case needs a real file with that suffix.
    (work / "page.html").write_text(
        "<!doctype html>\n<html><body><h1>Work page</h1><p>static fixture</p></body></html>\n", encoding="utf-8")


def _headless(python: Path, home: Path, work: Path, task: str, script: list[dict[str, Any]]) -> Path:
    env = util.clean_env({"FREEHAND_HOME": str(home)})
    with fake.FakeProvider(script) as provider:
        result = util.run(
            config.upstream_prefix(python),
            [
                "-p", task, "--provider", "openai-chat", "--api-base", provider.url,
                "--api-key-env", util.KEY_ENV, "--model", "parity-model",
            ],
            cwd=work, env=env, timeout=180,
        )
    if result["exit"] != 0:
        raise RuntimeError(f"fixture headless run failed: {result['stderr'][-3000:]}")
    session = util.newest_session(home)
    if session is None:
        raise RuntimeError("fixture headless run created no session")
    return session


def build(python: Path, root: Path, tool_python: Path) -> dict[str, Any]:
    """Produce the fixture home and work dir, and describe them."""
    util.rmtree(root)
    root.mkdir(parents=True, exist_ok=True)
    home = root / "home"
    work = root / "work"
    sub = work / "sub"
    for path in (home, work, sub):
        path.mkdir(parents=True, exist_ok=True)
    _write_work(work)
    env = util.clean_env({"FREEHAND_HOME": str(home)})

    session_a = _headless(python, home, work, "fixture task A", [{"content": "seed reply one"}])
    session_b = _headless(python, home, sub, "fixture task B", [{"content": "seed reply two"}])
    # A third session in its own directory, whose transcript is rewritten into the bare-list shape 0.1.3 also
    # reads (S13): `sessions list` must fall back to the bare list's first user message for the title. It is its
    # own directory so the lists that run in `work`/`sub` are unchanged.
    bare = work / "bare"
    bare.mkdir(parents=True, exist_ok=True)
    session_bare = _headless(python, home, bare, "bare transcript title line", [{"content": "bare reply"}])
    transcript = session_bare / "transcript.json"
    wrapped = json.loads(transcript.read_text(encoding="utf-8"))
    items = wrapped.get("items") if isinstance(wrapped, dict) else wrapped
    transcript.write_text(json.dumps(items, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")

    login = util.run(config.upstream_prefix(python), ["login", "openai"], cwd=work, env=env,
                     stdin=NOT_A_REAL_KEY + "\n")
    if login["exit"] != 0:
        raise RuntimeError(f"fixture login failed: {login['stderr'][-2000:]}")

    for name, extra in (
        ("fake", ["--", str(tool_python), str(work / "fake_mcp.py")]),
        ("remote-cat", ["--url", "http://127.0.0.1:9/mcp"]),
    ):
        added = util.run(config.upstream_prefix(python), ["mcp", "add", name, *extra], cwd=work, env=env)
        if added["exit"] != 0:
            raise RuntimeError(f"fixture mcp add {name} failed: {added['stderr'][-2000:]}")

    # Inputs the file/image routes read directly (not fixtures of behaviour, just bytes on disk).
    images = session_a / "images"
    images.mkdir(parents=True, exist_ok=True)
    (images / "0001.png").write_bytes(ONE_PX_PNG)
    queued = session_a / ".state" / "queue" / "images"
    queued.mkdir(parents=True, exist_ok=True)
    (queued / "0002.png").write_bytes(ONE_PX_PNG)

    # Old state for `gc --dry-run`: one trash entry, one orphaned session output, one snapshot whose workdir is gone.
    old = time.time() - 90 * 86400
    trash = home / "trash" / "20250101-000000-aaaaaa"
    trash.mkdir(parents=True)
    (trash / "transcript.json").write_text("{}\n", encoding="utf-8")
    outputs = session_b / "log" / "outputs"
    outputs.mkdir(parents=True, exist_ok=True)
    (outputs / "t999_c1.txt").write_text("stale output\n", encoding="utf-8")
    snapshot = home / "snapshots" / "deadrepo"
    snapshot.mkdir(parents=True)
    # A relative name that cannot exist: the gc output prints the entry's size, so an absolute build path would
    # make the recorded expectation depend on where the scratch tree happens to live.
    (snapshot / "workdir").write_text("gone-workdir-does-not-exist\n", encoding="utf-8")
    for path in (trash, trash / "transcript.json", outputs, outputs / "t999_c1.txt", snapshot,
                 snapshot / "workdir"):
        _age(path, old)

    # 0.1.3 gc fixtures (S18/S19): a trash entry whose directory is old but whose `.trashed-at` marker is new is
    # kept (the marker, not the directory mtime, is the age), and its trace stays because the session still exists
    # in the trash. A snapshot whose workdir is gone but whose repo is new is kept: an unmounted drive looks like a
    # deleted project, so 0.1.3 also requires the repo to be old.
    fresh_trash = home / "trash" / "20250102-000000-bbbbbb"
    fresh_trash.mkdir(parents=True)
    (fresh_trash / "transcript.json").write_text("{}\n", encoding="utf-8")
    trace = home / "trace" / "20250102-000000-bbbbbb"
    trace.mkdir(parents=True)
    (trace / "blobs.jsonl").write_text("", encoding="utf-8")
    for path in (fresh_trash, fresh_trash / "transcript.json", trace, trace / "blobs.jsonl"):
        _age(path, old)
    (fresh_trash / ".trashed-at").write_text("", encoding="utf-8")
    fresh_snapshot = home / "snapshots" / "freshrepo"
    fresh_snapshot.mkdir(parents=True)
    (fresh_snapshot / "workdir").write_text("also-gone-workdir-does-not-exist\n", encoding="utf-8")

    return {
        "root": root,
        "home": home,
        "work": work,
        "sub": sub,
        "bare": bare,
        "session_a": session_a.name,
        "session_b": session_b.name,
        "session_bare": session_bare.name,
        "session_a_cwd": work,
        "session_b_cwd": sub,
    }


def _age(path: Path, stamp: float) -> None:
    os_utime = __import__("os").utime
    try:
        os_utime(path, (stamp, stamp))
    except OSError:
        pass


def materialize(build: dict[str, Any], side_root: Path) -> dict[str, Any]:
    """Copy the fixture into a per-side root, rewriting the absolute build paths inside text files."""
    home = side_root / "home"
    work = side_root / "work"
    side_root.mkdir(parents=True, exist_ok=True)
    replacements = {
        str(build["home"]): str(home),
        str(build["work"]): str(work),
    }
    util.copy_tree(build["home"], home, replacements)
    util.copy_tree(build["work"], work, replacements)
    # keep the mtime layout of the trash/snapshot/output entries, which the copy does not carry
    old_root = side_root / "home"
    for relative, age_days in (
        ("trash/20250101-000000-aaaaaa", 90),
        ("trash/20250101-000000-aaaaaa/transcript.json", 90),
        ("trash/20250102-000000-bbbbbb", 90),
        ("trash/20250102-000000-bbbbbb/transcript.json", 90),
        ("trace/20250102-000000-bbbbbb", 90),
        ("trace/20250102-000000-bbbbbb/blobs.jsonl", 90),
        ("sessions/" + build["session_b"] + "/log/outputs", 90),
        ("sessions/" + build["session_b"] + "/log/outputs/t999_c1.txt", 90),
        ("snapshots/deadrepo", 90),
        ("snapshots/deadrepo/workdir", 90),
    ):
        _age(old_root / relative, time.time() - age_days * 86400)
    return {
        "root": side_root,
        "home": home,
        "work": work,
        "session_a": build["session_a"],
        "session_b": build["session_b"],
        "session_bare": build["session_bare"],
    }


def session_config(side: dict[str, Any], sid: str) -> Path:
    return side["home"] / "sessions" / sid / "config.json"


def point_session_at_provider(side: dict[str, Any], sid: str, url: str) -> None:
    """The fixture session's `api_base` names the fixture-run provider; a live case points it at its own."""
    path = session_config(side, sid)
    data = json.loads(path.read_text(encoding="utf-8"))
    data["api_base"] = url
    path.write_text(json.dumps(data, indent=1) + "\n", encoding="utf-8")
