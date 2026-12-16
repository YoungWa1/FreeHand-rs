# TUI 移植实现手册（自绘 ANSI + 原生控制台）：怎么原样实现，怎么验证

> 只读源码调研产出。源码根：`E:\Agent\FreeHand\src\freehand`。
> **本文件不重复** `docs/03-interfaces-tui.md` 已写全的部分（键位表、斜杠命令文案、调色板数值、流式状态机、observer 事件字段）。这里只回答两件事：**在自绘 ANSI 层怎么原样做出来**、**怎么证明它跟原版一致**。
> 引用格式 `文件:行`。新增决策会在文末"待实机确认"里标出，不臆造。
>
> **0.1.4 实际落点**：本仓库的 `freehand-tui` 不用 ratatui/crossterm，而是自绘 ANSI + 原生控制台；
> 下文的“ratatui 侧”是规格期的目标结构，读的时候按“自绘 ANSI 层”理解。

---

## 0. 架构结论（先看这一节，它决定了后面所有写法）

原版不是"终端打印程序"，是**一个可重绘的日志模型**：

- `ScreenLog` 持有 `lines: list[str]`（每行已经含 ANSI）、`offset`、`top`、`height`、`width`（`tui.py:161-166`）；
- `LogConsole` 在 `console.print` 外面套了一层，把**每一次 print 的 (objects, kwargs) 和它起始的日志行号**记下来（`tui.py:410-427`）：`blocks: list[(objects, kwargs)]`、`starts: list[int]`；
- 于是"整块重画"变成 `redraw_from(n)`：把 `blocks[n:]` 用新宽度重新渲染成字符串、重算 `starts`、`log.splice(starts[n], …)`（`tui.py:475-488`）；
- 一个 print 可以是一个 `Deferred`（渲染时才算的闭包，`ui.py:327-346`）；打印时被 `bind` 成"知道自己是第几块"（`tui.py:423-425`），所以 `block.changed()` = `redraw_from(自己的 n)`（`ui.py:339-342`）。

ratatui 侧因此不能是 `Vec<Line>` 追加日志。正确形状是：

```
LogState {
    blocks: Vec<Block>,        // 唯一权威数据，只增（除 drop_from）+ 可原地替换
    starts: Vec<usize>,        // 派生：blocks[i] 渲染后落在第几行
    lines:  Vec<Line<'static>>,// 派生：所有块拼平的结果（可视窗口从这里切）
    offset: usize, top: usize, height: u16, width: u16,
    sel, query, found, ...     // 同 tui.py:171-176
}
Block {
    build: Box<dyn Fn(&RenderCtx) -> Vec<Line<'static'>>>,  // 1:1 对应 Deferred.build
    tag: Tag,                  // User / Reply / Tool / Notice …（对应 Deferred.tag，ui.py:334）
    cache: Option<(u16 /*width*/, bool /*expanded*/, Vec<Line<'static>>)>,
}
RenderCtx { width: u16, expanded: bool, palette: &'static Palette }
```

不变式：**只有 `blocks` 是权威的**；`lines`/`starts` 随时可以从 `blocks` 重建。所有"折叠 / 展开 / 宽度变化 / 重试回滚 / rewind 重画"都变成对 `blocks` 的局部或整体重建，ratatui 只负责把 `lines` 的可视切片画进 `Buffer`。

### 0.1 线程模型必须换掉（不要照搬锁）

原版 worker 线程直接改 `ScreenLog`（`RLock`：`tui.py:170`、`tui.py:414`），改完 `on_change()` → `refresh()` → `app.invalidate()`（`tui.py:179-187`、`ui.py:1883-1887`、`tui.py:83-87`）。
Rust 侧不要用 `Mutex<LogState>`：改成 **agent 线程 → `mpsc::Sender<Event>` → UI 线程 reduce**。`Deferred` 的等价物（渲染闭包）只活在 UI 线程，事件里只传语义数据（`ToolStart/ToolEnd/Stream/Retry/…`，字段见规格 §7）。这样 `block.changed()` 退化为"UI 线程把第 n 块标 dirty"，没有跨线程渲染。

### 0.2 三层与代码落点

| 原版 | 职责 | Rust |
|---|---|---|
| `ScreenLog`（`tui.py:155-381`） | 行数组 + 视口 + 搜索/选择/复制 | `ui/log.rs`（`LogState`） |
| `LogConsole`（`tui.py:405-488`） | print 捕获 + 重画 + reflow 锚定 | `ui/log.rs`（`LogState::redraw_from/reflow/drop_from`） |
| `Renderer`（`ui.py:516-1168`） | 消费 observer 事件 → 产出块 | `app/render.rs` |
| `InputArea`（`tui.py:697-1382`） | 键位 + 布局 + footer/menu/help/stage | `ui/input.rs`、`ui/layout.rs` |
| `Interactive`（`ui.py:1183-2808`） | 主循环 + 命令 | `app/session.rs`、`app/commands.rs` |
| `meter`（`meter.py`） | 进度条 + slam | `ui/meter.rs`（数值逐条照抄） |
**本仓库的实际落点（2026-12-05 补记）**：上面一列是规格里的目标结构；本仓库实际是单个 `freehand-tui`
crate（`app.rs` = Interactive + Renderer 接缝、`commands.rs` = 斜杠命令与 `Session` trait、`input.rs`/`layout.rs`/
`log.rs`/`render.rs`），交互式入口与真实 runtime 的接线在 `crates/freehand-cli/src/live.rs`（`LiveSession`/
`LiveTurn`）与 `tui.rs`（终端驱动、退出回放）。在那之前 `App` 只被测试脚本驱动；接线后的已知偏差（无流式、
resume 不 replay、`/new` 不清屏、trust/resume 用文本提示、`--fork`/`/export` 默认空实现、图片未附）记录在
`docs/07-reconciliation.md` 第 166 条，不在这里重复。


---

## 1. 实现蓝图

### 1.1 折叠与历史重排（先讲，因为它决定数据结构）

**原版真实机制（四步，缺一不可）**

1. 打印时延迟：`tool_start` 发现是 `bash` 且在 live 模式，**先造一个 `Deferred` 块并打印它**，块内容由 `group_text(g)` 现算（`ui.py:942-952`）。非 bash 工具在 live 下**什么都不打印**，等 `tool_end`（`ui.py:954-955`）。
2. 状态与块解耦：`Commands` 只存 `calls/done/block/printed`（`ui.py:421-429`）。命令增加 / 结果落地时改 `calls`，然后 `g.block.changed()`（`ui.py:951-952`、`ui.py:973`）；块被重画，**行数可变**（"Running…"一行 → 摘要 + 最多 3 条失败明细，`ui.py:996-1022`）。
3. 折叠是**渲染期开关**，不是数据结构操作：`ctrl+o` 只翻转全局 `renderer.expanded`，然后 `logc.reflow(width, force=True)`（`ui.py:1036-1041`）；`group_text` 在渲染时读这个开关决定 `group_detail(g)` 还是摘要（`ui.py:1000-1001`）。所以折叠后历史会**重排**（行数变化、后续所有块上移/下移）。
4. 收尾：`end_group` 若块已打印就 `changed()`，否则才 `print`（`ui.py:985-994`）——inline 模式没有重绘能力，只能在结束时打印一次（`Deferred.changed` 无 `redraw` 时是空操作，`ui.py:339-342`）。

另外两个依赖同一机制的能力：

- **重试回滚**：`call_state` 记下 `logc.mark()`（第几块）和一个快照（`ui.py:772-773`），重试时 `logc.drop_from(mark)` 把断线前那半条回复整段删掉（`ui.py:736-740`、`tui.py:441-449`）。
- **rewind / new / 换 session 重画**：`logc.clear()` + 重画 banner + `replay()`（`ui.py:2112-2123`、`ui.py:2700-2720`）。

