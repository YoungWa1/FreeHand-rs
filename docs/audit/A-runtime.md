# A · runtime 域逐文件审查（2026-12-09）

> **0.1.4 复核更正（2026-12-10）**：`providers.py` 增第 4 类 `Copilot` 与 Google Vertex；`agent.credentials` 增 copilot/google 分支；`Anthropic.params` 增 `joined_results`/`materialize_images`；编辑拒绝扩到 422 与 200 流内校验。

范围：上游 `runtime/agent.py`、`runtime/providers.py`、`runtime/compaction.py`、`runtime/progress.py`、
`runtime/shellenv.py`、`runtime/wincompat.py`、`prompt.md`；Rust `crates/freehand-agent`、
`crates/freehand-providers`、`crates/freehand-core`。

方法：以上游文件为单位逐函数对照 Rust 符号与生产调用点；每个结论给出可复现的 grep / 读码证据。
“已修”指 2026-12-05 需求覆盖审计列出的缺口在当前代码上已经接线。

## 文件级结论

| 上游文件 | Rust 对应 | 结论 |
|---|---|---|
| `prompt.md` | `freehand-core/src/prompt.md` | **逐字节一致**（1152 字节；`diff` 无输出）。 |
| `runtime/agent.py` | `freehand-agent/src/{agent,turn,bash,transcript,journal,statusline,send_client,compaction,progress}.rs` | 主体完整：turn 循环、tool_bash、status line、journal、calltrace、compaction、progress 均已接线。**缺口见 A-P1-1/A-P2-1**。 |
| `runtime/providers.py` | `freehand-providers/src/{provider,send,responses,chat,anthropic,copilot,convert,sse,retry}.rs` | 四类 provider 与格式转换完整。**WebSocket 生产未接线：A-P1-1**。 |
| `runtime/compaction.py` | `freehand-agent/src/compaction.rs` | 已接线：`turn.rs:697` 溢出判断、`turn.rs:1133-1350` 阈值/强制压缩、`turn.rs:1236-1300` 记账与归档。2026-12-05 审计的“模块在、主循环不接”已修。 |
| `runtime/progress.py` | `freehand-agent/src/progress.rs` | 已接线：`turn.rs:641` 构造 `Reminder`、`turn.rs` 每轮 `note()` 追加；`agent.rs:1123` 追加 `PROMPT`。2026-12-05 的“整块缺失”已修。 |
| `runtime/shellenv.py` | `freehand-agent/src/bash.rs`（`filter_env` 等价逻辑） | 一致；`BashOptions::env_policy` 沿用上游三档策略。 |
| `runtime/wincompat.py` | `freehand-agent/src/bash.rs`、`freehand-core/src/win.rs` | 一致且更强：进程组 + 作业对象终止、`CREATE_NO_WINDOW`。 |
| `runtime/auth.py` | `freehand-cli/src/auth.rs`、`oauth.rs`、`freehand-session/src/models.rs` | ChatGPT PKCE 登录、刷新、`auth.json`、模型目录均已实现（2026-12-05 的“整条未实现”已修）。 |
| `runtime/wsclient.py` | `freehand-providers/src/ws.rs` | 协议与真实 socket（`WsConn`，`tokio-tungstenite`）都写了，但**生产路径不构造**：A-P1-1。 |
| `runtime/copilot.py` | `freehand-core/src/copilot.rs`、`freehand-cli/src/copilot.rs` | 一致（login/logout/status/bridge）。 |

## P1 缺陷

### A-P1-1 WebSocket 传输与 mid-turn steering 在生产路径完全未接线

- **上游**：`providers.py:350-480`。`Provider.steerable` 决定是否走 WebSocket；`Agent.queue_message`
  （`agent.py:823-840`）在有 `_steer` 时把文本直接送进正在跑的 response：

  ```python
  def queue_message(self, text, images=None):
      with self._inbox_lock:
          self._inbox.append((text, list(images or [])))
          steer = self._steer if not any(parts for _, parts in self._inbox) else None
      if steer is not None:
          steer(text)
  ```

- **Rust**：`ws.rs:199-206` 定义了 `WsTransport`；`ws.rs:421-433` 有真实 `WsConn::connect`（tokio-tungstenite）；
  `ws.rs:570-700` 有 `SteerState`。但生产代码从不构造它们：

  ```rust
  // agent.rs:580
  /// mid-turn steering. This port has no such socket, so every message waits in the inbox and the turn loop drains
  /// it at `agent.py:1680-1683` — the message is never lost, it is delivered with the next request.
  ```

  `grep -rn 'WsConn' crates --include='*.rs'` 的命中除 `ws.rs` 外只有 `tests/ws_socket.rs`；
  `send_client.rs` 只实现 HTTP 调用。

