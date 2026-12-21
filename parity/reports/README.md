# parity 证据与复跑口径

本目录保存上游差分报告（`parity-<upstream>-<date>.json`）。**当前状态（2026-12-21）如下**。

## 现有报告

| 文件 | 上游 | 状态 |
|---|---|---|
| `parity-0.1.3-2026-12-08.json`、`parity-0.1.3-2026-12-09.json` | 0.1.3 | 历史（124/124 通过） |
| `parity-0.1.4-2026-12-09.json`、`parity-0.1.4-2026-12-11.json` | 0.1.4 | 历史 |
| `parity-0.1.5-2026-12-11.json` | 0.1.5 | 最新；缺 `generated_at` / `upstream.version` / `upstream.tree_sha256` / `source_digest` 等可校验来源字段，A-M9-06 不能据此自动判定 |

`parity/baselines` 的 `version` 字段：**0.1.4 × 128 条、0.1.5 × 3 条**。

## 0.1.6：没有差分报告（已知缺口）

- 0.1.6 升级后**没有重录** parity：台架 `tools/parity.py` 与夹具生成器已在 2026-12-18 归档到仓库外（`docs/18` L-87、`docs/25` §5.4）；上游 0.1.6 在原生 Windows 拒绝启动（`cli.py` win32 guard），需要 POSIX 环境与上游 Python 依赖。
- 因此 `cargo xtask acceptance` 的 **A-M9-06 保持 `manual`**（理由见 acceptance 输出：最新报告缺来源信息，需用真实 0.1.6 上游重录）。
- 0.1.6 等价性当前依据：源码对照（`docs/audit/upstream-update-0.1.6.md`）、`cargo test` 全量 1,962 通过（130 个测试目标，排除 desktop；desktop `--bins` 另 17 通过）、`cargo xtask acceptance --strict` 75 条自动判据。**没有逐字节差分证明。**

## 如何补齐（下次重录的前置条件）

1. 取回归档的 `tools/parity.py` 与 `parity/cases/*` 生成器（`docs/25` §5.4、`docs/17-parity-strategy.md`），放入仓库或在归档目录运行。
2. 在 POSIX 环境（Linux/WSL）下用上游 0.1.6（`vendor/freehand-0.1.6`）重录 `parity/baselines`（`--update-baselines`），再全量跑。
3. 报告必须写入 `generated_at`、`upstream.version = 0.1.6`、`upstream.tree_sha256`（与 `UPSTREAM.lock` 的 `tree_sha256` 一致）与 `source_digest`，A-M9-06 才可能自动判定。
4. 重录前不要把 0.1.6 的等价性表述为“已差分验证”；README 与本文件均按“0.1.6 差分未复跑”表述。

## 历史口径（0.1.3 时期，保留备查）

- `parity-0.1.3-2026-12-09.json`：CLI 39 + HTTP 40 + SESSION 5 + FUZZ 40 = 124，124/124 通过，0 次 baseline drift。
- 两条退役用例：`cli-check`（真实访问 `api.openai.com`，由 `cli-check-fake` 承接）、`cli-headless-bash`（沙箱下两侧 bash 都崩溃；契约由 `freehand-agent` 的 `bash_lc_semantics` / `bash_tool` / `windows_bash` 单测承接）。
- 限度：parity 全绿只表示在 `UPSTREAM.lock` 锁定上游之上、登记在 `parity/cases` 的输入可观测结果相同，不是“全部上游行为等价”。完整限度见 `docs/17-parity-strategy.md` §5/§6。