**为什么"追加式日志"做不到（会变成三个可观察 bug）**

| 追加式的表现 | 原版靠什么避免 |
|---|---|
| 一条命令跑完屏幕上出现两行：`$ cmd`（Running）和 `Ran 1 shell command` | 同一个块被重画（`ui.py:973`）。源码注释直接点了这个坑：aside 打印时若提前结束命令组，"ended here it stayed 'Running …' for good and the command's output was printed again below"（`ui.py:620-622`） |
| ctrl+o 后只能追加，不能把历史里 20 个命令组全部展开 | `reflow(force=True)` 从第 0 块起全部重渲染（`ui.py:1465`、`tui.py:457-473`） |
| 重试时半条回复留在屏幕上，然后整条又来一遍 | `drop_from` 删除块 + `splice` 截断日志（`tui.py:441-449`） |

**Rust 方案（具体到接口）**

```
// 打印：给渲染器一个"可重画句柄"，等价 Deferred.bind（tui.py:423-425）
fn push(&mut self, build: BuildFn, tag: Tag) -> BlockId { ... }        // 追加 block,dirty,重建尾部
fn changed(&mut self, id: usize) { if id < blocks.len() { dirty(id); rebuild_from(id) } }
fn drop_from(&mut self, n: usize) { blocks.truncate(n); rebuild_from(n) } // tui.py:441-449
fn clear(&mut self) { blocks.clear(); lines.clear(); }                  // tui.py:431-434

fn rebuild_from(&mut self, n: usize) {
    let mut line = if n < self.starts.len() { self.starts[n] } else { self.lines.len() };
    for i in n..self.blocks.len() {
        let rendered = self.blocks[i].render(&self.ctx);   // 用 cache，见下
        self.starts[i] = line;
        line += rendered.len();
        // 写回 lines[i 的区间]：长度可变 ⇒ 后面的行整体平移
    }
    self.lines.truncate(line);
    // splice 的 offset 语义（tui.py:200-210）：只有"从末尾追加"才可能被追加行顶走
}
```

要点：

- **`splice` 的两种语义**必须都实现：`whole=true`（新宽度 / ctrl+o / clear）把 `offset` 归零（`tui.py:206-207`、`tui.py:488`），`whole=false`（尾部替换）在滚回状态下调整 `offset` 以保持视口（`tui.py:208-209`）。
- **缓存键必须是 `(width, expanded)`**：宽度变了或展开开关翻了才重渲染该块；否则 ctrl+o 展开 20 个命令组会连带重渲染所有 Markdown 回复。Python 没做这层（`redraw_from` 每次都重算，`tui.py:479-483`），但 `Md(text, …)` 是每次 new 的（`ui.py:690`），所以它每次都在重解析 Markdown——Rust 若照抄会有明显卡顿。
- **建议额外做两级缓存**（原版没有，但不改变输出）：把 Markdown 解析成一层"带样式的 token 流 + 断行点"的 IR，重排只做折行、不重新解析。这是唯一能承受"每次 resize 都全量重画"的做法。
- 事件里带 group 状态的通道：`ToolStart` 到达时 UI 线程若 `group` 为空则 `push` 一个 summary 块并记下 id，否则把 call 追加进该 group 的共享状态并 `changed(id)`（对应 `ui.py:943-952`）。

**怎么验证**（照上游测试移植）

- 折叠：跑两条 bash 命令 → 断言屏幕上 `Ran 2 shell commands` 出现且 `Running` **不残留**（对应上游 `test_tui_fixes.py:79-111` 的 ctrl+o 断言、`test_tui_details.py:90-103` 的"命令中插入另一条命令"）。
- ctrl+o：展开/折叠前后**总行数不同**，且 `group_detail` 含每条命令完整命令行与输出、超过 500 行时出现 `… +N lines`（`ui.py:1058-1059`）。
- 回滚：剪辑一个断流事件序列，断言 `lines` 长度回到 `mark` 时刻，且没有重复文本。
- 断言层次要选 `LogState::lines`（语义）而不是 `Buffer`（视口），否则折叠后一旦内容超出屏幕就看不出差异。

### 1.2 宽度变化与视口锚定（`reflow` 的等价实现）

**原版调用链**：`LogControl.create_content(width,height)` 发现面板宽度变了 → `log.on_width(width)`（`tui.py:495-500`）；`LogConsole.__init__` 把它接成 `reflow`（`tui.py:428`）。

**`reflow` 的三段语义**（`tui.py:457-473`）：

```
if width == console.width and not force: return            # 457-463
anchor = None
if log.offset and not force and starts:                    # 只有"滚回去了"才锚定
    top = log.top                                          # 当前视口首行是第几行（上次绘制时算好）
    n = max{i | starts[i] <= top}                          # 它属于第几块（467）
    anchor = (n, top - starts[n])                          # 块内偏移（468）
redraw_from(0)                                             # 全部按新宽度重渲染
if anchor:
    end = starts[n+1] or log._count()                      # 块末行（472）
    log.show_line(min(starts[n] + within, max(end-1, starts[n])))   # 473
```

`show_line` 反过来算 offset：`offset = max(0, _count() - (line - row) - height)`（`tui.py:253-258`）。

**两个隐藏依赖，缺了锚定就会错**

- `ScreenLog.write` 在滚回状态下 `offset += 新增行数`，否则新输出会把视口顶走（`tui.py:184-185`）。`splice` 同理（`tui.py:208-209`）。
- `top` 是**上次 `view()` 时算出的**（`tui.py:227`），不是 `line_count - height` 的即时值——因为 `offset` 可能被 clamp（`tui.py:225`）。Rust 侧必须在"画视口"这一步把 `top/height/width` 写回 `LogState`，而不是在 reflow 里现算。

**Rust 落法**

```
// 每帧：layout 得到日志面板 Rect ⇒ 先比宽度，再取视口
let rect = layout.log;
if rect.width != log.width { log.reflow(rect.width, false); }   // 换宽度 ⇒ 重画
let viewport = log.view(rect.height);                          // 同时回写 top/height/page
terminal.draw(|f| draw_log(f, rect, &viewport) /* …其余分区… */)?;
```

**与 ratatui `Terminal::draw` 的关系**（对应 `hold_screen`，`tui.py:125-149`）

| 原版硬约束（`tui.py:125-149`） | ratatui 等价 |
|---|---|
| 不画 "done" 帧（会把光标移到屏幕下方 → 滚一行，`tui.py:132-137`） | 不使用 `Terminal::draw` 之外的收尾动作；不 `terminate` 每次 read |
| 永不离开 alt screen（`tui.py:148`） | 只在进程退出时 `LeaveAlternateScreen`（`ui.py:1592`） |
| 清屏用绝对定位（`tui.py:139-145`，"resize 后相对移动会画歪"） | `terminal.clear()`（= `MoveTo(0,0)+Clear(All)`），**不要**用 `Clear(ClearType::FromCursorDown)` |
| resize 后重画 | ratatui 在 area 尺寸变化时会清屏；但**派生行不会被重建**，所以上面的 `reflow` 必须在 draw 之前跑 |

**退出序列（有 PTY 测试盯着，`test_fullscreen.py:36-41`）**：`\x1b[?1049l` 离开 alt screen + `\x1b[?7h` 恢复自动换行 + `\x1b[?25h` 显示光标（`ui.py:1589-1592`）；然后把最后 `SCROLLBACK_LINES=5000` 行（`ui.py:84`）逐行写到 stdout，每行 `rsplit("\r",1)[-1] + "\x1b[0m"`（`ui.py:1595-1596`，去掉进度条重绘留下的 CR 段），最后一行 goodbye（`ui.py:1600-1606`）。crossterm 侧对应 `LeaveAlternateScreen`、`EnableLineWrap`、`Show`，并且**必须** `DisableMouseCapture`（1000/1003/1006）与 `DisableBracketedPaste`（2004）——测试逐个断言（`test_fullscreen.py:39-41`）。

