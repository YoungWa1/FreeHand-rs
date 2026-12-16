# D · workbench 域逐文件审查（2026-12-09）

范围：上游 `workbench.py`、`mcp.py`、`gitflow.py`、`terminals.py`、`terminal_theme.py`、
`terminal_child.py`、`workbench_state.py`、`hooks.py`、`usercommands.py`、`daemon.py`、`integrations/`；
Rust `crates/freehand-workbench`、`crates/freehand-server`（pty/html_preview）、`crates/freehand-cli`
（mcp/daemon/usercommands）、`crates/freehand-core`（pty/process 相关）。

## 文件级结论

| 上游文件 | Rust 对应 | 结论 |
|---|---|---|
| `workbench.py`（GET 19 / POST 18 action） | `workbench/{get,post,mod}.rs` | action 表齐全；**`new_worktree` 缺失导致 worktree 会话 501：D-P1-1**。 |
| `mcp.py` | `workbench/src/mcp.rs`、`server/src/http/routes_misc.rs` | stdio/HTTP client、握手、tools/call 一致；`PersistentClient` 未移植，但上游只在 `AF_UNIX` 平台启用（Windows N/A，D-P2-3）。 |
| `gitflow.py`（14 函数） | `workbench/src/gitflow.rs` + `workbench/mod.rs::flow` | 12/14：`quick_action`、`summary`、`commit_all`、`push`、`create_pr`、`merge_back`、`web_url`、`default_branch`、`pull_request`、`forget_pull_request`、`main_worktree` 都在；**`branch_name`/`new_worktree` 缺失**。 |
| `terminals.py` | `server/src/pty.rs` | 一致且扩展到 Windows ConPTY；12 个上限、64 KB 粘贴、1 MB 回滚、字符计数都对。 |
| `terminal_child.py` | `server/src/pty.rs`（Windows 路径） | 等价：ConPTY + 作业对象。 |
| `terminal_theme.py` | **无** | OSC 11 / 997 / 2031 解析未移植；见 E-P1-2。 |
| `workbench_state.py` | `workbench/mod.rs`（`ui_state_read/patch`） | 一致；有 size 上限与原子写。 |
| `hooks.py` | **无** | 整个生命周期钩子功能缺失：D-P1-2。 |
| `usercommands.py` | `crates/freehand-cli/src/usercommands.rs` | 一致。 |
| `daemon.py` | `crates/freehand-cli/src/mcp.rs`（daemon 子命令） | 一致。 |
| `integrations/harbor.py` | **无** | 上游是给外部 `harbor` 包用的适配器；本仓库不打包 harbor，属可选集成（D-P2-4）。 |
| `html_preview.py` | `server/src/html_preview.rs` | 一致。 |

## P1 缺陷

### D-P1-1 `gitflow.branch_name` / `new_worktree` 缺失

- **上游**：`gitflow.py:184-206`：

  ```python
  def branch_name(raw):
      require(isinstance(raw, str) and raw.strip(), "Name the branch.")
      name = raw.strip()
      require(not name.startswith("-") and len(name) <= 200, "Invalid branch name.")
      return name

  def new_worktree(project, branch, base=""):
      root = git_root(project); branch = branch_name(branch)
      git(root, "check-ref-format", "--branch", branch)
      require(branch not in branches, f"A branch named {branch} already exists. Choose another name.", 409)
      ...
      target = parent / (slug(branch)[:60] + "-" + hex6)
      git(root, "worktree", "add", "-b", branch, str(target), *([base] if base else []), timeout=120)
  ```

- **Rust**：`flow` 模块（`workbench/mod.rs:1055-1400`）有其余 12 个函数，没有这两个；
  `grep -rn 'new_worktree\|branch_name' crates` = 0。`Hub::create` 因此只能对 `worktree` 返回 501。
- **用户影响**：页面/桌面的“在新 worktree 开会话”完全不可用（见 B-P1-1）。
- **证据**：上述 grep 与上游函数体。
- **建议**：按上游逐行实现，注意：`check-ref-format` 失败是 400 `workbench`；重名是 409；目录名
  `~/.freehand/worktrees/<repo>/<branch>-<6 hex>`；`worktree add` 超时 120s；返回 `resolve()` 后的路径。
  加测试：正常创建、非法名、重名、base 不存在。
- **状态**：`未实现`。

### D-P1-2 生命周期 hooks（`hooks.py`）整块缺失

- **上游**：`hooks.py:25-113`。四个事件 `on_session_start`、`pre_bash`、`post_bash`、`post_turn`；
  `pre_bash` 非零退出会**阻断命令**并把 stderr/stdout 作为拒绝原因交给模型；其余事件只观察。
  接线点：`control.py:203`（server）、`ui.py:1288`（TUI）、`ui.py:3196`（headless）、
  `agent.py:1509/1551`（bash 前后）、`control.py:736`/`ui.py:1988`（post_turn）。

- **Rust**：全仓 `grep -rn 'pre_bash\|post_bash\|post_turn\|on_session_start\|"hooks"' crates` = **0 命中**。
  `run_bash`（`turn.rs:1490`）的文档注释直接写 “minus the two hooks, whose injection points are in the
  control plane”，但 control plane 没有实现它们。`Agent`/`TurnCtx` 也没有 hook 字段。

