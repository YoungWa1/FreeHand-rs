# SuperAgent 接入 FreeHand-rs 设计方案（可评审稿）

- 日期：2026-12-24。性质：**只读调研 + 方案**，未修改 `E:\Agent\FreeHand-rs` 任何文件，未跑构建/测试/发布，未提交。
- FreeHand-rs 基线：初稿 `HEAD ca9865c`；§1.2.1 增补曾复核于 `HEAD c5f9822`；**2026-12-24 修订（评审后）：全文 `路径:行号` 的 FreeHand 引用逐条复核于 `HEAD de3997249bd6f8aafc7304d0f7499f94822d51f8`（main，核对时间 2026-12-24 15:40 前后，`git rev-parse HEAD` 实读）**——结果：**0 处漂移**（c5f9822→de39972 的 3 个提交只拆了 `freehand-cli/src/diagnostics.rs`、`freehand-tui/src/commands.rs` 并同步 docs，本方案未引用这些文件的行号；工作树无未提交的源码改动（只有一份未跟踪的 `docs/` 副本））；另修正 1 处事实错误（`extras.json` 缺失＝不装门，不是 fail closed），新增 §2.5/§6.2 的引用若干；**2026-12-24 第二轮（复审后）**：改 §1.4 第 4 条（缺失 vs 损坏分写）、§2.5（补桌面 home 与双 home 探测）、退出码 3 口径（§6.6 及全文同步）、§6.2 提示词引号。详见文末「修订记录」第 5 条。
- 原型依据：`deepseek-ai/dsh-superagent-prototype`（main 树 `8c32a9d`，MIT）的 `docs/000–007` 与 `src/`、`cordis.patch.yml`（2026-12-24 取 GitHub tarball 核对）。引用原型文档写作「原型 docs/00N §小节」；补充的源码依据写 `src/…` / `cordis.patch.yml`。
- 行号均为当前工作树文件的行号；行号只在本次 HEAD 上有效。

---

## 0. 结论摘要（先看这一页）

**一句话**：FreeHand-rs 是一个"会话级"的编码 agent harness——有人发起一个会话，模型用 bash 干活。SuperAgent 要补的是它缺的三件事：**没人时也在的常驻入口（Router）**、**跨会话的工单/授权/审计模型**、**每单独立上下文与目录的持久化 Worker 调度**。

**SuperAgent 与 SubAgent 的关系（2026-12-24 核实，详见 §1.2.1）**：二者是**互补的两层**，不是替代。SuperAgent 管跨会话的工单/授权/调度（Worker = 每 Ticket 一个独立执行会话）；SubAgent 是 Worker 会话内模型用工具自派的子 agent（DSH 原型用内置 `subagent`；FreeHand-rs 的对等物是默认关闭的可选 `subtask` 工具）。原型里 Worker 的 preset 带 `subagent`、主 Session 的 Router preset 不带；FreeHand 接入方案只新增 SuperAgent，不新增、不改写 SubAgent 对等工具。

**建议形态（推荐，非唯一）**

1. 新增 workspace crate **`freehand-superagent`**（库），只依赖 `freehand-core` / `freehand-session` / `freehand-providers` / `freehand-routing`，再加 `rusqlite`（与 `freehand-workbench` 同款）。
2. 在 `freehand-extras` 的 `freehand-rs` 上加一个**子命令族** `freehand-rs superagent init|run|status|tickets|stop|…`（产品化层的位置，见 `docs/26-security.md` §10、`crates/freehand-extras/src/main.rs:1-11`）。
3. 以**独立常驻进程**运行（不是塞进 `freehand web` 的服务进程）。Worker 不是线程，而是 **`freehand-rs -p <task> --json` 子进程**（续聊用 `--resume <会话> -p … --json`）——这正是现有 `subtask` 工具已经在用的模板（`crates/freehand-agent/src/subtask.rs:1-22,139-197,199-315`），并复用其 `session`/`result` NDJSON 事件（`crates/freehand-cli/src/headless.rs:636-684`）。
4. **不动上游等价核**：`freehand-agent`、`freehand-session`、`freehand-cli`、`freehand-server`、`freehand-workbench` 的既有行为、路由、会话磁盘格式都不改；新状态另存 **`$FREEHAND_SUPERAGENT_STATE_DIR/superagent.sqlite3`**（默认 `~/.freehand-superagent`；SQLite，WAL，单写者），**不放进用户的 `$FREEHAND_HOME`**；而 Worker 子进程的 `FREEHAND_HOME` 仍指用户的 FreeHand 配置目录，所以 `config.json`/`auth.json`/`extras.json` 与 `sessions/` 照旧共享（§2.5）。
5. 无人值守下**审批门默认 `deny`**（`ask` 没有终端回答即拒绝，`crates/freehand-extras/src/gate.rs:26-63`）——前提是 Worker 的 `FREEHAND_HOME` 里有 `extras.json` 且 `approval.enabled=true`，**缺文件时门根本不装**（§7.4）；**凭据不落 SuperAgent 库**：GitHub 走隔离配置目录的 `gh` CLI 或 DPAPI 保护的 `auth.json`（`crates/freehand-core/src/secrets.rs:23-69`）。
6. 面板/API 只绑 `127.0.0.1`，沿用 `freehand-server` 已验证的 `Host`+`Origin`+`Content-Type`+`Bearer` 四重校验思路（`crates/freehand-server/src/http/auth.rs:38-72`）。

**分期**：M0 细节确认 → M1 骨架（本地文件队列 + SQLite + 手动工单 + Worker 子进程）→ M2 GitHub 渠道 + 准入规则表 + 模型研判 → M3 韧性（重试、watchdog、重启恢复）→ M4 面板 → M5 可选（webhook、更多渠道、Web UI 集成）。详见 §9。

**需要用户拍板**：部署形态、渠道范围、凭据方式、Agent 用哪个 GitHub 账号、worker 的审批门策略、并发与超时默认值、面板入口、评估模型、是否跨平台、是否加进 Web 前端——共 10 条，见 §10。

---

## 1. 目标与非目标

### 1.1 FreeHand-rs 现状（只读勘察，带出处）

| 能力 | 现状事实 | 出处 |
|---|---|---|
| 工作区 | 11 个 crate：core / providers / agent / session / cli / server / workbench / tui / extras / routing / gates | `Cargo.toml:3` |
| 依赖方向 | `core` 是底座；`session`/`providers`/`routing` 只依赖 `core`；`agent` 依赖 core+providers+session+routing；`cli` 依赖 core/routing/providers/agent/session/workbench/server/tui；`extras` 链接 `cli` 并内嵌核心 CLI（`freehand_cli::main_entry_with`） | 各 crate `Cargo.toml`；`crates/freehand-extras/src/main.rs:541` |
| 模型界面 | 默认只有一个 `bash` 工具（开启 `FREEHAND_SUBTASKS=1` 另加 `subtask`，见 §1.2.1），模型自己编辑 transcript；`-p` 无头运行，`--json` 每行一个事件（首行 `session`，末行 `result`） | `README.md:1-5`；`crates/freehand-cli/src/headless.rs:636-684` |
| 会话持久化 | 每个会话一个目录：`session.json`、`config.json`、`task.md`、`transcript.json`、`messages.json`、`log/journal.jsonl`、`.state/meta.json`、`.state/session.lock`、`snapshots.git` 等 | `crates/freehand-session/src/paths.rs:268-343` |
| 全局设置 | `$FREEHAND_HOME/config.json`（硬链接锁 `config.lock`）、`auth.json`（密钥；Windows 可 DPAPI 信封）、`extras.json`（产品化层） | `paths.rs:100-131,117-121`；`crates/freehand-routing/src/config.rs:41-110` |
| HOME 定位（2026-12-24 核实） | 只看环境变量 `FREEHAND_HOME`（非空即用），否则 `~/.freehand`；**没有 `--home` / `--config` 之类的 flag**；三个文件、`sessions/`、trust 都在同一个 home 下 | `crates/freehand-session/src/paths.rs:15,21-23,32-40,46-83,87-92,100-105,117-121`；`crates/freehand-routing/src/config.rs:78-80,83-85` |
| 跨进程互斥 | `flock`/`LockFileEx` 文件锁；已定义 `Session`/`Home`/`Config` 三类的固定获取顺序 | `crates/freehand-core/src/lock.rs:1-20,150-200` |
| 审批门 | `extras.json` 的 `approval.enabled/mode`（`deny`/`ask`/`yolo`/`off`）+ 规则表；通过 `FREEHAND_BASH` 钩子把 bash 工具调用变成 `freehand-rs -lc <cmd>`；`danger()` 做归一化、去引号、解释器链递归。**`extras.json` 缺失时不装门**（`Approval.enabled` 默认 `false`）；损坏才 fail closed | `config.rs:41-63`；`crates/freehand-extras/src/gate.rs:26-63,157-230`；`crates/freehand-core/src/gate.rs:10-76`；`crates/freehand-extras/src/main.rs:430-443,502-518` |
| Web 服务 | `freehand web` 绑 `127.0.0.1`，`web.json` 放 URL+token+pid+build；axum 路由 49 条（`server.rs` 46 + terminal/workbench 3）；四重校验；SSE 是每会话内存事件日志 | `crates/freehand-cli/src/web.rs:43-53,162-190,489-500`；`crates/freehand-server/src/server.rs:78-163`；`http/auth.rs:38-72`；`sse.rs:49-118` |
| 桌面壳 | Electron，只做窗口：`spawn(freehand-rs, ["web","--background"])`，加载回环地址；带 `FREEHAND_ENCRYPT_AUTH=1` | `desktop/src/main.ts:1-5,249-260` |
| 只读状态页 | `freehand-rs --serve [PORT]` 绑 `127.0.0.1:8787`，仅 GET/HEAD，校 Host，同步 TcpListener，32 并发封顶 | `crates/freehand-extras/src/serve.rs:1-8,37-60` |
| 子任务（SubAgent 对等物） | `FREEHAND_SUBTASKS=1` 时给模型加 `subtask` 工具：同 turn 并发（默认 4）、同工作目录、`-p --json` 全新子进程/新会话（不 `--resume`/`--fork`）、深度≤2、超时 600s、`kill_tree` 杀进程树、`FREEHAND_SUBTASK_CHILD=1` 不二次选路由；只回传末条 `result.summary` | `crates/freehand-agent/src/subtask.rs:1-34,139-153,199-315`；`crates/freehand-cli/src/headless.rs:113-114` |
| 子任务前端 | 后端事件已通：`subtask` 进度转 SSE `tool_output`（前缀 `[subtask N]`）；Web/桌面仅通用工具卡片，TUI 仅最终 3 行；无专属 SubAgent UI、无子会话链接（子进程 `session` 事件被丢弃）、开关仅环境变量 | 见 §1.2.1；`crates/freehand-server/src/control/turn.rs:1314-1332`、`crates/freehand-server/web-src/app.ts:1005-1045`、`crates/freehand-tui/src/render.rs:401-404,463`、`crates/freehand-agent/src/subtask.rs:316-327` |
| 路由池 | `extras.json` 的 `routes[]`（优先级/成功率降级/冷却/日预算）+ 核心侧请求级 failover | `crates/freehand-routing/src/router.rs:1-70`；`README.md:23-35` |
| SQLite 先例 | 只有 workbench 用 `rusqlite`（bundled）：`$FREEHAND_HOME/workbench.sqlite3`，WAL + `user_version`，只有 `ui`/`revisions` 两张表 | `crates/freehand-workbench/src/workbench/tools.rs:216-247`；`crates/freehand-workbench/Cargo.toml` |
| 安全模型 | 命令以你的 OS 账户运行，**无沙箱**；仓库内容是不可信输入；审批门是"安全带不是沙箱" | `docs/26-security.md:11-36,190-202` |

**缺的东西（就是 SuperAgent 的落点）**

- **没有常驻入口**：所有运行都由人发起——`-p` 一次、TUI 交互、web 会话由页面创建、桌面壳只起 web 服务（`desktop/src/main.ts:251`）。没有任何"进程在，活就进来"的机制。
- **没有跨会话的对象模型**：会话之间互不相识；没有 Ticket（工单）、Mandate（授权）、Subscription（订阅）、规则表、准入表这类可查询的状态；全部状态是按会话目录散落的 JSON（`paths.rs:268-343`）。
- **没有外部渠道**：没有 GitHub / 邮件 / 群聊的 Source；`subtask` 也只是同 turn 内的模型调用，不存在"从外部事件起一单"。
- **没有耐久调度**：`subtask` 的并发是 turn 内的信号量（`subtask.rs:199-215`），turn 结束/进程退出即没有；没有持久队列、租约、心跳、重试退避、重启恢复。
- **没有看板和状态机**：`--serve` 是静态只读页（`serve.rs`），`freehand web` 页面是按会话的聊天界面，不是工单视图。

### 1.2 SuperAgent（原型）机制要点（带出处）

> 以下每条都只来自原型文档；不要在实现时凭印象加概念。

**领域模型（原型 docs/001 §Flow、§Concepts）**

- 流程：`Source → Trigger → Thread → Eval → Ticket → Assignment → Executor → Report → Channel`。
- **Source**（渠道实现+实例配置）产生不可变 **Trigger**；Trigger 属于一个或多个 **Thread**（同一 Source 内按时间排序）；**Channel** 是 Thread 的写侧。
- **Thread 同一时刻至多一个 Eval**；**Eval** 无状态，输入是 Trigger 批 + Thread 快照 + 该 Thread 全部 Ticket + 当前 Policy，输出 **Decision**（accept / stop / ignore / unavailable）。
- **Ticket** 是授权工作单元：只由 Eval 的 accept 创建；带一个不可变 **Mandate**（Policy 版本、范围、强度、匹配规则、发送者身份、接收范围）；Ticket 自带状态机（open→ended，可被人消息 resume），**不跟随 Executor 会话状态**。
- **Assignment**：Ticket 与一个 Executor 实例的绑定，pending→running→ended；一个 Ticket 可以多次 Assignment。
- **Subscription**：Ticket↔Thread 多对多；订阅 Thread 上的 Trigger 扇出为上下文，**不给新授权**（原型 docs/002 §Context-only subscriptions）。
- **Report**：`progress / waiting / ready / blocked / failed / dropped`。

**授权（原型 docs/002）**

- 两条路径：新工作走 **Eval**（gate + assessment）；已有工作上的继续走 **Subscription 扇出**，不带新权限。
- **Strengths**：`explicit`（名单内的人 @/私聊，或已有 Ticket 的 Thread 上的跟进）、`inferred`（名单外的人在已有 Ticket 的 Thread 上跟进、准入表推断、列出的 bot）、`not admitted`（其他 bot、准入表忽略、`off` 模式下的 inferred）。
- **Admission table**：每个 Source 一张按"接收范围"（GitHub：新 Issue / 新 PR / 评论 / 默认分支 CI）的表，每行三格（名单内未 @、名单外 @、名单外未 @）→ explicit / inferred / ignore；默认：名单内未@=inferred，名单外@=ignore，未@未@=ignore。
- **Accept mode**（Policy 的一部分）：`off` 什么都不接；`observe`（**默认**）只记录"would accept"；`auto` 才真接 inferred。**explicit 在所有模式下都接**。先 `observe` 看记录再切 `auto`（原型 docs/000：先窄后宽）。
- **规则**：每种主动工作一类规则；评估必须对每条启用的规则给出判断；自动接单至少命中一条规则；Mandate 记录命中的规则，规则文本进 Executor 指令。
- **Policy 版本**：规则、accept mode、各 Source 的策略部分构成版本号；版本变化→丢弃进行中的 Eval 并重新排队、给受影响的活 Ticket 发 `policy-changed` Input；**不立即撤销现存 Mandate**。只有三种操作改 Mandate：accept 创建、人的 stop 撤销、恢复前重校验失败吊销（原型 docs/002 §Revalidation before resume）。
- **stop**：Thread 里人说 stop 是普通 Trigger，由 Eval 决定；面板 stop 是命令，直接作用于 Ticket。

**执行（原型 docs/003）**

- **Executor**：每张 Ticket 启动一个独立 Executor Session（命名 `worker-<ticket id>`）和一个独立目录（默认在 `stateDir/work/<short name>`）；Session 以操作者的 OS 用户身份**不带审批**运行命令；**目录和命令 shim 不是安全边界**，能做到隔离的是专用 OS 账户（原型 docs/003 §The Executor；docs/006 §Permissions and isolation）。
- **prepare 命令**：首个 Assignment 前，目录不存在时在 execution root 用 `sh` 跑一次（限 10 分钟）；典型是 `git worktree add` 按 Ticket 建检出（原型 docs/003 §Preparing a Ticket directory；docs/006 §Settings 有完整样例）。
- **并发**：`maxWorkers` 个 worker slot；启动、prepare、活动 turn 都占 slot；**人的消息/状态查询可多占一个 slot**，保证新活挤不掉人的事；CI/bot 等其它 Input 等普通 slot（原型 docs/003 §Concurrency）。
- **执行变量**：`DSH_SUPERAGENT_DIR / NAME / TICKET / BLOCKED_COMMANDS / GITHUB_REPOSITORY / GITHUB_ACCOUNT / GITHUB_NUMBER / GITHUB_PR_HEAD` 等（原型 docs/003 §Execution variables）。
- **失败与恢复**：模型/网络瞬态错误先退避重试 3 次；`blocked`/`failed` 报告后该 Ticket 不再自动收 Input，等人消息；**重启**把运行中的 Assignment 标 "host restarted" 并用恢复注记重开（提醒 Executor 先核对目录、git 历史和 GitHub 再重复外部动作）；**stored work**：先落库再执行，失败按 2s 起倍增到 60s（回复 5s 到 300s）重试；连续 3 次失败才进健康告警（原型 docs/003 §Failure and recovery、§Stored work）。
- **Eval 超时**：从候选送达主 Session 起计时；到期重新排队，连续两次后第三次记 `unavailable`（原型 docs/002 §When Eval does not finish）。

