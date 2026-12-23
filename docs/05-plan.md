# 里程碑、验收与风险

> **历史计划（2026-12-23 起桌面壳为 **Electron + TypeScript**，替代本计划中的 Tauri v2；M7 的当前实现与验收见 `docs/25` §6、`docs/26` §5、`docs/11`）**

四个界面（CLI / TUI / Web / Desktop）全部要实现，各自独立成阶段、独立验收。下面是顺序与门槛。

> **注（2026-12-22）**：文中 `tools/gen_fixtures.py` 等 Python 工具已于 2026-12-18 归档（`docs/18` L-87）；现行夹具/基线检查见 `docs/25` §5 与 `cargo test -p freehand-gates --test gates acceptance_gate_passes`。

依赖关系决定顺序，不能随意并行的地方已标出原因：

```
M0 骨架+验收体系
   └→ M1 core 契约层
        └→ M2 providers
             └→ M3 runtime 主循环（headless 可跑通）
                  ├→ M4 session + CLI
                  ├→ M5 TUI            （可与 M4 并行，只依赖 M3）
                  ├→ M6 Web            （可与 M4/M5 并行，只依赖 M3）
                  │     └→ M7 Desktop(Tauri)  （依赖 M6：复用同一后端与前端）
                  ├→ M8 外围模块        （workbench 依赖 session，与 M5/M6 部分并行）
                  └→ M9 Windows 原生    （依赖 M3/M5/M6，横切替换 POSIX 依赖）
```

---

## M0 骨架与验收体系

**范围**：workspace 结构、构建脚本（Windows 需注入 MSVC 环境，否则链接失败）、夹具生成器 `tools/gen_fixtures.py`、`tests/fixtures/`、CI 脚本。

**验收**：`gen_fixtures.py` 能生成全部夹具；`cargo test` 能跑（哪怕只有 core 的骨架测试）；CI 中 `gen_fixtures.py --check` 生效。

**为什么排第一**：没有对账机制，后面每一步都在积累不确定性。这一步做完，"一致"才可度量。

---

## M1 core 契约层

**范围**：`freehand-core` —— `pricing` / `config` / `tools` / `prompt` / `tokens` / `text`。

**验收**：L1 全部夹具零差异（定价 52 项、15 组模型名、tool_specs、DEFAULT_CONFIG 含 32 条 `_doc`、prompt 原文、截断、参数校验、错误解包、token 估算、图片尺寸）。

**产出状态**：可被后续所有 crate 依赖，无 IO、编译快、测试全绿。

---

## M2 providers

**范围**：`freehand-providers` —— SSE 解析、四类 provider（Responses / Chat / Anthropic / WebSocket）、6 个格式转换函数、`wsclient`、`calltrace`。

**验收**：L3 对账通过，且必须覆盖四类结局（正常完成 / 流截断 / HTTP 错误 / 200 但流内 error），以及：
- 两套 JSON 序列化并存（审计 blob 紧凑 + `ensure_ascii=False`；请求哈希默认分隔符 + `\uXXXX`）；
- usage 三套缓存口径；
- 流结束判定不对称；
- `_text` 与 `_plain` 不可合并。

**风险**：本阶段是细节密度最高的两处之一，宁可慢，不可省测试。

---

## M3 runtime 主循环

**范围**：`freehand-runtime` —— `Agent` 状态机、transcript 生命周期、bash 工具、meter、compaction、auth、重试与取消、status line、`[harness]` 备注。

**验收**：用假 provider 跑通一个完整 headless 任务，并检查：
- `transcript.json` 字节级一致（`indent=1` + `ensure_ascii=False` + 尾换行 + sha256 对应这段字节）；
- 用户编辑 transcript 后，**编辑项在前、tail 追加在后**，`saved_len` 延迟更新，`good=False` 时不覆盖 `last_good`；
- `result.md` 写到 `<session>/log/result.md`，内容 `# {status}\n\n{summary}\n`；
- 状态行格式逐字符一致（千分位、`.2f`、`cost_known=False` 时整段省略）；
- 三层重试与取消交互正确（request 4 / stream 5 / connection 无限但封顶 60s，共用 `retry_budget_s`）。

