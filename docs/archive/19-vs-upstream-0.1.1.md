# 19. FreeHand（Python 0.1.1 快照） vs freehand-rs（对齐上游 0.1.4；历史文档，2026-12-10）

> **历史文档**：基准为 2026-12-10 时的 0.1.4；当前基准 0.1.6 见 `docs/16` §7.38 与 `docs/18` L-93/L-97；文中 `tools/acceptance.py` 已归档（`docs/18` L-87）。
>
> 本文是 2026-12-10 的一次静态对照结论。复核方式：`cargo test --workspace` + `python tools/acceptance.py` + 读 `parity/reports/parity-0.1.4-2026-12-09.json`。行号锚点会漂移，改代码后按“文件 + 函数名”复核。

## 0\. 先给结论

**功能复刻程度很高，属于"主体 1:1、边角可枚举"的水平。**

* 核心运行面（Agent 主循环、四类 provider、重试/超时、transcript、compaction、progress、定价、会话、Workbench、快照/导出、MCP 客户端）与三个主要界面（CLI、TUI、Web 后端 + 前端）基本齐全。
* **主要未还原点集中在四处**：桌面端的自动更新与部分菜单/恢复流程、WebSocket 实时 steer 的生产接线、calltrace 的写入接线、TUI 的颜色层；另有"伪流式"读取层等小项（TUI 历史落盘已于 2026-12-10 完成）。
* 官方 parity 台架 **124/124 通过（0 fail / 0 drift）**，119 条验收判据里 70 条自动通过、0 自动失败、46 条手工、3 条 unknown。文档自己也写明：**"登记输入等价 ≠ 全量等价"**。

按功能面粗看约九成已落地；但"整体等价"尚未被证明，不能被 124/124 误导。

\---

## 1\. 版本口径（会影响你怎么看结论）

* 你给的"原版" `D:\MyCode\FreeHand` 实际是 **0.1.1**（`src/freehand/__init__.py:3`）。本机没有 `D:\MyCode` 目录，2026-12-10 复核时无法验证，按外部输入采信。
* 重构版对齐的是 **0.1.4**（`UPSTREAM.lock`：47 文件 / 21,888 行，树哈希 `11401dfd…`，钉的是 `E:\\Agent\\FreeHand`）。

所以重构版里有些东西是"原版这份快照还没有"，**不算没还原**，反而说明它是按更新的上游做的：Copilot provider、ACP v1、Vertex/Bedrock/Azure/Foundry 登录、ticket 鉴权、`auth.js` 等。真正的"没还原"要看下面第 3 节。

\---

## 2\. 逐域还原度

图例：✅ 完整　🟡 基本完整（有明确小缺口）　🟠 部分　➖ 平台 N/A 或属新增能力

