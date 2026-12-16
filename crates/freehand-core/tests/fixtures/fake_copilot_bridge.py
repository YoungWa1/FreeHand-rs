"""Fake `freehand.copilot_bridge` used by `crates/freehand-core/tests/copilot.rs`.

It speaks the frozen line protocol documented in `crates/freehand-core/src/copilot.rs` (`wire`) and records what a
test asks it to record through the environment:

* ``FAKE_BRIDGE_COUNTER`` — append one line every time the adapter process starts (reuse/restart tests);
* ``FAKE_BRIDGE_ENV_OUT`` — write the selected variables this adapter can see (environment-scrubbing test);
* ``FAKE_BRIDGE_LOG`` — append every request line verbatim (protocol-shape test).

The module is copied to ``<tmp>/freehand/copilot_bridge.py`` so ``python -m freehand.copilot_bridge`` runs it, and it
can also be passed as a script to ``Bridge::with_command_for_test``. Side effects live behind ``__main__`` because the
same file is *imported* by the ``available()`` probe.
"""
import json
import os
import sys
import time

OBSERVED_ENV = (
    "FREEHAND_KEEP",
    "COPILOT_PROVIDER",
    "COPILOT_PROVIDER_ANY",
    "GITHUB_COPILOT_API_TOKEN",
    "COPILOT_API_URL",
)


def emit(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def main():
    # Lets the large-request test fill the pipe before this adapter starts reading stdin.
    delay = float(os.environ.get("FAKE_BRIDGE_STARTUP_DELAY") or 0)
    if delay:
        time.sleep(delay)

    counter = os.environ.get("FAKE_BRIDGE_COUNTER")
    if counter:
        with open(counter, "a", encoding="utf-8") as handle:
            handle.write("start\n")

    env_out = os.environ.get("FAKE_BRIDGE_ENV_OUT")
    if env_out:
        with open(env_out, "w", encoding="utf-8") as handle:
            for name in OBSERVED_ENV:
                value = os.environ.get(name)
                handle.write("{0}={1}\n".format(name, "" if value is None else value))

    log = os.environ.get("FAKE_BRIDGE_LOG")
    for line in sys.stdin:
        if log:
            with open(log, "a", encoding="utf-8") as handle:
                handle.write(line)
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
        except ValueError:
            sys.stdout.write("this is not json\n")
            sys.stdout.flush()
            sys.exit(0)

        operation = request.get("operation")
        if operation == "status":
            emit({"result": {"authenticated": True, "login": "octocat"}})
        elif operation == "login":
            emit({"login": {"url": "https://github.com/login/device", "code": "ABCD-1234"}})
            emit({"result": {"authenticated": True, "login": "octocat"}})
        elif operation == "logout":
            emit({"result": {"authenticated": False, "login": ""}})
        elif operation == "models":
            emit({"result": {"status": {"authenticated": True},
                             "models": [{"slug": "gpt-4o", "name": "GPT-4o"}]}})
        elif operation == "call":
            prompt = request.get("prompt")
            if prompt == "__invalid_json__":
                sys.stdout.write("not json at all\n")
                sys.stdout.flush()
                sys.exit(0)
            if prompt == "__non_object__":
                emit([1, 2, 3])
                continue
            if prompt == "__eof__":
                sys.exit(0)
            if prompt == "__hang__":
                time.sleep(60)
                sys.exit(0)
            if prompt == "__error__":
                emit({"error": "adapter says no", "status": 401})
                continue
            if prompt == "__error_nostatus__":
                emit({"error": "adapter says no"})
                continue
            if prompt == "__stream__":
                emit({"event": "response.output_text.delta", "data": {"delta": "a"}})
                time.sleep(0.1)
                emit({"event": "response.output_text.delta", "data": {"delta": "b"}})
                time.sleep(0.1)
                emit({"result": {"output": {"text": "ab"}, "status": "completed",
                                 "model": request.get("model")}})
                continue
            emit({"event": "response.output_text.delta", "data": {"delta": "hello"}})
            emit({"result": {"output": {"text": "hello"}, "status": "completed",
                             "model": request.get("model")}})
        else:
            emit({"error": "Unknown Copilot adapter operation.", "status": 400})


if __name__ == "__main__":
    main()
