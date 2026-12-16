"""Generate tests/fixtures/convert_cases.json from the upstream Python runtime.

Run with the FreeHand venv:
    set PYTHONPATH=E:\\Agent\\FreeHand\\src
    E:\\Agent\\FreeHand\\.venv\\Scripts\\python.exe gen_convert_cases.py
"""
import json
import sys

sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import providers  # noqa: E402

FNS = {
    "to_anthropic": providers.to_anthropic,
    "to_responses": providers.to_responses,
    "responses_to_chat": providers.responses_to_chat,
    "chat_to_responses": providers.chat_to_responses,
}

CASES = []


def case(name, fn, items):
    CASES.append({"name": name, "fn": fn, "input": items,
                  "expected": FNS[fn](items)})


# ---- 1. Responses -> Anthropic, plain text / system / reasoning -------------------------------- #
case("anthropic_text", "to_anthropic", [
    {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "You are terse."}]},
    {"type": "reasoning", "encrypted_content": "xyz"},
    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"},
                                                    {"type": "refusal", "refusal": "I cannot."},
                                                    {"type": "input_text", "text": ""}]},
    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hello"}]},
    {"type": "message", "role": "user", "content": "a bare string"},
    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "two"}]},
    {"type": "message", "role": "assistant", "content": []},
    {"type": "message", "role": "system", "content": [{"type": "input_text", "text": "late system"}]},
])

# ---- 2. Responses -> Anthropic, images --------------------------------------------------------- #
case("anthropic_images", "to_anthropic", [
    {"type": "message", "role": "user", "content": [
        {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
        {"type": "input_image", "image_url": {"url": "data:image/jpeg;base64,BBBB"}},
        {"type": "input_image", "image_url": "https://example.com/a.png"},
        {"type": "input_image"},
        {"type": "image_url", "image_url": "data:image/webp;base64,CCCC"},
        {"type": "input_text", "text": "text after"},
    ]},
])

# ---- 3. Responses -> Anthropic, function_call ids + arguments ---------------------------------- #
case("anthropic_calls", "to_anthropic", [
    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "do it"}]},
    {"type": "function_call", "call_id": "call_abc", "name": "read", "arguments": "{\"path\": \"a.txt\"}"},
    {"type": "function_call", "call_id": "call|with|pipes", "name": "x", "arguments": "not json"},
    {"type": "function_call", "call_id": "c" * 80, "name": "y", "arguments": "[1, 2]"},
    {"type": "function_call", "call_id": "call_abc", "name": "read", "arguments": ""},
    {"type": "function_call", "call_id": "\u4e2d\u6587|id", "name": "z", "arguments": "{\"n\": 1}"},
])

# ---- 4. Responses -> Anthropic, function_call_output ------------------------------------------- #
case("anthropic_outputs", "to_anthropic", [
    {"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{}"},
    {"type": "function_call_output", "call_id": "call_1", "output": "done"},
    {"type": "function_call_output", "call_id": "call_2", "output": [
        {"type": "input_text", "text": "multi"},
        {"type": "input_image", "image_url": "data:image/png;base64,CC"},
    ]},
    {"type": "function_call_output", "call_id": "call_3", "output": []},
    {"type": "function_call_output", "call_id": "call_4", "output": None},
])

# ---- 5. Anthropic -> Responses, text / system / thinking / tool_use ---------------------------- #
case("responses_text", "to_responses", [
    {"role": "system", "content": [{"type": "text", "text": "sys"}, {"type": "text", "text": " more"}]},
    {"role": "user", "content": "hi there"},
    {"role": "assistant", "content": [
        {"type": "thinking", "thinking": "hmm"},
        {"type": "text", "text": "part1"},
        {"type": "tool_use", "id": "tu_1", "name": "read", "input": {"path": "a"}},
        {"type": "text", "text": "part2"},
        {"type": "tool_use", "id": "tu_2", "name": "write", "input": {"note": "\u4e2d\u6587", "n": 1}},
    ]},
    {"role": "developer", "content": "dropped on the floor"},
    {"role": "user", "content": [{"type": "text", "text": "more"},
                                 {"type": "image_url", "image_url": {"url": "data:image/png;base64,DD"}}]},
    {"role": "user", "content": []},
])

# ---- 6. Anthropic -> Responses, images --------------------------------------------------------- #
case("responses_images", "to_responses", [
    {"role": "user", "content": [
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "EE"}},
        {"type": "image", "source": {"type": "url", "url": "https://x/y.png"}},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png"}},
        {"type": "image", "source": None},
        {"type": "image"},
        {"type": "image_url", "image_url": "https://x/z.png"},
        {"type": "image_url", "image_url": {"url": ""}},
        {"type": "input_image", "image_url": "data:image/gif;base64,FF"},
        {"type": "image_url", "image_url": 7},
    ]},
])

# ---- 7. Anthropic -> Responses, tool_result (incl. an image inside) ----------------------------- #
case("responses_tool_result", "to_responses", [
    {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "tu_1", "content": "ok"},
        {"type": "tool_result", "tool_use_id": "tu_2", "content": [
            {"type": "text", "text": "inner"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "GG"}},
        ]},
        {"type": "tool_result", "tool_use_id": "tu_3"},
        {"type": "tool_result", "tool_use_id": "tu_4", "content": []},
        {"type": "text", "text": "tail"},
    ]},
])

