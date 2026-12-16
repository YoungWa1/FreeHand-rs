# 22 · Rust 等价实现方法论（无法照搬时怎么办）

> 面向后续 agent 的判据与案例库。**先读这一句**：等价的对象是**可观测契约**（用户看到的字节、事件、状态与时序），
> 不是 Python 的代码形状。能逐行照搬就照搬；不能时，换机制、保契约、加差分测试、登记差异。

---

## 1. 四步判定

1. **先钉契约**：这个函数/命令对外的可观测面是什么？
   - stdout/stderr 文本、退出码、写出的文件字节、HTTP 状态与 JSON、事件顺序、时间分布（流式）、
     并发下的可见结果。
2. **再找限制**：Rust 没有的语法/库/平台 API（look-around 正则、`fcntl`、`AF_UNIX`、`rich`、
   `argparse` 排版、Python SDK、`multiprocessing`/GIL 语义……）。
3. **选替代机制**：只换实现手段，不换第 1 步钉下的契约。
4. **证明并登记**：
   - 差分测试：同一输入跑上游与 Rust，比字节/事件/时序；
   - 写进 [18-implementation-differences.md](18-implementation-differences.md)：差在哪、为什么、怎么复核；
   - 若是产品决定（不是语言限制），同时写进台账与 README 的状态段。

> 反例（本仓库真实发生过）：`render.rs` 的命令分类正则用了 look-around，`Regex::new(...).ok()` 把编译失败
> 吞掉了——程序不 panic，但"重定向写文件"的识别整段失效（`ls > out.txt` 被标成 `Listed`）。**"不报错的替代"
> 不等于"等价"**：`.ok()`、`unwrap_or_default()`、静默跳过都必须有差分测试兜底，否则就是把缺陷藏起来。

---

## 2. 哪些层允许不同，哪些必须相同

| 层 | 可以不同 | 必须相同 |
|---|---|---|
| 语言/库 | argparse→clap、rich→自绘 ANSI、urllib→reqwest、threading→tokio | 用户可见的文本内容、选项集合、状态码、事件名 |
| 平台 | `openpty`→ConPTY、`fcntl`→`LockFileEx`、`killpg`→`taskkill /T` | 行为结果（终端能交互、锁互斥、子进程树被杀） |
| 类型 | `dict`→`Value`/结构体、异常→`Result` | JSON 的键序/浮点写法/空值拼写 |
| 并发 | GIL 线程→`spawn_blocking`+通道、`!Send` guard | 串行化点、消息可见时机、取消语义 |
| 协议 | 自写 WS→`tokio-tungstenite` | 握手头、帧语义、回退行为 |

**判断口诀**：如果两个人用同样的输入、看同样的输出/文件/屏幕，得到同样的结果，就可以不同；
只要有一处用户能察觉到差别，就必须登记，并说明这是"平台 N/A / 产品决定 / 未实现"中的哪一种。

---

## 3. 案例库（本仓库已验证的 16 种转换）

每条格式：**上游做法 → Rust 限制 → 本仓库做法 → 等价证据 → 复核点**。

### 3.1 argparse → clap
- 上游：`argparse` 生成 `usage:` 与 80 列折行。
- 限制：clap 的排版器不同（`Usage:`、`Options:`、`--flag <VALUE>`）。
- 做法：**文案逐字保留**，只换排版（`main.rs` 的 15 个命令）。
- 证据：15/15 命令的 `--flag` 集合完全一致；`login --help` 的描述逐字相同（2026-12-13 实测）。
- 复核：任何新选项都要同时出现在 clap 定义与上游 `argparse`；用 `--help` 抓取脚本比对集合。

### 3.2 子进程创建标志：位或 vs 赋值（docs/18 L-1）
- 上游：`creationflags=CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`。
- 限制：`Command::creation_flags` 是**赋值**，两次调用会互相覆盖。
- 做法：一次合并 `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`（`bash.rs`、`win.rs`）。
- 证据：Windows 上不再闪控制台；`bash_tool`/`windows_bash` 测试。
- 复核：新增任何 flag 必须与已有 flag 在一次调用里合并；`selfcheck` 的 `console-window` 检查会挡。

