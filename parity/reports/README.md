# parity 证据与复跑口径

本目录保存上游差分报告（`parity-<upstream>-<date>.json`）。**当前状态（2026-12-22）如下**。

## 现有报告

| 文件 | 上游 | 状态 |
|---|---|---|
| `parity-0.1.3-2026-12-08.json`、`parity-0.1.3-2026-12-09.json` | 0.1.3 | 历史（124/124 通过） |
| `parity-0.1.4-2026-12-09.json`、`parity-0.1.4-2026-12-11.json` | 0.1.4 | 历史 |
| `parity-0.1.5-2026-12-11.json` | 0.1.5 | 历史（缺可校验来源字段） |
| **`parity-0.1.6-2026-12-21.json`** | **0.1.6** | **最新；Windows 上 L1–L4 全量 124 条，0 fail / 0 baseline drift；含 `generated_at`、`upstream.version=0.1.6`、`upstream.tree_sha256`（与 `UPSTREAM.lock` 一致）、`source_digest`（构建二进制 SHA256）** |

`parity/baselines` 的 124 条 `record.json` 均已按 `UPSTREAM.lock` 0.1.6 重录（`source.lock.version=0.1.6`）；7 条响应体内的下游构建号被比较归一化为占位 `0.1.4`（见下）。

## 0.1.6 重录环境与归一化（可复现说明）

- 台架源码在 `docs/18` L-87 之后归档到仓库外；本次从 git 历史 `d7c65f9` 恢复了 `tools/parity.py` 与 `tools/parity/` 到临时目录运行（**仓库内仍无 `.py`**），未改动仓库内 vendor。
- 上游 0.1.6 原生 Windows 在 `cli.py` 直接拒绝启动；本次在**临时副本**中应用 `docs/13` 记录的保留补丁（Windows 兼容 shim：`os.getuid/killpg/O_NOFOLLOW`、`signal` 常量、`fcntl` 空实现、session 锁 no-op；以及 `opencode-go` 预设），未修改 `vendor/freehand-0.1.6` 与 `UPSTREAM.lock`。
- 比较归一化（与历史台架同类，已写入该次报告的 `notes`）：
  1. 下游构建号 `0.1.6.x` 折叠为协议版本占位（`tools/parity/normalize.py` 原有 `_PRODUCT_VERSION` 规则从 0.1.5.x 扩展到 0.1.6.x；`APP_VERSION=0.1.6.2` 与上游 `0.1.6` 视为同协议版本）；
  2. 已登记的产品名重命名（`docs/18` L-69）：`index.html` 的 `FreeHand-rs` 在字节比较前还原为上游 `Freehand`；
  3. 已登记的本地扩展 `context_prompt`（`docs/18` L-76）在 `/api/settings` 等 JSON 对比中忽略。
- 其余差异未做归一化；重录过程中发现并修复的真实缺口：模型图标索引未随 crate 打包（`/api/model-icons/openai.svg` 404、web 启动 stderr 警告）→ 已内嵌 `crates/freehand-server/data/model-icons.json` 并加集成测试。

## 验收判定

- `A-M9-06` 读取 `parity/reports/parity-0.1.6-2026-12-21.json`：来源字段匹配 `UPSTREAM.lock`（0.1.6 / tree `eb75c2b3…`）、四套件齐全、`fail=0 / baseline_drift=0` → **auto-pass**（`cargo test -p freehand-gates --test gates acceptance_gate_passes` 汇总 76 auto-pass / 0 auto-fail / 43 manual / 0 unknown）。
- 限度不变：parity 全绿只表示在 `UPSTREAM.lock` 锁定上游、上述登记补丁/归一化与 `parity/cases` 登记输入上的可观测结果一致，不是“全部上游行为等价”；完整限度见 `docs/17-parity-strategy.md` §5/§6。手工验收 43 条仍需真人完成。

## 历史口径（0.1.3 时期，保留备查）

- `parity-0.1.3-2026-12-09.json`：CLI 39 + HTTP 40 + SESSION 5 + FUZZ 40 = 124，124/124 通过，0 次 baseline drift。
- 两条退役用例：`cli-check`（真实访问 `api.openai.com`，由 `cli-check-fake` 承接）、`cli-headless-bash`（沙箱下两侧 bash 都崩溃；契约由 `freehand-agent` 的 `bash_lc_semantics` / `bash_tool` / `windows_bash` 单测承接）。
