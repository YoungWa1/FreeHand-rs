# FreeHand-rs（FreeHand 的 Rust 重写）

A source-level Rust rewrite of [microsoft/FreeHand](https://github.com/microsoft/FreeHand) 0.1.5: an agent harness
that leaves the decisions to the model — one `bash` tool, a transcript the model edits itself, and four front ends
(CLI, TUI, Web, Tauri desktop) over one runtime.

This repository is the port, not the upstream project. The baseline it is measured against is pinned in
[`UPSTREAM.lock`](UPSTREAM.lock) (0.1.5, 46 files, 22,141 lines).

## Optional productization layer (`freehand-rs`)

The installer ships a second binary, `freehand-rs` (`crates/freehand-extras`), that wraps the core `freehand`
without changing its command surface, wire protocol or file formats (no `/extras.json` = arguments
passed through unchanged):

```powershell
freehand-rs --setup                 # presets incl. OpenRouter-free (budget 50/day) and ModelScope (budget 2000/day)
freehand-rs --doctor                # local self-check (core binary, auth.json, routes/keys, approval gate)
freehand-rs --routes                # routing pool + cooldown/budget status
freehand-rs --report                # local per-route counters + session stats (no telemetry)
freehand-rs --serve [PORT]          # read-only loopback status page (default http://127.0.0.1:8787/)
freehand-rs -p "task"               # routes via the configured pool; other args pass through to freehand
freehand-rs --yolo -p "task"        # one-run override of the gate (mode "deny"; "ask" prompts on a terminal)
```

`$FREEHAND_HOME/extras.json` holds routes (priority, daily_budget, cooldown_s), the default route and the approval
settings. See `docs/18` L-70 and `docs/26` §10. When the pool has routes (and no explicit `--provider/--model`
flag is given), `freehand-rs` enables request-level failover in the core: 401/402/403/404 and quota/auth codes cool
a route by status and switch to the next available one inside the same model call; 429/5xx/connection failures keep
using the turn loop's retry budget and cool the route after two consecutive failures; 400/413/415/422 and
context/content errors go back to the core's own recovery branches untouched; every attempt counts against the
route's daily budget (non-primary routes need a `model`; only routes with the same transcript API are mixed; Copilot
does not fail over). See `docs/18` L-71.

`--serve [PORT]` (default 8787, `--serve=PORT` or `FREEHAND_RS_SERVE_PORT`) binds only `127.0.0.1` and serves a
read-only HTML status page (`/`) and JSON (`/api/status`, `/healthz`): route counters/budgets/cooldowns, approval
mode, session totals. It answers GET/HEAD only, rejects a Host header that is not the bound loopback address, and
never exposes key values, prompts or transcripts (`docs/18` L-73, `docs/26` §10).

Optional parallel subtasks: set `FREEHAND_SUBTASKS=1` to add a `subtask` tool to the model (the default tool list
is still only `bash`). Several `subtask` calls in one turn start together in fresh `freehand -p <task> --json`
children (same workdir/home, inherited approval gate and failover settings), bounded by
`FREEHAND_SUBTASK_CONCURRENCY` (default 4), `FREEHAND_SUBTASK_MAX_DEPTH` (default 2) and
`FREEHAND_SUBTASK_TIMEOUT_S` (default 600, per-call `timeout_s` 1–3600); timeouts and cancellation kill the child
process tree, and results are recorded in the model's original call order.

## Build and test

```powershell
. .\env.ps1                      # finds cargo/MSVC/Python/NSIS on this machine; installs nothing
pwsh -File build.ps1 build       # cargo build (workspace)
pwsh -File build.ps1 test        # cargo test (workspace); short flags pass through: test -p freehand-core
# 环境、构建、测试、打包与依赖的完整手册见 docs/25-build-test-release.md
cargo fmt --all --check
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings
cargo xtask check                # Python-free gates: selfcheck.py checks + NUL bytes, README test count, web manifest + patch replay
cargo xtask acceptance --strict  # Python-free acceptance: docs/11-acceptance.md 119 criteria (same verdicts as tools/acceptance.py)
python tools\selfcheck.py --strict
python tools\acceptance.py --strict   # Python equivalents kept for cross-checking where an interpreter exists
```

