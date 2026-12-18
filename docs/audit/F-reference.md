# F · 参考项目 `zylbeyondlimits/freehand-rs` 源码级审查（2026-12-09）

- **本地快照**：`E:\Agent\freehand-rs-main`，提交 `7b0523e`（2026-12-03），MIT。
- **规模**：47 个源码文件，`src/` 16,046 行，`tests/` 3,886 行；`edition = 2024`，单二进制 `freehand 0.2.0`。
- **定位**：按论文重写的 **CLI + 自绘 ratatui TUI**，macOS-first；不是上游等价移植。
- **审查方法**：上游 0.1.4（当前基准）顶层符号 → 参考实现符号覆盖率；逐文件读关键路径，与 `UPSTREAM.lock`
  的源码逐段对照；只把“行为与上游一致”的部分列为可借鉴。

> **硬边界（需求方 2026-12-09 明确）**：`E:\Agent\freehand-rs-main` **只读、只借方法与问题意识，绝对不移植**。
> 本报告中的“可借鉴”一律指“阅读其结构后，回到上游 0.1.4 源码独立重写”，不是复制代码。参考项目与上游不一致时
> 以上游为准；任何成段相同代码都违反本仓库约定（`AGENTS.md`，并由 `selfcheck` 的 `reference-copy` 检查拦截）。


## 1. 三方模块对照

| 上游 0.1.4 | 参考项目 | 我们的端口 | 结论 |
|---|---|---|---|
| `runtime/agent.py` | `src/agent.rs`（1,120 行） | `freehand-agent`（turn/agent/bash/...） | 参考是重写；WS/steer 与 `_steered` 结构值得对照 |
| `runtime/providers.py` | `src/providers/{mod,responses,chat,anthropic,sse}.rs` | `freehand-providers` | **参考的 Responses WebSocket/steer 是最高价值部分** |
| `runtime/auth.py` | `src/auth.rs` | `freehand-cli/auth+oauth` | 参考覆盖较窄（无 Vertex/Bedrock/Azure） |
| `runtime/compaction.py` | `src/compaction.rs` | `freehand-agent/compaction.rs` | 参考较简化 |
| `session.py` | `src/session.rs` | `freehand-session` | 参考只覆盖 `~/.freehand` 常用布局 |
| `snapshots.py` | `src/snapshots.rs` | `freehand-workbench/snapshots.rs` | 参考停留在 0.1.3 语义，无 0.1.4 三方合并/冲突 |
| `mcp.py` | `src/mcp.rs` | `freehand-workbench/mcp.rs` | 参考无 0.1.4 的 alive/socket 归属修正 |
| `hooks.py` | `src/hooks.rs` | `freehand-agent/hooks.rs` | 参考用管道；我们的临时文件方案更贴近上游注释 |
| `inputs.py` | `src/tui/{file_index,input}.rs` | `freehand-tui/files.rs` | 参考只提供结构；匹配/排序我们以上游为准 |
| `style.py` | `src/tui/{theme,palette}.rs` | `freehand-tui/theme.rs` | 调色板数值同源；参考多了非阻塞探测 |
| `tui.py` | `src/tui/app.rs`（2,590 行） | `freehand-tui` | 参考是全屏应用，我们是日志式渲染，不能互换 |
| `cli.py` | `src/cli.rs`（1,086 行） | `freehand-cli` | 参考只实现一部分命令，缺 `web/status/models/check/trace/skills/doctor/gc/stats/update` 等 |
| `server.py` / `control.py` / `web/` | **无** | `freehand-server` | 参考没有 Web/桌面，无法参考 |
| `workbench.py` / `connections.py` / `limits.py` / `modelmetadata.py` / `modelicons.py` / `html_preview.py` | **无** | `freehand-workbench` / `freehand-server` | 参考完全没有这些面 |
| `acp.py` / `acp_mcp.py`（0.1.4 新增） | **无** | **无** | 参考早于 0.1.4 |

上表来自符号级扫描：上游 34 个 CLI 顶层函数里参考只命中约 11 个；`connection`/`workbench`/`server` 面基本为 0。
**它不能作为我们的 parity 基准，也不能用来证明“0.1.4 已对齐”。**

## 2. 可借鉴的部分（按价值排序）

### F-1 `providers/responses.rs` 的 WebSocket + mid-turn steering（高）

