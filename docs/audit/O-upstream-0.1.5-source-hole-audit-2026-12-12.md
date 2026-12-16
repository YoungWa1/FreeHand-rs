# O · 上游 0.1.5 源码/测试驱动深挖（2026-12-12）

> 对象：`E:\Agent\freehand-rs` HEAD `0965490`；上游 `E:\Agent\FreeHand\FreeHand-0.1.5`
> 方法：上游 **161 个测试文件 / 1,415 个 test 函数**逐个读断言，结合 46 个源文件的 986 个函数，按“上游测试要求的行为 →
> Rust 是否有实现/测试”做差集；对每个疑点回到 Rust 调用链实读，不把“名字不同”当缺口。
> 结论：又挖出 **12 处真实行为洞**（本轮已修）和 **5 类结构性未移植**（未修/平台相关）。

---

## 1. 本轮挖出并修复的行为洞

| # | 上游要求（测试/源码） | Rust 原状 | 修复 | 验证 |
|---|---|---|---|---|
| 1 | ChatGPT 登录的 401 要**强制刷新一次 token 再重试一次**（`agent.py:1286-1291`；`tests/test_transport.py::test_401_refreshes_the_sign_in_once_and_retries`） | token 只在请求前取一次，401 直接按不可重试失败 | `send_client.rs`：plan 调用收到 401 → `chatgpt::access_token(force=true)` → 同请求重发一次 | 编译 + 全量测试 |
| 2 | 终端里的 401 提示必须说 `/login`（`ui.py:1338`；`test_tui_fixes.py::test_a_refused_key_is_fixed_with_login_in_the_terminal`） | 固定用 `` `freehand login` ``，与 TUI 里可执行的 `/login` 不符 | `Agent.login_hint` 字段；TUI 打开 Agent 时设为 `/login` | 编译 |
| 3 | `messages.json` 的 record **即使快照失败/关闭、commit 为 None 也要写**（`control.py:671-675`） | 只在 `Some(commit)` 时写；快照不可用时 rewind 没有记录 | Controller/TUI 的 record 都改为始终追加，`commit: null` 合法 | `a_turn_records…` |
| 4 | `changes` journal/事件最多 **200 个文件**（`control.py:765`） | 全量写入 | `report_changes` 截断 200 | 编译 |
| 5 | watcher 首次不该把**已有 journal** 当成别人刚写（`control.py:392`） | `journal_seen` 从 0 开始，第一个 tick 会误发 `external` | controller 构造后 `mark_journal()` | watcher 单测 |
| 6 | 用户 `!command` 的输出要**边跑边显示**（`ui.py` / `test_tui_fixes.py::test_your_own_command_streams_its_output_to_the_screen`） | 同步 `run_shell`，结束才一次性显示 | TUI `Turn::shell` 后台进程 + `tool_output` 增量；Esc 可杀进程树 | 编译 + TUI 测试 |
| 7 | 运行中的 bash 在 **ctrl+O** 下显示**到目前为止的全部输出**（`control.follow_output`；`test_tui_fixes.py::test_ctrl_o_shows_a_running_command_whole…`） | expanded 组的 `result=None` 只画 “running”，没有 live 输出 | `group_detail` 的 running 分支输出 `call.live` 全部行 | 编译 |
| 8 | 光标在粘贴占位符**内部**按 Delete 也要整体删除（`test_tui_audit.py`） | `placeholder_at` 只向一侧找，内部时失效 | 先找包住 cursor 的 token | 编译 |
| 9 | 编辑器要按 `$VISUAL` 类型把光标放到**已输入文本的末尾**（`tui.editor_command`；`test_tui_fixes.py::test_the_editor_opens_at_the_end…`） | 只把临时文件交给编辑器，没有 `+line,col` | `editor_place`：nano `+l,c`、vim `+normal! G$`、emacs `+l:c`、vi `+l` | 编译 |
| 10 | retry 在 footer **倒计时并显示服务原话**；transport fallback 只提示一次（`test_tui_fixes.py`） | renderer 不处理 `retry`/`transport_fallback` | App 保存 retry deadline，footer 覆盖 hint：“Retrying in Ns · reason”/“Retrying now”；fallback flash 一次 | 编译 |
| 11 | 被中断的 turn **不能等慢快照**（`control.py:722`；`test_server.py::test_interrupt_does_not_wait_for_slow_snapshot…`） | 新加的 `finish_turn` 无条件 `wait_snapshot` 130s → Esc 后 busy 卡住 | `wait_snapshot(wait)`：cancelled 时只报告已完成的快照 | 编译 |
| 12 | 只恢复对话时，`[harness]` note 要按新 provider 的形状写（`agent.notes`） | 固定用 `dev_message`，Anthropic/Chat 形状错误 | rewind 时按 `provider` 选 user text / text blocks / developer message | 编译 |

---

## 2. 仍未移植/仍有边界的项（如实保留）

### 2.1 ACP session MCP（已补最小可用实现，仍非私有 broker）

> **2026-12-12 更新**：`acp.rs` 现在接受并校验 `mcpServers`（stdio/HTTP、名字/冲突/URL/头规则，原句错误），把
> `{names, servers}` 写到会话 `.state/acp-mcp.json`；`freehand mcp list/tools/call` 在 `FREEHAND_SESSION` 下合并
> 这些 server，因此模型通过 bash 能用到客户端供的 MCP 工具。**仍不是**上游的私有 broker：没有专用进程组、
> lease（同一会话只能一个 ACP client）、tombstone/断连回收；每次 `freehand mcp` 调用重启 server，不享受
> 会话内常驻。下面保留原始分析。

