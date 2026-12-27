# 23 · 状态机对照表（上游 0.1.6 ↔ Rust）

> 目的：把"等价"从**文件级覆盖**推进到**控制流级对照**。`docs/audit/Q` 的 A/B 矩阵能说明"有落点"，
> 但看不见 `continue`/`return`/等待点这类分支差异；本表逐条列出来。
>
> 基准：`vendor/freehand-0.2.0`（仓库内，`UPSTREAM.lock` 校验；2026-12-27 由 0.1.6 升级，差异见 `docs/audit/upstream-update-0.2.0.md`、`docs/18` L-124）。历史行号是 0.1.5 的；
> 漂移时以符号名为准，先跑 `python tools/reanchor.py` 再更新本表。
>
> 两天重构的总背景（批次、原则、教训）见 [`24-refactoring-rationale.md`](24-refactoring-rationale.md)；
> 本表在 2026-12-14/15 由 67 分支扩到 81 分支（新增 §9 锁顺序、§10 终端 PTY）。

## 0. 用法与图例

| 标记 | 含义 |
|---|---|
| **=** | 分支存在且语义一致；右侧给出证据 |
| **~** | 形态不同但可观测行为一致；已登记 `docs/18` |
| **-** | 上游有、Rust 没有；必须写原因（平台 N/A / 产品决定 / 未实现） |
| **?** | 存在但未逐条复核；是下一次审查的入口 |

维护规则：**改 `turn.rs`/`agent.rs`/`bash.rs`/`sse.rs` 的任何分支，必须同时改本表**；
上游升级时，先按本表逐行对照，再改代码（`docs/16` §6.3）。

---

