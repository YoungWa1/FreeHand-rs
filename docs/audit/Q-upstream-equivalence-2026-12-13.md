# Q · 对照上游 0.1.5 的等价性审查（2026-12-13）

> 基准：`E:\Agent\FreeHand-main\FreeHand-0.1.5`（46 文件 / 22,141 行；`UPSTREAM.lock` 的 tree
> `cee8090e57fdf417…`，`selfcheck` 实测 **baseline matches the lock**）。
> 对象：`E:\Agent\freehand-rs`（86,954 行产品代码 + 54,745 行测试）。
> 问题：**是不是"完全等价的全量重构"？**

## 0. 结论（先给答案）

**不是"逐行/逐字节的全量等价"，但是"高覆盖的行为等价重构"。**

分三层说：

1. **核心运行面（runtime/providers/session/server 的请求、会话、持久化、协议）**：等价度高。
   有逐字节夹具、journal 逐行对账、路由/命令/动作面逐项对照；本次还校验了 1,670 处源码引用。
2. **界面面（TUI 渲染、CLI 帮助排版）**：**语义等价、呈现不等价**。CLI 的文案逐字一致但 clap 排版不同；
   TUI 的斜杠命令逐字一致，但颜色层尚未接入渲染（已登记 L-23）。
3. **明确未实现/平台 N/A**：Web 端 ChatGPT 浏览器登录（上游有、Rust 返回"未实现"）、MCP 持久化守护
   （上游 POSIX-only）、ACP 私有 MCP（上游 Windows 根本起不来）。这些是**功能差**，不是"等价"。

一句话给决策者：**可以作为 0.1.5 的可用替代品**（Windows 原生场景甚至更强），
**但不能声称"每一行都等价"**；发布说明里应写清 §4 的差异清单。

---

## 1. 方法与证据

| 手段 | 结果 |
|---|---|
| `UPSTREAM.lock` 校验 | ✅ 46 文件 / 22,141 行 / tree 匹配（`selfcheck --strict`） |
| 文档源码引用 | 1,670 处 `file.py:line` 全部在范围内；**181 处引用的符号已漂出 ±80 行**（note，不失败） |
| 生成夹具 | `python tools/gen_fixtures.py --check`：**12 个夹具与干净 0.1.5 的输出差异 0** |
| CLI 命令面 | 15/15 命令；每个命令的 `--flag` 集合**完全相同**（脚本比对） |
| CLI 文案 | 描述逐字一致；排版不同（argparse vs clap，见 §3.2） |
| 斜杠命令 | 23 条 + 3 个别名（`/branch` `/clear` `/exit`），描述逐字一致 |
| Workbench 动作 | 上游 15 GET + 12 POST 基名；Rust 19 GET + 18 POST 行（子动作拆开），**全覆盖** |
| 全量测试 | 112 个二进制 / **1,734 项** / 0 失败 / 7 ignored（详见 §7 的实跑命令） |
| 消息文本 | 975 条 ≥24 字符的非 docstring 文本，**762 条（78.2%）逐字出现**；按句首 48 字符算 **84.8%**；差额见 §4.3 |
| parity 台架 | 历史报告 124/124；**基线已 vendored 进 `vendor/freehand-0.1.5`**，CI 的 `parity` 任务在 Linux 上直接跑真上游；Windows 本机仍受上游 win32 拒绝限制（§6） |

> 说明：消息覆盖率是**启发式**指标（格式化串会被拆开、Rust 侧可能重排），只用来找可疑点；
> 每个疑点都在 §4 逐条人工核对过。

---

## 2. 46 个上游文件 → Rust 落点（逐文件判定）

判定口径：
**A** = 有直接差分测试（字节/事件）；**B** = 实现存在、关键路径有测试但未逐分支复核；
**C** = 部分实现/有已知缺口；**N/A** = 平台不存在；**D** = 文档/注释已登记差异。

### 2.1 runtime（9 文件）

