# FreeHand-rs（FreeHand 的 Rust 重写）

A source-level Rust rewrite of [microsoft/FreeHand](https://github.com/microsoft/FreeHand) 0.1.6: an agent harness
that leaves the decisions to the model — one `bash` tool, a transcript the model edits itself, and four front ends
(CLI, TUI, Web, Tauri desktop) over one runtime.

This repository is the port, not the upstream project. The baseline it is measured against is pinned in
[`UPSTREAM.lock`](UPSTREAM.lock) (0.1.6, 51 files, 23,718 lines).

## Unified runtime and productization layer (`freehand-rs`)

The installer ships one runtime, `freehand-rs.exe` (`crates/freehand-extras`), which contains the whole core CLI
in process (`freehand-cli` as a library): there is no separate `freehand.exe` beside it. The core's command
surface, wire protocol and file formats are unchanged (no `$FREEHAND_HOME/extras.json` = the core's own
behaviour), and the wrapper switches add the productization layer:

```powershell
freehand-rs --setup                 # presets incl. OpenRouter-free (budget 50/day) and ModelScope (budget 2000/day)
freehand-rs --doctor                # local self-check (embedded core, auth.json, routes/keys, approval gate)
freehand-rs --routes                # routing pool + cooldown/budget status
freehand-rs --report                # local per-route counters + session stats (no telemetry)
freehand-rs --serve [PORT]          # read-only loopback status page (default http://127.0.0.1:8787/)
freehand-rs -p "task"               # routes via the configured pool; other args go to the embedded core
freehand-rs --yolo -p "task"        # one-run override of the gate (mode "deny"; "ask" prompts on a terminal)
```

Copilot is the one optional provider that needs an external runtime. The native Rust bridge `freehand-copilot-bridge`
(built by `cargo build -p freehand-extras`, source `crates/freehand-extras/src/bin/freehand_copilot_bridge.rs`) is
discovered beside the executable (override with `FREEHAND_COPILOT_BIN`) and talks JSON-RPC 2.0 over stdio to the
official Copilot CLI runtime (`copilot --headless --no-auto-update --stdio`, found via `COPILOT_CLI_PATH` or `PATH`;
the runtime is the `github/copilot-cli` release package). `FREEHAND_COPILOT_PYTHON` still accepts the official
Python SDK adapter (`uv tool install --python 3.12 "freehand-ai[copilot]"`). Nothing else in the product needs Python.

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
is still only `bash`). Several `subtask` calls in one turn start together in fresh `freehand-rs -p <task> --json`
children (same workdir/home, inherited approval gate and connection settings as CLI flags; `FREEHAND_SUBTASK_CHILD=1` keeps
them out of a second routing-pool pick), bounded by
`FREEHAND_SUBTASK_CONCURRENCY` (default 4), `FREEHAND_SUBTASK_MAX_DEPTH` (default 2) and
`FREEHAND_SUBTASK_TIMEOUT_S` (default 600, per-call `timeout_s` 1–3600); timeouts and cancellation kill the child
process tree, and results are recorded in the model's original call order.

## Build and test

```powershell
. .\env.ps1                      # finds cargo/MSVC/NSIS on this machine; installs nothing
pwsh -File build.ps1 build       # cargo build (workspace)
pwsh -File build.ps1 test        # cargo test (workspace); short flags pass through: test -p freehand-core
# 环境、构建、测试、打包与依赖的完整手册见 docs/25-build-test-release.md
cargo fmt --all --check
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings
cargo test -p freehand-gates --test gates repository_static_checks_pass                # Python-free gates: structure + upstream checks, NUL bytes, README test count, web manifest + patch replay
cargo test -p freehand-gates --test gates acceptance_gate_passes  # Python-free acceptance: docs/11-acceptance.md 119 criteria
cargo test -p freehand-gates --test gates parity_guard_passes        # corpus guard: recorded hashes, held-out isolation, anti-cheat (no Python)
```

The desktop shell and installer:

```powershell
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.1.6.3
# -> dist\installer\FreeHand_0.1.6.3_x64-setup.exe + version.json
```

## Where things are