## 1. `Agent.run_turn` 主循环（`agent.py:1705-1881` ↔ `turn.rs::run_turn`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 1.1 | `max_turns`：`m["turn"] - start_turn >= max` → `stopped_max_turns`（1717） | `meta_u64(turn).saturating_sub(start_turn) >= max_turns` → `TurnsExhausted`（turn.rs:702） | = | `turn_loop` 的预算用例；`-c` 续跑有独立预算（#37） |
| 1.2 | `max_cost_usd`：累计成本 ≥ 阈值 → `stopped_max_cost`（1719） | `max_cost_hit` → `MaxCost`（705） | = | `max_cost` 用例 |
| 1.3 | 取消：`_check_cancel` 抛 `Cancelled` → 结束（1710 附近） | `is_cancelled` → `Cancelled`（708） | = | `interrupt`/`turn_loop` 取消用例 |
| 1.4 | 采纳外部编辑 `load_transcript_if_edited`（1720） | `adopt_edits(ctx, "before the call")` | = | `transcript_store`/`turn_loop` 编辑用例 |
| 1.5 | 合并 notes、消费 inbox、`turn += 1`（1721-1724） | `flush_notes` → `consume_pending` → `bump(turn)` | = | `runtime_features` 队列用例 |
| 1.6 | 阈值压缩（`if not overflow_compacted: compact_context()`，1726-1728） | `compact_context(ctx, false)`（720-724） | = | `compaction` 用例 |
| 1.7 | 摘要调用后再次检查成本（1731） | 第二次 `max_cost_hit`（728） | = | `max_cost` 用例 |
| 1.8 | progress 提醒：追加 note、journal、保存（1732-1737） | `reminder.note()` → `append_note` → `journal_event` → `save_transcript_now` | = | `progress` 5 条 |
| 1.9 | **usage checkpoint 在调用前取**（1739） | `usage_checkpoint`（turn.rs 调用前） | = | `the_usage_anchor_…` |
| 1.10 | effort 400：直接 `error`（1743-1745） | `classify_recovery` → `Recovery::EffortInvalid` → `Err` | = | `the_recovery_table_keeps_upstream_s_branch_order`；`failure_text` |
| 1.11 | overflow：未压缩过则强制压缩并 `continue`（1746-1751） | `Recovery::OverflowCompaction` → `compact_context(true)` → `continue 'turn` | = | `the_recovery_table…`；`compaction` overflow |
| 1.12 | 编辑被拒 + 有 last_good：回滚并 `continue`（1753-1758） | `Recovery::RollBack`（`RecoveryInputs{edited_pending,last_good_exists}`）→ `roll_back_to_last_good` | = | `the_recovery_table…`；`review_fixes` 400/422 |
| 1.13 | 400 + `UNPAIRED`：补 tool 结果并 `continue`（1763-1767） | `Recovery::PairMissingCalls` → `pair_calls`；**added==0 时落到下一候选**（上游是 if 落空） | = | `the_recovery_table…`；`turn_loop` 未配对 |
| 1.14 | 图片被拒：剥离全部图片并 `continue`（1769-1777） | `Recovery::StripImages` → `strip_images`；removed==0 时落到下一候选 | = | `the_recovery_table…`；`review_fixes` 图片 |
| 1.15 | reasoning 被拒：剥离 reasoning 并 `continue`（1779-1786） | `Recovery::StripReasoning` → `strip_reasoning`；removed==0 时落到下一候选 | = | `the_recovery_table…`；`review_fixes` |
| 1.16 | `USAGE_LIMIT_CODE` → `stopped_usage_limit`（1791） | `Recovery::UsageLimit` → `TurnEnd::StoppedUsageLimit` | = | `the_recovery_table…`；`retry_budget` |
| 1.17 | `context_length_exceeded` 或文本匹配 → `context_full`（1794-1801） | `Recovery::ContextLength` → `TurnEnd::ContextFull` | = | `the_recovery_table…`；`compaction` |
| 1.18 | 其余 → `error`（1802） | `Recovery::Report` → `Err(failure)` | = | `the_recovery_table…`；`turn_loop` 错误 |
| 1.19 | 成功后 `edited_pending=False`、`account`、`overflow_compacted=False`（1804-1807） | 同名顺序（turn.rs 860-864） | = | `journal_parity`/`m3_end_to_end` |
| 1.20 | **成功后写 `meta["compaction_usage"]`**（1810） | `checkpoint + last_context_tokens` 写入（本次修复） | = | `the_usage_anchor_…` |
| 1.21 | `handle_refusal` → `stopped_refusal`（1811-1814） | `refusal_details` → `StoppedRefusal`（869-902） | = | `runtime_features` refusal |
| 1.22 | 空回复（无 calls、无文本、非 incomplete）最多 3 次后 `error`（1817-1829） | `empty_replies` 计数 → `continue` / `Err`（turn.rs 930-956） | = | `runtime_features` 空回复 |
| 1.23 | 无 tool call → 保存、结束（1878-1881） | `TurnEnd::Replied`（1022） | = | `turn_loop` 最终回复 |
| 1.24 | 有 tool call：串行执行、按顺序追加结果（1843-1876） | `for call in calls` 串行（turn.rs 958-1035） | = | `tools_gate`/`bash_tool` |
| 1.25 | 每轮末 `status_line` 追加（1873-1876） | `statusline` 追加 | = | `statusline` 夹具 |
| 1.26 | `steered`：inbox 里的文本移出并记 journal（1805-1806） | `take_steered` → 移除 → journal/observe | = | `runtime_features` steer |

> **形态说明（判定仍为 =）**：1.10-1.18 这 9 个分支在 Rust 里不再是 9 个连续的 `if`，而是
> `classify_recovery(&failure, RecoveryInputs) -> Vec<Recovery>` 返回的**有序候选**，`run_turn` 逐个执行、
> "改不动就落到下一候选"（上游是 `if` 落空）。顺序即策略，表驱动测试逐条断言整条候选序列；分支集合、
> 顺序与副作用与上游一一对应，故仍判 `=`。引入于 `docs/07` 221，登记 `docs/18` L-34 附近的重构条目。

---