| 上游 | 行 | Rust | 判定 |
|---|---|---|---|
| `runtime/agent.py` | 1909 | `agent/{turn,agent,bash,statusline,transcript,progress}` | **A**（transcript/result/journal 逐字节；`turn_loop`/`m3_end_to_end`） |
| `runtime/providers.py` | 1924 | `providers/{send,responses,chat,anthropic,convert,retry,transport,sse}` | **A**（请求体/SSE 夹具、replay） |
| `runtime/auth.py` | 522 | `cli/auth.rs`、`session` 的凭据层 | **B**（登录/凭据测试多；OAuth 浏览器流程无真实端到端） |
| `runtime/compaction.py` | 261 | `agent/compaction.rs` | **A**（阈值/摘要/归档/失败不污染计数） |
| `runtime/copilot.py` | 211 | `core/copilot.rs` + `cli/copilot.rs` | **B**（协议有 fake adapter；真实 SDK 未装） |
| `runtime/progress.py` | 52 | `agent/progress.rs` | **A**（静默秒数/上限/原文） |
| `runtime/shellenv.py` | 43 | `agent/bash.rs` 的环境过滤 | **A**（过滤矩阵） |
| `runtime/wsclient.py` | 210 | `providers/ws.rs` | **B**（真实 socket 测试；帧字节级未全对） |
| `runtime/calltrace.py` | 182 | `providers/calltrace.rs` | **A**（文件名/哈希/内容） |

### 2.2 CLI / 会话 / 服务（9 文件）

| 上游 | 行 | Rust | 判定 |
|---|---|---|---|
| `cli.py` | 1372 | `cli/{main,headless,live,auth,oauth,service,sessions,skills,mcp,trace,update,diagnostics,copilot,acp,web,tui}.rs` | **A**（15 命令 + flags + 文案；`-p`/`--json`/退出码） |
| `session.py` | 1092 | `session/{store,config,settings,paths,models,presets,console}` | **A**（`new_config` 14 步、context 块逐字节） |
| `server.py` | 1289 | `server/{hub,serve,static,sse,http/*}`、`control.rs` | **A/B**（57 路由面；鉴权/SSE/turn/undo 有测试） |
| `control.py` | 1146 | `server/control.rs` + `routes_*` | **B**（会话/终端/回滚/改写覆盖广） |
| `connections.py` | 386 | `server/control.rs`、`session/presets.rs` | **B**（服务表/连接切换；发现错误分类有逐句测试） |
| `daemon.py` | 170 | `cli/web.rs` | **B**（`web --background/--serve`、web.json） |
| `workbench.py` | 774 | `workbench/workbench/{mod,get,post}.rs` | **A**（19 GET + 18 POST 行，GET/POST 夹具） |
| `workbench_state.py` | 89 | `workbench`（rusqlite） | **B**（草稿/历史；SQLite 文件契约） |
| `suggestions.py` | 155 | `server` 的 suggestion 路由 | **B**（独立模型调用、缓存、会话隔离测试） |

### 2.3 外围与集成（8 文件）

| 上游 | 行 | Rust | 判定 |
|---|---|---|---|
| `export.py` | 375 | `workbench/export.rs` | **A**（Markdown/HTML 渲染与 golden） |
| `snapshots.py` | 610 | `workbench/snapshots.rs` | **A**（git 对象、undo/restore/put-back、冲突） |
| `gitflow.py` | 230 | `workbench/gitflow.rs` | **A**（worktree/branch） |
| `meter.py` | 333 | `workbench/meter.rs` | **B**（token/成本分段） |
| `limits.py` | 190 | `workbench/limits.rs` | **A**（安装器/限制表） |
| `mcp.py` | 526 | `workbench/mcp.rs`、`cli/mcp.rs` | **C**（Stdio/HTTP 有；持久化守护 N/A，L-17） |
| `html_preview.py` | 106 | `server/html_preview.rs` | **A**（独立 origin、Host、CSP） |
| `integrations/harbor.py` | 232 | `workbench/limits.rs` + `--harbor-root` | **B**（容器 runtime；未跑真实 Harbor） |

### 2.4 TUI / 外观（6 文件）

| 上游 | 行 | Rust | 判定 |
|---|---|---|---|
| `tui.py` | 1777 | `tui/{app,input,layout,render,log,selection,clipboard,commands,files,ask}` | **B**（键位/命令/布局/ask；渲染自绘） |
| `ui.py` | 3375 | 同上 + `live.rs` | **B/C**（文本与命令一致；**颜色层未接入**，L-23） |
| `style.py` | 170 | `tui/theme.rs` | **B**（调色板/背景判定移植；消费端未着色） |
| `terminal_theme.py` | 123 | `tui/theme.rs` | **B**（OSC 11 探测） |
| `brand.py` | 65 | `tui/brand.rs` | **A**（字形 golden） |
| `terminals.py` | 108 | `server/pty.rs` | **A**（12 终端/尺寸/回滚/作业对象） |

### 2.5 其它（14 文件）

