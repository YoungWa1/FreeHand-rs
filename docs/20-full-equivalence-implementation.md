# 20 · 全量等价实现程序（FreeHand 0.1.4 → freehand-rs）

> 目标：把 `docs/18-implementation-differences.md`、`docs/archive/19-vs-upstream-0.1.1.md`、`docs/audit/G-upstream-0.1.4.md`
> 里登记的所有**行为差异**逐项消除，直到“全量等价”。每一项都是独立的 PR 级改动，必须带测试并复跑 parity。
> 结论先写：**共 8 项差距 + 3 项平台 N/A + 1 项外部阻塞（签名私钥）**。下面按“影响 × 风险”给出执行顺序。

当前基线（2026-12-22，0.1.6.3）：`cargo test --workspace --exclude freehand-desktop --no-fail-fast -j 4` **130 个测试目标 / 1,963 passed / 0 failed / 0 ignored**（`freehand-desktop --bins` 另 17 passed；`desktop-core --lib` 15 已含在 130 个目标内）；parity 0.1.6 **124/124（0 fail / 0 drift）**；acceptance 119 条 **76 auto / 0 auto-fail / 43 manual / 0 unknown**。任何一项改完都要保持这组数字不退化。
（历史基线（2026-12-11，0.1.5 重构后）：1626 passed / 5 ignored；parity 124/124；70 auto / 46 manual / 3 unknown。本文其余内容记录 0.1.4→0.1.5 等价期程序；0.1.6 状态见 `docs/16` §7.38、`docs/18` L-93/L-97。）

---

## 0. 执行顺序（推荐）

| 序 | 项 | 影响 | 风险 | 预估 | 状态 |
|---|---|---|---|---|---|
| 1 | D5 TUI 输入历史落盘 | 中 | 低 | 0.5 天 | **已完成（2026-12-10）** |
| 2 | D2 calltrace 运行期写入 | 中 | 中 | 1 天 | **已完成（HTTP 路径，2026-12-10）** |
| 3 | D1 WebSocket 中途 steer 接线 | 高 | 高 | 2–3 天 | **已完成（Responses 生产接线，2026-12-10）** |
| 4 | D7 桌面菜单/恢复流程补齐 | 中 | 中 | 1–2 天 | **已完成（2026-12-10）** |
| 5 | D3 真·增量流式 | 高 | 高 | 3–5 天 | **已完成（Responses / Chat / Anthropic 均逐帧，2026-12-10）** |
| 6 | D4 TUI 着色层 | 中 | 高 | 3–4 天 | **已完成（2026-12-10：语义着色 + 代码行语法着色）** |
| 7 | D8 Harbor adapter | 低 | 中 | 2–3 天 | **N/A（见 §3：Harbor 跑 Linux 容器，本构建只产 Windows 二进制）** |
| 8 | D6 桌面自动更新（无签名） | 高 | 中 | 1 天 | **已完成（2026-12-10，无签名）** |
| — | N1–N3 平台 N/A | — | — | — | 不实现（见 §3） |

---

## 1. 逐项实现规格

### D5 · TUI 输入历史落盘（`inputs.ProjectHistory`）

**现状**：`crates/freehand-tui/src/app.rs:168` 的 `history: Vec<String>` 只在内存；`paths.rs` 无 `history` 项。
**上游**：`inputs.py:129-166` `ProjectHistory(FileHistory)`，文件 `auth.home()/history`，跨项目共享；
`store_string` 写 `\n# {now} · {cwd}\n` + 每行 `+{line}\n`；`load_history_strings` 按 `# … · cwd` 分组，
本目录的在前、其余在后，均“新的在前”。

**改法**：
1. `freehand-session/src/paths.rs` 加 `pub fn history_file() -> PathBuf { home().join("history") }`。
2. 新模块 `freehand-tui/src/history.rs`：`load(path, cwd) -> Vec<String>`、`store(path, cwd, &str)`，逐字节复刻格式。
3. `Session` trait 加 `fn cwd(&self) -> Option<PathBuf> { None }`（live session 返回其 `cwd`）。
4. `App::with_parts` 之后用一个 `App::load_history()`（或构造时若 `session.cwd()` 有值则加载）填充 `history`；
   `submit()` 在 `history.push` 后用 `store()` 追加一行。**只在 `Mode::FullScreen` 且 cwd 存在时落盘**，pipe/测试不写盘。
