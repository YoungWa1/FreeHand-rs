#!/usr/bin/env python3
"""Map upstream `file.py:line` references in Rust comments to upstream Python symbols.

Rust comments used to cite upstream as `agent.py:1805`. Those line numbers drift whenever the vendored upstream
changes, and a drifted number points at the wrong function. Comments now name the symbol (`agent.Agent.run_turn`)
and the line numbers live in `docs/27-upstream-symbol-map.md`, which this tool generates from the vendored copy.

    python tools/upstream_symbols.py --write-map   # regenerate docs/27-upstream-symbol-map.md
    python tools/upstream_symbols.py --check       # fail if a Rust source still cites an upstream file.py:line

The symbol of a line is its innermost enclosing `def`/`class` chain, or the top-level/class-level assignment that
starts a span for its continuation lines. Module-level lines before any definition belong to the module itself.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VENDOR = ROOT / "vendor" / "freehand-0.1.5"
MAP_PATH = ROOT / "docs" / "27-upstream-symbol-map.md"
REF = re.compile(r"([\w-]+\.py):(\d+)")
TOKEN = re.compile(r"\b([a-z_]+)\.([A-Z][A-Za-z0-9_]*)")


def upstream_files() -> dict[str, Path]:
    files: dict[str, Path] = {}
    for base in (VENDOR / "src" / "freehand", VENDOR / "tests"):
        if base.exists():
            for path in sorted(base.rglob("*.py")):
                files.setdefault(path.name, path)
    return files


def detect_triple(raw: str) -> str:
    if raw.count('"""') % 2:
        return '"""'
    if raw.count("'''") % 2:
        return "'''"
    return ""


def symbols_of(path: Path) -> tuple[list[str], dict[str, tuple[int, int]]]:
    """`line -> symbol` (1-based, index 0 unused) and `symbol -> (first, last)`."""
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    stack: list[tuple[int, str, str]] = []
    symline = [""] * (len(lines) + 1)
    span: dict[str, tuple[int, int]] = {}

    def note(name: str, at: int) -> None:
        first, _ = span.get(name, (at, at))
        span[name] = (first, at)

    cur = "module"
    triple = ""
    for i, raw in enumerate(lines, 1):
        if triple:
            symline[i] = cur
            if triple in raw:
                triple = ""
            continue
        if not raw.strip() or raw.lstrip().startswith("#"):
            symline[i] = cur
            continue
        indent = len(raw) - len(raw.lstrip())
        m = re.match(r"(\s*)(?:async\s+)?def\s+([A-Za-z_]\w*)", raw)
        c = re.match(r"(\s*)class\s+([A-Za-z_]\w*)", raw)
        if m or c:
            head, name, kind = (m, m.group(2), "def") if m else (c, c.group(2), "class")
            ind = len(head.group(1))
            while stack and stack[-1][0] >= ind:
                stack.pop()
            qual = ".".join([s[2] for s in stack] + [name])
            stack.append((ind, kind, name))
            cur, symline[i] = qual, qual
            note(qual, i)
            triple = detect_triple(raw)
            continue
        while stack and indent <= stack[-1][0]:
            stack.pop()
        qual = ".".join(s[2] for s in stack)
        scope = qual if stack else ""
        names = re.match(r"^\s*([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)+)\s*=(?!=)", raw)
        assign = re.match(r"^\s*([A-Za-z_]\w*)\s*(?::[^=]+)?=(?!=)", raw)
        if (not stack or stack[-1][1] == "class") and names:
            for nm in re.split(r"\s*,\s*", names.group(1)):
                sym = f"{qual}.{nm}" if scope else nm
                cur, symline[i] = sym, sym
                note(sym, i)
        elif (not stack or stack[-1][1] == "class") and assign:
            sym = f"{qual}.{assign.group(1)}" if scope else assign.group(1)
            cur, symline[i] = sym, sym
            note(sym, i)
        elif stack:
            cur, symline[i] = qual, qual
            span[qual] = (span.get(qual, (i, i))[0], i)
        else:
            cur, symline[i] = "module", "module"
        triple = detect_triple(raw)
    return symline, span


def rust_sources() -> list[Path]:
    out: list[Path] = []
    for base in (ROOT / "crates", ROOT / "desktop" / "src-tauri" / "src"):
        if base.exists():
            out.extend(sorted(base.rglob("*.rs")))
    return out


def write_map() -> int:
    files = upstream_files()
    want: set[str] = set()
    for path in rust_sources():
        text = path.read_text(encoding="utf-8", errors="replace")
        for name in re.findall(r"\b([a-z_]+)\.py\b", text):
            if f"{name}.py" in files:
                want.add(f"{name}.py")
        for name in TOKEN.findall(text):
            if f"{name[0]}.py" in files:
                want.add(f"{name[0]}.py")
    out = [
        "# 上游符号映射表（FreeHand 0.1.5）\n\n",
        "源码注释不再写 `agent.py:1805` 这类行号，而是写上游符号路径（如 `agent.Agent.run_turn`）。\n",
        "本表由 `tools/upstream_symbols.py --write-map` 从 `vendor/freehand-0.1.5/src/freehand`（以及 "
        "`vendor/freehand-0.1.5/tests`）生成；\n",
        "升级上游时先更新 `vendor/` 与 `UPSTREAM.lock`，再重跑该命令，并用 `tools/upstream_symbols.py --check` "
        "确认 Rust 源里没有残留的 `*.py:行号`。\n",
        "行号是 vendored 0.1.5 的当前行号；注释里的符号名与行号漂移无关。\n\n",
    ]
    for base in sorted(want):
        path = files[base]
        rel = path.relative_to(VENDOR).as_posix()
        lines, span = symbols_of(path)
        mod = base[:-3]
        if not span:
            continue
        out.append(f"## {base}（`{rel}`，{len(lines) - 1} 行）\n\n")
        out.append(f"- `{mod}` — 模块（`{rel}:1-{len(lines) - 1}`）\n")
        for sym, (a, b) in sorted(span.items(), key=lambda item: item[1][0]):
            out.append(f"- `{mod}.{sym}` — `{rel}:{a}-{b}`\n")
        out.append("\n")
    MAP_PATH.write_text("".join(out), encoding="utf-8")
    print(f"wrote {MAP_PATH.relative_to(ROOT)}: {len(want)} modules")
    return 0


def check() -> int:
    files = upstream_files()
    if not files:
        print("upstream copy not found; nothing to check", file=sys.stderr)
        return 2
    offenders = []
    for path in rust_sources():
        for lineno, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            for name, number in REF.findall(line):
                if name in files:
                    offenders.append(f"{path.relative_to(ROOT)}:{lineno}: {name}:{number}")
    if offenders:
        print("\n".join(offenders))
        print(f"\n{len(offenders)} upstream file.py:line reference(s); use the symbol name instead", file=sys.stderr)
        return 1
    print("no upstream file.py:line references in Rust sources")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write-map", action="store_true", help="regenerate docs/27-upstream-symbol-map.md")
    parser.add_argument("--check", action="store_true", help="fail if a Rust source cites an upstream file.py:line")
    args = parser.parse_args()
    if args.write_map:
        return write_map()
    if args.check:
        return check()
    parser.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