参考实现逐段对应 `providers.py:350-480`：

- `response.create` 前删 `stream`/`background`；
- `response.steer{previous_response_id,input}` 把忙碌时输入送进正在跑的 response；
- `response.steer.accepted`/`.failed` 维护 `pending`/`accepted`；
- `response.created` 时把上一段 `accepted` 作为 user 消息插回输出，并处理“id 还没到就收到 steer”的 `early`；
- 链式 response 的 usage 逐个记账，最后返回 `_steered` 让 agent 从 inbox 删除；
- 任何失败都把 `accepted+pending` 按原序推回 inbox（HTTPS 回退不丢消息）。

**这是 A-runtime A-P1-1（WebSocket/steer 生产未接线）的阅读地图。** 实现时回到 `providers.py:350-480`
逐段对照、独立重写；只借它的状态划分（pending/accepted/early）作为理解辅助，不复制其代码，也不复用其 provider 抽象。

### F-2 `tests/cache_affinity.rs` 的测试组织（中）

它用本地 TCP 捕获原始请求头与 body，覆盖 canonical session id、`session_id`/`x-session-id`、cache key、
三种 provider 的 `cache_control`。我们的端口已有这些行为（`send.rs:74-135`、`responses.rs:75-80`），
但测试面可以参考它补齐“请求头 + body 同时断言”的用例。

### F-3 TUI `file_index` / `theme` / `palette`（已采纳）

`file_index.rs` 的“独立索引模块 + 菜单接线”与 `theme.rs` 的“调色板 + 非阻塞探测”结构已用于
`freehand-tui/src/files.rs` 与 `theme.rs`；匹配/排序/文案按上游重写（见台账 194、`docs/18` L-22/L-23）。

### F-4 `docs/AUDIT_0_1_0.md` 的 37 点清单（中）

它审计 0.1.0/0.1.1 的进程、transcript、provider、TUI、session、打包问题。可作为我们漏项的交叉检查，
但每条必须回到 0.1.4 源码确认——其中一部分已被上游在 0.1.3/0.1.4 修掉。

## 3. 不可照搬的部分（参考实现自身的偏差）

| 位置 | 参考做法 | 上游 0.1.4 | 结论 |
|---|---|---|---|
| `tui/file_index.rs` | `contains(q)` 直接过滤，无 rank、无目录行、30 条上限 | `rank` 0–4、目录 `dir/`、`MAX_FILES=20000`、15s 刷新 | 我们按上游实现，未照搬 |
| `hooks.rs` | 管道 + `Child::wait`，无临时文件 | 临时文件避免后台进程拖住 EOF；`blocking` 只对 `pre_bash` | 我们的实现按上游 |
| `snapshots.rs` | 0.1.3 的整文件回滚 | 0.1.4 三方合并、冲突、`force`、`put_back`、大小写不敏感 worktree | 参考落后一个版本，不能参考 |
| `session.rs` | 只覆盖常用布局与命令 | 0.1.4 的 `model_invocation`、`mcp_names`、frozen `own_command` | 参考缺少 0.1.4 语义 |
| `cli.rs` | 子集命令 | 14 命令 + mcp 6 动作 + 0.1.4 `acp` | 参考 CLI 面不完整 |
| 整体 | 按论文“修缺陷”重写 | 逐字节/逐事件等价 | 参考的“改进”可能正是我们要避免的行为偏离 |

## 4. 采纳决定

1. **只借思路**：WebSocket/steer 的状态划分作为阅读地图（F-1），实现以上游为准独立重写；cache 测试组织（F-2）
   与 TUI 模块划分（F-3）同样只借结构，不复制代码。
2. **仅作交叉检查**：37 点清单（F-4），逐条回 0.1.4 源码。
3. **不采纳**：参考的 provider 抽象、TUI 全屏模型、hooks/快照/CLI 行为实现。
4. **许可**：MIT。本仓库目前是“按上游行为重写”，未复制其代码；若后续直接复制片段，必须在文件头注明来源与
   MIT 许可，并加 `NOTICE`。

## 5. 复核结论

参考项目对**传输层并发/steering**和**TUI 组织方式**有真实参考价值；但它是 0.1.3 时代、CLI-only、
按论文重写的实现，缺 server/web/desktop/workbench 与 0.1.4 的 ACP/安全改动。用它来“补思路”，
不用它来“定行为”。
