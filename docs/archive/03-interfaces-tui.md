# FreeHand TUI → Rust（自绘 ANSI + 原生控制台）精确移植规格

> **0.1.4 实际落点**：`crates/freehand-tui` 不用 ratatui/crossterm；下文的 ratatui 段落是规格期目标结构，按“自绘 ANSI 层”理解。

> 只读源码调研产出。源码根：`E:\Agent\FreeHand\src\freehand`。
> 本文覆盖 `tui.py`(1737 行)、`ui.py`(3303 行)、`style.py`(170)、`terminal_theme.py`(123)、`terminals.py`(108)、`terminal_child.py`(17)，
> 以及被它们直接依赖、移植时必须一起实现的 `meter.py`(333)、`brand.py`(65)、`inputs.py`(288)、`usercommands.py`(106)。
> 所有行号均为该文件的真实行号。引用格式：`文件:起-止`。

## 0. 文件职责地图（先读这张再读后面）

| 文件 | 职责 | Rust 侧对应 |
|---|---|---|
| `tui.py` | 全屏/行内两种模式的**输入区**：ScreenLog（可滚动消息区）、LogConsole（rich 输出重定向+按宽度重绘）、InputArea（一个 prompt_toolkit `Application`/条消息）、picker（`select`/`confirm`/`ask`/`secret`/`wait`）、`fit`/`pad`/`cells` 等 cell 宽度原语 | `ui/input.rs`、`ui/log.rs`、`ui/picker.rs`、`ui/text.rs` |
| `ui.py` | **会话编排 + 渲染器**：`Renderer`（observer 消费者，所有消息/工具/Markdown 输出）、`Interactive`（主循环、斜杠命令、登录、会话切换、rewind）、`JsonEvents`（`-p --json`）、`run_headless` | `app/session.rs`、`app/render.rs`、`app/commands.rs`、`app/login.rs` |
| `style.py` | 双色调色板、rich `Theme`、pygments `ANSISyntaxTheme`、prompt_toolkit 样式类、OSC 11 背景探测、**CJK 断行 monkeypatch** | `ui/theme.rs`、`ui/wrap.rs` |
| `terminal_theme.py` | OSC 11 / mode 2031 终端外观回报的解析，且不吞掉按键 | `term/appearance.rs` |
| `terminals.py` / `terminal_child.py` | **与 TUI 无关**：`freehand web` 的浏览器内集成终端（POSIX PTY，`os.name != "posix"` 直接抛错 `terminals.py:20-21`） | 可先不移植；若要，用 `portable-pty` |
| `meter.py` | 上下文进度条、slam 动画（30fps 关键帧/60fps 绘制）、shimmer 光带、呼吸点 | `ui/meter.rs`（数值与曲线必须逐个照抄） |
| `brand.py` | 启动画面 logo（braille 点阵 + 光谱渐变 + 标语） | `ui/brand.rs` |
| `inputs.py` | `@` 文件索引、跨目录历史、`!command` 执行、剪贴板取图、图片路径识别 | `input/files.rs`、`input/history.rs`、`input/shell.rs` |

---

## 1. 界面结构、布局与刷新时机

### 1.1 两种运行模式（判定在 `ui.py:1201`）

```python
if console is None and sys.stdout.isatty() and sys.stdin.isatty():   # ui.py:1201
    self.log  = tui.ScreenLog(on_change=self.refresh)
    self.logc = tui.LogConsole(console, self.log)
```

| 模式 | 条件 | 关键差异 |
|---|---|---|
| **全屏 full_screen** | stdout 与 stdin 都是 TTY | 进入 alt screen `\x1b[?1049h`（`ui.py:1570-1572`）；所有输出写进 `ScreenLog` 而非终端；`Application(full_screen=True)`、`erase_when_done=False`（`tui.py:722-729`）；鼠标可选捕获；退出时把最后 `SCROLLBACK_LINES=5000` 行（`ui.py:84`）回放到终端 scrollback（`ui.py:1589-1598`） |
| **inline** | TTY 但不是全屏（`console` 被外部传入） | 普通 rich Console 直接写屏；`erase_when_done=True`；`patch_stdout(raw=True)` 包住主循环（`ui.py:1244`）；无 `ScreenLog`、无搜索滚动、无 ctrl+o 折叠展开 |
| **headless/管道** | 非 TTY | `console = Console(highlight=False)`（`ui.py:3251`），无输入区；`-p` 走 `run_headless`（`ui.py:3251`）；spinner 仅在 `stream.isatty()` 时才画（`ui.py:3251`） |

全屏模式下 `hold_screen()`（`tui.py:125-149`）**替换 renderer 的三个方法**，这是等价移植的硬约束：

- `renderer.render(app, layout, is_done=True)` → 只做 `cursor_goto(0,0)+flush`，不画「done」帧（done 帧会把光标移到屏幕下方，导致滚一行）。
- `renderer.reset()` → 永远不离开 alt screen（`leave_alternate_screen=False`）。
- `renderer.erase()` → `reset_attributes + cursor_goto(0,0) + erase_screen + reset`，**绝对定位**（resize 后 vt100 的相对移动会画歪）。

Rust 侧等价物：自己持有 `Terminal<CrosstermBackend>`，不要在每次 `read()`（每条消息）时退出/重建 alt screen；`clear()` 一律 `MoveTo(0,0)+Clear(All)`。

### 1.2 输入区布局（`tui.py:1216-1255`，自上而下）

`_layout()` 返回的 `HSplit`，在全屏时外层再包 `HSplit([log.window(), 输入区])`（`tui.py:722`）：

| # | 元素 | 高度 | 显示条件 | 内容 |
|---|---|---|---|---|
| L0 | **消息区** `log.window()` | 剩余全部 | 仅全屏 | `ScreenLog.view(height)`，`wrap_lines=False`（自己按 cell 宽切好） |
| L1 | **忙线** `FormattedTextControl` | 1 | 恒在（内容可变） | busy 时 `(" ┆")` styled `rule`，否则空 |
| L2 | **活动行** `host.activity()` | 自适应 + 1 行空 | `busy & ~staging` | 呼吸点 + shimmer 动作词 + 计时/token/esc 提示；bash 进行中再加命令行与 tail；排队消息 |
| L3 | **舞台** `_stage()` | `meter.STAGE_ROWS=4` | `staging`（slam 播放中） | 上下文编辑动画（sparks/label/bar/sparks） |
| L4 | **上分隔线** | 1 | 恒在 | `Window(char="─", style=rule)`；shell 模式换成 `class:rule.shell`（`tui.py:1238`） |
| L5 | **输入框** `input_window` | `Dimension(min=1,max=12)` | `~finding` | `BufferControl` + `AfterInput(placeholder)` + `ShellMark`；`wrap_lines=True`；`get_line_prefix` 首页 `› `（`accent.bold`），续页两空格；shell 模式下**不画** `› `（由 ShellMark 把 `!` 着色成 prompt） |
| L5' | **搜索框** `find_window` | 1 | `finding` | 前缀 `⌕ `(accent.bold) + `search: `(dim) |
| L6 | **下分隔线** | 1 | 恒在 | 同 L4 |
| L7 | **补全菜单** `_menu()` | 自适应 | `menu_visible()` | 最多 `MENU_ROWS=8` 行；选中行 ` ❯ ` + accent；描述列 |
| L8 | **帮助** `_help()` | 自适应 | `help and not menu` | 快捷键 1–3 列，可分页 |
| L9 | **状态栏** `_footer()` | 1 | `not menu and not help` | 左 `模型 · effort` + 提示；右 `context` + 进度条 + 金额 |

输入框 placeholder（`tui.py:1225-1228`）：

- busy：`Write to the model; it reads this before its next step`
- 空闲：`Ask anything · / commands · @ files`

### 1.3 状态栏（footer）——最容易被移植错的一块

`_footer()`（`tui.py:1330-1371`）先算好四段，再按 5 档降级重新排版：

```
left  = ["  " + model] + ["   " + hint]          # model 来自 host.footer_parts()[0]
right = ["context "|"{pct}% context"] + bar + ["   cost"] + ["   box"] + ["  "]
降级顺序（(bar, cost, hint, box)）：
(1,1,1,1) → (0,1,1,1) → (0,0,1,1) → (0,0,flash,1) → (0,0,flash,0)
```

- 每档先按 `nominal = meter.bar_width(width, bar_kind)` 排版，若 `size(left)+size(right)+2 > width`，**先缩短进度条**：`n - over`，但不得低于 `BAR_MIN=8`（`tui.py:63`）；再不够就进入下一档。
- 全部不行（窄于极限）时：`flash` 内容优先，否则只画 `"  " + fit(model, width-4)`。
- `bar_origin = (width - size(right) + wcwidth(label), n or 12)`（`tui.py:1370`）——slam 从这里起飞、回到这里。
- slam 播放期间进度条位置留空壳（`[(" ", " "*len(cells))]`），由 L3 舞台绘制（`tui.py:1351`）。

进度条宽度 `meter.bar_width`（`meter.py:105-111`）：

| 列数 | `wide` | 其它 kind |
|---|---|---|
| `< 72` | 0（不画条） | 0 |
| 72–89 | 16 | 12 |
| 90–99 | 24 | 16 |
| 100–139 | 40 | 24 |
| `>= 140` | 48 | 32 |

标签文案：`context ` 后接整条；条被缩到 0 时改 `"{round(level*100)}% context"`（`tui.py:1347`）。金额段来自 `footer_parts()`：只有 `cost_text(..., long=False)` 非空且 `cost_usd >= 0.01` 才出现（`ui.py:212`），`≈$` 前缀表示 ChatGPT 计划按 API 价折算（`ui.py:187`）。

### 1.4 补全菜单（`tui.py:1263-1283`）

