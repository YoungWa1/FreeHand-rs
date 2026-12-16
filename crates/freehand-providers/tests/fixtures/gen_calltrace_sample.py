r"""Generate `calltrace_sample.jsonl` for `tests/m2_calltrace.rs` from the real Python runtime.

The trace is written by `freehand.runtime.calltrace` itself, never by hand, so the fixture's `sha` values are the
upstream contract rather than our reading of it. Two files (`blobs.jsonl`, `requests.jsonl`) are concatenated into
one `.jsonl`: every blob line starts with `{"h":"` (the same prefix `Trace.__init__` uses) and every other line is a
request/response/note/edit record, so the test can split the bundle back out by that prefix.

    set PYTHONPATH=E:\Agent\FreeHand\src
    E:\Agent\FreeHand\.venv\Scripts\python.exe gen_calltrace_sample.py calltrace_sample.jsonl
"""
import json
import shutil
import sys
import tempfile
from pathlib import Path


def main(out: Path) -> None:
    from freehand.runtime import calltrace

    work = Path(tempfile.mkdtemp(prefix="fh-calltrace-")) / "trace"
    try:
        trace = calltrace.Trace(work)
        user = {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "列出 files，用中文回答。"}]}
        tools = [
            {
                "type": "function",
                "name": "bash",
                "description": "Run a shell command.",
                "parameters": {"type": "object", "properties": {"cmd": {"type": "string"}}, "required": ["cmd"]},
            }
        ]
        # Responses-shaped body: key order is the contract (model, instructions, tools, input, ...).
        body = {
            "model": "gpt-5",
            "instructions": "你是 Freehand。\n保持简洁，不要解释工具。",
            "tools": tools,
            "input": [user, {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "好的"}]}],
            "temperature": 0.7,
            "max_output_tokens": 128000,
            "stream": True,
        }
        first = trace.request(body, "input", 1)
        trace.response(
            first,
            True,
            latency_s=1.25,
            output=[{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "已完成"}]}],
            usage={"input_tokens": 42, "output_tokens": 7, "total_tokens": 49},
        )

        # Append-only growth: `keep` stays at the previous length and `add` carries only the new item.
        grown = dict(body)
        grown["input"] = body["input"] + [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "再跑一次"}]}
        ]
        second = trace.request(grown, "input", 1)
        trace.response(second, False, status=429, error="rate limited: 稍后重试")
        trace.note(second, "summary", text="**Checking** 两个文件\n第二行")

        # An Anthropic-shaped body with a prompt-cache breakpoint: items are stored unmarked, the point sits beside
        # them, and `sha` is over the marked body.
        claude = {
            "model": "claude-x",
            "max_tokens": 64000,
            "system": "sys",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        }
        third = trace.request(claude, "messages", 3, cache_points=[0])
        trace.response(third, True, latency_s=0.5, output=[{"type": "text", "text": "hello"}], usage={})
        trace.edit(2, "compaction", body["input"], body["input"][:1])

        blobs = (work / "blobs.jsonl").read_text(encoding="utf-8").splitlines()
        requests = (work / "requests.jsonl").read_text(encoding="utf-8").splitlines()
        assert all(line.startswith('{"h":"') for line in blobs), "blob lines must keep the upstream prefix"
        assert not any(line.startswith('{"h":"') for line in requests), "no request line may look like a blob"
        out.write_text("\n".join(blobs + requests) + "\n", encoding="utf-8")
        print(f"wrote {len(blobs)} blob lines and {len(requests)} request lines to {out}")
        for rec in requests:
            parsed = json.loads(rec)
            if parsed.get("kind") == "request":
                print("request", parsed["n"], "sha", parsed["sha"], "bytes", parsed["bytes"])
    finally:
        shutil.rmtree(work.parent, ignore_errors=True)


if __name__ == "__main__":
    main(Path(sys.argv[1] if len(sys.argv) > 1 else "calltrace_sample.jsonl"))