- **用户影响**：用户在 `config.json` 里配置的 `hooks` 永远不会执行。依赖 `pre_bash` 做策略拦截的用户
  会以为“命令被检查过”，实际上没有——这是**安全相关的静默失效**。依赖 `post_turn` 做通知/审计的用户
  收不到任何事件。

- **证据**：上述 grep；`turn.rs:1490` 注释；上游 `agent.py:1509-1513`：

  ```python
  if self.pre_bash_hook:
      blocked = self.pre_bash_hook(cmd)
      if blocked:
          return f"bash: blocked by hook: {blocked}"
  ```

- **建议**：新增 `freehand-agent/src/hooks.rs`：`configured(event)`（字符串/对象/列表三种写法、1..120s 夹取、
  默认 15s）、`run_event`（临时文件而非管道，避免后台子进程拖住 EOF）、`Hooks::{pre_bash,post_bash,post_turn}`。
  `Agent` 增加 `hooks: Option<Arc<Hooks>>`，`TurnCtx` 增加两个回调；`run_bash` 在**参数校验之后、执行之前**
  调用 `pre_bash`（上游顺序），非零结果原样作为 tool 文本返回；执行后 `post_bash`。
  `Control`/CLI 在打开会话时 `attach`，并让 `post_turn` 在 turn 结束时触发。
- **状态**：`未实现`。

## P2 缺陷

### D-P2-1 `gitflow.rs` 文件头自称“worktrees 没移植”，与 `flow` 模块矛盾

- **Rust**：`gitflow.rs:5-8` 写 “the git commands that build that state (`summary`, `commit_all`, `push`,
  `create_pr`, worktrees, the pull-request cache) are **not** ported here”。这句在“本文件”范围内成立，
  但读者会理解成仓库没有这些函数；实际 `workbench/mod.rs::flow` 有 12 个。只有 `new_worktree` 是真缺。
- **建议**：改写为“本文件只放纯决策函数 `quick_action`；其余在 `workbench::flow`；`new_worktree` 待补”。
- **状态**：`仅文档过期`。

### D-P2-2 `workbench.parse_mcp` 落在 server 层

- **上游**：`workbench.py:159-180` `parse_mcp` 属于 workbench 模块，被 `server.py:1032` 调用。
- **Rust**：`routes_misc.rs` 自己实现了 `parse_mcp`（`routes_misc.rs:120` 起），`freehand-workbench` 里没有。
- **用户影响**：无；但同一个解析规则若在 CLI/TUI 的 MCP 配置里也要用，会出现第二份实现。
- **建议**：下沉到 `freehand-workbench::workbench::parse_mcp`，server 调用它。属分层差异。
- **状态**：`分层差异`。

### D-P2-3 `mcp.PersistentClient` 未移植，但 Windows 上本就不可用

- **上游**：`mcp.py:412-415` 只在 `spec["persistent"] and not url and hasattr(socket,"AF_UNIX")` 时启用；
  `serve_daemon` 在无 `AF_UNIX` 时 `return 1`。
- **Rust**：`mcp.rs` 每次 `Client::open` 起一个新进程。
- **用户影响**：Windows 用户无差异；若将来做 Unix 版，会每次冷启动 MCP server（慢，但不改变结果）。
- **建议**：登记 `docs/18` 为平台差异；Unix 目标再补。
- **状态**：`平台差异（Windows N/A）`。

### D-P2-4 `integrations/harbor.py` 未移植

- **上游**：把 FreeHand 适配成 `harbor` 包的一个 agent；`harbor` 不在依赖里，用户需自行
  `pip install harbor`。
- **Rust**：无对应。桌面/CLI/Web 都不加载它。
- **用户影响**：只有把 FreeHand 当 harbor 后端用的用户受影响；本产品形态不涉及。
- **建议**：在 `docs/18` 登记“可选集成未移植”，不列入修复。
- **状态**：`可选集成`。

## 复核结论

- workbench 的 action 表与数据契约是全仓覆盖最好的部分（19 GET / 18 POST，测试逐 action）。
- 两个真缺口都出在“**页面点了会失败**”的地方：新建 worktree（D-P1-1）与 hooks 静默不执行（D-P1-2）。

## 修复状态（2026-12-09 收尾）

- **D-P1-1（`branch_name`/`new_worktree`）**：**已修**，见 B-P1-1；`gitflow_worktree` 3 条测试（正常、重名 409、
  名称校验）钉住。
- **D-P1-2（hooks）**：**已修**。新增 `freehand-agent/src/hooks.rs`：字符串/对象/列表三种配置、1..120s 夹取、
  临时文件而非管道、超时杀进程树、stderr→stdout→exit 的拒绝原因、64 KiB/1000 字上限。接线：`Agent::attach_hooks`
  （server `set_settings_path`、CLI headless、CLI 交互）→ `TurnCtx::hooks` → `run_bash` 的 `pre_bash`/`post_bash`；
  `post_turn` 在 Controller 与 CLI 的 turn_end 之后。测试：4 条单测（配置解析、阻断、观察型不阻断、超时文案）。
- **D-P2-1（gitflow 头注释）**：**已改**。
- **D-P2-2/P2-3/P2-4**：分层/平台/可选集成，不修，登记在 `docs/18` L-17。
- 回归：`cargo test -p freehand-workbench -p freehand-agent` 全绿。