**里程碑意义**：到这里已经可以"用 Rust 版跑任务"，CLI 只是它的薄封装。

---

## M4 session + CLI

**范围**：`freehand-session`（磁盘布局、设置合并 14 步优先级、`<context>` 块、附件输入）+ `freehand-cli`（15 顶层命令 + mcp 6 二级动作 + headless）。

**验收**：L4 快照通过；重点核对：
- 会话列表**只显示发过消息的会话**，按"人最后发消息时间"排序；删除是移到 `trash/`，`sessions rm` 才真删；
- `<context>` 块结尾精确为 `\n</context>\n\n`，40000 **字符**（码点）截断；
- 三套写盘策略不可统一（`create` 非原子、`agent.write_json` 固定名 tmp、`_atomic_write_json` 带 pid+随机后缀）；
- `--json` 与流式 summary 互斥；退出码 0/1/2/130；
- argparse 的两个预处理（`first_message`、`mcp add` 的 `--` 预切分）必须显式移植。

**注意**：`add` 不是顶层命令（实际是 `freehand mcp add`），这条已在调研中纠正。

---

## M5 TUI

**范围**：`freehand-tui`（自绘 ANSI + 原生控制台）—— 启动画面、状态栏、输入框、消息区、工具输出折叠、流式渲染、Markdown/代码高亮、斜杠命令、键位、非 TTY 降级。

**验收**：**行为清单验收**（不做逐字符快照，成本过高）：
- 键位清单逐项可用（Ctrl 组合、Esc 序列、粘贴、多行、历史、补全、中断）；
- 斜杠命令与 `!command` 全部可用，输出文案一致；
- 流式渲染节流策略与原版同量级（不卡顿、不乱序）；
- 非 TTY / 管道下的降级行为一致（这是 CI 里最容易被测到的路径）；
- Windows 终端差异处理不劣化。

**风险**：TUI 是体量最大、细节最多的一块（`tui.py` + `ui.py` 约 240KB），最容易低估。允许按"核心可用 → 逐项补齐"分两批交付，但**不允许跳过**。

---

## M6 Web

**范围**：`freehand-server` —— `http.rs` / `control.rs` / `static.rs` / `sse.rs`。

**验收**：GET 30 条 + POST 27 条路由（合计 57）逐条通过；并且：
- 实时层是 **SSE**，首帧 `hello{state,resumed,seq}`、15s `: ping`、`Last-Event-ID`/`after` 补发、500 条环形缓冲；
- 静态资源是**启动时内存快照**、只扫顶层、后缀白名单 4 种、`/index.html` 不在表内、**无 SPA 回退**、双 `Cache-Control` 怪癖保留；
- 鉴权：Host + Origin + POST 强制 `application/json` + `Authorization: Bearer` + 短时路径 ticket；**拒绝必须 403，业务失败必须 409**；
- **前端 `web/` 一行不改**能正常跑通全部功能。

**这是"前端不重写"承诺的兑现点**：只要这一阶段通过，700KB 前端就是免费得到的。

---

## M7 Desktop（Tauri v2）

**范围**：`freehand-desktop` —— Tauri 窗口、单实例、托盘/菜单、通知与音效、文件拖拽、外部链接、自动更新。

**架构决定：后端做独立 sidecar，Tauri 只当客户端。** 窗口仍加载 `http://127.0.0.1:<port>/?token=…`，而不是走 `frontendDist` 静态资源——因为前端全部用相对路径 `fetch` + `EventSource`，靠 Bearer + `?ticket=` 鉴权，改成静态资源会让同源与鉴权一起失效。sidecar 方案同时保住了原版的核心体验：**关闭窗口不中断进行中的 turn**（服务故意比 app 活得久），并天然避免端口冲突。

**验收**：
- 打包产物可启动（Windows 优先打通，再 macOS/Linux）；
- 启动契约与原版一致：子进程 `freehandd web --background`，只取 stdout 首行 JSON 的 `url`，校验 `http://127.0.0.1` + token；无 ping 轮询，就绪判定为"子进程存活 + 首行可解析"；
- 服务复用与替换：`~/.freehand/web.json` + build hash；每小时一次 `/api/ping`，连续 2 次失败触发重启（含遮罩、750ms 等待、`/api/workbench/state` 重放）；
- IPC 面：9 个 invoke + 7 个 send + 3 个接收 channel，全部带 origin 校验；
- 自动更新走通：签名密钥、`latest.json` 结构、更新 feed 可达；
- 单实例行为正确（第二次启动唤起已有窗口）；
- `freehandd __terminal__` 子命令存在，否则 `terminal.js` 失效；
- 非 TTY / 无项目目录等边界与原 Electron 版表现一致。

