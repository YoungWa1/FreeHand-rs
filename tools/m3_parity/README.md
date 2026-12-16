# M3 headless parity fixture

Produces the golden fixture for `A-M3-01` / `A-M3-02` / `A-M3-05`, and the recorded SSE bytes the Rust test
(`crates/freehand-agent/tests/m3_headless_parity.rs`) replays through the real send layer.

```powershell
& "E:\Agent\FreeHand\.venv\Scripts\python.exe" tools\m3_parity\make_golden.py
```

`FREEHAND_PYTHON` overrides the interpreter path. Everything disposable goes under `target/m3-parity/`
(`home/` is `FREEHAND_HOME`, `work/` is the session's cwd), so the run writes nothing outside the workspace and no
real model API is contacted.

## What it does

1. `fake_chat.py` serves the script in `script.json` as a Chat Completions SSE stream on `127.0.0.1:0`, recording
   every request body and every response body byte for byte under `tests/fixtures/headless/record/`.
2. The Python runtime runs headless against it:
   `python -m freehand -p <task> --provider openai-chat --api-base http://127.0.0.1:<port>/v1 --api-key-env …`.
3. What the runtime wrote is copied out unedited: `transcript.json`, `result.md`, `meta.json`, `journal.jsonl`,
   `task.md`, `config.json`, `prompt.md`.

## Two deliberate fixture notes (also in `manifest.json`)

- **The tool call is a timeout, not a normal exit.** A normally-exited bash call ends its tool result with
  `[exit {rc}, {dur:.1f}s]`, and `dur` is wall-clock time, so no two processes can produce the same bytes. The only
  duration-free tool result upstream writes is `[killed after {timeout}s timeout]`, so the script asks for
  `sleep 5` with `timeout_s: 1`. Everything else in the transcript (item order, usage, status lines, JSON spelling,
  the `1e-05`/`1e+16` argument literals) is a normal run.
- **`task.md` and `result.md` are stored with LF.** `Path.write_text()` translated them to CRLF on Windows; the
  on-disk bytes are kept as `record/*.on-disk`. LF is the form the specification states (`A-M3-03`) and the form a
  POSIX run produces.