**存储与界面（原型 docs/007、docs/005、docs/006）**

- `Store` 是**一个 SQLite**；Runtime 启动前先拿目录锁防第二个进程；有 schema 版本与迁移（原型 docs/007 §Store）。
- `Engine` 是 Trigger/Thread/Decision/Ticket/Assignment 的**唯一写者**，每条命令一个事务；副作用走**持久 effect 队列**（`assessment/launch/delivery/relay/notice/reply`），事务提交后才执行（原型 docs/007 §Engine、§Effects）。
- 每类状态只有一个写者；跨模块只读或通过写者改（原型 docs/007 §Dependency rules）。
- 管理 API 只在 `127.0.0.1:<port>`，要带自定义请求头并校 `Host`/`Origin`（原型 docs/006 §Management API）。
- 外部看门狗：**不在服务进程内**——在另一个 Harness profile 里建一个定时任务跑 `scripts/dsh-superagent status`，按退出码 0/1/2/3 决定"什么都不做/重启/只报告/等配置"（原型 docs/006 §Start and stop → Hourly check；本文 §6.6 沿用四档并明确 `3`＝配置不满足、与 daemon 是否在跑无关）。
- 面板原则：先回答"现在有需要我的吗"，健康状态不占位；分类定义可核查、互斥且覆盖全部情况（Ticket stage 表）（原型 docs/005 §Principles、docs/003 §Ticket stages）。

### 1.2.1 SuperAgent / Worker / SubAgent：三者关系与互补（2026-12-24 增补）

> 结论：**SuperAgent 与 SubAgent 是相辅相成的两层，不是替换关系**。SuperAgent 是常驻的"工单 + 授权 + 调度"系统层（原型里是 DSH 插件/运行时；本接入方案里是独立守护进程）；Worker 是它按 Ticket 启动的执行会话/进程；SubAgent 是 Worker 会话内由模型用工具派生的子 agent。SuperAgent/Worker 干"一单"（跨会话、持久、有授权），SubAgent 干"会话内的一次分派"（随会话、短命、无独立授权）。

| 维度 | SuperAgent（原型：`dsh-superagent` 系统层） | SubAgent（原型：DSH 会话内的 `subagent` 工具） | FreeHand-rs 现状/对应物 |
|---|---|---|---|
| 层级 | 插件/常驻控制面 + 主 Session（Router）+ 每 Ticket 的 Executor Session（`worker-<ticketId>`） | Worker 会话的工具层：模型调用 `subagent`（`tool-subagent`，`provider: spawn`、`agentPreset: standard`）；主 Session 的 Router preset 不含 | 可选 `subtask` 工具（`FREEHAND_SUBTASKS=1`，默认关）；FreeHand 无 `SubAgent` 实体/命令 |
| 谁创建 | 控制面（Engine/Assignment）：外部 Trigger → Eval → Ticket → Assignment 驱动 | Worker 的模型自己（会话内 tool call） | 父会话的模型自己（turn 内 tool call） |
| 生命周期 | Ticket 持久（open→ended，可被人的消息 resume；可 retry；重启恢复）；一个 Ticket 可多次 Assignment；Runtime 关闭等 10s、进程重启则后台工作直接结束 | 绑 Worker：turn 结束仍有 subagent 在跑时 Worker 保持 working 并占槽；handoff 给人时 subagent 停止；Assignment 结束释放；30 分钟后台限额只杀 shell job、不杀 subagent；子 agent 结束时其 shell job 被杀 | 绑父 turn：同一 turn 的所有 `subtask` 并发启动（默认 4，上限 16）；父 turn 取消/超时按进程树杀；不持久、不可 resume |
| 上下文 | Thread/Trigger/Subscription/Policy/Ticket 历史；Worker Session 持久（同一 Ticket 的后续 Input 继续同一 Session，历史保留；重启有恢复注记） | 子 agent 有 DSH 子会话（`parentSession` 父子关系）；继承 Worker 权限与 `standard` preset；共享 Worker 的会话树 | 全新独立会话（`-p <task> --json`；无 `--resume`/`--fork`）；同 cwd + `FREEHAND_HOME`、继承审批门和连接设置；**看不到父 transcript**；只回传末条 `result.summary`。设计映射：SuperAgent Worker 用 `--resume` 续聊（§6.1） |
| 状态归属 | SuperAgent 的 SQLite（Ticket/Assignment/Report/Decision…，Engine 单写者，跨重启） | DSH 会话树（`ctx.subagents`）；SuperAgent 只经 `ctx.subagents` 等待/列出/释放并限制工具；**不写 SuperAgent store，不建 Ticket/授权** | 子进程自己的会话目录；父 transcript 只记一条 subtask 工具结果；子会话 id 不回传（`forward_progress` 丢弃 `session` 事件） |
| 是否跨会话 | 是：Source/Thread 跨会话、Worker 可 resume、重启恢复 | 否：挂在某个 Worker Session 下的子会话；Router 不装备 | 否：一次子进程、一个新会话，不跨 turn |
| 授权 | Policy/Mandate/Eval/Gate（谁能开工、工单能走多远）+ 可选审批门 | 无独立授权：同 Worker 权限与工具白名单；`limitSubagent` 把 Worker 的 `WORK_TOOLS` 和"Ticket 结束即拒工具"守则套给子 agent（含嵌套）；原型 Worker 本身"不带审批"运行 | 无独立授权：继承父会话审批门与连接设置；不二次参与路由池 |
| 在接入方案中的关系 | **新增**：`freehand-superagent` crate + `freehand-rs superagent` 常驻守护 + SQLite + Worker（每单一个 `freehand-rs -p … --json`，续聊 `--resume`） | **不实现**：原型由 DSH 提供；FreeHand-rs 没有 DSH agent 内核，不新增 `subagent` 工具 | **保留**：`subtask` 是模型单会话内的委派，与 SuperAgent Worker 互补（SuperAgent 不取代它，也不改 `subtask.rs`） |

**原型依据（dsh-superagent-prototype main `8c32a9d`）**

- Worker preset（`dsh-superagent-worker`）挂 `tool-subagent-control` + `tool-subagent`（`provider: spawn`、`toolName: subagent`、`agentPreset: standard`）；Router preset 明确"no subagents"（`cordis.patch.yml:96-111,121-124`；工作 preset 注释见 `cordis.patch.yml:13-18`）。Worker 与子 agent 的 preset 差别：Worker 前台命令 5 秒转后台 job，子 agent 用 `standard` 60 秒（因为子 agent 结束时其 job 会被杀）。
- Worker 会话允许的工具集含 `subagent`、`list_subagent_models` 等（`src/app/sessions.ts:56-62`）；`limitSubagent` 向上找到 Worker 所属 Ticket，对子 agent（含嵌套，最多 8 层）复用 `workOnly`（`WORK_TOOLS` 白名单 + Ticket 结束守卫）（`src/app/sessions.ts:283-312`）。
- 后台与槽位语义：turn 结束时仍有 shell job 或 subagent 在跑 → Ticket 保持 working 并占 worker slot；30 分钟后只杀 job，subagent 可继续；handoff 时 subagent 停止；Assignment 结束释放 subagent（`docs/003-execution.md:29-47`；`src/executor/background.ts:17-20,96-104,141-164`；`src/executor/dsh.ts:166-168,403-408,583-590`；`docs/007-architecture.md:355,532`）。
- 主 Session（Router）不用 subagent；SubAgent 是 Worker 执行"一单"时的会话内工具，不进入 SuperAgent 的领域模型（无 Ticket/Assignment/Report 实体）。原型也明确它的权限不扩大：只保留 Worker 允许的工作工具，Ticket 结束后即拒（`docs/003-execution.md:47`）。

**FreeHand-rs 对应物与现状（HEAD c5f9822）**

- FreeHand 没有名为 SubAgent 的实体或命令。最接近的是 `subtask` 工具：schema 里称子进程为 sub-agent，但它是**默认关闭**的可选层（`FREEHAND_SUBTASKS=1` 才进模型工具表，`crates/freehand-agent/src/subtask.rs:1-13,77-96`；`agent.rs:1559-1561`；`send_client.rs:882-885`）。它每次起全新 `freehand-rs -p <task> --json` 子进程（不是 `--resume`，也不是会话 `--fork`；`subtask.rs:139-153`），新会话目录、同 cwd、同 `$FREEHAND_HOME`、继承审批门；不共享父会话上下文，子会话只回传最后一条 `result` 的 `summary`（`subtask.rs:157-195`）。
- 它与 SuperAgent Worker 的分工同原型一样是两层：Worker 由 SuperAgent 控制面按 Ticket 启动且持久化（§6.1）；`subtask` 是模型在某个会话内部自己派的，绑定父 turn，不产生 Ticket/授权、不进 SuperAgent 的 Report，也不占 SuperAgent 的 worker slot。若运行环境给 Worker 开了 `FREEHAND_SUBTASKS=1`，Worker 也能像原型的 Worker 用 `subagent` 那样用 `subtask` 做会话内分派；**默认关闭**，接入方案不依赖它。
- 上游 `vendor/freehand-0.1.6` 既无 `subtask` 也无 `subagent` 工具；只有 Copilot bridge 对 Copilot 自带的 `agentId` 子 agent 事件做跳过（`vendor/freehand-0.1.6/src/freehand/copilot_bridge.py:85`，不是子 agent 实现）。

**"SubAgent 前端还没实现"的准确范围（核实）**

- 后端事件链路已通：父会话工具循环对 `subtask` 走普通 `tool_start`/`tool_end`；子进程的 NDJSON（`text`/`reasoning`/`tool_start`/`tool_end`）经 observer（kind=`subtask`）转成 SSE `tool_output`，带 `[subtask N]` 前缀（`subtask.rs:241-247,316-327`；`crates/freehand-server/src/control/turn.rs:1314-1331`）。但 `forward_progress` 只转这 4 类事件，**子进程的 `session` 事件被丢弃**——前端拿不到子会话 id/路径，无法链接或列出子会话。
- Web（`crates/freehand-server/web-src/app.ts`）只有**通用工具卡片**：非 bash 的 `tool_start` 显示 `${name} ${JSON.stringify(args)}`，`tool_output` 追加到同一 `<pre>`，`tool_end` 显示最终结果（`app.ts:1005-1047,2039-2069`）；`web-src` 搜不到 `subtask` 特判。桌面 Electron 壳只是包 `freehand-rs web --background` 并加载页面（`desktop/src/main.ts:1-5,249-252`），能力同 Web。
- TUI：只有 `bash` 有实时工具块；其它工具 `tool_start` 不打印，`tool_output` 只认 bash 组（`self.group`），`subtask` 的进度没有可挂的块，只在 `tool_end` 打 3 行结果（`crates/freehand-tui/src/render.rs:368-405,408-434,435-464`）。所以 TUI 上看不到 `subtask` 的流式进度。
- 因此缺的是**专属 SubAgent 前端**：子会话列表/链接/树、每子任务的运行状态与取消、界面开关（目前仅环境变量）；不是"后端没实现"。SuperAgent 的 M4 面板是独立工单/授权面板，不承担 SubAgent 视图；若要做，属另项（扩展 observer 协议转发 child session id + 改 `web-src` + 登记 `docs/18`），不混进 M1–M4。

### 1.3 本期（v1）做与不做

**做（一期到四期，见 §9）**

- 常驻 `freehand-rs superagent` 守护进程；SQLite 状态；Policy 文件（规则、accept mode、各 Source 准入）。
- 两种 Source：`localfile`（目录里丢 JSON/JSONL 任务，用于测试、离线、自测）与 `github`（轮询通知与被订阅 Thread）。
- 确定性 **Gate**（名单、准入表、强度）+ 规则匹配的 **Eval**（`observe`/`auto`，默认 `observe`）。
- **Ticket 生命周期**：open/ended、stop、resume、retry、指派（Assignment）与报告（Report）。
- **Worker**：每单一个 `freehand-rs -p --json`（或 `--resume`）子进程 + 独立会话目录 + 独立工作目录（worktree）；并发槽位、超时、杀进程树、重启恢复。
- **Outbox**：给发起它的 Thread 回一条确认/结果（GitHub 评论或本地文件）。
- **状态与看门狗**：`superagent status` 退出码 0/1/2/3（3＝配置不满足，与 daemon 是否在跑无关，§6.6）；daemon 内巡检；可选系统计划任务外部巡检。
- **面板**：只有回环、带 token 的 JSON API + 单页只读/少量操作（stop/retry/reevaluate）页面。
- **自检**：`superagent doctor` 检查 `gh` 登录、仓库可达、状态目录可写、门是否启用、路由是否可用。

**不做（本期非目标）**

- 不改 `freehand-agent` / `freehand-session` / `freehand-cli` / `freehand-server` 的既有行为与磁盘格式（不破坏 1,987 个测试与 parity 门禁，见 `README.md:55-84,106-112`）。
- 不做飞书/邮件/Slack 渠道；不做 Webhook 入站监听（只在 M5 评估）。
- 不做多机/多用户调度、不做沙箱、不做容器编排；**不承诺系统级隔离**（沿用 `docs/26-security.md:11-36`）。
- 不做自动合并/自动发布；worker 是否 push/开 PR 由规则文本和它的 `gh` 权限决定（见 §7）。
- 不在 `freehand web` 页面里加 SuperAgent 标签页（M5 可选，需登记 `docs/18` 差异）。
- 不替代人的验收：`ready` 之后要不要合并、怎么合并仍由人决定。

### 1.4 顶层验收（细项见 §9）

1. 关掉所有窗口/终端后，向配置的 GitHub 仓库（或本地队列目录）投一条请求，**人在不打开任何界面**的情况下，一条 Ticket 被创建、一条 Worker 在独立目录独立会话里完成、发起 Thread 收到一条结果回复；`superagent status` 能看到全部状态变化。
2. 名单外的人 @agent：在 `observe` 模式下只留下"would accept"记录，**不创建 Ticket、不启动 Worker**；切 `auto` + 命中规则后才接。
3. 两条工单并发不超过 `maxWorkers`；一条 `stop` 能在 5s 内杀掉对应进程树并记为 `stopped`；强杀 daemon 后重启能识别中断的 Assignment 并以恢复注记重跑，不重做已完成工单。
4. Worker 在 `deny` 门下的危险命令被拒；`extras.json` **缺失**时门不安装（`config::load` 回落默认 `Extras`，`Approval.enabled=false`，`crates/freehand-routing/src/config.rs:41-63,88-94`；包装层 `crates/freehand-extras/src/main.rs:502-518` 不设 `FREEHAND_BASH`）→ `doctor` 报 error、`status` 退出码 3、`run` 在无门状态下拒绝启动 Worker（退出码 3，除非显式 `--allow-no-gate`）；只有 `extras.json` **损坏**（非法 JSON / 读失败，`config.rs:88-100`）才 fail closed（包装层启动即退出码 2，`main.rs:430-436`；门进程每次读失败拒绝，`crates/freehand-extras/src/gate.rs:163-170`，exit 126）；任何状态文件、日志、面板 JSON 里搜不到 token/密钥值。
5. 面板只监听 `127.0.0.1`，错误 `Host`/`Origin`/无 Bearer 一律拒绝；`superagent status` 退出码与原型 006 的四档一致（`3`＝配置不满足、可由配置修复，daemon 起没起都算；`run` 无门拒绝启动也是 3，§6.6）。

---

## 2. 架构映射：Router / Worker 落在哪里

### 2.1 形态选择

| 方案 | 做法 | 评价 |
|---|---|---|
| A. 塞进 `freehand-server`（`freehand web` 进程） | 在 axum 路由表（`server.rs:78-163`）加 `/api/superagent/*`，后台 tokio 任务跑调度 | ❌ 不建议：`freehand-server`/`freehand-cli`/`freehand-agent` 是上游等价核（1,987 测试 + parity 门禁，`README.md:55-84,106-112`），加路由/行为就要登记差异并改验收；`web` 的 token 是"拿到即可执行命令"的权限（`docs/26-security.md:60-86`），把工单控制面挂同一个 token 放大爆炸半径；web 守护有 600s 空闲退出（`crates/freehand-cli/src/web.rs:37`）与桌面壳生命周期绑定（`desktop/src/main.ts:249-260`），不适合"没人时也在" |
| **B. 独立守护进程（推荐）** | 新 crate `freehand-superagent`；`freehand-rs superagent` 子命令（extras 产品化层，等价核之外，`docs/26-security.md:190-202`）；自己绑一个**新的**回环端口 + 自己的 token | ✅ 生命周期与界面解耦；权限面和 `freehand web` 分开；崩溃互不影响；可跑在无桌面机器上；不碰 parity 边界 |
| C. B + 桌面壳/`--serve` 入口可选拉起 | M4 再议：桌面菜单项可选启动 `freehand-rs superagent run`，或 `--serve` 状态页加一段只读摘要 | 可选增强，不影响 B 的边界 |

**为什么 Worker 是子进程而不是线程**：会话状态是目录级、有跨进程 `session.lock`（`crates/freehand-core/src/lock.rs:50-68`）；子进程天然给出独立 `cwd`（worktree）、独立会话目录、独立内存与崩溃域，并直接复用已经稳定的 `-p --json` 契约（首行 `session`，末行 `result`，`headless.rs:636-684`）和 `subtask` 的整套进程管理模板（`subtask.rs:139-315`：`current_dir`、`Stdio::piped`、`kill_on_drop`、`kill_tree`、读 NDJSON、取最后 `result`、`env_remove` 路由变量）。`--resume <sid> -p <msg>` 是普通 CLI 能力（`crates/freehand-cli/src/lib.rs:221-225`），可给同一张 Ticket 续聊（= 原型 delivery / 继续同一 Executor Session）。

