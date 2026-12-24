# 24 · 重构思路：2026-12-14 ~ 2026-12-15 两天总整理

> **历史文档（2026-12-14 ~ 12-15 重构总结）**：当时上游基准为 0.1.5；当前基准 0.1.6 见 `docs/16` §7.38 与 `docs/18` L-93/L-97。
>
> 面向：接手这份仓库的人。回答三个问题——两天里**改了什么、按什么原则改、证据在哪**。
> 详细台账在 `docs/07`（行 218–234）、差异在 `docs/18`、控制流在 `docs/23`、上游跟踪在 `docs/16`、
> 复评报告在仓库根的《FreeHand-rs 无上游约束实现改进评审-2026-12-14.md》（§17–§24）。

---

## 0. 一页总结

| 维度 | 12-14（第一天） | 12-15（第二天） |
|---|---|---|
| 主线 | 按复评报告 §10.5 与四批顺序，把"评审项"逐条落地；从"文件级覆盖"走向"控制流级对照" | 需求方拍板四个原本悬着的取舍（#8/#22/#29/#33），实施 → 复核 → 收口 → "修所有" |
| 关键词 | 契约反抽、错误模型 tagged enum、状态机纯函数化、去重复、写盘收敛、五路并行 | portable-pty、crossterm/arboard、Job Object、killpg、输入层解耦、文档归档、BOM 对齐、O(n²) 根因、0 失败 |
| 全量测试 | 1,749 → 1,760 → 1,767 → 1,770 → 1,772（51 failed 全部是 Low IL 环境） | 1,790 → 1,795 → **1,795 = 1,788 通过 / 0 失败 / 7 ignored**（Medium IL） |
| parity | 44/45 + 1 登记（BOM 偏离） | **45/45 + 0 登记 + 0 未解释** |
| 门禁 | fmt / clippy / selfcheck / acceptance 全绿 | 同上，全绿 |
| 新增差异登记 | `docs/18` L-40..L-54 | `docs/18` L-55..L-63（其中 L-36 改为"已无差异"） |
| 状态机表 | 67 分支 → 74 分支（新增锁顺序 §9） | **81 分支 = 76 `=` / 5 `~` / 1 `-`**（新增终端 PTY §10） |

**一句话**：两天的所有改动都服从同一条规则——**可观测行为对齐上游 `vendor/freehand-0.1.5`；凡是"看起来怪"的代码都能在 `docs/18` 找到一条带"上游升级时如何复核"的登记；凡是改变行为/依赖/磁盘格式的取舍，都由需求方拍板后才做。**

---

## 1. 第一原则与改动分类

### 1.1 判据

1. **上游是唯一判据**：`vendor/freehand-0.1.5` + `UPSTREAM.lock`（46 文件 / 22,141 行 / tree `cee8090e57fdf417`）。
   参考项目 `freehand-rs-main` 只读、只借思路、不移植（`AGENTS.md`）。
2. **等价证明三件套**：全量测试（同一失败集，最终 0 失败）+ 模型调用差分 `tools/parity_modelcalls.py`（最终 45/45）
   + 门禁（`fmt` / `clippy -D warnings -D clippy::undocumented_unsafe_blocks` / `selfcheck --strict` /
   `acceptance --strict`）。
3. **L2/L3 变更需拍板**：改磁盘格式、换平台库、动依赖取舍（#8/#22/#29/#33）——先列选项、写清代价，再由需求方选。
   两天里拍了三轮：第一轮（#8 保留特性/收紧边界、#22 换库、#29 迁移、#33 先量再优化）、第二轮（#29 输入层解耦、
   #40 全面归档、补回 Unix killpg、补回 Job Object）、第三轮（"修所有"：BOM 对齐上游、51 条环境失败与 flake 清零）。

### 1.2 五类改动（每次提交都能归到一类）