### 3.3 dict 顺序、浮点、ASCII 转义
- 上游：`json.dumps` 的 `indent=1`、`1e-05`/`1e+16`、`ensure_ascii=True`。
- 限制：`serde_json` 默认写法不同，且 `arbitrary_precision` 影响数字。
- 做法：`providers/jsonpy.rs` + `core/tokens.rs` 复刻 Python 的 `repr(float)`、`\uXXXX`、键插入序。
- 证据：`transcript.json`/`meta.json`/`models.json` 的逐字节夹具（core/providers 测试）。
- 复核：上游改 `json.dumps` 参数时，先改 `jsonpy.rs`，再重录夹具。

### 3.4 正则：look-around 与 `fullmatch`（L-9、L-22）
- 上游：`(?<!…)`、`(?=…)`、`re.fullmatch`。
- 限制：Rust `regex` 不支持 look-around；`$` 语义与 `\z` 不同。
- 做法：
  - 用**消费式**等价改写（`(?:^|[^0-9&])>>?\s*[^\s/&]` 代替 `(?<![0-9&])…(?![…])`）；
  - 用 `\A(?:…)\z` 或手写解析实现整串匹配。
- 证据：`render.rs` 的 8 条回归用例；`presets.rs`/`post.rs` 的正负例。
- 复核：看到 `.ok()` 包着 `Regex::new` 就要警惕——**编译失败必须被测试发现**。

### 3.5 rich / prompt_toolkit → 自绘 ANSI
- 上游：`rich` 的 `Console`/`Theme` 与 `prompt_toolkit` 的 Style。
- 限制：不必为 TUI 拉入两套 Python 生态的等价物；自绘更可控。
- 做法：`render.rs`/`log.rs` 产出纯文本 + 少量 SGR；`live.rs` 写终端。
- 证据：`export_text()` 的 golden、`tui` 的 200+ 测试。
- 复核：语义色/调色板尚未接入渲染（L-23），上游改 `PALETTES` 时先改 `theme.rs` 的常量。

### 3.6 openpty/termios → ConPTY + 作业对象
- 上游：`pty.openpty()` + `termios` + `preexec_fn`。
- 限制：Windows 没有 `openpty`；`std::process::Command` 不能携带 `STARTUPINFOEX`。
- 做法：`CreatePseudoConsole` + `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` + `KILL_ON_JOB_CLOSE` 作业对象。
- 证据：`terminal_routes` 的 12 个终端用例；关闭终端后无残留进程。
- 复核：`ResizePseudoConsole` 对应 `TIOCSWINSZ`；句柄关闭顺序与作业对象必须成对检查。

### 3.7 fcntl.flock → LockFileEx（L-6）
- 上游：POSIX `fcntl.flock`。
- 限制：Windows 无 `fcntl`。
- 做法：`LockFileEx`/`UnlockFileEx`，`would_block` 映射为同一语义；共享/独占区分保留。
- 证据：`session_lock` 的跨进程测试（子进程以 `--exact … --ignored` 启动）。
- 复核：锁的字节区间、超时/非阻塞语义、进程退出时释放。

### 3.8 AF_UNIX 守护 → 每次起进程（L-17）
- 上游：`mcp.PersistentClient` 用 Unix socket 保活。
- 限制：Windows 无 `AF_UNIX` 语义（上游在该平台直接 `return 1`）。
- 做法：每次调用起一个 stdio 子进程；签名/超时/错误文本保持。
- 证据：`workbench` 的 MCP 测试；无守护进程残留。
- 复核：若目标平台扩到 Unix 或上游改 TCP/命名管道，再实现守护并删掉这条。

### 3.9 Python SDK → 手写 HTTP（L-2/L-3）
- 上游：`anthropic` SDK 拼 URL、鉴权、流式。
- 限制：不能把 Python SDK 链接进 Rust。
- 做法：`Provider::Anthropic::endpoint()` 显式复刻 `/v1/messages?beta=true`、`/v1/models?limit=1000`；
  请求头/流事件名按 SDK 行为对齐。
