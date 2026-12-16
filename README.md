# FreeHand (Rust port)

A source-level Rust rewrite of [microsoft/FreeHand](https://github.com/microsoft/FreeHand) 0.1.5: an agent harness
that leaves the decisions to the model — one `bash` tool, a transcript the model edits itself, and four front ends
(CLI, TUI, Web, Tauri desktop) over one runtime.

This repository is the port, not the upstream project. The baseline it is measured against is pinned in
[`UPSTREAM.lock`](UPSTREAM.lock) (0.1.5, 46 files, 22,141 lines).

## Build and test

```powershell
. .\env.ps1                      # finds cargo/MSVC/Python/NSIS on this machine; installs nothing
pwsh -File build.ps1 build       # cargo build (workspace)
pwsh -File build.ps1 test        # cargo test (workspace); short flags pass through: test -p freehand-core
# 环境、构建、测试、打包与依赖的完整手册见 docs/25-build-test-release.md
cargo fmt --all --check
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings
python tools\selfcheck.py --strict
python tools\acceptance.py --strict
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
| `desktop/` | Tauri v2 shell + NSIS installer |
| `docs/` | architecture, per-module specs, acceptance, audit reports |
| `tools/` | self-checks, acceptance matrix, parity bench, upstream fingerprint |
| `vendor/freehand-0.1.5/` | the upstream baseline itself (MIT), so a clone can verify equivalence without a machine-local checkout |

Start with [`docs/README.md`](docs/README.md) (document map), [`docs/00-overview.md`](docs/00-overview.md)
(architecture) and [`docs/22-rust-idiom-equivalence.md`](docs/22-rust-idiom-equivalence.md) (how the port stays
equivalent where Rust cannot copy Python literally).

## Status

- 1,805 tests / 0 failed / 0 ignored (2026-12-15, Windows, `--workspace --exclude freehand-desktop`,
  with `env.ps1`'s toolchain and a TMP outside any git work tree — `env.ps1` now chooses one);
  `fmt`/`clippy -D warnings`/`selfcheck --strict`/`acceptance --strict` green.
- Upstream 0.1.5 is vendored and verified by fingerprint; the equivalence audit, the control-flow matrix
  ([`docs/23-equivalence-state-machines.md`](docs/23-equivalence-state-machines.md)) and the known gaps are in
  [`docs/audit/Q-upstream-equivalence-2026-12-13.md`](docs/audit/Q-upstream-equivalence-2026-12-13.md) and the
  independent review in [`docs/audit/P-independent-review-2026-12-13.md`](docs/audit/P-independent-review-2026-12-13.md).
- Known gaps: Web ChatGPT sign-in is not implemented (the CLI has it); persistent MCP / ACP private MCP are POSIX-only
  upstream; automatic updates are unsigned and disabled unless explicitly allowed. The TUI colours its blocks from the
  upstream palettes (`docs/18` L-23); the security model for users is in [`docs/26-security.md`](docs/26-security.md).

## License

MIT. See [`LICENSE`](LICENSE).