### 2.2 组件 ↔ FreeHand-rs 落点映射

| 原型概念/组件（出处） | 本方案落点 | 新/复用 |
|---|---|---|
| Source（001 §Concepts） | `freehand-superagent::sources` 的 `Source` trait + `localfile` / `github` 两个实现；**只做轮询**（v1） | 新 |
| Trigger / Thread / Channel / Subscription | SQLite 表（§3.2）；触发是 Source 产出的一条不可变记录；Channel 用 GitHub issue/PR 评论或本地 outbox 文件 | 新 |
| Eval：Gate（002 §Strength/§Admission） | `policy.rs` 纯函数：名单、准入表三格、强度、accept mode、Mandate 重校验；无 I/O | 新（对照 `freehand-core::gate` 的"纯规则"分层，`crates/freehand-core/src/gate.rs:1-8`） |
| Eval：Assessment（007 §MasterAssessor） | `assess.rs`：一次无工具模型调用（`freehand_agent::send_client::build_client` + `ModelClient::call`，`crates/freehand-agent/src/turn.rs:348-353`、`send_client.rs:775`），输入规则表+候选，输出结构化 JSON | 新；复用 `providers`/`agent::send_client` |
| Policy / Mandate / Policy version（002 §Policy version） | `superagent.json`（Policy + 各 Source 配置）+ `policy_version = sha256(规范化 JSON)`；Mandate 随 Ticket 落库 | 新 |
| Ticket / Assignment / Report / Input（001、003） | `model.rs` 类型 + `engine.rs` 状态机（唯一写者） | 新 |
| Executor（003 §The Executor） | `executor.rs`：`freehand-rs -p <任务> --json` 子进程；独立会话目录（`freehand-session` 的 `$FREEHAND_HOME/sessions/<sid>`，`crates/freehand-session/src/paths.rs:87-100`）+ 独立 Ticket 目录 | 新（进程模板复用 subtask） |
| prepare / Ticket 目录（003 §Preparing a Ticket directory） | `prepare` 命令（`git worktree add` 样例）；`$FREEHAND_SUPERAGENT_STATE_DIR/work/<short>` | 新 |
| Store（007 §Store） | `$FREEHAND_SUPERAGENT_STATE_DIR/superagent.sqlite3`，WAL + `user_version` + `busy_timeout`（同 `crates/freehand-workbench/src/workbench/tools.rs:216-247` 的写法）+ 进程级 `superagent.lock` | 新（写法复用 workbench 先例） |
| Effects / Outbox（007 §Effects） | `effects` / `replies` 表 + 单个 runner 任务：先提交后执行，指数退避 | 新 |
| 管理 API / 面板（006 §Management API） | `panel.rs`：axum（workspace 已有 `axum 0.7`），只绑 `127.0.0.1`，独立随机 token 写 `$FREEHAND_SUPERAGENT_STATE_DIR/web.json`；四重校验照 `crates/freehand-server/src/http/auth.rs:38-72` | 新（校验顺序复用） |
| Watchdog（006 §Hourly check） | 进程内：定时 tick（租约/心跳）；进程外：`freehand-rs superagent status` 四档退出码 + 用户自建的计划任务 | 新 |
| 主 Session 的收/发通知（007 §Notices） | FreeHand 没有"主 Session"；**不新开一个带 bash 的 Router 会话**。路由判定 = 确定性 gate + （M2 起）无工具模型研判；给发起 Thread 发 `outbox` 回复 | 设计取舍（见 §5.3） |

### 2.3 新 crate 的模块边界与依赖方向

```
freehand-extras (freehand-rs)
  └─ CLI: `freehand-rs superagent <run|status|init|tickets|stop|retry|reevaluate|doctor>`
        └─ freehand-superagent
             ├─ model.rs     纯类型（Trigger/Thread/Ticket/Mandate/Assignment/Report/Decision/PolicyVersion）
             ├─ policy.rs    纯规则：gate / 强度 / 准入表 / 重校验 / 规则（无 I/O）
             ├─ store.rs     SQLite 仓库 + 迁移；只有它写 DB，且调用方只有 engine/effects/outbox
             ├─ engine.rs    状态唯一写者：事务内改聚合、落 effect；对外按角色给窄接口（EngineForSources / EngineForPeople / EngineForExecutor）
             ├─ sources/     Source trait + localfile + github（轮询、read position 只在本模块写）
             ├─ assess.rs    规则+候选 → 模型研判（M2；无工具）
             ├─ executor.rs  worker 槽位、spawn、prepare、超时、kill_tree、解析 report
             ├─ effects.rs   持久副作用队列 runner（launch / delivery / reply / assess / notice）
             ├─ panel.rs     回环 HTTP API + 单页 + 鉴权
             └─ cli.rs       子命令实现（打印 status / 四档退出码）
```

- 依赖方向（单向）：`cli → {engine, store, panel, status}`；`sources → engine`（窄接口）；`effects → {executor, sources, assess}`；`engine → store`（只经 `store` 的仓库方法）；`model`/`policy` 不依赖任何内部模块。
- `freehand-superagent` 的 **crate 依赖**：`freehand-core`（锁、`gate` 纯规则、`secrets` 的 DPAPI、`paths`）、`freehand-session`（`paths::home`、会话列表）、`freehand-providers`/`freehand-agent`（仅 M2 的研判客户端 `send_client`）、`freehand-routing`（读路由池状态用于 status/诊断，可选）、`rusqlite`（同 `freehand-workbench/Cargo.toml` 的 `0.43 + bundled`）、`serde/serde_json`、`tokio`、`axum`、`sha2`。**不依赖** `freehand-server`、`freehand-cli`、`freehand-tui`、`freehand-workbench`（避免把 web/CLI 行为拉进库；校验规则以本 crate 自己的小函数重写，注释指向 `auth.rs` 同款顺序）；worker 子进程用 `current_exe()` 找到 `freehand-rs`（允许 `FREEHAND_SUPERAGENT_BIN` 覆盖，同 `subtask.rs:101-137` 的 `resolve_binary` 思路）。
- **唯一写者**（照原型 007 §Dependency rules）：状态（Ticket/Assignment/Decision/Trigger…）只有 `engine` 写；Source 只写 `sources`/`triggers` 自己的行与 read position；`effects`/`replies` 只有 `effects` runner 写；设置只有 `settings` 写；健康条目由各自 owner 写。这样并发只靠 SQLite 事务（`BEGIN IMMEDIATE`）与单进程内的一把写锁，没有"到处加 Mutex"。
- 唯一需要跨进程的共享：DB 文件（WAL 允许多读一写）+ `superagent.lock`（防止启动第二个 daemon：打开 DB 前先 `flock`/`LockFileEx`，同原型 007 §Store；锁实现用 `freehand_core::lock::acquire_path`，`lock.rs:68`）。`web.json` 是面板的 rendezvous（同 `freehand-cli/src/web.rs:43-53` 的 `State` 形状，可加 `superagent` 字段）。

### 2.4 复用与改动清单

| 动作 | 位置 | 说明 |
|---|---|---|
| **新增 crate** | `crates/freehand-superagent/`，根 `Cargo.toml:3` 的 members 追加 | §2.3；`cargo test --workspace` 自动纳入 |
| **改**：子命令入口 | `crates/freehand-extras/src/main.rs`（参数解析 `parse_args` 附近，`main.rs:58-120`） | 加 `superagent` 子命令分派到 `freehand_superagent::cli::run(...)`；`freehand-rs` 其余路径不动。未知参数目前是透传核心 CLI（`main.rs:114-118`），所以必须在透传前拦住字面量 `superagent` 且仅当它是首个参数 |
| **改**：`--serve` 状态页（可选，M4） | `crates/freehand-extras/src/serve.rs` | 只读地多显示一段 SuperAgent 摘要（读 DB 只读连接）；不改鉴权/DNS-rebinding 防护 |
| **改**：`freehand-rs --setup` 向导（可选，M2） | `crates/freehand-extras/src/setup.rs` | 加"配置 SuperAgent"步：写 `superagent.json` 骨架、检查 `gh`；不把 token 写进 extras |
| **复用不改** | `freehand-session::paths`、`freehand-cli` 的 `-p/--json/--resume`、`freehand-agent::subtask` 的进程模板（**复制**而非改 `subtask.rs`）、`freehand-core::gate::danger` 与 `extras::gate` 的门配置、`freehand-routing::config`、`freehand-core::secrets`、`freehand-core::lock` | 避免改动等价核与已验证行为。另：**SubAgent 对等物是既有可选 `subtask`（默认关），与 SuperAgent 互补、不取代；Worker 不等于 SubAgent**，分工见 §1.2.1 |
| **不新建** | 不新建"Router Session"、不加新工具进模型工具表（`freehand-core::tools`）、不改 transcript/会话格式 | — |
| **文档** | `docs/18-implementation-differences.md` 登记新增（产品化层新增条目）、`docs/26-security.md` §10 加 supersagent 小节、`README.md` 命令表、`docs/07` 台账 | 门禁要求 docs/18 有据（`README.md:104-112`） |

### 2.5 进程与目录布局

**两个目录、两个变量，不要混（2026-12-24 修订：初稿让 SuperAgent 自己换一份 `$FREEHAND_HOME`，那会连带丢掉 Worker 的审批门 / 路由池 / 模型凭据，见下）**

| 名字 | 变量 | 默认 | 放什么 | 谁读 |
|---|---|---|---|---|
| **SuperAgent 状态目录** | `FREEHAND_SUPERAGENT_STATE_DIR`（`superagent … --dir <path>` 可覆盖） | `~/.freehand-superagent`（`user_home()` 规则同 `paths.rs:46-83`） | superagent.sqlite3、锁、web.json、superagent.json、work/、reports/、gh/、spool/、log/ | 只有 SuperAgent 自己 |
| **FreeHand 配置目录**＝Worker 子进程的 `FREEHAND_HOME` | `FREEHAND_HOME` | `~/.freehand` | config.json、auth.json、extras.json、extras-state.json、sessions/、models.json、host_id、AGENTS.md、skills/、mcp/、trace/ … | freehand-rs 核心 + 包装层 + Worker 子进程 |

```
$FREEHAND_SUPERAGENT_STATE_DIR/            （默认 ~/.freehand-superagent；FREEHAND_SUPERAGENT_STATE_DIR 或 --dir 覆盖）
├─ superagent.json                  （Policy：rules / acceptMode / eval / executor / sources；无密钥）
├─ superagent.sqlite3 (+ -wal/-shm) （状态；schema 版本 = PRAGMA user_version）
├─ superagent.lock                  （单实例锁）
├─ web.json                         （panel 端口 + token + pid + build；形状类比 freehand web 的 web.json）
├─ work/<ticket-short>/             （每张 Ticket 的工作目录 = git worktree）
├─ reports/<ticket-short>/<assignment-id>.json   （Report 边车文件，Worker 写；见 §6.2）
├─ gh/                              （GitHub CLI 的隔离配置目录 GH_CONFIG_DIR；0600）
├─ log/superagent.log               （轮转日志；不写 prompt/密钥）
└─ spool/                           （localfile Source：inbox/、outbox/、processed/）

$FREEHAND_HOME/                     （= Worker 的 FREEHAND_HOME；默认 ~/.freehand；paths.rs:15-24,32-40）
├─ config.json / auth.json          （既有，不动；Worker 直接读）
├─ extras.json / extras-state.json  （既有：审批门、路由池与计数；Worker 直接读）
├─ sessions/<sid>/                  （既有：每个 Worker 一个会话目录，由 CLI 自己创建）
└─ …                                （models.json、host_id、AGENTS.md、skills/、mcp/、trace/ 等照旧）
```

**freehand-rs 怎么定位 HOME（核实于 `de39972`，附录 B 有同一组出处）**

- **唯一入口是 `freehand_session::paths::home()`**：`FREEHAND_HOME` 非空就用它，否则 `user_home()/.freehand`（`crates/freehand-session/src/paths.rs:15` 变量名、`:21-23` `home()`、`:32-40` `home_from`（空串算未设）、`:46-83` `user_home`：Windows 先 `USERPROFILE`，再 `HOMEDRIVE`+`HOMEPATH`，再 `HOME`；Unix 先 `HOME` …；都没有则 `.`）。
- **没有任何 `--home` / `--config` 之类的 CLI flag**（全仓库 grep 无）。所以 freehand-rs 侧的优先级只有两层：**env > 默认**。
- 三个文件都在同一个 home 下：`config.json`（`paths.rs:100-105`）、`auth.json`（`paths.rs:117-121`）、`extras.json`（`crates/freehand-routing/src/config.rs:78-80`）；还有 `extras-state.json`（`config.rs:83-85`，路由计数/冷却）。
- 包装层 `freehand-rs` 读的是同一个 home：`crates/freehand-extras/src/main.rs:347`（`let home = freehand_session::paths::home()`）→ `config::load(&home)`（`main.rs:430-436`）→ 门安装（`main.rs:502-518`）。
- **会话目录也在 home 下**：`sessions_dir()` = `home/sessions`（`paths.rs:87-92`）；`--resume <id>` 在 `sessions_dir()` 里按 id 找（`headless.rs:157-170`）→ **同一张 Ticket 的续聊必须用同一个 `FREEHAND_HOME`**。
- **trust 也在 home 的 `config.json` 里**：`new_session` 读 `load_settings()`（`headless.rs:967-973`）再 `trust(&settings, cwd)`（`headless.rs:975-979`）；未信任时项目 AGENTS.md/skills 不加载并打 `UNTRUSTED_HEADLESS`（`headless.rs:185-215`）。
- bash 工具的子进程环境里 `FREEHAND_HOME` 属于 `CORE_ENV`（`crates/freehand-agent/src/bash.rs:347-361`），Worker 的 bash 命令也看得到它。
- 既有先例：`freehand web` / `mcp` 起守护时显式 `.env("FREEHAND_HOME", home)`（`crates/freehand-cli/src/web.rs:282`、`crates/freehand-cli/src/mcp.rs:802`）。
- **桌面版还有第二个数据目录（2026-12-24 复审新增）**：Electron 壳的 `serviceHome()`（`desktop/src/main.ts:80-93`）优先 `FREEHAND_HOME`（壳进程环境），打包态 Windows 取 `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`（`APP_NAME="FreeHand-rs"`，`main.ts:28`；旧品牌 `%LOCALAPPDATA%\FreeHand\.freehand-home` 启动时一次性拷入，`main.ts:70-78,87`），其它平台是 `appData/FreeHand-rs/.freehand-home`，开发态是仓库 `.freehand-home`；起 `web --background` 时显式传 `FREEHAND_HOME = serviceHome()`（`desktop/src/main.ts:251-253`），打包版首次启动还会在该 home 写默认 `extras.json`（`approval.enabled=true, mode="deny"`，`main.ts:1001-1003`、`desktop/src/extras-config.ts:1-22`）；`docs/26-security.md:106-108` 同口径。**所以同一台机器可能有两个 FreeHand home**：桌面版的 `auth.json`/`extras.json`/`config.json`/`sessions/` 在 `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`，CLI 的 `~/.freehand` 是另一套（缺桌面版的凭据、门配置与会话）。

**所以初稿那个建议是自相矛盾的**：把 SuperAgent 的 `$FREEHAND_HOME` 换成 `.freehand-superagent`，Worker 继承到的是**空 home**——没有 `extras.json` 时 `Approval.enabled` 默认 `false`（`routing/config.rs:41-63`），门**根本不安装**（`extras/main.rs:502-518` 只在 `gate::enforces()` 为真时装）；路由池为空；没有 `auth.json` 就没有模型凭据；没有 `config.json` 就没有 trust。这正是评审指出的「Worker 没有审批门、路由池为空、模型没凭据或误用个人配置」。

**修订后的默认做法（推荐 A）**：SuperAgent 状态放 `$FREEHAND_SUPERAGENT_STATE_DIR`（不再塞进用户的 `$FREEHAND_HOME`）；**Worker 子进程的 `FREEHAND_HOME` = 用户的 FreeHand 配置目录**——daemon 启动时解析一次并写进 `superagent.json` 的 `executor.freehandHome`，spawn 时显式 `.env("FREEHAND_HOME", …)`（不靠继承）。三份文件、trust、sessions 天然一致，`--resume` 也找得到会话。隔离模式仍允许，但要 `init` 种子 + `doctor` 校验（见下表）。

**优先级表**（怎么算「这个目录是哪一个」）

| 要解析的 | 第 1（最高） | 第 2 | 第 3（默认） |
|---|---|---|---|
| SuperAgent 状态目录 | flag `--dir <path>`（`superagent` 子命令） | env `FREEHAND_SUPERAGENT_STATE_DIR` | `~/.freehand-superagent` |
| Worker 的 FreeHand HOME | `superagent.json` 的 `executor.freehandHome`（显式写死；`superagent init` 写、`superagent run --freehand-home <dir>` 可临时覆盖） | daemon 进程看到的环境变量 `FREEHAND_HOME` | **两个候选，由 `init`/`doctor` 探测后让用户选定并写死**：CLI home `~/.freehand`（`paths.rs:32-40`）或桌面 home `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`（`desktop/src/main.ts:80-93`；非 Windows 为 `appData/FreeHand-rs/.freehand-home`） |
| freehand-rs 自己（Worker 进程内） | env `FREEHAND_HOME`（SuperAgent 显式传入） | ——（无 flag，见上） | `~/.freehand` |

