"""Fake `freehand.copilot_bridge` for `crates/freehand-providers/tests/copilot_provider.rs`.

Copied from `crates/freehand-core/tests/fixtures/fake_copilot_bridge.py` (commit 18a7258, which ports
`runtime/copilot.py`), then extended with prompts that exercise the provider layer: reasoning + usage in the
`result`, an incomplete/refusal result, a login notice that must not become a stream event, and the failure branches
`Copilot.send` has to map onto `HTTPStatusError(status, message)`.

It speaks the frozen line protocol documented in `crates/freehand-core/src/copilot.rs` (`wire`) and records what a
test asks it to record through the environment:

* ``FAKE_BRIDGE_COUNTER`` — append one line every time the adapter process starts (reuse/restart/close tests);
* ``FAKE_BRIDGE_LOG`` — append every request line verbatim (request-body key-order test).

It is run as a plain script by ``Bridge::with_command_for_test``, so no ``freehand`` package copy is needed.
"""
import json
import os
import sys
import time


def emit(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def main():
    counter = os.environ.get("FAKE_BRIDGE_COUNTER")
    if counter:
        with open(counter, "a", encoding="utf-8") as handle:
            handle.write("start\n")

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
        elif operation == "call":
            prompt = request.get("prompt")
            if prompt == "__invalid_json__":
                sys.stdout.write("not json at all\n")
                sys.stdout.flush()
                sys.exit(0)
            if prompt == "__hang__":
                time.sleep(60)
                sys.exit(0)
            if prompt == "__error__":
                emit({"error": "adapter says no", "status": 401})
                continue
            if prompt == "__not_signed_in__":
                # The frozen adapter wording, with the status the adapter sends (`runtime/copilot.py`:
                # `CopilotError(..., 401)`).
                emit({"error": "Not signed in with GitHub Copilot. Run `freehand login copilot`.",
                      "status": 401})
                continue
            if prompt == "__error_nostatus__":
                emit({"error": "adapter says no"})
                continue
            if prompt == "__login_notice__":
                # A non-event protocol line: `notify` must not turn the device code into a stream event.
                emit({"login": {"url": "https://github.com/login/device", "code": "ABCD-1234"}})
            if prompt == "__stream__":
                emit({"event": "response.output_text.delta", "data": {"delta": "a"}})
                time.sleep(0.1)
                emit({"event": "response.output_text.delta", "data": {"delta": "b"}})
                time.sleep(0.1)
                emit({"result": {"output": {"text": "ab"}, "status": "completed",
                                 "model": request.get("model")}})
                continue
            if prompt == "__reasoning__":
                emit({"event": "response.reasoning_summary_part.added", "data": {}})
                emit({"event": "response.reasoning_summary_text.delta", "data": {"delta": "why"}})
                emit({"event": "response.output_text.delta", "data": {"delta": "answer"}})
                emit({"result": {
                    "output": {"role": "assistant", "content": "answer",
                               "reasoning_content": "why"},
                    "usage": {"input_tokens": 12, "output_tokens": 3,
                              "input_tokens_details": {"cached_tokens": 4,
                                                       "cache_write_tokens": 1}},
                    "model": request.get("model"), "status": "completed",
                }})
                continue
            if prompt == "__incomplete__":
                emit({"result": {
                    "output": {"role": "assistant", "content": "half"},
                    "usage": {"input_tokens": 1, "output_tokens": 2},
                    "model": request.get("model"), "status": "incomplete",
                    "incomplete_details": {"reason": "max_output_tokens"},
                    "refusal": None,
                }})
                continue
            if prompt == "__refusal__":
                emit({"result": {"output": {}, "usage": {}, "status": "completed",
                                 "model": request.get("model"),
                                 "refusal": {"type": "content_filter"}}})
                continue
            if prompt == "__usage_details__":
                emit({"result": {
                    "output": {"role": "assistant", "content": "ok"},
                    "usage": {"input_tokens": 30, "output_tokens": 4,
                              "input_tokens_details": {"cached_tokens": 7,
                                                       "cache_write_tokens": 2}},
                    "model": request.get("model"), "status": "completed",
                }})
                continue
            emit({"event": "response.output_text.delta", "data": {"delta": "hello"}})
            emit({"result": {"output": {"text": "hello"}, "status": "completed",
                             "model": request.get("model")}})
        else:
            emit({"error": "Unknown Copilot adapter operation.", "status": 400})


if __name__ == "__main__":
    main()
