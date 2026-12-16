"""Generate the A-M3-01/02/05 golden fixture by running the Python runtime headless against a scripted server.

Run with the FreeHand virtualenv (it needs the Python runtime, not the Rust workspace):

    & E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe tools\\m3_parity\\make_golden.py

Everything it writes stays inside the workspace:

    target/m3-parity/home    FREEHAND_HOME (sessions, settings)  — disposable
    target/m3-parity/work    the session's cwd and task           — disposable
    crates/freehand-agent/tests/fixtures/headless/  the golden fixture (committed)

The fixture is the *original* output, never hand-edited: `transcript.json`, `result.md`, `.state/meta.json`,
`log/journal.jsonl`, the `task.md` the run was given, the session `config.json`, and — for evidence — the exact
response bytes the server sent and the request bodies it received.
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FIXTURES = ROOT / "crates" / "freehand-agent" / "tests" / "fixtures" / "headless"
SCRATCH = ROOT / "target" / "m3-parity"
HOME = SCRATCH / "home"
WORK = SCRATCH / "work"
PYTHON = Path(os.environ.get("FREEHAND_PYTHON") or r"E:\Agent\FreeHand\.venv\Scripts\python.exe")
TASK = "M3 parity check: run the scripted tool call, then report what happened."
API_KEY_ENV = "M3_PARITY_API_KEY"


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def main() -> int:
    sys.path.insert(0, str(HERE))
    from fake_chat import FakeChat

    script = json.loads((HERE / "script.json").read_text(encoding="utf-8"))

    if FIXTURES.exists():
        shutil.rmtree(FIXTURES)
    FIXTURES.mkdir(parents=True)
    for path in (HOME, WORK):
        if path.exists():
            shutil.rmtree(path)
        path.mkdir(parents=True)

    env = dict(os.environ)
    env["FREEHAND_HOME"] = str(HOME)
    env[API_KEY_ENV] = "m3-parity-not-a-real-key"
    env.pop("OPENAI_API_KEY", None)

    with FakeChat(script, record_dir=FIXTURES / "record") as server:
        argv = [
            str(PYTHON), "-m", "freehand", "-p", TASK,
            "--provider", "openai-chat",
            "--api-base", server.url,
            "--api-key-env", API_KEY_ENV,
            "--model", "m3-parity-model",
        ]
        (SCRATCH / "command.txt").write_text(" ".join(argv) + "\n", encoding="utf-8")
        proc = subprocess.run(argv, cwd=WORK, env=env, capture_output=True, text=True, timeout=180)
        (SCRATCH / "stdout.txt").write_text(proc.stdout, encoding="utf-8")
        (SCRATCH / "stderr.txt").write_text(proc.stderr, encoding="utf-8")
        print(f"freehand exit={proc.returncode}")
        if proc.returncode != 0:
            print(proc.stderr[-4000:], file=sys.stderr)
            return 1

    sessions = sorted((HOME / "sessions").iterdir(), key=lambda p: p.stat().st_mtime)
    if len(sessions) != 1:
        print(f"expected one session under {HOME / 'sessions'}, found {sessions}", file=sys.stderr)
        return 1
    session = sessions[0]

    wanted = {
        "transcript.json": session / "transcript.json",
        "result.md": session / "log" / "result.md",
        "meta.json": session / ".state" / "meta.json",
        "journal.jsonl": session / "log" / "journal.jsonl",
        "task.md": session / "task.md",
        "config.json": session / "config.json",
        "prompt.md": session / "prompt.md",
    }
    for name, source in wanted.items():
        if not source.is_file():
            print(f"missing {name} at {source}", file=sys.stderr)
            return 1
        shutil.copyfile(source, FIXTURES / name)

    # Two files are written by the runtime with `Path.write_text()`, which on Windows translates every `\n` to
    # `\r\n`; `transcript.json` and `meta.json` go through `write_bytes` and carry LF already. The fixture stores the
    # *logical* (LF) text for those two, because that is what the specification states (`result.md` is
    # `# {status}\n\n{summary}\n`, A-M3-03; `task.md` is read back with universal newlines, so the model sees LF).
    # The on-disk bytes are kept as evidence in `record/`.
    raw_result = (FIXTURES / "result.md").read_bytes()
    raw_task = (FIXTURES / "task.md").read_bytes()
    (FIXTURES / "result.md").write_bytes((FIXTURES / "result.md").read_text(encoding="utf-8").encode("utf-8"))
    (FIXTURES / "task.md").write_bytes((FIXTURES / "task.md").read_text(encoding="utf-8").encode("utf-8"))
    (FIXTURES / "record" / "result.md.on-disk").write_bytes(raw_result)
    (FIXTURES / "record" / "task.md.on-disk").write_bytes(raw_task)

    transcript = (FIXTURES / "transcript.json").read_bytes()
    meta = json.loads((FIXTURES / "meta.json").read_text(encoding="utf-8"))
    print(f"transcript {len(transcript)} bytes sha={sha256(transcript)}")
    print(f"meta status={meta.get('status')} counters={ {k: meta.get(k) for k in ('model_calls', 'tool_calls', 'bash_calls', 'input_tokens', 'output_tokens', 'cached_tokens', 'reasoning_tokens', 'cost_usd', 'transcript_edits', 'crashes')} }")

    # A status line carrying a non-zero minute count would make the fixture depend on how long this run took.
    text = transcript.decode("utf-8")
    if "0.0 min elapsed" not in text:
        print("WARNING: the fixture's status line is not '0.0 min elapsed'; the Rust test injects a frozen clock, "
              "so it cannot reproduce a non-zero minute value.", file=sys.stderr)

    manifest = {
        "generated_by": "tools/m3_parity/make_golden.py",
        "python": sys.version,
        "argv": argv,
        "workdir": str(WORK),
        "freehand_home": str(HOME),
        "session": session.name,
        "transcript_bytes": len(transcript),
        "transcript_sha256": sha256(transcript),
        "meta_transcript_sha": meta.get("transcript_sha"),
        "sse_sha256": {p.name: sha256(p.read_bytes()) for p in sorted((FIXTURES / "record").glob("*.sse"))},
        "newline_evidence": {
            "result.md.on-disk_sha256": sha256(raw_result),
            "task.md.on-disk_sha256": sha256(raw_task),
        },
        "notes": [
            "The scripted tool call is a command the harness kills at its 1 s timeout. A command that exits normally "
            "ends its tool result with '[exit {rc}, {dur:.1f}s]', which carries wall-clock time and therefore cannot "
            "be byte-equal between two processes; the timeout tail ('[killed after 1s timeout]') is the only "
            "duration-free tool result, so it is the one A-M3-01 can compare byte for byte.",
            "task.md carries the absolute workdir and the date, so the Rust side reads this exact fixture instead of "
            "re-rendering a context block; that keeps the first transcript item identical without normalisation.",
            "result.md and task.md are stored with LF. Python's Path.write_text() translated them to CRLF on Windows; "
            "the on-disk bytes are kept in record/*.on-disk. LF is the form the specification states (A-M3-03) and "
            "the form a POSIX run produces, so the comparison is against the contract, not against a Windows "
            "text-mode artefact.",
        ],
    }
    (FIXTURES / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