| 类别 | 含义 | 例子 |
|---|---|---|
| **纯搬移** | 代码换位置，字节/调用不变 | transcript 存储下沉 session（L-47）、`TurnCtx` 拆三组（L-48）、`cli/src/tui.rs` 拆出 `platform.rs` 与 `terminal_input.rs`（L-59）、输入层解耦 |
| **换表达口径** | 同样的数据换成类型/枚举/常量 | `ModelError` tagged enum、`Layer`/`RetryPolicy`、`ReportedUsage`、`MetaSnapshot`、`EventKind`、`jsonnum` |
| **删重复** | 多份实现收敛为一份 | `sse::Decoder`（4→1）、`jsonpy`（`tokens` 去重）、`fsutil::write_atomic`（7 处写盘）、`http/blocking.rs`、`SafePath`、测试 helper |
| **朝向上游的修正** | 之前偏离了，改回来 | BOM 不再剥（parity 45/45）；`ws::token_count`/`anthropic::block_index` 用 Python `int()` 取数；带图 steer 提升为下一轮时解码回字节（L-62）；Unix 终端尺寸读 stdout 语义 |
| **有意偏离（登记）** | 平台/语言所限或鲁棒性选择，逐条写 `docs/18` | Windows 原生终端（上游拒绝 Windows）、锁顺序 debug 断言（L-46）、PTY 退出码/握手（L-55）、/api/models 去 O(n²) 同值优化（L-61） |

> 约定：**不为了"看起来统一"改可观测面**。例如 `pty.rs` 没改成 `blocking::mapped`（会多 `detail` 键，L-55 评估记录）；
> `#11/#12/#14/#17/#21/#24/#23/#27` 评估后**有据放弃**，理由写进 `docs/16` §7.26/§7.27 与复评报告。

---

## 2. 第一天（12-14）：从"评审项"到"控制流级对照"

### 2.1 批次轨迹

| 批次（README 口径） | 主题 | 关键落地 | 测试总数 |
|---|---|---|---|
| 首评修复与模型差分 | 按独立源码测评修 P0/P1/P2 | WS 帧、取消、Retry-After、流尾 flush、模型发现地址闸门；新增 `tools/parity_modelcalls.py`（44/45 + 1 BOM 登记） | 1,749 |
| 第二批 | L3 契约与错误模型 | `ModelError` tagged enum、`Layer`/`RetryPolicy`、`classify_recovery` 纯函数、`tools/contract_extract.py` + `docs/archive/contract.draft.md`（L1 173 / L2 334 / L3 409 / L4 115） | 1,750 |
| 第三批 | transcript/SSE/conformance | `py_dumps_items` 借切片去掉整份克隆；`last_good` 改 hard_link；SSE 分帧 4→1 的 `sse::Decoder` + 任意切分点属性测试；CI 分级 | 1,753 |
| 第四批 | Responses 单遍装配 | 三次解析合并为一次遍历 `responses_stream::Assembler`；终止事件后不再转发（对齐上游 `return`）；删 `responses_final_response` | 1,756 |
| 第五批 | 写盘收敛 | `fsutil::write_atomic` / `write_atomic_unique` 收 7 处写盘；更正"全缺 fsync"说法 | 1,758 |
| 第六批 | jsonpy / SQLite / 构建卫生 | `tokens`→`jsonpy` 去重 + CPython 夹具；SQLite WAL + `user_version`；`rust-toolchain.toml`、`deny.toml`；清零用 `thiserror` | 1,760 |
| 第七批 | **五路并行** | Usage 强类型、CONNECT 隧道分块读（`Prefixed<S>`）、`controller_async`、SSE `Arc<Value>`+hello 同锁、CLI 配置委托 session（删 390 行副本）、快照暂存 `git add -u`+字面量路径、`SafePath`、`EventKind` 雏形 | 1,760 |
| 第八批 | 并行第二轮 | `agent/src/meta.rs`（31 键常量 + `MetaSnapshot`）、server 8 个路由文件的 `Result<Response, RouteError>` 推广（~110 处）、`core/lock.rs` 新增 `LockKind`/`order`/`acquire_ordered` + debug 逆序断言 | 1,767 |
| 第九批 | 结构收敛 | **#32 分层倒置**（session 不再依赖 agent）、**#5 `TurnCtx` 拆三组**、`http/blocking.rs` 收 30 处阻塞、路由树拆 7 组、#34 调用方接入、事件名统一、测试 helper 抽层、#40 首批归档 | 1,770 |
| 第十批 | 锁 API 与上游体检 | `try_acquire_ordered`、cli 事件分派收尾、server 再收 9 处同步 IO、worker 异常诊断、`UPSTREAM.lock` 重钉、`reanchor.py` 体检 | 1,772 |

### 2.2 第一天的四条思路

1. **先建判据，再动刀**：契约反抽（`contract_extract.py`）、byte-assertions 实测（8,064 条断言里真正 L4 只有 54 条 →
   批量 codemod 不成立）、`measure_byte_assertions.py`、parity 台架、状态机表——"哪些能机械改、哪些必须人工判"由数据定。
