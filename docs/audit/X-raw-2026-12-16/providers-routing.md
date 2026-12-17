# 审计报告：providers+routing

审计范围：`crates/freehand-providers/src`（约 12.9k 行）与 `crates/freehand-routing/src`（约 0.8k 行），只读静态审计，未编译、未运行测试。

## 结论（3-5 句）
整体代码质量较高：SSE 分帧/尾帧、错误模型（`ModelError` tagged enum）、`error.rs` 的入站 typed 反序列化、UUID 归一化与 calltrace 重建都有与上游逐字对齐的注释与矩阵测试，跨平台点（Windows 上用 `rename` 替换、POSIX 权限）也基本照顾到了。主要风险集中在**数值→`Duration` 的无界换算**（远端 `Retry-After` 头与 `stream_idle_timeout_ms` 配置均可触发 panic 或不可取消的超长 sleep）、**路由状态文件非原子写且静默吞错**、以及**响应体/事件流无内存上限**。其次是一片"已实现但未接线/重复实现"的代码（`anthropic_cache::cache_points`/`Relay`、`chat::StreamState`、两份 `deployment`、两份 Anthropic relay），是后续漂移的来源。测试盲区主要在极值输入、并发写状态文件与 `Retry-After` 边界上。

## 发现（按严重度排序）

### F1 [高] `Retry-After` 没有上限，远端响应头可触发 `Duration::from_secs_f64` panic 或不可取消的超长 sleep
- 位置：`crates/freehand-providers/src/retry.rs:106`（`retry_after`）、`crates/freehand-providers/src/transport.rs:199`（`RetryPolicy::wait`）、`crates/freehand-providers/src/transport.rs:558-564`（`retry_in`）
- 现状：`retry_after()` 对数字头只做 `is_finite()` 与 `max(0.0)` 两项检查（retry.rs:109-113），`RetryPolicy::wait()` 直接把 `retry_after` 原样返回（transport.rs:200-202），`retry_in()` 再执行 `tokio::time::sleep(Duration::from_secs_f64(wait))`（transport.rs:563）。
- 问题/后果：
  1. 服务端回 `Retry-After: 1e300`（或 `1e20`）时 `wait` 为有限 `f64`，`Duration::from_secs_f64` 因超出 `Duration` 表示范围而 **panic**（标准库文档明示：负值/溢出/NaN 即 panic），并且这是在无 `catch_unwind` 的异步重试路径里。
  2. 回 `Retry-After: 999999999`（约 31 年）不 panic，但 `retry_in` 没有任何上限/预算/取消令牌，调用会静默挂死；本模块也没有 `docs/23-equivalence-state-machines.md:76` 所述"睡眠前检查 `retry_budget_s`"的对应实现。
  3. 可达性：生产 `send` 路径用 `RetryPolicy{max_retries:0}`（send.rs:1752-1756）绕开了 `retry_in`，但 `transport::post_json`/`post_stream` 的**默认策略是 `max_retries: 4`**（transport.rs:186-194、246-252），任何走默认策略的调用方（库用户、后续接线）都会被这条头触发；即使不 panic，`retry_after` 也会继续传给上层做同样无界的等待。
- 建议：在 `retry::retry_after` 或 `RetryPolicy::wait` 处统一 clamp（例如 0..=300s，或与上游 `_retry_after` 语义明确对齐后在注释里写死上限）；`retry_in` 改用 `Duration::try_from_secs_f64(wait).unwrap_or(max)` 并加 `tokio::time::timeout`/取消检查。补测试：`Retry-After: 1e300`、`1e20`、`999999999`（断言不 panic 且有界）。