**怎么验证**：直接移植 `test_tui_fixes.py:510-520`：

```
80x20 屏 → 打印 60 行超宽文本 → view(20) → scroll(40) → view(20) → 记下 top 行内容
→ reflow(60) → view(20) → 断言 offset > 0 且 top 行里仍有原 top 的标识词
```

再加一条原版没有但必须有的：**未滚动时 reflow 必须回到最新**（`offset==0` 分支），以及 **ctrl+o 的 `force=true` 必须无视 offset 回最新**（`ui.py:1465` + `tui.py:206-207`）。

### 1.3 rich 渲染能力 → ratatui 映射

总原则：**所有输出统一走"按宽度渲染成 `Vec<Line>`"这一层**（等价 `console.render_lines(..., pad=False)`，`ui.py:444`）。ratatui 的 Widget 需要 `Frame`/`Buffer`，没法直接充当"可按任意宽度重新渲染的块"，所以：

- 行内样式（Markdown 内联、thread 前缀、footer/menu/help/stage）**自己拼 `Line`/`Span`**；
- 重表格/重换行类（Markdown 表格、`/status` 的 `Table.grid`、`/help` 多列表、diff 网格）用 **scratch Buffer 桥**：`Buffer::empty(Rect::new(0,0,width,h))` → 把 `ratatui::widgets::Table`/`Paragraph` 渲染进去 → 再遍历 cell 合并成 `Vec<Line>`。

```
fn buffer_to_lines(buf: &Buffer) -> Vec<Line<'static>> {
    // 每个 cell：symbol + style；宽字符占两格，第二格 symbol 为空 ⇒ 跳过
    // 同一 (fg,bg,modifier) 的连续 cell 合并成一个 Span，避免退化成逐字符 Span
}
```

**限制（实测前先记住）**：scratch Buffer 里 `set_string` 会截断超宽内容、宽字符写成"首格有 symbol + 次格空"，合并时必须跳过空 symbol，否则快照里会出现重复空格；Buffer 无法表达"一行比面板更宽"（原版 `Window(..., wrap_lines=False)` 也是截断，行为一致，可以接受）。

逐项映射：

| 能力 | 原版 | Rust 落法 | 必须保留的细节 |
|---|---|---|---|
| 文本/Style | rich `Text`/`Segment`/`Style`（`ui.py:455-462`） | `Line<'static>`/`Span<'static>`/`Style` | `dim` 在本项目里是**颜色**（`#9C9CA1`，`style.py:50`）不是 faint 属性（`rich_theme` 里 `"dim": p["dim"]`，`style.py:127`）；只有 headless spinner 默认画笔用 `\033[2m`（`ui.py:482`） |
| Markdown | `Md` 覆写 6 个元素（`ui.py:266-320`）、`hyperlinks=False`（`ui.py:322-324`） | `pulldown-cmark`/`comrak` 事件流 + 自写 renderer（块间距、列表、表格、围栏） | 标题不带 `#` 且左对齐（`ui.py:266-269`）；h1 = bold+italic+underline，h2–h6 = bold（`style.py:132-133`）；列表 bullet 换成 `- `、续行 2 空格、有序号右对齐 `len(str(last))+2`（`ui.py:281-296`）；`hr` 固定画 `---`（`ui.py:313-315`）；**不要发 OSC 8**，链接显示"文字 + 地址"（`ui.py:322-324` 的注释） |
| 代码块 | 语言 ∈ {"",text,default,plaintext} → 纯文本 `markdown.code` 色、**不缩进不加框**；否则 `Syntax(word_wrap=True, background_color="default")`（`ui.py:272-278`） | 纯文本分支直接 `Span(fg=code)`；高亮分支见下一行 | 无底色（`background_color="default"`）、按面板宽度折行 |
| 语法高亮 | pygments + `ANSISyntaxTheme`（`style.py:140-155`） | `syntect`/`two-face` + **按调色板生成的 tmTheme** | 明确不用 monokai 之类现成主题（`style.py:141-143`：为单一背景设计，另一种背景读不清）。token 规则照 `style.py:145-155`：Comment=dim+italic、Keyword=accent、Keyword.Constant=num、Name.Function/Class/Decorator/Attribute=code、Name.Tag=accent、String=str、Number=num、Error=err、Generic.Inserted/Deleted=add/del、Generic.Prompt=shell。未知语言必须**退化成纯文本而不是报错**（上游只有 4 个语言名走纯文本，其余交给 rich 处理，行为要用 golden 确认） |
| 表格 | `box.SQUARE` + `show_lines=True` + border=rule + 表头居中（`ui.py:299-310`） | scratch Buffer + `Table`（`BorderType::Plain` 即 SQUARE 风格），或自绘 | `show_lines=True` 意味着**每行之间都有横线**；表头居中（`heading.justify="center"`）；边框色 = `rule` |
| CJK 断行 | monkeypatch `rich._wrap.words`（`style.py:25-41`） | 自写分词 + 自写折行 | 规则：CJK 每字自成一词；开标点粘后一个字；闭标点粘前一个字（`style.py:26-29`）。折行必须 `fold`（单词超宽按格硬切，等价 `tui.wrap`，`tui.py:1391-1406`）。**不要**用 `textwrap`/英文断词 |
| cell 宽度 | `get_cwidth`（`tui.py:77-122`、`tui.py:384-391`） | `unicode-width` | `unicode-width` 对 ZWJ emoji 与 rich `cell_len` 可能不一致 ⇒ 用 golden 夹具校准（见 §4.4） |
| 双色板主题 | `PALETTES`（`style.py:48-60`）、`rich_theme`（`style.py:125-137`）、`pt_style`（`style.py:158-170`） | 常量表 + `Theme`/`InputStyle` 两套 token 表 | 用色纪律（`style.py:6-8`）：光谱只在启动画面出现一次；绿/红/琥珀**只**表示 ok/error/warning。`/theme` 切换要把色板推到输入区并整体重画（`ui.py:1322-1334`，注意它用 `preserve_view=True`，`tui.py:488` 决定了不做 `offset=0`） |

**两个最容易漏的行级规则（都在 `gutter`，`ui.py:439-462`）**

1. **有背景色的行不 rstrip**：尾部空白段若带非默认背景就保留（`ui.py:552-555` + `_shaded` `ui.py:465-467`），否则 diff 的底纹会被截断在文字右边，`pad_right` 到边距的效果就没了（`ui.py:505`）。
2. **去掉首尾空行**：`while rows and not rows[0]: pop(0)`（`ui.py:451-454`），因为 rich 会在列表/表格上下塞空行，不去掉就出现 `\n\n\n`（上游断言见 `test_tui.py:64-71`）。

另外两条既有的排版常量：工具头右边界 `edge = min(width, 110) - 1`（`ui.py:928`）；`fit(text,width)` 截到 `width-1` 再补 `…`（`tui.py:112-122`）。

### 1.4 布局映射（prompt_toolkit HSplit → ratatui Layout）

自下而上（`tui.py:1239-1255`，高度见规格 §1.2）：L0 日志（剩余全部，仅全屏）→ L1 忙线 1 行 → L2 活动行（自适应 + 1 行空，仅 `busy & ~staging`）→ L3 舞台 `meter::STAGE_ROWS=4`（仅 staging）→ L4 上分隔线 1 → L5 输入框 `1..=12`（或搜索框 1 行）→ L6 下分隔线 1 → L7 补全菜单（≤8 行）/ L8 帮助（分页）/ L9 footer 1 行。

ratatui 落法要点：