|功能域|原版（0.1.1 快照）|重构版|判定|说明|
|-|-|-|-|-|
|**CLI 命令面**|14 子命令 + 11 全局选项 + mcp 6 动作 + sessions 3 动作|15 子命令（+`acp`）+ mcp 6 动作，全局选项齐全|✅|`crates/freehand-cli/src/main.rs`|
|CLI 微观语义|argparse 行为|clap 复刻|🟡|帮助文本版式、`-V`/`help` 子命令、`--resume ""`、`check` 的 `--effort` 继承等属已知差异（`docs/18`、台账 21–24）|
|**Headless / `--json` / 退出码**|`-p`、schema 1 事件流、0/1/2/130|同左，事件类型一一对应|✅|`headless.rs`|
|**TUI 交互**|23 斜杠命令、键表、历史、补全、菜单、降级|23 命令 + 别名、键表、`@file` 补全、pipe 降级|🟡|`crates/freehand-tui`|
|TUI 着色|rich 语法高亮、主题|调色板/OSC 11 判定已移植，**渲染输出是纯文本，屏幕不着色**|🟠|`render.rs`；`docs/18` L-23、台账 194|
|TUI 历史持久化|跨项目共享 `history` 文件|**已实现**：`freehand_session::paths::history_file()` + `freehand-tui/src/history.rs`（`ProjectHistory` 的 load/store 逐字节移植，`# <when> · <cwd>` 注释行、本目录优先、新在前），`App::enable_history` 由 CLI 在 TTY 模式接入|✅|`freehand-tui/src/history.rs`、`freehand-cli/src/live.rs`；3 条单测（顺序/多行/缺失文件）|
|**Web 后端**|23 GET + 25 POST + SSE + 24 静态资源 + cookie/bearer 鉴权|30 GET + 27 POST（0.1.4 新增 ticket 与 put-back）+ SSE + 静态快照 + Bearer/ticket 鉴权 + PTY 终端 + HTML 预览独立源|✅|`crates/freehand-server`；多出来的是 0.1.4 能力|
|**Web 前端**|`web/` 全套|原样复用，文件齐全（仅多 `auth.js`、`MANIFEST.json`）|✅|逐文件比对 `web/` 目录一致|
|**桌面端壳**|Electron：窗口、菜单、通知、拖拽、IPC、自动更新、恢复弹窗、单实例|Tauri v2：窗口、菜单、通知窗、拖拽 shim、16 个 IPC、shim、watchdog、单实例|🟠|见下方缺口|
|**Agent 主循环**|ReAct 循环、turn/成本上限、400 回滚、空回复重试、incomplete 续调|同左 + hooks、tools gate|✅|`crates/freehand-agent/src/agent.rs`、`turn.rs`|
|**Provider**|3 类（responses/anthropic/chat）|4 类（+Copilot）+ Google ADC + 三格式互转 + Anthropic cache|✅|相对 0.1.1 是超集|
|**重试/超时/退避**|三层预算、Retry-After、抖动|同左|✅|`retry.rs`、`transport.rs`|
|**WebSocket / mid-turn steer**|Responses 的 WS steerable 调用，失败回退 HTTP|WS 状态机与回退已实现，**但没有接进生产发送路径**；消息只能排队，无实时 steer|🟠|`agent.rs` 里 `Agent` 的 inbox 注释写着"no such socket"；`docs/18` L-18、audit A-P1-1|
|**Calltrace**|运行期写 trace，`freehand trace` 读/校验|`Trace` 库 + `freehand trace` 读/校验齐全，**运行期不写 trace**|🟠|`agent.rs` 的 calltrace 段注释："This port does not write the trace yet"|
|**流式读取**|真增量|传输层先读完整响应再逐事件回调（"伪流式"）|🟠|`docs/18` L-15、台账 192|
|**Compaction / progress / shellenv**|有|有|✅||
|**认证**|ChatGPT OAuth(PKCE)、API key、gateway|同左 + Copilot + Google/Vertex + Bedrock/Azure 预设|✅|`crates/freehand-cli/src/auth.rs`、`oauth.rs`|
|**定价 / meter / Harbor 定价**|PRICING、长上下文、meter 动画|同左 + harbor 平价|✅|`freehand-core/src/pricing.rs`|
|**Session / 输入**|磁盘布局、设置合并、context block、图片、锁、fork/resume/trash/export|同左（Windows 上加锁为显式新增语义）|✅|`crates/freehand-session`|
|**Workbench**|GET/POST 动作、UI 状态（SQLite）、git 操作|19 GET + 18 POST、22 个 git 操作|✅|`crates/freehand-workbench`|
|**快照 / 导出 / gitflow**|有|有，含三方合并、undo/rewind/put-back|✅|`snapshots.rs`、`export.rs`|
|**MCP 客户端**|stdio/HTTP、分页、调用、持久 socket 守护|stdio + Streamable HTTP、分页、调用|🟡|持久 Unix socket 在 Windows 是 N/A（`AF\_UNIX`）|
|**ACP**|无（0.1.1）|ACP v1（initialize/new/load/prompt/cancel/update）|➖/✅|私有 MCP broker 在 Windows N/A|
|**Harbor 集成**|完整 adapter（容器内跑、上传、轮询、下载）|只有定价逻辑，adapter 未移植|🟡|可选/平台集成，文档登记为差异|
|**平台**|原生 Windows 直接 exit 2，要求 WSL2|Windows 原生运行（bash 定位、作业对象、ConPTY、剪贴板）|➖|属能力扩张，不是还原缺口|