### F2 [中] `stream_idle_timeout_ms` 没有上界校验，超大配置值在生产请求路径上 panic
- 位置：`crates/freehand-providers/src/transport.rs:575-581`（`response_timeout`）、`transport.rs:461`、`transport.rs:357`、`crates/freehand-providers/src/send.rs:547`、`crates/freehand-providers/src/copilot.rs:122`
- 现状：`response_timeout` 只做 `(millis/1000.0).max(0.001)`，没有上限；`py_float` 会接受任意有限数字（含 `1e300`）与数字字符串。随后 `open()` 的 `Duration::from_secs_f64(response_timeout(config))`（transport.rs:461）与 `StallStream` 的 `from_secs_f64(stall_timeout(config))`（transport.rs:357）、WebSocket 的 `stall`（send.rs:547）、Copilot 的 `response_timeout`（copilot.rs:122）都直接换算。
- 问题/后果：用户手改或界面写入 `"stream_idle_timeout_ms": 1e300`，或磁盘上配置被改写为超长数字 → 每次模型调用在请求发出前就 panic（`Duration` 溢出）；`1e18` 这类可表示值则等于无超时，与"5 分钟空闲上限"的契约相反（transport.rs:53-58 注释）。
- 建议：`response_timeout` 增加上限（如 0.001..=3600s）并用 `Duration::try_from_secs_f64` 兜底；现有测试只覆盖默认/0/负数/非数字（transport.rs:749-779），补 `1e300`、`1e12`、`"1e300"` 用例。

### F3 [中] 响应体与事件流无内存上限；流式路径整包二次拷贝并重新解析
- 位置：`crates/freehand-providers/src/transport.rs:279`（`reply.text()`）、`crates/freehand-providers/src/send.rs:1762-1806`（`ReqwestHttp::post_streaming` 的 `all: Vec<u8>` 与 `String::from_utf8_lossy(&all).into_owned()`）、`send.rs:1108-1154`（`anthropic_reply` 再次全量 `iter_sse`）
- 现状：非流式路径 `reply.text()` 把整个 body 读成字符串；流式路径一边把每个 chunk 推给 `Decoder` 回调，一边 `all.extend_from_slice(&chunk)` 累积完整原始字节，结束时再 `from_utf8_lossy(...).into_owned()` 复制第二份，然后 `reply()` 又对这份字符串做一次 `iter_sse`（Responses/Chat/Anthropic 三条分支各一次），Anthropic 还会再构造 `Vec<(String, Value)>`（send.rs:1049-1054）。
- 问题/后果：一个持续输出（或恶意/故障）的端点在 `stream_idle_timeout_ms` 之内可把任意多字节推入内存，峰值约 2×body + 已解析事件；与 `docs/26-security.md` 关注的 DoS 面相关。另外 Chat 流内 `error` 帧被 `ChatStreamState` 记为 `state.error`（send.rs:391-395），但读取循环不会中止，仍把后续字节全部读完才返回错误（send.rs:375-378）。
- 建议：给 body/累计字节设上限（可配置，默认如 64 MiB）并对超限返回明确的 `ModelError`；流式路径在会话内直接累积已解析的事件/块，不要保留原始 `all`；Chat 流内失败后立即停止读取。

### F4 [中] 路由状态文件 `extras-state.json` 非原子写、静默吞错，损坏后退回默认（预算/冷却丢失）
- 位置：`crates/freehand-routing/src/config.rs:156-159`（`save_state`）、`crates/freehand-routing/src/config.rs:149-153`（`load_state`）
- 现状：对比同文件 `save()`（config.rs:105-115）已经用"临时文件 + rename"原子替换并返回 `Result`，`save_state` 却用 `std::fs::write` 直接覆盖目标文件，且 `if let Ok(text) = ... { let _ = std::fs::write(...) }` 把序列化与 IO 错误全部丢弃；`load_state` 对读失败/解析失败一律 `unwrap_or_default()`。
- 问题/后果：
  1. 写入过程中崩溃/断电留下半截 JSON，下一次 `load_state` 静默得到空状态：`cooldown_until`、`consecutive_failures`、`calls_today` 全部清零 → **冷却失效且日预算被绕过**（`begin_attempt` 重新从 0 计数）。
  2. 写失败（磁盘满、权限、Windows 上目标文件被另一进程打开）没有任何日志/返回值，调用方以为已持久化。
  3. Windows 上 `std::fs::write` 覆盖被占用文件会直接失败（无 `.tmp`+rename 语义），与 `save()` 的行为不一致。
