"""`python tools/parity.py` — the one command docs/17 §4 asks for.

    python tools/parity.py --all                 run every case and print the per-suite report
    python tools/parity.py --list                the case names, without running anything
    python tools/parity.py --case NAME           run the suites that contain NAME and report that case
    python tools/parity.py --json --all          the same report as one JSON document
    python tools/parity.py --update-baselines    re-record the upstream expectations (parity/baselines)
    python tools/parity.py --repro               run everything twice and require identical observations

The upstream runtime is the one under `E:\\Agent\\FreeHand` (override with PARITY_UPSTREAM_PYTHON); the port is
the in-repo build `target/release/freehand.exe`, falling back to `target/debug` and the older scratch location
(override with PARITY_RUST_BIN). No case contacts a real model API: `tools/parity/fake.py` plays the provider.
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from parity import cli, config, fuzz, http, report, sessions, util  # noqa: E402

SUITE_CLASSES = {"cli": cli.CliSuite, "http": http.HttpSuite, "session": sessions.SessionSuite,
                 "fuzz": fuzz.FuzzSuite}
SUITE_ORDER = ("cli", "http", "session", "fuzz")
NOTES = [
    "Expectations are produced by the upstream runtime: parity/baselines/<case>/python/record.json, written by "
    "`--update-baselines`. Nothing is hand-written; when the lock upstream changes, the baselines are re-recorded.",
    "Comparison follows docs/11 §2 N1-N7 after decoding text with universal newlines. The newline step covers a "
    "known Windows artefact only: upstream's text-mode writes use CRLF while the Rust port writes the LF bytes the "
    "specification states (same note as the M3 fixture's record/*.on-disk).",
    "HTTP transport headers (Date, Content-Length, Connection, Server) are recorded per case but not compared: they "
    "belong to the HTTP stack, not the route contract. Content-Type/Cache-Control/CSP/Location/Set-Cookie are "
    "compared after N5/N6 normalisation.",
    "Headless stderr is compared by its last status line only; the rich activity stream's layout is explicitly not "
    "a byte contract (docs/03 §3.6). The session files it leaves are compared separately.",
    "Fuzz cases compare behaviour classes only (status/error shell/top-level keys for HTTP; exit code, streams "
    "written and a coarse outcome label for CLI), per docs/17 §2.5.",
    "The `slow` HTTP group (SSE heartbeat) runs upstream only during --update-baselines, because it waits 15+ "
    "seconds for the comment frame; --all compares the port against that stored observation.",
    "`cli-check` is retired: it calls the real api.openai.com, so its failure mode is the host network's, not the "
    "port's (the recorded expectation was a timeout that no longer reproduces). The same semantics — model listing, "
    "streaming, the tool round trip — are compared by `cli-check-fake` against the scripted provider.",
    "`cli-headless-bash` is retired: it needs a working Git Bash, and the sandbox this harness was recorded in "
    "refuses MSYS named pipes, so *both* sides crash with a non-deterministic MSYS report. The headless path is "
    "compared without a shell by `cli-headless-basic`/`cli-headless-cjk`, and the shell contract by the agent's "
    "`bash_lc_semantics`/`bash_tool` tests; re-record this case only on a host where Git Bash runs.",
    "Normalisation additionally ignores artefacts that cannot be equal by construction: the `doctor` runtime tag "
    "(`Python ...` vs `Rust ...`), the per-build `build` fingerprint, absolute Python interpreter paths, the "
    "`git repository:` line the task context gains when the scratch dir is inside a checkout, PID/disk-size/UI-byte "
    "host metrics, `<frozen ...>` traceback line numbers, and the byte count of a crashed tool result. See "
    "tools/parity/normalize.py.",
    "`http-agent-message` waits for the turn to be observed and for the post-turn auto-title thread to settle "
    "before reading state and journal; an immediate sample was the source of its 4-vs-6 items race.",
]


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="tools/parity.py", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--all", action="store_true", help="run every suite")
    parser.add_argument("--suite", default="", help="comma separated subset of cli,http,session,fuzz")
    parser.add_argument("--case", default=None,
                        help="run only the named case(s), comma separated")
    parser.add_argument("--list", action="store_true", help="list case names without running")
    parser.add_argument("--json", action="store_true", help="print the report as JSON")
    parser.add_argument("--update-baselines", action="store_true",
                        help="re-record parity/baselines from the upstream runtime")
    parser.add_argument("--repro", action="store_true",
                        help="run the selection twice and require byte-identical reports")
    parser.add_argument("--keep", action="store_true", help="keep the temporary home/work trees")
    parser.add_argument("--work-dir", default=None, help="scratch directory (default: a fresh temporary tree)")
    return parser.parse_args(argv)


def selected_suites(args: argparse.Namespace) -> list[str]:
    if args.suite:
        chosen = [name.strip() for name in args.suite.split(",") if name.strip()]
        unknown = [name for name in chosen if name not in SUITE_CLASSES]
        if unknown:
            raise SystemExit(f"unknown suite(s): {', '.join(unknown)}")
        return [name for name in SUITE_ORDER if name in chosen]
    return list(SUITE_ORDER)


def make_suite(name: str, python: Path, rust: Path, work: Path) -> object:
    return SUITE_CLASSES[name](python, rust, Path(sys.executable), work)


def list_cases(python: Path, rust: Path, work: Path, names: list[str]) -> None:
    for name in names:
        suite = make_suite(name, python, rust, work)
        if name == "fuzz":
            cases = [*suite.http_cases, *suite.cli_cases]
        elif name == "http":
            cases = [case for group in suite.spec["groups"] for case in group["cases"]]
        else:
            cases = suite.cases()
        print(f"{report.SUITE_TITLES[name]} ({len(cases)} cases)")
        for case in cases:
            print(f"  {case['name']}")


def run_suites(args: argparse.Namespace, work: Path, names: list[str]) -> dict[str, object]:
    python = config.find_upstream_python()
    rust = config.find_rust_binary()
    results = {}
    for name in names:
        suite = make_suite(name, python, rust, work)
        if name in ("http", "session", "fuzz"):
            results[name] = suite.run(update=args.update_baselines, case_filter=args.case)
        else:
            results[name] = suite.run(update=args.update_baselines, case_filter=args.case,
                                      json_out=args.json)
    return results


def build_report(results: dict[str, object], names: list[str], python: Path, rust: Path) -> dict:
    suites = [results[name] for name in names if name in results]
    return {
        "schema": 1,
        "runtimes": {"upstream": config.upstream_version(python), "port": config.rust_version(rust)},
        # Stamped so a report can be dated without parsing its file name; two runs on the same tree then differ.
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "suites": suites,
        "notes": NOTES,
    }


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    python = config.find_upstream_python()
    rust = config.find_rust_binary()
    work = Path(args.work_dir) if args.work_dir else util.temp_root("run")
    # The scratch tree usually lives inside this checkout; keep git from finding the enclosing repository so a case's
    # task context does not gain a `git repository:` line that depends on where the harness runs (see util.clean_env).
    work.mkdir(parents=True, exist_ok=True)
    os.environ["PARITY_GIT_CEILING"] = str(work.resolve())
    names = selected_suites(args)
    if args.list:
        list_cases(python, rust, work, names)
        return 0
    try:
        if args.repro:
            first = report.render_json(build_report(run_suites(args, work, names), names, python, rust))
            second = report.render_json(build_report(run_suites(args, work, names), names, python, rust))
            if first == second:
                print(f"repro: identical ({len(first)} bytes, suites: {', '.join(names)})")
                return 0
            print("repro: NOT identical", file=sys.stderr)
            return 1
        results = run_suites(args, work, names)
        payload = build_report(results, names, python, rust)
        if args.update_baselines:
            if args.json:
                counts = {name: len(results[name]["results"]) for name in results}
                print(json.dumps({"updated_baselines": counts}, indent=1))
            else:
                counts = {name: len(results[name]["results"]) for name in results}
                print("baselines recorded from the upstream runtime: "
                      + ", ".join(f"{name} {count}" for name, count in counts.items()))
                totals = report._totals(payload)
                print(f"parity after recording: {totals['pass']}/{totals['total']} pass")
            return 0
        if args.json:
            sys.stdout.write(report.render_json(payload))
        else:
            sys.stdout.write(report.render_text(payload))
        totals = report._totals(payload)
        return 0 if totals["fail"] == 0 and totals["baseline_drift"] == 0 else 1
    finally:
        if not args.keep:
            util.rmtree(work)


if __name__ == "__main__":
    # Windows consoles default to the legacy code page; the report contains ✓/→/中文, which would turn a finished run
    # into a UnicodeEncodeError. Force UTF-8 on the two streams the report is written to.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8")
    raise SystemExit(main())