- 行窗口：`start = clamp(menu_at - 4, 0, len-8)`，最多 8 行。
- `label_w = min(max(wcwidth(label) for 全列表) + 3, 40, max(width-4, 10))`——用**全列表**最长标签，滚动时描述列不跳。
- 选中：`("class:suggest.mark"," ❯ ")` + `suggest.selected`；未选中：3 空格 + `suggest`。
- 描述仅在 `width - label_w - 4 >= 12` 时显示，且 `fit(desc, width-label_w-4)`。
- 超过 8 行时末尾加 `"   {at+1} of {len} · ↑↓ for more"`（dim）。

### 1.5 帮助面板（`tui.py:1285-1314`）

- `key_w = max wcwidth(key)+1`，`what_w = max wcwidth(what)+1`。
- 列数 `cols = clamp((width-1) // (2+key_w+what_w), 1, 3)`；行数 `ceil(len/cols)`；**按列填充**（`i = c*rows + r`），保证相关键相邻。
- 可用行数 `available = max(2, rows_term - 5 - (2 if busy else 0))`；超出则分页，末行 `" {page+1}/{pages} · ↑↓ more · esc close"`。
- 快捷键表（`tui.py:51-56`，`SHORTCUTS`，共 18 项，顺序即显示顺序）：

| 键 | 说明 |
|---|---|
| `/` | commands |
| `@` | mention a file |
| `!` | shell command |
| `enter` | send |
| `alt+enter` | new line |
| `↑ ↓` | history |
| `ctrl+r` | search history |
| `ctrl+g` | edit in $EDITOR |
| `alt+p` | switch model |
| `esc` | stop the model |
| `esc esc` | rewind, or clear |
| `ctrl+o` | command output |
| `ctrl+v` | paste an image |
| `pgup pgdn` | scroll |
| `ctrl+f` | search |
| `alt+↑ ↓` | your messages |
| `ctrl+l` | redraw |
| `ctrl+d` | quit |

`/help` 输出里额外补两行：`("\\ enter","new line")`、`("?","these keys")`（`ui.py:2173`）。

### 1.6 刷新时机

| 触发 | 机制 | 行号 |
|---|---|---|
| 常规重绘 | `refresh_interval=0.12`（≈8.3fps 兜底） | `tui.py:725` |
| 模型忙碌 | 独立线程 `_animate` 每 `1/30`s `app.invalidate()` | `tui.py:739-746` |
| slam 动画 | 独立线程每 `1/meter.REFRESH`（60fps）invalidate | `tui.py:845-856` |
| 新输出 | `ScreenLog.write()` → `on_change` → `refresh()` → `invalidate()` | `tui.py:179-187`、`ui.py:1883-1887` |
| 终端尺寸变化 | `LogControl.create_content(width)` 发现宽度变了 → `log.on_width(width)` → `LogConsole.reflow` | `tui.py:495-500`、`tui.py:457` |
| picker 打开时模型仍在输出 | `tui.redraw_questions()` 让屏幕上所有 question app invalidate | `tui.py:83-87`、`ui.py:1887` |
| 命令输出文件增长（ctrl+o 展开时） | `follow_output` 每 0.5s 检查并 `block.changed()` | `ui.py:1608-1616` |

### 1.7 消息区（ScreenLog）行为（`tui.py:155-391`）

- 内部就是 `list[str]`（每行已含 ANSI），`write()` 按 `\n` 切分追加；`offset` 为「从最新往回滚了几行」。
- `view(height)`：裁掉末尾空行 → `page=height-2`（PgUp/PgDn 步长）→ clamp offset → 取窗口 → 每行 `_parse()` 成 fragments → 叠加搜索高亮与选区反显 → 若滚回了，最后一行替换成 `"  ↓ {offset} newer lines · scroll down, PgDn or End"`（dim）。
- 缓存：`_parsed` 最多 5000 条，超出整体 `clear()`。
- 解析前先 `OSC.sub("", line.rsplit("\r",1)[-1])`：去掉 OSC（prompt_toolkit 的 ANSI 解析不认 OSC，会把 `\x1b]...` 当普通字），并只保留最后一个 CR 之后的内容（进度条重绘）。
- 鼠标：滚轮 ±3 行（`tui.py:504-507`）；按下开始选区，双击（间隔 <0.4s 且同一位置）选中 `WORD = [\w./~:@%+=-]+` 覆盖的词；拖到上下边缘时自动滚 1 行；松手复制。复制时剥掉行首 gutter `GUTTER = ^ (?:[├╰]─ |│ {0,2}| › )`，多行再 `textwrap.dedent`。
- 复制到剪贴板：`pbcopy` → `wl-copy` → `xclip -selection clipboard`（有 `SSH_CONNECTION` 时跳过），都不可用则 OSC 52（`tui.py:522-535`）。

---

## 2. 键盘绑定完整清单

### 2.1 输入区主表（`tui.py:934-1213`）

条件变量：`menu=menu_visible`、`empty=无文本`、`finding=搜索中`、`moving=finding=="moving"`、`helping=help`、`typing=~finding`、`vi_insert=vim 且当前 INSERT`、`scrolled=log.offset>0`、`taking=busy 且有排队`。

| 按键 | 条件 | 动作 | 行号 |
|---|---|---|---|
| `Enter` | `menu & typing` | 选中项以 `/` 开头时：若在 `NEEDS_ARG`（仅 `/rename`）→ 补全+插空格；否则补全+**立即提交**。以 `@` 开头 → 只补全 | 984-995 |
| `Enter` | `~menu & typing` | 光标前是 `\` → 删 `\` 插入换行；否则提交 | 997-1003 |
| `Tab` | `menu & typing` | 只补全，不提交 | 1005-1007 |
| `Alt-Enter` / `Ctrl-J` | `typing` | 插入换行 | 1038-1041 |
| `↑` | `menu & typing` | 菜单上移一行（循环） | 1020-1023 |
| `Ctrl-P` | `menu & typing` | 同上 | 1021 |
| `↓` | `menu & typing` | 菜单下移一行（循环） | 1025-1028 |
| `Ctrl-N` | `menu & typing` | 同上 | 1026 |
| `↑` | `~menu & empty & taking & typing` | 「取回」最后一条排队消息；取不回则 flash `The model has read it already` | 1012-1018 |
| `↑` | `~menu & ~(empty&taking) & typing & ~helping` | 输入历史上一条（`buffer.auto_up`，带 arg 前缀计数） | 1030-1032 |
| `↓` | `~menu & typing & ~helping` | 输入历史下一条 | 1034-1036 |
| `Backspace`/`Delete` | 光标邻接占位符 | 整个删除 `【Pasted text #N +M lines】` 或 `[Image #N]` | 1045-1050 |
| `Ctrl-Z` | 恒 | `suspend_to_background`（有 SIGTSTP 时）；Rust 侧对应 `SIGTSTP` 自停 | 1052-1056 |
| `Ctrl-G` / `Ctrl-X Ctrl-E` | `~menu & typing` | 在 `$VISUAL`/`$EDITOR` 里编辑整条消息 | 1058-1062 |
| `Esc` | `typing & ~vi_insert` | **优先级链**：菜单开着→关菜单；帮助开着→关帮助；busy→中断本轮；距上次 Esc <1s→有文本则清空（存入历史）否则返回 `rewind`；否则记录时间并 flash `Esc again to clear the input` / `Esc again to rewind` | 1064-1080 |
| `Ctrl-R` | `~menu & typing` | 保存当前文本、退出输入区进入「搜索已发送」picker | 1082-1086 |
| `Alt-P` / `Alt-Shift-P` | `typing` | busy→flash `Alt-P switches the model once it is done (esc stops it)`；否则进入模型 picker | 1088-1095 |
| `Ctrl-C` | 恒 | 搜索中→结束搜索；busy→中断；有文本→清空；1.5s 内第二次→`EOFError` 退出；否则 flash `Press Ctrl-C again to quit` | 1097-1109 |
| `Ctrl-D` | `typing` | 有文本→删一个字符；busy 且距上次 `>3s`→flash `The model is working: Esc stops the turn; Ctrl-D again stops it and quits`；否则 `EOFError` | 1111-1120 |
| `?` | `empty & typing & ~(vim 且 NORMAL 态)` | 开/关帮助面板 | 1122-1125 |
| `↑`/`↓` | `helping` | 帮助翻页 | 1127-1133 |
| `Ctrl-V` | `typing` | 从剪贴板粘图，成功则插入 `[Image #n] ` | 1135-1139 |
| `Ctrl-O` | 恒（含 picker 关闭时） | 展开/折叠最后一条命令输出（全屏时切换全局 `expanded`） | 1141-1143、`ui.py:1454-1467` |
| `Ctrl-L` | 恒 | `renderer.clear()` 清屏重绘（别的程序踩坏屏幕后） | 1145-1148 |
| `PgUp` | help→上一页；否则 `log.scroll(+page)` | 1150-1155 |
| `PgDn` | help→下一页；否则 `log.scroll(-page)` | 1157-1162 |
| `End` / `Ctrl-End` | `scrolled` | 回到底部 | 1164-1167 |
| `Alt-↑` / `Ctrl-↑` | 恒 | 跳到上一条「你的消息」开头；没有则 flash `No earlier message of yours` | 1169-1173 |
| `Alt-↓` / `Ctrl-↓` | 恒 | 跳到下一条你的消息（越过最后一条则回底部） | 1175-1179 |
| `Ctrl-F` | `~finding` | 开始屏幕搜索（全屏专有）；非全屏 flash `Search works on the full screen; scroll the terminal back instead` | 1182-1184、`tui.py:768-771` |
| `Ctrl-F`/`Enter`/`↑`/`Ctrl-P`/`n`(moving) | `finding` | 上一个匹配；进入 `moving` 状态后 `n` 才生效（less 风格） | 1186-1193 |
| `↓`/`Ctrl-N`/`N`(moving) | `finding` | 下一个匹配 | 1195-1200 |
| `Esc` | `finding`（eager） | 结束搜索（标记消失，视口留在原处） | 1202-1204 |
| `BracketedPaste` | 恒 | 搜索中→换行变空格写入搜索框；否则 `on_paste()`（CRLF/CR 归一为 LF，见 §3.6） | 1206-1211 |