- 建议：`save_state` 复用与 `save()` 相同的原子写（同目录 tmp + rename，最好再 `sync_all`），返回 `Result` 并至少记录最近一次保存错误；`load_state` 在解析失败时保留坏文件为 `.corrupt` 再回退默认，避免"静默清空"。

### F5 [中] 路由计数器跨进程无锁，读写竞争会丢计数/丢冷却
- 位置：`crates/freehand-routing/src/config.rs:149-161`、`config.rs:653-661`（`begin_attempt`）、`crates/freehand-routing/src/router.rs:169-183`（`unavailable`）
- 现状：`load_state` → 内存中修改 → `save_state` 的读-改-写周期没有任何文件锁或 CAS；`extras-state.json` 的路径是进程共享的 `$FREEHAND_HOME`。
- 问题/后果：主进程与 `freehand-rs` 包装层、或两个并发会话同时记账时，后写者覆盖前者：`calls_today` 少记（日预算被突破）、`fail`/`cooldown_until` 丢失（Flapping 路由被反复选中）、`last_error` 被别的路由的旧值覆盖。
- 建议：状态更新走"加锁（独占打开 lock 文件或 `create_new` 辅助锁）+ 重新读取 + 原子替换"，或把计数本身做成追加式日志；至少在 `docs/06-impl-extras.md` 写明已知竞态。

### F6 [中] WebSocket 握手与代理 CONNECT 不在任何超时内
- 位置：`crates/freehand-providers/src/ws.rs:648`（`WsConn::connect`）、`ws.rs:577-636`（`connect_through_proxy` 的 CONNECT 读循环）、`ws.rs:487-491`（`TcpStream::connect`）
- 现状：`drive()` 用 `tokio::time::timeout(stall, ...)` 只包住**读帧**（ws.rs:1198-1207）；`WsConn::connect` 里的 TCP 连接与 `connect_through_proxy` 的 `stream.read()` 循环都没有超时（CONNECT 响应只有 64 KiB 大小上限，没有时间上限）；`try_call_over_socket`（ws.rs:1111-1166）也没有给握手阶段套超时。
- 问题/后果：一个不返回 CONNECT 应答的代理、或黑洞 IP 上的 TCP SYN，会让请求在操作系统默认超时（Windows 约 21s、Linux 可到 130s）× 可能多次重试后才失败；配置的 `stream_idle_timeout_ms` 形同虚设，且 `send_with_steer` 之外的上层调用拿不到及时失败。
- 建议：用 `tokio::time::timeout` 包住 `TcpStream::connect`、`connect_through_proxy` 与 `client_async_tls_with_config`，超时值复用 `response_timeout`；对代理 CONNECT 响应体也设长度上限已有（65_536），再补时间上限。

### F7 [中] `anthropic_cache::cache_points` / `Relay` 在生产路径从未被调用，prompt-cache 断点能力没有接线；且与 `send.rs` 的 relay 重复
- 位置：`crates/freehand-providers/src/anthropic_cache.rs:44`（`cache_points`）、`anthropic_cache.rs:187-254`（`Relay`）、`crates/freehand-providers/src/send.rs:1120-1170`（`AnthropicRelayState::feed`）、`send.rs:365`（`trace_request(cfg, &body)`）
- 现状：全仓 `grep` 只有 `lib.rs:8` 的 `pub mod` 导出，没有任何生产调用方使用 `cache_points`/`Relay`/`openrouter_cache_control`（`anthropic.rs:96` 的 `request_body` 也不做逐块 `cache_control`，注释称"caller state"）；`send.rs::trace_request` 调 `trace.request(..., None)`（send.rs:345-349 中的 `None`），所以 `calltrace` 里 `cache_points` 字段永远缺失。事件侧则由 `send.rs:1124` 的另一份 `AnthropicRelayState` 实现同样的表格（对照 `anthropic_cache.rs:202-253`）。
- 问题/后果：
  1. 模块文档（anthropic_cache.rs:1-12）声明"三块 Anthropic 路径逻辑"已移植，但行级下游代码（request_ends → cache_points → 打点）并未接通 → 与文档/契约不一致，且无测试会发现。
  2. 两份 relay 状态机（`Relay::relay` 与 `AnthropicRelayState::feed`）目前行为等价但独立维护，任一处新增事件类型都会漂移（例如 `send.rs` 那份对 `delta.type` 其他分支静默忽略，而 `anthropic_cache::Relay` 返回 `CheckCancel`）。
