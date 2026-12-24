# docs/archive — 归档区

> **归档 ≠ 删除，原件可查。** 本目录存放历史性、可追溯但已不再作为现行依据的文档：它们多为等价期对上游 Python 源码的逐行转录、接口对照或实现对照材料，行号锚点已随上游版本（现为 0.1.5）漂移，因此只整体移动、正文不改，需要核对时请以 `vendor/freehand-0.1.5` 的源码原件为准。原位置保留同标题存根，指向此处。

**现行入口**：行为等价与实现差异以 `docs/18-implementation-differences.md` 为准；控制流/状态机以 `docs/23-equivalence-state-machines.md` 为准；验收以 `docs/11-acceptance.md` 为准；接口契约以 `docs/archive/contract.draft.md` 为准（由 `tools/contract_extract.py` 从测试提取）。

本索引共 **15** 份归档件 = 上一轮（评审 #40 第一批）2 份 `02-runtime-*` + 本轮（2026-12-15 用户拍板“全面归档 03-* + 06-impl-*”，评审 #40 第二批）13 份 `03-interfaces-*` / `06-impl-*`。`02-runtime-agent-loop.md` 未在归档范围，仍是现行规格；`06-impl-providers.md` 保留主 agent 更正过的“原样吐回”表述（见 `docs/18` L-57）。

## 02-runtime-*（2 份，上一轮归档）

| 文件 | 是什么 | 为什么归档 |
| --- | --- | --- |
| [02-runtime-session-auth.md](02-runtime-session-auth.md) | session.py / runtime/auth.py / runtime/compaction.py / inputs.py 的逐行移植规格（22 个 Python 代码块、188 处 `.py:NNN` 锚点） | 等价期逐行转录材料，行号锚点已随上游版本漂移；行为等价以 `docs/18`、状态机以 `docs/23` 为准 |
| [02-runtime-providers.md](02-runtime-providers.md) | providers.py / wsclient.py / calltrace.py 的精确移植规格（29 个 Python 代码块、174 处 `L###` 锚点） | 同上：等价期逐行转录材料，行号锚点已随上游版本漂移；行为等价以 `docs/18`、状态机以 `docs/23` 为准 |

## 03-interfaces-*（4 份，本轮归档）

| 文件 | 是什么 | 为什么归档 |
| --- | --- | --- |
| [03-interfaces-cli.md](03-interfaces-cli.md) | CLI 接口对照：15 个顶层命令 + mcp 6 个二级动作、headless、环境变量清单、退出码与错误输出格式 | 等价期接口逐行对照材料，行号锚点已随上游版本漂移；现行契约以 `docs/archive/contract.draft.md` 为准，行为等价以 `docs/18`、状态机以 `docs/23` 为准 |
| [03-interfaces-desktop-tauri.md](03-interfaces-desktop-tauri.md) | 桌面端接口对照：Electron 壳 → Tauri v2 的启动后端契约、窗口/菜单/单实例、IPC channel 表、更新/通知/恢复与跨平台坑 | 同上：等价期接口对照材料，行号锚点已随上游版本漂移；现行契约以 `docs/archive/contract.draft.md` 为准 |
| [03-interfaces-server.md](03-interfaces-server.md) | Web 后端接口对照：57 条路由（30 GET + 27 POST）、SSE 事件流、静态资源服务、Bearer/ticket 鉴权、会话绑定与并发 | 同上：等价期接口对照材料，行号锚点已随上游版本漂移；现行契约以 `docs/archive/contract.draft.md` 为准 |
| [03-interfaces-tui.md](03-interfaces-tui.md) | TUI 接口对照：界面布局与刷新、键位绑定、斜杠命令与 `!` 前缀、渲染细节、流式渲染、非 TTY 降级与 Windows 差异 | 同上：等价期接口对照材料，行号锚点已随上游版本漂移；现行契约以 `docs/archive/contract.draft.md` 为准 |

## 06-impl-*（9 份，本轮归档）

| 文件 | 是什么 | 为什么归档 |
| --- | --- | --- |
| [06-impl-agentloop.md](06-impl-agentloop.md) | 主循环 / progress / shellenv / harbor 实现手册：实现蓝图、状态与持久化时序、验证方案、易错点 | 等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-cli.md](06-impl-cli.md) | CLI 实现手册：clap 4 命令面、headless（`-p`）路径、`web` 与 `daemon.py`、golden 快照验证 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-core.md](06-impl-core.md) | core 实现手册：`runtime/agent.py` 1–820、`prompt.md`、`modelicons.py`、`brand.py`；定价/配置/tool_specs/prompt/token 估算/图标资源 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-desktop.md](06-impl-desktop.md) | 桌面端实现手册：Tauri v2 sidecar、IPC（9 invoke + 4 send）、功能对齐、自动更新、拖拽 shim、验证与实施顺序 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-extras.md](06-impl-extras.md) | 外围实现手册：workbench / state / snapshots / export / mcp / meter / gitflow / connections / stats 的实现蓝图与验证 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-providers.md](06-impl-providers.md) | providers / wsclient / calltrace 实现手册：SSE、四类 provider、请求对账与验证（保留主 agent 对“原样吐回”表述的更正，见 `docs/18` L-57） | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-server.md](06-impl-server.md) | server.py / control.py → axum 实现手册：路由、静态资源、Bearer + ticket 鉴权、并发与 Agent 绑定、验证方案 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-session.md](06-impl-session.md) | session / auth / compaction / inputs 实现手册：会话存储、设置合并、OAuth 登录（PKCE）、压缩、附件、并发锁 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |
| [06-impl-tui.md](06-impl-tui.md) | TUI 实现手册：自绘 ANSI + 原生控制台的实现蓝图、输入时序、Windows 原生替换、验证方案 | 同上：等价期逐行转录/实现对照材料，行号锚点已随上游版本漂移；实现方法/差异以 `docs/18`、状态机以 `docs/23` 为准 |

## 2026-12-24 归档（IT-9）

- [08-phase0-frontend-desktop.md](08-phase0-frontend-desktop.md)：Tauri 时期 Phase 0 前端/桌面阶段总结（已被 Electron + TypeScript 壳取代，见 `docs/18` L-103）。
- [09-phase0-plan.md](09-phase0-plan.md)：Tauri 时期 Phase 0 详细方案与进度。
- [19-vs-upstream-0.1.1.md](19-vs-upstream-0.1.1.md)：与上游 0.1.1 快照的逐域还原度对照（现行对照见 `docs/18` / `docs/23`）。
- [21-self-iteration-plan.md](21-self-iteration-plan.md)：0.1.5 时期迭代计划（已被 `docs/audit/Z-review-and-next-iteration-2026-12-18.md` 与本轮 `docs/30` 取代）。
