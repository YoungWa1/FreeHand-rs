# parity 证据与复跑口径

本目录保存上游差分报告（`parity-<upstream>-<date>.json`）。**当前状态（2026-12-30）如下**。

> **0.2.2 重录已完成（2026-12-30）**：`parity/reports/parity-0.2.2-2026-12-30.json` 为最新报告（上游 0.2.2 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`，Windows 上 L1–L4 全量 124 条，0 fail / 0 baseline drift；`source_digest` 为工作树 0.2.2 debug `freehand.exe` 的 SHA-256）。`parity/baselines` 124 条均已按 0.2.2 重录（`source.lock.version=0.2.2`）。`parity/guard/manifest.json` 重录（recorded 217 文件）。`A-M9-06` 恢复 auto-pass，验收汇总 90 实判 / 29 manual / 0 auto-fail。

> **0.2.1 重录已完成（2026-12-30，现为 0.2.2 锁之前的上一版报告）**：`parity/reports/parity-0.2.1-2026-12-30.json` 为最新报告（上游 0.2.1 / tree `39d18259fe87ff09…`，Windows 上 L1–L4 全量 124 条，0 fail / 0 baseline drift；`source_digest` 为工作树 0.2.1 debug `freehand.exe` 的 SHA-256）。`parity/baselines` 的 124 条均已按 0.2.1 重录（`source.lock.version=0.2.1`）。`A-M9-06` 恢复 auto-pass，验收汇总 46 实判 / 73 existence / 0 manual / 0 auto-fail。
>
> **0.2.0 重录已完成（2026-12-28）**：`parity/reports/parity-0.2.0-2026-12-28.json`（上游 0.2.0 / tree `324c0af983edcd77…`，124/124）作为历史记录保留。重录环境与归一化见下方「0.2.0 重录环境与归一化（2026-12-28）」。

## 现有报告

| 文件 | 上游 | 状态 |
|---|---|---|
| `parity-0.1.3-2026-12-08.json`、`parity-0.1.3-2026-12-09.json` | 0.1.3 | 历史（124/124 通过） |
| `parity-0.1.4-2026-12-09.json`、`parity-0.1.4-2026-12-11.json` | 0.1.4 | 历史 |
| `parity-0.1.5-2026-12-11.json` | 0.1.5 | 历史（缺可校验来源字段） |
| **`parity-0.2.2-2026-12-30.json`** | **0.2.2** | **最新；Windows 上 L1–L4 全量 124 条，0 fail / 0 baseline drift；来源字段与 0.2.2 锁一致** |
| `parity-0.2.1-2026-12-30.json` | 0.2.1 | 上一版最新（Windows 上 L1–L4 全量 124 条，0 fail / 0 baseline drift；与 0.2.2 锁不匹配，`A-M9-06` 暂用它之外的 0.2.2 报告） |
| `parity-0.2.0-2026-12-28.json` | 0.2.0 | 历史（124/124；来源与 0.2.1 锁不匹配后由 0.2.1 报告取代） |
| `parity-0.1.6-2026-12-21.json` | 0.1.6 | 历史（124/124 通过） |

`parity/baselines` 的 124 条 `record.json` 当前仍是 0.2.1 重录（`source.lock.version=0.2.1`）；**0.2.2 重录待办**：按下方同一台架与归一化，用 `FreeHand-0.2.2` 重录 124 条基线与 `parity-0.2.2-2026-12-30.json`，再 `freehand-gates guard --record`。

## 0.2.2 重录待办（2026-12-30）

- 上游：`E:\Agent\FreeHand\FreeHand-0.2.2`（`UPSTREAM.lock` 0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`）；解释器沿用 Python 3.13.9（`E:\Agent\FreeHand\.venv\Scripts\python.exe`）。
- 台架与归一化沿用下方 0.2.1 说明（`d7c65f9` 恢复、TMP 可写、产品名/locale 补丁、`context_prompt`、`opencode-go`、CSP、随机快照 commit id、crash seed 落盘等待）；0.2.2 移除了 `custom_context`、新增 `keys.answer` 等配置面变化，重录时按需增删归一化并记录。
- 产出：`parity/reports/parity-0.2.2-2026-12-30.json`（`upstream.version=0.2.2`、`upstream.tree_sha256=1f4a9ef5…`、`generated_at`、`source_digest`），`parity/baselines` 124 条 `source.lock.version=0.2.2`，`cargo run -p freehand-gates -- guard --record`；完成后 `A-M9-06` 恢复 auto-pass，并同步 `docs/11`/`docs/25`/`docs/README.md`/`README.md` 的验收与差分口径。

## 0.2.1 重录环境与归一化（2026-12-30）