**Tauri 路线已确认的三个坑**：
1. **窗口拖拽区静默失效**：`-webkit-app-region: drag` 是 Chromium 私有行为，WebView2/WebKitGTK 不认，须改 `data-tauri-drag-region` 或 `start_dragging()`，并重核红绿灯避让的 `padding-left:84px`。
2. **文件拖拽路径**：Tauri 默认 `dragDropEnabled` 会吞掉 HTML5 `drop`，且 WebView 无法从 `File` 反推路径。按"跟随上游"的决策，**不修改 `app.js`**，改为新增独立 shim：监听 `onDragDropEvent`，把 `Vec<PathBuf>` 注入成原前端期望的 `File`/`DataTransfer` 形状。shim 是新增文件，不是对上游前端的改动；若上游自身改了拖拽实现，本实现跟随上游并删除 shim。
3. **通知音与焦点**：`autoplayPolicy: "no-user-gesture-required"` 在 WKWebView 无等价配置，冷启动首声会被静默拒绝（建议 Rust 侧 `rodio` 照搬 VOICES/CHIMES 数据）；`focusable:false` 窗口点击后不会自动置前，需显式 `focus()`。

**风险**：跨平台打包（macOS 签名与公证、Linux WebKitGTK 依赖）是主要不确定项；建议先 Windows 全通，再逐个平台验收。

---

## M8 外围模块

**范围**：`freehand-workbench` —— workbench、snapshots、export、gitflow、mcp、meter 的剩余部分，以及 stats/suggestions/connections/modelicons/harbor。

**验收**：workbench 的 action 与前端契约一致。**口径（0.1.4）**：workbench 顶层是 **19 GET / 18 POST**——0.1.3 新增 GET `limits`、`model-metadata` 与 POST `limits-install`（`workbench.py:299-447` / `457-637`，行号以函数名为准），且 0.1.3 前端会真实调用它们（`web/workbench.js`），所以分发表**不能**回退成 17/17，否则这三个功能会 404。旧口径"19 是全站 POST 总数"是 0.1.1 时代的算法（17 个 workbench + 2 条 Web 路由 `POST /api/model-icons`、`POST /api/shutdown`）；按同一算法 0.1.4 是 **18+2=20**。`docs/03` 的 57 条路由编号（30 GET / 27 POST）是另一套全站计数，不要与 workbench 口径混用。其余验收：快照回滚与预览语义正确；MCP 客户端握手与工具暴露方式一致（**MCP 服务器只能经 bash 访问，不得变成模型的工具**）；导出产物格式一致。

**说明**：M8 可与 M5/M6 部分并行，但 workbench 依赖 session 的持久化字段，必须在 M4 之后。

---

## M9 Windows 原生支持

**前提**：需求方已拍板——Rust 版必须**原生支持 Windows**，这是相对上游的**能力扩张**（上游在 `win32` 直接 `return 2` 并要求 WSL2）。

**范围**：把下列 POSIX 依赖逐项替换为 Windows 实现，且**不得改变与原版共有的语义**（transcript 字节格式、状态行、工具文案等一概不动）。

