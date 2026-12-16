# B · server 域逐文件审查（2026-12-09）

> **0.1.4 复核更正（2026-12-10）**：鉴权已改为 `Authorization: Bearer` + `/api/ticket`（30 分钟、路径限定），没有 cookie/303；静态资源在 Host 检查后、鉴权前直接服务；全站路由 **57（30 GET + 27 POST）**，静态 **24**。本文正文的“50 路径/55 路由/鉴权一致”只适用于 0.1.3。

范围：上游 `server.py`、`control.py`；Rust `crates/freehand-server`（`server.rs`、`hub.rs`、`control.rs`、
`http/*`、`sse.rs`、`serve.rs`、`static.rs`、`pty.rs`、`html_preview.rs`）。

方法：先按上游 `Handler.get/post` 的分发链逐条对照 Rust 路由表，再对 `Hub`、`Controller` 的每个
对外方法读实现。路由面当前注册 **50 个不同路径模板**（`grep -rhoE '"/api/[^"]*"' server.rs http/routes_*.rs`，
剔除文档/错误文案后），上游 0.1.3 的分发表按方法计为 55 条（29 GET / 26 POST），与 `docs/03` 口径一致。

## 文件级结论

| 上游文件 | Rust 对应 | 结论 |
|---|---|---|
| `server.py` 鉴权/静态/文件/SSE | `http/auth.rs`、`static.rs`、`http/routes_files.rs`、`sse.rs` | 一致；`AllowedGet/AllowedPost` 提取器把鉴权放在读 body 之前。 |
| `server.py` GET 分发（`846-1005`） | `server.rs:50-137` | 路径与方法齐全。 |
| `server.py` POST 分发（`1060-1240`） | `server.rs` + `routes_{session,actions,misc,terminal,extras,rewind}.rs` | 齐全，但 **worktree 创建仍是 501：B-P1-1**。 |
| `server.py` `Hub`（`266-700`） | `hub.rs` | 主体一致；**新建会话手写复刻 `session.create` 且漏写 `prompt.md`：B-P0-1**。 |
| `control.py` `Controller` | `control.rs` | 主体一致；journal watcher / steer 两处“刻意缺席”注释已部分过期（见 A-P1-1）。 |
| `control.py` 事件/回放/状态 | `control.rs`、`sse.rs` | 一致；SSE 首帧、`Last-Event-ID`、ring buffer 都有测试。 |
| `server.py` `linked_file*` / `file_preview` | `routes_files.rs`、`routes_extras.rs` | 一致。 |
| `server.py` `html_preview` | `html_preview.rs` | 一致（0.1.3 新增）。 |
| `terminals.py` / `terminal_child.py` | `pty.rs` | 一致且扩展到 Windows ConPTY（上游在 `win32` 直接拒绝）。 |

## P0 缺陷

### B-P0-1 网页/桌面新建的会话不写 `prompt.md`，模型只收到一句兜底提示

- **上游**：`session.py:573-597` `create()` 在写 `session.json` 之前先写 `prompt.md`：

  ```python
  prompt = PROMPT.read_text(encoding="utf-8")
  prompt += DISPLAY_NOTE if web else ""
  (d / "prompt.md").write_text(prompt + (INTERACTIVE_NOTE if interactive else ""), encoding="utf-8")
  ```

  网页端经 `server.py:1003` → `Hub.create`（`server.py:621-644`）→ `session.create(..., web=True)`，
  因此每个网页会话都有 1152 字节模板 + Display Note + Interactive Note。

- **Rust**：`hub.rs:365-440` 的 `Hub::create` 手写复刻了 `session.create` 的一部分，只写
  `session.json` 与 `config.json`：

  ```rust
  let body = json!({ "id": sid, "cwd": workdir, "project": ..., "created": ..., "interactive": true });
  let config = ctl::new_config(&workdir, &settings, instructions);
  write_json(&freehand_session::paths::session_json(&dir), &body)?;
  write_json(&freehand_session::paths::config_json(&dir), &config)?;
  ```

  没有写 `prompt.md`。`Agent::start` 每次都从磁盘读它（`agent.rs:1115`），读不到就用一句兜底：

  ```rust
  let text = std::fs::read_to_string(dir.join("prompt.md"))
      .unwrap_or_else(|_| "You are a coding agent.\n".to_string())
  ```

  服务器侧确实会调用 `load_prompt`（`control.rs:2117`、`control.rs:2252`），所以这不是死代码：它读到的是
  那句兜底。CLI 的 `write_prompt` 存在（`headless.rs:1464-1469`），但 server 从不调用它。

- **差异**：网页/桌面新会话的 system prompt 从“完整 FreeHand 提示（transcript 可编辑、bash 工具、
  结束条件、图片语法、Display Note）”退化为 **一行**。`prompt.md` 文件本身也不存在，用户/工具无法查看或编辑。