**ANSI 序列补丁**（`tui.py:59-62`）：把 CSI-u / xterm modifyOtherKeys 形式的 Shift/Ctrl/Alt-Enter（`ESC[13;Nu`、`ESC[27;N;13~`，N∈{2,3,5}）统一映射为 `Ctrl-J`（= 插入换行），否则 prompt_toolkit 当成普通 Enter，把半截消息发出去。Rust 侧需显式解析这两族序列。

### 2.2 屏幕搜索（Ctrl-F）状态机（`tui.py:767-794`、`182-296`）

```
not finding ──Ctrl-F──▶ finding="typing"（focus 转到 find buffer，重置 found=(0,0)）
typing ──任意可打印──▶ 实时 search(query)，标记所有命中，滚到"最近命中的那个"
typing ──Enter/↑/n──▶ finding="moving" + step(-1)
moving ──n/N──▶ 上一个/下一个（循环）
任意 ──Esc──▶ end_find（清 query/found，focus 回输入框）
```
- 状态行右侧提示：`{which} of {count}` / `no match` / `type to search` + ` · enter/n older · N newer · esc close`（`tui.py:1317-1320`）。
- 搜索从**最新输出**开始；到两端循环；命中永远滚到视口垂直居中（`height//2-1`）。
- 高亮样式：所有命中 `search`（band 背景 + warn 前景 + 下划线），当前命中 `search.current`（accent 背景 + band 前景 + bold）。

### 2.3 picker（`select`）按键（`tui.py:1534-1574`）

| 键 | 动作 |
|---|---|
| `↑` / `Ctrl-P` | 上移 |
| `↓` / `Ctrl-N` | 下移 |
| `PgUp` / `PgDn` | ±`PICKER_ROWS`(10) |
| `Enter` | 选定当前行；若停在「typed」行则返回输入串 |
| 可打印字符（`filterable`） | 追加到过滤串，并把选中重置为第一个命中 |
| `Backspace` | 删一个过滤字符 |
| `Esc` / `Ctrl-C`（eager） | 返回 `None`（取消） |
| `Ctrl-D` | 未在 `actions` 里注册时返回 `None` |
| `actions` 里的键（eager） | 返回 `(name, 当前行 index 或 None)`；`/resume` 注册 `c-a`(all)/`c-r`(rename)/`c-d`(delete) |
| `Ctrl-L` | 清屏重绘（`_modal` 统一注册） |

### 2.4 单行提问 / 等待框（`tui.py:1612-1630`、`1673-1686`）

| 组件 | 键 | 行为 |
|---|---|---|
| `ask` / `secret` | `Enter` | 返回文本（hidden：去掉所有空白；否则 `strip()`） |
| | `Esc`/`Ctrl-C`/`Ctrl-D`（eager） | 返回 `None` |
| | `BracketedPaste` | hidden：去掉所有空白后插入；否则换行折叠成空格 |
| `wait` | `Esc`/`Ctrl-C`/`Ctrl-D`（eager） | 放弃等待 `(False, None)`，**后台工作继续跑**（"left to end by itself, unheard"） |
| | `Ctrl-O` | 切换「只显示最后 5 行」/「显示全部」 |

`secret` 用 `PasswordProcessor(char="•")`（`tui.py:1631`）；`ask` 页脚 `\n {count}enter save/done · esc cancel`。

### 2.5 vi 模式（`tui.py:944-983`、`1122`）

- `editing_mode=VI` 时 `/vim` 切换；`set_vim(True)` 后强制回到 `InputMode.INSERT`（`tui.py:763-765`）。
- Esc 在 INSERT 态→NORMAL（不触发「停止模型」）；NORMAL 态 Esc→走主 Esc 链（`vi_insert` 条件）。
- `d`/`c`/`y` 三个 operator 额外接管：**当输入里存在占位符时**（`tokens` 条件），operator 通过 `buffer.cut_tokens` 保证占位符整体参与/整体删除，并支持命名寄存器（`"a d`）。这是「占位符是不可分割单元」在 vi 层的延伸。
- 状态行在 NORMAL 态显示 `-- NORMAL --` + ` · i or a to type`（`tui.py:1321-1322`）。

### 2.6 其他输入框语义

- **占位符不可分割**（`tui.py:576-694`）：`InputBuffer.span()` 把任何触碰占位符的编辑区间扩张到占位符边界；`insert_text` 先把光标吸附到占位符之外；`cut_tokens`/`delete`/`delete_before_cursor`/`paste_clipboard_data` 全部走 span。Rust 侧建议：文本用 `Vec<Token>`（Text/Placeholder(Image|Paste)），编辑以 token 为单位。
- **提交时历史去重**：仅当新文本与历史最后一条不同才写入（`tui.py:913-922`）；写历史前先 `host.for_history(text)`，把占位符还原成真实内容（粘贴文本整段展开、图片变路径、剪贴板图丢掉）。
- **`read(prefill)`** 每次进入输入区都会：重置 buffer 到 prefill、关菜单/帮助、重算补全、结束搜索、`log.offset=0`（回到底部）（`tui.py:749-757`）。
- `ttimeoutlen=0.1`、`timeoutlen=0.15`（`tui.py:735-736`）：**单独的 Esc 立刻生效**，同时 Esc 后跟 Enter 仍能在 0.15s 内组合。Rust 侧要用「短 Esc 超时」而不是长超时。

---

## 3. 斜杠命令与 `!` 前缀

### 3.1 命令表（`ui.py:49-82`，共 23 条，分组即 `/` 菜单顺序）

**Conversation**

| 命令 | 参数 | 行为与输出文案 |
|---|---|---|
| `/diff` | 无 / `all` / `PATH` | 自上次消息以来（`all`：自第一个仍有 checkpoint 的消息）的文件变化。输出：`N files changed since {which}, “{label}” · +X −Y`，每文件一行 `A/M/D | 路径 | +n | −m`（二进制显示 `binary`），再跟 unified diff（`+`/`-` 行整行着色到右边距，`@@` 用 accent，文件头 `diff --git` 只留路径）。超过 `DIFF_LINES=400` 行加 `… about N more lines · /diff PATH shows one file or folder`。无变化：`No file changes {since}.` |
| `/undo` | 无 | 列出待恢复文件（`Restore the files to how they were before “{label}”:`，逐行 `remove (added)/restore/restore (deleted)` + 路径，超过 30 条 `… N more`），然后**二次确认** picker（`No, keep them` 在第一位，"Enter by habit must not put files back"）→ `Undone: N files restored. The model will be told with your next message.` |
| `/copy` | 无 / `N` / `code` | 复制模型最后一（第 N 个，从末尾数）条回复；`code` 复制其中一个代码块（多个时先选）。输出 `Copied the model's {which} ({n:,} characters).`。错误：`Use /copy, /copy N (the Nth reply from the end) or /copy code.` / `No reply to copy yet.` / `There are N replies to copy from.` / `No code block in the model's {which}.` |
| `/fork`（别名 `/branch`） | 无 | 把当前对话复制成新 session 并切过去；原 session 保留。输出 `Forked into {new}; the conversation goes on here. {old} is kept as it was: /resume or freehand --resume {old}.`；空对话：`Nothing to fork yet: send a message first.` |
| `/context` | 无 | 用 `$VISUAL`/`$EDITOR`（默认 `vi`）打开 `transcript.json`。未改动：`The context is unchanged.`；改动：`Your edits are sent with the next message (an invalid edit is reported and ignored).` |
| `/thinking` | 无 / `titles` / `full` / `off` | 无常量参数时开 picker。输出 `Reasoning summaries: {mode} (the full text is always kept in the transcript)`；非法：`use one of: titles, full, off` |
| `/export` | 无 / `PATH` | 默认 `{cwd}/freehand-{session}.html`；`.md`/`.markdown` 后缀导出 Markdown。输出 `Saved {path}`（路径带 `link file://…` 样式） |

**Session**

| 命令 | 参数 | 行为与输出文案 |
|---|---|---|
| `/new`（别名 `/clear`） | 无 | 在当前目录新建 session，保留 `--model` 等 overrides 与 `project_instructions` 权限。输出 `New session {name}` |
| `/resume` | 无 | picker 切换历史 session；`c-a` 切换「本目录/所有目录」，`c-r` 改名，`c-d` 删除（二次确认 `Delete “{title}”?`，移入 `~/.freehand/trash`）。同目录无历史：`No earlier sessions.` 跨目录切换后提示 `This session works in {path}: commands and @ files are from there now.` |
| `/rename` | **必填** `<title>` | `Renamed: {arg}`；缺参：`Usage: /rename <title>`。这是唯一在 `NEEDS_ARG` 里的命令——菜单补全后**不**直接提交，只补一个空格 |
| `/status` | 无 | 两列网格：`Model`（model · effort · provider）、`Account`（`plan_text`）、`Credentials`（全部凭据，在用者标 `(in use)`，无则 `none: /login`）、`Context`（`n tokens of w (p%)`）、`This session`（`model calls · tool calls · context edits`）、`Tokens`（`in n (p% cached) · out m · $x`）、`Extras`（`N MCP servers (/mcp) · M skills (/skills)`）、`Session`（短路径） |
| `/quit`（别名 `/exit`） | 无 | 返回 `"quit"`，主循环 break |

**Model**

| 命令 | 参数 | 行为与输出文案 |
|---|---|---|
| `/model` | 无 / `NAME` | 无参：picker（当前标 `current`），可用 `typed=("Use “{}”", ...)` 让用户录入手写名。传名且不在已知列表 → 近邻纠错 picker（`{arg} is not a model this service lists` / `Did you mean one of these?`）。跨 provider（gateway 路由）会 `switch_api` 转换 transcript，提示 `Switched to the {API} API; the transcript was converted and earlier reasoning left out.`。最终 `Model: {name}`。列表取不到：`/model NAME switches to another model.` |
| `/effort` | 无 / `low\|medium\|high\|xhigh\|max` | picker 或直接设置；非法 `effort must be one of low, medium, high, xhigh, max`；最终 `Reasoning effort: {v}` |
| `/usage` | 无 | `This session: N model calls · in X (p% cached) · out Y · $Z`；ChatGPT 计划再加 `Your ChatGPT plan's usage: {url}` |