| 依赖 | 原实现 | Windows 实现 | 风险 |
|---|---|---|---|
| 命令执行 | `bash -lc` | 显式选择：随包提供 bash，或改用 `cmd /c`/PowerShell 并把"bash 语义"降级 | **高危**：模型被训练成写 bash 语法；换 shell 会显著改变成功率。建议随包提供 bash（Git for Windows / MSYS2）并保持 `-lc` 语义 |
| 进程组终止 | `os.killpg(pid, SIGKILL)` | Job Object，或 `taskkill /T /F` | 中：必须**连同子进程树**一起杀，否则超时后残留进程 |
| 终端属性 | `termios`、OSC 11 探测 | Windows Console API；OSC 11 不可用，需回退到默认主题 | 低-中：影响主题探测与 raw 模式 |
| 会话锁 | `fcntl.flock`（**上游在 Windows 实际不加锁**） | `LockFileEx` | **语义变化**：上游 Windows 上本就无锁，加锁是新增行为，必须在文档与 CHANGELOG 中显式标注 |
| 剪贴板 | `pbcopy`/`wl-copy`/`xclip` | Win32 剪贴板 API；OSC 52 作为无 API 时的回退 | 中：多行/大文本与图片路径不同 |
| 剪贴板取图 | 仅 darwin/linux | Win32 `CF_DIB`/`CF_BITMAP` 读取并转 PNG | 中：上游无此能力，属新增 |

**验收**：
- Windows 上**端到端**跑通：headless 任务、TUI 交互、`freehand web`、Tauri 打包产物四个入口；
- 五项替换各有独立测试：命令执行（含 `-lc` 语义一致性）、进程树终止（超时后无残留）、终端 raw 模式与主题回退、会话锁并发、剪贴板文本与取图；
- **共用语义零回归**：在 **Windows 上**跑 L1–L4 对账（上游用 `docs/13` 的 wincompat 补丁版，本端口用 Windows 构建），必须与上游零差异（证明扩张没有污染共有行为）；**不要求 WSL2 发行版**（需求方 2026-12-09 决定，见台账 187）；
- `git status` 干净：不得因平台适配而在 transcript 或日志里产生额外输出。

**为什么单独成阶段**：它是横切改动，会碰 `runtime`（命令执行）、`session`（锁）、`tui`（终端）、`server`（取图），塞进各自阶段会让每阶段的验收标准变得含混。

**工作量**：8–12 人日。

---

## 工作量估算

按"熟悉 Rust、已读完规格"的实现者计算，人日为粗估：

| 阶段 | 人日 | 说明 |
|---|---|---|
| M0 | 2–3 | 骨架与夹具生成器 |
| M1 | 3–5 | 纯函数，快 |
| M2 | 10–15 | 四类 provider + 转换 + 测试，细节最密 |
| M3 | 10–15 | 状态机、重试、取消、transcript 契约 |
| M4 | 6–8 | 会话 + CLI 命令面 |
| M5 | 12–18 | TUI 细节最多 |
| M6 | 8–12 | 57 条路由 + SSE + 静态快照 |
| M7 | 5–8 | 桌面壳 + 打包 + 更新（2026-12-23 起为 Electron + TypeScript + NSIS；历史计划为 Tauri） |
| M8 | 6–10 | 外围模块 |
| M9 | 8–12 | Windows 原生（能力扩张，横切） |
| **合计** | **70–106** | 不含与上游 Python 同步演进的开销 |

---

## 风险清单

| 风险 | 影响 | 应对 |
|---|---|---|
| providers 协议细节漂移 | 请求被拒、token 统计错、成本显示错 | L3 假服务器覆盖全部错误分支；两套序列化分别测试 |
| TUI 被低估 | 工期失控 | 分批交付但明确不可跳过；行为清单先行 |
| 跨平台并发语义 | "顺手修好"破坏原语义 | `fcntl` 在 Windows 原版是**不存在**的；严格按平台条件编译，锁增强必须显式标注 |
| Tauri 功能缺口 | 桌面端体验退化 | 逐项对照 Electron 功能清单验收（通知页、音效、更新产物） |
| macOS 签名/公证 | 无法分发 | 尽早申请证书；CI 中用 `tauri-action` 固定产物格式 |
| 前端被"顺手改" | 失去零改动承诺 | 把 `web/` 设成只读目录，任何改动需单独评审 |
| 上游演进 | 对账失效 | CI 跑 `gen_fixtures.py --check`，上游变了先失败 |

## 回滚与增量交付

每个阶段都是可独立交付的产物：

- M3 完成 → 有可用的 headless CLI（虽命令面不全）；
- M4 完成 → 命令面完整；
- M6 完成 → Web 可用；
- M7 完成 → 桌面可用。

因此任意阶段出问题，都能停在上一阶段交付，不影响已验收部分。
