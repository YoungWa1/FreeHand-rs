# FreeHand 0.1.5 — vendored baseline

This directory is a **read-only copy of the upstream baseline** the Rust port is measured against:
`microsoft/FreeHand` 0.1.5, `src/freehand` (46 Python files, 22,141 lines, tree
`cee8090e57fdf4178757334577e7899ef66987436d37f36521ab10e0f563f20d`, pinned in `/UPSTREAM.lock`).

Why it is in the repository: equivalence evidence must not depend on a checkout that exists only on one machine.
With this copy, `tools/selfcheck.py --strict` verifies the 1,600+ `file.py:line` references and the lock fingerprint
on any clone, and `tools/parity.py` can run the real upstream under Python in CI.

Rules:

- **Do not edit these files.** They are the reference behaviour; a local patch makes every parity result
  meaningless. The Windows compatibility layer the product needs lives in the Rust port (`docs/13`), not here.
- Upstream is MIT-licensed; see `LICENSE` and `THIRD_PARTY_NOTICES.md` in this directory.
- To move to a new upstream version: replace this directory wholesale, update `/UPSTREAM.lock` with
  `python tools/upstream_lock.py`, then re-run `selfcheck`, `gen_fixtures --check`, `parity` and
  `acceptance` before touching product code (`docs/16`).