- 证据：`anthropic_provider`/`replay` 的请求体与 SSE 夹具。
- 复核：SDK 升级改变路径/头/事件名时，先改 `provider.rs`/`send.rs`，再重录夹具。

### 3.10 线程 + 可变 Agent → 所有权 + 通道（L-21）
- 上游：worker 线程与 `Agent` 同寿命，随时 `agent.queue_message(...)`。
- 限制：Rust 不能在 turn 期间同时持有 `&mut Agent` 与另一处可变访问。
- 做法：`Agent` 移进 `spawn_blocking`；忙时消息进 `deferred`，下一轮投递；空闲时直接追加。
- 证据：`turn_engine`/`terminal_routes` 的共享与排队用例。
- 复核：投递时机晚一轮是已登记的可见差异；接入 steer 后应改回与上游同点投递。

### 3.11 `!Send` 的 guard 跨 await
- 上游：没有这个概念。
- 限制：`std::sync::MutexGuard` 是 `!Send`，不能跨 `await` 进入多线程 runtime。
- 做法：把整段放进 `spawn_blocking` 里的 **current-thread** `block_on`（`send_client.rs` 的 WS 串行化），
  或者改成 `tokio::sync::Mutex`。
- 证据：该段没有其它任务可竞争；WS 测试覆盖 steer 与回退。
- 复核：见到 `await_holding_lock` 先问"这个 runtime 有几个线程"；多线程就必须换锁或缩 scope。

### 3.12 同步客户端 vs async（reqwest::blocking）
- 上游：`urllib` 同步。
- 限制：`reqwest::blocking` 在 Tokio reactor 上会 panic。
- 做法：所有 blocking 调用都进 `spawn_blocking` 或独立线程（`routes_settings`、`routes_extras`、`workbench::catalog`、`mcp`）。
- 证据：clippy 的 `await_holding_lock`/测试与路由用例。
- 复核：新增 blocking 调用时先看调用点是否 `async`。

### 3.13 异常 → Result + 错误分类
- 上游：`raise ApiError/ControlError/…`，由 server 的 `except` 映射为状态码与 `code`。
- 限制：Rust 没有异常层级。
- 做法：`RouteError`/`DiscoveryFailure`/`ModelFailure` 携带 status+code+message；在边界统一映射。
- 证据：`discovery_error_matches_the_source_table` 等逐句对照测试。
- 复核：新增错误分支时同时加"状态码 + code + 原句"三件套测试。

### 3.14 流式：逐帧 vs 整段（L-15）
- 上游：`iter_sse` 逐事件回调。
- 限制：不同 HTTP 客户端的分帧 API 不同。
- 做法：`bytes_stream` + 三个 provider 各自的增量状态机；observer 在帧到达时回调。
- 证据：`streaming.rs` 用"服务端等 observer 确认才写下一帧"证明增量，而不是只看最终列表。
- 复核：任何"先收完再回调"的写法都是伪流式。

