# L · 0.1.5 对齐复核与本轮修复记录

> 审计对象：`E:\Agent\freehand-rs`，审计时 HEAD `468bd68`（2026-12-11）
> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5`（`__version__ = "0.1.5"`）
> 口径：按**用户可见行为**复核，不只按函数名或已有文档结论。
> 结论：审计时发现 6 个可复现的行为差异；**2026-12-11 本轮已修复并补测试**，状态见下表。
>
> | # | 缺陷 | 状态 |
> |---|---|---|
> | P1-1 | 本地地址被拒绝时无限重试，缺少专用提示 | **已修**：providers 3 次上限 + 原句；连接层不再二次重试 |
> | P1-2 | `/mouse off` 没有关闭终端捕获 | **已修**：驱动器按 `Shared.mouse` 发 `?1002h/l` |
> | P1-3 | 滚轮被当成鼠标按下 | **已修**：SGR button 64/65 走 `mouse_wheel` |
> | P1-4 | 图片拒绝正则缺少 `\b` | **已修**：正则与反例测试 |
> | P2-1 | 折行复制不重组，拖拽无边缘滚动 | **已修**：`LogState::wraps` + 选区边缘位移 |
> | P2-2 | `freehand check` 的 encrypted reasoning 未实现 | **已修**：两次 `/responses` SSE 往返 |
>
> 验证：providers 76、agent 48、TUI 94 项库测试通过；CLI TUI 10 项通过；`selfcheck --strict` no problems。


---

## 1. P1 · 本地地址连接被拒绝时无限重试，且没有上游的专用提示

### 上游行为

`src/freehand/runtime/agent.py:605-619`：

```python
LOCAL_REFUSED_TRIES = 3

def refused_here(exc, api_base) -> bool:
    # host 为 localhost、127.*、::1、0.0.0.0 且错误为 connection refused
```

`agent.py:1188-1200` 在本地拒绝时，最多 3 次就 `_gave_up(local=True)`，并生成：

```text
nothing is listening at 127.0.0.1:4000 (the connection was refused). That address is on this machine:
start the server there (a gateway such as LiteLLM, or Ollama), or point api_base at the right port.
Not retried for longer, because waiting does not start a server
```

### Rust 现状

- `crates/freehand-agent/src/turn.rs:1066-1069`：`connection` 层在
  `unbounded_connection_retries` 为真时返回 `None`，即**没有次数上限**。
- `crates/freehand-agent/src/turn.rs:1096-1104`：`status == 0` 的失败被归到
  `connection` 层，并总是允许重试。
- `crates/freehand-providers/src/transport.rs:570-578`：连接错误只是
  `connection_message()` 的通用文本；没有 `refused_here` 判定，也没有
  “nothing is listening …” 这句。
- `crates/freehand-agent/src/failure_text.rs` 只把最终失败翻译成通用
  `No answer from <host>`，没有本地拒绝分支。

### 用户影响

把 `api_base` 指向本机网关（例如 `http://127.0.0.1:4000`），但网关没启动时，
Rust 版会按连接层 5、10、20、40、60 秒持续重试，用户只看到反复 retry，
不会被告知“这台机器上没人监听，去启动服务”。上游 3 次后就给出可操作提示。

### 修复建议

1. 在 providers/agent 侧补 `refused_here` 等价判定（localhost、127.*、::1、0.0.0.0，
   且底层是 connection refused）。
2. 本地拒绝时把连接层预算夹到 3 次，并生成上游原句；
   不要让它继续走 `unbounded_connection_retries`。
3. 新增一个本地关闭端口的端到端测试，断言 3 次内结束且文本包含
   `nothing is listening`。

---

## 2. P1 · `/mouse off` 只保存设置，没有关闭终端鼠标捕获

### 上游行为

`src/freehand/tui.py:79`：

```python
mouse_capture = [True]   # off (/mouse): the terminal's own selection works
```

`tui.py:766`、`:1522` 把 `mouse_support=Condition(lambda: ... mouse_capture[0])`
交给输入层；`ui.py:2520-2526` 在 `/mouse` 时直接改这个状态。

### Rust 现状

- `crates/freehand-cli/src/tui.rs:804` 进入全屏时**无条件**写
  `\x1b[?1002h\x1b[?1006h`，没有读取 `mouse` 设置。
- `crates/freehand-cli/src/tui.rs:785` 只在退出时关闭捕获。
- `crates/freehand-cli/src/live.rs:327-329` 的 `set_mouse` 只改
  `Shared.mouse` 并写入设置文件；驱动层没有任何地方读它。
