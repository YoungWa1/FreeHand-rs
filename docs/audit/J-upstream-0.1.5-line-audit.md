# J · 0.1.5 上游源码逐行审计（不看文档，只看代码）

> 对象：`E:\Agent\FreeHand\FreeHand-0.1.5`（`__version__ = "0.1.5"`，22,141 行 `src/**/*.py`）
> 对照：`E:\Agent\freehand-rs` 工作树（HEAD `15332d8`）
> 方法：`diff -u --strip-trailing-cr` 0.1.4(仓库根) → 0.1.5，共 **82 个 hunk / 1,334 行 diff**；
> 每个 hunk 到 Rust 侧**按符号实读代码**核对，不看既有 docs 的结论。只做审计，不改代码。
> 结论先行：**没有完全对齐**。0.1.5 的行为绝大多数已落地；仍有 **5 处真实行为差异**，
> **2 处是本项目有意的产品偏差**，**6 类平台/功能不适用**，**3 处本次未核完**。

---

## 1. 已对齐（逐项给出两侧位置）

| # | 0.1.5 行为 | 上游出处 | Rust 落点 | 证据 |
|---|---|---|---|---|
| 1 | 版本号 0.1.5 | `src/freehand/__init__.py:3`、`runtime/agent.py:73` | `freehand-core/src/lib.rs:31` | `PRODUCT_VERSION = "0.1.5"` |
| 2 | `key_env(cfg, provider)`：配置点名优先；provider 自己的键只发给 provider 自己的地址 | `providers.py:1899-1911` | `providers/src/send.rs:58-77`、`session/src/presets.rs:74-84` | 两个实现同语义；调用点 `agent/src/send_client.rs:533,584`、`cli/src/diagnostics.rs:263,482,1133`、`cli/src/headless.rs:915` |
| 3 | `normalize_parts`：`input_text`/`output_text` → `text`，带 `cache_control` | `providers.py:962-1000` | `providers/src/chat.rs:273-300` | 函数体逐支对应；fixture `chat_request.json` 已是 `text` |
| 4 | `KEEPALIVE_GRACE = 4`、`stall_timeout()` | `providers.py:172-183` | `providers/src/transport.rs:60-66` | 常量与乘法一致 |
| 5 | SSE 停摆看门狗：只有非 ping/keepalive 的 `data:` 行算“有数据”，超时切断连接并报 `only keep-alives and no reply data for N s` | `providers.py:561-635`、`:716-724` | `providers/src/transport.rs:314-365`、`tests/streaming.rs:150-152` | 测试断言了原句 |
| 5b | Anthropic SDK 循环也包 `_StallWatch`：每个 reply 事件 `watch.data()`，结束后 `watch.ended()` | `providers.py:1554-1562`（后台 diff 复核：`with _StallWatch(...) as watch: for event in stream: watch.data()`） | 本构建的 Anthropic 流经 `ReqwestHttp::post_streaming` → `transport.rs:319-365` 的同一看门狗；ping/keepalive 不计数据 | 覆盖方式不同（上游包 SDK 循环，这里包 socket 字节流），效果一致 |
| 6 | Anthropic 无键 401 的措辞：`set {env}`，无 env 时 `name the variable that holds the key for this address ("api_key_env")` | `providers.py:1537-1542` | `providers/src/send.rs:768-777` | 字符串一致 |
| 7 | 内容路径正则放宽：`(?:content)?` 可选 + 尾边界 | `agent.py:566` | `agent/src/turn.rs:272-280` | 注释与实现都标了 0.1.5 |
| 8 | 压缩“最后手段”：`enabled=false` 时仍在窗口边缘压一次；`reason="fallback"`、事件带 `fallback` | `agent.py:1403-1492` | `agent/src/compaction.rs:648-688`、`cli/src/live.rs:1308` | 单测断言 `reason == "fallback"` |
| 9 | `add_user_context` 在会话锁内，另一进程跑 turn 时抛 `SessionBusy` | `agent.py:1650-1663`、`control.py:838-846` | `server/src/control.rs:1115` | 注释与分支同 0.1.5 |
| 10 | `submit(..., on_cancel=...)`：取消清理在**仍持锁**时完成 | `agent.py:1655-1685`、`ui.py:2001-2020`、`control.py:688-712` | `server/src/control.rs:2427` | 同语义 |
| 11 | `ui.NAME_A_KEY` + `plan_text` 的 `no API key: --api-key-env names one` | `ui.py:255-283`、`control.py:353` | `server/src/control.rs:3421` | 原句 |
| 12 | `index.lock` 在下一次 checkpoint 前清除（持仓库锁时） | `snapshots.py:95-158` | `workbench/src/snapshots.rs:930-945` | 位置与条件一致 |
| 13 | 快照超时 → 连续 2 次才永久停用；单次只停用到“下次成功” | `snapshots.py:259-284` | `workbench/src/snapshots.rs:118-121,945-975` | 成功时 `disabled = None` |
| 14 | TUI 去掉模型/命令输出里的终端控制序列 | `ui.py:428-430`(0.1.4 引入，0.1.5 保留) | `tui/src/log.rs:777-800`、`cli/src/tui.rs:247` | `clean()` |
| 15 | MCP stdio 的单行错误措辞（超时/closed/stop，不经 traceback） | `mcp.py:124-133` | `workbench/src/mcp.rs:112-135` | 三句一致 |
| 16 | `~/.freehand` 0700 | `auth.py:76` | `cli/src/auth.rs:29-32` | Windows 无 mode 位，已记录为 no-op |

---

## 2. 未对齐（真实行为差异）