### 3.15 路径语义：`str(Path)` 与身份比较
- 上游：Windows 上 `str(Path("C:/a\b"))` 会统一分隔符；项目列表按字符串身份分组。
- 限制：Rust 的 `PathBuf` 保留原始拼写；`to_string_lossy()` 可能混用 `/` 与 `\`。
- 做法：显示用第一个拼写，**身份比较**用 `folder_key()`（统一分隔符、去尾分隔符）。
- 证据：`search_routes` 不再出现同一项目的两行；`session_actions`/`session_routes` 的项目断言。
- 复核：任何"按路径字符串去重/查找"的地方都要问：两个拼写会不会是同一个目录？

### 3.16 进程树终止与终端清洗
- 上游：`killpg` + `wincompat.kill_tree`（`taskkill /F /T`）；ANSI 控制序列靠 `ui.clean`。
- 做法：Unix `kill(-pgid)`，Windows `taskkill /F /T`；TUI 用覆盖 CSI/OSC/C0 的正则清洗模型输出。
- 证据：`windows_process_tree`/`bash_tool` 的孙进程用例；`log.rs` 的 OSC 52 用例。
- 复核：新平台先确认"杀得掉孙进程"；任何把模型文本直接写终端的新路径都要过 `clean`。

---

## 4. 反模式清单（写代码前先自检）

1. **`.ok()` 吞掉构造失败**（正则、URL、JSON schema）——必须让测试看见失败。
2. **用 `unwrap`/`panic` 处理用户可触发的输入**——CLI 应以退出码和一句话结束，GUI 应弹窗。
3. **为了"整齐"重排上游的写盘/事件顺序**——`transcript` 的时序就是语义（见 `turn.rs` 顶部注释）。
4. **在 async 上下文里直接调用阻塞库**。
5. **把 Python 的 `None`、JSON 的 `null`、布尔大小写混用**——按调用面的方言选，并在函数注释里写明。
6. **用字符串比较代替路径身份**（Windows 分隔符/大小写/尾斜杠）。
7. **复制参考项目的代码**（AGENTS.md 明令禁止；`selfcheck` 有 `reference-copy` 检查）。
8. **改上游让测试过**——只能改本仓库或登记差异。
9. **"上游没有所以不做"**——先问这是平台限制、产品决定，还是漏了；后两者要登记。
10. **只用最终结果证明流式/并发**——要看时间分布与中间可见状态。

---

## 5. 验证配方（按强度从高到低）

| 级别 | 做法 | 例子 |
|---|---|---|
| L4 字节 | 同一输入，两边输出逐字节比较 | `transcript.json`、`result.md`、`config.json` 夹具 |
| L3 事件 | journal 的行序、键集合、值（归一化时间/路径） | `journal_parity`、`A-M3-04` |
| L2 面 | 命令/选项/路由/动作/斜杠命令集合与文案 | `--help` 抓取比对、`workbench` 动作表 |
| L1 时序 | 增量到达、取消延迟、并发可见性 | `streaming.rs`、`terminal_routes` |
| L0 存在 | 测试/夹具存在 | `acceptance.py` 的 existence 档（不能代替 L1–L4） |

**变异自检**：故意把一处文案/一个分支改错，确认至少一个 L2 以上的测试变红；不红说明测试只证明了"存在"。

---

## 6. 什么时候可以"不等价"

只有四类，且都必须登记：

1. **平台不存在**：`fcntl`、`AF_UNIX`、`termios`（→ L-6、L-17、L-24）。
2. **产品决定**：Windows 原生、OpenCode 路由（→ docs/13 §7）。
3. **上层库差异**：argparse/clap、rich/自绘（→ 本文 §3.1、§3.5）。
4. **语言安全约束**：panic 边界、所有权（→ §3.10、§3.11）。

登记必须回答四个问题：**差在哪？用户看到什么？为什么必须差？上游升级时怎么复核？**
缺一个，就会变成下一个人眼里的"漏移植"。

---

## 7. 给下一个 agent 的 10 条检查表

- [ ] 这个改动的**可观测契约**写下来了吗（stdout/文件/HTTP/时序）？
- [ ] 换机制后，契约的每一面都有测试吗（至少 L2）？
- [ ] 有没有 `.ok()`/`unwrap_or_default()` 把失败藏起来？
- [ ] 正则是否用了 look-around？`Regex::new` 的失败会被测试发现吗？
- [ ] 路径比较是否用了字符串而不是路径身份？
- [ ] async 里有没有 blocking 调用或 `!Send` guard？
- [ ] 新增文案与上游逐字一致吗（必要时抓上游 `--help`/源码比对）？
- [ ] 差异登记进 `docs/18` 了吗（四个问题都答了）？
- [ ] 改完跑了 `cargo fmt --check`、`clippy -D warnings`、相关 `cargo test` 吗？
- [ ] 如果改了文档数字，`selfcheck --strict` 与 `acceptance --strict` 还绿吗？

> 记住：**"看起来一样"不是证据，"同一输入得到同一输出"才是。**