- **条件容器等价**：prompt_toolkit 的 `ConditionalContainer` 不占位；ratatui 的 `Constraint` 一旦写了就占位。所以**先算高度再建 Layout**：`let rows = 1 /*L1*/ + if busy&&!staging {activity_h+1} else {0} + if staging {4} else {0} + 1 + input_h + 1 + menu_or_help_h + footer_h`。用 `Constraint::Length` 逐段拼，最后一律 `Constraint::Min(0)` 给日志。
- `dont_extend_height`（`tui.py:1233`、`1241-1242`、`1249`）等价于"按内容量高度"：活动行/菜单/帮助要自己先算出行数（活动行含工具 tail、排队消息，最多 `TAIL_LINES=4`，`ui.py:93`、`ui.py:1371`）。
- 输入框 `Dimension(min=1,max=12)` + `wrap_lines=True`（`tui.py:1232-1233`）：先按 cell 宽度折行算行数，再 clamp 到 12；`get_line_prefix` 的逻辑是首行 `› `（accent.bold），续行两空格（`tui.py:1220-1223`），shell 模式下**不画** `› `（`tui.py:1222`，`!` 由 `ShellMark` 着色，`tui.py:538-550`）。
- 搜索框、帮助分页、菜单窗口、picker 紧凑页的高度都依赖 `_rows()`/`_columns()`（`tui.py:1715-1719`、`tui.py:1490-1494`、`tui.py:1257-1261`，失败回退 24/80）。ratatui 直接用 `frame.area()`。

### 1.5 动画（照抄数值，不要"重新设计"）

| 时钟 | 值 | 出处 |
|---|---|---|
| 整屏兜底重绘 | 0.12s | `tui.py:725` |
| 活动行 | 30fps（仅 busy），否则 0.1s 轮询 | `tui.py:739-746` |
| slam | 60fps 绘制 / 30fps 关键帧 | `meter.py:22-28`（`FPS=30, REFRESH=60`）、`tui.py:845-856` |
| 呼吸点 | `BREATH=2.6s` 正弦 | `meter.py:26`、`ui.py:1349-1350` |
| shimmer | `SWEEP=3.0s`，`period=max(3, (n+8)/9)` | `meter.py:26`、`meter.py:74-84` |
| 运行中命令 tail | 0.2s 缓存，key=(path,size,int(t*5)) | `ui.py:587` |
| ctrl+o 时输出增长 | 0.5s | `ui.py:1608-1616` |
| picker/wait 内部刷新 | 0.12s | `tui.py:1686`、`tui.py:1471-1487` |

实现要点：把"帧号"而不是"墙钟"作为绘制输入（`meter::Slam::clock()` 已经是 `(now - t0) * FPS`，`meter.py:143-145`），测试时注入时钟即可逐帧比对，不必 sleep。

### 1.6 三种模式的能力矩阵（Rust 必须真的分出三档）

判定在 `ui.py:1201`：`console is None && stdout.isatty() && stdin.isatty()` → 全屏；否则若外部传了 console → inline；否则 → 管道。

```
enum Mode { FullScreen, Inline, Pipe }
```

| 能力 | FullScreen | Inline | Pipe |
|---|---|---|---|
| 日志模型 / `LogState` | 有（`live_blocks=true`，`ui.py:1214`） | 无 | 无 |
| 工具调用 | 延迟打印、可折叠（`ui.py:939-995`） | bash 头立即打印、无折叠；`ctrl+o` 变成"打印最后一条命令全部输出"（`ui.py:1454-1459`） | 立即打印（`ui.py:974-981`） |
| Ctrl-F 搜索 | 有（`tui.py:767-794`） | flash "Search works on the full screen…"（`tui.py:768-771`） | 无输入区 |
| 鼠标 | 可选（`/mouse`，`tui.py:73`） | 无 | 无 |
| spinner | 不画（`draw_spinner=False`，`ui.py:1209`） | 不画 | 仅 `isatty` 时画到 stderr（`ui.py:483`） |
| 输出交织 | 进日志 | `patch_stdout(raw=True)` 包主循环（`ui.py:1621`） | 直写 |
| 尺寸回退 | 实际尺寸 | 实际尺寸 | 80×24（`tui.py:1257-1261`、`tui.py:1715-1719`） |
| banner | 日志里从空开始（`ui.py:1487-1488`） | 清屏 + 清 scrollback（`ui.py:1489-1493`） | 只打一个空行（`ui.py:1494-1495`） |
| `-p --json` | — | — | `JsonEvents`，`JSON_SCHEMA=1`（`ui.py:3213-3248`） |

inline 模式的 `patch_stdout` 在 ratatui 下对应 `Terminal::insert_before(...)`（把 worker 输出插到内联区上方），这是 inline 模式唯一正确的做法；`Pipe` 模式干脆不建 `Terminal`，直接往 `Box<dyn Write>` 写。

---

## 2. 输入时序

### 2.1 原版到底承诺了什么

- `ttimeoutlen=0.1`：**单独的 Esc 立刻生效**；`timeoutlen=0.15`：Esc 之后跟 Enter 仍能组合成"插入换行"（`tui.py:735-736` 的注释就是这句话）。
- 模态框把 Esc 标成 `eager=True`，且 `_modal` 把 `ttimeoutlen` 调到 `0.05`：`secret`/`ask` 的 Esc（`tui.py:1620`）、picker（`tui.py:1554`）、`wait`（`tui.py:1675`）、搜索态的 Esc（`tui.py:1202`）。`test_tui_fixes.py:390-401` 断言"Esc 离开密钥框 < 0.6s"——这就是 eager 的验收。
- Esc 本身有**优先级链**（`tui.py:1064-1080`）：菜单开 → 关菜单；帮助开 → 关帮助；busy → 中断；距上次 Esc < 1.0s → 有文本清空否则返回 `REWIND`；否则记时间 + flash "Esc again to …"。
- Esc 前缀的绑定一共 5 个，是封闭集合：`escape enter`（`tui.py:1038`）、`escape p`/`escape P`（`tui.py:1088-1089`）、`escape up`/`escape down`（`tui.py:1169`、`tui.py:1175`）。

### 2.2 crossterm 的差异（必须先承认）

`crossterm` 没有 `ttimeoutlen`/`timeoutlen`：它给的是**已解析的 `Event`**，Esc 就是 `KeyCode::Esc`，没有"等 100ms 看后面跟不跟键"的概念；也没有 `eager` 标记。因此必须自己造这两样东西：

1. **Esc 挂起 + 100ms 定时器**（对应 `ttimeoutlen`）；
2. **Esc 前缀表**（对应 prompt_toolkit 的按键序列，而不是通用 trie——只有 5 个键，静态表就够）；
3. **模态 state 下的"立即解析"标志**（对应 `eager`）。

### 2.3 Esc 挂起状态机（关键设计）

```
struct EscGate { pending: Option<Instant>, deadline: Duration /*100ms；模态下 0*/ }

on_key(k):
  if let Some(t0) = gate.pending.take() {
      if let Some(bind) = ESC_PREFIX.get(&k) { fire(bind); return; }   // Alt-Enter / Alt-P / Alt-Up …
      // 不是组合键 ⇒ 那个 Esc 就是单独的 Esc，先按 Esc 链处理，再处理 k
      fire_lone_esc();  // 内部含 <1s 双击判定（tui.py:1072）
      return dispatch(k);
  }
  if k == Esc && !state.eager_esc {
      gate.pending = Some(now);
      return;                       // 不动作，只挂起
  }
  dispatch(k);
```

**必须加的快速路径（否则 Alt-Enter 会明显变慢）**：终端把 `ESC` `\r` 放在同一次读里时，crossterm 会**同时**产出两个 `Event`。所以收到 Esc 后先做一次 `event::poll(Duration::ZERO)`：

```
if poll(ZERO)? { /* 同批还有事件：立刻按上面的组合逻辑解析，不 arm 定时器 */ }
else { arm(100ms) }
```

