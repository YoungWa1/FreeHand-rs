# I · 0.1.5 上游细节复核（只读审计，2026-12-11）

> 对象：`E:\Agent\FreeHand\FreeHand-0.1.5\src\freehand`（v0.1.5，46 文件 / 22,141 行）
> 对照：`E:\Agent\freehand-rs` 当前工作树（0.1.5 重构后）
> 纪律：本次只读，不改代码、不改基线、不重出安装包。
> 结论先说：**大项已对齐。2026-12-11 第二轮已修 P1-1、P1-2、P2-1、P2-4；剩余 P2-2（TUI 复制）、P2-3（MCP 纯校验）未开工。**

## 0. 复核方法

1. 对 0.1.5 相对 0.1.4 的 14 个修改文件做 `diff --strip-trailing-cr`，剔除仅换行差异；
2. 每个新增符号在 Rust 中 `grep` 对应实现；
3. 对无法直接 grep 的行为（取消回调、跨进程锁、TUI 复制、MCP socket）读调用链；
4. 对照 `docs/13` §7 的“采纳/保留/暂缓”清单，确认没有把“有意保留”误报为缺口。

---

## 1. 已确认对齐（不再列为缺口）

| 0.1.5 行为 | Rust 落点 | 证据 |
|---|---|---|
| `providers.key_env(cfg, provider)` | `freehand-providers/src/send.rs::key_env`；session `presets::key_env`；`new_config` 第 15 步 | 全量测试中的 key 优先级/自定义地址用例 |
| SSE keep-alive 停滞检测（`StreamStalled`/`KEEPALIVE_GRACE`） | `freehand-providers/src/transport.rs::StallStream`、`stall_timeout` | `streaming` 测试；`StallStream` 只把非 ping/keepalive 的 `data:` 计为回复数据 |
| `Chat.normalize_parts` 的 `input_text`/`output_text` → `text` | `freehand-providers/src/chat.rs::normalize_parts` | `chat_provider` 测试 |
| compaction 关闭时窗口边缘 `fallback` | `freehand-agent/src/compaction.rs::plan_for`；`turn.rs::compact_context` | `reason="fallback"`、阈值忽略、`fallback` 事件字段 |
| 422 transcript-edit 允许 `input[0]` 无 `.content` | `freehand-agent/src/turn.rs::content_path_regex` | 422 tier 测试 |
| 快照超时：连续两次才永久关闭，临时失败下次恢复 | `freehand-workbench/src/snapshots.rs::consecutive_timeouts` | `snapshots` 测试 |
| TUI 控制序列清洗 | `freehand-tui/src/log.rs::clean_line` | 终端控制序列测试 |
| 跨进程会话锁 | `freehand-core/src/lock.rs`（`LockFileEx`），session 重导出 | `selfcheck`/`acceptance` A-M9-04 |
| OpenCode 发现请求路由头 | `freehand-server/src/http/routes_settings.rs::opencode_session_id` | 新会话 `/models` 头部修复 |

---

## 2. 仍未到位

### P1-1 · 自定义地址仍可能回落到 provider 自身的 key 变量（已修，2026-12-11）

**上游 0.1.5**：`providers.key_env(cfg, prov)` 规定，config 没命名变量时，只有 `api_base` 等于 provider 自身地址才用
`OPENAI_API_KEY`/`ANTHROPIC_API_KEY`；自定义地址必须显式 `api_key_env`。

**Rust 现状**（仍有旧口径）：

- `crates/freehand-server/src/http/routes_settings.rs::config_for_connection()`：
  `provider(name)` 得到 `default_env` 后直接 `config["api_key_env"] = default_env`，再叠加 profile。
- 同文件 `credential()`：`gateway.api_key_env`/`config.api_key_env` 都没有时 `.unwrap_or(default_env)`。
- 同文件 `identity()`/`label()`：env 缺失时 `.unwrap_or(default_env)`。
- `crates/freehand-cli/src/auth.rs::resolve_api_key()`：`api_key_env` 为 `None` 时回落到 `provider.api_key_env()`。
- `crates/freehand-cli/src/diagnostics.rs` 的若干 `env_name` 计算同样回落到 provider 变量。

