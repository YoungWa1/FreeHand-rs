"""Parity acceptance toolkit: one command that replays upstream-observed behaviour against the Rust port.

Modules:
    config     environment discovery (upstream Python, Rust binary), case file locations
    normalize  the docs/11 §2 N1-N7 normalisation (plus the Windows universal-newline artefact)
    util       process running, directory copying, stable JSON
    fake       scripted offline provider (the only model API these cases ever contact)
    fixtures   reuse the upstream runtime to build the starting state both sides see
    cli        CLI cases (docs/17 §2.2, docs/03 §2)
    http       HTTP route cases (docs/17 §2.3, docs/03 §4)
    sessions   two-way session interoperability (docs/17 §2.1)
    fuzz       fixed-seed differential inputs (docs/17 §2.5)
    report     deterministic text/JSON report with field-level diffs
"""

__all__ = ["config", "normalize", "util", "fake", "fixtures", "cli", "http", "sessions", "fuzz", "report"]

SCHEMA = 1