这样"用户在同一个按键批里送出 Esc+Enter"是零延迟的，而"真的只按了 Esc"最多等 100ms（原版也是 100ms）。**不要**用 `timeoutlen=0.15` 当唯一超时，否则单按 Esc 会迟滞 150ms，且 `Esc Esc` 的第二击会被吞。

**事件循环骨架**

```
loop {
  drain_agent_events();                                  // try_recv 到空
  let now = clock.now();
  expire_timers(now);                                    // esc 截止、flash 到期、动画节拍
  let tick = if busy { 33ms } else if slam { 16ms } else { 120ms };
  let wait = min(tick, next_timer_deadline - now);
  if event::poll(wait)? { let ev = event::read()?; on_event(ev); }
  advance_animations(now);
  if dirty_or_animating { terminal.draw(|f| ui(f, &state))?; }
}
```

`next_timer_deadline` 至少要覆盖：Esc 挂起截止、`flash_until`（`tui.py:877-879`）、`last_esc/last_ctrl_c/last_ctrl_d` 不需要定时器（只在按键时比较）、slam 总长 `meter::TOTAL`（`meter.py:25`）、picker/wait 的旋转帧。

`Event::Key` 在 Windows 上会有 `KeyEventKind::Release`（`PushKeyboardEnhancementFlags` 打开时），**必须先过滤 `kind == Press`**，否则一个键触发两次——这是 Windows 特有的崩溃源（会双发消息）。

### 2.4 四个双击窗口（一个都不能改）

| 窗口 | 阈值 | 语义 | 出处 |
|---|---|---|---|
| `Esc` 两次 | < **1.0s** | 清空输入（存入历史，`clear_input`）或返回 rewind；消费后把 `last_esc` 归零 | `tui.py:1072-1080`、`tui.py:858-862` |
| `Ctrl-C` 两次 | < **1.5s** | 第二次 `EOFError` 退出；第一次 flash "Press Ctrl-C again to quit"（1.5s） | `tui.py:1105-1109` |
| `Ctrl-D` 两次（仅 busy） | > **3.0s** 才 flash | busy 时 3s 内第二次就"停下并退出"；空闲时立即退出 | `tui.py:1111-1120` |
| 鼠标双击 | < **0.4s** 且同一格 | 选中 `WORD` 覆盖的词 | `tui.py:72`、`tui.py:336-343`、`tui.py:72` |

配套的 flash 时长（属于手感，别乱改）：默认 4.0s（`tui.py:877`）、"Esc again" 1.0s（`tui.py:1080`）、"Ctrl-C again" 1.5s（`tui.py:1109`）、Ctrl-D 3.0s（`tui.py:1118`）、"Copied N characters" 2.0s（`tui.py:733`）。

**状态位置陷阱**：这四个时间戳是 `InputArea` 的字段（`tui.py:709-717`），而 `InputArea` 在 `make_prompt()` 里**只创建一次**（`ui.py:1477`），`read()` 每次只重置 buffer/menu/help/finding/offset（`tui.py:749-757`）。所以**双击窗口跨 read 存活**（picker 关闭后立刻双击 Esc 仍算双击）。Rust 里若把输入状态塞进"每次 read 新建的 struct"，这个行为就丢了。

### 2.5 `CSI 13;N u` / `CSI 27;N;13~` 的显式解析

原版把这两族序列直接改映射表（`tui.py:59-62`）：

```
for _mod in "235":  # Shift=2, Alt=3, Ctrl=5
    ANSI_SEQUENCES[f"\x1b[13;{_mod}u"] = ANSI_SEQUENCES[f"\x1b[27;{_mod};13~"] = Keys.ControlJ
```

即 Shift-Enter / Alt-Enter / Ctrl-Enter 一律当"插入换行"，否则 prompt_toolkit 把它们当普通 Enter，**半截消息就被发出去了**（`tui.py:59-60` 注释）。

Rust 两条路，按保真度取舍：

- **路 A（推荐先做）**：启动时 `PushKeyboardEnhancementFlags(DISAMBIGUATE_ESCAPE_CODES)`，退出时 `Pop`。这样终端用 kitty 键盘协议把 Shift/Ctrl/Alt-Enter 送成带修饰的 Enter，crossterm 解析成 `KeyEvent{code: Enter, modifiers: SHIFT|ALT|CONTROL}`；把"Enter + 任一修饰（SHIFT/ALT/CONTROL）"映射为插入换行即可，等价于原版的 `N∈{2,3,5}`。**优点**：无需字节级解析；**代价**：依赖终端支持该协议（Windows Terminal 新版支持，ConPTY 下需实测）。
- **路 B（要 100% 保真时）**：自己拿 tty fd 做输入层，用 `vte` 做 VT 状态机，把 `CSI 13;N u` / `CSI 27;N;13~` 直接识别（这同时解决了 §3 的 OSC 11/2031 过滤问题，等价 `ColorParser`，`terminal_theme.py:19-61`），再把事件喂给上层。工作量明显更大，但这是唯一能"原样"的路径。

两条路都必须有验收：`test_tui_details.py:236-241` 的移植版——依次发送 `\x1b[13;2u` 与 `\x1b[27;2;13~`，断言输入框变成 `"a\nb"` 且 `turns_started == 0`。

### 2.6 其它输入语义（易丢）

- `BracketedPaste`：先 `\r\n`/`\r` 归一为 `\n` 再交给 `on_paste`（`tui.py:1206-1211`）；搜索态里换行变空格（`tui.py:1208-1210`）。
- 占位符不可分割：`[Pasted text #n +M lines]` / `[Image #n]`（`tui.py:69`、`tui.py:576-694`），Backspace/Delete 整体删除（`tui.py:1044-1050`），vi 的 `d/c/y` 在被选区内触碰占位符时扩到整体（`tui.py:944-979`）。**建议**文本表示直接用 `Vec<Edit>`/token 序列，别在 `String` 上做偏移修补。
- 提交去重：仅当与历史最后一条不同才写入（`tui.py:913-922`），写之前先 `for_history()`（展开粘贴、图片变路径、剪贴板图丢弃，`ui.py:1424-1430`）。
- 主循环哨兵：`REWIND/HISTORY/MODEL`（`tui.py:65-67`）→ Rust `enum ReadResult { Text(String), Rewind, History, Model, Eof }`（`ui.py:1638-1647`）。
- `Ctrl-Z` 挂起：有 `SIGTSTP` 才做（`tui.py:1052-1056`）；Windows 无此概念 → 忽略。

---

## 3. Windows 原生（已拍板：要做）

上游在 win32 直接 `return 2`（规格 §6.2 引 `cli.py:992-1001`），所以这一节全是**能力扩张**，但渲染与键位语义不得变（规格附录决策 2）。

### 3.1 替换矩阵