- `crates/freehand-tui/src/commands.rs:1857-1868` 仍然向用户显示
  “Mouse off: select and copy as the terminal does”。

### 用户影响

执行 `/mouse`（关闭）后，界面提示已关闭，但终端仍然发送鼠标事件；
用户无法用终端自身的拖拽选择文本。帮助文案与实际行为相反。

### 修复建议

把鼠标开关从 `Shared` 传到全屏驱动，进入/切换时实际写
`?1002l ?1006l`，重新打开时写 `?1002h ?1006h`；同时保留
`/mouse` 的设置持久化。新增一个驱动层测试，断言开关会输出对应的
DEC 私有模式。

---

## 3. P1 · 滚轮事件被当成“鼠标按下”，滚轮不滚动

### 上游行为

`src/freehand/tui.py:545-552`：

```python
if kind == MouseEventType.SCROLL_UP:
    self.log.scroll(3)
elif kind == MouseEventType.SCROLL_DOWN:
    self.log.scroll(-3)
elif kind == MouseEventType.MOUSE_DOWN and mouse_event.button == MouseButton.LEFT:
    self.log.press(at.y, at.x)
```

### Rust 现状

`crates/freehand-cli/src/tui.rs:451-459` 只解析 `button & 32` 判断 drag，
**没有把 button 本身带进 `Incoming::Mouse`**。SGR 滚轮是
`button=64/65` 且最终字节为 `M`，因此：

```rust
let drag = button & 32 != 0;   // 64/65 时为 false
let press = self.buffer[end] == b'M'; // true
```

滚轮事件被派发到 `app.mouse_press(row, col)`，开始选区/双击选词，
而不是滚动日志。`crates/freehand-tui/src/app.rs:1131-1135` 的 `mouse_drag`
也没有边缘自动滚动；上游 `tui.py:381-386` 在拖到顶部/底部时会滚动。

### 用户影响

帮助写着“wheel scrolls”，实际滚轮会在消息上触发选区，甚至复制出意外文本；
长对话无法用滚轮翻阅。

### 修复建议

`Incoming::Mouse` 增加 `button` / `kind`（左键、滚轮上、滚轮下），
滚轮走 `App::scroll`（±3 行），左键才进入选区；拖拽到边界时调用滚动。
补 `CSI < 64;…M` / `65` 的解析测试，不要只测左键按下/拖动/释放。

---

## 4. P1 · 图片拒绝正则缺少词边界，会误删附件

### 上游行为

`src/freehand/runtime/agent.py:1766-1769`：

```python
image_rejected = ((exc.status in (400, 422)
                   and (re.search(r"\b(?:image|vision|multimodal)\b", exc.body, re.I)
                        or image_input_error(exc.body)))
                  or (exc.status == 200 and image_input_error(exc.body)))
```

### Rust 现状

`crates/freehand-agent/src/turn.rs:313-317`：

```rust
regex::Regex::new(r"(?i)image|vision|multimodal")
```

没有 `\b`。`image_rejected()` 在 400/422 时使用这个宽松判定。

### 用户影响

错误正文出现 `reimaged`、`multimodality`、`visionary` 等词时，也会被判定为
“附件图片被拒”，随后 `strip_images` 把当前 transcript 中所有图片替换掉。
这会误删上下文里的附件，而不是只处理真正的图片校验错误。

### 修复建议

改为 `r"(?i)\b(?:image|vision|multimodal)\b"`；在现有
`image_rejected` 单测旁加三个反例：`reimaged`、`multimodality`、
`visionary` 必须为 false。

---

## 5. P2 · TUI 选区复制没有重组折行，拖拽也没有边缘自动滚动

### 上游行为

`src/freehand/tui.py:323-410` 的 `_read`/`selected` 使用
`WRAP_SPACE` / `WRAP_JOIN`，在复制时把 rich 的视觉折行拼回逻辑行：
词间断行补空格，词内断行直接拼接；`tui.py:381-386` 在拖拽到屏幕边缘时滚动。

### Rust 现状

- `crates/freehand-tui/src/selection.rs:7-9` 仍写着“本渲染器截断而不是折行”；
  但 `render.rs` 已经在 `wrap_prefixed`/`fold` 中折行，注释已过期。
- `crates/freehand-tui/src/selection.rs:247-260` 的 `extract` 对每个视觉行
  直接 `out.join("\n")`，没有逻辑行/连接符元数据。