**`init` / `doctor` 同时探测两个 home（2026-12-24 新增）**：`superagent init` 与 `doctor` 都先解析并列出 **CLI home**（`FREEHAND_HOME` env 或 `~/.freehand`）与**桌面 home**（`serviceHome()` 同规则，见上），逐项报出各有没有 `auth.json`/`extras.json`/`config.json`/`sessions/`，让用户**选定**一个，并把绝对路径显式写进 `executor.freehandHome`；`doctor` 选定后继续对比两份（`home.source` 行打印 `selected` 与 `otherHome`），不一致给 warn。**不默认替用户猜 `~/.freehand`**：桌面用户从菜单/默认环境跑（`superagent run` 未经桌面壳注入 `FREEHAND_HOME`）会落到 `~/.freehand`——那是另一个空/另一套 home，缺桌面版的 `auth.json`（模型凭据）、`extras.json`（审批门/路由池，桌面默认那份在 `.freehand-home`）、`config.json`（trust）与 `sessions/`（`--resume` 找不到会话），表现为 `doctor` 报缺 `auth.json`/`extras.json`、Worker 无门、续聊失败；反过来若选桌面 home，CLI 交互与 `freehand-rs login` 写的却是 `~/.freehand`。所以必须由用户选定（§10 第 2 条）。

**三种模式与各自的风险**

| 模式 | 配置 | 好处 | 风险 / 代价 |
|---|---|---|---|
| **A 共享（默认，推荐）** | `executor.freehandHome` ＝ `init` 选定并写死的用户 home（CLI 或桌面，见上；不建议留空靠默认） | 门、路由池、凭据、trust、models.json 全部自动一致；`--resume` 可用；零种子 | Worker 会话出现在用户 `freehand sessions` 列表；Worker 与用户共用路由池日预算/冷却（`extras-state.json`）；用户改 `extras.json` 会立刻影响在跑的 Worker；Worker 能读个人会话（同一 OS 用户本来就能读） |
| **B 隔离 + 种子** | `executor.freehandHome = $FREEHAND_SUPERAGENT_STATE_DIR/home`；`superagent init --isolated` | 自动化身份与个人会话分开，路由预算独立 | 三个文件是**副本**，会漂移（换 key / 改门 / 改路由要 `init --isolated --reseed`）；`auth.json` 的 DPAPI 信封同机同用户可解，复制后要校验；`config.json` 要自己写 trust，否则 AGENTS.md 不加载；`--resume` 只能找到这份 home 的 sessions |
| **C 隔离但空 home（不推荐）** | 指到空目录 | —— | 就是评审指出的那条：门不装、路由池空、无凭据、worktree 未信任。`doctor` 必须把它报成 error |

**`superagent init` / `doctor` 的检查项**（`doctor --json` 逐条输出；`status` 四档退出码见 §6.6）

| 检查 | 条件 | 级别 / 退出码 | 报什么、怎么修 |
|---|---|---|---|
| `home.source` | 打印解析出的 freehandHome / superagentDir 及来源（flag / config / env / default），**并同时列出探测到的 CLI home 与桌面 home**（各自有无 `auth.json`/`extras.json`/`config.json`/`sessions/`） | info；选定与另一份不一致时 **warn**（提示不是同一套凭据/会话） | `init` 让用户选定并把解析结果**显式**写进 `executor.freehandHome`，免得以后 env 变了漂移；桌面用户须选桌面 home 才共享桌面版的登录、门与历史会话 |
| `auth.json` 缺失 | `freehandHome/auth.json` 不存在（`paths.rs:117-121`） | **error** / 3 | 「Worker 没有模型凭据：跑 `freehand-rs login`；或让 `extras.json` 的 routes 用 `api_key_env` 指环境变量」 |
| `auth.json` 读不了 | 读失败 | error / 3 | 同上；`status` 不打印内容 |
| `extras.json` 缺失 | 不存在（`routing/config.rs:78-80`） | **error** / 3 | 「没有 extras.json：审批门**不会安装**（`Approval.enabled` 默认 `false`，`routing/config.rs:41-63`），路由池为空。跑 `freehand-rs --setup`」 |
| `extras.json` 损坏 | JSON 解析失败 | error / 3（致命） | 包装层启动即 exit 2（`extras/main.rs:430-436`），门也拒（`extras/gate.rs:163-170`） |
| `approval.mode` 未知 | 不在 deny/ask/yolo/off | error / 3 | `extras/main.rs:437-443` |
| 门没开 | `approval.enabled=false` 或 mode ∈ {yolo, off} | **warn，面板黄条**；`status` 的 `approval` 显示 `off`/`yolo` | 与 `executor.approval`（默认 `inherit`→应得 `deny`）期望不符时点名 |
| 路由池空 / 全不可用 | `routes` 为空，或 `router::pick` 全冷却/超预算（`routing/router.rs:18-32`） | warn | Worker 会走 `config.json` 的默认端点；看 `extras-state.json` |
| worktree 未信任 | `config.json` 的 `projects[<work 根>]` 不是 `trusted` | warn | 项目 AGENTS.md/skills 不加载（`headless.rs:185-215,975-979`）；`init` 可代写一条 `trusted` |
| 状态目录可写 / sqlite 可开 / 单实例锁空闲 | — | error / 1 或 2 | — |
| `gh auth status`、仓库可达 | — | error（M2 起）/ 3 | `superagent init` 先检 |

- `superagent.json` 是设置，不是 Policy 版本本身；Policy 版本 = 对 `{rules, acceptMode, sources[].policy}` 规范序列化取 sha256。改 source 连接配置（仓库名、轮询间隔）不影响 Policy 版本（原型 002 §Source configuration is separate from Policy）。`executor.freehandHome` 属于执行设置，**不进** Policy 版本。

---

## 3. 数据与状态模型

### 3.1 为什么是 SQLite，放哪里

- **选 SQLite**：原型是一个 SQLite（原型 007 §Store）；本仓库已有 `rusqlite`（`bundled`）先例与成熟的打开方式（`crates/freehand-workbench/src/workbench/tools.rs:210-247`：`busy_timeout=10s`、`PRAGMA journal_mode=WAL`、`synchronous=NORMAL`、`user_version` 做迁移）。需要多表事务（accept 时 Ticket+Mandate+Assignment+Subscription+ack 一次提交，原型 007 §Engine：`decide` 原子创建）和按状态查询，JSON 文件做不到。
- **位置**：`$FREEHAND_SUPERAGENT_STATE_DIR/superagent.sqlite3`（**不是** `workbench.sqlite3`，不与 UI 草稿混库）。与既有存储的关系见 §3.3。
- **并发模型**：单进程；启动先拿 `superagent.lock`（文件锁，`freehand_core::lock::acquire_path`，`crates/freehand-core/src/lock.rs:68-82`；锁种类沿用 `LockKind::Custom` 排在既有三类之后，`lock.rs:150-200` 的固定顺序），再开库。库内 `BEGIN IMMEDIATE` 单写事务；`busy_timeout` 兜底。面板只读走同一进程或只读连接（WAL 下不阻塞写）。
- **迁移**：`PRAGMA user_version` 1,2,…；每版迁移一个事务，迁移失败拒绝启动；日志写明版本。备份约定写入 `docs/26`：升级前停进程、拷 `superagent.sqlite3`。
- **大小控制**：`triggers.raw`、`reports.summary` 截断上限（如原文 256 KiB、摘要 32 KiB）；审计事件表保留 30 天（可配），过期清理在启动时与每日一次。

### 3.2 表（v1 草案）

> 原则照原型 007 §Store 的分组：领域仓库（`triggers/threads/tickets/decisions`）+ 设置/版本 + outbox 回执 + 持久 effect + 类型化 KV + 健康条目。类型列一律 TEXT 存规范化 JSON，读时在 `model.rs` 校验。

| 表 | 主键 | 关键列 | 说明 |
|---|---|---|---|
| `meta` | `key` | `value` | schema 辅助：`policy_version`、`paused`、`processing_paused_at` |
| `sources` | `id` | `kind`, `enabled`, `config`, `state`, `error`, `updated_at` | Source 实例；`state` 存 read position（见 §4.3），只由该 Source 写 |
| `threads` | `key` | `source_id`, `kind`, `repo`, `number`, `title`, `url`, `meta`, `created_at`, `updated_at` | Thread 是 Source 内时间序：`github:<owner/repo>#<n>`、`localfile:<file>` |
| `triggers` | `id` | `source_id`, `thread_keys`, `kind`, `actor`, `actor_kind`（human/bot/ci）, `addressed`（0/1）, `body`, `raw`, `at`, `received_at`, `disposition` | `id` 由 Source 原生 id 派生（`github:issue_comment:<id>` 等）→ **幂等**：同 Trigger 再次送达只入库一次（原型 001 §Trigger："Accepting a Trigger twice creates one Ticket"） |
| `decisions` | `id` | `thread_key`, `trigger_ids`, `kind`（accept/stop/ignore/unavailable）, `strength`, `reason`, `rules`, `policy_version`, `assessor`（rule/bot/none）, `would_accept`（0/1）, `at` | `observe` 下的"会接"记为 `ignore` + `would_accept=1`（原型 002 §Accept mode） |
| `tickets` | `id` | `title`, `state`（open/ended）, `short_name`, `origin_trigger`, `batch`, `mandate`（JSON）, `follows`（JSON）, `session_id`, `workdir`, `created_at`, `ended_at`, `ended_by`, `outcome` | Ticket 定义自己的状态，不跟会话（原型 001 §Ticket） |
| `assignments` | `id` | `ticket_id`, `status`（pending/running/ended）, `pid`, `started_at`, `ended_at`, `end_reason`（report/stopped/timeout/host_restarted/failed_launch） | 一单多次；`Assignment.pending→running→ended` 独立于 Ticket（原型 001） |
| `reports` | `id` | `ticket_id`, `assignment_id`, `status`（progress/waiting/ready/blocked/failed/dropped）, `summary`, `question`, `at`, `source`（sidecar/block/none）, `conflict`（0/1）, `alt_status`（冲突时块里的 status） | 只增不改；Ticket 的 "最新 Report" 决定 stage（原型 003 §Ticket stages）；双来源取舍见 §6.2 |
| `inputs` | `id` | `ticket_id`, `assignment_id`（可空）, `kind`（trigger/resume/policy_changed/note/retry）, `body`, `trigger_id`, `human`, `created_at`, `delivered_at`, `read_at` | 送给 Worker 的每条消息；`human=1` 决定 `waitsForPerson`（原型 007 §Model） |
| `subscriptions` | (`ticket_id`,`thread_key`) | `kind`（own/follow/context）, `created_at`, `dropped_at` | 扇出看它：Thread 上的新 Trigger 送到订阅该 Thread 的活 Ticket（原型 001 §Subscription） |
| `effects` | `id` / UNIQUE(`kind`,`key`) | `payload`, `attempts`, `due_at`, `last_error`, `state`（pending/running/done/dead） | **持久副作用队列**：`launch/delivery/assess/reply/notice`；同 kind+key 合并；提交后才执行（原型 007 §Effects） |
| `replies` | `id` | `ticket_id`, `source_id`, `channel`, `purpose`（ack/answer/result/attention）, `body`, `state`（queued/sent/failed/dropped）, `attempts`, `error`, `created_at`, `sent_at` | Outbox 回执；同 Ticket 同会话保序，失败退避（原型 003 §Channel failure） |
| `policy_versions` | `version` | `snapshot`, `at` | 改 Policy 时存快照，可追溯 Mandate 记录的版本 |
| `events` | `id`（自增） | `at`, `kind`, `ticket_id`, `data` | 面板活动流/审计（`trigger.received`、`eval.started`、`decision.recorded`、`ticket.created/ended`、`assignment.started/ended`、`policy.changed`，原型 007 §Engine 的事件名） |
| `kv` | `key` | `value`, `updated_at` | 少量杂项（`gate.since`、`last_poll` 等） |
| `health` | `name` | `state`, `detail`, `at` | 面板/`status` 的健康条目（`runtime/github/feishu→略/executor/assess/launch/delivery/reply/evals`，原型 006 §Health entries） |

### 3.3 与现有 config / 会话存储的关系

> 下表的 home 内文件全部来自 **Worker 的 `FREEHAND_HOME` ＝ 用户的 FreeHand 配置目录**（默认 `~/.freehand`，§2.5），不是 SuperAgent 状态目录 `$FREEHAND_SUPERAGENT_STATE_DIR`；两者不是同一个目录，别混。

| 既有物 | 来源 | SuperAgent 怎么用 | 是否改它 |
|---|---|---|---|
| `$FREEHAND_HOME/config.json` | `paths.rs:100-105`（会话内 `config.json` 是 `paths.rs:268`） | **不改**。Worker 子进程自己读（信任文件夹、hooks、shell 环境策略照旧，`docs/26-security.md:11-36`）。SuperAgent 只从它读「默认模型/供应商」用于 assessment（或直接读路由池） | 否 |
| `auth.json` | `paths.rs:117-121`；`secrets.rs:23-69` | 模型密钥来源照旧；**SuperAgent 的 DB 不存任何密钥/令牌** | 否 |
| `extras.json` | `routing/config.rs:41-110` | Worker 子进程经 `freehand-rs` 包装层自动用路由池/审批门（`extras/main.rs:447-518`）；SuperAgent 自己只读地看 `approval` 状态做 `doctor/status` 展示。**文件缺失＝门不装、路由池空**（`Approval.enabled` 默认 `false`，`config.rs:41-63`）→ `doctor` 报 error，见 §2.5 表 | 否 |
| `extras-state.json` | `routing/config.rs:83-85` | 路由池的计数与冷却；Worker 与用户共用同一份（模式 A），配额/冷却会相互影响；`status`/`doctor` 只读它 | 否 |
| `sessions/<sid>/` | `paths.rs:268-343` | 每个 Worker 一会话；从 `--json` 首行 `session` 事件拿 `id`/`path`（`headless.rs:636-651`）落到 `tickets.session_id`；**不解析、不重写** transcript/meta；只读 `session.json`/`meta.json` 用于 `status`（用 `freehand_session::store`） | 否 |
| `web.json` | `web.rs:43-53` | SuperAgent 用**自己的** `$FREEHAND_SUPERAGENT_STATE_DIR/web.json`（`url`/`token`/`pid`/`build`/`version`/`started`），字段同形类比；不复用 web 的 token | 否 |
| `workbench.sqlite3` | `tools.rs:216-247` | 无关；只借它的打开方式 | 否 |
| 会话锁 `session.lock` | `core/lock.rs:50-68` | 若同一 Ticket 在旧 Worker 未退出时又要送新 Input，先等/杀旧进程；新 Worker 自带会话锁，不并行写同一会话 | 否 |
| `superagent.json`（新） | `$FREEHAND_SUPERAGENT_STATE_DIR/` | Policy + 执行设置 + Source 配置的**唯一真源**（人可手改/面板可改）；版本化快照进 DB | 新 |

会话与工单的对应：**Ticket 1 : N Assignment : 1 会话目录**（`--resume` 续聊同一会话），除非 retry 要求新会话（默认 retry 同会话，原型 003 §Retry："starts a new one in the same Executor Session, directory, branch and pull request"）。

---

## 4. 触发器与渠道（Source）

### 4.1 Source 接口（v1：拉取式）

照原型的 `SourceKind`/`SourceContext`（原型 007 §Sources：kind 声明配置 schema、能力，实例存配置与状态；插件只能通过 SourceContext 写自己声称的健康条目与自己的 state），但**收敛为同步轮询**：

```rust
pub trait Source: Send {
    fn kind(&self) -> &'static str;                       // "github" | "localfile"
    fn validate(&self, config: &Value) -> Result<(), Vec<Issue>>;
    /// 拉取自 last_cursor 起的新事件；返回 (新 cursor, triggers)。
    fn poll(&mut self, cx: &mut SourceCtx) -> Result<PollOutcome, PollError>;
    /// 回复到某 Thread 的 Channel（ack/answer/result）；返 Sent/Gone/Retry。
    fn send(&mut self, cx: &mut SourceCtx, channel: &Channel, text: &str) -> SendOutcome;
    fn thread_context(&self, thread: &ThreadRow) -> Option<String>; // 给 assessment 的上下文
}
```

- `SourceCtx` 只给：读/写自己的 `sources.state`、写 `triggers`/`threads`（经 engine 的 `receive(trigger)`）、读订阅表、发 `replies`、声明 `health`。Source **不能**改 Ticket/Policy（原型 007 §Dependency rules 的单写者）。
- 每条 Trigger 必须自带可重放的源身份（`id`、`thread_keys`、`actor`、`addressed`、原文），`engine.receive` 返回 `stored | duplicate | filtered`（原型 007 §Engine Sources.receive）。

### 4.2 `github` Source（主力渠道）

- **读**：用 `gh` CLI，按票面能力**隔离凭据**：`GH_CONFIG_DIR=$FREEHAND_SUPERAGENT_STATE_DIR/gh`（`gh auth login --with-token` 或浏览器登录一次），`gh api` 轮询；不把 token 写进 DB/日志。等价于原型用专用 agent 账号 + 独立 `GH_CONFIG_DIR` 的 `gh` 包装（原型 006 §Accounts → Agent GitHub account：`GH_CONFIG_DIR="$HOME/.config/gh-agent" exec gh "$@"`；§Permissions and isolation：隔离靠独立 OS 账户）。
- **轮询对象**（对齐原型 GitHub 的接收范围，原型 001 §Concepts Source 行、002 §Admission 行）：
  1. 机器人账号的通知：`GET /notifications`（只看 `reason` ∈ {mention, assign, author, comment, review_requested, ci_activity}；`since` = cursor）。
  2. 已订阅 Thread（有活 Ticket 订阅）：按 `(repo, issue/PR number)` 轮询评论与事件（`GET /repos/{o}/{r}/issues/{n}/comments?since=…`、`/pulls/{n}/reviews`、PR 状态）。
  3. 可选「全量观察」开关（默认关）：新 Issue/PR/评论/默认分支 CI（对应原型 `observeIssues/observePulls/observeComments/observeCi`，原型 006 §Management API 的 `source:github` 配置）；默认关是因为通知流已覆盖 @ 与订阅对象。