- 建议：二选一——要么把 `cache_points` + `mark_cache_points` 真正接到 Anthropic 请求构造与 `trace_request(..., Some(points))`，要么在文档中登记为"未接线"；并把 relay 合并为一份（`send.rs` 直接 `use crate::anthropic_cache::Relay`）。

### F8 [中] calltrace 落盘无 fsync、无跨进程锁，`rebuild` 直接覆盖写
- 位置：`crates/freehand-providers/src/calltrace.rs:688-699`（`append`）、`calltrace.rs:540-612`（`Reader::rebuild` 的 `fs::write`）、`calltrace.rs:190-210`（`Trace::request` 先写 blob 再写 request 行）
- 现状：`Trace::put` 追加 blob 行后立即写 request 行，两者都走 `append()`（`OpenOptions::append` + `write_all`），没有 `sync_all`；`Trace` 只在进程内用 `Arc<Mutex<..>>`（send.rs:131）串行化，会话目录被两个进程（CLI + web 后端）同时写入时没有互斥；`rebuild` 用 `fs::write` 直接写 `blobs.jsonl`/`requests.jsonl`，目标已存在时非原子覆盖。
- 问题/后果：断电/崩溃后可能出现"request 行引用了尚未落盘的 blob"，`Reader::item_values` 返回 `blob … is missing`，整个 `verify` 失败（calltrace.rs:641-648）；并发写入产生交错行（`parse_jsonl` 静默丢弃坏行，calltrace.rs:703-711），并且两边各自从旧 `seen` 集合出发会重复写 blob、产生重复 `n`。
- 建议：`put`/`request` 批次结束后 `sync_data`；`Trace::new` 对已存在目录获取跨进程锁（或检测并发写就拒绝）；`rebuild` 改 tmp+rename；补"两个 Trace 并发写同一目录"的测试。

### F9 [中] `reqwest::Client` 只在默认超时时复用；非默认超时每次请求重建客户端，builder 失败还静默丢弃配置超时
- 位置：`crates/freehand-providers/src/transport.rs:597-605`（`client`）、`transport.rs:607-621`（`build_client`）
- 现状：`client(timeout)` 用 `timeout == Duration::from_millis(DEFAULT_TIMEOUT_MS)` 判断是否走 `OnceLock` 缓存，其它任何值都 `build_client(timeout)` 新建；`build_client` 的 `.unwrap_or_default()` 在 builder 失败时回退到 reqwest 默认客户端（无 read/connect 超时）。
- 问题/后果：用户一旦改过 `stream_idle_timeout_ms`，每个模型调用都新建一个 `reqwest::Client`：丢 keep-alive、重复 TLS 握手与证书校验，延迟与资源开销明显；builder 失败时配置被静默忽略，实际行为（无超时）与用户设定相反，没有任何告警。
- 建议：按超时值做两级缓存（默认值 + 最近一个自定义值）；`unwrap_or_default()` 改为返回错误或至少记录；测试"自定义超时两次调用复用同一 client"。

### F10 [低] 非 2xx 响应的 body 读错被吞成空字符串
- 位置：`crates/freehand-providers/src/transport.rs:475`（`let text = reply.text().await.unwrap_or_default();`）
- 现状：`post_json_with_config` 专门处理了 body 读错（transport.rs:276-288 的注释与映射），但重试循环里读错误体用 `unwrap_or_default()`：读失败 → `text = ""`。
- 问题/后果：连接在错误体中途断开时，用户/重试策略看到的是 `HTTP 502: `（空 body），丢失服务端错误码与文案，`error_code` 也无法识别不可重试码；与 `docs/07-reconciliation.md:218` 记录的"非流式 body 读错不再吞成空串"修复不一致。
- 建议：区分 `is_timeout` 与一般读错，映射为 `ModelError::new(0, …)` 或保留 `status` 并在消息里注明"错误体未读完"。