## 2. `Agent.call_model` 重试状态机（`agent.py:1255-1330` ↔ `turn.rs::call_model_with`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 2.1 | `request` 层：`_send_request` 内部重试 `request_max_retries`（1147-1178） | `send`/`transport` 的请求重试；`attempts[Layer::Request]` | = | `retry_budget` 指数骨架 |
| 2.2 | 401 + chatgpt/google 且未刷新：刷新后 `continue`（1290-1292） | `plan`/`google` 分支刷新一次（send_client） | = | `oauth_login`/`retry_budget` |
| 2.3 | `NON_RETRYABLE_CODES` → 直接抛（1295-1296） | `retryable()` 的 18 个 code 表 | = | `retry_budget` 400 用例 |
| 2.4 | 5xx 的 request 重试用尽：仅"服务端劝告"允许再一批（1297-1300） | `RetryPolicy::limit(Layer::Request)` 用尽 + `server_advises_another_batch` → 转 `Layer::Stream` | = | `a_request_layer_that_ran_out_takes_one_advice_batch` / 反例 |
| 2.5 | 429/5xx 无 `Retry-After` → `_gave_up`（1300） | `retryable` 允许，但层额度用尽即 `Err` | = | 反例用例 |
| 2.6 | `StreamFailure`：`NON_RETRYABLE`/图片/overflow/编辑待定 → 直接抛（1303-1306） | `retryable` + `image_input_error`/`edited_pending` 短路 | = | `retry_budget`/`review_fixes` |
| 2.7 | `server_overloaded`/`policy_capacity_unavailable` 无 `Retry-After` → 抛（1307-1308） | `stream_failure_parts_retryable` | = | `retry_budget` |
| 2.8 | 连接层：`unbounded_connection_retries` 时不设上限；本地拒绝 3 次（1301-1302，1188-1200） | `RetryPolicy::limit(Layer::Connection)` + `LOCAL_REFUSED_CODE` 短路 | = | `transport` 本地拒绝 |
| 2.9 | `retry_budget_s` 是所有等待之和，睡眠前检查（1105-1117） | `RetryPolicy::budget` 在 `sleep` 前检查；等待由 `RetryPolicy::delay(Layer, …)` 给出（`Retry-After` 优先、无抖动） | = | `an_exhausted_budget_…` |

> **形态说明（判定仍为 =）**：层名从 `&str` 变成 `enum Layer`（`Request`/`Stream`/`Connection`），额度与等待
> 收进 `struct RetryPolicy { cfg, budget }`；`layer_limit`/`layer_delay`/`failure_layer` 三个字符串分派函数并入
> 该类型。数值、默认值（4/5/无上限）、`Retry-After` 优先与抖动规则未变（`docs/07` 221）。
| 2.10 | 退避期间取消立即返回（`_sleep`，829-831） | `tokio::select!`/`cancelled` | = | `cancelling_during_the_backoff…` |

---

## 3. `Agent.compact_context`（`agent.py:1404-1500` ↔ `turn.rs::compact_context` + `compaction.rs`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 3.1 | 未启用时只看 window-edge fallback（1408-1410） | `settings.enabled` + `threshold_for` 的 fallback | = | `compaction` 阈值用例 |
| 3.2 | 未到阈值且非 force → 不做（1410） | `plan` 返回 `None` | = | 同上 |
| 3.3 | `prepare` 遇到未配对 tool call → 不做（1412） | `prepare` 返回 `None` | = | `compaction` pending 用例 |
| 3.4 | 摘要请求（带 cap、去掉 tools/tool_choice） | `summarize` + `request_cfg` | = | `compaction` 请求体 |
| 3.5 | 摘要为空或不缩小 → `compaction_failed`（1450-1454） | `summary.is_empty() || estimate >= original` → false | = | `compaction` 失败用例 |
| 3.6 | 摘要期间 transcript 被改 → 保留编辑（1478-1483） | `transcript_sha != original_sha` → false | = | `compaction` 并发编辑 |
| 3.7 | 归档到 `log/outputs`（1456-1458） | `write_archive` | = | `compaction` 归档 |
| 3.8 | 替换 items、`edited_pending=True`、删 `compaction_usage`（1486-1490） | 同名顺序 | = | `compaction` 用例 |
| 3.9 | `finally` 恢复 `last_context_tokens`/`context_est`（1467-1477） | `snapshot_accounting`/`restore_on_failure` | = | `compaction` 摘要失败用例 |

---

## 4. 消息队列与 steer（`agent.py:832-845` ↔ `agent.rs::queue_into` / `steered`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 4.1 | 追加到 inbox，锁内判定 `steer = self._steer if not any(parts …)`（834-837） | 追加后 `inbox.iter().all(|m| m.images.is_empty())`（本次修复） | = | `image_messages_wait_whole…`（含 steer 记录） |
| 4.2 | 可 steer 时调用 transport（838-839） | `client.steer(text)` | = | 同上 |
| 4.3 | `steered(texts)`：从 inbox 移除并按投递顺序记 journal（841-850） | `take_steered` → 移除 → journal/observe | = | `runtime_features` |
| 4.4 | 图片消息永不 steer，整条留到下一轮 | 同左 | = | 同上 |