| 依赖点 | 原版 | Windows 落法 | 退化 |
|---|---|---|---|
| raw 模式 / 窗口尺寸 | `termios`/`tty.setcbreak`/`select`（`style.py:66-93`）；prompt_toolkit 的 raw（`ui.py:2029`） | crossterm 的 `enable_raw_mode` / `window_size`（ConPTY 下可用） | 无 |
| OSC 11 背景探测 | `\x1b]11;?\x1b\\` + 0.2s 超时读（`style.py:66-93`、`terminal_theme.py:102-103`） | 不发；用 `COLORFGBG`（Windows 通常没有）→ 默认 dark；或配置 `/theme` | **必然退化**：`auto` 主题在 Windows 上基本只会得到 dark。文档须写明 |
| mode 2031 外观订阅 | `terminal_theme.py:81-101` + `ColorParser` 过滤回报（`terminal_theme.py:19-61`） | 不做（crossterm 不暴露字节钩子，回报会被当成按键） | **必然退化**：运行中切换系统主题不会跟随；`/theme auto refresh()` 无效 |
| 剪贴板写 | `pbcopy`/`wl-copy`/`xclip` → 否则 OSC 52（`tui.py:522-535`） | Win32 剪贴板（`arboard` 或 `windows` crate 的 `OpenClipboard/SetClipboardData(CF_UNICODETEXT)`）；OSC 52 作兜底 | 无（比原版好） |
| 剪贴板取图 | 仅 darwin/linux（`inputs.py:183-215`），Windows 返回 `None` | `arboard::get_image()`（RGBA→PNG 编码），或 `CF_DIB` 转换 | 无（能力扩张；注意 PNG 编码要在 Rust 侧做） |
| `!命令`/工具执行 | `bash -lc`，`start_new_session=True`（`inputs.py:229-250`） | Git Bash 的 `bash -lc`（同 Kimi Code 做法）优先，找不到再 PowerShell `-NoProfile -Command` | **退化**：没有 Git Bash 时命令语法/路径语义不同，`WRITES` 正则（`ui.py:359`）与 `command_kind`（`ui.py:362-372`）的 shell 词汇需按 shell 类型分支 |
| 进程组 / 停止 | `os.killpg(SIGTERM)→2s→SIGKILL`（`inputs.py:260-270`） | Job Object（`AssignProcessToJobObject` + `TerminateJobObject`），或 `taskkill /T /F` | 无（语义可对齐；但"2s 宽限"要自己实现） |
| 通知 | `osascript`（仅 darwin）/ 其余响铃 `\a`（`ui.py:1870-1881`） | 保留响铃；可选 WinRT toast | 可接受 |
| 挂起 | `SIGTSTP`（`tui.py:1052-1056`） | 忽略该键 | 退化（无害） |
| 集成终端 PTY（web） | `os.openpty` 等，`os.name != "posix"` 抛错（`terminals.py:20-21`） | `portable-pty`（ConPTY）；窗口尺寸夹取 `rows 2..200 / cols 10..500`（`terminals.py:90-96`）、初始 30×100（`terminals.py:30`）、关闭 `SIGHUP→SIGKILL`（`terminals.py:98-108`）要对应实现 | 与 TUI 无关，可后做 |
| 编辑器启动 | 按 exe 名给"跳到末尾"参数：vim/nvim `+normal! G$`、vi/pico `+N`、nano `+N,C`、emacs/micro `+N:C`（`tui.py:553-573`） | 按 exe 名分派；`notepad` 无此约定 → 不传位置 | **退化**：Windows 上 Ctrl-G 不保证光标停在末尾 |
| 会话锁 | `fcntl`（规格 §6.2） | 命名 mutex / 独占打开 | 无 |
| PTY 自动化测试 | `os.openpty`+`fcntl`+`termios`（`pty_driver.py:19-23`） | ConPTY（`portable-pty`），断言方式必须换：见 §4.3 | **测试侧退化**（见下） |

### 3.2 必然退化清单（写进 CHANGELOG 与 docs）

1. `theme: auto` 在 Windows 上不跟随系统外观（无 OSC 11 / 2031），只会落到 dark 或显式配置。
2. 运行中终端外观变化不触发重画（`/theme auto refresh` 无效）。
3. 无 Git Bash 时 `!命令` 与 `bash` 工具的行为不等价（PATH、引号、`&&`、heredoc）。
4. Ctrl-G 编辑器定位精度依赖具体编辑器。
5. `Ctrl-Z` 挂起不存在。
6. OSC 52 兜底在 Windows Terminal/ConPTY 下多不可用——好在 Win32 剪贴板可用，实际不退化。
7. ConPTY 会**重新渲染**子进程输出，所以"断言原始转义序列"的测试（`test_fullscreen.py:36-45` 那种）在 Windows 上不成立，只能断言解析后的屏幕内容。

---

## 4. 验证方案

### 4.1 先把边界抽象成可注入（这是全部自动化测试的地基）

上游靠两种驱动：`repl_driver.py` 用 `create_pipe_input()` + `DummyOutput` 在**同进程**驱动（`repl_driver.py:25-36`，注意 `Console(file=buf, force_terminal=False)` ⇒ 永远走 inline，`repl_driver.py:30-31`），`pty_driver.py` 起真进程 + 真 PTY（`pty_driver.py:17-40`）。Rust 建议同样分两层，但把边界做成 trait：

```
trait Clock   { fn now(&self) -> Instant; }              // 测试用可 advance 的假钟
trait Input   { fn poll(&mut self, d: Duration) -> bool; fn read(&mut self) -> Event; }
trait Output  { fn size(&self) -> Size; fn write_raw(&mut self, s: &str); }
struct Caps   { tty_in: bool, tty_out: bool, color: ColorSystem }   // 决定 Mode，可注入
trait EventSource { fn try_next(&mut self) -> Option<AgentEvent>; }  // 假 agent，不碰网络
```

**推荐**：主验收用"**事件流注入**"（in-process，确定性），PTY/ConPTY 只用来验"进程退出后终端状态"和"字节级按键解析"这两类**只能端到端看**的东西。理由：上游 73 个 TUI 测试里绝大多数是 in-process（`repl_driver`），只有 3 个用 PTY（`test_fullscreen.py` 全文），因为 PTY 测试慢且易 flake（`test_fullscreen.py:56` 那句"a full redraw makes text contiguous"就是在跟 PTY 的增量重画较劲，要靠 `\x0c` 强制全屏重画才能稳定断言）。

### 4.2 非 TTY / 管道降级的自动化

1. **三档模式都要能强制**：用 `Caps` 注入，而不是真的靠 `isatty`。用例矩阵：`(console=None, tty_in=T, tty_out=T) → FullScreen`；`(console=None, T, F) → Pipe`；`(console=Some, T, T) → Inline`（对应 `ui.py:1201` 的三分支）。
2. **Pipe 模式断言**（用 `std::process::Command` 真管道，最贴近现实）：
   - 输出里**不含** `\x1b[?1049h`/`\x1b[?1049l`、不含光标定位 `\x1b[<r>;<c>H`；
   - 含 banner 的空行、含 `status_text` 那一行（`ui.py:193-195`）；
   - `-p --json`：stdout **每一行都是合法 JSON**，首行 `{"type":"session","schema":1,…}`、末行 `{"type":"result",…}`（`ui.py:3045-3046`、`ui.py:3072-3077`）；`stream` 事件的映射只出 `text`/`reasoning`（`ui.py:2997`、`ui.py:3007-3010`），其余 event 丢弃。
3. **尺寸回退**：给 `Output::size()` 返回 `Err`，断言渲染用 80×24 且不 panic（对应 `tui.py:1257-1261`、`tui.py:1715-1719`）。
4. **inline 模式的 `patch_stdout`**：worker 打印必须出现在输入区**上方**且不撕坏输入框——用 `insert_before` 实现后，断言 `Buffer` 里输入行仍在底部。

### 4.3 键位与斜杠命令的行为清单 → 可执行验收

**组织方式**：把规格 §2.1 / §2.3 / 规格 §3.1–3.2 的每一行做成数据表，一张表一个测试文件，行即用例。上游其实已经这么做了（`test_tui_fixes.py` 42 个用例、`test_tui_details.py` 14 个、`test_tui_audit.py` 13 个，函数名基本就是行为清单），可以直接拿来做对照表。

```
struct KeyCase { keys: &'static [Key], setup: Setup, expect: Expect }
enum Expect { Buffer(String), ReadResult(ReadResult), Submitted(String),
              Flash(&'static str), LogContains(&'static str), Quit, Interrupted, Nothing }
```

**时间相关的用例必须用假钟**（这是相对上游的改进）：

