#!/usr/bin/env python3
"""夹具生成器：把 Python 原版 FreeHand 的输出 dump 成 JSON 夹具（M0）。

契约见 docs/01-alignment.md §2 与 docs/06-impl-core.md §2.1：

    python tools/gen_fixtures.py            # 重新生成 tests/fixtures/*.json
    python tools/gen_fixtures.py --check    # 上游行为若变化则退出码 1

规矩：
- 期望值一律由原版算出，本文件只写**输入**，不写期望值；
- 浮点存 {"value", "repr", "bits"}：value 由 json.dumps 按 repr 精度写出，
  bits 是 struct.pack("<d", x).hex()（小端 16 hex），Rust 侧用 f64::to_bits 比对；
- 一个契约一个文件，失败能直接定位是哪个契约漂了；
- 文本一律 indent=1 / ensure_ascii=False / 结尾一个 "\n"，并以字节落盘（固定 LF）。
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import struct
import sys
from pathlib import Path
from typing import Any

# 原版源码：`FREEHAND_SRC` 最优先，其次 `FREEHAND_UPSTREAM`（指向 checkout 根），再按本机常见布局找。
# 2026-12-13：基准也可能放在 `FreeHand-main/FreeHand-0.1.5`，这里不再写死单一路径。
ROOT = Path(__file__).resolve().parents[1]
_CANDIDATES = []
if os.environ.get("FREEHAND_SRC"):
    _CANDIDATES.append(Path(os.environ["FREEHAND_SRC"]))
if os.environ.get("FREEHAND_UPSTREAM"):
    _CANDIDATES.append(Path(os.environ["FREEHAND_UPSTREAM"]) / "src")
_CANDIDATES += [
    ROOT / "vendor" / "freehand-0.1.5" / "src",
    ROOT.parent / "FreeHand-main" / "FreeHand-0.1.5" / "src",
    ROOT.parent / "FreeHand" / "FreeHand-0.1.5" / "src",
    ROOT.parent / "FreeHand" / "src",
]
SRC = next(
    (path.resolve() for path in _CANDIDATES if (path / "freehand" / "runtime" / "agent.py").is_file()),
    _CANDIDATES[-1].resolve(),
)
if not (SRC / "freehand" / "runtime" / "agent.py").is_file():
    sys.exit(f"找不到原版源码：{SRC}（用 FREEHAND_SRC 指定 FreeHand/src）")
sys.path.insert(0, str(SRC))

from freehand.runtime import agent as a  # noqa: E402

OUT = ROOT / "tests" / "fixtures"


# --------------------------------------------------------------------------------------------------------------- #
# 编码
def bits(x: float) -> str:
    """小端 16 hex；Rust 用 u64::from_str_radix 后与 f64::to_bits() 比对。"""
    return struct.pack("<d", x).hex()


def f64(x: float) -> dict[str, Any]:
    """双保险：value 让 Rust 直接 as_f64()，bits 排除解析器差异，repr 给人看。"""
    return {"value": x, "repr": repr(x), "bits": bits(x)}


def rate(value: dict[str, Any]) -> dict[str, Any]:
    """PRICING 条目递归：顶层四档 + long 子表；整数（long_above）原样保留。"""
    out: dict[str, Any] = {}
    for k, v in value.items():
        if isinstance(v, float):
            out[k] = f64(v)
        elif isinstance(v, dict):
            out[k] = rate(v)
        else:
            out[k] = v
    return out


def dumps(value: Any) -> bytes:
    """夹具的统一字节形态：indent=1、不转义非 ASCII、结尾恰好一个 LF。"""
    return (json.dumps(value, indent=1, ensure_ascii=False) + "\n").encode("utf-8")


# --------------------------------------------------------------------------------------------------------------- #
# 输入（只写输入；期望值由原版算）
BASE_MODELS = [
    "gpt-6-astra",
    "gw-gpt-6-astra",
    "deepseek/deepseek-reasoner",
    "my-gateway-claude-opus-5-5",
    "anthropic/claude-opus-4.5",
    "openai/gpt-5.2",
    "gpt-6-astra@team-a",
    "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
    "claude-opus-5-5:latest",
    "acme-gpt-6.1-sol",
    "GW-CLAUDE-OPUS-5-5",
    "qwen3.8-max",
    "x-ai/grok-4.7-latest",
    "",
    "gpt-5",
]

TRUNCATE_CASES = [
    {"text": "abcdef", "limit": 0, "full_path": None},
    {"text": "abcdef", "limit": 6, "full_path": None},
    {"text": "abcdefg", "limit": 6, "full_path": None},
    {"text": "abcdefghij", "limit": 6, "full_path": "/x/o.txt"},
    {"text": "中文字符串测试内容", "limit": 7, "full_path": "/x/o.txt"},
    {"text": "abcdef", "limit": 5, "full_path": None},
    {"text": "abcdefg", "limit": -1, "full_path": None},
]

INVALID_ARGUMENT_CASES = [
    {"name": "bash", "args": {"command": "ls"}},
    {"name": "bash", "args": {"command": 123}},
    {"name": "bash", "args": {}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": "abc"}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": " 12 "}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": 12.5}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": True}},
    {"name": "bash", "args": ["ls"]},
    {"name": "nope", "args": {"command": "ls"}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": None}},
    {"name": "bash", "args": {"command": "ls", "extra": 1}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": "٣"}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": "1e3"}},
    {"name": "bash", "args": {"command": "ls", "timeout_s": ""}},
]

ERROR_DETAIL_CASES = [
    {"error": {"message": "boom", "type": "x"}},
    {"error": "plain string error"},
    [{"error": {"message": "google style"}}],
    {"message": "top message"},
    {"detail": "detail msg"},
    {"error": {"detail": "inner detail"}},
    "<html><head><title>502 Bad Gateway</title></head><body>x</body></html>",
    "<html><body><h1>oops</h1></body></html>",
    {"error": 'litellm.APIError: failed {"error": {"message": "quota exceeded"}} model group failed'},
    "",
    "not json at all",
]

# 图片字节：固定魔数与尺寸头，输出可精确断言（kb 依赖 base64 长度）。
PNG_640x480 = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
               + (640).to_bytes(4, "big") + (480).to_bytes(4, "big") + b"\x00" * 8)
PNG_1400x954 = (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
                + (1400).to_bytes(4, "big") + (954).to_bytes(4, "big") + b"\x00" * 8)
GIF_800x600 = b"GIF89a" + (800).to_bytes(2, "little") + (600).to_bytes(2, "little") + b"\x00" * 8
# JPEG：原版从 i=2 起按 marker/len 行走，每段前进 2+length；先放 E0 与 C4（后者须被跳过），
# 再放 C0 带 w/h（大端，h 在 i+5:i+7，w 在 i+7:i+9）。每段 length 之后的负载给 length-2 字节。
JPEG_1024x768 = (b"\xff\xd8"
                 + b"\xff\xe0" + b"\x00\x10" + b"\x00" * 14
                 + b"\xff\xc4" + b"\x00\x10" + b"\x00" * 14
                 + b"\xff\xc0" + b"\x00\x11" + b"\x08"
                 + (768).to_bytes(2, "big") + (1024).to_bytes(2, "big") + b"\x00" * 10)

IMAGE_SIZE_CASES = [
    {"kind": "png_640x480_b64", "payload": base64.b64encode(PNG_640x480).decode("ascii")},
    {"kind": "png_640x480_data_url",
     "payload": "data:image/png;base64," + base64.b64encode(PNG_640x480).decode("ascii")},
    {"kind": "base64_4000_chars", "payload": "A" * 4000},
    {"kind": "png_1400x954_b64", "payload": base64.b64encode(PNG_1400x954).decode("ascii")},
    {"kind": "gif_800x600_b64", "payload": base64.b64encode(GIF_800x600).decode("ascii")},
    {"kind": "jpeg_1024x768_b64", "payload": base64.b64encode(JPEG_1024x768).decode("ascii")},
    {"kind": "not_an_image_b64", "payload": base64.b64encode(b"hello world" * 8).decode("ascii")},
    {"kind": "empty", "payload": ""},
]

TEXT_100 = "x" * 100
USER_TEXT_100 = a.user_message([{"type": "input_text", "text": TEXT_100}])
USER_IMAGE_640 = a.user_message([a.image_part(PNG_640x480)])


def estimate_cases() -> list[dict[str, Any]]:
    """text_size 与 estimate_tokens 的用例：只写输入，输出全部由原版算。

    两类用例共用一个文件：text_size 行有 `value`，estimate 行有 `t0`/`before`/`after`。
    """
    sizes = [
        {"label": "text_size_empty", "value": []},
        {"label": "text_size_image_only", "value": [{"type": "input_image"}]},
        {"label": "text_size_text_100", "value": [USER_TEXT_100]},
        {"label": "text_size_text_100_plus_image", "value": [USER_TEXT_100, USER_IMAGE_640]},
    ]
    estimates = [
        {"label": "estimate_t0_zero", "t0": 0, "before": [USER_TEXT_100],
         "after": [USER_TEXT_100, USER_IMAGE_640]},
        {"label": "estimate_t0_1000", "t0": 1000, "before": [USER_TEXT_100],
         "after": [USER_TEXT_100, USER_IMAGE_640]},
        {"label": "estimate_t0_5000", "t0": 5000, "before": [USER_TEXT_100],
         "after": [USER_TEXT_100, USER_IMAGE_640]},
        {"label": "estimate_t0_one", "t0": 1, "before": [{"a": 1}], "after": [{"a": 2}]},
    ]
    cases = [{"label": c["label"], "value": c["value"], "out": list(a.text_size(c["value"]))} for c in sizes]
    cases += [{
        "label": c["label"],
        "t0": c["t0"],
        "before": c["before"],
        "after": c["after"],
        "text_size_before": list(a.text_size(c["before"])),
        "text_size_after": list(a.text_size(c["after"])),
        "out": list(a.estimate_tokens(c["t0"], c["before"], c["after"])),
    } for c in estimates]
    return cases


# --------------------------------------------------------------------------------------------------------------- #
# 各夹具
def prompt_path() -> Path:
    """agent.py 在 runtime/ 下，prompt.md 在 src/freehand/：取 parents[1]，不要 with_name。"""
    return Path(a.__file__).resolve().parents[1] / "prompt.md"


def build() -> dict[str, bytes]:
    prompt = prompt_path().read_bytes()
    root_specs = a.tool_specs("root")
    root_bytes = json.dumps(root_specs)
    config = a.DEFAULT_CONFIG
    compact = json.dumps(config)

    fixtures: dict[str, Any] = {
        "version.json": {"version": a.VERSION},
        "long_context_above.json": {"long_context_above": a.LONG_CONTEXT_ABOVE},
        "pricing.json": {k: rate(v) for k, v in a.PRICING.items()},
        "base_model.json": [{"in": s, "out": a.base_model(s)} for s in BASE_MODELS],
        "tool_specs.json": {
            "root": root_specs,
            "alice": a.tool_specs("alice"),
            "root_bytes": root_bytes,
            "root_bytes_len": len(root_bytes),
            "root_sha256": hashlib.sha256(root_bytes.encode("utf-8")).hexdigest(),
        },
        "default_config.json": {
            "config": config,
            "compact": compact,
            "indented": json.dumps(config, indent=1, ensure_ascii=False),
            "compact_sha256": hashlib.sha256(compact.encode("utf-8")).hexdigest(),
        },
        "prompt.json": {
            "text": prompt.decode("utf-8"),
            "bytes": len(prompt),
            "sha256": hashlib.sha256(prompt).hexdigest(),
        },
        "truncate_middle.json": [
            {**c, "out": a.truncate_middle(c["text"], c["limit"], c["full_path"])} for c in TRUNCATE_CASES
        ],
        "invalid_arguments.json": [
            {**c, "out": a.invalid_arguments(c["name"], c["args"])} for c in INVALID_ARGUMENT_CASES
        ],
        "error_detail.json": [
            # error_detail 的入参是原始 body 字符串；夹具里存字符串，Rust 侧直接喂，避免二次序列化失真。
            {"body": c if isinstance(c, str) else json.dumps(c), "out": a.error_detail(
                c if isinstance(c, str) else json.dumps(c))}
            for c in ERROR_DETAIL_CASES
        ],
        "estimate.json": estimate_cases(),
        "image_size.json": [{"kind": c["kind"], "payload": c["payload"], "out": a.image_size(c["payload"])}
                            for c in IMAGE_SIZE_CASES],
    }
    return {name: dumps(value) for name, value in fixtures.items()}


# --------------------------------------------------------------------------------------------------------------- #
# 落盘 / 校验
def write_all(fixtures: dict[str, bytes], out_dir: Path) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    for name, data in fixtures.items():
        (out_dir / name).write_bytes(data)


def describe_diff(name: str, old: bytes, new: bytes) -> str:
    """打印首个差异位置及其上下文，便于判断上游漂在哪一段。"""
    if not old:
        return f"  {name}: 缺少或为空"
    limit = min(len(old), len(new))
    i = 0
    while i < limit and old[i] == new[i]:
        i += 1
    if i == len(old) and i == len(new):
        return f"  {name}: 内容相同（不应出现）"
    old_line = old[:i].count(b"\n") + 1
    new_line = new[:i].count(b"\n") + 1
    old_text = old.decode("utf-8", "replace").splitlines()
    new_text = new.decode("utf-8", "replace").splitlines()

    def window(lines: list[str], line: int) -> list[str]:
        return lines[max(0, line - 2):line + 1]

    parts = [f"  {name}: 首个字节差异 offset={i}（旧第 {old_line} 行 / 新第 {new_line} 行）"]
    parts += [f"    - {ln}" for ln in window(old_text, old_line - 1)]
    parts += [f"    + {ln}" for ln in window(new_text, new_line - 1)]
    if len(old) != len(new):
        parts.append(f"    长度: 旧 {len(old)} 字节 / 新 {len(new)} 字节")
    return "\n".join(parts)


def check(fixtures: dict[str, bytes], out_dir: Path) -> int:
    changed = 0
    for name in sorted(fixtures):
        path = out_dir / name
        old = path.read_bytes() if path.is_file() else b""
        new = fixtures[name]
        if old != new:
            changed += 1
            print(describe_diff(name, old, new))
    if changed:
        print(f"\n上游已变化：{changed}/{len(fixtures)} 个夹具不一致。"
              f"核对后用 python tools/gen_fixtures.py 重新生成并提交。")
        return 1
    print(f"夹具一致：{len(fixtures)} 个文件，退出码 0。")
    return 0


def summary(fixtures: dict[str, bytes], out_dir: Path) -> None:
    """打印每个文件的行数/字节数与关键条目数，作为 A-M0-01 的证据。"""
    print(f"夹具目录：{out_dir}")
    total = 0
    for name in sorted(fixtures):
        data = (out_dir / name).read_bytes()
        total += len(data)
        lines = data.count(b"\n") + (0 if data.endswith(b"\n") or not data else 1)
        print(f"  {name:<24} {lines:>5} 行 {len(data):>7} 字节")
    print(f"  合计 {len(fixtures)} 个文件，{total} 字节")
    print(f"  pricing 条目数（PRICING.len）：{len(a.PRICING)}")
    print(f"  base_model 用例：{len(BASE_MODELS)}；truncate_middle：{len(TRUNCATE_CASES)}；"
          f"invalid_arguments：{len(INVALID_ARGUMENT_CASES)}；error_detail：{len(ERROR_DETAIL_CASES)}；"
          f"estimate：{len(estimate_cases())}；image_size：{len(IMAGE_SIZE_CASES)}")
    print(f"  DEFAULT_CONFIG 键：{len(a.DEFAULT_CONFIG)}（含 _doc {len(a.DEFAULT_CONFIG['_doc'])} 条）；"
          f"VERSION={a.VERSION}；LONG_CONTEXT_ABOVE={a.LONG_CONTEXT_ABOVE}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="从 Python 原版 FreeHand 生成 tests/fixtures/*.json")
    parser.add_argument("--check", action="store_true", help="只校验：与已存夹具不一致则退出码 1")
    parser.add_argument("--out", type=Path, default=OUT, help=f"输出目录（默认 {OUT}）")
    args = parser.parse_args(argv)
    out_dir = args.out.resolve()

    fixtures = build()
    if args.check:
        return check(fixtures, out_dir)
    write_all(fixtures, out_dir)
    summary(fixtures, out_dir)
    print("生成完成（退出码 0）。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