---

## 5. `tool_bash`（`agent.py:1502-1560` ↔ `bash.rs::run`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 5.1 | 创建 workdir、打开输出文件（1491-1494） | `create_dir_all` + `File::create` | = | `bash_tool` |
| 5.2 | 环境策略过滤后注入 `FREEHAND_SESSION`（1493-1494） | `BashOptions.env_policy` + `FREEHAND_SESSION` | = | `bash_tool` 环境矩阵 |
| 5.3 | `bash -lc`（找不到 bash 则 `sh`），独立进程组（1500-1515） | `locate_bash`/`process_group(0)`/`CREATE_NEW_PROCESS_GROUP` | = | `windows_bash`/`bash_lc_semantics` |
| 5.4 | 超时 `timeout_s` → 杀进程组（1513-1520） | `kill_tree`（`taskkill /T` / `kill(-pgid)`） | = | `windows_process_tree`/`bash_tool` |
| 5.5 | 输出 >4 MB 读首尾各 2 MB（1544-1549） | `FILE_READ_LIMIT`/`FILE_READ_HALF` | = | `bash_tool` 大输出 |
| 5.6 | `max_chars` 截断 + `[exit …]`/`[killed …]` 尾（1554-1555） | `truncate_middle` + tail | = | `statusline`/`bash_tool` |
| 5.7 | 启动失败 → 异常 → `tool_error` 文本（1807-1819） | `BashFailure::Tool` → tool_error | = | `bash_tool` 失败用例 |

---

## 6. 流式读取（`providers.py` `iter_sse` + 三家 ↔ `sse.rs`/`responses_stream.rs`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 6.1 | 逐行读 `event-stream`，每帧回调 `_on_stream`（74-95） | `sse::Decoder::push(&[u8])` + `bytes_stream` 逐帧；`iter_sse` 是它的整串包装 | = | `every_chunk_boundary_produces_the_same_sequence`；`streaming.rs` |
| 6.2 | `data: [DONE]` 结束 | `Decoder` 的 `[DONE]` 分支 + `Assembler::feed` 的 `[DONE]` 返回 `finish()` | = | `responses_stream` 单测 |
| 6.3 | keep-alive/空行忽略 | `keep_alive` 分支 | = | `sse` 用例 |
| 6.4 | 流内错误帧 → `StreamFailure`（带 code/retry_after） | `Assembler::feed_payload` → `responses_stream_error` → `StreamFailure`/`StreamInterrupted` | = | `retry_budget` |
| 6.5 | 三家增量事件名（Responses/Chat/Anthropic） | 三个状态机（Responses 走 `Assembler`，Chat/Anthropic 各自的 state） | = | `replay`/`anthropic_provider` |

> **形态说明（判定仍为 =）**：上游 `read_stream` 在终止事件处 `return`，所以其后的帧既不转发也不装配；
> Rust 现在同样在终止事件停（此前会继续转发到 `[DONE]`，是**朝向**上游的修正，`docs/07` 223）。
> 单遍装配把"转发 observer + 取最后一帧 `response` + 装配"合并为一次遍历，事件序列与 reply 不变。

---

## 7. Web 会话的 turn 生命周期（`control.py` `work`/`send`/`interrupt` ↔ `server/control.rs`）