5. 测试：`freehand-tui/tests/history.rs` —— 两个 cwd 交替写，读回顺序正确；空行、多行 entry、UTF-8 不变形；
   与 Python 产物互读（拿一段 Python 写出的 `history` 夹具逐字节比对）。

**验收**：`cargo test -p freehand-tui`；手工：在 A、B 两目录各发一条，重启后在 A 按 ↑ 先看到 A 的最新。

---

### D2 · calltrace 运行期写入（**已完成，HTTP 路径**）

**实现**：`SendConfig` 增加 `turn`/`trace`；`send_with_observer` 每次尝试前 `Trace::request`（key 按 provider 取
`input`/`messages`），成功写 `response(n,true,{output,usage,status})`，非 2xx 写 `response(n,false,{status})`；
`SendClient` 从 `$FREEHAND_HOME/trace/<session_id>` 建 Trace，`ModelClient::set_turn` 由 turn 循环每轮写入。
测试：`a_traced_send_writes_requests_and_responses`（`Reader::verify()` 通过）、
`a_socket_reply_is_written_to_the_call_trace`（WS 路径同样重建成功）。
**2026-12-11 补全**：WebSocket 成功/失败也会写 request/response；`trace.note` 接上 reasoning summary 与 refusal；
`trace.edit` 接上 `adopt_edits` 与 compaction。**已知简化**：Anthropic 的 `cache_points` 尚未传入（需要
`agent.request_ends` 状态）。

---

### D1 · WebSocket 中途 steer 接线（最大行为缺口）

**进度（2026-12-10）**：provider 侧已补齐——`ws::SteerQueue`、`call_over_socket(..., steer_source)`，`drive` 每帧从
`steer_source` 拉取文本并 `SteerState::steer`，早到/晚到都发 `response.steer`，失败回滚；新增真实 socket 测试
`a_message_typed_mid_stream_becomes_a_steer_frame`（服务端收到 steer 帧、`out.steered` 回填）。
**仍缺**：无。**2026-12-11 收口**：`send_with_steer` 接收 turn 的 `CancellationToken`（此前误用新令牌，Stop 不能中断
WS）；`Control::send` 的忙碌 `steer` 分支通过 `Agent::steer_handle()` 调用运行中客户端的 `steer`，socket 未接走的
文本由 worker 在轮末 `take_pending` 起下一轮。测试 `a_steer_message_while_busy_is_queued_for_the_next_turn` 同时断言
客户端收到 steer 与下一轮启动。`auto` 端点判定按 `api.openai.com` + GPT-6+ 复刻。失败回退沿用现有 HTTPS，不会重复发送。
**上游**：`providers.py:350-480` `send_ws`：`provider.steerable` 三门 → WS 连接 → 流内 `response.created` 后
把早到的 steer 用 `response.steer` 发出 → 回执里的 `steered` 文本回填 `agent.steered()`。

**改法**：
1. `freehand-providers` 暴露 `send_ws(...)` 入口（把现有 `ws.rs` 状态机包一层，签名对齐 `post_stream`）。
2. `turn.rs` 发送处按 `provider.steerable() && ws_setting != off` 选择 `send_ws`，否则 HTTP；WS 失败 `fallback_http`。
3. `Agent` 的 inbox 在 WS 进行中被 drain：`queue_message` 在 steerable 连接存活时直接 `send_steer`，
   否则仍排队；回执 `steered` → `agent.steered(texts)`（已实现）。
4. 测试：假 WS 服务器（`ws.rs` 已有测试夹具）——早到 steer、晚到 steer、`previous_response_id` 缺失回退、
   连接中断回退 HTTP；断言 UI 事件顺序与 HTTP 路径一致。