- **用户影响**：网页与桌面端所有新会话的模型行为与 CLI/TUI 不一致：模型不知道 transcript 路径、不知道
  “不调用工具即结束回合”、不会按 Display Note 用 `![](path)` 展示图片；长会话的上下文管理与成本
  都会偏离上游。用 CLI 建的同目录会话没有这个问题，所以表现为“同一个模型，网页里就是不如终端听话”。

- **证据**：`hub.rs` 读码；`grep -rn 'prompt.md' crates/freehand-server/src` 只有 `control.rs` 的复制/读取，
  没有任何写入；现有 `tests/turn_engine.rs:908` 在 fixture 里自己写了 `prompt.md`，因此测试掩盖了该缺陷。

- **建议**：把 `prompt.md` 的三段文本收进 `freehand-core::prompt`（`TEMPLATE`、`DISPLAY_NOTE`、
  `INTERACTIVE_NOTE` 与 `session_prompt(web, interactive)`），CLI 与 server 共用；`Hub::create` 在写
  `config.json` 前写 `prompt.md`。加测试：`POST /api/sessions` 后断言 `prompt.md` 含
  “Your editable context” 与 `## Displaying images`，且不含兜底句。属实现缺陷，不是语言差异。

- **状态**：`未实现`（漏写文件）。

## P1 缺陷

### B-P1-1 `POST /api/sessions` 带 `worktree` 仍是 501，网页无法“在新 worktree 开会话”

- **上游**：`server.py:621-621` 的 `Hub.create` 在 `worktree and cwd` 时调用
  `gitflow.new_worktree(cwd, branch, base)`，再 `session.create(target, worktree={...})`，返回 200。
- **Rust**：`hub.rs:375-391` 直接拒绝：

  ```rust
  if worktree.map(|value| truthy_value(value)).unwrap_or(false) {
      return Err(RouteError::api_with(StatusCode::NOT_IMPLEMENTED,
          "Starting a session in a new worktree is not implemented yet (M8).", "unimplemented", json!({})));
  }
  ```

  根因是 `gitflow.new_worktree` / `branch_name` 没有移植（`crates/freehand-workbench/src/workbench/mod.rs`
  的 `flow` 模块有 `summary/commit_all/push/create_pr/merge_back`，唯独缺这两个）。
- **差异**：上游 200 + 新分支/新目录；Rust 501 `code:"unimplemented"`。
- **用户影响**：页面/桌面端发起“新会话 → 在新分支/worktree”直接报错；该功能完全不可用。
- **证据**：`hub.rs:380-388`；`grep -rn 'new_worktree' crates` 0 命中。
- **建议**：在 `flow` 补 `branch_name`/`new_worktree`（`git check-ref-format`、重名 409、`worktree add -b`、
  `~/.freehand/worktrees/<repo>/<branch>-<hex>`），`Hub::create` 改为先建 worktree 再按
  `project=cwd, worktree={branch,base}` 写 `session.json`；补 server 测试（成功后目录存在、`session.json`
  带 worktree、分支存在；重名 409）。
- **状态**：`未实现`。

## P2 缺陷

### B-P2-1 `unimplemented_paths()` 是过期清单，测试还在钉它

- **上游**：无对应（这是 Rust 的过渡产物）。
- **Rust**：`routes_session.rs:463-474` 列出 7 条“未实现”路径：model-icons 两条、`POST /api/mcp`、
  file-action、revert-files、undo、rewind。但前四条已在 `routes_misc.rs`/`routes_actions.rs` 实现，
  后三条在 `routes_rewind.rs` 实现。`tests/extras_routes.rs:698` 仍按这份清单断言“这些路径返回 501”，
  实际测的是另一套挂载（`misc::register`），与生产路由不一致。
- **用户影响**：无直接可见；维护者会被误导，回归测试可能钉住错误契约。
- **证据**：`grep -rn 'unimplemented_paths'` 只有定义、一个 `#[allow(dead_code)]` 包装和上述测试。
- **建议**：删除该函数与测试段，改为按 `server.rs` 实际路由做表驱动 404/501 断言；`routes_misc.rs:8`、
  `routes_terminal.rs:17` 的“server.rs keeps its 501 placeholders”注释一并删掉。
- **状态**：`仅文档/测试过期`。

### B-P2-2 `Hub::create` 与 `freehand-session::store::create_at` 是两套实现

- **上游**：只有 `session.create` 一套。
- **Rust**：CLI 走 `store::create_at`（`store.rs:647`），server 走 `hub.rs` 的手写 JSON。两套已经分叉：
  server 缺 `prompt.md`（B-P0-1）、缺 `worktree`、缺“项目从 hidden 列表恢复”
  （上游 `server.py:638-639` 的 `self.list_project(cwd, True)`）。
