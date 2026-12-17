# 21 · 自我迭代计划（0.1.5 对齐之后）

> **2026-12-18 更新：本轮迭代清单已由 [audit/Z-review-and-next-iteration-2026-12-18.md](audit/Z-review-and-next-iteration-2026-12-18.md) 取代；本文保留为 0.1.5 时期的历史计划。**

> **状态：只写文档，未开工。** 需求方明确“先写文档，我决定开始再迭代”。本文是开工前的唯一迭代清单；
> 未得到“开始”指令前，不改产品代码、不重录基线、不重出安装包。

## 0. 一句话结论

0.1.5 的行为重构已经完成：版本、`key_env`、compaction fallback、422 路径识别、SSE keep-alive 停滞检测、
跨进程会话锁、TUI 控制序列清洗、快照临时失败重试、OpenCode 发现请求路由头都已落地。
**当前迭代不再追新上游**，而是把“已验证的对齐”固化成可重复的发布链，并清掉少量 0.1.5 细节与工程债。

---

## 1. 当前基线（开工前必须复核）

| 项 | 当前值 | 证据 |
|---|---|---|
| 上游基准 | 0.1.5 / 46 文件 / 22,141 行 | `UPSTREAM.lock`，`selfcheck --strict` 报 `baseline matches the lock (0.1.5, 46 files)` |
| 产品版本 | `0.1.5` | `freehand_core::{VERSION, PRODUCT_VERSION}`、Cargo/Tauri semver |
| 用户保留补丁 | Windows 原生、`opencode-go`、`x-opencode-session` | `docs/13` §7；不随上游删除 |
| 全量测试 | **1,734 项 / 112 个二进制 / 0 failed / 7 ignored**（2026-12-13 实跑，见 audit/P） | `cargo test --workspace --exclude freehand-desktop --no-fail-fast` |
| parity | 124/124，0 fail / 0 drift（历史报告） | `parity/reports/parity-0.1.5-2026-12-11.json`；**本机无上游 checkout，`tools/parity.py` 无法复跑** |
| 验收 | 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown（strict PASS） | `python tools/acceptance.py --strict`（2026-12-13） |
| 安装包 | `dist/installer/FreeHand_0.1.5_x64-setup.exe` | 11,931,954 B，SHA256 `916f22b8…` |

**基线复核命令（每次迭代开始与结束各一次）：**

```powershell
. .\env.ps1
python tools\selfcheck.py --strict
python tools\acceptance.py --strict
pwsh -File build.ps1 test
python tools\parity.py --all
```

---

## 2. 已知未闭合项（按性质分类，不混为“功能缺失”）

> **2026-12-11 补充**：0.1.5 逐文件细节审计见 [audit/I-upstream-0.1.5-details.md](audit/I-upstream-0.1.5-details.md)。
> 两个 P1 已于 2026-12-11 对齐：① 自定义地址 key 变量统一走 `key_env`；② Web 取消在会话锁内
> `interrupted()`。剩余 P2-2/TUI 复制与 P2-3/MCP 纯校验仍未开工。

### 2.1 环境类：Git Bash 子进程 `0xC0000142`

**现象**：在本机 Low Integrity 构建树里，`bash_lc_semantics` 4 条、`bash_tool` 11 条以 `-1073741502`
（`0xC0000142`，DLL 初始化失败）退出；同一批测试在 Medium 构建树曾全绿。

**判断**：不是产品回归，是构建/测试进程完整性造成的启动失败。**不能**靠改业务代码迁就。

**迭代动作**：
1. 恢复 Medium 构建目录（当前 `%LOCALAPPDATA%\fh-target` 的 cargo 锁文件拒绝访问）；
2. 在该目录跑一次全量 `build.ps1 test`，记录 passed/failed/ignored；
3. 若仍有个别 `bash_*` 用例失败，再按“测试侧环境”处理，不改 `bash.rs` 的语义；
4. 文档只写这一次实跑的数字，不沿用旧数字。

**完成判据**：全量 0 failed；或每个失败都有 `0xC0000142` 级别的环境证据并被明确标注。

### 2.2 0.1.5 细节：TUI 复制标记

**上游行为**：`ui.py` 在 rich 换行处插入 `WRAP_SPACE` / `WRAP_JOIN`，在 gutter 后插入 `TEXT_START`；
鼠标选择复制时去掉 gutter、拼接被换行拆开的文本。**本项目 TUI 是自绘 ANSI**，没有 rich 的 `Text.wrap` 钩子。

**迭代动作**：
- 方案 A（推荐）：在 `freehand-tui/src/log.rs` 的 `fold` 阶段记录“这一行是逻辑行第几段、连接符是空格还是空串”，
  选择/复制时按逻辑行重组，不引入不可见控制字符；
- 方案 B：模仿上游插入 `U+2062/U+2063/U+2064`，输出/导出前剥离；
- 不修改 `export_text()` 的 golden，复制逻辑单独测试。

**完成判据**：新增 3 组测试——跨行单词、跨行空格、带 gutter 的引用；`/copy` 与鼠标选择结果等于原文。

### 2.3 0.1.5 细节：MCP socket 超时校验

**平台前提**：MCP persistent / AF_UNIX 在 Windows 原生是 N/A（`docs/18` L-17）。
**仍可做**：把上游 0.1.5 的纯函数式校验（timeout 必须是正有限数、socket 回复必须是 JSON 对象、
非法回复的固定错误文案）补到现有 stdio 路径可复用的位置，并用假 socket/假 server 测试；
不为 Windows 写 AF_UNIX 守护进程。

**完成判据**：非法 timeout / 非 JSON / 非对象回复三种失败都有固定文案与测试；平台 N/A 不扩大。