| # | 0.1.5 行为 | 上游 | Rust 现状 | 影响 |
|---|---|---|---|---|
| D1 | **WebSocket 也有停摆看门狗**：`_StallWatch` 包住整个 WS 读循环，`watch.data()` 只在收到 reply 帧时刷新；`watch.fired` 时抛 `StreamInterrupted("the WebSocket stalled: …")` → 按超时重试，而不是回退 HTTP | `providers.py:410-493`（`watch.start()` / `watch.data()` / `watch.stop()` / `fired` 分支） | `providers/src/ws.rs:914,1067` 的读循环**没有任何看门狗**；只有传输层 SSE 有 | 一条只发 ping 的 WS 能一直挂着，直到用户手动取消；上游会在 4×idle 后切断并重试 |
| D2 | MCP stdio 读到 EOF 后 **把 `None` 重新放回队列**，之后每次调用立刻失败，不再等满超时 | `mcp.py:129-133`（`self.inbox.put(None)`） | `workbench/src/mcp.rs:380` 只 `sender.send(None)`；`receive()` 的 `Ok(None)` 分支（:415-435）不重新入队 | 服务器关闭后，后续每次工具调用都要白等一个完整超时 |
| D3 | 401 且**没有点名任何环境变量**时的专用措辞：`{host} asked for an API key and none was sent (HTTP 401): … Name the variable that holds the key for this address with --api-key-env (or "api_key_env" in config.json).` | `agent.py:1228-1234` | `agent`/`cli` 中无此分支（`grep "asked for an API key"` 为空） | 网关地址未配 key 时，用户看到的是“key 不被接受”，而不是“根本没发 key、需要点名变量” |
| D4 | 保存/删除 key 时**必须**有变量名：`require(env, "Name the environment variable that holds the key for this address.")` | `connections.py:266-271` | `server/src/http/routes_settings.rs:850,901` 用 `spec.api_key_env.unwrap_or_default()` | 空变量名会被当作合法名字写进 auth.json，之后永远取不到 |
| D5 | 图像拒绝判定的词边界：`\b(?:image|vision|multimodal)\b` | `agent.py:1743` | `agent/src/turn.rs:310`：`(?i)image|vision|multimodal`（无 `\b`） | 正文里出现 `reimaged`、`multimodality` 之类也会被当成图像拒绝，进而剥掉附件 |

---

## 3. 有意偏差（不是遗漏，需保持记录）

| # | 0.1.5 | Rust | 理由 |
|---|---|---|---|
| P1 | 删除 OpenCode 的 `x-opencode-session` 头，只留 OpenRouter 的 `x-session-id`（`providers.py:1054-1058`） | `providers/src/send.rs:750-762` 明确保留 `x-opencode-session` | 本项目要求（OpenCode 路由依赖该头）；代码注释已写明是项目补丁 |
| P2 | 删除 `opencode-go` 预设（`session.py:64-67`） | `session/src/presets.rs:6,127` 保留 | 同上 |

---

## 4. 平台/功能不适用

| # | 0.1.5 改动 | 判定 |
|---|---|---|
| N1 | `cli.py:1193` Windows 直接拒绝运行 | 本项目**原生支持 Windows**，这是产品目标，不实现拒绝 |
| N2 | `mkdir 0700` + `chmod`（`auth.py:76`） | Windows 无 mode 位；`cli/src/auth.rs:29-32` 已记录为 no-op |
| N3 | `start_new_session=True`、`os.killpg`、`shutil.which("bash")`（`daemon.py:112`、`inputs.py:255-290`、`agent.py:1512-1560`、`mcp.py:446`） | POSIX 会话/进程组；Rust 用 `CREATE_NO_WINDOW` + 进程树终止（`agent/src/bash.rs`），语义等价但机制不同 |
| N4 | `_sock_call` 的超时校验/错误归类/JSON 校验、daemon 每请求 timeout、崩溃重启（`mcp.py:293-320,387-400,446-475`） | 本构建**没有 persistent MCP proxy**（`cli/src/mcp.rs:90-91` 明示），这些分支不可达 |
| N5 | TUI 鼠标选择/复制的 0.1.5 修正（`tui.py:323-410`、`ui.py:484-542`：WRAP 标记、选区末字符、折行拼回、去缩进） | Rust TUI **没有拖拽选择/复制**（无 mouse capture）；0.1.5 修的是本端口尚未实现的功能，属既有功能缺口，不是本次 delta 的回退 |
| N6 | `wincompat` 删除（`daemon/inputs/mcp/agent`） | 同 N3：本项目把 Windows 适配放在 Rust 里，不需要 Python 的 wincompat |

---

## 5. 本次未核完（不写成结论）

1. `ui.py:3311-3320`：`executor` 的 workdir 改为从 `config.json` 读（避开 `DEFAULT_CONFIG["workdir"]="/app"`）。
   Rust 侧启动路径未追到对应分支，需读 `cli/src/headless.rs` 的会话解析。
2. `ui.py:119-123`：压缩提示在 fallback 时改为 `Context nearly full, compacted as a fallback`。
   `workbench/src/export.rs:765` 有该句；TUI 侧 `live.rs:1308` 只确认了 `fallback` 字段存在，**提示文本未定位**。
3. `connections.py:38,99,328` 的 `identity()`/`status()` 在 Rust 侧只核到 `key_env` 被调用，
   未逐支核对 `require(env)` 与 profile 归一化的全部路径（D4 已单独记录）。

---

## 6. 一句话

**0.1.5 的 82 个 hunk 里，16 组已按语义对齐；5 处真实未对齐（WS 停摆看门狗、MCP EOF 快速失败、
401 未点名 key 的提示、空 env 名保存、图像词边界）；2 处是本项目有意保留的产品偏差；
6 类因平台或功能未实现而不适用；3 处本次未核完。**