| 上游 | 行 | Rust | 判定 |
|---|---|---|---|
| `acp.py` | 459 | `cli/acp.rs` | **B**（initialize/new/load/prompt/cancel/update） |
| `acp_mcp.py` | 336 | —（`mcpServers` 返回 -32602） | **N/A**（`fcntl`/`AF_UNIX`，上游 Windows 也起不来；L-24） |
| `copilot_bridge.py` | 321 | 由 `core/copilot.rs` **启动同名的 Python 模块** | **A**（协议；需要 Python 环境） |
| `modelicons.py` | 156 | `server/routes_misc.rs` | **B**（SVG/缓存/CSP；本仓库无生成物时 404） |
| `modelmetadata.py` | 172 | `core/modelmetadata.rs` | **A**（模型元数据合并） |
| `stats.py` | 150 | `cli/diagnostics.rs` | **B**（Freehand/Codex/Claude 日志统计） |
| `usercommands.py` | 106 | `cli/usercommands.rs` | **A**（展开/可用性） |
| `hooks.py` | 113 | `agent/hooks.rs` | **A**（临时文件接管道、超时、kill 树；L-20 文档已过期） |
| `inputs.py` | 294 | `tui/files.rs`、`session` 的附件 | **B**（图片路径/历史/补全） |
| `terminal_child.py` | 17 | `server/pty.rs`（ConPTY） | **D**（机制不同，结果等价） |
| `__init__.py` / `__main__.py` / `runtime/__init__.py` / `integrations/__init__.py` | 10 | `main.rs` 等 | **A**（入口） |

**覆盖率**：46/46 有落点或明确的 N/A 裁决（表中 44 行，三个 `__init__` 合并为一行）。
A 级 21、B 级 17、A/B 1、C 1、B/C 1、N/A 1、D 1。

---

## 3. 已验证的等价点（可直接引用的证据）

### 3.1 运行与持久化
- `transcript.json` / `meta.json` / `result.md` 与上游夹具**逐字节相等**（`m3_end_to_end`、`A-M3-01/02/03`）。
- journal 的行序、键集合与值（归一化时间/路径后）**差异 0**（`journal_parity`、`A-M3-04`）。
- 状态行格式与上游逐字一致：`[harness] turn {n} | context … tokens | total in … (cached …) out … | … min elapsed`，
  成本未知时**整段省略**（`statusline.rs` 顶部注释 + 夹具）。
- compaction 默认值 `reserve_tokens=16384`、`keep_recent_tokens=20000`、`enabled=false` 与上游相同（`config.rs`/`compaction.rs`）。
- `config.json` 的 32 个 `_doc` 文案、键序、默认值由 `tests/parity.rs` 对照夹具。
- **12 个生成夹具（模型元数据、默认配置、提示词等）与干净 0.1.5 的 `gen_fixtures.py` 输出差异 0**
  （2026-12-13 实跑，`FREEHAND_SRC` 指向 `FreeHand-main/FreeHand-0.1.5/src`）。

### 3.2 命令面
- 15 个顶层命令与上游同名同序；每个命令的 `--flag` 集合**完全相同**（2026-12-13 脚本比对）。
- 帮助**描述**逐字保留；排版由 clap 决定（`Usage:`/`Options:`、折行），与 argparse 不同（§4.2）。
- 23 条斜杠命令 + 3 个别名，描述逐字一致（`commands.rs` vs `ui.py:54-82`）。

### 3.3 服务面
- 鉴权四件套（Host/Origin/JSON Content-Type/常量时间 token）与上游一致；ticket 作用域与 TTL 一致。
- 静态页 CSP、`Referrer-Policy: no-referrer`、`X-Content-Type-Options: nosniff`、`/api/model-icons` 的公开策略一致。
- 文件读取的四个根 + `canonicalize` 白名单、图片魔数嗅探、100 MB 下载上限一致。
- HTML 预览的独立 origin + `sandbox allow-scripts` + `default-src 'none'` 一致。
- 57 条路由（上游 `get`/`post` 分发）在 Rust 的 53 个 axum `route()` 条目里覆盖（一个条目可挂多方法/多子路径）。

### 3.4 外围
- Workbench：上游 15 个 GET 基名 + 12 个 POST 基名全部存在；Rust 拆成 19 GET + 18 POST 行（子动作显式化）。
- 快照：undo/restore/put-back/conflict/force 的字节与 git 对象语义有测试。
- 导出：Markdown/HTML 的 renderer 与 golden 对齐。
- 终端：12 个上限、64 KB 输入、1M 字符回滚、2..=200 × 10..=500 尺寸夹取、作业对象杀全树。