- **差异**：`TransportState::choose` 判定应走 WebSocket 时，生产代码没有可用的 `WsTransport`，也没有把
  `take_pending` 之外的第二条通道接到 `Agent`。`control.rs` 的 `send(mode="steer")` 在忙碌时与 `queue`
  走同一分支（`control.rs:960-1000`），只是把 `mode` 记进 `waiting`。

- **用户影响**：① 用户在一轮回复进行中再发消息（默认 `steer`），消息不会像上游那样“插进当前回复”，
  而要等这一轮结束；② 上游对 OpenAI 的 GPT-6 家族默认用 Responses WebSocket，Rust 版退回 HTTPS，
  首字节延迟与断线行为不同（功能可用，但不是等价行为）。

- **证据**：读码 + `grep -rn 'impl WsTransport' crates`（仅 `tests/ws_fallback.rs:49`、`tests/replay.rs:887`）；
  `grep -rn 'WsConn' crates`（仅 `tests/ws_socket.rs`）。

- **建议**：在 `freehand-agent/src/send_client.rs` 里按 `TransportState::choose` 构造 `WsConn` 并实现
  `WsTransport`/`HttpTransport` 两个端口；把 `SteerState` 的发送端挂到 `Agent.inbox` 的 `queue_message`，
  收到 `_steered` 后调用 `Agent::steered`。加一个端到端测试：忙碌中 `POST message{mode:"steer"}` 的文本
  出现在当前请求的下一帧。属 `docs/18` 的“传输层实现差异”，不是语言约束。

- **状态**：`未实现（已写好未接线）`。

## P2 缺陷

### A-P2-1 `freehand check` 的 ChatGPT encrypted-reasoning 往返未移植

- **上游**：`cli.py:56-81` `reasoning_round_trip`：两次手写 `/responses` SSE 调用，第二次把第一次的
  encrypted reasoning 原样送回。
- **Rust**：`diagnostics.rs:738-740,1069-1074` 明写不移植，输出
  `✗ encrypted reasoning round trip: not implemented in this build`。
- **用户影响**：ChatGPT 订阅用户跑 `freehand check` 永远看到一条 ✗，无法用该命令判断推理闭环是否正常。
- **证据**：上述行号读码。
- **建议**：复用 `freehand-providers::responses` 的请求构造，按上游两段式实现；失败时仍按上游文案。
- **状态**：`未实现`；`docs/18` 应登记为“诊断命令差异”。

### A-P2-2 上游 `SessionBusy` / `refused_here` / `network_error` 无同名符号，但语义已在别处

- **上游**：`agent.py` 的 `SessionBusy`（同会话第二写入者）、`refused_here`（按状态码分类是否本层拒绝）、
  `network_error`（连接层错误判定）。
- **Rust**：`freehand-session/src/lock.rs` 的会话锁、`freehand-providers/src/retry.rs` 的
  `connection_failure`/`network_error` 等价函数、`turn.rs:944-960` 的 layer 判定。
- **差异**：不是缺失，是命名与分层不同；行为需由 `tests/session_store.rs` 与 `retry` 测试钉住。
- **用户影响**：无直接可见差异。
- **证据**：符号级 grep；`freehand-session/src/lock.rs` 与 `retry.rs` 读码。
- **建议**：不新增符号；在 `docs/18` 记一条“上游异常类在 Rust 用错误枚举表达”。
- **状态**：`仅命名差异`。

## 复核结论

- 12-05 审计点名的 runtime 三项（compaction、progress、inbox 只进不出）中，前两项已修；第三项
  （steer）仍是 A-P1-1 的一部分。
- 本域没有发现“模型可见输入被改写”的新问题：`prompt.md` 逐字节一致，tool spec 与状态行由
  `statusline.rs`/`tools.rs` 的字节断言覆盖。

## 修复状态（2026-12-09 收尾）

- **A-P1-1（WebSocket/steer）**：未修。`WsConn` 与 `SteerState` 已实现且测试覆盖，但把它接进 `send_client` 需要改
  parity 覆盖的核心传输层，并复跑 124 条 parity；本轮不动。
- **A-P2-1（encrypted reasoning 诊断）**：未修。
- **A-P2-2（命名差异）**：不需修。
- 回归：`cargo test -p freehand-agent` 全绿（202 条）。