**影响**：网页/CLI 在自定义网关连接里可能把 `OPENAI_API_KEY` 当作该网关的 key 发送；或凭据面板显示
“OPENAI_API_KEY saved”，但请求实际不该带这个变量。0.1.5 的安全修正没有完全贯穿到所有派生入口。

**2026-12-11 修复**：server 的 `config_for_connection`/`credential`/`identity`/`label`/`account_text` 与
CLI `resolve_api_key`/`diagnostics` 均改走 `key_env`；新增 `a_custom_address_without_a_named_key_variable_does_not_fall_back_to_openai`。

---

### P1-2 · Web/TUI 取消没有在会话锁内做 `interrupted()` 清理（已修，2026-12-11）

**上游 0.1.5**：`Agent.submit(..., on_cancel=stopped)` 在**仍持有 session lock** 时执行清理：把已显示的部分回复写回、
关闭未完成的 tool call、写 `interrupt` journal、清 cancel、保存 transcript/meta；`control.py` 与 `ui.py` 都把
`stopped()` 作为回调传入，避免锁释放后另一个进程开始新 turn 时被旧 transcript 覆盖。

**Rust 现状**：

- `Agent::submit*` 没有 `on_cancel` 参数；`Agent::interrupted()` 存在，但由调用方在 turn 返回后调用。
- TUI `live.rs` 在 stop 后调用 `agent.interrupted()`（在锁外）。
- Web `control.rs` 的 `work()` 在 `RunOutcome::Cancelled` 时只发 `interrupted` receipt 并 `break`，
  **没有调用 `agent.interrupted()`**，因此未完成的 tool call 可能留在 transcript 里；也没有锁内保存。

**影响**：网页端停止一次工具调用后，下一次请求可能收到 “unpaired tool call” 400；多窗口下旧 transcript 可能覆盖新 turn。

**2026-12-11 修复**：Web `work()` 在 `RunOutcome::Cancelled` 时、`_session_lock` 仍持有时调用
`agent.interrupted()`；TUI 原本已在锁作用域内调用。未引入额外回调类型，语义等价。

---

### P2-1 · `SessionBusy` 没有类型化，忙时 `!command` 共享返回 500（已修，2026-12-11）

**上游 0.1.5**：`add_user_context` 抛 `SessionBusy`；`control.py:838-845` 捕获后把 `share=False, elsewhere=True`，
页面提示“另一个窗口在跑”，命令结果仍显示，只是不共享。

**Rust 现状**：`Agent::add_user_context` 返回 `io::ErrorKind::WouldBlock`；`Controller::share_with_model` 把它包成
**500** 的通用错误壳（`routes_settings` 文案），没有“未共享”的 409/页面提示。

**影响**：另一个窗口正在跑同一会话时，用户在终端跑 `!command` 选择共享，会看到 500，而不是“未共享”的提示。

**2026-12-11 修复**：`Controller::share_with_model` 返回 `Ok(false)` 表示未共享；`routes_terminal` 把
`shared=false` 写进 `shell` 事件，不再 500。

---

### P2-2 · TUI 复制没有 0.1.5 的“逻辑行重组”

**上游 0.1.5**：`tui.py` 的 `WRAP_SPACE`/`WRAP_JOIN`/`TEXT_START` 让鼠标选择复制跨行文本时：
去掉 gutter、按原逻辑行拼接（词内换行不加空格，词间断行加空格）。

**Rust 现状**：自绘 ANSI `freehand-tui/src/log.rs` 在 `fold()` 时只保留视觉行，没有记录“这一段属于哪条逻辑行、
连接符是什么”；`/copy` 复制模型回复文本，不覆盖鼠标选择整屏。

**影响**：目前没有等价的“选中多行复制”功能；若后续加鼠标选择，按视觉行复制会把一个单词拆成两行。

