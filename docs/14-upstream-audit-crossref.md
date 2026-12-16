# 第三方审计交叉对照（zylbeyondlimits/freehand-rs · AUDIT_0_1_0）

来源：<https://github.com/zylbeyondlimits/freehand-rs> 的 `docs/AUDIT_0_1_0.md`（审计对象 `microsoft/FreeHand` 0.1.0→0.1.1，commit `b185820`，另附 GitHub issue #9/#11/#12/#15/#16/#19/#24）。该审计列出 **37 条缺陷**、6 个分类，每条都给了上游行号。

## 为什么需要这份对照

我们的台账（`docs/07-reconciliation.md`）是**Windows 视角**：记录的是"在 Windows 上必须改什么才能跑"。这份审计是**macOS/POSIX + 语义视角**：记录的是"上游本身哪里不对"。两者互补，但**立场相反**：

> 审计的建议是「修」，我们的原则是「模型可见内容逐字一致」。

因此每一条都必须先判定归属，不能照单全收。四类判定：

| 判定 | 含义 | 处理 |
|---|---|---|
| **复刻** | 上游行为就是契约，即使它是 bug | 按上游实现，并在台账记"已知缺陷，为对齐而保留" |
| **修·已修** | 我们已经改了，且理由充分 | 台账已有条目 |
| **修·可修** | 不属于模型可见内容，修了不影响对齐 | 直接修，记台账 |
| **N/A** | 仅 POSIX/macOS 或仅上游内部实现 | 不实现，记"不适用"及原因 |

## 逐条判定

### 1. 进程与 Shell（第 1–8 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 1 | macOS `bash -lc` 用 Bash 3.2、`path_helper` 打乱 PATH | **N/A**（Windows 用 Git Bash，已在 `wincompat.find_bash()` 处理解析顺序） | 台账 1；若 M9 支持 macOS 必须重做 |
| 2 | 立即 SIGKILL、无 SIGTERM 宽限、`wait()` 无超时 | **修·已修** | `wincompat.kill_tree()` 用 `taskkill /F /T`；Rust 侧 M3 要按"SIGTERM→宽限→强杀"重做（Windows 无 SIGTERM，用 `GenerateConsoleCtrlEvent` 或直接强杀并记录） |
| 3 | `!command` 后台子进程挂住、输出无界 | **复刻→待 M3 决策** | 属模型可见输出，先复刻；若挂死影响可用性，需显式改判 |
| 4 | `tool_bash` TOCTOU、UTF-8 截断、NUL 泄漏、静默 mkdir | **复刻→待 M3 决策** | 输出给模型，截断口径必须逐字一致；NUL 属数据损坏，可单独修 |
| 5 | hooks 泄漏孙进程、阻塞 Ctrl-C、每次重读配置 | **N/A**（hooks 在 M8） | 到时按"进程组 + 取消令牌"实现 |
| 6 | headless 时 workdir 取 `/app`、丢了 hooks 与 JSON 结果 | **N/A**（headless 在 M4） | 到时注意顺序：先 `load_config()` 再取 workdir |
| 7 | export 与 TUI tail 无界读大文件 | **N/A**（M8） |  |
| 8 | 布尔被当作整数接受（`timeout_s` 等） | **复刻** | 上游 `invalid_arguments` 明确接受 bool 形式的 `timeout_s`，我们已按上游实现（`tools.rs` 含该分支） |

### 2. transcript 自编辑与恢复（第 9–15 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 9 | `.tmp` 固定名 + 无 fsync、多处直接 `write_text` | **修·可修** | 不影响模型可见字节；M3 用"同目录临时文件 + fsync + rename" |
| 10 | HTTP 400 回滚会吞掉用户新消息与已完成轮次 | **复刻**（错误码集合可扩） | 回滚语义影响 transcript 字节，必须一致；`422` 是否纳入需按上游确认后决定 |
| 11 | `load_state()` 拒绝裸数组、`last_good.json` 损坏即崩 | **修·可修** | 崩溃不是契约；接受两种形态、损坏时降级 |
| 12 | 坏 JSON 编辑把 `transcript_sha` 同步成坏字节 | **复刻→待确认** | sha 属可观测值；需读源码确认是否为有意行为再定 |
| 13 | 内部重试也烧 `turn` 与 `max_turns` | **复刻** | 计数进状态行与 `meta.json`，属模型可见 |
| 14 | 中途崩溃丢失已执行工具输出 | **修·可修** | 每次工具完成后落盘，不改可见内容 |
| 15 | calltrace 截断行重哈希、CJK 压缩低估 6–8 倍 | **混合**：`calltrace` 修（截断行校验）；CJK 估算**复刻** | 估算值进上下文计量，属可见；`calltrace` 属内部 |

