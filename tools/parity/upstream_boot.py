"""Run the upstream ``freehand`` package when ``python -m freehand`` cannot find it.

The interpreter this machine provides for parity is the embeddable CPython distribution under
``E:\\Agent\\.py-embed``. Its ``python313._pth`` switches the interpreter into isolated mode: every
``PYTHONPATH`` entry is ignored, so ``python -m freehand`` raises ``No module named freehand`` even though
``tools/parity/config.py`` puts ``E:\\Agent\\FreeHand\\src`` on ``PYTHONPATH``. The same restriction means
``site`` is never imported.

This module is the argv prefix that replaces ``-m freehand``: it reads ``PYTHONPATH`` itself, inserts the
directories on ``sys.path`` in front of the standard library path, and runs the package's ``__main__`` with
the arguments the caller passed. Nothing about the upstream package is changed or shadowed: the directories
come from the environment the rest of the benchmark already sets up.

    python upstream_boot.py --version
    == python -m freehand --version
"""
from __future__ import annotations

import os
import runpy
import sys


def _drop_script_dir() -> None:
    """Take this script's own directory off `sys.path`.

    Python puts the script's directory first, and `tools/parity/` contains `http.py` (the case harness). Without
    this, upstream's `import http.client` loads the harness module and dies with "attempted relative import with
    no known parent package" — the failure that made `find_upstream_python` reject every interpreter.
    """
    here = os.path.dirname(os.path.abspath(__file__))
    sys.path[:] = [part for part in sys.path if os.path.abspath(part or os.curdir) != here]


def _prepend_pythonpath() -> None:
    parts = [part for part in os.environ.get("PYTHONPATH", "").split(os.pathsep) if part]
    for part in reversed(parts):
        if part not in sys.path:
            sys.path.insert(0, part)


def _usable_temp_dir() -> None:
    """Create temporary directories in a way the host file sandbox allows.

    ``tempfile.mkdtemp`` creates its directory with mode 0o700. Under the sandbox this benchmark runs in, the
    ACL that mode produces on Windows denies the process itself the right to create entries inside it: upstream
    code that uses ``tempfile.TemporaryDirectory`` (the `check` command, auto-titles) dies with ``WinError 5``
    before doing any work. The wrapper below keeps the stdlib's naming and cleanup contract but creates the
    directory with the default mode, so the directory's *permissions* differ while nothing the upstream code
    writes into it, prints, or returns does.
    """
    import tempfile

    if getattr(tempfile.mkdtemp, "_parity_wrapper", False):
        return

    def mkdtemp(suffix: str | None = None, prefix: str | None = None, dir: str | None = None) -> str:
        stem = "tmp" if prefix is None else prefix
        tail = "" if suffix is None else suffix
        directory = tempfile.gettempdir() if dir is None else dir
        names = tempfile._get_candidate_names()
        for _ in range(tempfile.TMP_MAX):
            candidate = os.path.join(directory, stem + next(names) + tail)
            try:
                os.mkdir(candidate)              # default mode, not 0o700: see the docstring
                return candidate
            except FileExistsError:
                continue
        raise FileExistsError("no usable name for a temporary directory was found")

    mkdtemp._parity_wrapper = True            # type: ignore[attr-defined]
    tempfile.mkdtemp = mkdtemp


def main() -> None:
    # `runpy._run_module_as_main` runs the module in `sys.modules["__main__"].__dict__`, i.e. it replaces this
    # script's globals with the package's. Everything the recovery path needs is bound to a local first.
    wrapper = os.path.abspath(__file__)
    os_module, sys_module, run_module_as_main = os, sys, runpy._run_module_as_main  # type: ignore[attr-defined]
    _drop_script_dir()
    _prepend_pythonpath()
    _usable_temp_dir()
    # ``python -m freehand`` would leave the module file as argv[0]; the package's own parser names itself
    # "freehand", but keep argv[0] stable for the parts that print ``sys.argv[0]``.
    sys.argv = ["freehand", *sys.argv[1:]]
    try:
        # The same entry point ``-m`` uses: its traceback starts at runpy's own frame, not at a script frame.
        run_module_as_main("freehand", False)
    except SystemExit:
        raise
    except BaseException as exc:
        # Drop this wrapper's frames from the traceback: `python -m freehand` has none, and parity compares
        # stderr byte for byte (the missing-command case is a traceback). Printing through the standard hook keeps
        # the default rendering; re-raising from here would add this frame back.
        tb = exc.__traceback__
        while tb is not None and os_module.path.abspath(tb.tb_frame.f_code.co_filename) == wrapper:
            tb = tb.tb_next
        exc.__traceback__ = tb
        sys_module.excepthook(type(exc), exc, tb)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