### F11 [低] 本地地址判定用 `starts_with("127.")`，会把 `127.example.com` 这类远端域名当成本机
- 位置：`crates/freehand-providers/src/transport.rs:630-639`
- 现状：`host.starts_with("127.")` 只做前缀匹配，不校验后续是否为数字 IPv4。
- 问题/后果：`api_base = http://127.evil.example/v1` 被判定为本地地址，连接失败时走"只重试 3 次 + 提示启动本机服务"分支并带 `LOCAL_REFUSED_CODE`，而不是正常连接重试/诊断；行为取决于域名前缀。测试（transport.rs:794-811）只覆盖真 IPv4。
- 建议：`host.parse::<std::net::Ipv4Addr>()` 后判断 `is_loopback() || is_unspecified()`；补 `127.evil.example` 用例。

### F12 [低] `BodyError::is_retryable` 固定传 `retry_after=None`，带 `retry_after_ms` 的 `server_overloaded` 被误判不可重试
- 位置：`crates/freehand-providers/src/transport.rs:129-137`
- 现状：`retry::stream_failure_parts_retryable(code.as_deref(), None)` 固定传 `None`；而 `StreamFailure::new` 会从 body 读 `error.retry_after_ms`（error.rs:242-256），`stream_failure_parts_retryable` 显式把 `server_overloaded`/`policy_capacity_unavailable` + `retry_after.is_none()` 判为不可重试（retry.rs:449）。
- 问题/后果：同一份 payload 走 `StreamFailure::is_retryable()`（retry.rs:454）是"可重试"，走 `BodyError::is_retryable()` 是"不可重试"——两个 API 结论相反。
- 建议：`BodyError::Failure` 带上 `retry_after`，或 `is_retryable` 内部用 `StreamFailure::new(code, body).is_retryable()`；表驱动测试钉住两者一致。

### F13 [低] 取消路径的 `ModelError` 形状不统一（status 0 + code "cancelled" vs status 499）
- 位置：`crates/freehand-providers/src/send.rs:504-506`（`cancelled_request`）、`send.rs:616`（`SocketError::Cancelled => ModelError::new(499, …)`）、`ws.rs:167-168`（`WsError::Cancelled` 的 verdict）
- 现状：`send_with_steer` 外层 `tokio::select!`（send.rs:480-483）取消时返回 status 0 + code "cancelled"；内层 WebSocket 取消返回 status 499；`WsError::Cancelled::verdict()` 又是 status 0 无 code。三处对同一次"用户取消"给出三种形状。
- 问题/后果：上层若用 `status`/`code` 判定取消会依赖具体分支；测试与日志难以对齐。
- 建议：定义单一构造函数 `ModelError::cancelled()` 并在三处复用；补一致性断言。

### F14 [低] 路由"日预算"按 UTC 计日，与注释"local day"矛盾
- 位置：`crates/freehand-routing/src/config.rs:142-147`（`today`）
- 现状：注释写 `/// Local day number (UTC days)`，实现是 `now_unix / 86_400`（UTC 日界）。
- 问题/后果：UTC+8 用户预算在本地 08:00 重置、UTC-5 用户在 19:00 重置，与"按本地一天"的直觉/文档不一致。
- 建议：文档明确写成 UTC 日界，或改为按本地偏移计日并把偏移记进 `RouteState`。
### F15 [低] 重复代码与死代码：`chat::StreamState`、两份 `deployment`、两处排序键、四处日结滚动
- 位置：`crates/freehand-providers/src/chat.rs:572-612`（`StreamState`/`stream_text`/`stream_reasoning`/`stream_finish_reason`，全仓无生产调用方；`send.rs:1444` 另有 `ChatStreamState`）、`crates/freehand-providers/src/responses.rs:475-489` 与 `crates/freehand-providers/src/chat.rs:817-835`（逐字相同的 `deployment`）、`crates/freehand-routing/src/router.rs:204-219` 与 `router.rs:305-319`（逐字相同的排序 `key` 闭包）、`crates/freehand-routing/src/config.rs:626-640/653-662/664-675/679-711`（四处相同的日结滚动）
- 问题/后果：`chat::StreamState` 无生产调用方却带着完整语义（`saw_finish` 等），async 路径若分叉不会被静态审计和单测发现；排序键与日结滚动各写 N 份，改规则要改 N 处。
- 建议：删除或让 `send.rs` 复用 `chat::StreamState`；`deployment` 提到共享模块；`router` 抽 `sort_key(...)`；`config` 抽 `entry_for_day(&mut self, name, now)`。
- 位置补充：`crates/freehand-providers/src/convert.rs:510-514`（`push_tool_call` 的 `.expect("messages are objects")` / `.expect("tool_calls is a list")`）当前安全（`out` 只由本函数构造对象），但对后续任何改动是 panic 陷阱，建议改 `if let`；`crates/freehand-providers/src/chat.rs:305` 的 `.expect("valid sources are objects")` 由 `valid_image_source` 保证，可接受。

