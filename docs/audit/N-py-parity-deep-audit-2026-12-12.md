# N · Python 运行时深度等价审查（架构 / 功能 / 函数三层）

> 对象：`E:\Agent\freehand-rs` HEAD `3997e75`（2026-12-12）
> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5`
> 方法：
> 1. 从上游 AST 反向盘点 **986 个函数/方法**，按模块列出 Rust 无同名落点的函数，再逐个读调用链排除“改名等价”；
> 2. 对照 CLI 参数、HTTP 路由、设置键、SSE 事件名（尤其 `web/app.js` 已实现、后端是否真的发出）；
> 3. 读取本机真实桌面会话的产物（journal、messages.json、snapshots）验证“代码里有没有调用”，而不是只看测试；
> 4. 只读，未修改代码。
>
> 结论：M 报告里的 5+9 项已关闭，但仍有 **1 组 P0 生命周期缺口、4 项 P1 功能缺口、若干 P2 函数/交互差异**。
> 最严重的问题不是“少了一个函数”，而是 **快照/消息/变更这条会话生命周期在真实 turn 中没有走完**：`/undo`、
> rewind 的文件恢复、每轮 changes 在真实会话里都会退化。

---

## 1. P0 · 快照与消息生命周期没有走完（Web 与 TUI 都受影响）

上游 `Controller.turn`（`control.py:664-748`）和 TUI `Interactive.send`（`ui.py:1982-2050`）共用同一套三步：

1. **开始时**：`snaps.checkpoint_async(label, record)`；`record(commit)` 在快照完成时把
   `{"items", "commit", "text", "time"}` 追加到 `messages.json`（`control.py:671-675`、`ui.py:1989-1993`）。
2. **快照完成前**：`self._last_snap = ready`；`undo`/`rewind`/`diff` 先 `_wait_snapshot()`（`ui.py:1489`、
   `control.py:796-799`）。
3. **turn 结束**：`report_changes(commit)` → `snaps.diff(commit, max_chars=0)` → `snaps.finish(commit, to)`，
   有文件时 `journal("changes", ...)` 并 `emit({"type":"changes", ...})`（`control.py:722,738,744,755-766`）。
   TUI 侧对应 `finish_snapshot()`（`ui.py:2233-2240`）。

Rust 现状：

| 缺失 | 证据 | 用户影响 |
|---|---|---|
| **没有写 `messages.json`** | `control.rs:2423-2426` 和 `live.rs:1654-1675` 都只 `checkpoint()`；全仓库没有任何 `write_messages` 调用发生在发送路径（`write_messages` 只在 rewind/fork 中，`control.rs:1921,2086`） | `rewind` 的 `record` 永远不是本轮消息：`record=None` → `commit=None` → 文件恢复为空；rewind picker 的时间/记录对不上 |
| **没有记录 turn end** | 全仓库没有 `snapshots::finish` 调用；`undo(require_end=true)` 在 `snapshots.rs:1142-1146` 必然报 “This checkpoint has no recorded turn end…” | 每个真实 turn 之后 `/undo` 都拒绝；`rewind-preview` 的文件部分也拒绝 |
| **没有 `changes` journal/事件** | 真实会话 `20261212-090706-0bf95b` 的 `log/journal.jsonl`：553 `model_call`、553 `tool_call`、**0 `changes`**；`app.js:1840` 的 `changes` 分支没有生产者 | 网页对话里不出现 “N files changed” 卡片；导出的 history 也没有每轮变更；`/api/sessions/:sid/rewind` 的 `changes` 依赖 `record.commit`，同样为空 |
| **没有 `_wait_snapshot`** | `Controller` 不保存 `_last_snap`；`tools_gate` 只保护 `bash`，不保护 `undo/rewind/diff` | 快照很慢时，undo/rewind 可能在快照完成前读取 entries，拿到半套状态 |

**这一组不是 0.1.5 的新行为，而是 Python 的正常会话生命周期；修它需要把 `record` 回调、
`messages.json`、`report_changes`/`finish_snapshot` 和 `_last_snap` 补进 `Controller` 与 TUI driver，而不是只改 snapshot crate。**

---

## 2. P1 · 实时输出与跨进程事件

### 2.1 `tool_output` 没有生产者

上游 `Controller.follow_output`（`control.py:472-516`）在 `tool_start` 为 bash 时启动线程，按 `TAIL_EVERY_S`
读取 `log/outputs/<newest>`，跳过首行 `$ command` 后持续 `emit({"type":"tool_output","delta":...})`，直到
`tool_end` 或 `OUTPUT_MAX`。

- Rust：`turn.rs` 只发 `tool_start`/`tool_end`；`control.rs` 的 `observed_event` 也只转发这几类。
- 网页 **已经实现**处理：`app.js:1787-1796` 会累加 `view.tool.live` 并滚动；TUI renderer 没有
  `tool_output` 分支。
- 影响：长 `cargo test` / `npm install` 在网页和终端里都只显示 “Running…”，要等结束才出现输出；上游是
  “边跑边看”。

### 2.2 `changes` 事件没有生产者

同 §1；`app.js:1840-1845` 的 `filesChip` 已就绪，后端不发。

### 2.3 跨进程 watcher 缺席

上游 `Controller.watch`（`control.py:392-422`）轮询 journal，另一个 Freehand 进程写会话时发出
`{"type":"external", state, history, done}`；网页 `app.js:1846` 已处理。Rust `control.rs:17` 明确写
“deliberately absent”，`suggest` 的 `elsewhere` 恒为 false。影响：TUI/headless 与网页同时打开同一会话时，
网页不会自动刷新；两个窗口对“谁在跑 turn”的判断也不完整。属于有意缺席，但与 Python 的正常状态不同。

---

## 3. P1 · TUI 交互功能仍缺

### 3.1 Esc Esc 的 rewind 是占位

上游 `ui.py:2147-2210` 的 `rewind()`：等快照 → 列出用户消息 → 选择“恢复代码/对话/两者” → 冲突时
`Overwrite those changes too?` → `restore_to` + `agent.items` 截断 + `journal("rewind", users=pick)` +
`save_messages` + 把消息放回输入。

Rust `app.rs:565-570`：

```rust
Action::Rewind => {
    self.input.clear();
    self.menu_dismissed = false;
    self.flash("Rewound");
    None
}
```

它只清空输入并显示 “Rewound”，**没有选择、没有恢复、没有 journal**。help 里写的 “esc esc rewind” 与实际不符。

### 3.2 `!command` / `!!command` 在 TUI 不可用

上游 `ui.py:1771-1776`：非字面量输入以 `!` 开头 → `self.shell()`，`!!` 为不共享。Rust
`commands.rs:112` 把以 `!` 开头的输入当作普通消息 `Input::Message`，直接发给模型；`freehand-tui` 的
`Session` trait 没有 shell 方法。网页有 `POST /api/sessions/:sid/shell`（`routes_terminal.rs`），终端没有。

### 3.3 `/model` 只列出内置目录，不列连接保存/服务发现的模型

上游 `ui.models()`（`ui.py:3023-3046`）：优先 `connections.saved_models(cfg)`，否则用进程缓存/当场
`list_models`，并 `warm_models` 在启动/打开时后台拉取。Rust `LiveSession::models()`（`live.rs:273-276`）
只 `catalog::ensure_slugs`（随包的 models.dev 目录）。影响：TUI 的 `/model` 看不到服务实际提供但目录没有的
模型；`/effort` 的候选也来自同一目录；`models_stale`/`warm_models` 在 CLI 里没有调用者。

### 3.4 Ctrl+G 是占位

`app.rs:625-627` 直接 `flash("$EDITOR is not started by this build yet")`；上游 `InputArea.edit_in_editor`
（`tui.py`）会打开 `$VISUAL`/`$EDITOR` 编辑当前输入并写回。`/context` 的编辑器已实现，但输入行编辑没有。

### 3.5 主题：没有 OSC 11 查询，也没有动态订阅；且设置键不对

- 上游启动时 `style.detect` 会 `ask_background()` 发 `OSC 11;?`，`TerminalTheme.set_auto` 再用
  `?2031h`/`?996n` 订阅终端外观变化（`terminal_theme.py:81-101`）。
- Rust `theme.rs` 只能解析 `detect_with(..., reply)`，但 `live.rs:1917` 调用 `detect(None)`，没有查询；
  也没有 `2031/996` 的订阅。`auto` 在 Windows Terminal（无 `COLORFGBG`）实际永远落到 dark。
- `/theme` 的设置键：上游 `session.save_setting("theme", ...)`（`ui.py:2503`）；Rust 读写 `web_theme`
  （`live.rs:106,375`）。终端和网页主题因此互相串：终端 `/theme` 改的是网页主题，Python 终端存的 `theme`
  也不被 Rust 读取。
- `/vim` 同样：上游 `editor_mode = "vim"|"emacs"`（`ui.py:2516`）；Rust `save_setting("vim", bool)`
  （`live.rs:384`）且只读 `"vim"`。两个运行时无法共享这项设置。

### 3.6 欢迎 banner / logo / slogan 没有移植

`E-ui-cli` 的 E-P2-3 仍成立：`brand.py` 的 `mark`/`slogan`/`banner` 在 Rust 中 `grep` 为 0；新会话没有
logo、版本、模型/登录/文件夹的欢迎段。`live.rs:1536` 的注释说“fresh session shows the welcome alone”，但实际
只有空日志。

### 3.7 输入编辑能力缺口（自绘输入 vs prompt_toolkit）

Rust 自绘 `input.rs` 已覆盖移动/历史/搜索/补全/粘贴图片，但没有 prompt_toolkit 默认绑定里的：

- 输入 undo/redo（`InputBuffer.undo/redo`，`tui.py:681-720`）；
- 单词级移动/删除（`Ctrl+W`、`Alt+B/F`、`Ctrl+Left/Right`）；
- 文本 cut/copy、输入框内选择（拖拽选区只覆盖日志）；
- 大段粘贴折叠为 `[Pasted text #N +M lines]`，发送时展开（`ui.py:1506-1509`），以及历史里的图片路径还原
  （`ui.py:1511-1517`）。

这些不是“渲染差异”，是终端用户的编辑手感差异。

### 3.8 长 turn 结束通知

上游 `ui.py:1971-1980`：turn >30s 后按 settings `notify=bell/system` 响铃或 macOS 通知。Rust 没有
`notify` 设置读取或发送。

---

## 4. P2 · 退出清理与 CLI 缓存

### 4.1 关闭服务器时不关终端/预览/控制器

上游 `server.py:1276-1284` 的 `close_workbench`：把每个 controller 标记 closed、取消 suggestions，再
`hub.workbench.close()`（关闭 PTY 与进程树）、`hub.html_previews.close()`。

Rust `pty.rs:411` 有 `close_all()`，但全仓库没有生产调用者（只有 `terminal_routes` 测试调用）。
`/api/shutdown`、idle 退出、Ctrl-C 都只停 axum，集成终端与 HTML 预览服务器可能成为孤儿进程。

### 4.2 `freehand models` / `check` 不写回 models.json

`diagnostics.rs` 顶部已承认：真实列表只打印，不调用 `session.refresh_models`；上游 `cmd_models`
（`cli.py:400-411`）会 `refresh_models(token, base)` / Anthropic 的 `refresh_models`，把 `context_window`
和 `efforts` 写进 `models.json`。影响：跑过 `freehand models` 后，`/status` 的 context window、`/model`
的 effort 候选仍可能用旧表。

### 4.3 语法高亮只是正则子集

`theme.rs:79-110` 只着色字符串、数字、行尾注释和 diff 标记；上游 `style.syntax_theme` 用 pygments 的
Keyword/Name.Function/Name.Class/Operator/String/Number/Error/Generic 等整套 token。代码块在 Rust 里
能读，但关键字、函数名、类型不会像 Python 那样着色。

---

## 5. 已核对为等价或平台差异（不列为缺陷）

- `pair_calls`/`strip_reasoning` 经 `Cleanup` 实现；`Agent.sync` 在 submit 前执行，跨进程覆盖已防住。
- `repair_tool_pairs`、refusal、compaction、progress、hooks、gitflow、limits、modelicons、workbench 37
  action、ACP 主体（含本轮补的帧上限/锁/回放）均已逐支核对。
- `acp_mcp.py`（session MCP）、`mcp.py` persistent socket、`integrations/harbor.py`、POSIX pty/权限/
  进程组、Copilot 的 Python adapter 仍是平台/可选差异，`docs/18` 已登记。
- `doctor` 的 Rust 构建行、`check` 的本地服务 presets 拷贝是文档已写明的实现差异。

---

## 6. 建议修复顺序

1. **快照/消息生命周期**（§1）：先让一个真实 turn 产生 `messages.json`、`end` 和 `changes`，这是
   `/undo`、rewind、changes 卡片的共同前提。
2. **`tool_output`**（§2.1）：`follow_output` 线程 + `observed_event` 转发 + TUI renderer 分支。
3. **TUI rewind**（§3.1）与 **TUI `!`**（§3.2）：前者依赖 §1，后者可直接复用 server 的 `run_shell` 语义。
4. **TUI model discovery/warm**（§3.3）与设置键修正（§3.5）。
5. **退出清理**（§4.1）、**banner/Ctrl+G/编辑键**（§3.6-3.8）、**models 缓存**（§4.2）。
6. §2.3 external watcher 需要单独设计（线程/事件环），可按产品决定是否补。

每条修复都应配一条**真实 turn 端到端**用例：发一条会改文件的 bash → 断言 `messages.json` 有 commit、
snapshot entry 有 end、journal 有 `changes`、`/undo` 能恢复；这组用例目前不存在，也是这些缺口能长期
“测试全绿但真实退化”的原因。


---

## 7. 修复状态（2026-12-12，本轮）

| 项 | 实现 | 验证 |
|---|---|---|
| §1 `messages.json` / turn end / `changes` / `_wait_snapshot` | `Controller::start_tools_gate` 的 `record` 回调写 `messages.json` 并保存 commit；`wait_snapshot`；`report_changes` 在 `finish_turn` 里 diff+finish+journal+`changes` 事件；`undo`/`rewind` 先等快照。TUI `snapshot_gate` 同样写 messages，`finish_snapshot` 关闭 end | 新增 `a_turn_records_its_message_checkpoint_end_and_changes`（真实 Controller + git，断言 messages/end） |
| §2.1 `tool_output` | `Controller::OutputTail` 在 `tool_start` bash 时每 200 ms 读最新 `log/outputs` 文件并 emit 增量；TUI driver 同样 tail，renderer 在运行组下显示最后 4 行 | 编译 + 全 workspace；web `app.js` 既有 `tool_output` 分支现在有生产者 |
| §3.1 TUI rewind | `commands::rewind` 完整选择/冲突确认；`LiveSession::rewind_points/rewind_apply` 用 `messages.json`、`snapshots::changes/restore_to`、cut point、transcript/journal/messages 回写；Esc Esc 走 `/rewind` | 编译 + TUI 测试；行为由 `cut_point`/snapshots 测试覆盖 |
| §3.2 TUI `!`/`!!` | `Session::shell`；App submit 拦截 `!`；`LiveSession::shell` 用 `run_shell`，共享时写 user-context | 编译 + TUI 测试 |
| §3.3 模型列表 | `LiveSession::models` 先读 connection 保存列表，再按 `key_env`/登录取 token 做 `list_models`，失败才回退目录；`freehand models` 现在把发现的 slug 写回 `models.json` | 编译 + 全 workspace |
| §3.4 Ctrl+G | `Session::edit_input`；`LiveSession` 用 `$VISUAL/$EDITOR` 临时文件编辑并读回 | 编译 + TUI 测试 |
| §3.5 主题/Vim 设置键 | 终端读写 `theme`（不再误写 `web_theme`）；Vim 用 `editor_mode: "vim"|"emacs"`；启动检测仍是已有 `detect` | 设置布局测试已更新 |
| §3.6 banner | 新 `freehand-tui/src/brand.rs`（MARK/ALONG/光谱色）；`ScreenReset.banner` 在空会话重绘时打印 | 编译 + 全 workspace |
| §3.7 编辑键 | 新增 Ctrl-W、Ctrl-/Alt-方向词移动、Ctrl-_ 撤销/Ctrl-Y 重做；大段粘贴折叠为 `[Pasted text #n +m lines]`，发送时展开；占位符整体退格/删除（含 images/pastes 清理） | 编译 + TUI 测试 |
| §3.8 长 turn 通知 | `notify_turn`：>30 s 按 `notify=bell/system` 响铃或 macOS 通知 | 编译 |
| §4.1 退出清理 | `Hub::close_children`（controllers、suggestions、PTY、HTML 预览）；`serve_child` 退出时调用 | 编译 + server 测试 |
| §4.2 models 缓存 | `freehand models` 成功列表写回 `models.json` 的 `models`/`fetched` | 编译 |
| §4.3 语法高亮 | `theme::highlight` 扩展为字符串/数字/注释/diff + 关键字/类型/函数调用着色（跨 Rust/Python/JS/Go/Shell 的公共词表）；不是 pygments 的完整语言语法树 | 高亮单测 + 全 workspace |
| §2.3 external watcher | `Controller::watch_once` + `Hub::start_watch`：journal 大小/`locked_elsewhere` 变化时 emit `external`、同步 Agent；`serve_child` 启动 | `another_process_writing_the_journal_emits_external_once` |
| §3.5 动态主题订阅 | 进入全屏时发 `OSC 11;?` + `?2031h`/`?996n`；解析 OSC 11 回复与 `CSI ?997;1/2n`，实时切换 palette；退出 `?2031l` | `the_terminal_appearance_reply_and_change_are_read` |
| §3.7 输入框内选择/cut/copy | Shift+方向/Home/End 选区、反色高亮、Ctrl-C 复制（有选区时）、Ctrl-X 剪切、Ctrl-_/Ctrl-Y 撤销重做 | `selected_input_cells_are_reverse_videoed` |

N 报告的全部条目已实现；语法高亮仍是“公共词表着色”而非完整 pygments 词法分析器，这一点保留为已知范围差异。