- **谁是 bot**：登录名以 `[bot]` 结尾或类型为 Bot（原型 002 §Bots and automated reviewers）；bot 只在"列出的 bot 名单"里、且 @ 了 agent 或在全量接收范围里才成 inferred 候选。
- **写**：`gh api -X POST repos/.../issues/{n}/comments -f body=…` 发到原 Thread（GitHub 评论）。回复带固定前缀（如 `<!-- freehand-superagent:ticket=<id> -->`）便于去重/检索（原型 005 §Search 的稳定链接思路）。
- **gh 的调用方式**：`Command::new(gh)` + 白名单参数拼装（不经过 shell 字符串；避免注入，评论正文走 stdin `--input -`）；超时 30s；`gh` 路径可配（`github.cli`），并在 `init/doctor` 时检查 `gh --version`、`gh auth status`、`api user --jq .login`（原型 006 §Accounts 同一套检查）。

### 4.3 读取位（read position）与轮询

- 每个 Source 实例 `sources.state` 记：`notifications_since`（ISO 时间）、`threads: {thread_key: {comments_since, last_event_id, pr_state, poll_until}}`。
- 轮询节奏：默认 60s（可配 `pollSeconds`，下限 15）；有活订阅的 Thread 才轮询；Thread 的 Ticket 全部结束后的 `followDays`（默认 14，原型 003 §Follow-ups and context Threads："for two weeks after …"）内继续轮询，之后只靠通知流。
- 失败语义（原型 003 §Source failure）：单个 Thread 读失败记在该 Thread 上，下次重试，不清 cursor；连续 3 次失败记 Source 级 `health=error`（不阻断其它 Thread）；404 当作暂态（私有库丢权限也是 404）；带通知但一直读不到的 Issue/PR 一天后丢弃并在 Source 状态里点名。
- 限流：用 `gh api --paginate` 并处理 403/429 的 `Retry-After`（`x-ratelimit-reset`）→ 暂停到 reset，不记失败。
- 幂等：**先算 Trigger id 再入库**（`INSERT OR IGNORE`），所以重复轮询、cron 重叠、重启都不会重复开单。

### 4.4 `localfile` Source（v1 必备，用于离线验收与手工触发）

- 目录 `$FREEHAND_SUPERAGENT_STATE_DIR/spool/inbox/`：每个 `*.json` 是一条 Trigger：
  `{"actor":"youngwa","addressed":true,"thread":"demo-1","kind":"request","body":"…"}`。
- 处理完移到 `processed/` 并在 `outbox/<thread>.md` 追加回复（或按触发时指定的 `replyTo` 文件）。它同时是**验收用夹具**（不依赖 GitHub/网络就能测完整链路：gate→ticket→worker→reply）。
- 不只用于测试：没有 GitHub 的人也能用 `superagent` 做"本机队列工单"（比如让定时脚本往 inbox 丢任务）。

### 4.5 暂不做：Webhook、其他渠道

- 入站 Webhook 需要额外监听端口 + 验签（`X-Hub-Signature-256`）——超出"只绑 127.0.0.1"的边界，M5 再评估；先轮询已满足"≤60s 接到活"。
- 飞书/邮件等：`Source` trait 已抽象，但 v1 只实现两个；每加一个渠道要写其凭据与发送实现（原型 006 的 `lark-cli` 隔离配置与之同构）。
- 等待条件（原型 002 §Resume and stop：`"no assignee for N hours"` 应是等自己再查的 Source，而非 Eval 等待）：留到 M5 用 `localfile`/定时器 Source 表达。

---

## 5. 准入与授权（Policy / Mandate / Eval）

### 5.1 Policy 文件（`superagent.json` 的 `policy` 段）

```jsonc
{
  "eval": { "acceptMode": "observe", "timeoutSeconds": 900, "model": null },  // null = 用路由池首条可用
  "policy": {
    "rules": [
      { "id": "fix-issue", "title": "修 Issue / 小改动",
        "when": "Issue 请求修 bug、改文案、补测试等边界清楚的小工作",
        "instructions": "先复现；只改最小范围；不改 CI 配置；完成后在 PR 说明里写清验证方式；不自动合并。" }
    ],
    "sources": {
      "github": { "allowed": ["youngwa"], "bots": ["dependabot[bot]"],
                  "admission": { "issues": {"unlistedAddressed":"ignore"},
                                 "pulls": {}, "comments": {}, "ci": {} },
                  "receiveAll": { "issues": false, "pulls": false, "comments": false, "ci": false } },
      "localfile": { "allowed": ["youngwa"], "bots": [] }
    }
  },
  "executor": { "maxWorkers": 2, "timeoutSeconds": 1800, "idleBackgroundMinutes": 30,
                "root": "work", "prepare": "git worktree add …", "blockedCommands": [], "approval": "inherit",
                "freehandHome": null },   // null/缺省 = 用户 FreeHand 配置目录（§2.5）；隔离模式写绝对路径
  "sources": { "github": {"enabled": true, "repository": "owner/repo", "cli": "gh", "pollSeconds": 60} },
  "panel": { "enabled": true, "port": 0 }
}
```

- 字段边界照原型：`policy`（规则、acceptMode、各 Source 的名单/准入表/bot 名单）= Policy 版本的一部分，**改它可能给活 Ticket 发 `policy-changed`**；`sources` 连接配置（仓库、cli、轮询）**不属于** Policy 版本（原型 002 §Policy version 末段）。`executor` 属于执行设置。
- 改 `policy` 的路径：手改文件（文件 watcher 检测 mtime+hash）或面板（带 `revision` 乐观锁，脏写返回 409，同原型 006 管理 API）。改后计算新 `policy_version`，写 `policy_versions`，对受影响的活 Ticket 发 `policy-changed` Input（§5.5）。

### 5.2 Gate（确定性第一层）

> 逐条对照原型 002 §Strength、§Admission、§Accept mode。

输入：Trigger（`actor`、`addressed`、`thread_keys`、接收范围 `scope`）、Thread 上活/结束 Ticket 列表、Policy。
输出：`{admitted: bool, strength: explicit|inferred|none, reason, basis, matched_scope}`。

1. **人在名单里**：`addressed` → **explicit**（任何 mode 都接）；否则（未 @）看准入表该格（默认 `inferred`，可设 `ignore`）。
2. **人不在名单里**：`addressed` → 准入表该格（默认 `ignore`，可设 `explicit`，用于"客服群谁 @ 都行"）；否则准入表该格（默认 `ignore`，可设 `inferred`）。
3. **人不在名单、但在已有 Ticket 的 Thread 上跟进** → 默认 **inferred**（除非准入表该格显式设了 explicit；原型 002 §Strength 第 2 段）——注意这条**绕过准入表默认**，是原型明确的"follow-up"规则。
4. **bot**：在 `bots` 名单且（@ 了 agent 或位于全量接收范围）→ inferred；不在 → none。bot 不能 explicit、不能 stop（原型 002 §Bots）。
5. **CI 结果**：无 sender，只看准入表该行第三格（默认 `ignore`）。
6. `acceptMode=off` 时所有 inferred 变 none；explicit 仍可用（原型 002 §Accept mode）。

**两种结果**：

- `explicit` → 直接成为候选（无需规则），主控可 accept 或（人指令）stop/ignore。
- `inferred` → 进入 **Eval**：必须评估每条启用规则，至少命中一条才能 auto 接（原型 002 §Accept mode and rules）。

### 5.3 Eval：规则匹配 + 模型研判（Assessment）

- **纯规则短路**（不花模型调用）：`inferred` 候选若明显不沾任何启用规则（例如与仓库无关的闲聊），直接记 `ignore`（原型 002 §Routing candidates 的 "shortcut" 思想；记录里用 `assessor:"rule"` 区分）。
- **模型研判**（M2）：一次**无工具**模型调用，输入的四个块：
  1. 启用的规则（`id/title/when/instructions`）——每条给出 `matched: bool + 一句理由`；
  2. 候选 Trigger 摘要 + Thread 最近 N 条（`Source::thread_context`，上限截断，默认 6 页/`admissionContextMaxPages` 同思路，原型 006 机器配置）；
  3. 仓库只读上下文（清单一瞥：`AGENTS.md` 摘要、相关路径文件名，**不含**敏感文件；对应原型 007 §MasterAssessor `readRepositoryPath`）；
  4. 输出契约：严格 JSON `{"decisions":[{"rule":"fix-issue","matched":true,"why":"…"}],"verdict":"accept|ignore","intent":"clear|unclear"}`。
- 调用方式（复用现成件）：`freehand_agent::send_client::build_client(&cfg, "superagent-assess")`（`crates/freehand-agent/src/send_client.rs:775`）+ `ModelClient::call(items, cfg)`（`crates/freehand-agent/src/turn.rs:348-353`）；`cfg` 取 `eval.model/route`（命名路由 → `freehand-routing::router::pick` 取 `provider/api_base/api_key_env/model`，`crates/freehand-routing/src/router.rs:35-70`；或直接复用 `config.json` 的默认）。
- 结果落 Decision：`accept`（至少一条规则 matched 且 `acceptMode=auto`）→ 建 Ticket（带 Mandate：`policy_version`、命中规则 id、强度、`basis`：`addressed/followup/admission/bot`、Sender 身份、来源与接收范围）；`acceptMode=observe` → 记 `ignore` + `would_accept=1`（面板可看"会接什么"）；`unavailable`（超时/模型失败，原型 002 §When Eval does not finish：超时重排两次，第三次记录 unavailable）。
- 超时：`eval.timeoutSeconds` 从候选送达评估器起算；到期重排（最多两次），第三次 `unavailable`；`paused` 期间不计时（原型 007 §Passes 的 pause 规则）。
- **没有"主 Session/工具"**：原型由主 Session（有 orchestrator_route 工具）做路由；FreeHand-rs 没有等价宿主会话，**不为此新开一个带 bash 的会话**。路由 = 确定性 gate + 上述一次性研判调用；`orchestrator` 的"手工 accept/attach/stop"能力在 v1 就等价为面板/CLI 的命令（`superagent ticket accept <trigger>` 等）。

### 5.4 Ticket / Mandate / 生命周期

- **Ticket 创建**（仅 accept）：同一事务写 Ticket + Mandate + Subscription（own Threads）+ 首个 Assignment(pending) + `replies` 的 ack + `effects(launch)`（原型 007 §Engine `decide`）。`short_name` = `slug(title)`+4 位（放 `work/<short>`）。
- **Mandate 不可变**，记 `policy_version`、`strength`、`scope`（哪些 Thread 可再触发）、`rules`（命中规则 id 列表）、`sender`、`source`、`scope_row`（接收范围，供重校验）、`basis`（原型 007 §Model `MandateBasis` 五类：`addressed/followup/admission/bot`）。
- **resume**：结束（`ended`）但**不是人停止**的 Ticket 保留 Subscription；其 own Thread 上来的**人**消息直接恢复 Ticket（不经 Eval），但恢复前要 **revalidate**（原型 002 §Revalidation before resume）：Source 仍监听该 Thread；explicit/followup 直接过；inferred 需要 `acceptMode=auto` 且命中的规则仍启用；admission/bot 依据的需今天仍满足原强度；不满足 → Ticket 保持 ended、消息当"没到过 Ticket"走 Eval（原型 002 §Revalidation）。bot/CI 不唤醒 ended Ticket。
- **stop**：人（面板/CLI `superagent stop <ticket>`）是直接命令→撤 Mandate、杀 Worker、`ended_by=person`，此后不再接收任何消息（原型 002 §Resume and stop）；Thread 里人写的"stop"只是普通 Trigger，由 Eval 判 stop。
- **Follow-up 所有权**（原型 002 §Two paths…follow-ups）：一个**人**的消息只要到达活 Ticket（fanout 或 attach），就归该 Ticket 的 Executor 决定（作为 Input 送 Worker）；期间不走 Eval；Worker 处理完在 `report.summary` 里答复，或拒绝（"超出范围"）→ `handback` 记原因排队给 Eval（原型 007 §Engine `handback`）。v1 简化：**凡活 Ticket 的 own Thread 上的人消息都送 Worker**；Worker 报告里带 `handback: true` 时再交 Eval。
- **Ticket 结束**（v1 只做这些）：`report.status=dropped` → 结束；`ready` 且无 PR → 完成结束；`failed/blocked` 是人要决断的 stage（等消息/`retry`）；`stop` → 结束。PR 生命周期跟随之类（原型 003 §Pull requests）列为 M5。

### 5.5 与审批门（bash gate）的关系

- **这是两套不同的"门"，不要混**：
  - **准入（Policy/Gate）**：谁能开工单、工单能走多远（原型 002）；
  - **审批门（approval gate）**：Worker 的 `bash` 工具在执行危险命令前的拒绝/询问（本仓库现有，`crates/freehand-extras/src/gate.rs`，`crates/freehand-core/src/gate.rs:10-76`）。
- 二者叠加：Worker 子进程仍是 `freehand-rs`，所以它的 `bash` 调用照样经 `FREEHAND_BASH` 钩子进审批门（`extras/main.rs:502-518`）。无人值守时 `ask` 没有控制终端 → 一律拒绝（`gate.rs:59-117`）；`deny` 直接拒；`yolo/--yolo` 放行。**默认让 Worker 继承 `extras.json` 的门（deny）**，不在 SuperAgent 里另设开关绕过；如某类任务确实要放行，由人在 `extras.json` 里把 `mode` 改 `ask` 不行（无人答），要么 `extra_patterns` 之外放宽规则（规则表本身），要么显式给该 Source `executor.approval:"yolo"`（启动 Worker 时加 `--yolo`）——后者在面板上必须以警示标出，并在 `superagent status` 的 `approval` 里显示"yolo"。
- **Policy 规则不授权系统命令**：规则的 `instructions` 只是给 Worker 模型的话（同原型 002："A condition on what the Executor may do with its own result … is part of the agent's instructions, not of the Policy"）；真正的硬门槛仍是审批门 + OS 账户/容器。

---

## 6. Worker（Executor）：并发、隔离与生命周期

### 6.1 进程契约（照 `subtask` 的成熟模板）

**每次启动 = 一个 `-p` 子进程**（不是常驻 Worker）：

| 场景 | 命令 | 说明 |
|---|---|---|
| 首启（新 Ticket） | `freehand-rs -p <task.md 内容> --json`，`cwd = work/<short>` | 新建会话目录（`freehand-cli` 的 headless 路径自动建，`headless.rs:185-215`）；首行 `session` 事件给 `id`/`path`（`headless.rs:636-651`） |
| 后续 Input（人跟进 / retry / 恢复注记） | `freehand-rs --resume <session_id> -p <msg> --json`，`cwd` 同上 | 续同一会话（`lib.rs:221-225` 的 `--resume`）；`--resume` 按 id 全局找会话（`headless.rs:157-170`），不依赖 cwd 猜 |
| 终止 | `kill_tree(pid)`（`crates/freehand-agent/src/bash.rs:252`；Unix 另设 `process_group(0)`，同 `subtask.rs:240-250`） | 超时 / stop / 关机宽限后 |

**环境**（2026-12-24 修订：**显式传入**，不靠继承）：`FREEHAND_HOME = executor.freehandHome`（§2.5 `init` 选定并写死的用户 home（CLI 或桌面），不靠留空；同 `web.rs:282` / `mcp.rs:802` 的 `.env("FREEHAND_HOME", home)` 做法——Worker 的审批门/路由池/凭据/会话目录都由它决定）+ `FREEHAND_SUPERAGENT_STATE_DIR`（状态目录，绝对路径）+ `FREEHAND_SUPERAGENT_REPORT_FILE`（本 Assignment 的 Report 边车文件绝对路径，§6.2）+ `FREEHAND_SUPERAGENT_TICKET / _ASSIGNMENT / _DIR（＝本 Ticket 的工作目录 work/<short>） / _NAME / _BLOCKED_COMMANDS`（对应原型 003 §Execution variables 的 `DSH_SUPERAGENT_*`；均无凭据）；其余继承；**移除** `FREEHAND_EXTRAS_ROUTING` / `FREEHAND_EXTRAS_PRIMARY`（防嵌套二次选择，同 `subtask.rs:229-235`），但**不给** Worker 设 `FREEHAND_SUBTASK_CHILD`——Worker 就是要以 `freehand-rs` 包装层身份走路由池与 failover（`extras/main.rs:447-472`；`README.md:23-35`）。`stdin=null`、`stdout/stderr=piped`、`kill_on_drop`。

**进度与结果**：逐行读 NDJSON（事件类型见 `headless.rs:694-760`：`text/reasoning/tool_start/tool_end/model_call/context_edit/…/result`）。只把下列落库：首行 `session`→`tickets.session_id`；末行 `result`（`status`/`summary`/`usage`，`headless.rs:658-684`）；是否"看到过任何事件"用于卡死判断；完整事件流可选写 `work/<short>/.runner/events.ndjson`（追加，用于面板调试；默认保留 7 天）。**不把 transcript 复制进 DB**。

**谁算成功**：`result.status` 为 `done`/`replied`（同 `subtask::parse_outcome` 的判法，`subtask.rs:157-196`）→ 进入 §6.2 解析 Report；`error`/无 `result`/非零退出 → Report `failed`（带 stderr 末 2 KiB）。

> **Worker ≠ SubAgent（§1.2.1）**：Worker 是 SuperAgent 对 Ticket 的执行会话（控制面发起、持久、可 `--resume`）；SubAgent 是会话内模型级委派。FreeHand 的对等物是可选 `subtask` 工具（默认关、不跨 turn、无独立授权）；即使 Worker 环境开启 `FREEHAND_SUBTASKS=1`，它的 `subtask` 子进程/结果也不进 Ticket/Report，不占 worker slot。

