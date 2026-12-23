# 架构解剖与 crate 划分

> **2026-12-23 更新：桌面壳已由 Tauri v2 改为 **Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`，electron-builder 解包 + `desktop/installer.nsi` NSIS，Rust 统一运行时 sidecar）；下文保留原有分层分析，桌面相关以本注、`docs/25` §6、`docs/26` §5 为准。**

## 1. 运行模型：一个 session 就是一个目录

这是理解整个项目的钥匙。一次运行（headless 或交互）的全部状态都在一个目录里，默认 `$FREEHAND_SESSION`（容器内 `/freehand`）：

```
<session>/
  prompt.md           系统提示，启动时读一次
  config.json         运行时设置，启动时读一次（每个键在文件里自解释，见 _doc）
  task.md             headless 的任务陈述（首条用户消息）
  transcript.json     发给模型的输入项；每轮重写；模型改它 = 改自己的上下文
  src/                运行时被拷进容器时存放这些代码
  log/
    journal.jsonl     每次调用/工具/备注
    harness.log       人类可读日志
    outputs/          超长工具输出的完整文本
    result.md         headless 的最终结果
  .state/
    meta.json         计数器与哈希
    transcript.last_good.json
    last_error.txt
```

配套的审计轨迹在 `calltrace.trace_dir(root)`，**刻意放在模型视野之外**——否则模型会从那里找回自己删掉的上下文。

关键的动态行为只有一条：

> `transcript.json` 被外部改动后，下一轮调用前会**采纳**改动（连同上一轮之后追加的项一起合并），API 拒绝则回退到 `transcript.last_good.json` 并把错误展示给模型。

其余一切（要不要压缩上下文、何时结束、怎么做任务）都交给模型。

## 2. 主循环（源码事实）

`Agent` 类位于 `runtime/agent.py:702`，主循环 `run_turn` 在 `:1671`（`while True` 在 `:1680`）。控制流骨架：

```
while True:
    turn += 1
    if max_turns 达到 or max_cost_usd 超限: 结束
    load_transcript_if_edited()          # 采纳模型对上下文的编辑
    flush_notes()                        # 把 harness 备注并进 transcript
    items = 转换到当前 provider 的原生格式
    resp = 调用模型（流式），流事件经 stream_listener 交给界面
    if 模型没有 tool call:
        save_transcript(); 打印最终回复; 结束
    for call in tool_calls（按顺序执行）:
        validate 参数 → 执行 bash → 结果截断/落盘 → 追加 tool 结果
    save_transcript()
    if status_line: 追加一行状态（turn / context / tokens / cost / elapsed）
```

终止条件是**模型不再调用工具**——这就是"决定权交给模型"的落地方式。没有 plan 模式、没有 todo、没有子 agent、没有自动压缩、没有审批弹窗（`AGENTS.md` 明令禁止新增）。

## 3. 数据模型

transcript 是 `{"items": [...]}`，`items` 是一组 JSON 对象。**没有统一的强类型**：它的形状取决于 provider——

| provider | 原生气质 | item 代表形状 |
|---|---|---|
| `openai-responses` | Responses API | `{"type":"message","role":"user","content":[{"type":"input_text","text":...}]}`、`{"type":"function_call",...}`、`{"type":"reasoning",...}` |
| `openai-chat` | Chat Completions | `{"role":"user","content":"..."}`、`{"role":"tool","tool_call_id":...}` |
| `anthropic` | Messages | `{"role":"user","content":[{"type":"text",...}]}`、`{"type":"tool_use",...}`、`{"type":"tool_result",...}` |

跨 provider 时由 `providers.convert(items, src, dst)` 转换。**因此 Rust 侧不能把 transcript 建模成单一 struct**——这是重构中最容易犯的错。正确做法：

```rust
// items 一律用保序 JSON 值承载，按 provider 取字段。
pub type Items = Vec<serde_json::Value>;
```

这样做有三重好处：与 Python 的 dict 语义一一对应；未知字段可以原样透传（gateway 扩展字段不会丢）；序列化字节可与原版对齐。

代价是缺少编译期检查，因此必须靠 [01-alignment.md](01-alignment.md) 的差分测试兜底。

## 4. crate 划分

```
freehand-core          types / config / pricing / tools / prompt / tokens / text   （无 IO）
      ↑
