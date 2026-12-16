# E · ui / CLI / TUI 域逐文件审查（2026-12-09）

> **0.1.4 复核更正（2026-12-10）**：CLI 顶层命令为 **15**（多 `acp`），provider 为 **4**（多 Copilot）；Web 静态 **24**、路由 **57**。本文正文的“14 命令/24 文件/50 路径”是 0.1.3 口径。

范围：上游 `ui.py`、`web/`（24 文件）、`brand.py`、`style.py`、`modelicons.py`、`html_preview.py`、
`cli.py`、`tui.py`、`connections.py`、`runtime/auth.py`、`runtime/copilot.py`、`copilot_bridge.py`；
Rust `crates/freehand-server`（UI 面）、`desktop/`、`crates/freehand-cli`、`crates/freehand-tui`、
`crates/freehand-core`（auth/copilot/brand 相关）。

## 文件级结论

| 上游文件 | Rust 对应 | 结论 |
|---|---|---|
| `cli.py`（15 顶层命令 + mcp 6 动作） | `freehand-cli/src/main.rs` + `{auth,diagnostics,sessions,trace,skills,mcp,acp,web,update,live}.rs` | 命令/参数齐全；`--fork` 已实现（注释过期，E-P2-2）；`check` 的 encrypted reasoning 未移植（E-P2-1）。 |
| `tui.py` | `freehand-tui/src/{app,input,render,layout,log,ask,clipboard,commands}.rs` | 23 命令 + 3 别名、键位、流式、Markdown/高亮、图片粘贴都在；**`@file`/图片路径补全缺失：E-P1-1**。 |
| `ui.py`（55 函数） | 同上 + `freehand-cli/src/live.rs` | 展示层大部分有对应；`/theme` 只存值不生效（E-P1-2）。 |
| `web/`（24 文件） | `freehand-server/src/static.rs` + `web/MANIFEST.json` | **上游原样**（SHA256 全等），符合“前端零改动”决策。 |
| `brand.py` | **无** | `mark`/`slogan`/`banner` 未移植；CLI/TUI 不打印上游的 logo/标语（E-P2-3）。 |
| `style.py` | **无** | prompt_toolkit/rich 主题，Rust TUI 不用这套工具包；但其中的 OSC 11 背景探测语义应由 TUI 承担（E-P1-2）。 |
| `modelicons.py` | `server/src/http/routes_misc.rs`（`icons_index`/`icon_for`） | 一致：批量查询、`svg` 路由、索引回退空表。 |
| `html_preview.py` | `server/src/html_preview.rs` | 一致。 |
| `connections.py` | `freehand-cli/src/service.rs`、`freehand-server/src/http/routes_settings.rs` | 一致（0.1.3 的 `places`/`address`/`deployment`/`signin`）。 |
| `runtime/auth.py` | `freehand-cli/src/{auth,oauth}.rs` | 一致（PKCE、刷新、账号列表、Google ADC）。 |
| `runtime/copilot.py` | `freehand-core/src/copilot.rs`、`freehand-cli/src/copilot.rs` | 一致。 |
| `copilot_bridge.py` | `freehand-core/src/copilot.rs`（bridge 协议） | 一致。 |
| `inputs.py` | `freehand-tui/src/{input,app,layout}.rs` | **部分**：`!command`、图片粘贴、命令补全有；`@file`/图片路径补全没有。 |

## P1 缺陷

### E-P1-1 TUI 的 `@file` 与图片路径补全没有实现

- **上游**：`inputs.py:1-287`。`FileIndex` 建索引（忽略 `node_modules`/缓存目录/`.pyc`/`.DS_Store`），
  `InputCompleter` 在输入 `@` 时补全文件、在消息里识别图片路径，`tui.py:1511` 把
  `files=inputs.FileIndex(self.cwd)` 交给输入区。

- **Rust**：`app.rs:1159-1186` 的菜单只来自 `command_table()`：

  ```rust
  fn visible_menu(&self) -> Vec<(String, String)> {
      let table = command_table();
      Layout::suggest(&self.input, &table)
  }
  ```

  `complete()` 只替换成命令名。`grep -rn 'FileIndex\|find_images\|InputCompleter' crates` = 0。

- **差异**：输入 `@` 不弹文件列表；`Tab` 不能补全路径；消息里的图片路径不会被识别成附件
  （上游会把 `path.png` 变成 `image_path`，并在发送时读入）。

- **用户影响**：TUI 用户无法用 `@` 快速引用文件，也不能靠“在消息里写图片路径”附图；与 CLI/TUI
  文档里“@ 文件补全”的描述不符。

- **证据**：上述读码与 grep；上游 `inputs.py:100-180`。
- **建议**：在 `freehand-tui` 增加 `files.rs`（按 cwd 建索引、忽略规则、mtime 失效），`Layout::suggest`
  增加 `@` 前缀分支；`App` 保存 `FileIndex` 并在 Enter/Tab 时写入相对路径；发送前用
  `inputs::find_images` 的等价正则抽图片路径。加 golden/单元测试。
- **状态**：`未实现`。

### E-P1-2 `/theme` 只持久化，不改变任何渲染；OSC 11 背景探测缺失

- **上游**：`style.py:1-170` + `terminal_theme.py:1-123`。`/theme auto` 通过 OSC 11 询问终端背景色，
  解析 RGB 后选 dark/light 调色板；`ui.py` 把主题应用到 rich Console 与 prompt_toolkit style。