**Setup**

| 命令 | 参数 | 行为与输出文案 |
|---|---|---|
| `/login` | 无 | 见 §8.2 |
| `/logout` | 无 | 列出可移除凭据（ChatGPT 登录 / 各 API key），多个时先选（含 `All of them`）。逐条：`Signed out of ChatGPT.` / `Signed out of ChatGPT here; revocation was not confirmed.` / `Still revoking the ChatGPT sign-in in the background.` / `Removed the saved {label}.`。无凭据：`Nothing to remove: no ChatGPT sign-in and no saved API key.` 之后若已无可用凭据：`This session has nothing to sign requests with now: /login.` |
| `/mcp` | 无 / `NAME` | picker 选服务器，`wait` 期间在后台 `tools/list`（`MCP_TIMEOUT_S=30`）。头部 `{name} · {describe} · N tools`，网格列 `tool name` + 描述首行。无服务器：`No MCP servers. Add one from a shell: \`freehand mcp add NAME -- COMMAND [ARGS...]\` or \`freehand mcp add NAME --url URL\`.` |
| `/skills` | 无 | 网格 `name` + `description`；无：`No skills: \`freehand skills\` says where they go.` |
| `/theme` | 无 / `dark\|light\|auto` | picker（`auto` 说明 `follow terminal appearance; /theme auto refreshes the background`）。设置后同步 `TerminalTheme.set_auto` 并在 auto 时 `refresh()`。输出 `Theme: {name}`；非法 `/theme takes one of: auto, dark, light` |
| `/vim` | 无 / `on\|off` | 无参则切换。开启：`Vim keys in the input: Esc for normal mode (Esc there stops the model), i to type again. /vim turns them off.` 关闭：`The usual keys in the input again.` |
| `/mouse` | 无 / `on\|off` | 切换 `tui.mouse_capture[0]` 并存配置。开：`Mouse on: the wheel scrolls the conversation and a drag copies (Option-drag selects as the terminal does). /mouse turns it off.` 关：`Mouse off: select and copy as the terminal does; PgUp and PgDn scroll. /mouse turns it on.` |
| `/help` | 无 | 按 `COMMAND_GROUPS` 分组的命令表（命令名 accent、说明 dim）+ 快捷键多列网格 |

### 3.2 分派顺序（`ui.py:1683-1742`，**必须照抄这个顺序**）

```
1. literal = 文本首字符是空白          → 整段当消息发给模型（"a space first sends it to the model"）
2. 非 literal 且以 "!" 开头            → self.shell(stripped)，不发给模型
3. cmd = stripped.split()[0]（非 literal 时）
4. cmd 在 ALIASES 里                    → 替换后再判断
5. stripped 以 "/" 开头且 cmd in COMMANDS → 回显 → （busy 且不在 BUSY_OK → 拒绝，见下）→ 执行
6. 形如 /[a-z0-9][a-z0-9_-]*            → usercommands.expand()（自制命令/技能/init/review），命中则当消息
7. 形如 /[a-z0-9_-]+ 且未命中            → difflib 近邻建议 + warn + 文本回填输入框
8. 未登录                              → 文本回填 + 走 login()
9. compose()（展开粘贴、收集图片）
10. busy → 文本入队（有图片则拒绝并回填）；否则 renderer.user() + start_turn()
```

**忙碌时拒绝**（`ui.py:1695-1700`）：`BUSY_OK = {"/help","/status","/usage","/thinking","/theme","/skills","/diff","/copy","/quit","/vim","/mouse"}`（11 个）。其余命令回填输入框并提示 `{cmd} runs once the model is done; it is back in the input (esc stops the model)`。

**未知命令**（`ui.py:1714-1720`）：`No command {cmd}.{ Did you mean X?} /help lists them; a space first sends it to the model.`，并把原文回填输入框（"to correct"）。

### 3.3 自定义命令 / 技能（`usercommands.py`）

- 搜索顺序（后者覆盖前者）：`~/.freehand/commands/NAME.md` → `<git root>/.freehand/commands/NAME.md` → `<cwd>/.freehand/commands/NAME.md`；再叠加 skills。
- 名字正则 `[a-z0-9][a-z0-9_-]{0,39}`（`usercommands.py:18`）；内置 `init`、`review`（`usercommands.py:19-29`）。
- 展开：若有 `$ARGUMENTS` 则替换，否则把参数追加到末尾（`usercommands.py:86-89`）。
- skill 展开为：``Use the `{name}` skill: read {path} first and follow it.\n\n$ARGUMENTS``
- 与内置命令重名的自定义命令被内置占用（`taken=COMMANDS`）。

### 3.4 `!` / `!!` shell 命令（`ui.py:1744-1781`）

| 形式 | 是否共享给模型 | 输出 |
|---|---|---|
| `!cmd` | 是 | 执行后把 `I ran this command myself:\n$ {cmd}\n{output}\n[exit {rc}]` 加入模型上下文（busy 时排队，否则 `add_user_context`），并提示 `The model will see this output {at its next step|with your next message} (!! runs without sharing).` |
| `!!cmd` | 否 | 只执行并显示 |

执行细节：`bash -lc cmd`，`start_new_session=True`，stdout+stderr 合并，输出超 `tool_output_max_chars`（默认 40000）中段截断；有屏幕时在 `wait()` 弹窗里跑并**实时显示 tail**，Esc 停止（`SIGTERM`→2s→`SIGKILL`，按进程组）。显示：首行 ` ! ` (shell.bold) + 命令 (shell)，输出行前缀 `INDENT=" │    "`，非 0 退出码在末尾追加 `exit {rc}`（err 色），保留行数 `keep = max(term_height-12, 20)`（全屏）/ 40（行内）。

### 3.5 命令回显

所有斜杠命令先 `renderer.command(text)`（`ui.py:867-872`）：`gap("command", aside=True)` 后，用 `" › "`（accent.bold）+ 命令原文，**不加底纹、不开启新 turn**（"it is a word to Freehand, not to the model"）。命令答案用 `renderer.info()` 挂在下面，带线程前缀。

### 3.6 粘贴与图片（`ui.py:1407-1452`）

| 输入 | 阈值 | 结果 |
|---|---|---|
| 拖入/粘贴的图片**路径** | 整段就是一个图片路径 | 读入为图片，插入 `[Image #n] `；记录路径以便历史恢复 |
| 文本粘贴 | `len > 1500` 或 行数 `> 20` | 存起来，插入 `[Pasted text #n +M lines] ` |
| 其他文本 | — | 原样插入 |
| `Ctrl-V` | — | 从系统剪贴板取图；没有则 flash `No image on the clipboard (Cmd+V pastes text)` |

图片校验：MIME 必须 png/jpeg/gif/webp，大小 ≤ `image_max_bytes`（默认 4,000,000）；失败 flash `{label} is not a png, jpeg, gif or webp image` / `{label} is {size}, above the {limit} limit`。
发送时 `compose()` 展开粘贴占位符、把 `[Image #n]` 与正文中点名的图片文件都作为附件，并在消息下方显示附件标签 `⎿  {label}`。

---

## 4. 渲染细节

### 4.1 调色板（`style.py:48-60`）——Rust 侧直接做成常量

| token | dark | light | 用途 |
|---|---|---|---|
| `accent` | `#A48BFF` | `#6B3FF2` | 用户可操作的东西、进度条填充、链接 |
| `text` | `#F5F5F2` | `#0B0B0C` | 正文 |
| `dim` | `#9C9CA1` | `#66666B` | 次要信息、成本、行号 |
| `rule` | `#55555C` | `#B4B4AE` | 分隔线、线程 `│`、进度条底轨 |
| `ok` | `#5CC98B` | `#1A7F37` | 成功（"ok" 含义专用） |
| `err` | `#FF6B6B` | `#CF222E` | 错误（专用） |
| `warn` | `#F2B84B` | `#8F5F00` | 警告（专用） |
| `code` | `#8FB6FF` | `#2A5FD1` | 代码、函数名 |
| `shell` | `#FF4D8D` | `#D92A5E` | `!`/`$` |
| `str` | `#9AD9AE` | `#22723F` | 字符串字面量 |
| `num` | `#EDC27A` | `#8A5300` | 数字 |
| `add_bg` / `del_bg` | `#14361F` / `#451A20` | `#DCF3E0` / `#FBE2E0` | diff 行背景 |
| `add` / `del` | `#7EE2A8` / `#FFA8B4` | `#1A7F37` / `#CF222E` | diff 标记 |
| `band` | `#26262B` | `#E9E9E4` | 用户消息底纹、选中行 |
| `s1..s8` | `#FFC42E #FF8A2A #FF4A4A #FF4D8D #D43DD0 #7A4DFF #3A78FF #22C3F3` | `#D49400 #E86A0C #EC3B3B #EC3A7C #C232BE #6B3FF2 #2F6BF0 #0FA3D6` | 仅用于 logo 光谱 |

**用色纪律（`style.py:6-8`）**：光谱只在启动画面的 `f` 上出现一次；上下文条与「工作中」的呼吸点是 violet；shell 的 `$`/`!` 是粉；绿/红/琥珀**只**表示 ok/error/warning，不做装饰。

### 4.2 rich 主题 token → 样式（`style.py:125-137`）

| 主题键 | 样式 |
|---|---|
| `accent` / `dim` / `rule` / `ok` / `err` / `warn` / `shell` | 对应色 |
| `accent.bold` / `shell.bold` | bold + 色 |
| `band` | `on {band}` |
| `title` | bold |
| `code` | `{code}` |
| `diff.add` / `diff.del` | `on {add_bg}` / `on {del_bg}` |
| `diff.add.sign` / `diff.del.sign` | 前景 add/del + 同底色 |
| `diff.hunk` | accent；`diff.file` | bold |
| `markdown.code` | code；`markdown.code_block` | none |
| `markdown.h1` | **bold italic underline**；`h2..h6` | bold |
| `markdown.link` | underline + accent；`markdown.link_url` | dim |
| `markdown.block_quote` | italic + dim |
| `markdown.item.bullet` / `item.number` | none |
| `markdown.hr` | rule |
| `markdown.table.border` | rule；`markdown.table.header` | bold |