2. **字符串/裸值 → 类型**：错误（tagged enum）、重试层（`Layer` + `RetryPolicy`）、恢复分支（`classify_recovery -> Vec<Recovery>`）、
   Usage（`ReportedUsage` + `core::pricing::Usage`）、Meta（常量 + `MetaSnapshot`）、事件名（`EventKind`）、错误体（`ErrorDocument` 等 typed 结构）。
3. **重复 → 单一来源**：SSE 解码、Python JSON 拼写、写盘、阻塞收口、路径身份（`SafePath` 用 `compare_key`）、测试 helper；
   每一处都带"字节不变"的陈据（测试或逐字节断言）。
4. **依赖方向与锁拓扑**：`session` 不再依赖 `agent`（transcript 存储是会话层的事）；`core::lock` 给出 `LockKind`/`order`，
   debug 下逆序 panic、跨线程 drop 用 `Arc<AtomicBool>` 惰性退休；`Hash`/`Hub` 热路径保持"一把锁 + 一个 `Arc`"。

---

## 3. 第二天（12-15）：拍板、复核、收口、"修所有"

### 3.1 批次轨迹

| 批次 | 主题 | 关键落地 | 测试总数 |
|---|---|---|---|
| 第十一批 | 拍板后实施 | #22 `pty.rs` 平台层换 `portable-pty 0.9`（1429→882 行、unsafe 29→0）；#29 剪贴板换 `arboard`（unsafe 7→0）、终端尺寸/Unix raw mode 换 `crossterm`；#8 保留 `arbitrary_precision` + `core::jsonnum` + 入站 typed + 数字形态矩阵（15 保真 / 3 仅指数拼写规范化）；#33 实测 2-turn 会话 7 次/4,832 B → 6 次/3,908 B，只做"无变化不写" | 1,790 |
| 第十二批 | 复核后收口 | 复核发现两处退步并**补回**：Unix 进程组 `killpg`（对齐 `terminals.py:98-108`）、Windows Job Object（`KILL_ON_JOB_CLOSE`，实测孤儿 `ping` 在 `close` 后消失）；#29 输入层解耦（`tui/src/terminal_input.rs` 纯 `Parser` + `cli/src/tui/platform.rs` 17 个 `unsafe` 逐块 SAFETY，`cli/src/tui.rs` unsafe 17→0）；#40 全面归档 13 个 03/06 文档（12,280 行，原位 7–8 行存根，`archive/README.md` 15 件索引），`tools/acceptance.py::doc_routes()` 改读 archive | 1,795（新增解析器 4 测 + Job Object 探针 1 测） |
| 第十三批 | **修所有** | parity **45/45**（撤销 BOM 剥离，L-36 改为无差异）；51 条失败根因 Low IL → Medium IL 下通过；2 条夹具在 `E:\Agent` git 仓库内 → `GIT_CEILING_DIRECTORIES`；`/api/models` efforts O(n²)：5,261 模型目录 >60 s → **0.55 s**（`model_efforts_for`，L-61）；带图 steer 被提升为下一轮时历史丢 `images`/`pictures` → 解码 pending parts 回字节（对齐 `control.py:612-616`，L-62）；两条时序敏感用例不再绑定调度（L-63） | **1,795 = 1,788 通过 / 0 失败 / 7 ignored** |

### 3.2 第二天的五条思路

1. **平台依赖替换"以行为定"**：换库（portable-pty / crossterm / arboard）只换实现，不换契约；换完要**回头复核旧能力是否丢**——
   丢了就补（Job Object、killpg、`ESC[6n` 握手处理）；crossterm 表达不了的部分（OSC 11 回包、私有 CSI、Windows raw mode）
   **不硬迁**：把 Parser 抽成纯逻辑层、平台读取收进独立模块，为将来换后端铺路（L-56/L-59）。
2. **先量，再改**：#33 的 append-only 被数据否掉（每 turn 1.5 次 transcript 整写、~2.4 KB），只保留低风险的"无变化不写"；
   `/api/models` 的 O(n²) 则是实测 >60 s 才被发现、修复后 0.55 s 的**真痛点**——同一个原则，相反的结论。