| Path | What |
|---|---|
| `crates/freehand-core` | pure helpers: config, pricing, tool spec, Python-compatible JSON/float spelling, locks |
| `crates/freehand-providers` | SSE, the four provider transports, format conversion, retry, call trace |
| `crates/freehand-agent` | the turn loop, transcript, bash tool, compaction, hooks, status line |
| `crates/freehand-session` | session folder layout, settings merge, attachments |
| `crates/freehand-cli` / `-tui` / `-server` / `-workbench` | the four front ends |
| `crates/freehand-extras` | 统一运行时二进制 `freehand-rs`（内嵌核心 CLI）+ 产品化层：`--setup` 向导、危险命令审批门、路由池、`--doctor/--report`（`docs/18` L-70、L-86） |
| `desktop/` | Tauri v2 shell + NSIS installer |
| `docs/` | architecture, per-module specs, acceptance, audit reports |
| `desktop/` | Electron + TypeScript 桌面壳（`src/*.ts` → `dist/*.js`，`notice.html`、`installer.nsi`、`scripts/package-exe.ps1`）；`npm test` 跑更新/壳契约测试 |
| `tools/` | benchmarks, packaging/release scripts, the front-end tests (`tools/web-tests`) and the TypeScript toolchain for `crates/freehand-server/web-src` (`tools/web-types`); the static/acceptance/parity gates live in `cargo run -p freehand-gates --` |
| `vendor/freehand-0.1.6/` | the upstream baseline itself (MIT), so a clone can verify equivalence without a machine-local checkout |

Start with [`docs/README.md`](docs/README.md) (document map), [`docs/00-overview.md`](docs/00-overview.md)
(architecture) and [`docs/22-rust-idiom-equivalence.md`](docs/22-rust-idiom-equivalence.md) (how the port stays
equivalent where Rust cannot copy Python literally).

## Status

- Tests: 树内 `#[test]` 函数 1942 个（`cargo test -p freehand-gates --test gates repository_static_checks_pass` 校验）；`cargo test --workspace --no-fail-fast` 全量实跑结果见下方“当前状态”；桌面壳已改为 **Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`，`npm test` 覆盖更新逻辑与 preload/IPC 契约，`npm run build` 为严格类型检查+tsc 构建）；`fmt` / `clippy -D warnings` / `freehand-gates` 静态门禁与验收门禁通过。
  （静态 `#[test]` 属性计数为 1942；2026-12-23 移除 `desktop/src-tauri` 与 `freehand-desktop-core` 两个 Rust 桌面 crate 后由 1970 减去其 33 个测试属性，并加上 `freehand-agent/tests/lifecycle_probe.rs` 的 4 个会话生命周期回归测试与 `freehand-extras` 的 1 个 `FREEHAND_BIN` 自指向回归测试。）
- Equivalence evidence status (2026-12-22): `parity/reports/parity-0.1.6-2026-12-21.json` records the re-recorded **0.1.6** differential run on Windows: **124/124 pass, 0 fail, 0 baseline drift** (cli 39 / http 40 / session 5 / fuzz 40), with provenance fields matching `UPSTREAM.lock` (`upstream.version=0.1.6`, `tree_sha256`, `generated_at`, `source_digest`); all 124 `parity/baselines` records are `source.lock.version=0.1.6`. `A-M9-06` is therefore `auto-pass`. The re-record used a temporary reconstruction of the archived parity harness from git history, a temporary copy of upstream 0.1.6 carrying the documented `docs/13` Windows/opencode-go patches, and the registered comparison normalisations (downstream build label 0.1.6.x, product-name rename in `index.html`, local `context_prompt` extension) — see `parity/reports/README.md`. Limits: parity covers the registered inputs, not every upstream behaviour.
- Upstream 0.1.6 is vendored and verified by fingerprint; Rust comments name upstream symbols
  (`agent.Agent.run_turn`) rather than drifting line numbers, with the line map in
  [`docs/27-upstream-symbol-map.md`](docs/27-upstream-symbol-map.md) and the checker in
  `cargo test -p freehand-gates --test gates repository_static_checks_pass`. The equivalence audit, the control-flow matrix
  ([`docs/23-equivalence-state-machines.md`](docs/23-equivalence-state-machines.md)) and the known gaps are in
  [`docs/audit/Q-upstream-equivalence-2026-12-13.md`](docs/audit/Q-upstream-equivalence-2026-12-13.md) and the
  independent review in [`docs/audit/P-independent-review-2026-12-13.md`](docs/audit/P-independent-review-2026-12-13.md).
- Known gaps / release notes: automatic desktop updates no longer require a signed `update-manifest.json` (since
  2026-12-23): when a release carries one it is verified with the embedded public key (`FREEHAND_UPDATE_PUBKEY` is
  debug-only) and its SHA-256 is used, otherwise the installer is checked against the release API asset's `sha256`
  (and an update with neither is still installed). Local installers and non-release remote URLs are refused unless
  `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` is set exactly; a signed manifest older than the running version is refused. Web ChatGPT sign-in and ACP private MCP use
  cross-platform Rust implementations (shared OAuth flow for web + CLI; session MCP servers persisted in
  `.state/acp-mcp.json` and the persistent MCP proxy over a loopback daemon), so neither depends on POSIX. The TUI
  colours its blocks from the upstream palettes (`docs/18` L-23); the security model for users is in
  [`docs/26-security.md`](docs/26-security.md).

## License

MIT. See [`LICENSE`](LICENSE).