- **上游与解释器**：`E:\Agent\FreeHand\FreeHand-0.2.1`；解释器 `E:\Agent\FreeHand\.venv\Scripts\python.exe`（**Python 3.13.9**）。不要用 Python 3.15：它把 argparse 的 invalid-choice 列表改成带单引号，会使 `cli-effort-invalid` / `cli-provider-invalid` 与 Rust 的 Python 3.13 兼容错误文案产生假漂移。
- **台架**：从 git 历史 `d7c65f9` 恢复 `tools/parity.py` 与 `tools/parity/` 到临时工作根（`E:\Agent\fh-parity-021`），复制 `parity/{cases,baselines}` 与 `UPSTREAM.lock`；`FREEHAND_UPSTREAM` 指向上游 0.2.1、`PARITY_UPSTREAM_PYTHON` 指向上述 Python、`PARITY_RUST_BIN` 指向本机 0.2.1 `freehand.exe`。
- **临时目录**：台架 `util.clean_env` 把子进程 `TMP`/`TEMP` 指向本机可写临时目录（Git Bash 导出的 `TMP=/tmp` 会让原生进程解析到不可写盘根）。
- **归一化（0.2.0 已有，0.2.1 继续适用）**：`index.html` 的 `FreeHand-rs` 产品名还原为 `Freehand` 并去掉本地新增的 `sessions-panel.js`/`transcript.js` 脚本行（HTML 字节比较先做归一化再取摘要）；设置 JSON 忽略 `context_prompt`；凭据列表忽略本地 `opencode-go` 预设；CSP 的 `frame-src` 顺序与追加的精确预览端口归一回上游顺序。
- **0.2.1 新增归一化/稳定性**：快照 commit id 每次随机（uuid 消息）→ `commit`/`to` 归一为 `<COMMIT>`；`session-py2rs-crash` 的台架 `_run_until_tool_call` 等 journal 出现 `tool_call` **且** `transcript.json` 已写入 `tool_calls` 后再杀进程，消除崩溃 seed 的时序抖动。
- **复跑**：`tools/parity.py --update-baselines --all` 重录基线，再 `tools/parity.py --json --all > report.json`（本次 124/124，0 fail / 0 drift）；报告补 `upstream`（取自 `UPSTREAM.lock`）、`source`（二进制路径/SHA256/`git_commit`）与 `source_digest` 后入库，并 `freehand-gates guard --record` 重录语料守卫清单。

## 0.2.0 重录环境与归一化（2026-12-28）

- **上游与解释器**：`E:AgentFreeHandFreeHand-0.2.0`（CHANGELOG 声明已原生支持 Windows 运行）；`E:AgentFreeHand.venv` 被修复为可用的 Python 3.13.9（复制 `%LOCALAPPDATA%
untime-mediumpy-embed` 并修改 `python313._pth` 指向 `.venvLibsite-packages` 与上游 `src`，通过 get-pip.py 安装 `prompt_toolkit`、`rich`、`anthropic`、`pillow`；另在 `.venvScripts` 放置可用的 `python.exe` 与 `python313._pth`）。
- **台架**：从 git 历史 `d7c65f9` 恢复 `tools/parity.py` 与 `tools/parity/` 到临时工作根（`E:Agenth-parity-020`），复制 `parity/{cases,baselines}` 与 `UPSTREAM.lock`；`FREEHAND_UPSTREAM` 指向上游 0.2.0、`PARITY_UPSTREAM_PYTHON` 指向 `.venvScriptspython.exe`、`PARITY_RUST_BIN` 指向 `E:h-target
eleasereehand.exe`。
- **临时目录**：Git Bash 导出的 `TMP=/tmp` 会让原生 Rust 进程把临时目录解析到不可写的盘根，`freehand check` 的会话创建与自动标题因此失败；台架 `util.clean_env` 现为子进程设置可写的本机临时目录。
- **归一化（已登记的本地补丁）**：构建号折叠（`0.1.6.x`/`0.2.0.x` → 占位 `0.1.4`）；`index.html` 的 `FreeHand-rs` 产品名还原为 `Freehand` 并忽略本地新增的 `insert-mode` 按钮与 `sessions-panel.js`/`transcript.js` 脚本行；设置 JSON 忽略 `context_prompt` 扩展；凭据列表忽略本地 `opencode-go` 预设；CSP 的 `frame-src` 顺序与追加的精确预览端口归一为上游形式。
- **重录时补上的 3 处移植等价缺口**：CLI 全局 `--effort` 增加 `persistent` 档位（含 usage 与 choices 文本）、`TICKET_TTL_S` 600 → 1800、导出 HTML 样式表 `@media` 行后补回空行；相关测试、导出夹具与验收门禁期望同步。
- **重现步骤**：`cd E:Agenth-parity-020`，设置上述三个变量与可写的 `TMP`/`TEMP`，先 `python tools/parity.py --update-baselines --all`（只在初次/上游变更时需要；会话套件建议在修正临时目录后单独再跑一次），再 `python tools/parity.py --json --all > report.json`；报告需补 `upstream`（来自 `UPSTREAM.lock`）、`source`（二进制路径/`binary_sha256`/`git_commit`）与 `source_digest`（同 `binary_sha256`）再入库；随后 `cargo run -p freehand-gates -- guard --record` 重录语料守卫清单并更新文档。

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