```
harness.key(Esc); harness.advance(500ms); harness.key(Esc)   → ReadResult::Rewind   (tui.py:1072)
harness.key(Esc); harness.advance(1500ms); harness.key(Esc)  → 不 rewind，只是两次"记时间" (tui.py:1072)
harness.key(CtrlC); harness.advance(1.4s); harness.key(CtrlC) → ReadResult::Eof     (tui.py:1105)
harness.key(CtrlD)  /*busy*/ ; advance(2s); key(CtrlD) → 不退出，只是再 flash；advance(4s) 后 → 退出 (tui.py:1111-1120)
```

上游对应测试里是 `time.sleep(0.2)` 后抢时间窗（`test_tui_fixes.py:397-401`），在 CI 上偶发慢机就翻车；假钟让这些用例 100% 确定。

**斜杠命令验收**：断言"渲染出来的文本包含某句"最省事也最贴行为（上游 `said()` 就是这个，`test_tui_fixes.py:58-59`）。但要把文案集中成常量模块，并**同时**用它生成一个"文案清单"快照，规则差异（大小写、标点、`·` 分隔符）就会在快照 diff 里暴露。重点覆盖验收（都对得上规格 §3）：

- 分派顺序（`ui.py:1683-1742`）：首字符空白 → 当消息；`!`/`!!`（`ui.py:1744-1782`）；别名 `ALIASES`（`ui.py:86`）；未知命令回填 + 近邻建议（`ui.py:1714-1720`）；自定义命令/技能展开（`ui.py:1711-1713`）。
- busy 白名单 `BUSY_OK` 11 条（`ui.py:1274-1275`），其余回填并提示（`ui.py:1274-1279`）。
- `/undo` 二次确认"保持文件"在第一位（`ui.py:2149-2151`，验收 `test_tui_fixes.py:480-492`）。
- `/copy`、`/diff`、`/fork`、`/new`、`/theme`、`/mouse`、`/vim`、`/resume` 的 c-a/c-r/c-d（`ui.py:2748-2751`）。
- 退出路径：`/quit`、Ctrl-D、Ctrl-C×2 都要断言 `rc == 0` 且**终端恢复**（见下）。

**PTY / ConPTY 只验这三类**：

1. 退出后终端状态：`mode(1049)==false`、`mode(7)==true`、`mode(25)!=false`、鼠标 1000/1003/1006 关、2004 关（逐条照 `test_fullscreen.py:36-41`）。
2. 字节级解析：真发 `\x1b[13;2u`、`\x1b[27;2;13~`、`\x1b`（单独 Esc）、`\r`（Enter）等，验 §2.5。
3. 真进程下的窗口尺寸变化（发 `SIGWINCH`/`TIOCSWINSZ`）+ 滚回锚定（§1.2）。

Windows 侧：ConPTY 会重画输出，**不能**再断言原始序列，改用 VT 解析器（`vt100`/`alacritty_terminal`）把输出流还原成屏幕文本再断言；或者干脆把这三类测试标 `#[cfg(unix)]`，Windows 用"注入 Caps + 不真起 PTY"覆盖。

### 4.4 渲染快照测试：可行，但只能快照"我们的行数组"

**可行的做法**

- 一级（语义）：快照 `LogState::lines`，dump 成 `Vec<String>`（丢样式）。这是最有价值的一层，因为它就是"折叠/reflow/回滚"的正确性所在，且与终端无关。
- 二级（样式）：dump 成 `Vec<(String, StyleKey)>`，`StyleKey` 是 `(fg,bg,bold,italic,underline,reversed)` 的紧凑编码。用来锁死调色板（`style.py:48-60`）与主题 token（`style.py:125-137`）。
- 三级（视口）：`TestBackend` 的 `Buffer` dump（ratatui 自带），只用于验证布局（各分区 Rect、footer 只占 1 行、输入框 clamp 到 12 行）。

**边界（不写清就会写出"假红"的测试）**

1. **Buffer 只有视口**：缓冲里看不到滚动历史。折叠/历史重排必须在一级（`lines`）断言。
2. **宽字符**：Buffer 里宽字符首格有 symbol、次格 symbol 为空，dump 时跳过空 symbol，否则每个汉字后面多一个空格。
3. **diff 渲染 vs 全量渲染**：快照 Buffer 而不是字节流；`test_fullscreen.py:56` 那种"靠 `\x0c` 强制全量重画"的技巧在 Buffer 快照下不需要。
4. **不要快照动画中间帧**：slam/spinner/shimmer 只对**函数**做单测（上游 `test_meter.py` 就是这种：`bar_width` 分档、`edge` 曲线、`shimmer` 长度），帧级快照只会锁死无关的浮点噪声。
5. **样式快照要区分"有背景色的行不 rstrip"**：diff 行末尾的空格带 bg 是有意义的（`ui.py:446-449`、`ui.py:2960`），快照必须保留尾部空格，否则这条规则永远测不到。

**最强的做法：从上游生成 golden，而不是凭想象写期望值**

写一个**一次性**脚本（不进产品代码），用上游 rich 渲染同一批夹具并 `export_text()`：

```
夹具：markdown 样例（标题/列表/围栏/表格/hr/链接/中文长段）、
      工具头三种（bash 单行/多行/超宽）、命令组摘要三种（运行中/完成/含失败）、
      diff 视图、/status 网格、footer 在 width ∈ {40,56,70,80,100,140} 的 5 档降级、
      picker 在 4 种 (width,height) 下的 short/stacked/compact 三态
落盘：tests/golden/*.txt
```

上游 `test_wrap.py:16-19` 已经示范了怎么用 `Console(record=True).export_text()` 抓渲染结果，`test_tui_fixes.py:377-386` 示范了怎么抓 footer 片段。Rust 侧断言"逐行相等"，不相等就把两边 dump 并排打印。这样 rich 的间距怪癖（列表前后空行、表格 `show_lines` 的接线方式、inline code 两侧空格）是被**实测**锁住的，而不是被某个人的记忆锁住的。

### 4.5 对照上游测试的移植清单

| 上游文件 | 覆盖 | Rust 对应 |
|---|---|---|
| `test_tui_fixes.py:510-520` | resize + 滚回锚定 | `log::tests::reflow_keeps_place` |
| `test_tui_fixes.py:377-386` | footer 5 档降级 + shell 模式单 `!` 标记 | `layout::tests::footer_*` |
| `test_tui_fixes.py:439-463` | 拖动复制剥 gutter + 双击选词 + `/mouse` | `log::tests::selection_*` |
| `test_tui_fixes.py:390-401` | Esc 立即离开密钥框 | `input::tests::esc_is_eager_in_modal` |
| `test_tui_details.py:219-245` | Ctrl-G 编辑器 + 两族 Shift-Enter | `input::tests::csi_u_*` |
| `test_tui_details.py:118-140` | Esc Esc 清空 + ↑ 取回 | `input::tests::esc_esc_*` |
| `test_wrap.py:22-33` | CJK 填满行 + 行首/行尾标点规则 | `wrap::tests::cjk_*` |
| `test_tui_audit.py:21-140` | 占位符不可分割（编辑/vi/undo） | `buffer::tests::tokens_*` |
| `test_fullscreen.py:28-45` | 退出后终端状态 + scrollback 回放 | `#[cfg(unix)] e2e::exit_restores_terminal` |
| `test_tui.py:64-71` | 回复上下无 padding | `render::tests::no_padding_around_replies` |
| `test_meter.py`（83 行） | 进度条分档 / slam 曲线 / shimmer | 逐函数移植 |

---

## 5. 最容易写错的 5 点（含后果）

### ① 折叠不是"打印后折叠"，是"先占一个可重画的块"