# ---- 8. Responses -> Chat, text (system becomes a user note; adjacent assistants merge) -------- #
case("chat_text", "responses_to_chat", [
    {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "sys"}]},
    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "a"},
                                                    {"type": "input_text", "text": "b"}]},
    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "one"}]},
    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "two"}]},
    {"type": "message", "role": "user", "content": "str user"},
    {"type": "message", "role": "user", "content": []},
    {"type": "reasoning", "summary": []},
])

# ---- 9. Responses -> Chat, images -------------------------------------------------------------- #
case("chat_images", "responses_to_chat", [
    {"type": "message", "role": "user", "content": [
        {"type": "input_text", "text": "look"},
        {"type": "input_image", "image_url": "data:image/png;base64,HH"},
    ]},
])

# ---- 10. Responses -> Chat, function_call / function_call_output ------------------------------- #
case("chat_calls", "responses_to_chat", [
    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "calling"}]},
    {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{\"a\": 1}"},
    {"type": "function_call", "call_id": "c2", "name": None, "arguments": None},
    {"type": "function_call_output", "call_id": "c1", "output": "res"},
    {"type": "function_call_output", "call_id": "c2", "output": [
        {"type": "input_text", "text": "t1"}, {"type": "input_text", "text": "t2"}]},
    {"type": "function_call", "call_id": "c3", "name": "g", "arguments": ""},
])

# ---- 11. Chat -> Responses --------------------------------------------------------------------- #
case("responses_from_chat", "chat_to_responses", [
    {"role": "system", "content": "sys"},
    {"role": "developer", "content": [{"type": "text", "text": "dev"}]},
    {"role": "user", "content": "hello"},
    {"role": "user", "content": ""},
    {"role": "user", "content": [
        {"type": "text", "text": "p1"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,II"}},
        {"type": "image_url", "image_url": "https://x/i.png"},
    ]},
    {"role": "assistant", "content": "thinking out", "reasoning_content": "dropped",
     "tool_calls": [
         {"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{\"k\": 1}"}},
         {"id": "c2", "type": "function", "function": {"name": "g"}},
     ]},
    {"role": "assistant", "content": [{"type": "text", "text": "listy"}]},
    {"role": "tool", "tool_call_id": "c1", "content": "out"},
    {"role": "tool", "tool_call_id": "c2", "content": [{"type": "text", "text": "blocky"}]},
    {"role": "some-other", "content": "dropped"},
])

# ---- 12. convert(): routing and the same-format short circuit ---------------------------------- #
RESP = [
    {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "sys"}]},
    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"},
                                                    {"type": "input_image", "image_url": "data:image/png;base64,AA"}]},
    {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"},
    {"type": "function_call_output", "call_id": "c1", "output": "ok"},
]
CHAT = [
    {"role": "system", "content": "sys"},
    {"role": "user", "content": "hi"},
    {"role": "assistant", "content": None, "tool_calls": [
        {"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{}"}}]},
    {"role": "tool", "tool_call_id": "c1", "content": "ok"},
]
ANTH = [
    {"role": "system", "content": "sys"},
    {"role": "user", "content": [{"type": "text", "text": "hi"}]},
    {"role": "assistant", "content": [
        {"type": "tool_use", "id": "c1", "name": "f", "input": {}}]},
    {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "c1", "content": "ok"}]},
]
CONVERT = []
for name, items, src, dst in [
    ("same_responses", RESP, providers.RESPONSES, providers.RESPONSES),
    ("same_chat", CHAT, providers.CHAT, providers.CHAT),
    ("same_anthropic", ANTH, providers.ANTHROPIC, providers.ANTHROPIC),
    ("responses_to_anthropic", RESP, providers.RESPONSES, providers.ANTHROPIC),
    ("responses_to_chat", RESP, providers.RESPONSES, providers.CHAT),
    ("chat_to_responses", CHAT, providers.CHAT, providers.RESPONSES),
    ("chat_to_anthropic", CHAT, providers.CHAT, providers.ANTHROPIC),
    ("anthropic_to_chat", ANTH, providers.ANTHROPIC, providers.CHAT),
    ("anthropic_to_responses", ANTH, providers.ANTHROPIC, providers.RESPONSES),
]:
    got = providers.convert(items, src, dst)
    CONVERT.append({
        "name": name, "src": src, "dst": dst, "input": items,
        # `convert` returns the very same list when the formats match; the Rust contract is None there.
        "same_format": src == dst,
        "expected_returned_input": got is items,
        "expected": None if src == dst else got,
    })

out = {
    "note": "Generated by gen_convert_cases.py from E:\\Agent\\FreeHand\\src\\freehand\\runtime\\providers.py",
    "source_lines": "providers.py L1369-1577",
    "cases": CASES,
    "convert": CONVERT,
}

path = sys.argv[1] if len(sys.argv) > 1 else "convert_cases.json"
with open(path, "w", encoding="utf-8") as fh:
    json.dump(out, fh, ensure_ascii=False, indent=2)
    fh.write("\n")
print(f"wrote {len(CASES)} cases and {len(CONVERT)} convert cases to {path}")
