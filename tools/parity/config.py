"""Where the two runtimes are, and where the case files and baselines live."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "parity" / "cases"
BASELINES = ROOT / "parity" / "baselines"
UPSTREAM_LOCK = ROOT / "UPSTREAM.lock"
# Runs the upstream package under an interpreter that ignores PYTHONPATH (see the module's docstring).
UPSTREAM_BOOT = Path(__file__).resolve().with_name("upstream_boot.py")
# The canonical baseline tree is the one UPSTREAM.lock fingerprints. The venv shipped in it has a broken
# uv trampoline on this machine, so the judge runs under the interpreter executing parity.py with the
# upstream source and its pure-Python dependencies put on PYTHONPATH (no product/runtime dependency).
def _canon_upstream() -> Path:
    if os.environ.get("FREEHAND_UPSTREAM"):
        return Path(os.environ["FREEHAND_UPSTREAM"])
    for candidate in (
        # The repository's own baseline comes first, so CI and a fresh clone need no external checkout.
        ROOT / "vendor" / "freehand-0.1.5",
        Path(r"E:\Agent\FreeHand-main\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand\FreeHand-0.1.5"),
        Path(r"E:\Agent\FreeHand"),
    ):
        if (candidate / "src" / "freehand").exists():
            return candidate
    return Path(r"E:\Agent\FreeHand")


CANON_UPSTREAM = _canon_upstream()


def upstream_lock() -> dict:
    try:
        return json.loads(UPSTREAM_LOCK.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def upstream_prefix(python: Path) -> list[str]:
    """The argv prefix that runs the upstream package: ``<python>`` + the bootstrap.

    ``-m freehand`` is not usable here: the bundled embeddable interpreter ignores ``PYTHONPATH`` through its
    ``._pth`` file, so the package under ``CANON_UPSTREAM / "src"`` is never importable. The bootstrap reads
    ``PYTHONPATH`` and runs the package's ``__main__``. Both forms are equivalent for the cases.
    """
    return [str(python), str(UPSTREAM_BOOT)]


def _works(exe: Path, args: list[str], python: bool = True) -> bool:
    command = [*upstream_prefix(exe), *args] if python else [str(exe), *args]
    try:
        proc = subprocess.run(command, capture_output=True, text=True, timeout=120)
        return proc.returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def find_upstream_python() -> Path:
    """The interpreter with the upstream `freehand` package, in preference order."""
    parts = [str(CANON_UPSTREAM / "src"), str(CANON_UPSTREAM / ".venv" / "Lib" / "site-packages")]
    existing = os.environ.get("PYTHONPATH")
    if existing:
        parts.append(existing)
    os.environ["PYTHONPATH"] = os.pathsep.join(parts)

    candidates: list[Path] = []
    env = os.environ.get("PARITY_UPSTREAM_PYTHON")
    if env:
        candidates.append(Path(env))
    candidates += [
        Path(sys.executable),
        CANON_UPSTREAM / ".venv" / "Scripts" / "python.exe",
        ROOT / ".venv" / "Scripts" / "python.exe",
    ]
    for exe in candidates:
        # `upstream_prefix` already replaces `-m freehand`, so the argument list is just the command's own.
        if exe.is_file() and _works(exe, ["--version"]):
            return exe
    raise RuntimeError(
        "no upstream interpreter found; set PARITY_UPSTREAM_PYTHON to the Python 3.10+ executable "
        "that has the upstream `freehand` package installed"
    )


def find_rust_binary() -> Path:
    """The Rust `freehand` executable the cases run."""
    candidates: list[Path] = []
    env = os.environ.get("PARITY_RUST_BIN")
    if env:
        candidates.append(Path(env))
    name = "freehand.exe" if os.name == "nt" else "freehand"
    candidates += [
        # The in-repo release build is the one this repository's build instructions produce; the older scratch
        # locations follow, so a machine with only a debug build still works.
        ROOT / "target" / "release" / name,
        ROOT / "target" / "debug" / name,
        Path(r"E:\Agent\fh-target\debug\freehand.exe"),
        ROOT / "dist" / "freehand.exe",
    ]
    for exe in candidates:
        if exe.is_file() and _works(exe, ["--version"], python=False):
            return exe
    raise RuntimeError(
        "no Rust freehand binary found; build it with "
        "`pwsh -File E:\\tmp\\fh-cargo.ps1 -CargoLine 'build -p freehand-cli'` "
        "or set PARITY_RUST_BIN"
    )


def upstream_version(python: Path) -> str:
    proc = subprocess.run([*upstream_prefix(python), "--version"], capture_output=True, text=True, timeout=120)
    return (proc.stdout or proc.stderr).strip()


def rust_version(binary: Path) -> str:
    proc = subprocess.run([str(binary), "--version"], capture_output=True, text=True, timeout=120)
    return (proc.stdout or proc.stderr).strip()


def load_cases(name: str) -> dict:
    path = CASES / f"{name}.json"
    return json.loads(path.read_text(encoding="utf-8"))


def wanted_cases(case_filter: str | None) -> set[str] | None:
    """``--case NAME[,NAME...]``: recording a handful of new cases should build the fixture once."""
    if not case_filter:
        return None
    names = {name.strip() for name in case_filter.split(",") if name.strip()}
    return names or None


def baseline_dir(case: str) -> Path:
    return BASELINES / case


def read_baseline(case: str, side: str = "python") -> dict | None:
    path = baseline_dir(case) / side / "record.json"
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def write_baseline(case: str, record: dict, side: str = "python",
                   evidence: dict[str, bytes] | None = None) -> None:
    out = baseline_dir(case) / side
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    (out / "record.json").write_text(_stable_json(record), encoding="utf-8")
    for name, data in (evidence or {}).items():
        target = out / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)


def _stable_json(value: object) -> str:
    return json.dumps(value, indent=1, ensure_ascii=False, sort_keys=True) + "\n"