### 6.2 Report 约定（双来源：边车文件 + summary 块；2026-12-24 修订，M1 起就做）

- FreeHand 只在 `result` 事件里给 `summary` 文本（`headless.rs:658-684`，为空时是 `null`）；**不从自由文本猜"在等人"**（原型 001 §Rejected concepts）。只靠 summary 尾块，模型偶尔不照做整单就落到 `failed`，所以**两个来源同时要**。
- **契约（两源同一份 JSON）**：`{"status":"progress|waiting|ready|blocked|failed|dropped","summary":"…","question":null|"…","handback":false}`。

**来源 1（主）：边车文件**

- 路径：`$FREEHAND_SUPERAGENT_STATE_DIR/reports/<ticket-short>/<assignment-id>.json`（`ticket-short` = `work/<short>` 的目录名；`assignment-id` = `assignments.id`）。**一个 Assignment 一个文件**，同一 Ticket 的后续 Assignment 不互相覆盖。
- 传入方式：spawn 前 SuperAgent 建目录、删同名残留，再把**绝对路径**放进环境变量 `FREEHAND_SUPERAGENT_REPORT_FILE`（§6.1）。
- 附件（可选）：同目录 `attachments/`，Worker 自己放截图/日志；SuperAgent 不解析。
- 位置在状态目录里、不在 worktree 里（不进 `git status`，不会被 commit）。

**来源 2（兜底）：`result.summary` 尾块** —— 取 `summary` 里**最后一个** ```` ```superagent-report ```` 代码块中的一行 JSON（原约定不变）。

**Worker 提示词模板**（`executor.rs` 生成任务文本时附在末尾；两件事都要）：

```text
## 汇报（两件事都做，内容相同）
1. 把下面这一行 JSON 覆盖写进文件 "$FREEHAND_SUPERAGENT_REPORT_FILE"（变量带双引号，Windows 路径可能含空格/反斜杠；UTF-8，不加代码围栏、不加注释）：
   {"status":"progress|waiting|ready|blocked|failed|dropped","summary":"…","question":null,"handback":false}
2. 在你的最终回复的最后，再输出一个 ```superagent-report 代码块，里面是同一行 JSON。
status 只能是上面六个之一；question 只在 blocked / waiting 时填；handback=true 表示这条人消息该交回评估、不属于本单。
写文件失败就只输出块：SuperAgent 会以块为准并记一条 health 提示。
```

**解析与取舍**（子进程退出后读；先读边车、再读 summary）

| 边车 | summary 块 | 怎么判 | 记什么 |
|---|---|---|---|
| 合法 | 合法且一致 | 用边车 | `report_source=sidecar`（等价 both） |
| 合法 | 合法但不同 | **以边车为准，仍判 completed** | `report_source=sidecar`、`report_conflict=1`、`reports.alt_status`＝块里的 status、`events` 记 `report.conflict`、`health(report)=warn` |
| 合法 | 缺 / 不合法 | 用边车，**仍判 completed** | `report_source=sidecar`、`health(report)=warn`（`block_missing`） |
| 缺 / 不合法 | 合法 | 用块 | `report_source=block`；边车不合法时 `health(report)=warn`（`sidecar_invalid`） |
| 缺 / 不合法 | 缺 / 不合法 | `failed(report_missing)`，Ticket 进"等人" stage，可 `retry` | 同原约定；`detail` 写明是哪一边坏的 |

- **合法** = JSON 可解析 + `status` 在枚举内 + `question` 只在 `blocked`/`waiting` 时非空 + `summary` 是字符串（落库截断 32 KiB，§3.1）。
- **为什么边车优先**：`summary` 是模型自由文本（可能被转义、塞进 reasoning、或整个为 `null`）；文件是结构化写入。块留作兜底，是因为 Worker 的 bash 可能被审批门拦住或路径不可达。
- **health 与降级**：`health` 增 `report` 条目（`ok`/`warn`/`error`）：边车合法且与块一致=`ok`；冲突或单边缺失=`warn`（**不降级**，照样按 status 走）；两边都缺=`error`＋`failed(report_missing)`。连续 2 次 `warn` 在面板提示"Worker 提示词可能没被遵守"。
- `handback: true` → 这条人消息交回给 Eval（记 `handback` 原因，原型 002 §Handing back）。

### 6.3 Ticket 目录与 prepare

- 根：`$FREEHAND_SUPERAGENT_STATE_DIR/work`（`executor.root` 可改）。目录名 `work/<short_name>`（`short_name` = 标题 slug + 4 位随机；用作分支名 `agent/<short>`）。
- **名字别混**：执行变量 `FREEHAND_SUPERAGENT_DIR`（§6.1）＝**本 Ticket 的工作目录**（对应原型 `DSH_SUPERAGENT_DIR`）；`FREEHAND_SUPERAGENT_STATE_DIR` ＝ SuperAgent 的状态目录（原型没有）。两者不是同一个东西。
- **prepare**：首个 Assignment 前且目录不存在时跑一次，10 分钟上限（原型 003 §Preparing a Ticket directory）：
  - 默认（推荐）生成的命令（与原型 006 §Settings 的样例同构）：
    ```sh
    git -C <repo> fetch --no-tags "https://github.com/$FREEHAND_SUPERAGENT_REPOSITORY.git" "${FREEHAND_SUPERAGENT_PR_HEAD:-HEAD}:refs/superagent/$FREEHAND_SUPERAGENT_TICKET" \
      && git -C <repo> worktree add -b "agent/$FREEHAND_SUPERAGENT_NAME" "$FREEHAND_SUPERAGENT_DIR" "refs/superagent/$FREEHAND_SUPERAGENT_TICKET"
    ```
  - 以 `bash -c` 运行（shell 查找同 bash 工具：`freehand_agent::bash::locate_bash`，`bash.rs:638-658`），环境 = §6.1 + `FREEHAND_SUPERAGENT_GITHUB_REPOSITORY/ACCOUNT/COMMIT_EMAIL/NUMBER/PR_HEAD`；
  - 失败 → Ticket `failed`、留输出；`retry` 或该 Thread 上的人消息重试 prepare（原型 003 同条）；失败信息不带凭证（正则脱敏 `*_TOKEN/*_KEY` 值，复用 `bash.rs:367-390` 的脱敏思路）。
  - **信任**：prepare 是操作者自己写的命令（不是仓库里的内容），照"hooks 由你配置、不从仓库加载"同级别对待（`docs/26-security.md:11-20`）；默认样例只动操作者指定仓库的 `refs/superagent/*` 与一个 worktree。
- **目录内**：Worker 的 `bash` 工具就以该目录为 `cwd`；工作区隔离靠 worktree/branch；**不锁目录**（人也可以进去看）。

### 6.4 并发与槽位

- 槽位 = `maxWorkers`（默认 **2**，上限 8；`executor.maxWorkers`）。占槽时机：launch（含 prepare）→ 子进程退出；**人**的消息/状态查询可以多占 1 个槽（原型 003 §Concurrency："one extra slot for a person's message or a status request"），全满时新 launch 排队（`working/queued`）。
- 因为一个 Worker 就是一次 `-p` 子进程，**不存在"后台作业保槽"**（原型 003 §Background work 的 30 分钟规则在这不需要：进程在就有槽，退出就释放）。长任务要靠 `executor.timeoutSeconds`（默认 1800s，单次上限 4h）而不是保活。
- 每个 slot 在 DB 里是一条 `assignments(status=running, pid, started_at)`；槽计数从 DB 读（耐重启），不靠内存信号量；进程内再用一个 tokio 信号量防并发竞态。
- 调度优先级：人的跟进/重试 > 新 launch；同优先级按 created_at（原型 003：wakes have priority over launches）。
- 资源竞争提醒：多 Worker 同机会抢 CPU/网络/模型配额；路由池日预算（`routing/router.rs:18-32`）会因此耗尽，`--routes`/`superagent status` 能看。

### 6.5 超时、取消、卡死与重启恢复

| 场景 | 行为 | 出处对照 |
|---|---|---|
| 单次运行超时 | `timeoutSeconds` 到 → `kill_tree` → Report `failed`（`end_reason=timeout`）→ Ticket 进"等人"stage，可 `retry` | 原型 003 §Failure and recovery 的 `failed` |
| 人 `stop` | 直接命令：撤 Mandate、`kill_tree`、Assignment `ended(stopped)`、Ticket `ended(by=person)`；不再接收任何 Trigger | 原型 002 §Resume and stop |
| daemon 优雅退出 | 停止拉新活/新 launch；等 `graceSeconds`（默认 10s）后 `kill_tree` 剩余子进程；未完成 Input 保持 pending；DB 正常关闭 | 原型 003 §The Executor（shutdown 路径）|
| daemon 被强杀 | 下次启动：`assignments.status=running` 且 pid 不存活 → 标 `ended(host_restarted)`；建新 Assignment（pending），首个 Input = **恢复注记**（"先核对目录 / git 状态 / 远端 PR 再决定是否重复外部动作"）+ 未确认的原 Input；其它 pending launch、pending effects 继续 | 原型 003 §Restart |
| 卡死（进程活着但无事件） | 进程内 watchdog 每 30s：读 `events.ndjson` 最后写入时间/最后一行时间；超 `stallSeconds`（默认 300）记 `health(executor)=warn` 并在面板标"可能卡住"；超 `2×stallSeconds` 自动 `kill_tree` → Report `failed(no_progress)`（可配 `autoKillStalled=false` 关） | 原型 006 §Hourly check（外部看门狗）+ 007 §Effects 的 `worker` 健康条目 |
| 模型/网络瞬态失败 | 由 `freehand` 自身重试预算处理（`providers/retry.rs`）；Worker 若仍以 `status:error` 结束 → Report `failed`；`retry` 手动，或 `executor.autoRetryTransient`（默认 1 次）在 60s 后以同一 Input 重发 | 原型 003 §Executor blocked or failed 的三次退避（v1 收敛为手动/一次自动，M3 再对齐） |
| 重启后的"已读/未读" | Inputs 以 `delivered_at`（子进程启动）与 `read_at`（首个 `user` 类事件/`result` 到达）两列记录；daemon 崩溃时未 `result` 的 Input 视为未完成并随恢复注记重发 | 原型 003 §Restart 的 §Stored work 语义 |

### 6.6 Watchdog 两层

1. **进程内**（每 2s 一次 pass，同原型 007 §Passes）：跑到期 effect、判 Eval 超时、判运行超时、30s 一次卡死巡检、60s 一次轮询调度、每日清理。
2. **进程外**：`freehand-rs superagent status [--json]` 按原型 006 §Start and stop 的四档退出码（判定顺序固定 **3 → 2 → 1 → 0**：配置层先于运行状态）：
   - `0` 配置满足且 daemon 正常运行；`1` 配置满足，但没跑/不答/运行时报错（重启可能修好）；`2` daemon 在跑但某部件（Source、某 effect 类）报错（重启修不好）；`3` **配置不满足（可由配置修复），无论 daemon 是否已启动**：如 `gh auth` 未登录、Worker home 缺 `auth.json`/`extras.json`、`extras.json` 损坏或 `approval.mode` 未知、门没开（`approval.enabled=false` 或 mode 为 `yolo`/`off` 而期望 `deny`），见 §2.5 检查表。**`superagent run` 因无门拒绝启动（§7.4）也以退出码 3 退出**；此后 `status` 仍报 3，不因 daemon 没跑而退化成 1。配置修好后再 `run`/重启即可（3 不下发 restart）。
   - 用户可自建计划任务（Windows `schtasks /SC HOURLY` 或 cron）跑它并按四档处理：退出码 1 才尝试 `freehand-rs superagent restart`；退出码 3 **不重启**（等配置，发提醒即可）；退出码 2 只报告；0 什么都不做。`superagent stop` 写 `manually_stopped` 标记，`restart --respect-stop` 尊重它（同原型 006 `--respect-stop` 语义）。**本方案不擅自注册计划任务**（这是用户系统改动，见 §10 问题 7）。

---

## 7. 安全边界

### 7.1 本地监听与鉴权（只绑回环）

- `panel.rs` 只 `bind(127.0.0.1, port)`（默认 `port: 0` 随机，写 `$FREEHAND_SUPERAGENT_STATE_DIR/web.json`：`{url, token, pid, build, version, started}`，权限按 `web.rs:526-530` 同款——Unix 0600、Windows 收窄 ACL）。不提供 `0.0.0.0` 选项。
- 校验顺序照 `freehand-server/src/http/auth.rs:38-72`：①`Host` 必须精确是 `127.0.0.1:<port>` 或 `localhost:<port>`（拒 `[::1]`、大小写变体、DNS rebinding）→ ②`Origin`（若有）必须同源 → ③改状态的 POST 必须 `Content-Type: application/json` → ④`Authorization: Bearer <token>` 常量时间比较。缺一从 403 并关闭连接（不读 body）。
- 页面 `GET /?token=…` → 前端把 token 放 `sessionStorage` 并 `history.replaceState` 抹掉 URL；**不放 `localStorage`**（代码审查 L-6 的教训：长期 bearer 不该常驻存储）；日志中把 `token=` 脱敏（`web.rs:526-530` 注释同此）。
- 安全响应头：`Content-Security-Policy: default-src 'self'; frame-ancestors 'none'; base-uri 'none'`、`X-Content-Type-Options: nosniff`、`Cache-Control: no-store`、`Referrer-Policy: no-referrer`；面板 JS 外置为 `/panel.js` 不写内联（或带 nonce）。错误页 `text/plain`（同 `auth.rs:113-121` 的做法）。
- 面板权限 = 控制面（停止/重试/重新评估/改设置），**不**等价 `freehand web` token 的"可以跑任意命令"；即便如此仍按高危凭据对待（不看板时 `superagent stop`）。
- 凭据不出现在任何响应里：`superagent status`/`/api/superagent/*` 只给 `api_key_env` 名字与 `configured: bool`（与 `--serve` 同口径，`docs/26-security.md:201`）。

### 7.2 凭据管理

| 凭据 | 放哪 | 规则 |
|---|---|---|
| 模型 API key / ChatGPT 登录 | 既有 `auth.json`（`paths.rs:117-121`），**在 Worker 的 `FREEHAND_HOME` 下**（＝§2.5 `init` 选定并写死的用户 home（CLI 或桌面），模式 A 自动共享；隔离模式 B 是 `init --isolated` 的副本，要 `--reseed` 才跟上轮换），Windows DPAPI 信封（`secrets.rs:23-69`，`FREEHAND_ENCRYPT_AUTH=1` 时启用；桌面打包版默认开，`docs/26-security.md:46-58`） | SuperAgent 不读明文、不写（`doctor` 只报存在/可读）；`superagent run` 建议启动时 `FREEHAND_ENCRYPT_AUTH=1`（worker 继承）——但共享 Python 运行时的用户要自知（`docs/26` 注）；由用户决定，不强制。**缺 `auth.json` → `doctor` error、`status` 退出码 3** |
| GitHub（agent 账号） | **`gh` CLI 自己的凭据存储**，隔离在 `$FREEHAND_SUPERAGENT_STATE_DIR/gh`（`GH_CONFIG_DIR`），通过 `gh auth login` 一次性授权 | `superagent.json` 只写 `cli` 路径与仓库名；DB 不存 token；日志脱敏；这份 `GH_CONFIG_DIR` 在 **SuperAgent 状态目录** `$FREEHAND_SUPERAGENT_STATE_DIR` 下（不是 Worker 的 home），按 `web.rs:526-530` 同款权限（0600 / 收窄 ACL） |
| 面板 token | `$FREEHAND_SUPERAGENT_STATE_DIR/web.json` 随机 32 字节 hex | 0600/ACL；不写日志；`status` 不回显 token |

- worker 子进程的环境变量里不注入任何 token（`FREEHAND_SUPERAGENT_*` 无凭据，同原型 003 §Execution variables "None contains credentials"）；它靠 `gh` 的配置目录/环境自己去拿。**bash 工具默认剔除 `*KEY*`/`*SECRET*`/`*TOKEN*` 环境变量**（`crates/freehand-agent/src/bash.rs:364,424-450`）并对输出里的密钥值打 `[redacted]`（`bash.rs:367-389`）。
- 轮换：换 token 只需重跑 `GH_CONFIG_DIR=… gh auth login`；面板 token 每次 daemon 启动重生成。

### 7.3 不可信输入与提示注入

- Issue/PR/评论正文都是**不可信输入**（`docs/26-security.md:21-36`）。防线：
  1. **谁能开单**：allowed list + 准入表 + `acceptMode`（默认 `observe`）决定——陌生人写的东西根本不进 Worker。
  2. **Mandate 范围与规则**：规则 `instructions` 进 Worker 任务文本，限定做什么；scope 外的事报告 `blocked` 或 `handback`。
  3. **硬门槛**：审批门（§7.4）+ `gh` 权限最小化 + 不自动合并。
  4. `trigger.body` 在面板上原样转义展示（不渲染 HTML）。
- **不承诺**：被策反的 Worker 能做的 = 一条以你账户运行的 bash 能做的事（`docs/26` §1）。要更强隔离，用专用 OS 账户/容器（原型 006 §Permissions and isolation 同结论）。

### 7.4 无人值守下的审批门策略