freehand-providers     SSE 解析 / 四类 provider / 格式转换 / wsclient / calltrace
      ↑
freehand-agent        Agent 主循环 / bash 工具 / transcript / meter / compaction / auth
      ↑
freehand-session       会话磁盘布局 / 设置合并 / context_block / 附件输入
      ↑
freehand-cli  freehand-tui  freehand-server  freehand-workbench
      ↑                ↑              ↑
      └────────────────┴──────────────┴──→ desktop（Electron + TypeScript 壳，独立进程）
```

划分原则：

- **`core` 不碰 IO**。它只放纯函数与常量，因此可以 100% 被差分测试覆盖，且编译快。
- **`providers` 不依赖 `runtime`**。它只负责"把 items 变成一次 HTTP 请求，把流变成 items"。这样它可以用假服务器单测，不需要跑完整 agent。
- **`runtime` 持有 `Agent`**，是唯一有状态、有线程/任务并发的地方。
- **界面层只依赖 `runtime`/`session`**：`tui`、`server`、`workbench` 三者互不依赖；`cli` 是聚合入口，它依赖 `tui`（交互模式）、`server`（`freehand web`）与 `workbench`（`models --sync`）。这样三个界面可以并行开发、某个界面出错不会拖垮别的，而 `cli` 的耦合只在一处。
- **`desktop` 最薄**：Electron + TypeScript 壳（`desktop/src/*.ts`）只做窗口、菜单、preload 桥、通知与更新，业务逻辑全在 Rust 运行时进程里（2026-12-23 由 Tauri v2 迁回 Electron）。

## 5. Python 文件 → Rust 模块映射

| Python | 行数/体量 | Rust 落点 | 说明 |
|---|---|---|---|
| `runtime/agent.py` 1–700 | ~700 行 | `freehand-core`: `pricing.rs` `config.rs` `tools.rs` `prompt.rs` `tokens.rs` `text.rs` | 纯函数与常量，无状态 |
| `runtime/agent.py` 699–1854 | ~1150 行 | `freehand-agent`: `turn.rs` `transcript.rs` `bash.rs` `statusline.rs` | `Agent` 状态机 |
| `runtime/providers.py` | 1597 行 | `freehand-providers`: `sse.rs` `responses.rs` `chat.rs` `anthropic.rs` `convert.rs` | 四类 provider + 6 个转换函数 |
| `runtime/wsclient.py` | 209 行 | `freehand-providers`: `ws.rs` | WebSocket 传输 |
| `runtime/calltrace.py` | 182 行 | `freehand-providers`: `calltrace.rs` | 审计轨迹 |
| `runtime/auth.py` | 19KB | `freehand-agent`: `auth.rs` | 登录与 token |
| `runtime/compaction.py` | 11KB | `freehand-agent`: `compaction.rs` | 上下文压缩 |
| `runtime/progress.py` / `shellenv.py` | 小 | `freehand-agent`: `progress.rs` `shellenv.rs` | 进度提醒 / 子进程环境过滤 |
| `session.py` | 47KB | `freehand-session`: `store.rs` `settings.rs` `context.rs` | 会话与首条消息 |
| `inputs.py` | 12KB | `freehand-session`: `inputs.rs` | 附件与图片 |
| `cli.py` | 60KB | `freehand-cli` | 15 个顶层命令 + mcp 6 个二级动作 |
| `tui.py` + `ui.py` + `style.py` + `terminal*.py` | ~260KB | `freehand-tui` | 自绘 ANSI 界面 |
| `server.py` + `control.py` | 125KB | `freehand-server`: `http.rs` `control.rs` `static.rs` `sse.rs` | 浏览器后端（SSE，非 WS） |
| `web/*` (JS/CSS) | 700KB | **复用并局部修补**，不重写 | 现行源码为 `web-src/*.ts` → `web/*.js`（15 个脚本），上游 14 个文件有登记补丁（`docs/18` L-68/L-101），由 `freehand-server` 静态服务 |
| `workbench.py` + `workbench_state.py` | 40KB | `freehand-workbench`: `workbench.rs` | 工作台 |
| `snapshots.py` | 18KB | `freehand-workbench`: `snapshots.rs` | 快照/回滚 |
| `export.py` | 19KB | `freehand-workbench`: `export.rs` | 导出 |
| `gitflow.py` | 11KB | `freehand-workbench`: `gitflow.rs` | git 辅助 |
| `mcp.py` | 20KB | `freehand-workbench`: `mcp.rs` | MCP 客户端 |
| `meter.py` | 18KB | `freehand-agent`: `meter.rs` | 计量 |
| `stats.py` / `suggestions.py` / `connections.py` / `brand.py` / `modelicons.py` | 小 | `freehand-cli` 或 `freehand-core` | 按依赖就近 |
| `integrations/harbor.py` | 13KB | `freehand-agent`: `harbor.rs` | 基准测试集成（扁平定价） |

## 6. 技术选型

| 关注点 | 选择 | 理由 |
|---|---|---|
| 异步运行时 | `tokio` | 生态默认；流式 HTTP 与 WS 都要 |
| HTTP 客户端 | `reqwest` + `rustls-tls` | 避免 OpenSSL 与平台依赖；支持流式 body |
| WebSocket 客户端 | `tokio-tungstenite` | provider 的 WS 模式 |
| JSON | `serde_json` + **`preserve_order`** | **关键**：Python dict 保序，`serde_json` 默认按字母序排序会破坏字节对齐 |
| CLI | `clap` 4（derive） | 15 个顶层命令 + `mcp` 6 个二级动作 |
| TUI | 自绘 ANSI + 原生控制台 | 与 rich 的能力最接近，Windows 兼容好 |
| Web 服务 | `axum` + `tower-http` | 原生支持 SSE（`axum::response::sse`）；与 tokio 同栈。**不要用 `ServeDir` 管静态资源**，原实现是启动时内存快照、无 SPA 回退（见 server 规格 §3） |
| 桌面 | **Electron 45 + TypeScript**（electron-builder 解包 + NSIS） | 2026-12-23 起替代 Tauri v2；与上游同为 Electron，`webSrc` 用严格 TypeScript，preload 暴露 `window.freehandDesktop`；更新验签/回退与打包由 `desktop/src/updates.ts` + `desktop/scripts/package-exe.ps1` 实现 |
| 日志 | `tracing` + `tracing-subscriber` | 结构化；落盘格式需映射原版 `harness.log` |
| 错误 | `thiserror`（库）/ `anyhow`（CLI） | 库要有类型化错误，CLI 要能一口气打印 |

**不要引入**的：任何"帮模型做决定"的框架（agent 框架、tool 路由器、自动压缩库）。原版的极简是产品特性。

## 7. 必须守住的不变量

1. **模型可见字符串逐字一致**：`prompt.md`、`tool_specs` 的每个字段、状态行、`[harness]` 开头的备注、首条消息的上下文块。
2. **transcript 序列化保序**，未知字段透传。
3. **两套 JSON 序列化并存**（见 providers 规格 §15）：审计 blob 用紧凑 + `ensure_ascii=False`；请求哈希用默认分隔符 + `\uXXXX`。统一成一种会让原版的 `Reader.check()` 永远为假。
4. **usage 的三套缓存口径不可混用**：Chat / Anthropic / Responses 对缓存 token 是否含在 `input_tokens` 里各不相同。
5. **不做超时即成功**：Responses 没有 `response.completed` 必须报中断；Chat 只要拿到 `finish_reason` 就算成功（无 `[DONE]` 也合法）。这种不对称要照抄。
6. **凭证永不落日志**：`auth.json` 内容不得写进日志、transcript、测试夹具。

