# C · session 域逐文件审查（2026-12-09）

> **0.1.4 复核更正（2026-12-10）**：`session.py` 1092 行、`inputs.py` 288 行；`inputs._image_file` 新增 Windows 绝对路径与 WSL `wslpath` 分支；`USER_SETTINGS` 21 项、`PROVIDER_SETTINGS` 9 项；`first_user_text` 已有空串保护。

范围：上游 `session.py`、`inputs.py`、`export.py`、`snapshots.py`、`meter.py`、`stats.py`、`limits.py`、
`suggestions.py`、`modelmetadata.py`、`runtime/calltrace.py`；Rust `crates/freehand-session`、
`crates/freehand-workbench`（导出/快照/计量/限额）、`crates/freehand-core`（tokens/modelmetadata）。

方法：对上游每个顶层函数做符号级定位，再对“写盘/读盘/用户可见文案”的函数读实现；符号名一致但只在
注释里出现的，按“未实现”处理。

## 文件级结论

| 上游文件 | Rust 对应 | 结论 |
|---|---|---|
| `session.py`（58 个顶层函数） | `freehand-session/src/{store,config,settings,paths,models,presets,lock,console}.rs`、`freehand-server/src/control.rs` | 58/58 有对应实现。`fork`/`trash`/`auto_title`/`context_block`/`skills`/`trust`/`environment`/`project_files` 均在。 |
| `inputs.py` | `freehand-tui/src/{input,app,layout}.rs`、`freehand-session` | **部分**：`!command`、斜杠补全有；`@file`/图片路径补全没有（E-P1-1）。 |
| `export.py` | `freehand-workbench/src/export.rs` | 一致；HTML/Markdown 与图片落盘有夹具测试。 |
| `snapshots.py` | `freehand-workbench/src/snapshots.rs` | 一致；`store_for` 对应 `snapshots::begin`/`begin_under`。 |
| `meter.py` | `freehand-workbench/src/meter.rs` | 数据侧一致；TUI 的渐变/亮度选择未用（见 E）。 |
| `stats.py` | `freehand-cli/src/sessions.rs`（`freehand stats`） | 一致。 |
| `limits.py` | `freehand-workbench/src/limits.rs` | 一致（0.1.3 新增）。 |
| `suggestions.py` | `freehand-server/src/control.rs`（`Controller::suggest`） | 一致；独立模型调用、不进入会话 transcript。 |
| `modelmetadata.py` | `freehand-core/src/modelmetadata.rs` + `freehand-workbench/src/metadata.rs` | 一致（0.1.3 新增）。 |
| `runtime/calltrace.py` | `freehand-providers/src/calltrace.rs` | 一致；Python 录制的 trace 可 replay（`tests/replay.rs`）。 |
| `console.py` / `terminal_theme.py` | **无** | `console.py` 是 TUI 用的 rich 控制台封装，Rust 用自绘；`terminal_theme.py` 的 OSC 11 解析没有对应（E-P1-2）。 |

## P2 / 文档级缺陷

### C-P2-1 `DISPLAY_NOTE` 没有单一来源，server 完全没写它

- **上游**：`session.py:36-45` 定义 `DISPLAY_NOTE`（网页/桌面专用）与 `INTERACTIVE_NOTE`，
  `create(web=True, interactive=True)` 按顺序拼接。
- **Rust**：`freehand-cli/src/headless.rs:69` 有 `INTERACTIVE_NOTE` 的私有副本，`DISPLAY_NOTE` 全仓不存在；
  `write_prompt`（`headless.rs:1464`）只拼 Interactive Note，而且 server 根本没调用它。
- **差异**：即使补上 B-P0-1 的“写 `prompt.md`”，如果不加 Display Note，网页会话仍会缺少
  “用 `![说明](path)` 展示本地图片”的模型可见指令。
- **用户影响**：模型不会按网页端预期插入图片；图片功能看起来“有时好用有时不灵”。
- **证据**：`grep -rn 'DISPLAY_NOTE' crates` = 0；上游 `session.py:36-42`。
- **建议**：与 B-P0-1 同一处修复：`freehand_core::prompt::{DISPLAY_NOTE, INTERACTIVE_NOTE, session_prompt}`，
  CLI 与 server 都调用它；删除 `headless.rs` 的副本。属“双实现分叉”类，登记 `docs/18`。
- **状态**：`未实现`（与 B-P0-1 同一根因）。

### C-P2-2 `live.rs` 仍写“`--fork` 未实现”，实际已实现

- **上游**：`cli.py:679-682` 在 `--resume`/picker 之后 fork。
- **Rust**：`live.rs:1613-1616` 注释：

  ```rust
  /// * `--fork` is not implemented: `freehand-session` has no `fork` yet, and silently ignoring the flag would ...
  ```

  但同文件 `live.rs:1620-1638` 已经调用 `store::fork(&dir)`，`store.rs:711-760` 有完整实现与 6 条测试。
- **用户影响**：无（行为正确），但文档与代码互相打脸，审计/交接会被误导。
- **证据**：上述行号。
- **建议**：删掉该 bullet，改成“与上游一致：fork 后打开副本，原会话不动”。
- **状态**：`仅文档过期`。

### C-P2-3 `FREEHAND_LOCK` 不是缺口，是已裁决不实现

- **上游**：Windows 上 `fcntl = None`，不加锁；Unix 用 `flock`。
- **Rust**：`freehand-session/src/lock.rs` Unix 用 `flock`、Windows 无条件 `LockFileEx`（整文件固定区间），
  属**新增语义**；台账 41/182 已裁决“不提供 `FREEHAND_LOCK` 运行期开关”。
- **用户影响**：Windows 上同会话被第二个窗口打开时会被拒绝，上游不会；这是有意的安全增强。
- **证据**：`docs/07-reconciliation.md:72,263`；`docs/06-impl-session.md:724-735`；
  `grep -rn FREEHAND_LOCK crates` = 0（符合裁决）。
- **建议**：不需要改代码；`docs/18` 保留“Windows 锁为 added semantics”的登记即可。
- **状态**：`已裁决的差异`（不是缺陷）。

### C-P2-4 `Hub::create` 与 `store::create_at` 双实现

见 B-P2-2。session 域的额外后果：`session.json` 的 `worktree`、`title`、`preview` 三个字段在网页入口
永远为空；上游 `create()` 也只写五个键，但 `worktree` 会在 `Hub.create` 里补，Rust 两条都没补。

- **建议**：`Hub::create` 复用 `store::create_at`，与 CLI 入口统一。
- **状态**：`双实现分叉`。

## 复核结论

- session 存储层本身没有发现“字段写错/读错”的问题：`store.rs` 的 23 条测试与 parity 夹具覆盖了
  `session.json`、`meta.json`、`transcript.json`、`messages.json` 的字节形状。
- 本域真正的用户可见缺口都来自“创建入口分叉”（C-P2-1/C-P2-4），而不是存储层。

## 修复状态（2026-12-09 收尾）

- **C-P2-1（`DISPLAY_NOTE` 无单一来源 / server 不写）**：**已修**，与 B-P0-1 同一处：`freehand-core::prompt` 提供三段
  文本与 `session_prompt`，CLI 与 server 共用。
- **C-P2-2（`--fork` 注释过期）**：**已改**，`live.rs` 现在说明 `store::fork` 已实现。
- **C-P2-3（`FREEHAND_LOCK`）**：仍为已裁决不实现，不改。
- **C-P2-4（创建入口分叉）**：`prompt.md`/worktree 已补齐；`store::create_at` 合并仍未做。
- 回归：`cargo test -p freehand-session -p freehand-core` 全绿。