| # | 上游分支 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 7.1 | `busy` 时新消息进队列，空闲时直接提交（control.py:341/398） | `Controller::send` 的 busy 分支；`Hub::controller_async` 未命中时把"存在性检查+构造"放进一个 `spawn_blocking` | = | `turn_engine`；`server` 30 处 handler |
| 7.2 | `interrupt` 设置取消并等 turn 结束 | `interrupt` + `CancellationToken` | = | `turn_engine`/`terminal_routes` |
| 7.3 | `elsewhere`（另一个进程持有会话锁）拒绝写 | 会话锁 `busy` + `elsewhere` | = | `session_lock` |
| 7.4 | 事件流 `turn_start/tool_start/tool_end/turn_end` 顺序 | `journal`/SSE 事件；`hello` 的 `seq` 与 `state` 由 `EventLog::subscribe_hello` **同一把锁**读出（上游 `state()` 在 `subscribe()` 之后另取一次 `RLock`） | = | `turn_engine`/`journal_parity`；`docs/18` L-43 |
| 7.5 | 共享命令 `!cmd` 的输出投递（control.py:573-576） | 空闲直接追加，忙时 deferred（下一轮） | ~ | `docs/18` L-21；投递晚一轮 |
| 7.6 | Web ChatGPT 登录 `sign_in` 状态机（server.py:528-549） | `routes_settings::sign_in` 后台线程调用共享 `oauth::login`，`GET /api/settings` 轮询同一 `SignInState`（2026-12-18 起已实现） | = | `docs/18` L-34；`sign_in` 路由与 OAuth 共享用例 |

---

---

## 9. 锁的获取顺序（`session.py` / `agent.py:1557-1572` / `workbench.py` ↔ `core/lock.rs`）

上游靠约定：三层锁 `session.lock` → `freehand.lock` → `config.lock` 从不同时逆序获取，Python 没有强制手段。
Rust 把它变成**可检查的固定序列**：

| # | 规则 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 9.1 | 会话锁：一个会话一个写者（`agent.py:1557-1572`） | `LockKind::Session`（order 0），非阻塞 `try_acquire` 保持"忙就拒" | = | `session_lock`（跨进程） |
| 9.2 | 仓库级 `freehand.lock`（快照/撤销） | `LockKind::Home`（order 1） | = | `snapshots` |
| 9.3 | home 的 `config.lock`（设置写入） | `LockKind::Config`（order 2） | = | `settings_routes`/`cli::auth` |
| 9.4 | 其它载体（`auth.lock`） | `LockKind::Custom("auth.lock")`（order 3，排最后） | = | `chatgpt.rs`/`workbench::post` |
| 9.5 | 超时：凭证/设置为 10 s，CLI 与快照为 30 s（散落各处） | `LockTimeouts{open,wait}` + `DEFAULT_TIMEOUTS`；调用点用 `..DEFAULT_TIMEOUTS` 覆盖 `wait` | = | 各调用点保留原数值 |
| 9.6 | 逆序获取会死锁（上游无检查） | `acquire_ordered` 在 debug 下查本线程的获取栈，逆序 panic；同层允许 | ~ | `a_reverse_acquisition_is_reported_as_a_violation` |

| 9.7 | 会话锁的「忙就拒」（`agent.py:1557-1572`：非阻塞尝试失败即返回） | `LockKind::Session` 的 `try_acquire_ordered`：忙 = `WouldBlock`，无等待；成功也入顺序栈 | ~ | `a_second_ordered_probe_is_busy_and_does_not_panic` / `a_reverse_probe_panics_before_touching_the_file` |

> **9.6/9.7 是 `~`**：上游没有顺序检查，它们是 Rust 侧新增的**诊断**（release 不生效，不改变任何获取动作）。
> 跨线程 drop（future 在 executor 线程间迁移）后，条目通过 `Arc<AtomicBool>` 惰性退休，避免把"迁移"误报成
> "逆序"（`docs/18` L-46）。

> **形态说明（判定仍为 =）**：worker 线程异常结束时，Rust 现在向 stderr 打一行 `freehand: the turn worker ended abnormally: …`（此前静默丢弃 `JoinError`）。上游 Flask 的后台线程异常同样只在 stderr 出 traceback，API/事件流不变；`docs/18` L-54。

---

## 10. 终端（PTY）生命周期（上游终端实现 ↔ `server/src/pty.rs`，`#22`）

