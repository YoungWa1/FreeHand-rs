#!/usr/bin/env python3
"""Guard the differential bench's corpus: recorded, held-out, and proof that production code does not cheat.

The model-call bench (`tools/parity_modelcalls.py`) compares the Rust code against the upstream Python on identical
bytes. A comparison can be made vacuous in two ways: the corpus silently changes (so the recorded answer no longer
belongs to the input), or the implementation embeds the recorded answers / calls the Python runtime instead of
computing them. This script makes both mechanically detectable:

1. **Recorded corpus** — `parity/guard/manifest.json` pins the SHA-256 of every recorded fixture (parity cases,
   replay streams, headless recorded SSE) and of the held-out file. `--strict` fails on any missing, added or changed
   file, and on a case count that no longer matches the manifest.
2. **Held-out set** — `parity/guard/heldout.jsonl` holds cases written for the bench that never appear in the recorded
   corpus or in a unit-test fixture. `--strict` rejects a held-out case whose body equals a recorded case, and
   requires the minimum sizes for both splits.
3. **Anti-cheat static checks** — no production source (crates/*/src, desktop/src-tauri/src, `#[cfg(test)]` sections
   excluded) may: spawn a Python interpreter, reference the guard/corpus paths, or contain a string literal of 48+
   characters that occurs verbatim in a corpus file. (`pyo3` in a workspace Cargo.toml fails for the same reason.)
4. **Report check** — with `--report <json>` (from `parity_modelcalls.py --report`) every split must have zero
   unexplained differences and the held-out case count must match the manifest.

Usage:
    python tools/parity_guard.py --record        # rewrite the manifest from the current tree
    python tools/parity_guard.py --strict        # the gate (no upstream / Rust build needed)
    python tools/parity_guard.py --strict --report parity-report.json
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "parity" / "guard" / "manifest.json"
HELDOUT = ROOT / "parity" / "guard" / "heldout.jsonl"
RECORDED_GLOBS = [
    "parity/cases/*.json",
    "crates/freehand-providers/tests/replay/streams.json",
    "crates/freehand-providers/tests/replay/manifest.json",
    "crates/freehand-agent/tests/fixtures/headless/record/*.sse",
]
HELDOUT_GLOBS = ["parity/guard/heldout.jsonl"]
MIN_RECORDED = 30
MIN_HELDOUT = 10
MIN_LITERAL = 48


def import_bench():
    """`tools/parity_modelcalls.py` as a module, for its corpus readers (`load_corpus` / `load_heldout`)."""
    spec = importlib.util.spec_from_file_location("parity_modelcalls", ROOT / "tools" / "parity_modelcalls.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def discover(globs: list[str]) -> dict[str, bytes]:
    files: dict[str, bytes] = {}
    for pattern in globs:
        for path in sorted(ROOT.glob(pattern)):
            if path.is_file():
                files[path.relative_to(ROOT).as_posix()] = path.read_bytes()
    return files


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def describe(files: dict[str, bytes], cases: int) -> dict:
    return {
        "cases": cases,
        "files": {name: {"sha256": digest(data), "bytes": len(data)} for name, data in sorted(files.items())},
    }


def corpus_counts() -> tuple[int, int]:
    bench = import_bench()
    cases = bench.load_corpus()
    recorded = sum(1 for case in cases if case.get("split", "recorded") == "recorded")
    heldout = sum(1 for case in cases if case.get("split") == "heldout")
    return recorded, heldout


def record() -> int:
    bench = import_bench()
    recorded_cases, heldout_cases = corpus_counts()
    manifest = {
        "schema": 1,
        "recorded": describe(discover(RECORDED_GLOBS), recorded_cases),
        "heldout": describe(discover(HELDOUT_GLOBS), heldout_cases),
    }
    MANIFEST.parent.mkdir(parents=True, exist_ok=True)
    MANIFEST.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"recorded: {len(manifest['recorded']['files'])} files / {recorded_cases} cases")
    print(f"heldout:  {len(manifest['heldout']['files'])} files / {heldout_cases} cases")
    print(f"manifest: {MANIFEST.relative_to(ROOT)}")
    return 0


def production_sources() -> list[tuple[str, str]]:
    """Every production `.rs` file: crates/*/src and desktop/src-tauri/src, without `tests` and without `#[cfg(test)]`."""
    roots = [ROOT / "crates", ROOT / "desktop" / "src-tauri" / "src"]
    out: list[tuple[str, str]] = []
    for root in roots:
        for path in sorted(root.rglob("*.rs")):
            parts = path.relative_to(ROOT).parts
            if "tests" in parts or "target" in parts:
                continue
            if root.name == "src-tauri" and parts[2:3] != ("src",):
                continue
            if "crates" in parts:
                try:
                    index = parts.index("src")
                    if "src" not in parts[parts.index("crates") + 1 : index + 1]:
                        continue
                except ValueError:
                    continue
                if index != parts.index("crates") + 2:
                    continue
            text = path.read_text(encoding="utf-8", errors="replace")
            # Cut only at a `#[cfg(test)]` module, not at the first inline test attribute (X F13): an inline
            # `#[cfg(test)]` helper before production code used to hide everything after it from the scan.
            for marker in ("#[cfg(test)]
mod tests", "#[cfg(test)]
mod tests"):
                at = text.find(marker)
                if at >= 0:
                    text = text[:at]
                    break
            out.append((path.relative_to(ROOT).as_posix(), text))
    return out


LITERAL = re.compile(r'"([^"]{%d,})"' % MIN_LITERAL)
SPAWNS_PYTHON = re.compile(r'Command::new\(\s*"(?:python3?|py|python\.exe)"')


def anti_cheat(corpus_text: str, problems: list[str]) -> int:
    checked = 0
    for name, text in production_sources():
        checked += 1
        match = SPAWNS_PYTHON.search(text)
        if match:
            problems.append(f"[spawn-python] {name}: production code starts a Python interpreter ({match.group(0)})")
        for forbidden in ("parity/guard", "heldout.jsonl", "parity/cases"):
            if forbidden in text:
                problems.append(f"[corpus-path] {name}: production code names {forbidden!r}")
        for literal in LITERAL.finditer(text):
            raw = literal.group(1)
            if raw in corpus_text:
                snippet = raw[:60].replace("\n", " ")
                problems.append(f"[embedded-fixture] {name}: string literal occurs verbatim in a corpus file: {snippet!r}…")
    for manifest in sorted(ROOT.glob("crates/*/Cargo.toml")) + sorted(ROOT.glob("desktop/*/Cargo.toml")):
        text = manifest.read_text(encoding="utf-8", errors="replace")
        if re.search(r'(?m)^\s*pyo3\s*=', text):
            problems.append(f"[pyo3] {manifest.relative_to(ROOT)}: workspace crate depends on pyo3")
    return checked


def check_report(path: Path, heldout_cases: int, problems: list[str]) -> None:
    if not path.is_file():
        problems.append(f"[report] {path} does not exist")
        return
    report = json.loads(path.read_text(encoding="utf-8"))
    splits = (report.get("summary") or {}).get("splits") or {}
    for split in ("recorded", "heldout"):
        entry = splits.get(split)
        if not entry:
            problems.append(f"[report] no `{split}` split in the report")
            continue
        if entry.get("differences", 0) != 0:
            problems.append(f"[report] {split}: {entry['differences']} unexplained difference(s)")
    report_heldout = (splits.get("heldout") or {}).get("cases")
    if report_heldout != heldout_cases:
        problems.append(f"[report] held-out cases: manifest {heldout_cases}, report {report_heldout}")


def strict(report: Path | None) -> int:
    problems: list[str] = []
    notes: list[str] = []
    if not MANIFEST.is_file():
        problems.append(f"[manifest] {MANIFEST.relative_to(ROOT)} is missing; run: python tools/parity_guard.py --record")
        manifest = {"recorded": {"files": {}, "cases": 0}, "heldout": {"files": {}, "cases": 0}}
    else:
        manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))

    bench = import_bench()
    recorded_cases, heldout_cases = corpus_counts()
    recorded_files = discover(RECORDED_GLOBS)
    heldout_files = discover(HELDOUT_GLOBS)
    corpus_text = "\n".join(
        data.decode("utf-8", "replace") for data in list(recorded_files.values()) + list(heldout_files.values())
    )

    for split, files, cases in (("recorded", recorded_files, recorded_cases), ("heldout", heldout_files, heldout_cases)):
        pinned = manifest.get(split) or {}
        pinned_files = pinned.get("files") or {}
        if set(files) != set(pinned_files):
            added = sorted(set(files) - set(pinned_files))
            removed = sorted(set(pinned_files) - set(files))
            if added:
                problems.append(f"[corpus-changed] {split}: files not in the manifest: {added}")
            if removed:
                problems.append(f"[corpus-changed] {split}: manifest names missing files: {removed}")
        for name, data in files.items():
            if name in pinned_files and pinned_files[name].get("sha256") != digest(data):
                problems.append(f"[corpus-changed] {split}: {name} changed since the manifest was recorded")
        if pinned.get("cases") != cases:
            problems.append(f"[corpus-changed] {split}: manifest says {pinned.get('cases')} cases, the tree has {cases}")
        notes.append(f"{split}: {len(files)} file(s), {cases} case(s), pinned")

    if recorded_cases < MIN_RECORDED:
        problems.append(f"[corpus-small] recorded: {recorded_cases} cases < {MIN_RECORDED}")
    if heldout_cases < MIN_HELDOUT:
        problems.append(f"[corpus-small] heldout: {heldout_cases} cases < {MIN_HELDOUT}")

    cases = bench.load_corpus()
    recorded_bodies = {case.get("body", "") for case in cases if case.get("split", "recorded") == "recorded"}
    recorded_names = {case["name"] for case in cases if case.get("split", "recorded") == "recorded"}
    heldout = [case for case in cases if case.get("split") == "heldout"]
    for case in heldout:
        if case.get("body", "") in recorded_bodies:
            problems.append(f"[heldout-overlap] {case['name']}: body equals a recorded case")
        if case["name"] in recorded_names:
            problems.append(f"[heldout-overlap] {case['name']}: name equals a recorded case")
    if HELDOUT.is_file():
        recorded_text = "\n".join(data.decode("utf-8", "replace") for data in recorded_files.values())
        for line in HELDOUT.read_text(encoding="utf-8").split("\n"):
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            raw = json.loads(stripped)
            body = raw.get("body", "")
            if body and body in recorded_text:
                problems.append(f"[heldout-overlap] {raw.get('name')}: body appears in a recorded fixture")

    checked = anti_cheat(corpus_text, problems)
    notes.append(f"anti-cheat: {checked} production source file(s) checked")

    if report is not None:
        check_report(report, heldout_cases, problems)
        notes.append(f"report: {report}")

    for note in notes:
        print(f"  {note}")
    if problems:
        print(f"parity guard: {len(problems)} problem(s)")
        for problem in problems:
            print(f"  {problem}")
        return 1
    print("parity guard: OK")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--record", action="store_true", help="rewrite the manifest from the current tree")
    group.add_argument("--strict", action="store_true", help="run the gate")
    parser.add_argument("--report", help="JSON report written by parity_modelcalls.py --report")
    options = parser.parse_args(argv)
    if options.record:
        return record()
    return strict(Path(options.report) if options.report else None)


if __name__ == "__main__":
    raise SystemExit(main())