prompt_toolkit 样式类（`style.py:158-170`）：`prompt`/`placeholder`/`dim`、`accent`/`accent.bold`、`suggest`/`suggest.selected`/`suggest.desc`/`suggest.desc.selected`/`suggest.mark`、`title`、`flash`、`band`、`key`、`search`（band 背景+warn+下划线）、`search.current`（accent 背景+band+bold）。注意注释：**不要用 `menu` 类**（prompt_toolkit 给它灰底）。

### 4.3 主题选择（`style.py:106-122`）

`THEMES = ("auto", "dark", "light")`。`detect(setting)`：显式 `dark`/`light` 直接用；`auto` 或未设置时先问终端背景（OSC 11，超时 0.2s，仅双方都是 TTY，且需 `termios`），失败看 `COLORFGBG`（末段 ∈ {7,15} → light），再失败默认 dark。结果缓存在 `_asked`（进程级单例，`/theme auto` 时会重置）。
`background_theme(reply)`（`style.py:96-103`）：解析 `rgb:R/G/B`（每段 1–4 位 hex），按 `0.2126R+0.7152G+0.0722B > 0.5` 判 light。

`TerminalTheme`（`terminal_theme.py`）：向终端请求 `\x1b[?2031$p`（外观模式）与 `\x1b[?996n`（背景同步），并过滤这些回报**不让它们变成按键**；`ColorParser` 继承 `Vt100Parser`，用正则优先吃掉 `CSI ?997;…n`、`CSI ?2031;…$y`、`OSC 11;…`，且**不把 bracketed-paste 内容当回报**（`terminal_theme.py:30-52`）；`flush()` 里的 `partial_report` 判断保证「单独的 Esc」不会被当成未完成的回报而卡住（`terminal_theme.py:54-61`）。Rust 侧若不做 OSC 11，至少要保证：解析器不把 `ESC ] 1 1 ;` 开头误当按键。

### 4.4 CJK 断行（`style.py:25-41`，**必须自实现**）

rich 默认按空格断词，中文整句无空格 → 一整句被当成一个词，换行后左半行空着。这里**替换了 `rich._wrap.words`**：

```python
_CJK   = \u2e80-\u2fff \u3040-\u30ff \u3100-\u31ff \u3400-\u4dbf \u4e00-\u9fff \uac00-\ud7af \uf900-\ufaff
_OPEN  = （「『【《〈〔［｛“‘
_CLOSE = ，。、；：！？）」』】》〉〕］｝”’…—·％
_WORD  = \s*(?:[OPEN]*[CJK][CLOSE]* | [OPEN CLOSE]+ | [^\sCJKOPENCLOSE]+[CLOSE]*)\s*
```

规则实质：**每个 CJK 字符自成一「词」**；开引号/开括号粘到**后**一个字符（行首不出现 `，`），闭标点粘到**前**一个字符（行尾不出现 `（`）。Rust 侧建议用 `unicode-linebreak` + 自定义「禁止行首/行尾」集合，或直接照抄上述三段式分词；不要依赖 `textwrap` 的英文断词。

### 4.5 Markdown 渲染（`ui.py:263-324`）

`elements` 覆写（`ui.py:319-320`）：`heading_open→_Heading`、`fence/code_block→_CodeBlock`、`list_item_open→_ListItem`、`table_open→_Table`、`hr→_Rule`。

| 元素 | 覆写行为 |
|---|---|
| 标题 | 不带 `#`，左对齐；样式 `h1=bold italic underline`、`h2..h6=bold` |
| 代码块 | 语言为空/`text`/`default`/`plaintext` → 纯 `Text(style="markdown.code")`，**不缩进不加框**；否则 `Syntax(lexer, theme=<palette 自定义>, word_wrap=True, background_color="default")` |
| 列表 | 项目符号替换为 `- `（续行两空格）；有序列表右对齐宽度 `len(str(last_number))+2` |
| 表格 | `box.SQUARE` + `show_lines=True` + `style=markdown.table.border`；表头居中 |
| 分隔线 | 固定渲染 `---`（`markdown.hr`） |
| 链接 | `hyperlinks=False`：显示「文字 + 地址」，因为 OSC 8 超链接在全屏重绘后会变成 `8;id=…;https://…` 垃圾串 |

语法高亮主题（`style.py:140-155`，`ANSISyntaxTheme`）：`Comment`=dim+italic、`Keyword`=accent、`Keyword.Constant`=num、`Name.Function/Class/Decorator/Attribute`=code、`Name.Tag`=accent、`String`=str、`Number`=num、`Error`=err、`Generic.Inserted`=add、`Generic.Deleted`=del、`Generic.Prompt`=shell。**不用 monokai 之类现成主题**：它们只为一种背景设计，另一种背景上读不清。

### 4.6 线程图形与消息形态（`ui.py:88-90`）

```
DOT="●"  PIPE=" │"  BRANCH=" ├─ "  CLOSE=" ╰─ "   ELBOW=INDENT=" │    "
```

| 打印物 | 形态 | 实现 |
|---|---|---|
| 你的消息 | ` › ` + 粗体文本，**整行铺 band 底纹到右边界**，>12 行则头 6 + `… N more lines` + 尾 3；附件行 `⎿  {label}` | `user()` `ui.py:848-865` |
| 模型回复 | ` ├─ `（或首条 ` ├─ ✓ `）+ Markdown；同一条回复续行用 ` │  ` | `reply()` `ui.py:679-691` |
| reasoning（`full` 模式） | ` │  ` + dim italic 逐行 | `emit()` `ui.py:711-715` |
| reasoning（`titles` 模式） | 单行 ` ◇ {过去式标题}` | `settle()` `ui.py:828-845` |
| 工具调用头 | ` ├─ ` + `$ cmd`（shell 色）或 `name({args})`；右侧对齐 meta（`2.0s` / `exit 1 · 2.0s` / `failed`），右边界 `min(width,110)-1` | `header()` `ui.py:924-937` |
| 工具输出 | ` │    ` + dim 行；空输出 `(no output)` | `elbow()` `ui.py:656-662` |
| 命令组摘要 | ` ├─ Searched for 2 patterns, read 3 files` 一类，多类按 search→read→list→run 顺序，动词 doing/过去式 | `summary_text()` `ui.py:375-391` |
| turn 收尾 | ` ╰─ ✓ Worked for 2m 04s` / ` ╰─ {status}: {summary}` (err) | `close_turn()` `ui.py:630-635` |
| 通知 | ` │  ` + 文本（dim/warn） | `notice()` `ui.py:892-895` |
| 上下文编辑 | ` ◆ The model edited its own context · 48.2K → ≈9.6K tokens (-80%)` | `context_edit()` `ui.py:1097-1106` |
| 看图 | ` ├─ ◉ Viewed 2 images · 1400×954, 1400×954` + 右侧 `≈+4.0K tokens` | `images_viewed()` `ui.py:1108-1115` |
| 中断 | ` ╰─ Interrupted · tell the model what to do instead` (err + dim) | `interrupted()` `ui.py:897-903` |

`gutter()`（`ui.py:439-462`）是所有这类行内拼接的核心：`render_lines(width=console.width - mark.cell_len, pad=False)` → 去掉控制段 → 剥尾部空白（**除非该段有非默认背景色**，否则会把 diff 的底纹截断）→ 去掉首尾空行 → 每行首插 mark/rest 段。Rust 侧务必保留「有背景色的行不 rstrip」这条规则。

### 4.7 宽度自适应与 cell 宽度

- **一切宽度以终端 cell 计**，不按 `char()`：`pad()`/`fit()`/`cells()` 均基于 `get_cwidth`（`tui.py:77-122`、`384-391`）。Rust 用 `unicode-width`。
- `fit(text,width)`：超宽时截到 `width-1` 个 cell 后加 `…`。
- `wrap(text,width)`（`tui.py:1391-1406`）：按空格断，单词本身超宽就按 cell 硬切。
- picker 布局（`picker_body` `tui.py:1409-1468`）：`PICKER_ROWS=10`、`PICKER_SHORT=6`、`PICKER_LABEL=36`。
  - 列表 ≤6 行 → `short`，标签可换行（`wrap`）；细节列若「label+2+detail 超宽」或「label > 36」则 **堆叠**到标签下方（缩进 5 空格）。
  - 列表长 → 每项一行，标签与细节都 `fit` 截断。
  - 高度不足（split 终端）时走「紧凑页」：只保留标题、可能的单行副标题、`height-len-2` 行选项、`{pos+1} of {n}`、hint（`tui.py:1452-1467`）。
- 工具头右边界 `edge = min(console.width, 110) - 1`（`ui.py:928`）——宽终端上不让结果跑到 200 列外。

---

## 5. 流式渲染

### 5.1 文本增量：按**行**落地，按**块**渲染 Markdown（`ui.py:665-727`）

状态：`open ∈ {None,"text","reasoning"}`、`partial`（未完成的当前行）、`md`（攒着的 Markdown 行）、`fence`（是否在 ``` 内）。

```
write(delta, kind):
    if open != kind: close_line(); open = kind
    if kind == "text": phase = "writing"
    partial += delta
    while "\n" in partial:
        line, partial = partial.split("\n", 1)
        emit(line, kind)          # 每一整行立即打印

emit(line, "reasoning"):
    flush_md()
    if line.strip(): print(threaded(dim italic line))

emit(line, "text"):
    s = line.strip()
    if s.startswith("```") or s.startswith("~~~"): md += line; fence = not fence; if not fence: flush_md()
    elif fence: md += line
    elif not s: flush_md()        # 空行 = 段落边界
    else: md += line

