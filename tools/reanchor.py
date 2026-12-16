#!/usr/bin/env python3
"""Re-anchor the documentation's `file.py:line` references.

`tools/selfcheck.py` detects that a quoted symbol has drifted away from the line the docs cite, but it only
counts them.  This tool turns that count into a fix: for every reference whose quoted symbol is outside the
window, it looks the symbol up in the upstream file (`def`/`class`/assignment), keeps the cited range's length,
and either reports the new anchor or rewrites it in place.

Usage:
    python tools/reanchor.py                 # report only (default; never writes)
    python tools/reanchor.py --check         # exit 1 when any reference has drifted (CI)
    python tools/reanchor.py --write         # rewrite doc line numbers in place
    python tools/reanchor.py --window 40     # tighter "nearby" test than selfcheck's +-80

Design notes:
* Only the digits are rewritten; every other byte of the doc line is preserved.
* A reference is rewritten only when **exactly one** quoted symbol resolves to a unique definition. Ambiguity is
  reported, never guessed.
* Shortening is allowed (a symbol can move up); the range length is preserved so `a-b` keeps its span.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"

REF = re.compile(r"([\w\-]+\.py):(\d+)(?:-(\d+))?")
QUOTED = re.compile(r"`([A-Za-z_][A-Za-z0-9_]{2,})`")


def upstream_root() -> Path | None:
    for candidate in (
        Path(__file__).resolve().parents[1] / "vendor" / "freehand-0.1.5",
        Path(r"E:\Agent\FreeHand-main\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand"),
    ):
        if (candidate / "src" / "freehand").exists():
            return candidate
    return None


def source_files(root: Path) -> dict[str, Path]:
    files: dict[str, Path] = {}
    for sub in ("src/freehand", "tests", "desktop", "scripts"):
        base = root / sub
        if not base.exists():
            continue
        for path in base.rglob("*.py"):
            files.setdefault(path.name, path)
    return files


def definitions(lines: list[str], name: str) -> list[int]:
    """1-based lines that define `name` (def/class/assignment/annotation), not call sites."""
    patterns = (
        re.compile(r"^\s*(?:async\s+)?def\s+" + re.escape(name) + r"\b"),
        re.compile(r"^\s*class\s+" + re.escape(name) + r"\b"),
        re.compile(r"^" + re.escape(name) + r"\s*(?::[^=]+)?="),
        re.compile(r"^\s*" + re.escape(name) + r"\s*(?::[^=]+)?="),
    )
    found = []
    for index, line in enumerate(lines, 1):
        if any(pattern.search(line) for pattern in patterns):
            found.append(index)
    return found


def nearest(candidates: list[int], cited: int) -> int | None:
    if not candidates:
        return None
    return min(candidates, key=lambda line: (abs(line - cited), line))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="exit 1 when a reference drifted")
    parser.add_argument("--write", action="store_true", help="rewrite the drifted line numbers")
    parser.add_argument("--window", type=int, default=80)
    parser.add_argument("--show", type=int, default=25, help="how many drift rows to print")
    args = parser.parse_args()

    root = upstream_root()
    if root is None:
        print(r"upstream checkout not found (expected E:\Agent\FreeHand)", file=sys.stderr)
        return 2
    files = source_files(root)
    lines_cache: dict[Path, list[str]] = {}

    total = ok = drifted = fixed = ambiguous = unresolved = 0
    rows: list[str] = []
    for doc in sorted(DOCS.glob("*.md")):
        text = doc.read_text(encoding="utf-8", errors="replace")
        out = []
        changed = False
        context: list[str] = []
        for line in text.splitlines(keepends=True):
            if not REF.search(line):
                context.append(line)
                context = context[-4:]
                out.append(line)
                continue
            # Only symbols quoted on the same line: a symbol borrowed from a neighbouring table row can
            # resolve to the wrong definition and would rewrite a correct anchor into a wrong one.
            quoted = [q for q in QUOTED.findall(line) if not q.endswith(".py")]
            rewritten = line
            for match in list(REF.finditer(line)):
                total += 1
                name, first, last = match.group(1), int(match.group(2)), match.group(3)
                end = int(last) if last else first
                path = files.get(name)
                if path is None:
                    continue
                lines = lines_cache.setdefault(path, path.read_text(encoding="utf-8", errors="replace").splitlines())
                if end > len(lines):
                    continue
                window = "\n".join(lines[max(0, first - args.window - 1):min(len(lines), end + args.window)])
                if not quoted:
                    unresolved += 1
                    continue
                if any(q in window for q in quoted):
                    ok += 1
                    continue
                drifted += 1
                symbols = [q for q in quoted if q]
                resolved = []
                for symbol in symbols:
                    hits = definitions(lines, symbol)
                    hit = nearest(hits, first)
                    if hit is not None:
                        resolved.append((symbol, hit))
                unique = {hit for _, hit in resolved}
                row = f"{doc.name}: {match.group(0)} quoted={symbols[:3]}"
                if len(unique) != 1:
                    ambiguous += 1
                    rows.append("AMBIGUOUS " + row + f" candidates={sorted(unique)}")
                    continue
                new_first = unique.pop()
                new_text = f"{name}:{new_first}" + (f"-{new_first + (end - first)}" if last else "")
                rows.append(f"DRIFT {row} -> {new_text}")
                if args.write:
                    rewritten = rewritten.replace(match.group(0), new_text, 1)
                    fixed += 1
            if rewritten != line:
                changed = True
            out.append(rewritten)
        if args.write and changed:
            doc.write_text("".join(out), encoding="utf-8")

    for row in rows[: args.show]:
        print(row)
    if len(rows) > args.show:
        print(f"... {len(rows) - args.show} more")
    print(
        f"\nreferences={total} ok={ok} drifted={drifted} ambiguous={ambiguous}"
        + (f" rewritten={fixed}" if args.write else "")
        + ("" if args.write else " (report only)")
    )
    if args.write:
        print("run `python tools/selfcheck.py` afterwards; it should report 0 drifted")
    return 1 if (args.check and drifted) else 0


if __name__ == "__main__":
    sys.exit(main())