### F16 [低] 抖动熵来自 `subsec_nanos`，等待模式可预测、可能与时钟粒度对齐
- 位置：`crates/freehand-providers/src/transport.rs:684-691`
- 现状：`jitter_factor()` 用 `SystemTime::now().subsec_nanos() % 1e9` 映射到 `[0.9,1.1)`。
- 问题/后果：并发调用在同一秒启动时相关性高，重试风暴的分散效果打折；非安全用途，故为低。
- 建议：改用 `fastrand`/`getrandom`；测试仍可关 `jitter`。

### F17 [低] `api_key`/`api_key_env` 每次调用克隆整份 config
- 位置：`crates/freehand-providers/src/send.rs:203-226`（`effective_config` 每次 clone `Map`）、`send.rs:214-216`、`send.rs:757-770`、`send.rs:364-365`
- 现状：`api_key` → `api_key_env()` → `effective_config()` 每次模型调用克隆整个 config JSON；Google 401 重试时循环内再来一遍。
- 问题/后果：配置较大（`accounts`、`request_extra`）时有可观的无谓分配；非正确性缺陷。
- 建议：在 `send_with_observer` 开头算一次 `effective_config` 并传入，或缓存到 `SendConfig`。

### F18 [低] 重复计算 `body_streamed`；Anthropic 回调静默跳过无法解析的帧
- 位置：`crates/freehand-providers/src/send.rs:366`（与下方 `let streamed = body_streamed(&body);` 重复）、`send.rs:381-388`
- 现状：`streamed` 在 `send.rs:366` 与 `reply()` 前各算一次；Anthropic 回调 `if let Some(data) = event.json() { … }` 对坏帧直接返回，而 Chat 分支会把流内错误存入 `state.error` 上抛（send.rs:391-395）。
- 问题/后果：Anthropic 流内坏帧被静默跳过，最终表现为"流没有 message_stop"的 `StreamInterrupted`（错误信息误导）；冗余计算属可读性问题。
- 建议：删除重复计算；Anthropic 回调对坏帧上报与 `anthropic::assemble_stream` 一致的错误。

## 本轮迭代需求建议（按优先级，3-6 条，可落地、可验收）