- 正确：块 = 闭包 + 稳定索引 + dirty 重画（`ui.py:327-346`、`tui.py:423-425`、`ui.py:339-342`）。
- 写错：append-only 行数组。后果**立刻可见**：命令跑完屏幕上同时有 `$ cmd`（Running）和 `Ran 2 shell commands` 两行——源码注释点名的就是这个 bug（`ui.py:620-622`）；`ctrl+o` 只能往后追加，展开不了历史（`ui.py:1460-1465`）；重试时半条回复留在屏上（`ui.py:736-740`）；`/undo`、rewind 后的整屏重画没法做（`ui.py:2112-2123`）。
- 自检：写一条"工具调用前后总行数只增 1 行"的测试，append-only 实现会直接红。

### ② footer 是"先缩进度条，再依次放弃"，而且 `bar_origin` 会被 slam 复用

- 顺序必须是：`(bar,cost,hint,box) → (0,cost,hint,box) → (0,0,hint,box) → (0,0,flash,box) → (0,0,flash,0)`（`tui.py:1358-1360`）；每档先按 `nominal = meter.bar_width(width, kind)`（`tui.py:1344`、`meter.py:105-111`）排版，超宽先 `n - over` 缩短但**不得低于 `BAR_MIN=8`**（`tui.py:877`、`tui.py:1363-1364`）；条缩到 0 时标签必须换成 `"{round(level*100)}% context"`（`tui.py:1347`）；`flash` 与搜索计数**永不被放弃**（`tui.py:1339`）；slam 播放期间 footer 里进度条位置要留空壳 `[(" ", " "*len(cells))]`（`tui.py:1351`）。
- 后果：`over` 少算 1 格 → footer 折成两行 → 布局每帧跳动、输入框被挤；`BAR_MIN` 忘写 → 窄终端上进度条和标签挤成一团；`bar_origin`（`tui.py:1370`）算错 → slam 从屏幕错误的列起飞/降落（`meter.py:251-280` 的 `origin`）。
- 自检：拿 `test_tui_fixes.py:377-386` 的 5 档快照，逐个宽度断言"footer 恰好 1 行 + 该出现/不该出现哪几段"。

### ③ 宽度变化锚定的是"第几块的第几行"，不是"第几行"

- 正确：`anchor = (n | starts[n] <= top 的最大 n, top - starts[n])`，重画后 `show_line(starts[n] + within, 0)` 并 clamp 到该块末行（`tui.py:457-473`）；滚回状态下 `write()`/`splice()` 要补偿 offset（`tui.py:184-185`、`tui.py:208-209`）；`force`（ctrl+o）反而要回最新（`tui.py:206-207`、`tui.py:488`）。
- 后果：用户翻着历史时改窗口大小，视口直接跳到最新输出（最容易被抱怨的那种"手感 bug"）；反之，用行号当锚点会在宽度变化后指到另一段文字中间——因为行号本身变了。
- 自检：移植 §1.2 那条测试，并额外断言"未滚回时 reflow 后 `offset == 0`"。

### ④ Esc 时序：立即处理会毁掉 Alt-Enter，长超时会毁掉 Esc

- 正确：Esc 挂起 + 100ms（`tui.py:735-736`）+ 5 键前缀表（`tui.py:1038`、`1088-1089`、`1169-1179`）+ 模态 eager（`tui.py:1202`、`1554`、`1620`、`1675`，模态 `ttimeoutlen=0.05`，`tui.py:1486`）+ 同批事件零延迟快速路径。
- 后果：立即处理 → 按 `Shift-Enter` 想换行，结果"Esc 停止模型"+"Enter 发送半截消息"；用 150ms 唯一超时 → 单按 Esc 明显迟滞，`Esc Esc` 第二击被吞（清空/rewind 变成不好触发）。
- 附带：四个双击窗口（1.0s / 1.5s / 3.0s / 0.4s，§2.4）**跨 `read()` 存活**（状态在 `InputArea`，`ui.py:1477`、`tui.py:709-717`），每次 read 只重置 buffer/menu/help/finding/offset（`tui.py:749-757`）。
- 自检：假钟驱动的 4 组时序用例（§4.3）+ 两条 Shift-Enter 字节用例（`test_tui_details.py:236-241`）。

### ⑤ 一切宽度按 cell 算，且"有背景色的行不 rstrip"

- 正确：`pad/fit/cells` 全走 `get_cwidth`（`tui.py:77-122`、`tui.py:384-391`）；`gutter` 的内容宽度是 `width - mark.cell_len`（`ui.py:444`）；尾部空白段带非默认背景时**不 rstrip**（`ui.py:446-449`、`ui.py:465-467`）；工具头右边界 `min(width,110)-1`（`ui.py:928`）；`fit` 截到 `width-1` 再补 `…`（`tui.py:112-122`）。
- 后果：任何一处用 `chars().count()` → 含 CJK/emoji 的行全部错位（上游专门有 `test_tui_fixes.py:343` "rows with wide characters line up"）；diff 底纹提前结束（`+`/`-` 行只在文字下方有底色，右边裸露，`ui.py:2949-2966`）；header 在宽终端上飘到 200 列外。
- 自检：CJK 快照（`test_wrap.py` 的移植）+ 一条"diff 行 dump 的末尾空格数 == 面板宽度"的断言。

### 次级陷阱（影响面窄，但改起来很痛）

- **流式必须按行落地、按块渲染 Markdown**（`ui.py:693-727`）：每来一个 delta 就重新渲染整条回复，会把代码高亮在流式过程中反复打错，且性能崩。原文规则：`\n` 才 `emit`，空行或围栏闭合才 `flush_md`（`ui.py:709-727`）。
- **`/thinking titles` 在交互模式下什么都不显示**，只把标题当活动行动作词（`ui.py:836`：`self.live and self.thinking != "full"` 直接 return）。照字面实现成"打一行 ◇ 标题"就错了。
- **`--json` 的 `JSON_SCHEMA` 语义**（`ui.py:3248`、`ui.py:3248-3271`）：字段/含义变了就必须升版本，不能悄悄改。

---

## 附录 A：待实机确认（实现时不要凭记忆下结论）

1. crossterm 对 `CSI 13;N u` / `CSI 27;N;13~` 的解析是否**仅**在 `PushKeyboardEnhancementFlags` 之后才产出具修饰 Enter；Windows Terminal / ConPTY 是否支持。
2. `arboard` 在 Windows 上 `get_image()` 对 PNG/JPEG 剪贴板格式的覆盖度（可能需退到 `CF_DIB` + 自写 PNG 编码）。
3. `unicode-width` 与 rich `cell_len` 在 ZWJ emoji、变体选择符上的差异（用 golden 夹具一次性校准）。
4. `syntect` 能否稳定表达 pygments 的 16 条 token 规则（`style.py:145-155`）；未知语言在 rich 下的确切表现。
5. ConPTY 下窗口尺寸变化是否会触发类似 `SIGWINCH` 的事件（关系到 §1.2 的 reflow 触发点）。
6. rich `Markdown` 对 inline code 是否加两侧空格、列表/表格的块间距常量（用 §4.4 的 golden 夹具实测，别照抄印象）。

## 附录 B：本文件新增/强化、且上游没有的 6 条实现决策

1. 块缓存键 `(width, expanded)` + Markdown 两级（解析 IR / 折行）缓存（§1.1）。
2. 单线程 reduce + mpsc，不用 `Mutex<LogState>`（§0.1）。
3. 注入 `Clock`/`Caps`/`Input`，四个双击窗口用假钟测（§4.1、§4.3）。
4. 用 scratch `Buffer` 桥复用 ratatui 的 Table/Paragraph，同时保持"按宽度渲染成行"的块模型（§1.3）。
5. 从上游 rich 生成 golden 夹具，Rust 侧逐行比对（§4.4）。
6. Esc 同批事件零延迟快速路径（§2.3），既保 `ttimeoutlen=0.1` 语义，又让 Alt-Enter 无额外延迟。