**建议**：在 `fold` 的返回值旁增加逻辑行分组/连接符元数据（不引入不可见控制字符），复制时重组；不改
`export_text()` golden。属于 TUI 功能补齐，不是主链路。

---

### P2-3 · MCP 的 timeout / socket 回复校验没有移植

**上游 0.1.5**：`_sock_call` 要求 timeout 是正有限数；socket 回复必须是 JSON 对象；非法回复/超时/连接失败都有固定
`McpError` 文案；daemon 从请求里读取 `timeout` 并夹取。

**Rust 现状**：MCP 的持久化 socket 在 Windows 原生是平台 N/A（`docs/18` L-17），但现有 stdio/假 server 路径也没有
这三类固定校验；`mcp.rs` 的 timeout 只作为参数传递。

**影响**：Windows 主链路不受影响；若未来接 TCP/命名管道或复用 `_sock_call` 语义，错误文案会与上游不同。

**建议**：只补纯函数校验与单元测试，不实现 AF_UNIX 守护进程；在 `docs/18` 保持平台 N/A 结论。

---

### P2-4 · 自定义地址的“无 key”文案仍是旧句（已修，2026-12-11）

**上游 0.1.5**：`ui.NAME_A_KEY = "--api-key-env names one"`；`plan_text()` 对“自定义地址 + 没有 env”显示
`no API key via <host>: --api-key-env names one`；`control.account()` 也不会再说“set OPENAI_API_KEY”。

**Rust 现状**：`freehand-server/src/control.rs::account_text()` 的 env 默认仍是 `OPENAI_API_KEY`，末尾固定
`Not signed in: sign in under Settings, or set OPENAI_API_KEY`；CLI `diagnostics` 有类似回落。

**影响**：用户按提示去设 `OPENAI_API_KEY`，但请求不会把它发到自定义地址，仍然 401。属于“提示误导”。

**2026-12-11 修复**：`account_text` 使用 `key_env`；自定义地址无 key 时输出
`No API key via <host>: --api-key-env names one`，Anthropic 分支同理。

---

## 3. 有意保留 / 平台 N/A（不是缺口）

| 项 | 原因 |
|---|---|
| `runtime/wincompat.py` 删除、`cli.py` win32 拒绝 | 0.1.5 上游行为；本项目明确要求 Windows 原生，保留 `find_bash`/`kill_tree`/无守卫 |
| `opencode-go` 预设删除、`x-opencode-session` 删除 | 0.1.5 上游行为；用户要求 OpenCode 路由，保留预设与头 |
| `runtime/auth.py` 的 `os.getuid()` 去掉 guard | 上游 0.1.5 在 Windows 会 AttributeError；本项目保留 `hasattr` guard |
| MCP persistent/AF_UNIX | Windows 原生无 AF_UNIX 语义 |
| Harbor adapter | 需 Linux 容器产物 |
| TUI rich `Text.wrap` 钩子 | Rust TUI 自绘，机制不同；见 P2-2 |
| `ui.py` 的 Electron/rich 专属 `ScreenLog` 标记 | Rust TUI 无 rich `ScreenLog`；见 P2-2 |

---

## 4. 建议的下一轮顺序（不在本次执行）

1. **P1-1 + P2-4 一起**：统一 `key_env` 派生入口 + 文案；风险中，测试可穷举。
2. **P1-2**：`on_cancel`/锁内 `interrupted()`；风险高（并发/锁序），先写竞争测试。
3. **P2-1**：`SessionBusy` 错误语义；随 P1-2 的锁测试一起。
4. **P2-2**：TUI 复制；独立、可回滚。
5. **P2-3**：MCP 纯校验；平台 N/A 边界内。

## 5. 一句话

**“追平 0.1.5”在模型可见主链路上成立；剩下的问题集中在“自定义地址的 key 变量派生”和“取消时的锁内清理”两个交叉点，
其余是 TUI/MCP/文案细节。**
