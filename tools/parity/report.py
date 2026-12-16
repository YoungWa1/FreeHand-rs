"""Render the docs/17 §4 report: per-suite counts plus field-level diff locations, deterministically."""
from __future__ import annotations

import json
from typing import Any

SUITE_ORDER = ("cli", "http", "session", "fuzz")
SUITE_TITLES = {"cli": "CLI", "http": "HTTP", "session": "SESSION", "fuzz": "FUZZ"}
FIELD_LABELS = {"status": "status", "headers": "headers", "body": "body"}


def suite_summary(suite: dict[str, Any]) -> dict[str, Any]:
    results = suite["results"]
    passed = [item for item in results if not item["differences"]]
    drifted = [item for item in results if item.get("baseline_drift")]
    summary: dict[str, Any] = {
        "suite": suite["suite"],
        "total": len(results),
        "pass": len(passed),
        "fail": len(results) - len(passed),
        "baseline_drift": len(drifted),
    }
    fields = {"status": [0, 0], "headers": [0, 0], "body": [0, 0]}
    for item in results:
        for name, ok in (item.get("fields") or {}).items():
            if name in fields:
                fields[name][1] += 1
                if ok:
                    fields[name][0] += 1
    if fields["status"][1]:
        summary["fields"] = {name: f"{ok}/{total}" for name, (ok, total) in fields.items() if total}
    return summary


def summary_line(summary: dict[str, Any]) -> str:
    line = f"{SUITE_TITLES[summary['suite']]:<7}{summary['pass']:>3}/{summary['total']:<3} pass"
    if summary.get("fields"):
        fields = "  ".join(f"{name} {value}" for name, value in summary["fields"].items())
        line += f"   [{fields}]"
    if summary["baseline_drift"]:
        line += f"   ({summary['baseline_drift']} baseline drift)"
    return line


def render_text(report: dict[str, Any]) -> str:
    lines = [
        "parity report — every expectation below was produced by the upstream runtime, not written by hand",
        "",
    ]
    for suite in report["suites"]:
        summary = suite_summary(suite)
        lines.append(summary_line(summary))
        for item in suite["results"]:
            if not item["differences"]:
                continue
            lines.append(f"  diff {item['name']}: {_first(item['differences'])}")
            for extra in item["differences"][1:4]:
                lines.append(f"       {_clip(extra)}")
        if suite["results"] and all(item["differences"] for item in suite["results"]):
            lines.append("  (every case in this suite differs; see --json for the full field lists)")
        lines.append("")
    totals = _totals(report)
    lines.append(f"TOTAL    {totals['pass']}/{totals['total']} pass, {totals['fail']} fail"
                 f", {totals['baseline_drift']} baseline-drift")
    notes = report.get("notes") or []
    if notes:
        lines.append("")
        lines.append("notes:")
        lines.extend(f"  - {note}" for note in notes)
    return "\n".join(lines) + "\n"


def render_json(report: dict[str, Any]) -> str:
    return json.dumps(_json_view(report), indent=1, ensure_ascii=False, sort_keys=True) + "\n"


def _json_view(report: dict[str, Any]) -> dict[str, Any]:
    suites = []
    for suite in report["suites"]:
        summary = suite_summary(suite)
        suites.append({
            **summary,
            "cases": [
                {
                    "name": item["name"],
                    "status": "pass" if not item["differences"] else "fail",
                    "differences": item["differences"],
                    "baseline_drift": item.get("baseline_drift") or [],
                    "info": item.get("info") or {},
                    "input": item.get("input"),
                    "actual": item.get("actual") if item["differences"] else None,
                    "expected": item.get("expected") if item["differences"] else None,
                }
                for item in suite["results"]
            ],
        })
    totals = _totals(report)
    # `runtimes` names the upstream and port versions the run observed. It used to be dropped here, so a report could
    # not say which baseline produced it — three reports for different versions came out byte-identical.
    return {
        "schema": 1,
        "runtimes": report.get("runtimes") or {},
        "generated_at": report.get("generated_at"),
        "totals": totals,
        "suites": suites,
        "notes": report.get("notes") or [],
    }


def _totals(report: dict[str, Any]) -> dict[str, int]:
    totals = {"total": 0, "pass": 0, "fail": 0, "baseline_drift": 0}
    for suite in report["suites"]:
        summary = suite_summary(suite)
        totals["total"] += summary["total"]
        totals["pass"] += summary["pass"]
        totals["fail"] += summary["fail"]
        totals["baseline_drift"] += summary["baseline_drift"]
    return totals


def _first(differences: list[str]) -> str:
    return _clip(differences[0]) if differences else ""


def _clip(value: str, limit: int = 160) -> str:
    text = value.replace("\n", "\\n")
    return text if len(text) <= limit else text[:limit] + "…"