close_line():
    spinner.stop()
    if open:
        if partial: emit(partial, open)
        partial, open = "", None
    flush_md()
```

**关键点**：Markdown 是**按块**渲染而不是整条回复渲染——段落（空行分隔）或一个完整代码围栏结束时才调用 `Md(text)`。这样长回复的第一段能在流式过程中就出现，且代码块不会因为还在流入而高亮错乱。恢复历史（`replay`）时走同一路径（`write(text+"\n","text")` + `close_line()`），保证「回放出来的样子」和「当时看着长出来的样子」一致（`ui.py:1130-1131`）。

### 5.2 reasoning summary（`ui.py:786-845`）

事件：`response.reasoning_summary_part.added` → `settle()`；`response.reasoning_summary_text.delta` → 累加到 `summary` 并 `find_title()`；`response.reasoning_summary_part.done` → `find_title(final=True)`。

- `find_title`：摘要以 `**标题**` 开头则取它为 `title`；否则（仅 final）取第一非空行前 100 字符。
- 进行中：`title` 就是**活动行的动作词**（`doing()` 返回它）。
- 结束时 `settle()`：`title` 变成过去式（`past_tense`，`ui.py:123-149`：只改开头的 -ing 词以及紧随 `and`/`or` 的词；带 60 条不规则动词表和 14 个排除词 "anything/string/thing…"），然后
  - `/thinking titles`（交互默认）：只留一行 ` ◇ Clarified the task`，**正文不打印**；
  - `full`：标题 + 每行 dim italic（` │  ` 缩进）；
  - `off`：什么都不打印。
  - 交互模式下 `thinking != "full"` 时**即使 titles 也只在非 live 才打印**（`ui.py:836`：`self.live and self.thinking != "full"` → return）——即交互界面默认**完全不显示 reasoning 行**，只把它当活动行动作词。
- 完整摘要永远留在 transcript 里（与显示开关无关）。

### 5.3 工具调用的实时展示

**交互（`live=True`）** 的策略是「延迟打印、实时只在上方活动行里长」：

| 阶段 | 行为 |
|---|---|
| `tool_start` | `settle()`；记录 `tool_file`（bash 输出文件路径，来自 observer 的 `output` 字段）。若是 `bash` 且已有 `group`：把 call 追加进 `Commands.calls`，`block.changed()` 触发**原地重绘**摘要行；否则建新 `Commands` 并打印一个 `Deferred` 块（`ui.py:939-959`）。非 bash 工具在 live 下**什么都不打印**，等结束 |
| 进行中 | 活动行追加 ` │ $ cmd  · 12s`，其下最多 `TAIL_LINES=4` 行输出尾（`live_tail`，从输出文件读**最后 16KB**，`\r` 只留最后一段，0.2s 内复用缓存，`ui.py:578-597`）。ctrl+o 展开时不再显示 tail |
| `tool_end` | bash：把 `result` 填进 `running[0]`，用 `bash_parts()` 拆成 `(body, ok, status)`；摘要行改成过去式 + ` · N failed`（err）/ ` · stopped`（dim）；失败命令最多 `FAILED_SHOWN=3` 条明细，每条 `tail_lines(FAILED_LINES=8)` 行且首行 `… +N earlier lines`。非 bash：`result()` 打印 ` ├─ name(args) [failed]` + 前 3 行 |
| ctrl+o | `group_detail()`：每条命令都展开（含 heredoc 全部行）、状态、完整输出（超 500 行截断 `… +N lines`）（`ui.py:1036-1064`） |

`bash_parts()`（`ui.py:411-418`）：结果文本最后一行形如 `[exit 0, 2.0s]` / `[killed after 120s timeout]`；`rpartition("\n")` 取尾行，若不以 `[` 开头则视为全是正文。

**headless**：`tool_start` 立即打印头，`bash` 启动 `Spinner`（`running`），`tool_end` 打印输出与状态（`ui.py:954-981`）。

### 5.4 节流与重绘策略汇总

| 项 | 频率/阈值 | 说明 |
|---|---|---|
| 模型文本 | **无节流**，每个换行即打印 | 单行内不重绘（避免终端风暴）；未完成行缓存在 `partial` |
| 完整 UI 重绘 | 0.12s | `refresh_interval`；`app.invalidate()` 合并 |
| 活动行动画 | 30fps | 独立线程，仅 `busy` 时 |
| 上下文编辑 slam | 60fps | `meter.REFRESH`；关键帧 30fps 计划 |
| 运行中命令 tail | 0.2s 缓存（按文件 size + `int(t*5)` 作 key） | 最多读 16KB |
| ctrl+o 展开时命令输出增长 | 0.5s | `follow_output` |
| 全屏日志重绘 | 宽度变化时 | `reflow`，且**锚定视口**：记下「当前视口首行属于第几个 print、偏移多少」，重绘后 `show_line` 回去；ctrl+o 强制 `force=True` 回最新 |
| 消息区解析缓存 | 5000 行 | 超出整体清空 |
| 呼吸点 | `meter.BREATH = 2.6s` 一个正弦周期 | `pulse = 0.5+0.5 sin(2πt/2.6)`，颜色 `tint(dim, accent, 0.35+0.65*pulse)` |
| shimmer 光带 | `meter.SWEEP=3.0s`，且 `period = max(3.0, (n+8)/9)` | 约每秒 9 个字母；亮度 `max(0,1-|i-centre|/5)^1.2`，混到白色（暗色终端）或 text 色（亮色） |

### 5.5 重试时的回滚（`ui.py:729-764`、`tui.py:441-449`）

`model_call` 事件里记下 `call_state = (logc.mark(), printed, last_kind, in_reply, stream_chars)`。`retry` 时若 `logc` 存在：

```
logc.drop_from(mark)      # 把第 mark 个 print 之后的全部内容从日志里删掉
```
并将 `partial/open/md/fence/summary/title` 清零、`stream_chars` 恢复。之后重试会**重新流出整条回复**，不会出现半截重复。
若没有 `logc`（inline/headless），无法回滚，则打印 `- [dim]` 的 `The reply was cut off; it starts again below.`
活动行显示重试原因与倒计时：`Retrying in 5s · HTTP 429: … · stream retry 2/5`；`waiting_for_network` 时前缀 `Waiting for network · `；重试原因映射见 `ui.py:741-757`（`HTTP {status}` / `connection cut` / `connection refused` / `no answer` / 原样 fallback）。

### 5.6 空回复与等待提示

- `phase=="thinking"` 且 `heard=False` 且持续 `WAIT_NOTE_S=5.0`s → 活动行文案变 `Waiting for {server} to answer`（`server` = `api_base` 的 netloc，`ui.py:574-575`、`1258`）。
- 空回复连续 3 次在 runtime 层直接报错，前两次发 `retry` 事件（`layer="empty"`）。

---

## 6. 非 TTY / 管道降级与 Windows 差异

### 6.1 降级矩阵

| 场景 | 判定 | 行为 |
|---|---|---|
| 全屏 TTY | `stdout.isatty() and stdin.isatty()` 且 `console is None` | §1.1 |
| 行内 TTY | 有 console，仍是 TTY | 无 ScreenLog；`patch_stdout`；`erase_when_done`；spinner 可用；**无** Ctrl-F 屏幕搜索、无鼠标、无 ctrl+o 折叠（改为打印最后一条命令全部输出） |
| 管道 / 重定向 | 非 TTY | `Console(highlight=False)`；`Spinner.enabled=False`（`isatty` 假）；`_rows()` 回退 24、`_columns()` 回退 80；`banner()` 走 `self.c.print()` 空行（`ui.py:1494-1495`） |
| `-p TASK` | 参数 | `run_headless`（`ui.py:3251`），活动行写 stderr |
| `-p --json` | 参数 | `JsonEvents`：每行一个 JSON（`JSON_SCHEMA=1`），stdout 只有 JSON；首行 `{"type":"session",...}`，末行 `{"type":"result",...}` |
| 退出时 | 全屏 | 把最后 5000 行原样写回 stdout（含 `\x1b[0m` 重置）→ 再打印一行 goodbye：`Session saved · {in} in · {out} out · $x · freehand -c resumes it here (or --resume {id})`（`ui.py:1600-1606`） |
| 退出时 | 行内 | `renderer.notice("Session saved · freehand -c resumes it here")` |

退出序列（`ui.py:1589-1598`）：`\x1b[?1049l`（离开 alt screen）+ `\x1b[?7h`（**恢复自动换行**，因为 prompt_toolkit 画图时关掉了它，而 `hold_screen` 跳过了「done」帧不会恢复）+ `\x1b[?25h`（恢复光标）。

### 6.2 Windows

**Windows 语义**：上游原本在 `cli.py` 的 win32 守卫直接拒绝；本仓库的 `docs/13` 补丁已删除该守卫，现在是 Windows 原生运行。下面列的是必须替换的 POSIX 依赖，不是“上游不支持所以不做”。

（历史输出，已删除。）

Windows 原生运行是能力扩张，需要替换下面这些 POSIX 依赖：

| 依赖点 | 位置 | Rust 替代 |
|---|---|---|
| `bash -lc` 执行工具/`!命令` | `inputs.py:234`、`runtime/agent.py:1502` | Windows 用 Git Bash（同 Kimi Code 的做法）或 PowerShell；注意 `start_new_session`/进程组语义变为 Job Object |
| `os.killpg` / `SIGTERM`→`SIGKILL` | `inputs.py:260-270`、`agent.py:798` | Windows 需 `taskkill /T /F` 或 Job Object |
| `termios` / `tty.setcbreak` / `select` 探测 OSC 11 | `style.py:66-93` | Windows 无 termios，`ask_background` 会抛异常返回 `None`（等效于「探测不到」）→ 走 `COLORFGBG` 或 dark |
| `fcntl` 会话锁 | `agent.py:1557-1572` | Windows 用独占打开或命名 mutex |
| 复制到剪贴板 | `tui.py:522-535`：`pbcopy`/`wl-copy`/`xclip` 都没有 | 只会落到 **OSC 52**（很多 Windows 终端不支持）；Rust 应加 `Set-Clipboard` 或 `arboard` |
| 从剪贴板取图 | `inputs.py:183-215`：只实现 darwin/linux | Windows 返回 `None` → `Ctrl-V` 会 flash `No image on the clipboard` |
| 通知 | `ui.py:648-659`：`system` 模式仅 darwin 用 `osascript`，其余发 `\a` | Windows 可用 toast |
| 挂起 | `tui.py:1052-1056`：有 `SIGTSTP` 才 `suspend_to_background` | Windows 无，直接忽略 |
| 集成终端 | `terminals.py:20-21` 显式拒绝非 posix | `portable-pty` |
| 编辑器启动 | `tui.py:553-573`：按编辑器名给「跳到末尾」的行/列参数（vim/nvim `+normal! G$`、vi/pico `+N`、nano `+N,C`、emacs/micro `+N:C`） | Windows 上 `notepad` 等没有这套约定，需要按 exe 名分派 |

另注：`terminals.py:30` 把 PTY 初始尺寸写成 30 行 100 列，`resize` 夹在 `rows 2..200 / cols 10..500`（`terminals.py:90-96`）——若移植要一致。

---

## 7. 需要从 Agent 拿的数据面（observer 事件）

`Agent.observer: Callable[[str, dict], Any]`，由 `Agent.observe(kind, **data)` 调用；**异常被吞掉**（`agent.py:769-774`，"a display problem must never stop the agent"）。Rust 侧对应一个 `mpsc::Sender<Event>` 或 `trait Observer`，且消费端 panic 不得影响引擎。

| kind | 字段 | 发射点 | TUI 消费 |
|---|---|---|---|
| `log` | `message: str` | `agent.py:767` | 不显示（只写 harness.log）；JsonEvents 也不输出 |
| `model_call` | `turn: int` | `agent.py:1693` | 重置重试/phase 为 `thinking`，记 `call_state` 供回滚，启 spinner |
| `stream` | `event: str`、`data: dict` | `agent.py:878` | 见下表 |
| `tool_start` | `name: str`、`args: dict`、`output: str|None`（仅 bash 且参数合法时给出输出文件路径） | `agent.py:1805` | 建/扩展命令组，设 `tool_file` |
| `tool_end` | `name: str`、`args: dict`、`result: str` | `agent.py:1819` | 收尾、状态、失败明细 |
| `transcript_edit` | `when: str`（`"mid-turn"`/`"before the call"`/`"between turns"`）、`before: int`、`after: int`、`bytes_before`、`bytes_after`、`tokens_before: int|None`、`tokens_after_est: int|None`、`images_before`、`images_after`、`viewed: list|None` | `agent.py:1038-1040` | `viewed` 非空 → 走 `images_viewed`；否则 `context_edited` 触发 slam |
| `delivered` | `text: str`（+ `images` 或 `steered: True`） | `agent.py:840`、`1681` | 从 `queued` 队首弹出；`Renderer` 把它当用户消息打印 |
| `retry` | `reason`、`status: int|None`、`wait_s: float`、`attempt: int`、`detail: str`(≤2000)、`layer: str`（`"stream"`/`"request"`/`"connection"`/`"empty"`）、`max_retries: int|None`、`retry_at: float`（epoch）、`waiting_for_network: bool` | `agent.py:1107-1109`、`1779` | 回滚 + 活动行倒计时 |
| `transport_fallback` | `message: str`、`detail: str` | `agent.py:1121` | 当成 `retry`（`fallback=True`）→ 打印 warn 通知而不是倒计时 |
| `compaction_start` | `tokens_before: int`、`reason: "overflow"|"threshold"` | `agent.py:1393` | spinner `compacting context` |
| `compaction` | `tokens_before`、`estimated_tokens_after`、`old_items`、`new_items`、`archive: str`、`reason` | `agent.py:1466` | 通知 `Context compacted: 120,000 → ~12,000 tokens; original transcript archived` |
| `compaction_failed` | `error: str` | `agent.py:1438`、`1449`、`1454` | 通知 `Context compaction skipped: {error}`（warn） |

`stream` 事件的 `event` 取值（TUI 只关心前 6 个）：

| `event` | `data` | 处理 |
|---|---|---|
| `response.output_text.delta` | `delta: str` | `stream_chars += len`；`write(delta,"text")` |
| `response.reasoning_summary_part.added` | — | `settle()` |
| `response.reasoning_summary_text.delta` | `delta: str` | 累加 `summary`，`find_title(final=False)` |
| `response.reasoning_summary_part.done` | — | `find_title(final=True)` |
| `response.output_item.done` | — | `settle()`；若还有 open 行则 close_line 并重启 spinner |
| `response.completed` | — | 同上，但不重启 spinner |
| 其他（`response.created`、tool-call delta 等） | — | 忽略（JsonEvents 丢弃） |

`JsonEvents` 的对外映射（`ui.py:2994-3020`）：`stream` → `{"type":"text"|"reasoning","delta":…}`；`model_call` → `{"type":"model_call","turn":…}`；`tool_start`/`tool_end` 原样；`transcript_edit` → `type:"context_edit"` 摊平；`retry`/`transport_fallback`/`compaction*` 原样透传。Rust 侧若要保持 `--json` 兼容，这层映射必须一致（`JSON_SCHEMA=1`，语义/字段变化时递增）。

---

## 8. 会话切换、`/login`、`/model` 等交互流程

### 8.1 主循环（`ui.py:1618-1663`）

```
while True:
    if setup_due: setup_due=False; login(); continue        # 启动时缺凭据，先引导登录
    prefill, self.prefill = self.prefill, ""
    prompt.commands = menu_commands()                       # 内置 + 用户命令/技能（失败则只用内置）
    text = self.first or prompt.read(prefill)               # 校验并返回哨兵
    if text == REWIND:  rewind(); continue                  # Esc Esc
    if text == HISTORY: search_history(); continue          # Ctrl-R
    if text == MODEL:   prefill = prompt.left; handle("/model"); continue   # Alt-P
    if not text.strip(): continue
    if handle(text) == "quit": break
```

退出后：busy 则 `interrupt()` + `worker.join(30)`；`wait_stage(cut=True)`；`release()`。

### 8.2 `/login`（`ui.py:2426-2524`）

```
缺凭据 → "Set up Freehand"，否则 "Sign in"
副标题：缺凭据时 "Nothing to sign requests with yet. " + "Pick how the model is reached; /login brings this list back."
选项：
  0 Continue with ChatGPT            — your Plus or Pro plan; opens the browser
  1 Paste an OpenAI API key          — kept in auth.json, never shown
  2 Paste an Anthropic API key       — for Claude models; kept the same way
  3 Another service: OpenRouter, DeepSeek, Gemini… — paste its API key; or a gateway or local server
```

| 分支 | 流程 |
|---|---|
| 0 ChatGPT | `wait("Waiting for the sign-in in your browser", auth.login(...))`；`notify` 回调把提示词与 URL **单独一行**打印（便于复制），并把链接放进剪贴板 + `The link is on the clipboard too.`；成功后若 `plan_usage` 未授权 → warn `Plan usage was not granted, so Freehand cannot use your ChatGPT plan with this sign-in. /login again and allow it, or save an API key.`；否则 `Signed in with ChatGPT as {email}.`，首次再加 `You're using your ChatGPT plan — Freehand's requests count toward your ChatGPT plan usage. Manage usage: {url}` |
| 1/2 API key | `login_key()`：`secret("{label} API key", "Paste or type it; it is not shown. It is saved in {path}, which only your account can read.")` → `cli.save_key` → `{label} API key saved in {path}.`；若该环境变量已存在提示 `{NAME} is set in the environment and comes first; the saved key is used when it is not.`；必要时再问 `Use {label} for new sessions?`（Yes/No） |
| 3 其他服务 | 二级 picker（`cli.KEY_SERVICES` 去掉 openai/anthropic，末尾 `A gateway or a local server`）。选具体服务→`login_key(default=True)`；选 gateway → 打印 `{settings_path}` 里该配 `"api_base"`/`"provider"`/`"gateway"` 的说明 + `docs/gateway.md` 链接 |
| 取消 | 若本来缺凭据 → `Nothing to sign requests with yet: /login brings the choices back.`（warn） |

**`adopt_credentials()`**（`ui.py:2526-2541`）：登录后若本会话仍无可用凭据、且**尚未说过话**，会新建一个同目录 session 并把旧（空）的丢弃；成功则 `This session now uses {model} ({provider}).`

**登录与发消息的互锁**：发消息前若未登录，先把消息回填输入框（`self.prefill = text`），登录成功后提示 `Your message is back in the input: Enter sends it.`（`ui.py:1721-1725`）；启动时 `freehand "task"` 若缺凭据，任务也先放进 `prefill`（`ui.py:1242-1245`）。

### 8.3 `/model`（`ui.py:2243-2292`）与 `/effort`

```
无参：
  models = self.models()       # 有进程内缓存；启动时已 warm_models 后台拉过
  当前模型标 "current"
  picker："Model"，副标题 "Used for this session and new ones · type a name the list does not have to use it"
  传 typed=("Use “{}”", "a name the service did not list") → 手写名作为额外行返回为 str
  手写名会追加到 model_cache
传名且与当前不同：
  若已知列表非空且名字不在其中 → 近邻纠错 picker：
    "{arg} is not a model this service lists" / 副标题 "Did you mean one of these?"
    选项 = 最近 3 个 + "Use {arg} anyway" + "Keep {current}"
gateway 路由：
  route = session.gateway_route(arg, cfg["gateway"])
  若 route.provider != 当前 provider → agent.switch_api()（transcript 转换，旧 reasoning 丢弃）
    失败 → say(err) 并清空 arg；成功且有历史 → "Switched to the {API} API; the transcript was converted and earlier reasoning left out."
落盘：
  set_config("model", arg)                       # 本 session + 新 session 默认
  session.model_changes() → 逐项 set_session_config（含 context_window）
  set_session_config("context_window", ...)      # 刷新进度条分母
  renderer.server = urlparse_host(api_base)      # 刷新"等待谁"文案
最终：Model: {name}
```

模型列表来源（`ui.py:2791-2900`）：`model_cache[(provider, api_base)]` → `_models_seen[models_key]`（进程内，`MODELS_FRESH_S=600`）→ `wait("Listing the models", ...)` 现场拉。启动时 `warm_models()` 后台预热（`ui.py:1575`），保证 picker 秒开。`WARM=False` 在测试里关闭。

`/effort` 落盘方式相同（`set_config("reasoning_effort", v)`）。

### 8.4 `/new`、`/resume`、`/fork`（`ui.py:2380-2386`、`2722-2789`）

三者共用 `start_over()`（`ui.py:2700-2720`）：结束当前渲染状态 → 全屏 `logc.clear()` + 重画 banner；行内打印一条 `─` 分隔线 + banner → 若新 session 有历史则 `replay()`。

| 命令 | 关键动作 |
|---|---|
| `/new` | `session.create(cwd, interactive=True, overrides={**overrides, **permissions()})`；`forget_inputs()`（清空 images/pastes/image_paths）；`start_over()`；`New session {name}` |
| `/fork` | `session.fork(dir, items=agent.items, messages=messages())`；`open(new)`；**不复制文件**（两个 session 共用一个目录）；提示 `Forked into {new}; the conversation goes on here. {old} is kept as it was: /resume or freehand --resume {old}.` |
| `/resume` | 循环 picker；`c-a` 切换「本目录/所有目录」；`c-r` → `ask("Rename the session", default=当前标题)`；`c-d` → 二次确认 `Delete “{title}”?` → `session.trash()`（移到 `~/.freehand/trash`）。选定后 `open()` → `forget_inputs()` → 若 session 的 cwd 与当前不同则**切换工作目录**（重建 `FileIndex`、更新 `ProjectHistory.cwd`）→ `start_over()` → 提示 `This session works in {path}: commands and @ files are from there now.` |

### 8.5 Esc Esc：rewind（`ui.py:2048-2110`）

```
1. 选中一条「你的消息」（picker，从最新开始，显示首行 + ago(时间)）
2. 计算 cut_point：优先用 messages.json 记录的 items 索引；否则按文本片段在 transcript 里找
3. 算 changes = snaps.changes_since(record.commit)（文件是否变过）
4. 二级 picker（只列可行的组合）：
   Restore code and conversation | Restore conversation | Restore code | Never mind
5. 应用：
   - conversation：items 截断、save_transcript、journal("rewind")、messages 截断、prefill = 原文、redraw_conversation()
   - code：snaps.restore_to(commit)
   - 只恢复会话而不恢复文件时，给模型留 note：the files kept the changes made after it: {listing}
6. 输出：Rewound to before “{首行}”: {说明}.（ok）
```

无法操作时的文案：`Nothing to rewind yet.` / `Nothing to restore: the files have not changed since, and a context edit took this message out of the transcript.`

### 8.6 忙碌期间的交互契约（并发要点）

| 用户动作 | 行为 |
|---|---|
| 输入 + Enter | 消息入队，活动行显示 `↳ {首行} · at the next step`（宽度够再加 ` · ↑ takes it back`）；runtime 以 mid-turn steering 送给模型；`delivered` 事件到达时出队 |
| 带图片的消息 | **拒绝**：`Images go with a new message once the model is done (esc stops it); your message is back in the input.`（warn）+ 回填 |
| `↑`（空输入） | 取回最后一条排队消息（若已被模型读取则 `take_back()` 返回 None → flash `The model has read it already`） |
| `Esc` / `Ctrl-C` | `interrupt()`：置 `stopping=True` → 活动行变 `Stopping` → `agent.cancel()`（杀进程组 + 掐断 socket） |
| 白名单命令 | 立刻执行（`BUSY_OK`） |
| 其它斜杠命令 | 回填 + 提示等模型结束 |
| `Ctrl-R`、`Ctrl-O`、`Ctrl-F`、`Alt-↑↓`、`?` | 始终可用（只读操作） |
| `Ctrl-D` | 3s 内第二次才真正退出；第一次只是 flash |

被中断/失败的一轮必须把排队消息**还回输入框**（`return_pending()`，`ui.py:1827-1846`）：提示 `Not sent: {首行} / {首行} · back in the input`，并 `give_back()` 拼到当前输入**之前**（`tui.py:864-875`）。

### 8.7 turn 结束与通知（`ui.py:1949-1971`、`1870-1881`）

- 正常：` ╰─ ✓ Worked for {duration}`；`status == "context_full"` 时给一长段建议（`/context` / `/new` / `/model`）；其它非 `replied|done` 状态 → ` ╰─ {status}: {summary}`（err）。
- 上下文用到 ≥85% → warn 通知 `The context is {p}% full. The model sees this too and can trim its transcript; /context lets you do it.`
- 耗时 >30s 且 `notify` 设置非 `off`：`system` 且 darwin → `osascript` 通知，否则终端响铃 `\a`。`mode == "system"` 在非 darwin 上也走响铃。
- turn 结束触发 `post_turn` hook（`session`, `cwd`, `status`, `elapsed_s`），非阻塞。
- 空闲时若 `session.auto_titles()` 且本 session 没试过 → 后台线程自动起标题（每 session 只试一次）。

---

## 9. 200 字摘要

FreeHand 的终端界面是 prompt_toolkit + rich 的组合：全屏模式下所有输出先进 `ScreenLog`（行数组 + 可滚动视口 + 搜索/选择/复制），rich Console 被 `LogConsole` 劫持，从而能在宽度变化时按新宽度**整体重绘**并锚定视口；下方是输入区（一个 Application/条消息），自下而上由状态栏、补全菜单/帮助、上下分隔线、输入框、活动行、4 行 slam 舞台组成。模型文本按行落地、按 Markdown 块渲染；工具调用在交互模式下"延迟打印"——进行中只在活动行长出命令行与前 4 行 tail，结束后原地折成摘要行，失败保留尾部；ctrl+o 全局展开。observer 事件是唯一数据面，11 个 kind。谱系式的双色调色板、cell 宽度排版、CJK 逐字断行、Esc 短超时与占位符不可分割是这套界面的隐形契约。原生 Windows 不支持（`cli.py:992` 直接拒绝）。

## 10. Rust 侧最容易走样的 3 点

**① 全屏重绘的「锚定视口」与 alt screen 生命周期。**
prompt_toolkit 的 `hold_screen` 改写了 renderer 的 `render/reset/erase`：done 帧不画、绝不离开 alt screen、清屏用绝对定位。`LogConsole.reflow` 在宽度变化时**先记住「视口首行是第几个 print 的第几行」，整体重绘后再 `show_line` 回到原处**；`ctrl+o` 时 `force=True` 才回到最新。ratatui 的默认 `Terminal::draw` 是差异渲染 + 相对定位，直接照搬会出现「resize 后画面错位」「滚回去看历史时被新输出顶走」两个 bug。必须自建 `log: Vec<Line<'static>>` + `offset` + `print_blocks: Vec<(range, renderable)>`，并在 resize 时按上述锚点恢复。

**② 工具输出的折叠状态机。**
它不是「打印后折叠」，而是「先建一条 `Deferred` 的摘要行，`block.changed()` 原地重绘同一条日志行」。同一个 `Commands` 组在运行中显示 `Running…`，结束后变 `Ran 2 shell commands · 1 failed`，失败明细最多 3 条、每条 8 行且首行是 `… +N earlier lines`；`ctrl+o` 打开的是**全局 `expanded` 开关**，同一份数据换成 `group_detail`（每条命令完整 + 全输出，500 行截断）。若按普通 TUI 的「追加不可变行」实现，就无法折叠，也无法在 ctrl+o 后对历史重排。ratatui 需要 `List` 里放「可替换的渲染闭包」而不是 `Vec<String>`。

**③ 节流与「Esc 短超时」的时序。**
界面有四个独立时钟：完整重绘 0.12s、活动行动画 30fps、slam 60fps、命令 tail 0.2s/0.5s；模型文本**完全不节流**但只在换行时打印。更微妙的是输入：`ttimeoutlen=0.1` 让「单独 Esc 立即生效」，`timeoutlen=0.15` 又让 `Esc Enter` 能组合成换行——crossterm 的事件循环没有这层语义，若简单地「收到 Esc 就处理」，用户按 `Alt-Enter`/`Esc Enter` 时会误触发「停止模型」；若加长超时，Esc 又会明显延迟。要显式实现「Esc 挂起 + 100ms 定时器 + 期间来了 Enter 就组合」的状态，并额外解析 `CSI 13;N u`/`CSI 27;N;13~` 两族序列。此外贴上去的 `<1s 内两次 Esc`、`<1.5s 内两次 Ctrl-C`、`<3s 内两次 Ctrl-D`、`<0.4s 双击选词` 四个「双击窗口」阈值都要保留，缺一个手感就变。



---

## 附录：已拍板决策（需求方）

1. **Windows 原生支持**：上游在 win32 直接 `return 2`，本实现改为原生运行。TUI 侧需替换 `termios`（raw 模式、窗口尺寸）、OSC 11 主题探测（回退默认主题）、剪贴板（Win32 API，OSC 52 兜底）、剪贴板取图（上游仅 darwin/linux，本实现新增）。上述均为**能力扩张**，不得改变共有的渲染与键位语义。
eturn 2，本实现改为原生运行。TUI 侧需替换 	ermios（raw 模式、窗口尺寸）、OSC 11 主题探测（回退默认主题）、剪贴板（Win32 API，OSC 52 兜底）、剪贴板取图（上游仅 darwin/linux，本实现新增）。上述均为**能力扩张**，不得改变共有的渲染与键位语义。
2. **前端/界面跟随上游**：不为平台适配而改变原有交互语义；新增能力须在文档与 CHANGELOG 显式标注。

