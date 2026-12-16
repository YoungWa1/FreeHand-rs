> 状态更新（2026-12-12）：本文是历史全量首查；逐文件测试先行账本见
> `docs/audit/0.1.5-file-by-file-refactor.md`。

# K · Rust 重写版 ↔ 上游 0.1.5 全量源码对齐审查

> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5`（`__version__ = "0.1.5"`）
> Rust：`E:\Agent\freehand-rs` HEAD `15332d8` 工作树
> 方式：从**上游源码**出发（不是 0.1.4→0.1.5 的 diff）。用 AST 抽出上游 29 个模块的**全部 986 个函数/方法**，
> 逐模块到 Rust 侧找对应实现（同名 → 语义 → 行为三层），只读，不改代码。
> 结论：**核心运行时基本对齐；有 5 处确认的行为缺口，另有约 150 个上游函数属渲染/协议内部，本端口以不同架构重写，
> 按行为而非函数名对齐。** 下面把“已核对等价”“确认缺口”“架构性差异”“未逐函数核对”分开写，避免把“名字不同”误报成缺口。

---

## 0. 方法与口径

| 口径 | 说明 |
|---|---|
| 函数总数 | 上游 29 文件 **986** 个函数/方法（AST，含类内方法） |
| 同名对应 | Rust 中能找到同名 `fn` 的 **565** 个 |
| 名称不同但行为等价 | 逐模块核对的 **≈240** 个（见 §3，抽样列证据） |
| 确认缺口 | **5** 处（§2） |
| 架构性差异（非缺口） | 上游 `ui.py`/`tui.py` 的 rich/prompt_toolkit 内部、`server.py` 的 `BaseHTTPRequestHandler` 方法、POSIX 进程/权限（§4） |
| 未逐函数核对 | UI 渲染内部约 150 个（§5，明确列出，不当作已对齐） |

“对齐”按**行为**判：同一输入产生同一输出/同一副作用/同一文案，函数名与分层可以不同。

---

## 1. 逐模块覆盖

| 上游模块 | 行数 | 函数 | 同名对应 | Rust 落点 | 核对结论 |
|---|---:|---:|---:|---|---|
| `runtime/agent.py` | 1909 | 88 | 56 | `freehand-agent`（agent.rs / turn.rs / compaction.rs / journal.rs / transcript.rs） | 主循环、重试、压缩、工具、取消、快照联动对齐；**`failure_text` 整套缺失**（§2-G1） |
| `runtime/providers.py` | 1924 | 108 | 65 | `freehand-providers`（send.rs / ws.rs / transport.rs / chat.rs / anthropic.rs / sse.rs / google.rs / copilot.rs） | 三种 provider 的请求体/头/流/错误映射对齐；**WS 停摆看门狗缺失**（§2-G2） |
| `runtime/compaction.py` | 261 | 17 | 12 | `freehand-agent/src/compaction.rs` | 阈值、准备、应用、指纹、用量检查对齐 |
| `runtime/auth.py` | 522 | 31 | 22 | `freehand-cli/src/auth.rs`、`oauth.rs`、`freehand-providers/src/google.rs` | token 存储/刷新/登出对齐；`0700` 为 Windows no-op（§4） |
| `runtime/shellenv.py` | 43 | 1 | 1 | `freehand-agent/src/bash.rs`（`filter_env`） | 对齐 |
| `session.py` | 1092 | 58 | 48 | `freehand-session`（config/store/models/presets/paths） | 预设、配置合并、目录、回收站、模型目录对齐 |
| `ui.py` | 3375 | 188 | 96 | `freehand-tui` + `freehand-cli/live.rs`；浏览器侧由**同源 vendored JS** 承担 | 终端渲染以不同架构重写：语义对齐（块/工具/状态/计划/压缩提示），**鼠标选区复制未实现**（§2-G5） |
| `tui.py` | 1777 | 105 | 33 | 同上 | 屏幕/滚动/搜索/键位对齐；选区模型未移植（§2-G5） |
| `snapshots.py` | 610 | 37 | 11 | `freehand-workbench/src/snapshots.rs` | checkpoint/commit/restore/conflict/index.lock 对齐；内部 helper 合并为模块函数 |
| `mcp.py` | 526 | 37 | 17 | `freehand-workbench/src/mcp.rs`（stdio/http）、`freehand-cli/src/mcp.rs` | stdio 客户端对齐；**EOF 后未重入队**（§2-G3）；persistent Unix socket 平台不适用（§4） |
| `control.py` | 1146 | 46 | 32 | `freehand-server/src/control.rs` | 会话锁、share、重放、撤销预览、`SessionBusy` 对齐 |
| `cli.py` | 1372 | 38 | 15 | `freehand-cli/src/*`（命令在 main.rs 子命令树） | 命令集与参数对齐（命名不同，§3）；Windows 拒绝运行为有意不实现（§4） |
| `inputs.py` | 294 | 17 | 6 | `freehand-tui/src/{input,history,attachments,clipboard}.rs` | 补全/历史/占位符对齐；`_image_file`/`image_path` 在 `attachments.rs` |
| `connections.py` | 386 | 16 | 15 | `freehand-server/src/http/routes_settings.rs`、`freehand-cli/src/diagnostics.rs` | 对齐；**空 env 名保存未拒绝**（§2-G4） |
| `daemon.py` | 170 | 7 | 4 | `freehand-cli/src/web.rs` | state/ensure/call 对齐 |
| `server.py` | 1289 | 53 | 40 | `freehand-server/src/{server,control,http/*}` | 57 路由与鉴权对齐（Handler 方法以 axum 路由重写） |
| `workbench.py` | 774 | 27 | 20 | `freehand-workbench` | 37 action 对齐 |
| `terminals.py` | 108 | 6 | 4 | `freehand-workbench`（ConPTY） | 对齐（POSIX pty → ConPTY） |
| `usercommands.py` | 106 | 5 | 3 | `freehand-cli/src/skills.rs`、`headless.rs` | front matter/首行在 skills.rs |
| `modelmetadata.py` | 172 | 10 | 10 | `freehand-core/src/modelmetadata.rs` | 对齐 |
| `limits.py` | 190 | 8 | 6 | `freehand-workbench/src/limits.rs` | 对齐；Codex 窗口/`_rpc` 在 limits.rs |
| `html_preview.py` | 106 | 6 | 3 | `freehand-server/src/html_preview.rs` | 对齐（Handler 由 axum 承担） |
| `acp.py` | 459 | 23 | 17 | `freehand-cli/src/acp.rs` | 对齐；私有 MCP broker 平台不适用（§4） |
| `copilot_bridge.py` + `runtime/copilot.py` | 532 | 25 | 16 | `freehand-core/src/copilot.rs`、`freehand-providers/src/copilot.rs` | 对齐（node 桥 ⇒ Rust 原生协议） |
| `runtime/progress.py` | 52 | 3 | 2 | `freehand-agent`（progress） | 对齐 |
| `runtime/calltrace.py` | 182 | 16 | 10 | `freehand-providers/src/trace.rs`、`freehand-agent/journal.rs` | 对齐 |
| `runtime/wsclient.py` | 210 | 10 | 1 | `freehand-providers/src/ws.rs` | 帧/握手/代理对齐（命名不同，§3）；**无停摆看门狗**（§2-G2） |
| `runtime/sse.py` | 0 | 0 | — | `freehand-providers/src/sse.rs` | 上游 0.1.5 无此文件（SSE 在 providers.py 内），Rust 单列模块 |

---

## 2. 行为缺口（2026-12-11 已全部关闭）

| 缺口 | 提交 | 关闭方式 |
|---|---|---|
| G1 `failure_text` | `7622402` | 新模块 `freehand-agent/src/failure_text.rs` 逐句移植；`ModelFailure.retried_s` 由重试循环写入；error summary 改用它 |
| G2 WS 停摆看门狗 | `06fe74c` | `Request.stall`（4×idle）、`drive()` 超时 → `WsError::Stalled`（可重试，不回退） |
| G3 MCP EOF 重入队 | `7bed0ef` | `Stdio` 保留 sender 克隆，重放 `None`；二次调用 <1s 失败 |
| G4 空 env 名保存 | `cfcec7d` | `set_api_key` 空名 → 400 上游原句，不写盘 |
| G5 TUI 鼠标选区 | `649db98`、`<wraplines>` | SGR 鼠标上报、`selection.rs`（cell 选区/取词/取文/高亮）、剪贴板写入；工具输出从“截断加省略号”改为按宽度折行（`wrap_prefixed`），长 `cat`/构建日志不再丢内容 |

下面保留当初的证据与位置，方便回看为什么改。

### G1 · `Agent.failure_text` 整套缺失（已关闭）

### G1 · `Agent.failure_text` 整套缺失（最高影响）
- **上游**：`runtime/agent.py:1214-1348`。把一次失败翻译成人话：`status == 0`（断线）、`401`（区分 ChatGPT 登录 / API key / **网关未发 key**）、`403`、`404`（模型不存在）、`413`、`429`（用量上限）、`5xx`，并附“重试了 N 秒”。
- **Rust**：`grep failure_text` 无；`grep "did not accept"`、`"asked for an API key"`、`"retrying for"` 均无。只有 `agent.rs:31 usage_limit_text()` 与 `agent.rs:286 context_full` 两个零散文案。
- **影响**：401/403/404/413/5xx 的用户可见文案缺失，网关未配 key 时只看到原始 HTTP 体；0.1.5 专门加的“asked for an API key and none was sent”也无处出现。

### G2 · WebSocket 停摆看门狗缺失（已关闭）
- **上游**：`providers.py:410-493` + `_StallWatch`（:561-635）。WS 读循环每收到 reply 帧 `watch.data()`，4×idle 无 reply 则切断并抛 `StreamInterrupted("the WebSocket stalled: …")` → 按超时重试。
- **Rust**：`providers/src/transport.rs:314-365` 只覆盖 HTTP/SSE 字节流；`ws.rs:914,1067` 的读写循环没有看门狗。
- **影响**：只发 ping 的 WS 会一直挂到用户手动取消；上游会重试。

### G3 · MCP stdio 读到 EOF 后未把 `None` 重入队（已关闭）
- **上游**：`mcp.py:129-133`（`self.inbox.put(None)`），使之后每次调用立刻失败，不再等满超时。
- **Rust**：`workbench/src/mcp.rs:380` `sender.send(None)` 只发一次；`receive()` 的 `Ok(None)`（:415-435）不重新入队。
- **影响**：服务器关闭后，后续每次工具调用白等一个完整超时。

### G4 · 允许用空变量名保存 API key（已关闭）
- **上游**：`connections.py:266-271` `require(env, "Name the environment variable that holds the key for this address.")`。
- **Rust**：`server/src/http/routes_settings.rs:850,901` `spec.api_key_env.unwrap_or_default()`，空名会被写进 `auth.json`。
- **影响**：键存到 `""` 下，永远取不回；用户得不到提示。

### G5 · TUI 鼠标选区/复制未实现（已关闭）
- **上游**：`tui.py:323-410`（`_read`/`_bounds`/选区末字符/折行拼回/dedent）、`ui.py:484-542`（`Text.wrap` 打 WRAP 标记、`gutter` 打 TEXT_START、滚动回放去标记）。
- **Rust**：`freehand-tui` 无 mouse capture（`grep EnableMouseCapture` 无），选区/复制整块能力不存在。
- **影响**：终端里无法用鼠标选中并复制模型输出；只能依赖终端自身的选区（会带上 gutter 和折行）。

---

## 3. 名字不同、行为已核对等价（抽样，避免把重命名当缺口）

| 上游 | Rust | 说明 |
|---|---|---|
| `Agent.repair_tool_pairs`（agent.py:969） | `client.pair_calls`（turn.rs:770） | 同一修复动作与同一条 harness 注释 |
| `Agent._send_once/_send_request/_backoff/_retry_limit` | `turn.rs` 的重试骨架（`retry_budget` 测试） | 分层重试、预算、抖动一致 |
| `Agent.load_config/_session_lock/reset_cancel` | `agent.rs` 的 `sync`/`SessionLock`/`cancel` | 同名不同 |
| `cmd_login/logout/status/models/check/sessions/trace/skills/mcp/acp/web/doctor/gc/stats/update` | `cli/src/main.rs` 子命令 + 各自模块 | 15 命令同名同序（CLI 层） |
| `Snapshots._commit/_restore/_apply/_borrow_objects/_leave_out_large` | `snapshots.rs` 模块级 `commit/restore/apply/borrow/leave_out_large` | 类方法展开为模块函数 |
| `WebSocket.send_json/recv_json/_mask/_proxy_for` | `ws.rs`（帧编解码/代理） | 协议层一致 |
| `Stdio._read/_drain/alive` | `mcp.rs` 读取线程 + `said()` | 线程模型不同 |
| `Hub.commands/pictures/idle_for` | `routes_search.rs`、`control.rs`、`routes_extras.rs` | 路由层 |
| `PreviewHandler.do_GET` | `html_preview.rs` + axum 路由 | 服务框架不同 |
| `Terminal._read` | `freehand-workbench` ConPTY 读取 | 平台不同 |
| `usercommands._without_front_matter/_first_line` | `skills.rs` | 同语义 |
| `limits._codex_windows/_rpc` | `limits.rs` | 同语义 |
| `fn._proxy_display`（cli.py:1000） | `diagnostics.rs` 的代理遮罩 | 0.1.4 起已对齐 |

---

## 4. 架构性差异（不是缺口，但必须记录）

1. **终端渲染层**：上游 = rich + prompt_toolkit（`ui.py`/`tui.py`）；Rust = 自绘行缓冲 + 键位表。行为对齐点是块类型、工具折叠、状态行、计划、压缩提示、搜索、主题；**不追求 widget 级同构**。
2. **浏览器前端**：`crates/freehand-server/web/` 是**同源 vendored**（selfcheck 校验 25 个文件与 manifest 一致），所以页面行为与上游一致，不走 Python `ui.py`。
3. **服务框架**：`server.py` 的 `BaseHTTPRequestHandler` ⇒ axum 路由；57 条路由与鉴权语义对齐。
4. **POSIX**：`start_new_session`/`killpg`/`find_bash`/`0700 chmod`/`persistent MCP Unix socket`/ACP 私有 broker —— Windows 平台不适用，Rust 以 `CREATE_NO_WINDOW` + 进程树终止 + 无 persistent proxy 实现，已在 `docs/18`/`docs/20` 记录。
5. **Windows 原生**：上游 0.1.5 `cli.py:1193` 直接拒绝；本端口的产品目标就是原生 Windows，**有意不实现该拒绝**。
6. **Harbor**：上游 Python benchmark 适配器（Linux 容器）；本构建只产 Windows 二进制，N/A。

---

## 5. 本次未逐函数核对的部分（不当作已对齐）

| 范围 | 原因 |
|---|---|
| `ui.py` 的 rich 渲染内部（约 90 个方法：表格/数学/图片/主题细节） | 渲染层整体重写，只能按行为抽查；数学/表格/图片预览的**细节**未逐条比 |
| `tui.py` 的 Screen/Window/Application 内部（约 70 个方法） | 同上；键位与滚动已按 48 条键位表抽查 |
| `server.py` Handler 的 HTTP 细节（keep-alive、分块、range） | axum 承担，未逐头核对 |
| `snapshots.py` 的 `_pairs/_merge/_tree/_blob` | 已核对入口行为（checkpoint/restore/conflict），内部 diff 算法未逐行比 |
| `acp.py` 的会话加载/工具更新细节 | 已对齐主流程（`initialize/session/new/load/prompt/cancel`），边界事件未逐条比 |
| `copilot` 桥的窗口/idle 关闭细节 | 主协议对齐，`_idle_close` 未逐行比 |

---

## 6. 一句话

**核心运行时（agent / providers / session / snapshots / control / server / cli / mcp / workbench）行为对齐；
原先 5 处缺口已于 2026-12-11 全部关闭，工具输出改为折行：`failure_text` 整套、WS 停摆看门狗、MCP EOF 重入队、空 env 名保存、TUI 鼠标选区复制。
其余差异要么是重命名（§3，已核对等价），要么是渲染层/平台/框架的架构差异（§4），
UI 渲染内部约 150 个函数属未逐条核对范围（§5），不冒充已对齐。**