- **门从哪来（2026-12-24 修订，与 §2.5 对应）**：门是 `freehand-rs` 包装层按 **Worker 的 `FREEHAND_HOME`** 里的 `extras.json` 装的（`crates/freehand-extras/src/main.rs:347` 取 home → `430-436` 读 extras → `502-518` 装 `FREEHAND_BASH` 钩子）。所以 **Worker 的 `FREEHAND_HOME` 必须是有 `extras.json` 的那份 home**（§2.5 选定并写死的用户 home（CLI 或桌面），模式 A）；`superagent init` 把解析结果写死进 `executor.freehandHome`，`doctor` 校验。
- Worker 仍经 `freehand-rs` 的审批门（`FREEHAND_BASH` 钩子，`extras/main.rs:502-518`；规则 `core/gate.rs:10-76`）：
  - `deny`（默认）：危险命令直接拒；
  - `ask`：无控制终端 → 等价拒绝（`gate.rs:59-117`）；
  - `yolo`/`off` 或 `--yolo`：放行——**只有**操作者显式把某 Source 的 `executor.approval` 设为 `yolo` 才会出现；面板与 `superagent status` 必须显著显示 `approval: yolo`（黄条/健康条目）。
- **`extras.json` 的三种状态（核实于 `de39972`，初稿写错一处）**：
  - **缺失 → 门根本不装**：`config::load` 对不存在的文件返回默认 `Extras`，`Approval.enabled` 默认 `false`（`crates/freehand-routing/src/config.rs:41-63,88-98`），`gate::enforces()` 为假，`main.rs:502` 就不设 `FREEHAND_BASH`。**这是"忘了开就默认放行"的真实路径**，所以 `superagent doctor` 把「`extras.json` 缺失」报成 **error**、`status` 退出码 3，`run` 启动前也拒绝在无门状态下开 Worker 并以退出码 3 退出（除非显式 `--allow-no-gate`；与 §6.6 的 3 同口径）。
  - **损坏（非法 JSON）→ fail closed**：包装层启动 exit 2（`extras/main.rs:430-436`）；即便跑起来，gate 每跑一条命令都重读 extras，读不了就拒（`extras/gate.rs:163-170`，exit 126）。
  - **未知 `approval.mode` → 启动失败**（`extras/main.rs:437-443`）。
- `executor.blockedCommands` 只是写进 Worker 任务文本的「不要运行」清单（原型 003 §Execution variables：命令行按名失败也是 shim 层，不是边界），**硬约束仍靠门的规则表/OS 权限**。
- M2 起可选「提权审批」：规则里写 "需要 push/开 PR 前，先在 Thread 里用 `superagent-report` 的 `question` 问人" 属 prompt 约定，不当硬门槛。

### 7.5 明确不承诺的事

- **不是沙箱**：Worker 以操作者 OS 用户运行，能读 `$FREEHAND_HOME`（含 `auth.json`）、能联网、能执行任意程序（除非被 OS 拦）——与原型一致（原型 006 §Permissions and isolation："Both presets run with `danger-full-access` as the operator's OS user"）。
- **审批门是安全带不是边界**：规则是子串+归一化+解释器链的启发式（`docs/26-security.md:190-202`；代码审查 B-1 的历史），不可能穷尽绕过。
- **不自动合并、不自动发布**：v1 没有合并逻辑（原型 003 §Merging：是否可合并由交付要求/prompt 决定，host 无专门逻辑）。

---

## 8. 界面呈现

### 8.1 命令行（M1 就有，最可靠）

```text
freehand-rs superagent init [--repo owner/name] [--dir <状态目录>] [--isolated] [--reseed]
                                                     # 解析并写死 executor.freehandHome + 写 superagent.json 骨架
                                                     # + 检查 auth.json/extras.json/config.json（§2.5 表）+ 检查 gh 登录
freehand-rs superagent run [--dir <状态目录>] [--freehand-home <目录>] [--once]
                                                     # 常驻（前台）；--once 跑一个 pass 就退（测试/调试）
freehand-rs superagent status [--json]               # 四档退出码 0/1/2/3：3＝配置不满足，daemon 起没起都算（§6.6）
freehand-rs superagent tickets [--state open|ended] [--json]
freehand-rs superagent show <ticket-id> [--json]     # stage、Mandate、匹配规则、最近 Report、Inputs、Assignment
freehand-rs superagent stop <ticket-id>              # 人 stop：撤 Mandate、杀 Worker
freehand-rs superagent retry <ticket-id>             # 对 blocked/failed/等待中的单重开 Assignment
freehand-rs superagent reevaluate <trigger-id>       # 把某 Trigger 重新送 Eval（原型 005 的能力）
freehand-rs superagent stop-daemon / restart [--respect-stop]
freehand-rs superagent doctor [--json]               # §2.5 检查表：home 解析来源、auth.json、extras.json（缺失=无门）、
                                                     # 门模式、路由池、trust、目录可写、gh 登录、仓库可达
```

（子命令形态是产品化层新增，不碰核心 CLI 的 14 个顶层命令 `crates/freehand-cli/src/lib.rs:268-400`；`freehand-rs superagent …` 在 `parse_args` 里最先识别。）

### 8.2 面板（M4）：与原型 005 的三问对齐

- **API**（`/api/superagent/`，JSON；字段命名对齐原型 006 §Management API 的 `state` 骨架）：`GET overview`（需人处理的 Tickets 按 stage 分组、`health`、`load{running,queued,maxWorkers}`、`paused`）、`GET tickets`、`GET tickets/<id>`、`GET triggers`、`GET decisions`、`GET sources`、`GET settings`、`PUT settings/<block>`（带 `revision`，冲突 409）、`POST tickets/<id>/stop`、`POST tickets/<id>/retry`、`POST triggers/<id>/reevaluate`、`POST executor/pause`。
- **页面**：`GET /` 单页（外置 `panel.js` + `panel.css`，无外部资源），三段式回答三问：
  1. **需要你吗**：`person / answer`（有 `question` 的）、`person / review`（`ready`）、`blocked`/`failed` 的 Ticket 列表 + 直接动作（Stop / Retry / 看原文）；
  2. **系统健康吗**：`health` 条目（`runtime`、`github`、`executor`、`assess`、`launch`、`delivery`、`reply`）、`load`、是否 `paused`、审批门模式徽标（`deny`/`yolo`）；
  3. **历史**：`Trigger → Eval/Decision → Ticket → Assignment → Report` 的详情页（可搜 ticket/trigger id）。
- **Ticket stage**：直接落原型 003 的表（`person/delivery`、`person/answer`、`person/review`、`person/blocked|failed`、`working/queued`、`idle`、`working`）到 `tickets` 的派生列（`ticketStage`，在 `model.rs` 实现并有单测）。
- 视觉/交互：Bootstrap 风格的极简自绘，中文为主英文键名；轮询 5s（不搞 SSE，降低复杂度）；按钮都带二次确认（stop/retry）。
- **不**把面板放进 `freehand web` 页面（那是等价核）；不进 `web-src`（16 文件 14,903 行，`crates/freehand-server/web-src`）。若用户要集成，M5 再评估并登记 `docs/18`。
- **不承担 SubAgent 视图**：本面板是 SuperAgent 的工单/授权面板，与会话内 SubAgent 无关。FreeHand 的 `subtask` 前端现状（Web/桌面只有通用工具卡片，TUI 只有最终 3 行，无子会话链接/开关）见 §1.2.1；若要做专属 SubAgent UI，属另一项改动（`web-src` + 事件协议 + `docs/18`），不混进 M4。

### 8.3 桌面 / `--serve`（M4 可选，小改）

- Electron 桌面壳（`desktop/src/main.ts`）加一个菜单项/Dock 项「SuperAgent 面板」：`freehand-rs superagent status --json` 查 URL → 用第二个 `BrowserWindow` 打开 `http://127.0.0.1:<port>/?token=…`；不起守护（可由菜单「启动 SuperAgent」调 `freehand-rs superagent run`，同样 45s 超时 JSON 首行协议，书写同 `web --background`，`desktop/src/main.ts:249-282`）。这几处是自家 Electron 壳，不是上游等价核。
- `freehand-rs --serve`（8787 只读状态页，`extras/serve.rs`）：若 `$FREEHAND_SUPERAGENT_STATE_DIR/web.json` 在，则在页面加一行"SuperAgent: running, 2 open / 1 needs you"，同样只读、无 token 暴露。低优先。

---

## 9. 分阶段落地路线（里程碑、验收、粗估、风险与备选）

> 工作量粗估按 1 名熟悉本仓库的 Rust 开发者的「人日」；Rust 侧新代码 + 单测 + 集成测试（以本地 file source + 假 worker 为主，不依赖真实模型与 GitHub 就能验收大部分）。

### 9.1 里程碑

| 阶段 | 内容 | 验收标准（先失败后通过，可写成测试） | 粗估 | 风险 / 备选 |
|---|---|---|---|---|
| **M0 细节确认** | 5 个 spike：①`freehand-rs -p X --json` 与 `--resume SID -p Y --json` 的事件/退出码；②子进程 `current_dir` 生效为会话 cwd（`lib.rs:969-1015`）；③子进程里 `FREEHAND_BASH` 门确实生效（`extras/main.rs:502-518`）；④新 crate 加 `rusqlite` 后 workspace 构建/测试通过；⑤`freehand-rs` 在透传前拦截 `superagent` 子命令 | 5 条结果记录进 `docs/18` 草案；一条最小集成测试（假模型或真 `--resume` 空会话） | 0.5–1 d | 若 `--resume -p` 不支持再送一回合 → 备选：每次新会话并在任务文本里带上上次 Report 摘要（上下文接续降级） |
| **M1 骨架（本地闭环）** | `freehand-superagent` crate：`model/policy/store/engine/executor/effects/cli/panel(空)`；SQLite 迁移 v1；`superagent.json`；**localfile Source**；gate（名单+准入表+强度+acceptMode）；Ticket/Assignment/Report（§6.2 解析）；Worker 子进程 + prepare + `kill_tree`；`init/run(--once)/status/tickets/show/stop/retry`；**`init`/`doctor` 的 home 与三文件检查（§2.5 表）**；**Report 双来源（§6.2：边车 `reports/<short>/<assignment>.json` + summary 块）**；Worker 子进程 + prepare + `kill_tree`；`FREEHAND_SUPERAGENT_BIN` 指向假 worker（NDJSON 脚本）做集成测试 | ① inbox 丢 JSON → 建 Ticket → 假 Worker 在 `work/<short>` 跑、首行 `session` 落库、`result` 解析出 Report → outbox 写回复；② 同 Trigger 重放只开 1 单；③ `maxWorkers=2` 时第 3 单 `working/queued`；④ `stop` 5s 内杀进程树并 `ended(by=person)`；⑤ 边车与块都在且不同 → 以边车为准、`report_conflict=1`、`health(report)=warn`、仍 completed；⑥ 只有边车（块缺）→ completed；⑦ 两边都缺 → `failed(report_missing)` 且可 retry；⑧ `doctor` 在缺 `extras.json` 的 home 上返 error/退出码 3、`run` 无门拒绝启动并 exit 3、之后 `status` 也报 3 而非 1；⑨ kill -9 daemon 后重启重开中断单（带恢复注记） | 3–5 d | 子进程退出码与 `result.status` 组合多 → 做成表驱动单测；Windows 进程组差异 → 复用 `subtask` 的 `kill_tree`（已有测试） |
| **M2 GitHub 渠道 + Eval** | `gh` Source：通知轮询、订阅 Thread 轮询、发评论；准入表三格与接收范围；规则匹配 + 短路；模型研判（`send_client::build_client` + `ModelClient::call`）；`observe` 默认；`policy-changed` Input；`reevaluate`；去重/限流/失败语义（§4.3） | ① 重放 GitHub 通知夹具：名单内 @ → accept 建单；名单外 @ → 忽略并记 Decision(reason)；名单外跟进已有 Ticket Thread → inferred；② `observe` 下命中规则 → `ignore`+`would_accept`，不建单不启 Worker；切 `auto` 后同一候选 → accept；③ 评论回复带去重标记且只发一条；④ 404/429 夹具：不清 cursor、Source 健康按规则变；⑤ 规则变更 → 给受影响活 Ticket 发 `policy_changed`，无变化不发 | 4–7 d | `gh` 版本/输出差异 → 只依赖 `--json` 字段并做最小版本检查；模型返回非 JSON → 重试 1 次后记 `unavailable`（不猜）；模型成本 → 只在 `inferred`+有规则时调用，且先 `observe` |
| **M3 韧性与看门狗** | 持久 effect 队列（`launch/delivery/assess/reply/notice`，指数退避 2s→60s，回复 5s→300s，连续 3 次进 health）；轮询/评估/运行超时；卡死巡检；`status` 四档退出码 + `restart --respect-stop`；Source/Channel 失败语义；`doctor`；GC/截断 | ① 各类 effect 失败重试次数与时间表用假时钟单测；② `status` 在四种注入状态下返回 0/1/2/3；③ 假 worker 停在中途 → `stall` 告警 → 自动杀；④ 轮询失败不清 cursor，一 Thread 失败不拖累其他；⑤ 日志/DB/status 全量 grep 不到 token/key 值（脱敏测试） | 3–5 d | 时钟可控性 → 注入 `now`（原型 007 §Engine `now` 可注入同做法）；外部看门狗由用户建计划任务（见 §10） |
| **M4 面板与可选入口** | `panel.rs`：API + 单页 + token（`$FREEHAND_SUPERAGENT_STATE_DIR/web.json`）+ 四重校验 + CSP；Electron 菜单入口（可选）；`--serve` 一行摘要（可选） | ① 错 `Host`/`Origin`/`Content-Type`/无 Bearer → 403 且不读 body；② 只绑 `127.0.0.1`（测试断言监听地址）；③ 响应无 token/key；④ 面板 Stop/Retry 与 CLI 等价；⑤ Token 在页面 URL 后立即从地址栏消失、不落 localStorage | 2–4 d | 前端从简（无框架、无外部资源）；若用户不想加 Electron 菜单 → 只交付浏览器 URL |
| **M5 可选（按需）** | 入站 Webhook（验签、仅回环）+ PR 生命周期跟随（关闭/合并结束 Ticket、两周期上下文订阅后只靠通知）+ `attach` / `handback` 细化 + 合并规则（人合并或规则文本授权）+ 飞书/邮件 Source + Web 前端标签页（需 `docs/18` 登记） | 每项单独列验收 | 每项 2–5 d | 每项都可能触发 `docs/18` 差异登记与 parity 相关检查；Web 前端改动最大，最后做 |

**总量粗估**：M0+M1+M2+M3+M4 ≈ **13–22 人日**（不含 M5、不含等 GitHub 账号/网络联调时间、不含 `docs/18`/`docs/26`/README 的门禁与台账更新——约 +1 人日）。
**文档与门禁**（每个里程碑都要做）：`docs/18` 新登记条目；`README.md` 的命令表与测试数（静态 `#[test]` 计数与实跑数是门禁检查项，`README.md:104-112`）；`docs/07` 台账；`docs/26` §10 补 supersagent 小节；`cargo fmt --check` / `clippy -D warnings` / `cargo test --workspace`。

### 9.2 主要风险与备选

| 风险 | 影响 | 缓解 / 备选 |
|---|---|---|
| `--resume <sid> -p` 的 JSON/退出码细节与预期不符 | 跟进消息拿不到 `session`/`result` | M0 先验；备选：每次新会话并在任务文本注入上一 Report 摘要（连续性弱但不改 CLI） |
| Report 约定被模型忽略 | Ticket 误判 `failed` | **M1 起就是双来源**（§6.2）：边车 `reports/<short>/<assignment>.json` 为主、summary 块兜底，两边都缺才 `failed(report_missing)`；冲突/单边缺失只记 `health(report)=warn`、不降级 |
| Worker 的 `FREEHAND_HOME` 指错（空 home / 隔离未种子） | 无审批门、路由池空、无模型凭据、worktree 未信任 | §2.5：`init`/`doctor` 探测 CLI home 与桌面 home 后由用户选定（不默认猜 `~/.freehand`）；`init` 写死 `executor.freehandHome`；`doctor` 把缺 `auth.json`/`extras.json` 报 error/3；`run` 在无门状态下拒绝开 Worker 并 exit 3（须 `--allow-no-gate`） |
| 模型研判结果不稳定 / 成本 | 误接或漏接 | 默认 `observe` 只记录、人看记录再切 `auto`；只在 `inferred` 时调用；限制输入页数；`acceptMode=off` 兜底 |
| 提示注入让 Worker 做坏事 | 数据/账户风险 | 名单+准入表限制来源；审批门 `deny`；`gh` 最小权限；不自动合并；最强防线=专用 OS 账户/容器 |
| Windows 子进程/进程树清理 | 超时杀不干净留孤儿 | 复用 `subtask` 的 `kill_tree` + `process_group(0)` 与已有测试；实测用例进 M1 |
| SQLite 与杀毒/同步盘锁冲突 | `database is locked` | WAL + `busy_timeout=10s` + 单实例锁；文档建议 `$FREEHAND_SUPERAGENT_STATE_DIR`（默认 `~/.freehand-superagent`）不放 OneDrive 同步目录 |
| parity/门禁与 README 计数 | CI 红 | 每里程碑单独提交文档；新增 crate 的测试数按门禁口径更新 `README` |
| `gh` 账号配不上 | 渠道不可用 | `init`/`doctor` 先检：`gh auth status`、`api user`；M1 不依赖 GitHub（localfile 可验收） |
| Electron/Web 集成被要求 | 扩大范围 | M4 只做独立页面和菜单；Web UI 标签页留 M5，先登记差异 |

---

## 10. 需要用户拍板的开放问题

> 每条给了**本文默认建议**；不拍板就按建议走。