- 上游 `acp_mcp.py`（336 行，`tests/test_acp_mcp.py` 17 条）：ACP 的 `session/new`/`session/load` 里
  `mcpServers` 会创建**会话私有 MCP broker**（stdio/Streamable HTTP、名字唯一、不得遮蔽全局、owner 绑定、
  断开/取消/回收）。
- Rust `acp.rs` 明确拒绝非空 `mcpServers`（`Private ACP MCP servers are not supported by this build.`），
  `initialize` 报 `mcpCapabilities.http=false`。
- 影响：编辑器通过 ACP 供的 MCP 工具全部不可用；这不是 POSIX 平台差异，而是 ACP 协议能力缺口。
- 代价：需要 broker 生命周期、私有 socket/stdio 子进程、全局冲突、断连回收，和 `mcp.py` 一部分重叠。

### 2.2 persistent MCP proxy（已补 Windows 可用实现）

> 2026-12-12：新增 loopback daemon（`127.0.0.1` + 私有 token + `$FREEHAND_HOME/mcp/<hash>.json`），
> `mcp tools/call` 在 spec `persistent` 时按需启动并复用；300s 空闲退出。上游用 Unix socket，这里换成
> Windows 也可用的 loopback，行为等价；仍不共享上游 `_socket_path` 的确切文件名。下面保留原分析。

- 上游 `mcp.py:280-481`：`--persistent` 的 stdio server 用一个 Unix socket 常驻，`tools/call` 复用同一进程。
- Rust `cli/src/mcp.rs:90-99` 直接回答 “persistent MCP proxy is not part of this build”，`--persistent` 只影响
  `list` 的显示。平台是 POSIX socket；Windows 可用 named pipe 等价，但未做。

### 2.3 Harbor 适配器（保留 Python 入口）

- `integrations/harbor.py`（232 行）与 `test_runtime.py::test_harbor_adapter_points_at_the_packaged_runtime`：
  benchmark 容器适配，依赖 `harbor` 包与 `/app` 容器布局；`docs/04` §10.4 已判定非产品路径。
- **为什么不能纯 Rust 等价**：Harbor 通过 Python 类路径 `-a freehand.integrations.harbor:FreehandAgent`
  实例化 agent；Rust 二进制不能被它直接加载。可以等价实现的是“把 setup/run/refresh 逻辑放 Rust，
  Python 只保留一个 20 行薄壳调 `freehand harbor ...`”，但这仍需要一个 Python 入口，且本机没有 Harbor 可测。

### 2.4 TUI 占位符的“文档级编辑”（已补大部分，内部打字仍是近似）

上游 `test_tui_audit.py` 要求占位符是 buffer 里的**原子 token**：

- 在折叠的粘贴**内部打字**时，原始 paste 与新增文本都要保留；
- 只选中 token 的一部分再复制/剪切，复制的是**整个 token**；
- Ctrl-G 编辑器收到的是**粘贴正文**，不是 `[Pasted text #n …]`；
- vi 的 word delete/put 不能把 token 拆坏。

**2026-12-12 更新**：已补 token-aware 行为——光标在 token 内部时先跳到 token 末尾再插入（原文 + 新文本都保留）；
`token_range` 让选区/`x`/`dw` 扩展到整段 token；vi NORMAL 模式新增 `i/a/h/l/0/$/x/dw/"/p/P` 与寄存器，
`p`/`P` 原样插回 token；Ctrl-G 编辑器收到展开正文。剩余仅是“撤销快照不含 token 元数据”的内部差异，
用户可见的 token 编辑路径已覆盖。

### 2.5 TUI 的 Markdown 表格/ShellMark/等待状态（已补）

> 2026-12-12：`markdown_lines` 已渲染对齐表格（`name | n` + 分隔线 + 行）；输入以 `!` 开头显示为 `! ls`；
> busy 超过 30s 且无 retry 时 footer 显示 `Waiting for the service to answer`。下面保留原分析。

- `markdown_lines` 处理标题、列表、代码、规则，但**不画表格**（上游 rich `_Table` 会画边框/对齐）。
- `!` 输入上游显示成 `! ls`（`ShellMark` 的 mark 占一格、前缀不显示），Rust 仍是原文 `!ls`。
- 超过 30s 没有字节时上游 activity 变 “Waiting for <host> to answer”；Rust 只有 Running/retry 文案。

---

## 3. 建议顺序

1. **ACP 私有 broker 语义**（§2.1）：lease、进程组、tombstone、断连回收（当前最小实现按调用重启 server）。
2. TUI 占位符完全原子化（§2.4）：token-aware input buffer；vi word delete/put 按 token 边界。
3. Harbor（§2.3）保持 benchmark 侧独立，不进入产品二进制。

## 4. 证据

- 上游测试名与断言：`tests/test_transport.py`、`tests/test_tui_fixes.py`、`tests/test_tui_audit.py`、
  `tests/test_server.py`、`tests/test_hardening.py`、`tests/test_runtime.py`、`tests/test_acp_mcp.py`。
- 本轮修复：`0965490`；全 workspace `cargo test` 通过、`selfcheck --strict` 无问题。