- **用户影响**：同类会话因创建入口不同而内容不同；以后每加一个 `session.json` 字段都要改两处。
- **证据**：`hub.rs:400-440` vs `store.rs:647-670`。
- **建议**：`Hub::create` 改为调用 `store::create_at`（带 `worktree`、`title`、`preview`），再写
  `prompt.md`/`config.json`；补“两份创建结果逐字节一致”的测试。
- **状态**：`双实现分叉`（与台账 #188 同类）。

### B-P2-3 `/api/workbench/terminal` 的 501 分支不可达，注释误导

- **Rust**：`routes_workbench.rs:254-266` 在 `action=="terminal" && data.action=="start"` 时返回 501，
  注释说“this build does not have the PTY table”。但 `routes_terminal.rs:46` 注册了静态路径
  `/api/workbench/terminal`，matchit 优先静态段，请求根本到不了这个分支；PTY 也已实现（`pty.rs`）。
- **用户影响**：无（死代码），但读码者会以为终端不可用。
- **证据**：`server.rs` 先注册 `:action`，随后 `terminal::register` 覆盖静态路径；`pty.rs` 全文。
- **建议**：删掉该分支与注释；补一条路由优先级测试（`POST /api/workbench/terminal` 命中 `p_terminal`）。
- **状态**：`死代码/注释过期`。

### B-P2-4 `control.rs` 顶部“刻意缺席”清单过期

- **Rust**：`control.rs:15-21` 说“没有 `queue_message`/`take_pending` seam，所以 steer 只能排队”。
  实际上 `Agent` 已有 `queue_message`（`agent.rs:584`）与 `take_pending`（`agent.rs:596`）。缺的是
  WebSocket 发送端（A-P1-1），不是 seam 本身。
- **建议**：改写为准确表述，指向 A-P1-1。
- **状态**：`仅文档过期`。

## 复核结论

- 路由面没有发现整条缺失的 GET/POST（除 worktree 分支）。
- 最严重的用户可见缺陷是 B-P0-1：它不在路由表上，任何“路由全绿”的验收都测不到。

## 修复状态（2026-12-09 收尾）

- **B-P0-1（漏写 `prompt.md`）**：**已修**。三段文本收敛到 `freehand_core::prompt::{TEMPLATE, DISPLAY_NOTE,
  INTERACTIVE_NOTE, session_prompt}`；`Hub::create` 写 `session_prompt(true, true)`，CLI 的 `write_prompt` 改用同一
  函数（`web=false`）。回归：`session_routes` 断言网页新会话的 `prompt.md` 与 `session_prompt(true,true)` 逐字节相等；
  `freehand-core` 的 `session_prompt_appends_the_notes_in_upstream_order` 钉住顺序与首尾字节。
- **B-P1-1（worktree 501）**：**已修**。`flow::{branch_name,new_worktree,new_worktree_under}` 按上游顺序实现（校验、
  `check-ref-format`、重名 409、base、`worktree add -b`、slug+6 hex）；`Hub::create` 用注入的 home 建 worktree，并把
  `project`/`worktree{branch,base}` 写进 `session.json`。回归：`gitflow_worktree` 3 条 + `session_routes` 的
  `create_in_a_worktree_names_the_branch_and_moves_the_session_there`。
- **B-P1-2（新发现，`!command` 的 `share` 不生效）**：**已修**。上游 `control.py:823-827` 把共享命令变成
  `I ran this command myself: …` 的 user-context 项；Rust 之前只把 `"shared"` 字段置真，输出从未进入 transcript。
  新增 `Agent::add_user_context` 与 `Controller::share_with_model`，`p_shell` 在 `share` 时调用。回归：`terminal_routes`
  断言 transcript 含命令与输出、journal 为 `context_only`，且 `share:false` 不增加条目。忙碌时因 worker 持有 `Agent`，
  退化为“下一轮的消息”（`docs/18` L-21）。
- **B-P2-1（过期 501 清单）**：**已清理**。删除 `unimplemented_paths`/lookup 与钉住它的测试，删除 `routes_session`
  的 501 helpers；`nothing_answers_501_any_more` 保留。
- **B-P2-2（`Hub::create` 双实现）**：**部分**。`prompt.md` 与 worktree 已补齐，但仍手写 `session.json`/`config.json`；
  合并到 `store::create_at` 留待后续（改动面涉及 `title`/`preview`）。
- **B-P2-3（不可达的 terminal 501）**：**已删**。
- **B-P2-4（control 顶部注释）**：**已改**，指向 A-P1-1。
- 回归：`cargo test -p freehand-server` 全绿（279 条）。