| # | 上游行为 | Rust 落点 | 判定 | 证据 |
|---|---|---|---|---|
| 10.1 | 为工作台终端起一个用户 shell（cwd = 会话目录） | `pty::start` → `shell()` + `portable-pty` `openpty`/`spawn_command`（`pty.rs` 平台层） | = | `terminal_routes`（10 过 2 环境失败，与改前一致） |
| 10.2 | 终端输出逐块读出并回放 | reader 线程 `try_clone_reader` → `decode_append`/`Buffer`（未改） | = | `--lib pty` 4/4；`workbench_terminal_start_is_a_real_terminal_now` |
| 10.3 | 键盘输入写入终端 | `take_writer()` 的 `write_all`+`flush` | = | `pty` 单测/终端路由 |
| 10.4 | 尺寸变化（rows/cols） | `master.resize(PtySize{rows, cols, 0, 0})`（portable-pty 映射到 `COORD{X:cols,Y:rows}` / `winsize{ws_row,ws_col}`） | = | `pty` 单测 |
| 10.5 | 子进程退出码 | `child.try_wait()` → `exit_code() as i64` | ~ | 正常退出等价；**Unix 信号终止**时 portable-pty 不暴露信号号，退出码 `-signal` → `1`（`docs/18` L-55 f'） |
| 10.6 | 关闭终端并杀掉子进程树（上游 Unix：`os.killpg(pid, SIGHUP)` → 等 2s → `SIGKILL`，`terminals.py:98-108`） | 写入端关 → **Unix**：`killpg(SIGHUP)` → 2s 轮询 → `killpg(SIGKILL)`（对齐上游；`killpg` 失败才回退 `child.kill()`）；**Windows**：`TerminateJobObject`（`KILL_ON_JOB_CLOSE` Job Object，spawn 前建、spawn 后立即赋值）→ 关 Job 句柄，失败回退 `taskkill /F /T` → `child.kill()` | = | Unix 信号序列与上游一致；Windows 用 Job Object 清整树。新测 `closing_a_terminal_kills_a_grandchild_that_outlived_the_shell`（孤儿 `ping` 在 `close` 后消失）；残余窗口见 `docs/18` L-55 |
| 10.7 | 终端不向用户回显终端查询序列 | Windows：spawn 后向输入管预排 `ESC[1;1R`，reader 只滤掉输出**开头**的 `ESC[6n`（抵消 portable-pty 的 `PSEUDOCONSOLE_INHERIT_CURSOR`） | ~ | 实测启动/输入/关闭正常、输出无查询残留（L-55 b） |

> 说明：10.5/10.7 是换库带来的 `~`（形态不同、常规路径行为一致，边界情形见 `docs/18` L-55）；10.6 在 2026-12-15 复核后
> 补回 Job Object 与 Unix `killpg`，判定回到 `=`。Unix 分支本机未编译运行（只有 MSVC 目标），升级/跨平台发布前需在
> Linux 上补跑终端用例（L-55 g）。

## 8. 判定汇总

| 机器 | 行数 | = | ~ | - | ? |
|---|---|---|---|---|---|
| run_turn | 26 | 26 | 0 | 0 | 0 |
| call_model | 10 | 10 | 0 | 0 | 0 |
| compact_context | 9 | 9 | 0 | 0 | 0 |
| queue/steer | 4 | 4 | 0 | 0 | 0 |
| tool_bash | 7 | 7 | 0 | 0 | 0 |
| 流式 | 5 | 5 | 0 | 0 | 0 |
| Web turn | 6 | 5 | 1 | 1 | 0 |
| 锁顺序 | 7 | 5 | 2 | 0 | 0 |
| 终端 PTY | 7 | 5 | 2 | 0 | 0 |
| **合计** | **81** | **77** | **4** | **0** | **0** |

**结论**：核心状态机的 81 个可观测分支里，76 个与上游同形同义；5 个形态不同但行为等价（`!cmd` 忙碌投递晚
一轮，L-21；锁顺序的 debug 逆序断言，L-46；worker 异常的 stderr 提示，L-54；PTY 的退出码与查询序列两条，
L-55）；1 个明确缺失（Web ChatGPT 登录，L-34）。这张表是 `Q` 的补充：`Q` 回答"文件/行为面覆盖多少"，
本表回答"控制流分支是否一一对上"。

> 维护提示：新增分支时先加一行（哪怕标 `?`），再写代码；删分支时同步删行。CI 里 `selfcheck --strict`
> 会校验本表的 `file.py:line` 锚点，`docs/23` 的漂移会以 note 形式出现。
>
> 本表最近一次同步：2026-12-14（第八/九批）——恢复分支分类器、`Layer`/`RetryPolicy`、`sse::Decoder` +
> `Assembler` 单遍、`controller_async`、hello 同锁、锁顺序（新增 §9）。