---

## 4. 已知不等价（分类，不混为"功能缺失"）

### 4.1 功能未实现（用户可见）

| # | 差异 | 上游 | Rust | 影响 | 状态 |
|---|---|---|---|---|---|
| Q-1 | **Web 端 ChatGPT 浏览器登录** | `POST /api/login {service:"chatgpt"}` 启动 OAuth，返回 `url`，`settings()` 轮询 `done` | 返回同形状，但 `error` 恒为"本构建未实现 ChatGPT 浏览器登录"，`done=false` | 网页/桌面端无法用 ChatGPT 计划登录（CLI 的 `freehand login` **有** OAuth） | 代码注释称"deliberate difference"，但 **docs/18 未登记** |
| Q-2 | **TUI 颜色层** | `rich`/`prompt_toolkit` 按语义色绘制 | `render.rs` 只产出纯文本；`theme.rs` 只负责"选哪个主题" | `/theme` 能切换、屏幕颜色不变 | 已登记 L-23；README 曾误称已关闭 |
| Q-3 | **MCP 持久化守护** | POSIX `AF_UNIX` + `flock` 保活 | 每次调用起一个 stdio 进程 | 每次工具调用多一次进程启动；无跨调用会话 | 已登记 L-17（平台决定） |
| Q-4 | **ACP 私有 MCP** | `acp_mcp.py`（顶层 `fcntl`，Windows 直接 ImportError） | `mcpServers` 返回 `-32602`；`mcpCapabilities.http=false` | 编辑器不能通过 ACP 提供私有 MCP | 已登记 L-24（平台 N/A） |

### 4.2 呈现差异（内容相同、排版不同）

- **CLI 帮助**：argparse 的 `usage:` + 80 列折行 vs clap 的 `Usage:`/`Options:`/`<VALUE>`。
  文案逐字一致；任何按字节比较帮助的 parity 用例都必须先规范化。
- **TUI 布局**：rich 的表格/折行算法 vs 自绘；`export_text()` 的 golden 覆盖了文本，不覆盖颜色与像素级折行。

### 4.3 措辞差异（示例，逐条人工核对）

- ACP 图片错误：上游 `Image content requires a supported image MIME type.` → Rust
  `Unsupported image format or mismatched MIME type.`（`cli/acp.rs:104`）。
- 部分控制面提示被重写或拆分（`control.py` 的 "Take back the newest matching message first." 等未逐字出现）。
- 上游 975 条 ≥24 字符文本中 213 条未逐字出现；其中大多数是**格式化片段**（前后拼接、占位符、
  换行敏感），少数是上述重写。**这是"行为等价"里最薄的一层证据**，建议后续按文件做逐句对照表。

### 4.4 平台/产品决定（不是漏移植）

- Windows 原生：上游 0.1.5 在 `win32` 直接拒绝运行（`cli.py:1198`）；Rust 保留 Windows 兼容层
  （`wincompat` 等价物、`taskkill /T`、`LockFileEx`、ConPTY）。**"上游在 Windows 的行为"本身不可比。**
- OpenCode 路由头（`x-opencode-session`）是保留扩展（docs/13 §7）。
- `terminal_child.py` 的 `preexec_fn` 方案在 Windows 不存在，改用 ConPTY（结果等价）。

---

## 5. 文档与实现的状态漂移（本次发现）

| 文档 | 写的 | 实际 | 处理 |
|---|---|---|---|
| `docs/18` **L-20** | hooks"待实现" | `agent/hooks.rs` 已实现（临时文件接管道、超时、kill 树） | 本次改为"已实现" |
| `docs/18` | 未登记 Q-1（Web ChatGPT 登录） | 代码有明确分支 | 本次新增 **L-26** |
| `docs/README.md` | "全量 0 failed / 自检 no problems" | 修复前为红（copilot 测试陈旧、clippy 失败、fmt 未用） | 本次修复后变绿，数字更新 |
| `docs/10` | agent 210 / server 287 / workbench 181 / tui 203 | 213 / 336 / 186 / 204 | 本次更新 |
| 源码引用 | 1,670 处 | 181 处符号漂出 ±80 行 | 保留为 note；建议下次上游升级时用 `reanchor.py` |

---

## 6. parity 为什么在本机跑不了，以及两条复跑路径