- **Rust**：`commands.rs:1788-1830` 的 `/theme` 写入设置；`live.rs:292-295`：

  ```rust
  fn set_theme(&mut self, name: &str) {
      self.shared().theme = name.to_string();
      save_setting("web_theme", Value::String(name.to_string()));
  }
  ```

  `grep -rn 'theme' crates/freehand-tui/src/{app,render,layout}.rs` 只命中 `Shared.theme` 的存取，
  渲染层从不读取；全仓无 `terminal_theme`/OSC 11 解析（`grep -rn '\x1b]11' crates` = 0）。

- **差异**：主题值被保存、下次启动读回，但界面颜色不变；“auto”也不会探测终端背景。
- **用户影响**：浅色终端里选 `/theme light` 没有任何效果；用户会认为命令失效。深色/浅色两套配色在
  Rust TUI 里实际不存在。
- **证据**：上述 grep；上游 `style.py:70-120`、`terminal_theme.py:40-90`。
- **建议**：短期：让 `/theme` 的回复如实说明“当前构建只有一套配色”，或隐藏该命令；完整：在 `render.rs`
  引入语义色（正文/弱化/强调/错误）并按 `Shared.theme` 与 OSC 11 结果选择，`auto` 在启动时发
  `ESC ]11;? ESC \` 并解析回复（超时 100ms 回落 dark）。加 light/dark golden。
- **状态**：`占位/未接线`。

## P2 缺陷

### E-P2-1 `freehand check` 的 encrypted reasoning 往返（与 A-P2-1 同一处）

- **Rust**：`diagnostics.rs:1069-1074` 固定输出 “not implemented in this build”。
- **用户影响**：ChatGPT 订阅用户的 `check` 永远有一行 ✗。
- **建议**：见 A-P2-1。
- **状态**：`未实现`。

### E-P2-2 `live.rs` 的 `--fork` 注释过期

见 C-P2-2。行为已实现，注释仍说没有 `fork`。

### E-P2-3 `brand.py` 未移植

- **上游**：`mark`（logo 的 ANSI 渐变）、`slogan`、`banner`；CLI 首次进入 TUI 时打印。
- **Rust**：`grep -rn 'slogan\|banner\|spectrum' crates` = 0；裸 `freehand` 直接进 TUI，没有 logo。
- **用户影响**：纯外观差异；脚本/截图对比会看出不同。
- **建议**：若要字节级对齐，按 `brand.py` 的 ANSI 序列移植到 `freehand-cli`；否则在 `docs/18` 登记为
  “有意省略的装饰输出”。
- **状态**：`未实现（外观）`。

### E-P2-4 文档仍写 TUI 用 ratatui + crossterm，实际是自绘

- **文档**：`docs/README.md` 的交付形态表写 “TUI | ratatui + crossterm”。
- **代码**：`crates/freehand-tui/Cargo.toml` 没有 ratatui/crossterm；渲染在 `render.rs`/`log.rs` 自绘，
  终端控制由 `freehand-cli/src/live.rs` 负责。
- **用户影响**：无；但选型/维护文档失真。
- **建议**：改文档为“自绘 ANSI + 原生控制台（Windows VT）”，或补上依赖（不推荐，现状可移植性更好）。
- **状态**：`仅文档过期`。

## 复核结论

- CLI 15 命令（0.1.4 含 `acp`）、TUI 23+3 命令、Web 50 路径、桌面 shim 的命令面都在，且大多有逐字节/逐事件测试。
- 本域的真缺口集中在**输入体验**（`@file` 补全）与**外观开关**（`/theme` 空转），两者都容易被
  “测试全绿”掩盖，因为测试不驱动真实键盘/终端。

## 修复状态（2026-12-09 收尾）

**E-P1-1（TUI `@file` 补全）**：**已修（2026-12-09）**。新增 `freehand-tui/src/files.rs`，逐条按上游
`inputs.FileIndex`/`InputCompleter`/`tui.py:889-909` 实现：git `ls-files -z -co --exclude-standard` 优先、回落
walk，`SKIP_DIRS`/`GENERATED`、20000 上限、15s 刷新、rank 0–4 排序、目录行 `dir/`、文件夹补全后菜单保持打开；
`App::visible_menu` 接 `@` 分支，`Session::files_root` 让 `/new`/`/resume` 后自动换索引。**同时补了**上游
`inputs.find_images`：消息里写/拖入的图片路径会被校验并作为附件（大小 `image_max_bytes`、格式 sniff、问题文案
原文）。测试：`files_menu` 4 条 + `files` 5 条。借鉴的是参考仓库“独立索引模块 + 菜单接线”的结构，匹配/排序/
目录行以上游为准。
- **E-P1-2（`/theme` 空转、无 OSC 11）**：**部分修复（2026-12-09）**。新增 `freehand-tui/src/theme.rs`：逐字节移植
  `style.PALETTES`、`background_theme`（OSC 11 亮度判定）与 `detect`（设置 → OSC 11 → `COLORFGBG` → dark），
  `/theme` 的取值集合由它提供，4 条单测覆盖调色板/亮度/优先级/回退。**仍缺颜色层**：`render.rs` 只产出纯文本，
  输出层只有 SGR 复位，调色板没有被消费；`/theme` 会保存并解析出 dark/light，但屏幕不会变色。该行为差异登记为
  `docs/18` L-23 与台账 194，不声称已对齐。
- **E-P2-1（encrypted reasoning 诊断）**：未修。
- **E-P2-2（`--fork` 注释）**：**已改**。
- **E-P2-3（brand 未移植）**：未修，属外观。
- **E-P2-4（文档写 ratatui/crossterm）**：**已改** `docs/README.md` 为“自绘 ANSI + 原生控制台”。
- 回归：`cargo test -p freehand-cli -p freehand-tui` 全绿（并行下 `four_entry_smoke` 的既有偶发已按台账 #186 处理）。