3. **差异必须朝上游，不能相反**：BOM 剥离曾被视为"鲁棒性改进"，但 parity 卡在 44/45；拍板"修所有"后选择撤销偏离，换 45/45；
   带图 steer 历史缺图是 Rust 侧实现漏了解码（上游有），修回；`ws::token_count` 的 `1.0`/`1e3` 取数也是修回。
4. **文档是交付物**：每批同步 `docs/07` 台账、`docs/18` 差异（带"上游升级如何复核"）、`docs/23` 状态机表、`docs/16` 上游复核清单、
   `docs/10` §14、`docs/README`、复评报告；#40 把 15 个逐行转录件归档到 `docs/archive/`（归档≠删除，原位存根保链接）；
   `contract.draft.md` 由 `contract_extract.py --write` 重生成。
5. **上游跟踪做成可复现的测量**：`upstream_lock.py` 重钉（0.1.5/46 文件/22,141 行）；`reanchor.py --check` 体检 1,500 个参考点
   = 658 可核对 / 174 无法核对 → `docs/audit/upstream-anchor-drift-2026-12-14.md` 逐条清单；处置口径 `docs/16` §7.25：
   锚点是提示，判据是 `vendor/` 原件 + 哈希 + parity 台架 + 测试；新增文档优先写符号名。

---

## 4. 按主题看两天（跨批次的纵向线索）

### 4.1 错误与重试：从字符串分派到类型与纯函数

`ModelError`（`Transport`/`Status`/`Stream`，`status()` 只是投影，`code` 由变体携带）→ `Layer`（Request/Stream/Connection）+
`RetryPolicy`（limit/delay/budget）→ `classify_recovery(&failure, RecoveryInputs) -> Vec<Recovery>`（分支顺序 = 策略，
表驱动测试逐条断言）→ 服务端 `RouteError` + `Result<Response, RouteError>` + `http/blocking.rs`（`JoinError` 统一 500 envelope）。
对应 `docs/18` L-39/L-40 附近、`docs/23` §1/§2。

### 4.2 性能与 IO：先量后改

| 点 | 做法 | 结果 |
|---|---|---|
| Responses 三次解析 | `Assembler` 单遍 | 删一份函数 + 3 测（L-04） |
| CONNECT 逐字节读 | 4KB 分块 + `Prefixed<S>` 回放超读字节 | 6.5 万次 syscall → 数百次 |
| SSE 事件复制 | `Arc<Value>` + 订阅者单锁（hello 的 seq/state 同锁） | 一次 emit 不再深拷贝 |
| transcript 整写 | 实测 3.5 次/turn、2.4 KB/turn → 只做"无变化不写" | 7 次/4,832 B → 6 次/3,908 B（L-58） |
| `/api/models` efforts | 5,261 模型目录实测 >60 s → 表提到循环外 `model_efforts_for` | **0.55 s / 461 KB**（L-61） |
| 是否做 WAL/append-only | 实测不痛 | **不做**（L-58 记理由） |

### 4.3 平台层：三块（终端 PTY / TUI 输入与剪贴板 / 剪贴板取图）

```
Windows 原生扩展（上游 terminals.py:20-21 直接拒绝 Windows）
├─ server/src/pty.rs     portable-pty 0.9 平台层（Job Object + taskkill 回退；ConPTY 握手预排 ESC[1;1R）
│                        Unix：libc::killpg(SIGHUP→2s→SIGKILL) 对齐 terminals.py:98-108（L-55）
├─ tui/src/clipboard.rs  arboard 3.7 原生层（Win32 FFI 7 处 unsafe → 0；helper 链/OSC52/PowerShell 回退不变，L-56）
├─ cli/src/tui/platform.rs  Windows raw mode（17 个 unsafe 逐块 SAFETY）+ stdin 读取线程 + 屏幕替代/panic hook
├─ tui/src/terminal_input.rs 纯 Parser（475 行、0 unsafe；字节流→Incoming，注入 Instant 控制 Esc 超时，L-59）
└─ cli/src/tui.rs        驱动层（1073→548 行，unsafe 17→0；事件循环/dispatch/draw）
```
未迁的只有两件：事件解析与 Windows raw mode——原因（crossterm 0.29 能力不足）写在 L-56，解耦后的替换路径写在 L-59。
残余差异：Unix 信号退出码 `-signal`→`1`、ConPTY `INHERIT_CURSOR` 的握手处理、Job 赋值微窗口、Unix 分支本机未编译（L-55 a–g）。

### 4.4 依赖方向