**事实（2026-12-13 更新）**：
1. 上游 0.1.5 已 **vendored 进仓库**（`vendor/freehand-0.1.5`，MIT，`selfcheck` 校验指纹通过）；
   干净 0.1.5 在 `win32` 仍直接打印"does not run natively on Windows yet"并退出 2，所以**本机 Windows**
   不能直接跑 parity；CI 的 `parity` 任务在 Ubuntu 上装 `prompt_toolkit/rich/anthropic` 后直接跑同一份基线。
2. 干净 0.1.5 在 **WSL2 的 Python 3.12** 里可以运行（`python3 -m freehand --version` 输出 `freehand 0.1.5`）。
3. 但 parity harness 用 Windows 路径与 `subprocess` 直接调上游，未做 WSL 路径转换，所以不能直接切过去。

**复跑路径 A（推荐，最接近历史口径）**：按 `docs/13` §1 在干净 0.1.5 的**副本**上重新应用 Windows 补丁
（`wincompat.py`、移除 win32 守卫、`fcntl`/`getuid` 守护），把 `FREEHAND_UPSTREAM` 指向该副本，
`PARITY_UPSTREAM_PYTHON` 指向一个装了 `prompt_toolkit/rich/anthropic` 的 Python，再跑
`python tools/parity.py --all`。**不要改基线原件。**

**复跑路径 B（WSL 桥接）**：让 harness 的 `upstream_prefix` 支持 `wsl.exe -d Ubuntu -e python3 <boot>`，
并把 `PYTHONPATH`、cwd、夹具里的 Windows 路径翻译成 `/mnt/...`。工作量大，但能完全避开"给上游打补丁"。

> 在此之前，**"124/124"只能作为历史证据引用**，不能当作本次审查的实测结论。

---

## 7. 复现命令（本次实测）

```powershell
. .\env.ps1
$env:FREEHAND_UPSTREAM = 'E:\Agent\FreeHand-main\FreeHand-0.1.5'
python tools\selfcheck.py --strict      # no problems; baseline matches the lock (0.1.5, 46 files)
python tools\acceptance.py --strict     # auto-pass 70 / auto-fail 0 / manual 46 / unknown 3 (PASS)
cargo fmt --all --check                 # 0 diffs
cargo clippy --workspace --exclude freehand-desktop --all-targets -- -D warnings   # 0
cargo test  --workspace --exclude freehand-desktop --no-fail-fast                  # 见 §7.1
```

### 7.1 测试实跑

- 112 个测试二进制；**1,734 passed / 0 failed / 7 ignored**（最终实跑；多出的 ignore 是 Windows 上的 `!command` 中断用例）。
- 注：PTY 中断用例 `test_the_persons_own_command_is_stopped_by_an_interrupt` 在本机曾出现
  偶发超时（一次 300 秒、一次挂住；单独复跑 3 次中 2 次通过），最终全量通过。它依赖 Windows
  控制台事件与 `taskkill`，判定为**测试环境的时序敏感**，不是产品回归；CI 在 Linux 上不受此影响。
- 历史口径（0.1.5 收尾）为 1,626 passed；本次多出的部分是 2026-12-13 新增的回归测试与既有测试的补齐。

---

## 8. 最终判断

| 问题 | 回答 |
|---|---|
| 是不是"健全的项目"？ | **是**。9 crate 单向分层、1,700+ 测试、安全面逐条实现、文档密度罕见；修复后 fmt/clippy/selfcheck/acceptance 全绿，有 CI 与版本控制。 |
| 是不是"完全等价的全量重构"？ | **不是逐行/逐字节的全量等价**，是**高覆盖的行为等价重构**：核心运行面有强证据；界面呈现与 4 个功能点是已知差异。 |
| 最薄的三块证据 | ① 消息文本 78–85% 逐字覆盖（其余多为拆分/重写）；② TUI 颜色未接入；③ parity 本机不可复跑。 |
| 发布前必须做的 | ① 修 §7.1 的 PTY 偶发；② 把 Q-1 写进发布说明（或实现 Web OAuth）；③ 复跑 parity（路径 A/B）。 |
| 置信度 | 核心 runtime/providers/session/server：**高**；TUI：**中**；ACP/持久化 MCP：**N/A**；Web 登录：**明确缺失**。 |

> 一句话：**它把"模型的上下文与工具循环"这条主干等价地搬过来了，并且比上游多了 Windows 原生能力；
> 但"完全等价"这个词不成立——呈现层与少数功能点仍有差异，且差异清单本身需要随上游升级维护。**
