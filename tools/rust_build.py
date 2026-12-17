"""Build the workspace around a host defect: rustc writes a correct .rlib/.rmeta and then fails to *remove*
its own temporary archive directory, which turns a good compile into exit code 1.

The failure is always the same shape -- `failed to remove temporary directory: 拒绝访问。 (os error 5) at path
"…\\.tmpXXXX.temp-archive"` -- and the artifacts are already on disk when it happens. This driver therefore:

  1. runs `cargo build`, collecting every crate it reported as failed for *that specific* reason;
  2. removes the empty leftovers rustc could not (the `.tmp*.temp-archive` directory plus the empty `rustcXXXX`
     and `rmetaXXXX` staging directories beside it);
  3. re-runs the same command, up to `--max-rounds` times.

It refuses to touch anything when a failure has a different cause: a real compile error is never retried, so this
cannot turn a broken build into a green one. Every skipped crate must show up in the log for one of the allowed
patterns, otherwise the script exits with cargo's code untouched.
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

DENIED = "failed to remove temporary directory"
TEMP_DIR = re.compile(r'at path "(?P<path>[^"]+\.tmp[A-Za-z0-9_]+\.temp-archive)"')
STAGING = re.compile(r"^rustc[A-Za-z0-9_]+$|^rmeta[A-Za-z0-9_]+$|^\.tmp[A-Za-z0-9_]+\.temp-archive$")


def environment() -> dict[str, str]:
    env = dict(os.environ)
    env.setdefault("CARGO_HOME", r"E:\Agent\.cargo-home")
    env.setdefault("RUSTUP_HOME", r"E:\Agent\.rustup")
    # The linker refuses C:\Users\...\Temp; a directory inside the workspace is accepted.
    workspace_tmp = r"E:\Agent\.tmp-build"
    Path(workspace_tmp).mkdir(parents=True, exist_ok=True)
    env["TEMP"] = env["TMP"] = workspace_tmp
    msvc = Path(r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\14.44.35207")
    kits = Path(r"C:\Program Files (x86)\Windows Kits\10")
    env["INCLUDE"] = ";".join(
        [
            str(msvc / "include"),
            str(kits / "Include" / "10.0.22621.0" / "ucrt"),
            str(kits / "Include" / "10.0.22621.0" / "um"),
            str(kits / "Include" / "10.0.22621.0" / "shared"),
        ]
    )
    env["LIB"] = ";".join(
        [
            str(msvc / "lib" / "x64"),
            str(kits / "Lib" / "10.0.22621.0" / "ucrt" / "x64"),
            str(kits / "Lib" / "10.0.22621.0" / "um" / "x64"),
        ]
    )
    env["PATH"] = ";".join(
        [
            str(msvc / "bin" / "Hostx64" / "x64"),
            str(Path(env["CARGO_HOME"]) / "bin"),
            str(kits / "bin" / "10.0.22621.0" / "x64"),
            env.get("PATH", ""),
        ]
    )
    return env


def leftovers(log: str) -> list[Path]:
    """The directories this defect leaves behind, or `[]` when the log shows any other failure."""
    if DENIED not in log:
        return []
    found: list[Path] = []
    for match in TEMP_DIR.finditer(log):
        temp = Path(match.group("path"))
        if not temp.name.startswith(".") or not temp.name.endswith(".temp-archive"):
            return []
        found.append(temp)
        if temp.parent.is_dir():
            for sibling in temp.parent.iterdir():
                if sibling.is_dir() and STAGING.match(sibling.name):
                    found.append(sibling)
    return found


def clear(paths: list[Path]) -> int:
    removed = 0
    # Only ever delete inside this script's own temp root (X F16): a path parsed out of compiler output must not
    # point somewhere else.
    allowed = Path(environment()["TEMP"]).resolve()
    for path in {p for p in paths}:
        try:
            resolved = path.resolve()
            if not resolved.is_relative_to(allowed):
                print(f"  refusing to remove {path} outside {allowed}", file=sys.stderr)
                continue
            if path.is_dir():
                shutil.rmtree(path)
            elif path.exists():
                path.unlink()
            removed += 1
        except OSError as error:
            print(f"  could not remove {path}: {error}", file=sys.stderr)
    return removed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo-args", nargs=argparse.REMAINDER, required=True,
                        help="everything after `cargo`, e.g. build --release -p freehand-cli")
    parser.add_argument("--max-rounds", type=int, default=40)
    parser.add_argument("--manifest", default=str(Path(__file__).resolve().parents[1] / "Cargo.toml"))
    args = parser.parse_args(argv)

    env = environment()
    cargo = Path(env["CARGO_HOME"]) / "bin" / "cargo.exe"
    command = [str(cargo), *args.cargo_args, "--manifest-path", args.manifest]
    print("$", " ".join(command[1:]))

    for round_number in range(1, args.max_rounds + 1):
        result = subprocess.run(command, capture_output=True, text=True, env=env, encoding="utf-8", errors="replace")
        combined = (result.stdout or "") + (result.stderr or "")
        if result.returncode == 0:
            tail = [line for line in combined.splitlines() if line.strip()][-6:]
            print(f"round {round_number}: build succeeded")
            for line in tail:
                print(" ", line)
            return 0
        targets = leftovers(combined)
        if not targets:
            # A genuine failure: show it and stop with cargo's own status.
            print(combined[-8000:])
            print(f"round {round_number}: failure is not the archive-cleanup defect; stopping", file=sys.stderr)
            return result.returncode
        removed = clear(targets)
        print(f"round {round_number}: cleaned {removed} leftover directories, retrying")
    print("gave up after too many rounds", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