- **session → agent 倒置**（#32）：transcript 存储（`TranscriptStore`/`save_transcript`/`Edited`/`last_good`）是会话状态 →
  下沉 `freehand-session::transcript`；缩进 JSON 写 `core::jsonpy::dumps_indent`；`agent::transcript::*` 保留 re-export。
- **core 不自知业务**：`pricing`/`jsonpy`/`jsonnum`/`lock`/`modelmetadata`/`fsutil`/`paths` 都是纯能力。
- **providers 只依赖 core**；server 编排 agent/session/workbench；cli/tui 消费已塑形的 `Value`（tui 不组装 runtime）。
- **#24 抽 `freehand-runtime` 评估后不做**：重复只在 cli 内部的"事件塑形"（已由 `EventKind` 收敛）；下沉 `core::events`
  收益等同而风险更低；等 server/workbench 出现同一塑形再建 crate。**#23 Hub actor 评估后不做**：热路径已是一把锁+`Arc`，
  actor 化只会加 mpsc/oneshot 跳转并串行化查找。

---

## 5. 协作方式（多子代理并行 + 主 agent 统一编译）

```
时间线（12-14 ~ 12-15）：每轮 2–5 个子代理，按 crate 划写域，互不重叠
  ├─ agent/core     （Meta/Usage/TurnCtx/分层倒置/锁 API）
  ├─ providers      （SSE typed/错误体/jsonnum/token_count）
  ├─ server         （Result 推广/blocking/controller_async/SSE/路由树/PTY）
  ├─ cli+tui        （事件名/配置委托/阻塞 IO/输入层解耦/事件分派/剪贴板）
  ├─ workbench+session（SafePath/快照暂存/测试 helper/transcript 测量）
  └─ docs           （归档/锚点体检/README 索引）
主 agent：只读回报 → 统一 cargo fmt/check/clippy → 全量测试 → 修错 → 写台账/差异/状态机表/报告
```

**规则（都是踩过之后定下的）**
1. 子代理**不跑全量构建/测试**（早期并发构建抢 target 锁、互相看到依赖中间态；测试还会起 `freehand.exe`/PTY 子进程导致
   `LNK1104`）——只编辑 + `cargo fmt -p`，编译/测试/台账由主 agent 统一做。
2. **写域不相交**：按 crate/dir 分配；跨 crate 的项（#32、#5、#24）单独成批或明确评估后不做。
3. 主 agent 负责把子代理的口头"等价"落成可验证证据：能证 prove 的写成测试/断言，不能证的在 `docs/18` 写"复核点"。
4. 环境/工具出问题（Low IL、git 仓库嵌套、cargo 中继）先查根因、登记到 `docs/16`/`docs/README`，**不改测试迁就**。

---

## 6. 经验教训（给后来者）

1. **"环境性失败"要证实，不要口头带过**：51 条失败两天里一直被记成"本机环境"。最后用 `whoami /groups` 证明是 Low IL 令牌，
   换 Medium IL 后 51 条全过——**能修的就不要长期挂在"环境"里**。
2. **测试别绑定调度**：① `two_messages_never_start_two_turns…` 并发发送依赖谁先到（默认 mode=steer，后到者会被折进同一 turn）；
   ② `test_images_sent_while_working…` 假设延迟图片一定 mid-turn delivered，实际可能被提升为下一轮（`control.py:612-624`）；
   ③ `idle()` 可能在两轮之间返回。修法都是等"不变量事件"（两个 `turn_end`、投递之后的 `idle`）而不是等固定时点。
3. **flake 要追根因，不要重跑掩盖**：`m7` 的 60 s 超时背后是真实用户的 O(n²) 首屏（5,261 模型目录），修完后 0.55 s。
4. **"统一"不能改可观测面**：错误 envelope 的键集（两键 vs 三键）、事件字段（`pics`/`queued`）、文件字节，都是契约。
5. **拍板留痕**：三轮问答的选项、理由、后果记在 `docs/16` §7.27/§7.29 与复评报告 §21/§22/§23；否定项（#11/#12/#14/#17/#21/#23/#24/#27）
   也写理由，避免下次重新评估。
6. **临时探针要撤回**：定位 `/api/models` 时在 `routes_settings.rs` 插了 `eprintln!`，定位后已全部撤回（`grep '[probe]'` 为 0）。

---

## 7. 可复现的门禁配方