1. **数值→`Duration` 有界化（F1/F2）**：新增 `transport::bounded_duration(secs) -> Duration`（`try_from_secs_f64` + 上限 clamp，如 3600s），`retry_in`/`open`/`post_stream_with_config`/`send.rs:547`/`copilot.rs:122` 全部改用它；`retry::retry_after` 或 `RetryPolicy::wait` 给 `Retry-After` 加上限（如 300s）并写入 `docs/06-impl-providers.md`。验收：新增单测 `Retry-After: 1e300 / 1e20 / 999999999` 不 panic 且有界；`stream_idle_timeout_ms: 1e300 / 1e12 / "1e300"` 不 panic 且命中上限；`cargo test -p freehand-providers` 全绿。
2. **路由状态原子写 + 失败可见 + 损坏可恢复（F4/F5）**：`save_state` 改为同目录 `.tmp` + `rename`（+`sync_all`）并返回 `Result`；`load_state` 解析失败时把坏文件改名为 `extras-state.json.corrupt-<ts>` 再回退默认；调用点把保存错误写到 stderr/日志。验收：单测模拟"半截 JSON"→ 生成 `.corrupt`、默认状态生效、日志可见；两次 `save_state` 后 `load_state` 读到第二次；跨进程以 lock 文件互斥并测并发。
3. **响应体与事件流内存上限（F3）**：`post_json_with_config`/`post_stream_with_config` 加 `max_body_bytes`（默认如 64 MiB，可由 config 覆盖），超限返回 `ModelError::new(0, "response exceeded …")`；`ReqwestHttp::post_streaming` 去掉 `all` 的二次拷贝与 `reply()` 的再次全量解析；Chat 流内 `state.error` 出现后立即中止读取。验收：本地假服务输出 100 MB，断言超限时及时返回错误且 RSS 受控；现有 `every_chunk_boundary_produces_the_same_sequence` 语义不变。
4. **WebSocket/代理握手纳入超时（F6）**：`WsConn::connect` 内 `TcpStream::connect`、`connect_through_proxy`、`client_async_tls_with_config` 用 `tokio::time::timeout(response_timeout)` 包裹，超时映射 `WsError::Io("… timed out")` → `Verdict::Fallback`。验收：本地起"接受 TCP 但不回 CONNECT 应答"的假代理，断言调用在配置超时（如 1s）内回退到 HTTPS。
5. **接线或清理未用模块（F7/F15）**：`anthropic_cache::cache_points` + `mark_cache_points` 接入 Anthropic 请求与 `trace_request(..., Some(points))`（或在文档登记未接线并删 `Relay`）；`send.rs` 改用 `anthropic_cache::Relay`；`chat::StreamState` 删除或复用；`deployment` 去重。验收：`grep` 确认无未用 pub 模块/重复实现；端到端测试：连续三次 Anthropic 请求后请求体出现正确 `cache_control` 断点、`requests.jsonl` 带 `cache_points`、`Reader::verify()` 通过。
6. **契约细节与测试盲区补齐（F10/F11/F12/F13/F14）**：非 2xx 读错误体失败不再当空串；`local_refused_address` 用 `Ipv4Addr::parse`（补 `127.evil.example`/`127.0.0.1` 对偶用例）；`BodyError::is_retryable` 与 `StreamFailure::is_retryable` 一致性表驱动测试；三处取消构造统一并测；`today()` 口径写进文档并测边界（`86_400-1`、`86_400`）。验收：每个用例各至少 1 条新测试，`clippy -D warnings` 保持绿。

## 未能覆盖/存疑
- 未编译、未运行任何测试/GUI/服务（只读审计）；所有结论来自静态阅读，行号以当前工作树为准；报告文件本身由 shell 分段写入，F8 之前与之后内容完整。
- `docs/02-runtime-providers.md`、`docs/06-impl-providers.md`、`docs/26-security.md` 未逐条比对；上游 `providers.py`/`agent.py` 不在仓库内，无法确认"上游是否同样无 `Retry-After` 上限"（F1）。
- `ws.rs` 的 `SteerState` 状态机（约 800-1000 行）、`convert.rs` 的 `chat_to_responses` 后半段、`copilot.rs` 测试段只做了 grep/局部阅读，未逐行通读。
- 依赖 crate（`freehand-core` 的 `jsonpy`/`jsonnum`/`py::truthy`、`tokio_tungstenite`、`reqwest`）未审计；F1/F2 的 panic 结论依赖标准库 `Duration::from_secs_f64` 溢出即 panic 的契约，未在本机做最小复现。
- `freehand-agent`（failover/turn/send_client）与 server/CLI 调用方在本范围外，仅作"可达性"背景；F1 的生产可达性因此标为"经公共 `post_json`/`post_stream` 默认策略"，而非当前 `send` 主路径。
- F5 的严重度基于代码结构推断，未核实部署中是否真的两个进程同时写 `extras-state.json`。