### 3. provider / 流 / 网关 / 重试（第 16–20 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 16 | 429 在部分 provider 不重试、退避无上限 | **复刻**（我们已按上游 18 条码表 + 两道闸门实现） | 台账 69。是否放宽上限是产品决策，不是移植决策 |
| 17 | 本地/兼容网关七连坑（`tools: []`、连续 user、`stream_options` 422、tool_call 合并、`finish_reason:error` 等） | **复刻** | 请求字节即契约；`tools: []` 已核实与上游一致（`providers.py:877`） |
| 18 | Anthropic 强制 beta/eager/128k、`tool_result` 分条、client 重建、`request_extra` 只在 Chat | **复刻** | 我们已按源码实现（含 `request_extra` 仅 Chat 合并，已用测试钉死） |
| 19 | WS 死锁、TLS 泄漏、userinfo 进 Host、链式 usage 丢失 | **修·可修**（M2 未引入真实 WS 库；M3 迁移时按审计建议做） | 台账 68/待补 |
| 20 | SSE 未剥 BOM、不校验 `Content-Type`、`gateway_route` 大小写、`--effort none` 等 | **混合**：Content-Type 修；**BOM 于 2026-12-15 拍板回退为对齐上游（不剥）**；路由与 CLI 标志**复刻** | 见下"已采纳" |

### 4. TUI / CLI / macOS 终端（第 21–28 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 21–24 | OSC 11 卡 200ms、30–60FPS 空转、SIGWINCH O(N²)、退出还原不净 | **N/A**（macOS/POSIX 终端；M5 若做 Windows 终端需重做一套） | 与台账 60 的 `__terminal__` 判定同源 |
| 25 | `/context` 在 raw 模式下直接起 `$EDITOR` | **N/A**（同上） |  |
| 26 | slash 命令对 Tab/换行参数处理不一致 | **复刻**（用户可见文案与解析） | M5 |
| 27 | macOS 剪贴板/Unicode 宽度/Vi 模式 | **N/A**（Windows 另有一套） |  |
| 28 | `@` 扫描同步卡 UI、Markdown 围栏、`!cmd` 队列错位 | **N/A 部分**：`@` 扫描性能可修，Markdown 解析**复刻** | M5 |

### 5. session / 并发 / 快照 / hooks / MCP（第 29–34 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 29 | CLI 从不调 `Snapshots.finish()` | **N/A**（M8） | 要注意，否则冲突检测与 undo 坏 |
| 30 | 快照膨胀、`alternates` 脆弱 | **N/A**（M8） |  |
| 31 | rewind/图片映射错位、`interrupted()` 无锁 | **N/A**（M8） |  |
| 32 | 跨进程锁竞争、`auth.json` 无锁 | **修·可修** | 已是 M4 的验收项；Windows 用文件锁替代 `fcntl`（我们已在 `session.trash` 做过一次） |
| 33 | sessions 列表 O(N×transcript)、`/tmp` 符号链接、`auto_title` 失控 | **修复建议采纳** | `session.json` 存标题与首条预览属性能项，不改可见内容 |
| 34 | MCP 进程泄漏、SSE 挂起、daemon 竞态 | **N/A**（M8） |  |

### 6. 打包与解耦（第 35–37 条）

| # | 要点 | 判定 | 我们的依据 / 动作 |
|---|---|---|---|
| 35 | 启动慢、Python 依赖重 → 原生二进制 | **正是我们的目标** | Phase 0 已用冻结 sidecar 过渡；M3 后由 Rust 接管 |
| 36 | CLI 与 Web/Electron 解耦、保留未知 JSON 键 | **采纳** | 我们的 workspace 已按 crate 分层；`preserve_order` + 未知键保留是硬要求 |
| 37 | CLI 功能对照清单（14 子命令、22 slash 命令） | **与我们的 239 条要求对齐** | 可作为 M4/M5 的检查表副本来交叉验证遗漏 |

## 已采纳的具体改动

| 项 | 状态 |
|---|---|
| **SSE 剥 UTF-8 BOM**（第 20 条） | ~~已修~~ **2026-12-15 撤销**：用户拍板严格对齐上游——`sse.rs::parse_lines` 不再剥 BOM（BOM 流的首字段名成为 `\ufeffevent` 被忽略，与上游同为丢首事件）；`parity_modelcalls.py` 达到 **45/45、0 登记差异、0 未解释**，登记项已删除；见 `docs/18` L-36 |
| 原子写 + fsync（第 9 条） | 排入 M3 |
| 每次工具后落盘（第 14 条） | 排入 M3 |
| `session.json` 存标题/预览（第 33 条） | 排入 M4 |

## 明确不采纳的原因

审计把 37 条都当作"必须修"，但我们的验收基准是**上游行为本身**。若照单全收：

- `A-M1`/`A-M2` 的逐字节对账会立即失败；
- "模型可见内容一致"这一最高优先级要求会被破坏；
- 用户升级后看到的 transcript、状态行、错误文案都会与官方版本不同。

正确做法是：**先复刻，再单独决策是否偏离**，并把每次偏离写进台账（目前已有 62/64/67 等条目）。凡是"复刻但已知是 bug"的，台账注明"为对齐保留"，便于将来一次性升级。