**环境**（本机沙箱；`AGENTS.md` 有完整说明）
```powershell
. E:\Agent\.toolchain\env.ps1        # cargo 1.100.1 / target=E:\Agent\.tmp-build\fh-target / python 3.13
$env:GIT_CEILING_DIRECTORIES = 'E:\Agent'   # 夹具在 E:\Agent 这个外层 git 仓库内时，别让 git 解析到外层仓库
# 关键：用 Medium 完整性运行（Low IL 下 Git Bash 报 "couldn't create signal pipe, Win32 error 5"，所有 bash 依赖用例必失败）
# 离线构建：cargo ... --offline（crates 均在 E:\Agent\.toolchain\cargo 缓存；新增 crate 时先起 python mirror.py 8787）
```
**命令**
```powershell
cargo fmt --all --check
cargo clippy --workspace --exclude freehand-desktop --all-targets --offline -- -D warnings -D clippy::undocumented_unsafe_blocks
cargo test  --workspace --exclude freehand-desktop --no-fail-fast --offline -j 2
$env:FREEHAND_UPSTREAM = 'E:\Agent\FreeHand-rs\vendor\freehand-0.1.5'
$env:PARITY_UPSTREAM_PYTHON = $env:FREEHAND_TEST_PYTHON
python tools\selfcheck.py --strict      # 应 no problems
python tools\acceptance.py --strict     # 应 strict: PASS
python tools\parity_modelcalls.py       # 应 45/45 cases match upstream, 0 registered divergence(s), 0 unexplained
python tools\reanchor.py --check --show 400   # 锚点体检（report only）
```
**最近一次实测（2026-12-15，Medium IL + 上述环境变量）**：全量 **1,795 = 1,788 通过 / 0 失败 / 7 ignored**；`clippy`、`fmt` 通过；
`selfcheck` no problems；`acceptance` PASS；`parity` 45/45+0+0。日志在 `E:\Agent\.tmp-build\test-run35.log`（VCS 外）。

---

## 8. 未决与后续

| 项 | 状态 | 下一步 |
|---|---|---|
| Unix 终端分支（`pty.rs` 的 `killpg`/Unix 实现） | 本机只有 MSVC 目标，未编译/未运行 | 在 Linux/macOS 上 `cargo check -p freehand-server --all-targets` + `cargo test -p freehand-server --lib pty`/`terminal_routes` |
| 本机在 Low IL 下复跑 | 51 条 bash 依赖用例必失败 | 用 Medium IL 会话；m7 等夹具目录若在 git 仓库内需 `GIT_CEILING_DIRECTORIES` |
| `docs/18` L-55 (b)(c)(e)(f') 等换库残余差异 | 已登记 | 上游升级时按 `docs/16` §7.29 复核；若 portable-pty/crossterm 能力变化再评估 |
| #24 `freehand-runtime` crate、#23 Hub actor、#17 鉴权中间件、#21 部分合并 | 评估后不做（理由在 `docs/16` §7.26/§7.27） | 需求变化时重启评估 |
| L2/L3 待拍板项 | 已拍板：#8 保留特性收紧边界、#22 换 portable-pty、#29 迁移（部分）、#33 整写+无变化不写 | 无 |
| 上游升级 | `UPSTREAM.lock` 0.1.5 锁定；锚点 174 条需人工 | 按 `docs/16` §7.25 五步：重钉 → `reanchor --check` → `gen_fixtures --check` → parity → `docs/23` 逐条对照 |

---

## 9. 索引（去这些地方看细节）

| 想知道 | 看 |
|---|---|
| 每一批改了什么、测试多少、谁做的 | `docs/07` 台账 218–234；`docs/10` §14 |
| 为什么某处写得"怪"、上游升级怎么复核 | `docs/18` L-1..L-63（每条最后一列是复核点） |
| 某个上游分支在 Rust 的落点与判定 | `docs/23`（81 分支；§9 锁顺序、§10 终端 PTY 为两天新增） |
| 上游升级五步、拍板记录、锚点体检 | `docs/16` §7.22–§7.29、§7.25、§7.27 |
| 评审项逐条结论、剩余项 | 复评报告 §17–§24；`docs/README`「当前执行路线」 |
| 已归档的逐行转录件 | `docs/archive/README.md`（15 件） |
| 契约草案（L1–L4 分层） | `docs/archive/contract.draft.md`（`tools/contract_extract.py --write` 生成） |
| 验收判据与证据 | `docs/11-acceptance.md`、`tools/acceptance.py` |
