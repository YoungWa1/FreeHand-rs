"""Fake `freehand.copilot_bridge` for `crates/freehand-server/tests/copilot_signin.rs`.

The Rust side spawns the module named by `FREEHAND_COPILOT_PYTHON` as `python -u -m freehand.copilot_bridge`; the
test puts this file at `<tmp>/freehand/copilot_bridge.py` and a stub `copilot.py` beside it, then points `PYTHONPATH`
at that directory. The import probe `import copilot, freehand.copilot_bridge` therefore succeeds exactly the way the
real `freehand-ai[copilot]` extra makes it succeed.

It speaks the frozen line protocol documented in `freehand_core::copilot::wire` and records a start per process through
`FAKE_COPILOT_COUNTER`, so the server's "one sign-in at a time" rule can be asserted.
"""
import json
import os
import sys
import time


def emit(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def main():
    counter = os.environ.get("FAKE_COPILOT_COUNTER")
    if counter:
        with open(counter, "a", encoding="utf-8") as handle:
            handle.write("start\n")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        request = json.loads(line)
        operation = request.get("operation")
        if operation == "login":
            delay = float(os.environ.get("FAKE_COPILOT_LOGIN_DELAY", "0") or "0")
            if delay:
                time.sleep(delay)
            emit({"login": {"url": "https://github.com/login/device", "code": "ABCD-1234"}})
            emit({"result": {"authenticated": True, "login": "octocat"}})
        elif operation in ("logout",):
            emit({"result": {"authenticated": False}})
        elif operation == "status":
            emit({"result": {"authenticated": True, "login": "octocat"}})
        elif operation == "models":
            emit({"result": {
                "status": {"authenticated": True, "login": "octocat"},
                "models": [{"slug": "auto", "name": "Auto"}, {"slug": "gpt-5", "name": "GPT-5"}],
            }})
        else:
            emit({"error": "Unknown Copilot adapter operation.", "status": 400})


# Only when run as `python -m freehand.copilot_bridge` does the adapter serve; the `available()` probe imports this
# module too, and must not start reading stdin.
if __name__ == "__main__":
    main()