1. **部署形态**：接受"独立常驻进程 `freehand-rs superagent run`（新 crate + 回环面板），不塞进 `freehand web` 进程"吗？（默认：接受；它是为了不碰等价核 + 不与 web token 共权限。）
2. **目录布局（已按评审改写，只剩两个小选择）**：①SuperAgent 状态目录用默认 `~/.freehand-superagent`（`FREEHAND_SUPERAGENT_STATE_DIR` 可改）还是你指定的路径（如 `E:\Agent\.freehand-superagent`）？②Worker 的 `FREEHAND_HOME` 用 `init`/`doctor` 探测到的**哪一份**（§2.5：CLI `~/.freehand` 还是桌面 `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`；选定后写死进 `executor.freehandHome`，不默认猜 `~/.freehand`），并默认**共享**这一份（模式 A，推荐：门/路由池/凭据/trust 自动一致），还是走**隔离 + 种子**（模式 B：`init --isolated` 复制三份文件，换 key 要 `reseed`）？（默认：A，home 由你选；两份是两套凭据/会话，理由与三种模式的风险见 §2.5。）
3. **v1 渠道范围**：先只做 GitHub + 本地文件队列，飞书/邮件/Webhook 放 M5？（默认：是。）
4. **用哪个 GitHub 身份**：新建一个专用 agent 账号（给人看 PR/评论用），还是先用你本人的账号 + 隔离的 `gh` 配置目录？（默认建议：专用账号；先用本人账号也能跑，但评论/分支署名会混。）
5. **Worker 的审批门策略**：默认继承 Worker home 里 `extras.json` 的 `deny`（无人值守下 `ask` 等同拒绝；**没有 `extras.json` 时不装门**，`doctor` 报 error/3 且 `run` 以退出码 3 拒绝在无门状态下开 Worker，除非 `--allow-no-gate`；`status` 同样报 3、不因 daemon 没跑变 1，§6.6）；是否允许在 `superagent.json` 里给某 Source 显式 `approval:"yolo"`（面板黄条警示）？（默认：允许但默认关；无门时拒绝运行是否太严，也可提。）
6. **执行默认值**：`maxWorkers` 默认 2、`timeoutSeconds` 1800、`acceptMode` 默认 `observe`、`pollSeconds` 60——接受吗？（默认：接受。）
7. **外部看门狗**：是否要我方在你这台机器上**注册**计划任务（Windows 任务计划每小时跑 `freehand-rs superagent status`）？不注册则只交付命令和文档。（默认：不注册，文档给出一条 `schtasks` 命令由你执行。）
8. **评估模型**：Eval 的模型研判用路由池里哪条路由（默认 `eval.model:null` = 池里优先级最高可用；可指定 `eval.route:"<route name>"`）？是否先 `observe` 一段时间再切 `auto`？（默认：池首条、先 observe。）
9. **面板入口**：只交付 `http://127.0.0.1:<port>` 页面（浏览器打开），还是同时加 Electron 桌面菜单项「SuperAgent 面板」（改 `desktop/src/main.ts`）？Web UI 标签页是否永远不加？（默认：独立页面 + Electron 菜单；Web UI 不加。）
10. **M5 取舍**：PR 关闭/合并自动结束 Ticket、入站 Webhook（验签+回环）、自动合并规则文本、Web 前端标签页——哪些要、哪些不要？（默认：都不要，等 M1–M4 跑起来再定。）

> 另：这是只读方案任务，**没有**改动 `E:\Agent\FreeHand-rs`、没有提交、没有写它与本机之外的任何文件外的系统配置（无计划任务、无 `gh` 登录操作）。

---

## 附录 A · 原型依据索引（本文判断 ↔ 原型文档）

| 本文 | 原型出处 |
|---|---|
| §1.2 流程、概念、Subscription 定义 | `docs/001-domain.md` §Flow、§Concepts、§Glossary |
| 规则/准入表/强度/accept mode/Policy 版本/stop/resume/重校验/Eval 超时 | `docs/002-authorization.md` §Two paths…/§Strength/§Admission/§Accept mode and rules/§Policy version/§Resume and stop/§When Eval does not finish |
| Ticket stage、Executor、prepare、并发槽、执行变量、失败/重试/重启/存储工作、源与渠道失败、暂停 | `docs/003-execution.md` 全文各节（§Ticket stages…§Invalid configuration） |
| 少占注意力原则、先窄后宽 | `docs/000-philosophy.md` §What follows for the agent / §Responsibility |
| 面板三问、选项卡、设置组、原则 | `docs/005-panel.md` 全文 |
| 部署：独立 profile、账号与隔离、启动停止、四档退出码、每小时检查、管理 API、setup 检查 | `docs/006-deployment.md` §What runs、§Permissions and isolation、§Accounts、§Start and stop、§Management API、§Setup checks |
| Engine/单写者、Store（一个 SQLite、目录锁）、Effects 队列表、Source 扩展点、Sessions/Executor、Assessor、依赖规则 | `docs/007-architecture.md` §Engine、§Store、§Effects、§Sources、§DshExecutor、§MasterAssessor、§Dependency rules |
| §1.2.1 SuperAgent / Worker / SubAgent：Worker preset 含 `tool-subagent`（spawn/standard）、Router 无 subagent、子 agent 权限与后台/槽位规则 | `cordis.patch.yml:13-18,96-111,121-124`；`src/app/sessions.ts:56-62,283-312`；`docs/003-execution.md:29-47`；`src/executor/background.ts:17-20,96-104,141-164`；`src/executor/dsh.ts:166-168,403-408,583-590`；`docs/007-architecture.md:355,532` |

## 附录 B · FreeHand-rs 现状出处（路径:行号）

| 事实 | 出处 |
|---|---|
| 11 个 workspace 成员 | `Cargo.toml:3` |
| 只有 bash 工具、模型编辑 transcript（概述） | `README.md:1-5`；`docs/00-overview.md` |
| 会话存储布局 `~/.freehand`、`FREEHAND_HOME` | `crates/freehand-session/src/paths.rs:15-24,87-100` |
| 会话内文件（session.json/config.json/task.md/transcript.json/messages.json/log/state/meta/snapshots） | `crates/freehand-session/src/paths.rs:268-343` |
| 锁：`session.lock`、锁种类与固定顺序 | `crates/freehand-core/src/lock.rs:50-68,150-200` |
| `auth.json`/`config.json`/`auth.lock` 路径 | `paths.rs:100-131` |
| DPAPI 信封（`dpapi:v1:`）与 `seal` 函数 | `crates/freehand-core/src/secrets.rs:23-69`；`docs/26-security.md:46-58` |
| 无沙箱、仓库内容不可信、hooks 只来自 `~/.freehand/config.json` | `docs/26-security.md:11-36` |
| 审批门配置结构（enabled/mode/extra_patterns） | `crates/freehand-routing/src/config.rs:41-63,67-110` |
| 审批门安装/`FREEHAND_BASH`/移除 `FREEHAND_REAL_BASH`/未知 mode 拒绝 | `crates/freehand-extras/src/main.rs:437-445,502-518` |
| 门模式、`enforces`、`resolve_real_bash`、`run`（fail-closed 读 extras） | `crates/freehand-extras/src/gate.rs:26-63,119-125,157-230` |
| 纯规则 RULES、`danger`、`mode_is_known`、`enforces_policy` | `crates/freehand-core/src/gate.rs:10-49,54-76,610-620` |
| `bash` 工具定位 `FREEHAND_BASH`、默认环境剔除与输出脱敏 | `crates/freehand-agent/src/bash.rs:363-390,424-450,638-659` |
| `subtask` 工具：并发/深度/超时、env、spawn、解析 | `crates/freehand-agent/src/subtask.rs:1-34,101-137,139-197,199-315` |
| headless `--json` 的 `session`/`result` 事件 | `crates/freehand-cli/src/headless.rs:636-684,694-760` |
| `--resume/-c/--fork` CLI 选项与全局找会话 | `crates/freehand-cli/src/lib.rs:221-225`；`headless.rs:157-170` |
| 14 个顶层命令、`web` 选项 | `crates/freehand-cli/src/lib.rs:268-400` |
| web 服务：`web.json` 字段、token、环回绑定、空闲 600s | `crates/freehand-cli/src/web.rs:37-53,89,162-190,465-500,526-530` |
| web 路由表（49 条）与 SSE/会话控制 | `crates/freehand-server/src/server.rs:78-163`；`src/sse.rs:49-118` |
| web 四重校验（Host/Origin/Content-Type/Bearer） | `crates/freehand-server/src/http/auth.rs:38-72,113-121` |
| 终端/`!command` 走同一个审批门 | `crates/freehand-server/src/http/routes_terminal.rs:46-70,110-129,156-224`；`routes_workbench.rs:358-374` |
| `--serve` 只读状态页（127.0.0.1、GET/HEAD、Host 校验、32 并发） | `crates/freehand-extras/src/serve.rs:1-8,37-60,115-160` |
| 桌面壳只起 `web --background` 并加载页面；带 `FREEHAND_ENCRYPT_AUTH=1` | `desktop/src/main.ts:1-5,249-260` |
| SQLite 先例：`workbench.sqlite3`、WAL、`user_version`、表 | `crates/freehand-workbench/src/workbench/tools.rs:204-247,250-300`；`crates/freehand-workbench/Cargo.toml` |
| 路由池选择/不可用/降级阈值 | `crates/freehand-routing/src/router.rs:18-70,143-160` |
| 模型客户端构造与调用接口（评估复用点） | `crates/freehand-agent/src/send_client.rs:775-830`；`crates/freehand-agent/src/turn.rs:348-375` |
| 门禁与测试口径（改 README 测试数等） | `README.md:55-84,106-112`；`docs/26-security.md:190-202` |
| `subtask`（SubAgent 对等物）：默认关、schema/说明、新会话 `-p --json`（无 resume/fork）、只回末条 result.summary、并发/深度/超时/进程树、仅开关时入工具表 | `crates/freehand-agent/src/subtask.rs:1-13,77-96,139-153,157-195,199-315,316-327`；`crates/freehand-agent/src/agent.rs:1559-1561`；`crates/freehand-agent/src/send_client.rs:882-885`；`crates/freehand-cli/src/headless.rs:113-114`；`README.md:49-54` |
| `subtask` 前端链路：observer→SSE `tool_output`（`[subtask N]`）、Web 通用工具卡片、TUI 仅最终 3 行且 `tool_output` 只挂 bash 块 | `crates/freehand-server/src/control/turn.rs:1314-1331`；`crates/freehand-server/web-src/app.ts:1005-1047,2039-2069`；`crates/freehand-tui/src/render.rs:368-405,408-434,435-464`；`desktop/src/main.ts:1-5,249-252` |
| 上游 0.1.6 无 `subtask`/`subagent`（仅 Copilot bridge 跳过 `agentId` 事件） | `vendor/freehand-0.1.6/src/freehand/copilot_bridge.py:85` |
| **HOME 定位（2026-12-24 新增）**：`FREEHAND_HOME` 非空即用，否则 `~/.freehand`；空串算未设；`user_home()` 的 Windows/Unix 回退顺序；**全仓库无 `--home`/`--config` flag** | `crates/freehand-session/src/paths.rs:15,21-23,32-40,46-83` |
| `config.json`/`auth.json`/`config.lock`/`auth.lock` 路径（都在同一个 home 下） | `crates/freehand-session/src/paths.rs:100-131,117-121` |
| `extras.json`/`extras-state.json` 路径；`Approval.enabled` 默认 `false`；**文件缺失返回默认 `Extras`（＝不装门）**，损坏才是错误 | `crates/freehand-routing/src/config.rs:41-63,78-85,88-98` |
| 包装层取 home、读 extras（错→exit 2）、未知 mode 拒绝（exit 2）、按 `enforces()` 装/不装 `FREEHAND_BASH` | `crates/freehand-extras/src/main.rs:347,430-436,437-443,502-518` |
| 会话目录 `home/sessions`；`--resume` 在该 home 的 sessions 里按 id 找 | `crates/freehand-session/src/paths.rs:87-92`；`crates/freehand-cli/src/headless.rs:157-170` |
| trust 读 home 的 `config.json`（`projects[...]=="trusted"`），未信任时不加载项目 AGENTS.md/skills | `crates/freehand-cli/src/headless.rs:185-215,967-979` |
| bash 子进程环境的 `CORE_ENV` 含 `FREEHAND_HOME` | `crates/freehand-agent/src/bash.rs:347-361` |
| 既有先例：起守护时显式 `.env("FREEHAND_HOME", home)` | `crates/freehand-cli/src/web.rs:282`；`crates/freehand-cli/src/mcp.rs:802` |
| 审批门 `ask` 走控制终端、无终端即拒（60s 超时＝拒） | `crates/freehand-extras/src/gate.rs:59-117` |

---

## 修订记录

**2026-12-24 · 评审后修订 · 基线 `HEAD de3997249bd6f8aafc7304d0f7499f94822d51f8`（main，15:40 前后实读 `git rev-parse HEAD`），只改本文档**

1. **消解 HOME 矛盾**（§2.5 重写；同步 §0 第 4/5 条、§1.1、§2.2、§3.1、§3.3、§4.2、§4.4、§5.1、§6.1、§6.3、§7.1、§7.2、§7.4、§8.1、§9.1 M1、§9.2、§10 第 2/5 条）。核实：freehand-rs 的 HOME 只由环境变量 `FREEHAND_HOME` 决定、**没有 flag**；`config.json`/`auth.json`/`extras.json` 与会话目录、trust 都在同一个 home 下。据此拆成「SuperAgent 状态目录 `$FREEHAND_SUPERAGENT_STATE_DIR`（默认 `~/.freehand-superagent`）」与「Worker 的 `FREEHAND_HOME` ＝ 用户 FreeHand 配置目录（默认 `~/.freehand`）」两个概念；新增优先级表、A/B/C 三模式与风险、`init`/`doctor` 检查表、`executor.freehandHome` 字段。原文里 `$FREEHAND_HOME/superagent/…` 的所有路径改为 `$FREEHAND_SUPERAGENT_STATE_DIR/…`。
2. **Report 双来源**（§6.2 重写；同步 §3.2 `reports` 表的新列、§6.1 env、§9.1 M1 验收 ⑤–⑧、§9.2 风险行）。边车文件 `$FREEHAND_SUPERAGENT_STATE_DIR/reports/<ticket-short>/<assignment-id>.json`（经 `FREEHAND_SUPERAGENT_REPORT_FILE` 传入）+ `result.summary` 尾块；给出 Worker 提示词模板、取舍表（**边车优先**；冲突/单边缺失仍 completed + `health(report)=warn`；两边都缺才 `failed(report_missing)`）。边车文件从原" M3 备选"提前到 **M1**。
3. **行号基线复核**：对原文 175 处 FreeHand `路径:行号` 逐条核对（脚本抽取 + 逐段比对该行首末行内容）→ **0 处漂移**；另修正 1 处事实错误（§1.1 审批门行、§7.4：`extras.json` **缺失＝不装门**，只有损坏才 fail closed）；新增 52 处 FreeHand 引用（§2.5/§6.2/附录 B；全文 FreeHand 引用 175→227 处）。原型（dsh-superagent-prototype）的 15 处 `路径:行号` 未在本轮重核（其来源是 GitHub tarball `8c32a9d`，不在本机）。
4. 约束遵守：未改 `E:\Agent\FreeHand-rs` 任何文件、未跑构建/测试、未提交。

**2026-12-24 · 复审修订（第二轮）· 同一基线 `HEAD de39972…`，只改本文档（仍未跟踪），未改代码、未提交、未动 docs 索引/台账**

5. **三处口径修正 + 1 处模板引号**：
   - §1.4 第 4 条：拆成「`extras.json` **缺失** → `config::load` 回落默认 `Extras`、`Approval.enabled=false` → 门不安装；`doctor` error / `status` 3 / `run` 无门拒绝启动（exit 3，除非 `--allow-no-gate`）」与「**损坏** → fail closed（包装层 exit 2、门读失败 exit 126）」。
   - §2.5：补桌面版数据目录 `serviceHome()`：`%LOCALAPPDATA%\FreeHand-rs\.freehand-home`（`desktop/src/main.ts:80-93`，`APP_NAME` 见 `main.ts:28`，旧 `FreeHand` 拷贝见 `main.ts:70-78,87`；起 web 时传 `FREEHAND_HOME` 见 `main.ts:251-253`；打包版默认写 `extras.json` 见 `main.ts:1001-1003`、`desktop/src/extras-config.ts:1-22`；`docs/26-security.md:106-108`）；优先级表第 3 列改为「CLI home 或桌面 home，`init`/`doctor` 探测后由用户选定并写死 `executor.freehandHome`」；新增双 home 探测要求段落；同步模式 A 行、`home.source` 检查行、§9.2 风险行、§10 第 2 条。
   - 退出码 3 统一为「配置不满足（可由配置修复），无论 daemon 是否已启动；`run` 因无门拒绝启动也返回 3」：改 §6.6（判定顺序 3→2→1→0、计划任务四档处理）、§7.4、§10 第 5 条、§1.4 第 5 条、§1.3、§1.2 看门狗条目、§9.1 M1 验收 ⑧、CLI 用法注释。
   - §6.2 提示词模板：`$FREEHAND_SUPERAGENT_REPORT_FILE` 写成带引号 `"$FREEHAND_SUPERAGENT_REPORT_FILE"`（Windows 路径可能含空格/反斜杠）。
   - 核对依据：`crates/freehand-routing/src/config.rs:41-63`（`Approval.enabled` 默认 `false`）、`:88-100`（缺失返回默认 `Extras`，损坏才是 `Err`）；`crates/freehand-extras/src/main.rs:430-436`（读失败 exit 2）、`:437-443`（未知 mode exit 2）、`:502-518`（按 `enforces()` 装门）；`crates/freehand-extras/src/gate.rs:163-170`（门进程读失败 exit 126）；`desktop/src/main.ts:28,80-93,251-253,1001-1003`；`desktop/src/extras-config.ts:1-22`；`docs/26-security.md:106-108`。仓库当前无 `superagent` 代码（`freehand-superagent`/`superagent` 子命令/`doctor`/`run` 无门拒绝均为本文设计项，非既有行为）。