- `crates/freehand-tui/src/app.rs:1131-1135` 的 `mouse_drag` 只更新光标位置，
  不检查行是否在视口顶部/底部，因此不支持拖拽滚动。

### 用户影响

选中一段自动折行的回复再复制时，会得到硬换行文本；词内被折开的单词
也会被拆成两行。长消息在拖拽时无法越过当前视口继续选。

### 修复建议

在 `Block`/`fold` 中保留“逻辑行 id + 折行连接符”（空格或空串），
`extract` 按这个元数据重组；拖拽到首/末行时调用 `log.scroll`。
补两条测试：跨视觉行复制“一个被折开的单词”，以及拖拽到顶部后窗口滚动。

---

## 6. P2 · `freehand check` 的 ChatGPT encrypted-reasoning 往返仍未实现

### 上游行为

`src/freehand/cli.py:56-81` 的 `reasoning_round_trip` 发两次手写
`/responses` SSE 请求，第二次把第一次的 encrypted reasoning 原样送回，
用于验证 ChatGPT 订阅的推理闭环。

### Rust 现状

`crates/freehand-cli/src/diagnostics.rs:1073-1078` 明确：

```rust
// Not ported: two hand-built `/responses` SSE calls and the encrypted-content round trip
...
false,
"encrypted reasoning round trip: not implemented in this build",
```

因此 ChatGPT 用户运行 `freehand check` 时这一项永远是 `✗`。

### 用户影响

这不是崩溃，但用户无法用 `freehand check` 判断推理闭环是否正常；
它与 0.1.5 的诊断输出不等价。K 报告没有把这一项列入“未对齐”，属于漏项。

### 修复建议

复用 `freehand-providers` 的 Responses 请求构造，实现两次 SSE 调用和
encrypted reasoning 回送；或者明确把它登记为“功能未实现”，不要写成
“0.1.5 已全部对齐”。

---

## 7. 已验证通过 / 不应误报的部分

| 项 | 证据 |
|---|---|
| `selfcheck --strict` | `no problems found`；baseline 0.1.5 / 46 文件；web 25 文件与 manifest 一致 |
| TUI 库测试 | `cargo test -p freehand-tui --lib`：**94 passed / 0 failed** |
| Agent 库测试 | `cargo test -p freehand-agent --lib`：**48 passed / 0 failed** |
| `failure_text` 主体 | 401/403/404/413/429/5xx 文案与上游主体一致；本地拒绝分支除外（见 P1-1） |
| WS 停摆看门狗、MCP EOF 重入队、空 env 名保存 | 当前代码与相应测试存在；不在本轮重复报为缺口 |
| hooks | Rust `hooks.rs` 使用临时文件 + `cmd /C`，与上游 `hooks.py` 的流处理方式一致 |

### 测试环境说明

`bash_lc_semantics` 的 4 个集成测试以退出码 `-1073741502`（`0xC0000142`）失败；
这是本机 MSYS/Git Bash 子进程环境问题，不是业务断言失败。该失败不能作为
“全量测试全绿”的证据，也不能反过来证明这 4 个行为已对齐。

---

## 8. 与 K 报告的关系

`docs/audit/K-rs-vs-0.1.5-full-source.md:62-70` 把 5 个缺口标为“已全部关闭”，
其中 G5 写的是“TUI 鼠标选区/复制已关闭”。本轮按代码复核：

- 鼠标**左键选区**确实已实现，`selection.rs` 有单元测试；
- 但 `/mouse` 的终端捕获开关没有接线（P1-2）；
- 滚轮没有区分（P1-3）；
- 折行选区复制仍未按 `WRAP_SPACE/WRAP_JOIN` 重组（P2-1）。

所以 G5 只能算“选区基础能力已落地”，不能算“0.1.5 的鼠标行为全部对齐”。
`J-upstream-0.1.5-line-audit.md` 仍是未跟踪文件，且其“5 处未对齐”早于当前
HEAD 的若干修复，不应直接当作当前缺陷清单；本报告以当前工作树代码为准。

---

## 9. 建议修复顺序

1. **P1-1** 本地拒绝的 3 次上限 + 原句（会卡住用户，先修）。
2. **P1-2 / P1-3** 鼠标捕获开关 + 滚轮分流（同一个输入层改动）。
3. **P1-4** 图片正则词边界（一行修复 + 反例测试）。
4. **P2-1** 折行选区重组 + 边缘滚动（TUI 体验）。
5. **P2-2** `freehand check` 的 encrypted reasoning（独立功能，可单独排期）。