5. 风险：与 `control.rs` 的 SSE 观察层、取消路径交叉；必须先补“WS 中被 cancel”用例。

**验收**：`cargo test -p freehand-providers -p freehand-agent`；parity 的 provider 段复跑；手工：流式回复中途输入不丢。

---

### D7 · 桌面菜单 / 恢复流程补齐

**现状**：`desktop/src-tauri/src/menu.rs` 只有 File(New/Settings/Quit)、Edit、View、Help(About)；
服务起不来用 watchdog 自动重启，无原版的“恢复弹窗”。
**上游**：`desktop/main.js` 有五组菜单（含 Open Folder / Go Anywhere / Find / Window / Check for Updates）
与 `showRecovery` 弹窗（选择重试/打开日志/退出）。

**实现（2026-12-10）**：`menu.rs` 新增 Edit→Find…/Find Next/Find Previous/Go to Anything（发 `findtext`/`findnext`/
`findprev`/`find`，页面 `onCommand` 已支持）、Window 子菜单（最小化/全屏/关闭，直接调用窗口 API）、Help→Check for
Updates（调用 `check_updates_for_menu` 并用原生对话框显示）。`cargo check -p freehand-desktop` 通过。
**仍缺**：无。重启失败时 watchdog 不再循环静默重启，而是弹原生对话框（Retry 重新拉起并重新布防 watchdog /
Quit 退出），对话框正文给出 `shell.log` 路径。

---

**实现（2026-12-10）**：`HttpOnce::post_streaming` + `ReqwestHttp` 用 `bytes_stream` 按 SSE 帧增量解析并回调；
`send_with_observer` 对 **Responses** 流式走该路径，`reply` 不再重复发事件。测试 `tests/streaming.rs`：服务端写出第一帧后
**等待 observer 确认才写第二帧**，全量读取会死锁，因此该测试证明是增量。
**2026-12-11 更新**：Chat 与 Anthropic 也已改为逐帧 normalizer（`ChatStreamState` / `AnthropicRelayState`），三条流式路径都不再整段读取后再发事件。

---

**实现（2026-12-10）**：`theme::paint`（24-bit SGR + reset）与 `App::set_color`；`live.rs` 在 TTY 模式用
`theme::detect` 选调色板绘制。用户输入行 accent、`●`/`[harness]`/分隔线 dim、其余 text；color-off（测试/pipe）
保持纯文本，golden 不变。测试：`paint_is_truecolor_with_a_reset_and_unknown_roles_pass_through`。
**仍缺**：无。围栏内按 `str`/`num`/`dim` 着色（字符串、数字、行尾注释），diff 行用 `add`/`del`，
围栏标记用 `rule`；这是 tokenizer 级而非 Pygments 级语法分析，已在此注明。

---

### D8 · Harbor adapter

**现状**：`harbor` 只在 `freehand-core/src/pricing.rs`（扁平定价），无 adapter。
**改法**：移植 `integrations/harbor.py`：容器内跑、上传、轮询、下载；入口挂在 `freehand check`/bench 路径。
**说明**：可选集成，不影响主 harness；`docs/19` 已登记为“可选/暂不实现”。**若目标只是“harness 等价”，可缓做。**

---

### D6 · 桌面自动更新（**已实现，无签名**）

**现状**：`main.rs` 的 `check_updates` 已接 `FREEHAND_UPDATE_FEED`（本地路径或 http(s) URL）/`$FREEHAND_HOME/update-feed.json`，
按点分版本比较；`install_update` 用 `curl` 下载 NSIS 到临时目录、启动并退出，页面桥新增 `installUpdate`。
**取舍**：不引入 `tauri-plugin-updater`、不校验签名——满足“不需要私钥”，代价是不能防篡改（内部分发可接受）。
**测试**：`version_newer` 的数值比较；`cargo check -p freehand-desktop`。真实更新需一个 feed 文件，属手工验收。

---

## 2. 每项的通用完成定义（DoD）