The desktop shell and installer:

```powershell
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.1.5.11
# -> dist\installer\FreeHand_0.1.5.11_x64-setup.exe + version.json
```

## Where things are

| Path | What |
|---|---|
| `crates/freehand-core` | pure helpers: config, pricing, tool spec, Python-compatible JSON/float spelling, locks |
| `crates/freehand-providers` | SSE, the four provider transports, format conversion, retry, call trace |
| `crates/freehand-agent` | the turn loop, transcript, bash tool, compaction, hooks, status line |
| `crates/freehand-session` | session folder layout, settings merge, attachments |
| `crates/freehand-cli` / `-tui` / `-server` / `-workbench` | the four front ends |
| `crates/freehand-extras` | 可选产品化层二进制 `freehand-rs`：`--setup` 向导、危险命令审批门、路由池、`--doctor/--report`（`docs/18` L-70） |
| `desktop/` | Tauri v2 shell + NSIS installer |
| `docs/` | architecture, per-module specs, acceptance, audit reports |
| `tools/` | self-checks, acceptance matrix, parity bench, upstream fingerprint |
| `vendor/freehand-0.1.5/` | the upstream baseline itself (MIT), so a clone can verify equivalence without a machine-local checkout |

Start with [`docs/README.md`](docs/README.md) (document map), [`docs/00-overview.md`](docs/00-overview.md)
(architecture) and [`docs/22-rust-idiom-equivalence.md`](docs/22-rust-idiom-equivalence.md) (how the port stays
equivalent where Rust cannot copy Python literally).

## Status

- Tests: 树内 `#[test]` 函数 1905 个（`cargo xtask check` / `tools/selfcheck.py` 校验）；2026-12-18 实跑 `cargo test --workspace --exclude freehand-desktop --no-fail-fast -j 2`：123 个目标 **1,907 passed / 0 failed / 0 ignored**；`cargo test -p freehand-desktop --bins`：15 passed；`cargo test -p freehand-desktop-core --lib`：15 passed（均在 `env.ps1` 预期的 Medium 工具链下：`%LOCALAPPDATA%\rust-env` 与 `%LOCALAPPDATA%\fh-target`；Low 完整性目录里的产物无法启动 MSYS bash）；`fmt` / `clippy -D warnings` / `xtask check` / `acceptance --strict` 通过。
  （静态函数数与运行用例数的差来自被多个集成测试 crate 共享的 `tests/common` 模块。）
- Upstream 0.1.5 is vendored and verified by fingerprint; Rust comments name upstream symbols
  (`agent.Agent.run_turn`) rather than drifting line numbers, with the line map in
  [`docs/27-upstream-symbol-map.md`](docs/27-upstream-symbol-map.md) and the checker in
  `tools/upstream_symbols.py --check`. The equivalence audit, the control-flow matrix
  ([`docs/23-equivalence-state-machines.md`](docs/23-equivalence-state-machines.md)) and the known gaps are in
  [`docs/audit/Q-upstream-equivalence-2026-12-13.md`](docs/audit/Q-upstream-equivalence-2026-12-13.md) and the
  independent review in [`docs/audit/P-independent-review-2026-12-13.md`](docs/audit/P-independent-review-2026-12-13.md).
- Known gaps: automatic updates are unsigned (HTTPS + the release digest's SHA-256, no signature) and disabled unless
  explicitly allowed. Web ChatGPT sign-in and ACP private MCP now use cross-platform Rust implementations (shared OAuth
  flow for web + CLI; session MCP servers persisted in `.state/acp-mcp.json` and the persistent MCP proxy over a
  loopback daemon), so neither depends on POSIX. The TUI colours its blocks from the upstream palettes (`docs/18`
  L-23); the security model for users is in [`docs/26-security.md`](docs/26-security.md).

## License

MIT. See [`LICENSE`](LICENSE).