\---

## 3\. 明确未还原点（按影响排序）

1. **桌面自动更新未接线**：`tauri.conf.json` 有 updater 配置，但 `desktop/src-tauri/Cargo.toml` 没有 `tauri-plugin-updater`，运行时的 `check_updates` 固定返回 `available:false`（源码注释：updater plugin lands with P0-g）。原版 Electron 有完整的下载/安装/回退流程。
2. **桌面菜单与恢复流程是子集**：重构版菜单为 File(New/Settings/Quit)、Edit、View、Help(About)；原版还有 Open Folder、Go Anywhere、Find、Window、Check for Updates，以及服务起不来时的恢复弹窗（重构版改为 watchdog 自动重启）。
3. **WebSocket 实时 steer 未接入生产路径**：`WsConn`/`SteerMode` 有实现有测试，但发送层未用；mid-turn 消息只能排队。
4. **Calltrace 只读不写**：Rust 运行不会产生新的 `trace/<id>/`，`freehand trace` 只能看 Python 版留下的记录。
5. **TUI 颜色层缺失**：主题值能选对，但屏幕不着色（纯文本渲染）。
6. **流式读取是"伪流式"**：整个响应读完才逐事件回调，delta 在结束时集中到达。
7. ~~**TUI 输入历史未持久化**~~（2026-12-10 已修：`freehand-tui/src/history.rs` + `paths::history_file()`，跨项目共享 `~/.freehand/history`）。
8. **46 条手工验收 + 3 条 unknown 未验证**：窗口、指针、真实终端、安装/卸载等，需要人上机操作。
9. **代码签名缺私钥**（`P0-PK-02/03`）。
10. **文档行号锚点漂移**（1,644 处中 229 处）——不影响功能。

## 4\. 平台 N/A（不是漏做）

* MCP 持久 stdio/socket、MCP `alive`、ACP 私有 MCP broker：都依赖 `fcntl`/`AF\_UNIX`，上游在 Windows 本身就起不来。
* `FREEHAND\_LOCK` 运行期开关：已裁决不实现（Windows 无条件加锁）。
* `\_\_terminal\_\_` 打包入口：上游只在 POSIX 用；重构版在 Windows 另做了 ConPTY 集成终端。
* Harbor adapter、SuperAgent 多 agent 编排：登记为可选/暂不实现。

\---

## 5\. 证据与限度

* **parity 台架**：124 条（CLI 39 / HTTP 40 / 双向 session 5 / fuzz 40），最新 0.1.4 报告 124/124、0 fail、0 drift（`parity/reports/parity-0.1.4-2026-12-09.json`；2026-12-10 复核 totals 仍是 pass 124 / fail 0 / baseline_drift 0）。
* **验收**：119 条判据，最近口径 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown（2026-12-10 实跑 `tools/acceptance.py` 复核一致）。
* **测试**：2026-12-11 实跑 `cargo test --workspace`：**109 个测试组、1626 passed / 0 failed / 5 ignored**。（原文写的 104 组 / 1567 通过是 0.1.3 口径，已过期；本轮重构删掉 611 行重复实现后数字仍会随提交变化，以实跑为准。）
* **限度**：parity 只覆盖登记输入；真实模型输出多样性、并发时序、平台对照、性能都无法证明（`docs/17` §5）。且 4 项手工/unknown 判据未闭合。

\---

## 6\. 一句话回答

**还原程度：高。** 功能面上，核心 harness、CLI、TUI、Web（前后端）和 Workbench 基本复刻齐全；**真正没还原的主要是桌面端的自动更新与少量菜单/恢复项，加上 WebSocket steer、calltrace 写入、TUI 着色、真流式读取这四个接线级缺口**，其余多为 Windows 平台 N/A 或可选集成。