### 2.4 发布链：安装/卸载与签名

**未闭合**：
- 真实安装、卸载、升级（0.1.4.1 → 0.1.5）未在本机完整复测；
- 安装包未签名（无私钥），桌面自动更新按“无签名”实现；
- 46 条 manual 验收仍是人工项。

**迭代动作**：
1. 在干净用户目录安装 0.1.5，跑 `freehand --version`、`/api/ping`、一条真实会话；
2. 覆盖安装 0.1.4.1 → 0.1.5，确认旧进程退出、会话保留；
3. 卸载后检查 `%LOCALAPPDATA%\FreeHand`、HKCU 项、残留 `uninstall.exe`；
4. 把结果写进 `docs/12-manual-walkthrough.md`，不把 manual 项改成 auto。

**完成判据**：安装/卸载/升级三项都有实跑记录；签名缺失仍是显式限制。

### 2.5 工程债

| 项 | 现状 | 迭代动作 |
|---|---|---|
| `thiserror` 等未使用依赖警告 | build 有 warning | 清依赖或标注保留理由 |
| desktop `on_load_flag` / `root` 未使用 | warning | 清理或加 `_` |
| 文档 source-ref 漂移 181/1670 | selfcheck note | 只重锚被改文件，不做全量机械重写 |
| `docs/10` 历史数字 | 含 0.1.3/0.1.4 旧值 | 只改“当前状态”段，历史段保留 |
| `$null` 等临时文件 | 已清理 | 提交前 `git status` 检查 |

---

## 3. 迭代顺序（每步独立可回滚）

| 序 | 迭代 | 价值 | 风险 | 前置 | 验收 |
|---|---|---|---|---|---|
| I1 | Medium 环境全量测试复跑 | 高 | 低 | 无 | 全量 0 failed 或环境失败有证据 |
| I2 | TUI 逻辑行复制 | 中 | 中 | I1 | 3 组新测试 + golden 不变 |
| I3 | MCP 超时/回复校验（纯函数部分） | 中 | 低 | I1 | 3 组假 server 测试 |
| I4 | 安装/卸载/升级实跑 | 高 | 中 | I1 | `docs/12` 三项记录 |
| I5 | 工程债清理 | 低 | 低 | I1 | warning 清零或登记 |
| I7 | 自定义地址 key 变量统一 + 无 key 文案 | 高 | 中 | I1 | **已完成（2026-12-11）**：server/CLI 派生入口全部走 `key_env` |
| I8 | 取消的锁内 `on_cancel` 清理 | 高 | 高 | I1 | **已完成（2026-12-11）**：Web 取消在会话锁内调用 `interrupted()`；TUI 原本如此 |
| I6 | 发布复核（selfcheck/acceptance/parity/安装包） | 高 | 低 | I1–I5 | 四项全绿 |

**建议**：I1 未完成前不做 I2–I5 的代码改动；否则测试基线不可信。

---

## 4. 每项迭代的完成定义（DoD）

1. **行为**：先在上游 0.1.5 源码找到对应函数/行，写清“为什么这样做”；不凭“看起来合理”。
2. **测试**：新增测试覆盖“改了什么”，不是只跑旧用例；测试名称写行为，不写实现。
3. **不碰模型可见契约**：`prompt.md`、工具描述、状态行、harness 文案、首条 context 块不变；若必须变，先登记 `docs/07`。
4. **不丢用户补丁**：Windows 原生、OpenCode 预设/路由头必须仍在；回归测试至少各一条。
5. **验证四件套**：`build.ps1 test`、`selfcheck --strict`、`acceptance --strict`、`parity --all`。
6. **文档同步**：`docs/07` 台账一条、`docs/13`（若触及上游补丁）、`docs/18`（若新增语言差异）、`docs/README` 当前状态。
7. **发布物**：安装包必须从当前工作树重出，`version.json` 的 SHA256 与 `sha256sum` 一致。

---

## 5. 明确不做（本轮非目标）

| 项 | 原因 |
|---|---|
| 追 0.1.6/更高上游 | 需求方未给新基准；先把 0.1.5 固化 |
| 删除 Windows/OpenCode 补丁 | 用户需求，`docs/13` §7 已裁决保留 |
| MCP persistent/AF_UNIX 守护进程 | Windows 原生平台 N/A |
| Harbor 集成 | 需要 Linux 产物，本机构建只产 Windows |
| 代码签名 | 无私钥；不得用自签名冒充正式签名 |
| 把 manual 验收改成 auto-pass | 判据必须保持诚实 |

---

## 6. 开工/停止条件

**开工条件（三者同时满足）**：
1. 需求方明确说“开始迭代”；
2. `git status` 干净，当前提交是 `c2dc9d6` 或其后继；
3. I1 的环境方案已确定（Medium 构建目录可用，或明确接受“除 bash 环境用例外全绿”）。

**立即停止条件**：
- 出现模型可见字符串变化而无法用上游源码解释；
- parity 出现 drift 且不能归因到环境/基线；
- Windows 或 OpenCode 任一保留能力回归；
- 磁盘/构建环境阻塞，无法产出可信测试结果。

---

## 7. 给下一次会话的最小交接

- 先读：`docs/13` §7、`docs/16` §7.14、`docs/18` L-25、本文。
- 当前提交：`c2dc9d6`。
- 不要重新引入已关闭项：steer、真流式、calltrace、模型发现、Google JWT、桌面 updater、TUI 颜色/历史。
- 不要删除：`opencode-go`、`x-opencode-session`、Windows 路径。
- 如果只做一件事：先恢复 Medium 全量测试，再动任何代码。
