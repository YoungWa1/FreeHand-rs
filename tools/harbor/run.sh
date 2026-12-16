#!/usr/bin/env bash
# Container-side Harbor runtime: the Rust binary runs the task in the uploaded session directory.
set -euo pipefail
H="${FREEHAND_SESSION:-/freehand}"
cd "$H"
mkdir -p log .state
# `task.md` already contains the Harbor environment note; `--harbor-root` makes the Rust harness use this exact
# directory instead of creating a session under HOME.
exec "$H/src/freehand" -p "$(cat "$H/task.md")" --harbor-root "$H" 2>>"$H/log/stderr.log"