- 改动**不触碰**模型可见字符串（`prompt.md`、`tool_specs`、状态行、harness 备注、首条消息 context block）。
- `cargo test --workspace` 不退化；新增测试覆盖“改了什么”而非“跑过”。
- parity（`tools/parity.py` 或 `parity/`）复跑，`baseline_drift == 0`；若某项必然改变输出，先更新基线并在 `docs/18` 记录。
- `python tools/selfcheck.py --strict`、`python tools/acceptance.py --strict` 通过。
- 在 `docs/18-implementation-differences.md` 把对应 L-xx 标为“已消除”，并在 `docs/07` 台账加一条。

---

## 3. 不是“差距”的项（Windows 平台 N/A，不实现）

| 项 | 原因 |
|---|---|
| MCP 持久 stdio/socket、`alive` | 依赖 `fcntl`/`AF_UNIX`；上游在 Windows 本身就起不来 |
| ACP 私有 MCP broker（`acp_mcp.py`） | 同上；0.1.4 也只在 POSIX 用 |
| `FREEHAND_LOCK` 运行期开关 | 已裁决：Windows 无条件加锁 |
| D8 Harbor adapter（`integrations/harbor.py`） | Harbor 在 **Linux 容器**里执行 agent；本构建只产出 Windows 二进制，没有可上传的 Linux `freehand`。上游适配器本质是 Python 类（`BaseAgent`），它跑的是仓库自带的 Python runtime，所以天然可移植；Rust 侧等价物需要先有 Linux 产物（交叉编译或 CI），本机没有该工具链。集成点已存在：`freehand -p` 的 headless 模式与 `.state/meta.json` 的计数字段（`freehand-agent/src/journal.rs`），Linux 产物一旦有，适配器只需上传二进制 + 调 `-p`。 |

这些在 `docs/18` 标 L-22/L-24 与 `docs/19` §4 已有结论，**不应计入“全量等价”的未完成项**。

---

## 4. 本轮已关闭（2026-12-10）

| 项 | 落点 | 验证 |
|---|---|---|
| D5 TUI 历史落盘 | `freehand-tui/src/history.rs`、`paths::history_file()` | 单测 3 条；`cargo test -p freehand-tui` 82 passed |
| D6 桌面自动更新（无签名） | `desktop/src-tauri/src/main.rs` `check_updates`/`install_update` | `cargo check -p freehand-desktop`；`PRODUCT_VERSION` 比较 |
| doctor 代理凭据遮罩 | `freehand-cli/src/diagnostics.rs` `proxy_display` | 单测通过 |
| Google 服务账号 JWT | `freehand-providers/src/google.rs` `service_account_jwt`（ring RS256） | `cargo test -p freehand-providers --lib google` 14 passed（含真实签名） |

## 5. 新确认的剩余项（不在 D1–D8 内）

| 项 | 现状（file:line） | 说明 |
|---|---|---|
| 模型发现 502 占位 | `server/http/routes_settings.rs` | **已完成**：gateway / Anthropic / ChatGPT plan 都真发请求（plan 走账号 token，含刷新与 `models[].visibility` 过滤）。 |
| 桌面恢复弹窗 | `desktop/src-tauri/src/main.rs` | **已完成**：重启失败 → Retry/Quit 原生对话框（D7）。 |
| 生产 steer / 网页图片 / refusal | `control.rs`、`agent.rs`、`turn.rs` | **已完成（2026-12-11）**：见台账 204；新增四个回归测试。 |
| trace 目录与 parity 噪声 | `send_client.rs`、`tools/parity/normalize.py` | **已完成（2026-12-11）**：trace 按 `calltrace.trace_dir(root)`；parity 124/124、0 drift。 |

---

## 6. 一句话

**“全量等价”= 完成 D1–D4、D7；D5/D6 已关闭；D8 与 N1–N3 是平台差异（Linux 容器 / POSIX 调用）。**
在 D1/D3/D4 三项中，任何一项都可能引入新的边界行为，所以必须一项一提交、每项复跑 parity；
不要一次性把三项揉进一个 PR，否则出问题无法二分。
