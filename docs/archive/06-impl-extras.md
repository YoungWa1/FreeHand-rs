# workbench / state / snapshots / export / mcp / meter / gitflow / connections / stats → Rust 实现手册

配套规格：[docs/04-modules-extras.md](../docs/04-modules-extras.md)（下称「规格」）。本文**不复述契约**，只回答两件事：
**代码怎么组织**、**怎么证明做对了**。行号一律指原始 Python 源
`E:\Agent\FreeHand\src\freehand\{workbench,workbench_state,snapshots,export,mcp,meter,gitflow,connections,stats}.py`
及其协作者 `server.py / session.py / terminals.py / runtime/{auth,agent}.py`。

凡本文与规格冲突处，以源码为准并在此标注（见 §0.1：0.1.4 workbench 是 **19 GET / 18 POST**）。

---

## 0. 对账口径（先钉死，否则测试分母必漂）

### 0.1 workbench 的 action 计数

| 项 | 事实 | 出处 |
|---|---|---|
| GET 顶层 action | **19** 个（0.1.3/0.1.4） | `workbench.py:296-428`（0.1.1）/ `299-447`（0.1.3，行号以函数名为准）；0.1.3 新增 `limits`、`model-metadata`，逐条见 §1.4 表 A |
| POST 顶层 action | **18** 个（0.1.3/0.1.4） | `workbench.py:444-714`（0.1.1）/ `457-637`（0.1.3）；0.1.3 新增 `limits-install`，逐条见 §1.4 表 B |
| `bootstrap.js` | **不在** `workbench.py`，是 server 的独立 GET 路由 | `server.py` 的 `bootstrap.js` 分支 |
| `POST /api/model-icons`、`POST /api/shutdown` | 也不在 `workbench.py` | `server.py` 的 `model-icons` / `shutdown` 分支 |
| `docs/05-plan.md:144` 的「POST 19（17 个走 workbench 路由，2 个走其他路由）」 | **0.1.1 时代的口径**：19 = 17 + 2（已过期） | 0.1.3 按同一算法是 **18 + 2 = 20**；workbench 自身是 **19 GET / 18 POST** |

> **给实现者的硬要求（按 0.1.4）**：本模块的 POST 分发表登记 **18** 个 action（新增 `limits-install`）、
> GET 分发表登记 **19** 个（新增 `limits`、`model-metadata`）。0.1.4 前端会调用这三个新 action（`web/workbench.js`），
> 写成 17/17 会让它们 404。`POST /api/model-icons`、`POST /api/shutdown` 仍属 server，**不在** workbench 分发表里。
> 测试分母写 19/18，另设一条断言：「`POST /api/model-icons`、`POST /api/shutdown` 不在 workbench 分发表里」。

### 0.2 常量与规模锚点（全部要进 Rust 常量，测试直接引用）

| 常量 | 值 | 出处 |
|---|---|---|
| snapshots 超时 | `TIMEOUT_S = 30` | `snapshots.py:24` |
| 快照排除文件大小 | `MAX_FILE_BYTES = 1 MiB` | `snapshots.py:28` |
| 快照永远排除项 | 10 条（`node_modules/` … `.DS_Store`） | `snapshots.py:29-30` |
| checkout 分批 | `200` 个/批 | `snapshots.py:344` |
| UI state 单值上限 | `LIMIT = 48_000_000` 字节 | `workbench_state.py:13` |
| UI state 总量上限 | `96_000_000` 字节（`SUM(length(CAST(value AS BLOB)))`） | `workbench_state.py:81-83` |
| UI state 键白名单 | 8 个 + `freehand.` 前缀 | `workbench_state.py:12`、`54` |
| workbench 终端上限 | `12` | `workbench.py:542` |
| `run()` stdout 上限 | `1_000_000` 字符 | `workbench.py:87` |
| `run()` stderr 尾巴 | 取 `[-4000:]` | `workbench.py:86` |
| `run()` 默认超时 | 20s；commit/push/fetch/pull/merge/git 写操作 120s | `workbench.py:76`、`655`、`684`、`696` |
| patch 上限 | 400_000 字符 | `workbench.py:394`、`410` |
| 文件列表上限 | 2000 条 | `workbench.py:377` |
| CSV 上限 | 2 MB / 1000 行 / 每行 100 列 | `workbench.py:416`、`424-426` |
| export bash 输出 | `MAX_OUTPUT_LINES = 400`（各留 200） | `export.py:20`、`306-308` |
| export 旧文本截断 | `OLD_TEXT_CUT = 4000` | `export.py:65` |
| MCP 协议版本 | `2025-06-18` | `mcp.py:42` |
| MCP 超时 / 守护空闲 | `120.0s` / `300.0s` | `mcp.py:43-44` |
| MCP 分页上限 | 50 页 | `mcp.py:241` |
| MCP 错误尾巴 | 40 行、末 2000 字符 | `mcp.py:82`、`105` |
| meter 总帧 / 舞台行 | `TOTAL = 215` / `STAGE_ROWS = 4` | `meter.py:25`、`29` |
| meter 火花 | 24 个，`Random(44)` | `meter.py:136-140` |
| PR 缓存 TTL | `60.0s` | `gitflow.py:18` |
| quick_action 决策行 | **13** 行 | `gitflow.py:110-142` |
| gitflow worktree 后缀 | `time_ns % 16**6` 补成 6 位十六进制 | `gitflow.py:202` |

### 0.3 模块落点先做对，否则循环依赖

规格已给「本组全是人类侧」的结论（规格 §0）。落到 crate：

```
crates/
  freehand-runtime/   … meter  ← docs/05-plan.md:58 已把 meter 划进 M3；且 runtime 不能反向依赖 GUI
  freehand-session/   … snapshots、export  ← 二者都被 control/TUI/CLI 共用，不是 GUI 专属
                        （session.export_markdown 与 export.py 共用 _args/user_text/_known_calls，见规格 §5.6）
  freehand-mcp/       … mcp  ← 被 CLI（`freehand mcp …`）与 session.context_block 同时依赖
  freehand-cli/       … stats
  freehand-workbench/ … workbench、workbench_state、gitflow、connections
```

**判断依据（谁 import 谁）**：

| 模块 | 上游调用者 | 证据 |
|---|---|---|
| `snapshots` | `control.py`（server crate）、`ui.py`（TUI）、`agent.tools_gate` | 规格 §4.7 的四处调用点 |
| `export` | CLI `sessions export`、TUI `/export`、`GET /api/sessions/<id>/export` | `cli.py:559-568`、`ui.py:2393-2395`、`server.py:892-905` |
| `mcp` | `cli.py` 的 `mcp` 子命令、`session.context_block`、`note()` | `mcp.py:437-442`、`session.py:896-899` |
| `meter` | `ui.py` 底栏 | 规格 §7.1 |
| workbench 组 | 只有 `server.py`（`hub.workbench`，`server.py:227`） | `server.py:227`、`771-772`、`986-992` |

`freehand-workbench` **不得**依赖 `freehand-server`。它需要 hub 的能力，用端口（trait）反转：

```rust
pub trait HubPort: Send + Sync {
    fn controller(&self, sid: &str) -> Option<Arc<dyn LiveController>>;
    fn controllers(&self) -> Vec<Arc<dyn LiveController>>;
    fn listed_sessions(&self) -> Vec<SessionRecord>;   // workbench.py:325 的 hub.listed_sessions()
    fn row(&self, s: &SessionRecord) -> serde_json::Map<String, Value>;  // hub.row()
    fn projects(&self, cwd: &Path, limit: usize) -> Vec<PathBuf>;        // hub.projects(self.hub.cwd, 10**6)
    fn list_project(&self, path: &str, trust: bool);                     // hub.list_project(target, True)
    fn busy(&self) -> bool;
    fn build(&self) -> String;
    fn cwd(&self) -> PathBuf;
}

pub trait LiveController: Send + Sync {
    fn dir(&self) -> PathBuf;          // c.dir
    fn cwd(&self) -> PathBuf;          // c.cwd
    fn workdir(&self) -> PathBuf;      // c.agent.cfg["workdir"] or c.cwd
    fn idle(&self);                    // c.idle()      workbench.py:290
    fn busy(&self) -> bool;
    fn doing(&self) -> Option<String>;
    fn asked_at(&self) -> Option<f64>;
    fn elsewhere_since(&self) -> Option<f64>;
    fn meta(&self) -> Option<Value>;   // c.agent.meta  workbench.py:342
}
```

`freehand-server` 实现 `HubPort`（`impl_server.md` §1.2 的 `Hub`），`freehand-workbench` 只吃 trait。这样
`workbench.rs` 里那 6 处 `self.hub.*`（`workbench.py:279`、`288`、`325-326`、`342-345`、`603`、`612`、`693`）全部走端口。

---

## 1. 实现蓝图

### 1.1 `freehand-workbench` 的内部切分

```
crates/freehand-workbench/src/
  lib.rs          pub use error::{WorkbenchError, require}; pub struct Workbench { hub, started, terminals, lock }
  error.rs        WorkbenchError + require() + 信封映射                  ← workbench.py:24-32
  params.rs       Params（query / json 两种来源）+ 取参助手               ← 新增（见 §1.3）
  action.rs       GetAction / PostAction / GitOp / TerminalOp 枚举与 parse ← 新增（见 §1.4）
  fs.rs           inside / inventory / read_json / all_records           ← workbench.py:35-73
  process.rs      run / git / git_root / git_status                      ← workbench.py:76-127
  env.rs          endpoint / parse_mcp / scripts / save_scripts / locked  ← workbench.py:130-251
  advanced.rs     ADVANCED 白名单 + validate_advanced                    ← workbench.py:180-237
  get/            mod.rs + 17 个 handler（一个 action 一个函数）           ← workbench.py:295-428
  post/           mod.rs + 17 个 handler                                 ← workbench.py:444-714
  terminal.rs     围绕 PTY 的封装（Terminal 本身在 server crate 或此处）   ← terminals.py:18-108
  state.rs        workbench_state                                        ← workbench_state.py:1-89
  gitflow.rs      gitflow                                                ← gitflow.py:1-228
  connections.rs  connections                                            ← connections.py:1-226
```

`get/` 与 `post/` 拆文件不是为了好看，是为了让「一个 action 一个测试文件/函数」有落点，并且让 §1.4 的表能在
编译期与运行时各校验一次（枚举 + 字符串表）。

### 1.2 错误类型与统一信封

Python 只有一条错误路径：`WorkbenchError(ValueError)` 带 `status`（`workbench.py:24-32`），HTTP 层转成
`{"error": msg, "code": "workbench"}` + status（`server.py:754-755`、`973-974`）。Rust：

```rust
#[derive(Debug, Clone)]
pub struct WorkbenchError { pub message: String, pub status: u16 }   // 默认 400
impl WorkbenchError {
    pub fn new(m: impl Into<String>) -> Self { Self { message: m.into(), status: 400 } }
    pub fn with(m: impl Into<String>, status: u16) -> Self { Self { message: m.into(), status } }
}
pub fn require(cond: bool, m: impl Into<String>) -> Result<(), WorkbenchError>;
pub fn require_status(cond: bool, m: impl Into<String>, status: u16) -> Result<(), WorkbenchError>;
```

三条**必须保留**的边界语义：

1. **只有 workbench 错误用 `code:"workbench"`**。`ApiError` 用 `code:"error"`（`server.py:81-84`），
   意外异常用 `unexpected()` 的固定文案 + `detail`（`server.py:647-652`）。Rust 的 `IntoResponse` 应分三类。
2. **POST 侧裸 `ValueError` 也变 400 `workbench`**（`server.py:989-992`）。本模块内部不要有别的错误类型泄漏到
   HTTP：`serde_json` 解析失败、`int` 解析失败，在 POST 路径上都要显式转成 `WorkbenchError::new(...)`，
   否则 Rust 会给出与上游不同的 500/415。
3. **GET 侧裸异常是 500**（`server.py:752-763` 的兜底分支），见 §4 次生坑 G1：GET 路径上的 `int()` 失败
   （`workbench.py:412` 的 `after`）在 Python 里是 500，不是 400。要么复刻，要么在 changelog 里写明「已统一为 400」。

### 1.3 参数模型：一个 `Params`，两种来源

GET 的 `data` 是 **全部字符串** 的 query dict（`server.py:772` 传 `query`）；POST 的是 JSON dict（`server.py:988`）。
Python 靠鸭子类型混用，Rust 必须显式区分，否则两处静默错：

| 位置 | 真值判断 | 语义 |
|---|---|---|
| `workbench.py:369` | `data.get("pr") != "0"` | query 字符串；缺省 `None != "0"` → **True** |
| `workbench.py:372` | `data.get("root") == "session"` | 字符串相等 |
| `workbench.py:398-399` | `data.get("staged") == "1"` / `"untracked" == "1"` | 只有字面 `"1"` 为真 |
| `workbench.py:412` | `int(data.get("after") or 0)` | 空串/null → 0；非数字 → 异常 |
| `workbench.py:465` 等 | `data.get("confirm") == path.name` | 字符串相等（不是 bool） |
| `workbench.py:514`、`528`、`595`、`634`、`639`、`660`、`673`、`676`、`704` | `data.get("confirm") is True` | **严格 bool**，`1`/`"true"`/`"1"` 都不算 |
| `workbench.py:520` | `data.get("replace") is True` | 严格 bool |
| `workbench.py:451` | `data.get("seq", 0)` | int；`bool` 是 int 的子类，但 `type(seq) is int` 会拒绝 `True`（`workbench_state.py:40`） |

```rust
pub enum Params { Query(BTreeMap<String, String>), Json(serde_json::Map<String, Value>) }
impl Params {
    pub fn str(&self, k: &str) -> Option<&str>;         // 非字符串一律 None（对应 isinstance(x,str)）
    pub fn or_dot(&self, k: &str) -> &str;             // data.get(k) or "."，保留 workbench.py:373 的默认
    pub fn is_one(&self, k: &str) -> bool;             // == "1"
    pub fn not_zero(&self, k: &str) -> bool;           // != "0"，缺省 true
    pub fn int_or(&self, k: &str, default: i64) -> Result<i64, WorkbenchError>;
    pub fn is_true(&self, k: &str) -> bool;            // serde 里必须是 Value::Bool(true)
}
```

`or_dot()` 这类助手不是装饰：`workbench.py:373/397/415/581` 都有 `data.get("path") or "."`，
而 `inside()` 又要求 `raw` 必须是 str（`workbench.py:44`）——非字符串 path 在 Python 里是 400 `"Invalid path."`，
在 Rust 里如果先 `unwrap_or(".")` 就会静默变成「列根目录」。这是安全相关差异，必须写成测试（§3.1 G11）。

### 1.4 action 表怎么组织（枚举 + 表，**不要** if 链）

Python 是一个 133 行的 if 链（`workbench.py:295-428`）+ 一个 270 行的 `_post`（`444-714`）。Rust 用两个枚举 +
解析表，另外把 `git` / `terminal` 的二级操作也做成枚举（它们的「未知操作」文案是契约的一部分）。

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GetAction { Connections, State, Health, Trash, Workspaces, Usage, Tasks, Advanced, Skills,
                     GitSummary, Scripts, Files, Git, GitCommit, GitDiff, Terminals, Csv }
pub const GET_ACTIONS: &[(&str, GetAction)] = &[("connections", …), …, ("csv", …)];   // 17 条，顺序同源码

pub enum PostAction { Connection, ConnectionModels, State, Restore, Cleanup, Purge, EndpointKey, Advanced,
                      Skill, RepairConfig, Scripts, Terminal, OpenFolder, Editor, SaveAs, Promote, Git }
pub const POST_ACTIONS: &[(&str, PostAction)] = &[…];                                 // 17 条

pub enum GitOp { Stage, Unstage, Discard, CommitAll, CommitPush, PushAuto, CreatePr, MergeBack, Commit,
                 RemoteAdd, RemoteRemove, BranchDelete, Fetch, Pull, Push, Switch, Branch, Merge,
                 WorktreeAdd, WorktreeRemove, Stash, StashPop }                          // 22 条
pub enum TerminalOp { Start, Input, Resize, Close }                                    // 4 条
```

三条组织纪律：

- **未知 action → `404 "Not found."`**（`workbench.py:428`、`714`）。不是在路由层 404，而是在分发表里 404，
  因为 body 已经解析完了，错误信封必须是 `code:"workbench"`。
- **未知二级操作**:`GitOp` → `400 "Unknown Git operation."`（`workbench.py:712`）;`TerminalOp` →
  `400 "Unknown terminal operation."`（`564`）。两者都**不是 404**。
- **分发先于 `context()` 还是后于它，是契约**：`connections / state / health / trash / workspaces / usage /
  tasks / advanced / skills` 在 `context()` **之前**（`workbench.py:296-363`），因此无 session 也能用；
  `git-summary / scripts` 走 `place()`（`364-369`），**有 folder 参数时也可无 session**；其余 6 个 GET
  （`files/git/git-commit/git-diff/terminals/csv`，`371-427`）必须先过 `context()`（`370`），
  所以缺 `session` 时文案是「Open or create a conversation first.」409（`263-264`）
  而不是 404。Rust 若把分发表做成扁平的 `match action { … }` 且把 `context()` 提前，这 9 个 action 的可用性会变，
  测试会呈现为「设置页在无会话时打不开」。建议结构：`pre_context_actions()` / `post_context_actions()`
  两组，分发器先查第一组。

#### 表 A：17 个 GET（`workbench.py:295-428`）

| # | action | 行 | 前置 | 额外输入 | 副作用 |
|---|---|---|---|---|---|
| G1 | `connections` | 296-298 | 无 | — | 无（`overview()` 只读，见 §1.13） |
| G2 | `state` | 299-300 | 无 | — | 无 |
| G3 | `health` | 301-306 | 无 | — | 无（读 `workbench_state.size()` 与磁盘） |
| G4 | `trash` | 307-309 | 无 | — | 无 |
| G5 | `workspaces` | 310-321 | 无 | — | 无（`inventory` 遍历磁盘） |
| G6 | `usage` | 322-348 | 无 | — | 无 |
| G7 | `tasks` | 322-348 | 无 | — | 无（与 usage 同一实现） |
| G8 | `advanced` | 349-355 | 无 | — | 无 |
| G9 | `skills` | 356-363 | 无 | — | 无 |
| G10 | `git-summary` | 364-369 | `place()` | `pr` | 可能跑 `gh pr view`（有网络） |
| G11 | `scripts` | 364-369 | `place()` | — | 无 |
| G12 | `files` | 371-387 | `context()` | `root`、`path` | 无 |
| G13 | `git` | 388-389 | `context()` | — | 无 |
| G14 | `git-commit` | 390-394 | `context()` | `commit` | 无 |
| G15 | `git-diff` | 395-410 | `context()` | `path`、`staged`、`untracked` | 无 |
| G16 | `terminals` | 411-413 | `context()` | `after`、`id` | 无（读 PTY 滚动缓冲） |
| G17 | `csv` | 414-427 | `context()` | `path` | 无 |

#### 表 B：17 个 POST（0.1.1）→ **18 个**（0.1.3，新增 `limits-install`；`workbench.py:457-637`，行号以函数名为准）

| # | action | 行 | 锁 | 前置 | 关键输入 | 副作用 |
|---|---|---|---|---|---|---|
| P1 | `connection` | 445-449 | **免锁** | 无 | `operation/id/name/config/key/remove_key/default/confirm` | 写 `config.json` + `auth.json` |
| P2 | `connection-models` | 445-449 | **免锁** | 无 | `id` | 网络（模型发现）+ 502 |
| P3 | `state` | 450-451 | **免锁** | 无 | `changes/client/seq` | 写 sqlite |
| P4 | `restore` | 452-460 | 加锁 | 无 | `id` | `trash/<id>` → `sessions/<id>` |
| P5 | `cleanup` | 461-473 | 加锁 | 无 | `id/confirm` | `rmtree(workspaces/<id>)` |
| P6 | `purge` | 474-481 | 加锁 | 无 | `id/confirm` | `rmtree(trash/<id>)` |
| P7 | `endpoint-key` | 482-488 | **免锁** | 无 | `name/key` | 写 `auth.json` |
| P8 | `advanced` | 489-503 | **免锁** | 无 | `values` | 写 `config.json`（在 `_settings_lock` 内） |
| P9 | `skill` | 504-526 | 加锁 | 无 | `name/text/replace/remove/confirm` | 写 `<home>/skills/<name>/SKILL.md` |
| P10 | `repair-config` | 527-533 | 加锁 | 无 | `confirm` | 改名 `config.json` → `config.recovery-<ns>.json`，写 `{}` |
| P11 | `scripts` | 534-537 | 加锁 | `place()` | `items/project` | 写 `config.json: project_scripts` |
| P12 | `terminal` | 539-565 | 加锁 | `context()` | `action/id/command/name/text/rows/cols` | 起/写/改尺寸/关 PTY |
| P13 | `open-folder` | 566-568 | 加锁 | `context()` | — | 起 `open`/`xdg-open` |
| P14 | `editor` | 569-578 | 加锁 | `context()` | `editor/path/line` | 起编辑器进程 |
| P15 | `save-as` | 579-614 | 加锁 | `context()` | `path/destination` | 复制目录/文件 |
| P16 | `promote` | 579-614 | 加锁 | `context()` | 同上 + `move/confirm` | 复制，或 move 整个 cwd |
| P17 | `git` | 615-713 | 加锁 | `context()` | `action/paths/branch/...` | 22 个子操作（§1.4.1） |

#### 1.4.1 `git` 的 22 个子操作（`workbench.py:615-713`）

| op | 行 | 命令 | 确认要求 |
|---|---|---|---|
| `stage` | 625-626 | `git add -- <paths>` | 无（paths 非空） |
| `unstage` | 627-632 | 有 HEAD:`rev-parse --verify HEAD` + `restore --staged --`；无 HEAD:`rm --cached --` | 无 |
| `discard` | 633-635 | `restore --worktree --` | `confirm is True` |
| `commit-all` | 640-641 | `gitflow.commit_all` | 无 |
| `commit-push` | 640-643 | `commit_all` + `push` | `confirm is True` |
| `push-auto` | 642-643 | `push` | `confirm is True` |
| `create-pr` | 644-648 | 可选 `commit_all` → `create_pr` | `confirm is True` |
| `merge-back` | 649-650 | `merge_back` | `confirm is True` |
| `commit` | 652-655 | `git commit -m <msg[:10000]>`（120s） | 无 |
| `remote-add` | 661-668 | `git remote add <name> <url>` | `confirm is True` |
| `remote-remove` | 669-670 | `git remote remove <name>` | `confirm is True` |
| `branch-delete` | 671-674 | `check-ref-format --branch` + `branch --delete --` | `confirm is True` 且 ref 不以 `-` 开头 |
| `fetch` | 675-677 | `git fetch` | `confirm is True` |
| `pull` | 676-677 | `git pull --ff-only` | 同上 |
| `push` | 678-684 | `git push` 或 `push --set-upstream <remote> <branch>` | 同上 |
| `switch` | 685-696 | `git switch <ref>` | 无 |
| `branch` | 685-696 | `git switch -c <ref>` | 无 |
| `merge` | 685-696 | `git merge --no-edit <ref>` | 无 |
| `worktree-add` | 688-694 | `git worktree add -b <ref> <home>/worktrees/<slug[:60]>-<ns>` | 无 |
| `worktree-remove` | 697-708 | `git worktree remove -- <path>` | `confirm is True` |
| `stash` | 709-710 | `git stash push -u` | 无 |
| `stash-pop` | 709-710 | `git stash pop` | 无 |

所有 git 子操作都**先** `idle_folder(cwd)`（`616`），再 `git_root(cwd)`；`paths` 统一
`inside(root, p, exists=false).relative_to(root)` 归一（`619-621`）。Rust 用 `Path::strip_prefix` 代替
`relative_to`，但**必须**先过同一个 `inside()`（`workbench.py:672-678`），否则 `paths` 可以是绝对路径逃逸。

### 1.5 锁与状态

```rust
pub struct Workbench {
    hub: Arc<dyn HubPort>,
    started: std::time::SystemTime,                  // workbench.py:258
    terminals: Mutex<HashMap<String, Arc<Terminal>>>,
    lock: Mutex<()>,                                 // 对应 threading.RLock（workbench.py:260）
}
```

| 要点 | Python | Rust 决定 |
|---|---|---|
| 免锁白名单 | `state / endpoint-key / advanced / connection / connection-models`（`439-440`） | 抄成 `PostAction::is_unguarded()`，**不要**顺手把 `state` 也锁上（每 150ms 一次，见 `state.js` 去抖） |
| 其余串行 | `with self.lock:`（`441-442`） | `parking_lot::Mutex<()>`；整个 `freehand-workbench` **同步实现**，axum 侧 `spawn_blocking` 包住，避免 async 持锁跨 `await` |
| 终端表 | `dict[str, Terminal]`（`259`） | `Mutex<HashMap<..>>`；`terminals_running()`（`716-717`）被 `server.py:238`、`786` 使用 |
| 生命周期 | `close()` 关全部终端（`719-721`）；`server.py:1136-1143` 挂到 `httpd.server_close` | `Drop` + 显式 `close()`，并接进 server 的 shutdown 钩子 |

**不要**把 `Workbench` 做成 `Arc<Workbench>` 后到处 clone 出「多实例」：`started`、`terminals` 和锁都必须是
单例，否则 G3 的 `terminals` 计数和 P12 的 12 个上限会各自成立。

### 1.6 共享的进程 / 路径 / 配置助手（必须先写，19 GET / 18 POST action 全依赖）

```rust
// fs.rs
pub fn read_json(path: &Path) -> serde_json::Map<String, Value>;        // 任何错误 → 空 map（35-40）
pub fn inside(root: &Path, raw: &str, exists: bool) -> Result<PathBuf, WorkbenchError>;  // 43-49
pub struct Inventory { pub size: u64, pub count: u64, pub cut: bool }
pub fn inventory(root: &Path) -> Inventory;                            // 52-67，200_000 提前返回
pub fn all_records(trash: bool) -> Vec<SessionRecord>;                 // 70-73

// process.rs
pub fn run(cwd: &Path, argv: &[String], timeout: Duration) -> Result<String, WorkbenchError>;  // 76-87
pub fn git(cwd: &Path, args: &[&str], timeout: Duration) -> Result<String, WorkbenchError>;    // 93-94
pub fn git_root(cwd: &Path) -> Result<PathBuf, WorkbenchError>;                                // 97-98
pub fn git_status(cwd: &Path) -> Result<GitStatus, WorkbenchError>;                            // 101-127

// env.rs
pub fn endpoint(value: Option<&Value>) -> Result<String, WorkbenchError>;                       // 130-141
pub fn parse_mcp(command: &str, pairs: &str) -> Result<(Vec<String>, BTreeMap<String,String>), WorkbenchError>; // 144-150
pub fn scripts(project: Option<&str>) -> Vec<Value>;                                            // 153-158
pub fn save_scripts(project: &str, items: Option<&Value>) -> Result<Vec<Value>, WorkbenchError>; // 161-177
pub fn locked(session_dir: &Path) -> bool;                                                      // 240-251
```

`run()` 的四个必须逐字复刻的行为（`workbench.py:76-87`）：

| 行为 | 实现 |
|---|---|
| `env` = 去掉所有 `GIT_*`，再加 `GIT_LITERAL_PATHSPECS=1`、`GIT_TERMINAL_PROMPT=0` | Rust `Command::env_clear()` **不行**（会丢 PATH/HOME）；必须取 `std::env::vars()`、过滤掉键名以 `GIT_` 开头的项，再 `envs(…)` 叠加两个 `GIT_*` |
| `stdin = DEVNULL` | `Stdio::null()`；否则 `git fetch` 可能等输入 |
| 超时 409 | 用 wait_timeout / 自己起的 `child.kill()`；文案固定 `"The operation timed out. Check the terminal before trying it again."` |
| 起不来 409 | `f"Could not start {args[0]}. Is it installed?"` —— **argv[0]** 是原始字符串（可能是 `/usr/bin/open`），不是 basename |
| 非 0 → `(stderr or stdout or "The operation failed.")[-4000:]` | 注意「stderr 为空才退 use stdout」，不是拼接；截尾 4000 |
| 成功 → `stdout[:1_000_000]` | 按 **字符** 截断（Python 字符串），Rust 要先 `String::from_utf8_lossy` 再 `chars().take(1_000_000)`，按字节截会切坏中文 |

`git_status` 的解析（`workbench.py:101-127`）是唯一需要手写状态机的地方：

```text
fields = stdout.split('\0')
row = fields.next(); if row empty -> continue
if row[0] in "RC" or row[1] in "RC": old = fields.next()      // git -z 里新路径在前、原路径在后
path = row[3..]
```

Rust 注意：`row` 按字节切（`row.as_bytes()` 取前两位），但 `path` 必须按 UTF-8 还原；`git_status` 的
`worktrees` 解析是 `for block in "worktree list --porcelain".split("\n\n")`，每行 `partition(" ")`（`114-117`），
即 `head` 行没有空格时 value 为空 —— 用 `split_once(' ')` 且缺省空串。

`endpoint()`（`130-141`）用 `url` crate 时有个坑：Python 的 `urlsplit` 对 `https://exa mple.com` 抛
`ValueError`（被转成 `"Invalid endpoint URL."`），而 `Url::parse` 也会失败；但 Python 的 `parsed.hostname`
是**小写化后**的，`hostname in ("127.0.0.1","localhost","::1")` 对 `LOCALHOST` 也成立。Rust 要 `to_lowercase()`。
另外 `urlsplit` 不看端口，`http://localhost:8080/v1` 合法；`Url::parse` 同样允许。别用 `Url::host_str()` 判
loopback（它对 `::1` 返回 `::1`，对 `[::1]` 也是 `::1`，行为一致，但 `127.0.0.2` 会被拒——上游也拒）。

### 1.7 `workbench_state`：sqlite 的 `ui` + `revisions`

```rust
pub struct UiState { db: PathBuf }                    // ~/.freehand/workbench.sqlite3
pub const KEYS: &[&str] = &["folded","next","theme","sidebar","drawer","codeWrap","wide","noside"];
pub const LIMIT: usize = 48_000_000;
pub const TOTAL: usize = 96_000_000;

pub fn read() -> BTreeMap<String, String>;
pub fn size() -> u64;                                  // 文件字节数，不存在 0（87-89）
pub fn patch(changes: &Value, client: &str, seq: i64) -> Result<(), Value>;   // 错误即 ValueError
```

实现要点，逐条对齐 `patch()`（`workbench_state.py:37-84`）：

| 步骤 | 行为 | 行 |
|---|---|---|
| 1 | `changes` 必须是对象且 `len <= 100` → 否则 `"Invalid UI state patch."` | 38-39 |
| 2 | `client` 是 str 且 `<=80`；`seq` 必须是 **int**（不是 bool）且 `>=0` → `"Invalid draft revision."` | 40-41 |
| 3 | 开 `BEGIN IMMEDIATE`（rusqlite:`Connection::transaction_with_behavior(Immediate)`） | 43 |
| 4 | 每个 key:str、`<=200`、`freehand.` 前缀或白名单 8 键 → `"Unknown UI state key."` | 54-55 |
| 5 | 值是对象：读旧值 `json.loads`（坏/非 dict → `{}`），逐子键 `newer(key+"\x1f"+name)`；`None` → 删子键，否则赋值；整体 `json.dumps(ensure_ascii=false)` | 56-72 |
| 6 | 值是标量：`newer(key)` 为假则**整条跳过** | 73-74 |
| 7 | `value is None` → `DELETE` | 75-76 |
| 8 | `str` 且 UTF-8 字节 `<= LIMIT` → `INSERT OR REPLACE`；否则 `"UI state is too large or invalid."` | 77-80 |
| 9 | 总字节 `SUM(length(CAST(value AS BLOB))) > 96MB` → `"Saved drafts exceed 96 MB. Remove some attachments before saving more."`（**整个事务回滚**） | 81-83 |
| 10 | 返回 `{"ok": true}` | 84 |

`newer()`（`45-52`）的三条语义，缺一条多标签页就会互相覆盖：

1. `client == ""` → **恒 true，且不写 revisions 行**（CLI/桌面无版本）。
2. 否则查 `(key, client)` 的旧 seq，`old >= seq` → false（**同 seq 重发被丢弃**，天然幂等）。
3. `true` 时写回 `(key, client, seq)`，`INSERT OR REPLACE`。

Rust 侧用 `rusqlite`（`bundled` feature，避免 Windows 依赖系统 sqlite）。`size()` 在每次 `connect()` 后
`chmod 0600`（`22`），Rust 要 `fs::set_permissions(0o600)`，Windows 上 `readonly(false)` 即可，**不要**跳过。

### 1.8 `snapshots`：私有 git-dir + alternates + 作者归属

```rust
pub struct Snapshots {
    git_dir: PathBuf,          // store_for(workdir) 或旧 <session>/snapshots.git
    index: PathBuf,            // <session>/snapshots.json
    workdir: PathBuf,
    disabled: Option<String>,
    lock: ReentrantMutex<()>,  // threading.RLock
    held: AtomicU32,           // _held
}
pub struct Checkpoint { commit: String, label: String, time: f64, owner: String,
                        end: Option<String>, end_time: Option<f64> }   // 186-190
pub struct Change { pub status: String, pub path: String }
pub struct FileDiff { path, status, binary, added: u64, deleted: u64 }
pub struct DiffReport { commit, to, files: Vec<FileDiff>, patch: String, cut: bool }
pub enum SnapshotError { GitMissing, Timeout(String), Git(String), AmbiguousAuthorship, ChangedAfterTurn(String),
                         NoTurnEnd(String) }
```

**git 调用基线**（每次都必须带全，`snapshots.py:32-33`、`94`）:

```
git -c core.fsmonitor=false -c core.quotePath=false \
    --git-dir=<git_dir> --work-tree=<workdir> \
    -c user.name=freehand -c user.email=freehand@localhost -c commit.gpgsign=false <args>
```

- `core.fsmonitor=false`：项目 `.git/config` 里的 fsmonitor 会执行它命名的命令（`31`）；
- `core.quotePath=false`：中文路径原样（`32`）；
- `--git-dir/--work-tree`：**不在 workdir 里建 `.git`**，项目仓库完全不被写（`52-55`、`89-103`）；
- env 去掉所有 `GIT_*`（`90`）。

| 方法 | 行 | 序列 / 语义 |
|---|---|---|
| `store_for(workdir)` | 40-48 | `~/.freehand/snapshots/<basename or "root">-<sha256(realpath)[:16]>` |
| `__init__` | 52-62 | 旧会话有 `<session>/snapshots.git/HEAD` 就用它；`workdir == HOME` 或 `/` → `disabled` |
| `_locked` | 64-87 | RLock + `flock(git_dir/freehand.lock, LOCK_EX)`；`_held` 计数实现同进程可重入；无 flock 退化为仅线程锁 |
| `_git` | 89-103 | 超时 30s；`FileNotFoundError` → `"git is not installed"`；超时 → `"snapshot took longer than 30s (too many files?)"`；非 0 → `(stderr or stdout)[:500]` |
| `_commit` | 114-126 | 首次:`init -q` → 写 `info/exclude`(ALWAYS_LEFT_OUT) → 写 `info/workdir` → `_borrow_objects()`；每次:`_leave_out_large` → `add -A` → `commit -q --allow-empty --no-verify -m <message>` → `rev-parse HEAD` |
| `_borrow_objects` | 128-140 | 在 workdir 里 `rev-parse --git-common-dir` → `<common>/objects` 若存在且不是自己 → 写 `objects/info/alternates`（**只读借用**，绝不写项目仓库） |
| `_leave_out_large` | 142-154 | `ls-files --others --exclude-standard -z` → `stat > 1MiB` → 追加 `/<literal(path)>` 到 `info/exclude`，**永久**排除 |
| `checkpoint` | 177-190 | 失败 → `disabled = "undo is off for this session: {exc}"` 并返回 None；成功 → 追加 entries 并落盘 |
| `checkpoint_async` | 156-175 | 新线程跑 checkpoint，`finally { then(commit); done.set() }`；返回的 Event 就是 `tools_gate` |
| `finish` | 192-199 | 按 commit 找到 entry，回填 `end`/`end_time` |
| `safe_changes` | 201-236 | 见 §1.8.1 |
| `changes_since` | 238-244 | 先 `_commit("now")`，再 `diff --name-status --no-renames -z <commit> <now>` |
| `diff` | 246-265 | `--name-status` + `--numstat` + `--no-renames --no-color --no-ext-diff --unified=3`；`max_chars=0` 时不生成 patch |
| `undo` | 272-285 | 取最后一条 → `safe_changes([last])` → `_restore` → `_save(entries[:-1])` |
| `restore_to` / `preview_restore_to` / `restore_paths` / `restore` | 287-319 | 见规格 §4.6 |
| `_restore` | 321-346 | `A` → 删文件/`rmtree` + 向上裁剪空父目录；其它 → `rmtree` 目录 + 收集 `checkout`，200/批 |
| `_literal` | 349-352 | 转义 `*?[]\!#`，尾空格 → `"\ "` |

#### 1.8.1 `safe_changes` 是「作者归属」，不是时间比较

顺序固定（`201-236`）：

1. 任何 entry 缺 `end` → **返回 None**（不是抛错）：`202-203`。调用方决定报什么文案
   （`undo(require_end=true)` → `"This checkpoint has no recorded turn end…"`；`preview_restore_to` /
   `restore_to` → `"These checkpoints have no recorded turn end. Use Git to restore reviewed files."`）。
2. 扫 `<sessions>/*/snapshots.json`，用其 `<session>/config.json.workdir` 比对同一文件夹（`206-215`）。
3. 别的 session 的 entry 若 `commit` 不在本次集合、且时间窗与本次 `[first.time, last.end_time)` 重叠 →
   `AmbiguousAuthorship`（`217-223`）。
4. `owned` = 各 entry `commit..end` 改过的文件（`224-227`）。
5. `now = _commit("before safe restore")`，`changed` = `last.end..now` 改过的文件（`228-230`）。
6. `owned ∩ changed` 非空 → `"These files changed after this session's turn: <前 10 个, 逗号分隔>. Nothing was restored.
   Review the current diff first."`（`231-234`）。
7. 返回 `first.commit..now` 中 `path ∈ owned` 的 `(status, path)`（`235-236`）。

Rust 用 `BTreeSet<String>` 求交并**排序后取前 10**（Python `sorted(conflict)[:10]`）。

#### 1.8.2 跨平台

| 项 | POSIX | Windows |
|---|---|---|
| 进程内锁 | `threading.RLock` | `parking_lot::ReentrantMutex` |
| 跨进程锁 | `flock` | 上游**没有**（`snapshots.py:81` 的 `except (ImportError, OSError)` 退化为仅线程锁）。若要加 `LockFileEx`，属**语义增强**，必须在 docs 与 CHANGELOG 标注（对齐 `docs/05-plan.md:161` 对 `fcntl` 的口径） |
| `ls-files --others` 输出编码 | UTF-8 | 同上，`core.quotePath=false` 已关掉转义 |
| `checkout` 换行 | 保留 | 项目若设 `core.autocrlf=true`，`checkout` 会写 CRLF；上游同样受影响，**不要**自作聪明加 `--config core.autocrlf=false`（会与项目语义不一致） |

### 1.9 `export`：journal → timeline → HTML

```rust
pub fn journal(d: &Path) -> impl Iterator<Item = Value>;        // 坏行跳过（23-32）
pub fn timeline(d: &Path) -> Vec<TimelineEntry>;                // 必须 Vec：rewind 要截断（90-101）
pub enum TimelineEntry {
    User { text: String, queued: bool, images: usize, ts: f64 },
    Shared { text: String },
    Assistant { text: String, partial: bool, ts: f64 },
    Reasoning { text: String, ts: f64 },
    Tool { kind: String, args: Value, result: Option<Value>, stopped: bool },   // bash / apply_patch / view_image
    Finish { summary: String, partial: bool, ts: f64 },
    Edit { you: bool, before: Value, after: Value, tokens_before: Value, tokens_after_est: Value,
           images_before: Value, images_after: Value, viewed: Option<Value> },
    Compaction { failed: bool, tokens_before: Value, estimated_tokens_after: Value, error: Value, archive: Value },
    Interrupt { ts: f64 },
    Changes { files: Vec<String>, commit: Value, to: Value },
    Refusal { details: Value },
    TurnEnd { status: Value, summary: String, ts: f64 },
    Step { model: Value, input_tokens: Value, cached_tokens: Value, output_tokens: Value },
}
```

折叠规则逐条（`_timeline` + `timeline`）：

| 规则 | 行 | 实现要点 |
|---|---|---|
| `rewind` 不产条目，把 `out` 截到第 n 个**非 queued** user 之前 | 95-100 | `starts` 每次重算（对已折叠的 out）；`n >= len(starts)` → 清空尾部（`starts[n] if n < len(starts) else len(out)`） |
| 悬空 tool_call 在下一条 `user/interrupt/assistant/rewind` 前补发，`stopped = kind=="interrupt"` | 109-112 | 需要一个 `pending: Option<Entry>` 状态机；`tool_call` 遇到已有 pending 先 flush（`126-127`） |
| `user` 带 `context_only` → `shared` | 115-116 | |
| `user_text()` 只剥首条 `<context>…</context>` | 57-62 | 找不到 `</context>` → 空串 |
| `assistant` 长度恰为 4000 且 `known["text:"+text]` 存在 → 用完整版；否则 `partial` | 120-124 | |
| `tool_call.tool == "finish"` → 单独 `finish` 条目 | 129-132 | `partial = args._partial` |
| `tool_result` 只与**同名** pending 配对 | 135-139 | 不匹配的 result 被丢弃 |
| `model_call` → `step` | 160-161 | |
| 未知 kind → 丢弃 | — | 用 `#[serde(other)]` 或先转 `Value` 再 match |

`_args` 的三级回退（`35-54`）必须照抄，否则 0.1 之前的历史导出会崩：

1. `json.loads(raw)`，非 dict → `{}`；
2. `known.get(raw)`（`_known_calls` 用 `json.dumps(args)[:3000]` 做键，`86`）；
3. 正则 `\{"(\w+)": "` 取第一个字符串值，从尾部回退 0..8 个字符避开半截转义，结果加 `"_partial": true`；
4. 全失败 → `{"_truncated": raw}`。

`_known_calls` 用 `OLD_TEXT_CUT=4000` 与 `3000` 两个截断长度，键分别是 `"text:"+…` 与原始 JSON 前缀，
**不能**把两个映射合并。

HTML 生成（`271-369`）：

- `CSS`（`193-235`）整段作为 `const CSS: &str` 原样保留，包括 `prefers-color-scheme` 两套变量。
- 结构：`<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" …><title>{title} · Freehand</title><style>…</style></head><body><main>{head}{entries}<footer>…</footer></main></body></html>\n`。
- `head` 的 meta 行：`{model} · {reasoning_effort} · {cwd} · started {created[:16] 把 T 换成空格}`，全部 `html.escape`。
- stats 七项**顺序固定**：Model calls / Tool calls / Input tokens（千分位）/ Cached（`{pct:.0f}%` 或 `–`）/ Output tokens（千分位）/ Cost（`cost_known=false` → `unknown`；`auth=="chatgpt"` → 标签 `"Cost at API prices"` 且值前缀 `≈`）/ Context edits。
- 条目渲染规则见规格 §5.5；Rust 里 `_tool()`（`254-257`）与 `_diff()`（`260-268`）直接照抄字符串模板，
  注意 `−` 是 U+2212（`323`），不是 `-`。
- `bash_output()`（`166-175`）：读 `result.output` 指向的文件，剥掉开头的 `$ <command>\n`；若前缀不匹配，
  退化为 `text.split("\n",1)[-1]`（即**丢第一行**）。这条退化分支很重要：老日志里没有 `$ ` 前缀。

**Markdown 渲染是唯一允许「不等价」的地方**：Python 用 `markdown-it-py`（commonmark + table + strikethrough，
`html=False`），Rust 用 `pulldown-cmark` 会得到不同的 `<p>`/`<br>`/`<table>` 细节。决策：

- 保留 `CSS` 逐字一致；
- 用 `pulldown-cmark` 开 `ENABLE_TABLES | ENABLE_STRIKETHROUGH`，并**禁用** raw HTML 透传（对应 `html:false`）；
- 验收口径从「字节一致」降为「结构一致」：用 HTML 解析器逐条断言节点类型/文本内容/class（§3.5）。

文件名与 Content-Disposition 不在本模块（`server.py:892-905`、`cli.py:559-568`），见 `impl-server.md` / `impl-cli.md`。

### 1.10 `mcp`：纯阻塞 JSON-RPC 客户端 + 双传输

```rust
pub const PROTOCOL: &str = "2025-06-18";
pub const TIMEOUT_S: f64 = 120.0;
pub const DAEMON_IDLE_S: f64 = 300.0;

pub struct ServerSpec { command: Option<String>, args: Vec<String>, env: BTreeMap<String,String>,
                        cwd: Option<PathBuf>, url: Option<String>, headers: BTreeMap<String,String>,
                        persistent: bool }
pub trait Transport { fn send(&mut self, m: &Value) -> Result<(), McpError>;
                      fn receive(&mut self, timeout: Duration) -> Result<Value, McpError>;
                      fn close(&mut self); }
pub struct Stdio { proc: Child, inbox: Receiver<Value>, errors: Arc<Mutex<VecDeque<String>>> }
pub struct Http  { url: String, headers: BTreeMap<String,String>, session: Option<String>,
                   version: Option<String>, inbox: VecDeque<Value>, timeout: Duration }
pub struct Client { name: String, timeout: Duration, n: u64, transport: Box<dyn Transport> }
```

不要 async：`mcp` 被 CLI（同步）和 `session.context_block`（同步）调用，`ureq` + `std::process` + 两个读线程
是最短路径；tokio 只会把「一行一条 JSON」的读写和 40 行 stderr 尾巴搞复杂。HTTPS 用 `ureq` 的 rustls feature。

| 组件 | 行 | 必须复刻的点 |
|---|---|---|
| `expand()` | 52-54 | `re.sub(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}", …)`；未设置 → **空串**（不是报错） |
| `servers()` | 57-60 | 值必须是 dict 且有 `command` 或 `url`；否则整条过滤 |
| `Stdio::new` | 73-84 | `env = {**os.environ, **expanded}`（覆盖而非清空）；`cwd = spec.cwd or None`；启动失败 `"could not start `<argv 空格拼接>` (<strerror 或 exc>)"` |
| `Stdio::_read` | 86-96 | 逐行 `json.loads`；坏行进 errors；**EOF 时投 None**（关闭信号） |
| `Stdio::said` | 103-105 | `"; it said:\n" + "\n".join(errors)[-2000:]`；空则 `""` |
| `Stdio::receive` | 115-123 | 超时 `"no answer from the server in {timeout:g} seconds"`；None → `wait(5)` 后 `"the server stopped (exit status {code})"` |
| `Stdio::close` | 125-131 | 关 stdin → `wait(3)` → 超时 `kill()` |
| `Http::send` | 145-176 | 每消息一次 POST；头 `Content-Type/Accept/User-Agent: freehand/<ver>` + 自定义 `headers`（自定义**能覆盖**这三个）+ `Mcp-Session-Id` + `MCP-Protocol-Version` |
| `Http` SSE | 156-167 | `Content-Type` 以 `;` 前那段比较，`text/event-stream` → 逐行累积 `data:`，**空行 flush**，流尾再 flush 一次 |
| `Http::_take` | 178-183 | 解析失败**静默**；list 展开；只留 dict |
| `Http` 错误 | 172-176 | `HTTP {code}` + `": {detail[:500]}"`；`could not reach {url} ({reason})` |
| `Client::__enter__` | 202-212 | `initialize` → HTTP 记 `protocolVersion` → `notifications/initialized`；异常时 close 再抛 |
| `Client::request` | 217-236 | 自增 id；带 `method` 的消息 = 服务器请求：有 id 且 `ping` → `{"result":{}}`，其它 → `-32601 "not supported by this client"`，**然后继续等**；无 id 忽略；id 不匹配丢弃；`error` → 抛 message；`result` 非 dict → `{}` |
| `Client::tools` | 238-247 | `{"cursor":c}` 仅后续页带；只留含 `name` 的 dict；`nextCursor` 空即止；**最多 50 页** |
| `result_text` | 402-434 | 见规格 §6.8；扩展名白名单 `^[a-z0-9]{1,10}$`，取 mime 子类型再 `split('+')[0].split(';')[0]` |

持久守护（`253-392`）在 Rust 里的取舍：

| 项 | 建议 |
|---|---|
| socket 路径 | 语义必须保留：`sha256({command,args,cwd,env 排序})[:12]`（`255-258`）——**配置变了必须换 socket** |
| 权限 | umask 0177 + `chmod 0600`（`297-302`） |
| 长度 | `> 96` 字符 → 退到 tempdir（`264-265`）；Windows 路径天然更长，阈值要按平台给 |
| 传输 | POSIX 用 `UnixListener/UnixStream`；Windows 无 `AF_UNIX`（旧版）→ 上游直接退化（`292-293`、`397`）。Rust **保真**做法：同一条件编译退化为普通 `Client`；若要 named pipe，属能力扩张，需标注 |
| 协议 | 单行 JSON 请求/应答，op ∈ `ping/tools/call/stop`，`stop` 先回 `{"ok":true}` 再退出（`327-336`） |
| 串行 | 全局 `Mutex`，一次一个请求（`305`、`326`） |
| 启动 | `Popen([self_exe, "mcp", "_daemon", name], stdin/out/err=DEVNULL, start_new_session)`（`366-368`）；15s 内轮询 ping |

`note()`（`437-442`）是**唯一 model-visible 文本**，必须逐字保留，包括反引号与 `'<JSON arguments>'`。
`command` 由 `own_command()`（`session.py:903-912`）给出：从源码目录跑时是 `<quoted python> -m freehand`。
Rust 版等价值：**如果当前 exe 不在 PATH 上，就输出 `"<exe 的绝对路径>"`**，并保证 `<exe> mcp ...` 可用。

### 1.11 `meter`：只画，不算

职责边界（规格 §7.1）：它**不计算** token/cost。口径在 `runtime/agent.account`（`agent.py:1333-1372`），
已由 `impl-agentloop.md` 覆盖（含 `cost_known` 单向性）。meter 只做三件事：底栏 context bar、四行舞台动画、
颜色工具。因此 Rust 里 `meter` 应放在 `freehand-runtime`（`docs/05-plan.md:58`），只依赖一个调色板 map：

```rust
pub struct Palette { pub text: String, pub dim: String, pub accent: String, pub rule: String, pub bg: String,
                     pub s1: String, /* … s8 */ }
pub struct Cell { pub ch: char, pub fg: Option<String>, pub bg: Option<String>, pub bold: bool }
pub enum BarKind { Line, Wide, Block }              // KINDS（101）
pub struct Slam { a: f64, b: f64, note: String, doing: &'static str, done_label: &'static str,
                  t0: Instant, sparks: [(f64,f64,f64,f64); 24], top_speed: f64 }
pub fn bar_width(columns: usize, kind: BarKind) -> usize;          // 105-111
pub fn footer(level: f64, n: usize, p: &Palette, kind: BarKind) -> Vec<Cell>;   // 246-248
pub fn stage(slam: &Slam, width: usize, p: &Palette, origin: (usize, usize),
             now: Option<Instant>, kind: BarKind) -> [Vec<Cell>; 4];          // 251-333
```

| 必须照抄 | 行 | 原因 |
|---|---|---|
| `bar_width` 阶梯：`<72 → 0`；wide `16/24/40/48`；line `12/16/24/32` | 105-111 | 边界是 `<90/<100/<140`，写成 `<=` 会在 90/100/140 列错一格 |
| `tint()` 在 **OKLCH** 里插值，且超色域时 `C -= 0.005` 循环回退 | 62-71 | 用线性 RGB 混合会偏黄/偏蓝，视觉不一致 |
| `blend()` 写完颜色一律小写 hex | 33-36 | `gradient()` 返回 `accent.lower()`（`185`），Cell 里存的是小写值 |
| `bar()` 的 `last` 计算与「任何使用都显示一格」 | 196-207 | `pct=0.4` 时 line 也要有一格 |
| `_block()` 八分之一格：`PARTS = " ▏▎▍▌▋▊▉█"`，边缘格前景=填充/背景=轨道 | 222-243 | |
| `edge(f)` 四段：`ARM` 前恒 `a`；`ARM..GO` 三次缓出到 `a+pull`；`GO..HIT` 四次幂到 `b`；之后阻尼振荡 | 157-167 | 动画手感全靠这条曲线 |
| `sparks` 用 `Random(44)` 的 24 个元组 | 136-140 | **不要**用 Rust 默认 RNG：Python 的 MT19937 流与任何 Rust RNG 都不同。**建议把 24 个元组按 Python 跑一次、硬编码成常量**，否则动画逐帧不可比 |
| `stage()` 的副标题位置 `x - 8` 写 `"context"`、`x + n + 1` 写百分比 | 293-302 | 布局契约 |
| 命中瞬间抖动 `random.Random(int(f))` | 330-332 | 同理：改成查表或自写小 LCG，并在文档标注「逐帧抖动不保证一致」 |

`Slam::top_speed` 在 `__init__` 里用 `self.edge()` 计算（`141`），Rust 要在构造过程中先算 `edge`（用局部闭包），
再赋值字段——不能先建 struct 再补。

### 1.12 `gitflow`

```rust
pub struct PrCache { map: Mutex<HashMap<(String, String), (Instant, Option<Value>)>> }  // TTL 60s
pub struct Summary { repo: bool, root: String, branch: String, changes: usize, upstream: String,
                     changed: Vec<String>, ahead: i64, behind: i64, remote: String, default: String,
                     web: Option<String>, worktree: bool, main: String, gh: bool,
                     branches: Vec<String>, pr: Option<Value>, quick: QuickAction }
pub struct QuickAction { label: &'static str, action: Option<&'static str>, hint: Option<&'static str> }
```

| 函数 | 行 | 关键实现 |
|---|---|---|
| `web_url(remote)` | 21-26 | 两条正则任一：`[\w.-]+@([\w.-]+):([\w./-]+?)(?:\.git)?/?` 或 `(?:https\|ssh)://(?:[^@/]+@)?([\w.-]+)(?::\d+)?/([\w./-]+?)(?:\.git)?/?` → `https://{1}/{2}`。Rust 用 `regex` 时注意 `\w` 在 Python 是 Unicode，在 Rust 也是 Unicode（默认），保持一致 |
| `default_branch` | 36-41 | 先 `symbolic-ref --quiet --short refs/remotes/<remote>/HEAD`，取 `/` 后段；兜底 `main/master/trunk` 中第一个存在的 |
| `pull_request` | 44-64 | 无 `gh` → None；缓存 <60s 返回；`gh pr view <branch> --json number,url,state,title`（**8s** 超时）；失败一律 None **并写缓存** |
| `summary` | 77-107 | 命令序列见 §2；`remote` 选择：`upstream` 前缀 → `origin` → 第一个；`pull_request` 仅在 `pr && remote && branch && branch != base` 时调用（`105`） |
| `quick_action` | 110-142 | 13 行决策表，顺序即优先级；`open_pr = state.upper()=="OPEN"`；`on_default = branch == default` |
| `commit_all` | 145-148 | 校验 message 非空 → `add --all` → `commit -m <msg[:10000]>`（120s） |
| `push` | 151-159 | 无 branch → `"Switch to a branch before pushing."`；有 upstream → `push`；否则选 remote（origin 优先）→ `push --set-upstream` |
| `create_pr` | 162-179 | `summary(pr=false)`；`branch && branch != default` 否则 `"Create a branch for this work first: pull requests go into {default or 'the default branch'}."`；无 upstream 或 ahead → 先 `push`；`forget_pull_request`；有 gh → `gh pr create --head … [--base …] (--title/--body 或 --fill)`（120s），url = 输出中**最后一个** `https://` 开头的词；无 gh → 需 `web`，否则 `"Install the GitHub CLI (gh), or add a GitHub remote, to open a pull request from here."` |
| `branch_name` | 182-186 | 非空 → `"Name the branch."`；不以 `-` 开头且 `<=200` → `"Invalid branch name."` |
| `new_worktree` | 189-204 | `check-ref-format --branch`；分支已存在 → 409；`base` 不以 `-` 开头 + `rev-parse --verify --quiet <base>^{commit}`；目录 `~/.freehand/worktrees/<repo 名净化>`；文件名 `<branch 净化[:60]>-<time_ns%16**6 的 6 位 hex>` |
| `merge_back` | 207-228 | 5 道前置校验（main != root、worktree 有 branch、worktree 已提交、main 有 branch、target != branch、main 干净）→ `merge --no-ff --no-edit`（120s）；失败 → `merge --abort` 再抛 409 长文案 |

`quick_action` 建议直接写成 `fn quick_action(&QuickView) -> QuickAction`，并在测试里用表驱动（§3.6），13 行一行一个 case。

### 1.13 `connections`

```rust
pub fn config_of(settings: &Map<String,Value>) -> Map<String,Value>;      // 17-18，CONNECTION_SETTINGS 深拷贝
pub fn identity(config: &Map<String,Value>) -> (String, String, String, String, Value);  // 30-38，五元组
pub fn label(config: &Map<String,Value>) -> String;                       // 21-27
pub fn materialize(settings: &Map<String,Value>) -> Result<Map<String,Value>, WorkbenchError>;  // 41-56
pub fn activate(data: &mut Map<String,Value>, cid: &str) -> Result<(), WorkbenchError>;        // 59-66
pub fn switch_provider(settings, name, extra) -> Result<(Map, Vec<&'static str>), WorkbenchError>;  // 69-82
pub struct Credential { pub source: String, pub variable: String, pub ready: bool, pub saved: bool }  // 85-101
pub fn overview() -> Result<Value, WorkbenchError>;                       // 104-122
pub fn validate(config: Option<&Value>) -> Result<Map<String,Value>, WorkbenchError>;  // 125-140
pub fn mutate(request: &Map<String,Value>) -> Result<Value, WorkbenchError>;            // 143-200
pub fn models(request: &Map<String,Value>, cwd: &Path) -> Result<Value, WorkbenchError>; // 203-226
```

必须守住的语义：

- **`materialize` 只在显式写入时落盘**（`41-42` 注释）。`overview()` 调 `materialize(read_settings())`（`105`）
  但**不调用 `write_settings`**，所以「仅打开设置页不改任何文件」。Rust 别把 `materialize` 做成写盘函数。
- `identity()` 里 `auth="auto"` 在「非官方端点或非 Responses」上物化为 `"api_key"`（`35-36`）——这是连接**判等**
  的核心，改地址/改密钥来源就是另一个连接。
- `label()` 只比 `identity()[:3]`（provider/base/key_env），**不比 auth 与 gateway**（`25`）。
- `overview()` 的 presets 顺序固定：`custom / chatgpt / ollama / lmstudio` **插在最前**（`109-118`），
  其后才是 `SERVICES`（每项去掉 `label`、强制 `auth:"api_key"`，`106-108`）。Rust 用 `Vec` 拼接，不要 `HashMap` 迭代。
- `mutate(save)` 的密钥隔离（`170-171`）：无 `api_key_env`、无 gateway、`cid != "current"` →
  `api_key_env = "FREEHAND_CONNECTION_{CID_UPPER}_API_KEY"`。`cid` 可能含 `-`/`_`，`to_uppercase()` 后原样保留。
- `mutate(save)` 的写盘失败 → 500 长文案（`195-199`）；`delete` 不动共享 key、不动既有 session（`194`）。
- `models()` 必须**先清掉活动连接会泄漏的设置**（`212-213`：`CONNECTION_SETTINGS` + `accounts` +
  `model_defaults` + `connection_id`），再把档案 config 叠上去；任何异常 → 502 固定文案（`220-225`），
  **不外传原文**（第三方错误可能含 header/URL 里的密钥）。
- `validate()` 的三条硬约束（`132-137`）：anthropic 不能 `auth=none`；`auth=chatgpt` 必须
  `openai-responses` + 无 gateway + base 是官方 `https://api.openai.com/v1`；有 `api_base` 就过
  `endpoint()` 并 `rstrip("/")`。

### 1.14 `stats`

```rust
#[derive(Default)]
pub struct Totals { pub sessions: BTreeSet<String>, pub calls: u64, pub input: u64, pub cached: u64,
                    pub written: u64, pub output: u64, pub cost: f64, pub unpriced: u64 }
pub fn estimate(model: Option<&str>, inp: u64, cached: u64, written: u64, out: u64) -> Option<f64>; // 47-54
pub fn collect(days: f64) -> BTreeMap<String, Totals>;   // 键 "tool|model"
pub fn report(by: &BTreeMap<String, Totals>, by_model: bool) -> Vec<String>;
```

三种数据源的口径差异是**不可统一**的，逐条对齐：

| 源 | 行 | 口径 |
|---|---|---|
| Freehand | 69-81 | `meta.cost_usd` 且 `cost_known` 为真才给 cost，否则 `None` → `estimate()` → 再 `None` 则累进 `unpriced`；model 读 `<session>/config.json` |
| Codex | 84-100 | 每个 `rollout-*.jsonl` 取**最后一个** `event_msg/token_count` 的 `payload.info.total_token_usage`（**累计值，不是求和**）；`calls` 数所有 token_count 事件；model 取最后一个 `turn_context.payload.model` |
| Claude Code | 103-122 | 只取 `type=="assistant"` 且有 `message.usage`；按 `(message.id, requestId)` 去重；`input = input_tokens + cache_read + cache_creation` |

`report()` 的格式化（`134-150`）必须逐列对齐：

```
{'':width}  sessions   calls     input  cached    output  est. cost at API prices
{name:<width}  {sessions:>8}  {calls:>6}  {input/1e6:>7.2}M  {cached_pct:>6}  {output/1e6:>7.3}M  {cost}
```

- `width = max(len(name)) max 8`；
- 排序 `input` 降序；
- `cached` 列 `{100*cached/input:.0f}%` 或 `-`；
- `cost` 列 `${cost:,.2f}` + 有 unpriced 时 `" + unpriced"`（**只有 unpriced 才加**）。

---

## 2. 与外部命令的边界

### 2.1 必须 shell out 的（附精确序列与错误处理）

| 用途 | 命令序列 | 超时 | 错误处理 |
|---|---|---|---|
| 快照 | `git -c core.fsmonitor=false -c core.quotePath=false --git-dir=<d> --work-tree=<w> -c user.name=… <args>`；args ∈ `init -q` / `ls-files --others --exclude-standard -z` / `add -A` / `commit -q --allow-empty --no-verify -m …` / `rev-parse HEAD` / `diff --name-status --no-renames -z A B` / `diff --numstat --no-renames -z A B` / `diff --no-renames --no-color --no-ext-diff --unified=3 A B` / `checkout <c> -- <paths>` | 30s | `SnapshotError`；checkpoint 失败 → `disabled`，**不抛给用户**（`177-190`） |
| 借用对象库 | 在 workdir 跑 `git -c core.fsmonitor=false rev-parse --git-common-dir` | 30s | 任何失败**静默返回**（`128-140`） |
| 面板 Git | `status --porcelain=v1 -z --untracked-files=normal`、`branch --show-current`、`for-each-ref --format=%(refname:short) refs/heads`、`worktree list --porcelain`、`log -30 --format=%h%x09%an%x09%ar%x09%s`、`rev-parse --abbrev-ref @{upstream}`、`rev-list --left-right --count HEAD...@{upstream}`、`remote`、`stash list` | 20s | `WorkbenchError` 原样透出（stderr 尾 4000） |
| 面板 Git 写 | `add -- <p…>`、`restore --staged --`、`rm --cached --`、`restore --worktree --`、`commit -m`、`remote add/remove`、`check-ref-format --branch`、`branch --delete --`、`fetch`、`pull --ff-only`、`push`、`push --set-upstream`、`switch`、`switch -c`、`merge --no-edit`、`worktree add -b`、`worktree remove --`、`stash push -u`、`stash pop`、`show --no-ext-diff --no-textconv --no-color <rev> --`、`diff [--cached] -- <p>` | 20s；写操作 120s | 409 |
| PR | `gh pr view <branch> --json number,url,state,title` | 8s | 失败 → `None`（`44-64`） |
| 建 PR | `gh pr create --head <b> [--base <d>]`，再有 `--title <t[:300]> --body <b[:20000]>` 或 `--fill` | 120s | 409，原样 stderr |
| 合并回主干 | `merge --no-ff --no-edit <branch>`，失败 `merge --abort` | 120s | 409 长文案 + 原错误（`222-227`） |
| 打开文件夹 | macOS `open <cwd>`；其它 `xdg-open <cwd>`（`566-568`） | 20s | 409 |
| 编辑器 | `code` / `cursor` / `windsurf` / `zed` 之一加 `<path>`；文件且非 zed → `--goto <path>:<line>`（`569-578`） | 20s | 409「Is it installed?」 |
| 集成终端 | POSIX PTY（`terminals.py:18-108`） | — | Windows 上游**拒绝**：`"Integrated terminals currently require macOS or Linux."` |
| MCP 守护 | `<exe> mcp _daemon <name>`（上游 `sys.executable -m freehand`） | — | 15s 内 ping 不通 → `"the persistent server did not start in time"` |

### 2.2 可以纯 Rust 的（以及为什么这几块值得自己写）

| 能力 | 用库 | 理由 |
|---|---|---|
| sqlite | `rusqlite`（bundled） | `ui` + `revisions` 两张表，事务语义简单；自己写文件会在崩溃时坏 |
| JSON | `serde_json` | 注意 `ensure_ascii=false` 对应 `to_string`（Rust 默认就输出 UTF-8，不转义非 ASCII） |
| 路径边界 | `path-clean`/手写 `canonicalize` | `inside()` 的「resolve 后必须在 root 之下」**不能**用前缀字符串比较（大小写/`..`/symlink） |
| URL 校验 | `url` | 见 §1.6 的三条差异 |
| 环境变量式 shlex | `shlex` | `parse_mcp` 依赖 shell 引号规则（`144-150`） |
| CSV | `csv` | 注意 `utf-8-sig` 剥 BOM、`.tsv` 用 `\t`、每行前 100 列 |
| HTML 转义 | 手写或 `html-escape` | 只需要 5 个实体，与 Python `html.escape(quote=True)` 对齐 |
| Markdown | `pulldown-cmark` | 见 §1.9 的等价性取舍 |
| base64 / 图片 mime | `base64` + 手写魔数 | `image_mime`（`agent.py:353`）在 core 已有 Rust 版，直接复用 |
| OKLCH 颜色 | 手写 100 行 | 系数是定值（`meter.py:39-59`），别拉 `palette` crate |
| 终端 PTY | `portable-pty` | Windows 走 ConPTY 属 M9 能力扩张，需显式标注 |

### 2.3 为什么 Git 不能自己写

不是「懒得写」，是**语义会被改掉**：

1. **对象库 + alternates**：快照要借用项目对象库（`snapshots.py:128-140`）。自己实现就得兼容 loose/packed
   object、`alternates` 的相对路径解析、以及 promisor/partial clone。风险极高，收益为零。
2. **索引与 worktree 元数据**：`git worktree add/remove`（`workbench.py:688-708`、`gitflow.py:203`）维护
   `.git/worktrees/<name>` 与锁文件；自己写必然把用户仓库搞坏。
3. **diff 语义**：`--name-status -z`、`--numstat`、`-U3`、二进制探测、`-R/C` 状态解析（`workbench.py:109`）
   全是格式契约；重写等于重做一个 diff 引擎。
4. **`.gitignore` + `info/exclude`**：快照「永久排除大文件」依赖 git 自己的 exclude 匹配（`_literal()` 是
   gitignore 转义规则，`349-352`）。自己写 glob 会在 `!`、`\`、尾空格、`[` 上漂移。
5. **安全**：`core.fsmonitor` 可执行任意命令（`snapshots.py:31` 注释）。用 `-c core.fsmonitor=false` 关闭即可；
   自己实现 `.git/config` 解析反而会引入同类漏洞。

同理 `gh` 不能自写：GitHub 的 scopes、device login、token 存储都在 `gh` 里；自己调 API 需要新增凭证体系，
属产品决策而非移植。

---

## 3. 验证方案

### 3.1 workbench：逐 action 测试表（**0.1.4：GET 19 + POST 18**）

统一夹具建议：`TestHub`（实现 `HubPort`）+ 临时 `~/.freehand`（`HOME` 注入）+ 一个临时 git 仓库 + 一个假
`gh`/`code`/`open`（把 `run()` 的 spawn 换成记录 argv 的 mock）。**每个 action 至少一条正例 + 一条校验负例。**

#### GET

| # | action | 用例 | 断言 |
|---|---|---|---|
| G1 | `connections` | 空 config | 返回 `active/items/presets`；presets 前 4 个 id 依次 `custom/chatgpt/ollama/lmstudio`；不写任何文件（比较 `config.json` mtime） |
| G2 | `state` | 先 `patch` 两个键 | `read()` 值逐字相等；所有值都是字符串 |
| G3 | `health` | 正常 / 坏 config | 12 个字段齐全；坏 config → `config_ok=false` 且 `config_error` 非空（对齐 `test_workbench.py:243`）；`ui_bytes` = sqlite 字节数 |
| G4 | `trash` | trash 有 1 个、sessions 有 0 个 | 只返回 trash 那 1 条；字段恰为 `id/title/cwd/updated` |
| G5 | `workspaces` | 含 symlink、含 >200k 文件（用 mock 计数） | symlink 目录被跳过；`partial` 只在截断时为 true；`owners` 带 `trash` 标记 |
| G6 | `usage` | 两条会话：一条 running+锁、一条 running 无锁 | 后者 `status="interrupted"`；`note` 逐字等于 `"Local session estimates, not a provider bill or remaining subscription quota."`（`test_workbench.py:339`、`test_web_usage.py`） |
| G7 | `tasks` | 同 usage | 输出与 usage 完全相同（同一实现） |
| G8 | `advanced` | settings 含 `request_extra`、含未知键 | 未知键不出现；`request_extra` **出现**（`351` 注释与实现不符，按实现）；`defaults`/`providers` 存在 |
| G9 | `skills` | 正常 + symlink + >1MB | 后两者被跳过（`test_workbench.py:137`） |
| G10 | `git-summary` | 非 repo / `pr=0` | 非 repo → `{"repo":false}`；`pr=0` 时不调 `gh`（断言 mock 未被调用） |
| G11 | `scripts` | 有 project / 无 session 但给 folder | 无 session 时走 `place()` 的 folder 分支，不报 409 |
| G12 | `files` | 目录优先排序、路径逃逸、`.git` | 顺序 = `(not is_dir, name.lower())`；`../x` → 403 `"That path is outside this working folder."`；`.git` 不在列表；2000 条时 `cut=true`（`test_workbench.py:68`） |
| G13 | `git` | 临时仓库 | `files` 的 rename 有 `from` 字段；无 upstream 时 `ahead/behind=0` 且不抛（`120-124` 的 try/except） |
| G14 | `git-commit` | `"zzz"` / 合法 sha | 前者 400 `"Invalid commit ID."`；后者 patch 截 400_000 且 `cut` 正确 |
| G15 | `git-diff` | `staged=1`、`untracked=1`、>1MB、二进制 | `--cached` 只在 `staged=="1"` 时出现；untracked 每行加 `+`；>1MB → 400 `"This file is too large to show as a diff."`；二进制 → `"Binary file. Open the file preview instead."` |
| G16 | `terminals` | 两个 owner 的终端 + `after` 游标 | 只返回本会话 owner；`after < offset`（请求位置早于保留缓冲起点）时 `reset=true` 并从头给（`terminals.py:70`） |
| G17 | `csv` | UTF-8 BOM / GBK / `.tsv` / 3MB / 1500 行 | BOM 被剥；GBK → 400 `"CSV must be UTF-8 encoded."`；tsv 用 `\t`；3MB → 400；1500 行 → `cut=true` 且只返回 1000 行 |
| — | 未知 action | `nope` | 404 `"Not found."`，`code:"workbench"` |

#### POST

| # | action | 用例 | 断言 |
|---|---|---|---|
| P1 | `connection` | save/activate/delete 全链路 | 见 §3.7；写盘失败 mock → 500 长文案 |
| P2 | `connection-models` | 假 provider 返回错误 | 502 固定文案，**不含**上游原文（上游无测试覆盖此文案，属新增验收集合） |
| P3 | `state` | `changes` 非对象 / 101 键 / 未知键 | 400 + 对应文案；正常 → `{"ok":true}` |
| P4 | `restore` | 正常 / 同名已存在 / 非 session | 正常后 `sessions/<id>` 存在；同名 → 409 `"A session already has this name; nothing was overwritten."`；非 session → 400 |
| P5 | `cleanup` | confirm 不对 / 仍被引用 / 正常 | `"Type the workspace ID to confirm removal."`；被引用 → 409；正常 → 目录消失 |
| P6 | `purge` | confirm 不对 / 正常 | `"Type the session ID to permanently delete it."`；正常 → 目录消失 |
| P7 | `endpoint-key` | 名字 `foo` / key 20001 字符 / key=`""` | 名字 400（大写变量名文案）；key 400；`""` 视作删除（`486` 的 `key.strip()` 为空 + `key else None`） |
| P8 | `advanced` | 未知键 / 11 万字节 / `context_window=0` / `None` 值 | 400 逐条文案；`None` → 从 settings 删除该键（`497-498`） |
| P9 | `skill` | 新建 / 已存在无 replace / 删除无 confirm / symlink | 409 / 400 文案；`SKILL.md` 内容逐字；写临时文件再 `rename`（`523-525`） |
| P10 | `repair-config` | 好 config / 坏 config + confirm | 前者 400 `"Only an invalid config can be reset here."`；后者生成 `config.recovery-<ns>.json` 且返回其路径 |
| P11 | `scripts` | 无 project / 31 项 / 空列表 | 409 / 400 / 空列表删除该 project 键（`172-175`） |
| P12 | `terminal` | 起 13 个 / 别人的 id / input 非 str / resize 越界 / close | 409 上限；404 `"No such terminal in this session."`；400；resize clamp 2..200 / 10..500（`terminals.py:95`）；close 后从表移除 |
| P13 | `open-folder` | mock `run` | darwin 用 `/usr/bin/open`，其它 `xdg-open`（按 `cfg(target_os)` 断言 argv[0]） |
| P14 | `editor` | 目录 / 文件 / zed / 非法名 | 目录 → `code <path>`；文件 → `code --goto path:line`；zed 不加 `--goto`；`"Choose a supported editor."` |
| P15 | `save-as` | 相对目标 / 已存在 / 父不存在 / 目标在源内 / 源含 `.git` | 400 四条文案；`.git` 不被复制；符号链接按链接复制（`symlinks=True`） |
| P16 | `promote` | 有 project / 子目录 / move 无 confirm / 引用数 2 / `.git` 是文件 | 逐条 400/409；成功 move 后原 cwd 重建为空目录、返回 `{path,needs_trust:true,original_kept:false}`（`601-604`） |
| P17 | `git` | 22 个子操作各一条 + 未知 op | 见 §3.6；未知 → 400 `"Unknown Git operation."` |
| — | 未知 action | `nope` | 404 `"Not found."` |

**计数断言**：`GET_ACTIONS.len()==17 && POST_ACTIONS.len()==17`，且每个枚举 variant 都在表里（Rust 用 `match`
穷举编译期保证，表用 `debug_assert` 校验）。再加一条：`bootstrap.js`、`model-icons`、`shutdown` 不在两张表里。

### 3.2 `workbench_state`：并发 patch 与 seq 单调

| 用例 | 操作 | 断言 |
|---|---|---|
| 两标签页各存各的 draft | client A seq=1 写 `freehand.drafts{"a":1}`；client B seq=1 写 `{"b":2}` | 最终 `{"a":1,"b":2}`（对齐 `test_workbench.py:49`） |
| 乱序到达 | A 先发 seq=2 再发 seq=1 | seq=1 被丢弃（`old >= seq`，`49-50`）→ 对齐 `test_workbench.py:265` |
| 重放幂等 | 同一 seq 连发两次 | 第二次不改变值 |
| `client=""` | CLI 写同一键两次 | 都生效，且 `revisions` 表无该行 |
| 子键删除 | `{"freehand.drafts":{"a":null}}` | `a` 被删，其它保留 |
| 单值超限 | 48_000_001 字节 | 400 `"UI state is too large or invalid."` |
| 总量超限 | 两次各 40MB | 第二次 400 `"Saved drafts exceed 96 MB. Remove some attachments before saving more."`，且**第一次的写入仍在**（事务边界：超限那次整体回滚，`test_workbench.py:256`） |
| 未知键 | `{"nope":1}` 与 `{"freehand.x":1}` | 前者 400，后者成功 |
| 非字符串标量 | `{"freehand.x": 5}` | 400（`77-80`） |
| 并发线程 | 8 线程 × 50 次，各自 seq 递增 | 无 SQLITE_BUSY 泄漏成 500；最终 seq = 各线程最大值 |
| 事务性 | 在第 3 个键处触发超限 | 前 2 个键也没落盘 |

并发实现提醒：`BEGIN IMMEDIATE` 是写锁，`timeout=10`（`workbench_state.py:21`）。`rusqlite` 要
`busy_timeout(Duration::from_secs(10))`，否则多进程（web + desktop + CLI）会直接 `database is locked`。

### 3.3 `snapshots`：回滚、作者归属、tools_gate

| 用例 | 断言 | 对齐 |
|---|---|---|
| A/M/D 三种状态 | 新增文件被删、修改/删除被 `checkout` 还原（`test_snapshots.py:20`） | `_restore` `321-346` |
| 空目录裁剪 | 删掉新增文件后，为它新建的空父目录一路删到 workdir | `336-339` |
| 中文路径 | `说明.md` 在 diff 里原样出现 | `core.quotePath=false`（`32`）+ `test_snapshots.py:40` |
| 不碰项目仓库 | 操作前后项目 `.git` 的 index/mtime 不变、`git status` 干净 | `test_snapshots.py:52` |
| 两次 undo | 回退两轮，第二次回到第一轮前 | `test_snapshots.py:75` |
| HOME / `/` 禁用 | `disabled` 非空，`checkpoint()` 返回 None | `60-62`、`test_snapshots.py:92` |
| 大文件永久排除 | 首次 2MB 文件被排除；删掉后重建同名小文件**仍**不被跟踪 | `142-154` + `test_snapshots.py:123` |
| 共享 store + alternates | 两个 session 同目录 → 同一个 `store_for`；`objects/info/alternates` 指向项目 `objects` | `test_snapshots.py:179` |
| 旧会话自有 store | `<session>/snapshots.git/HEAD` 存在时优先 | `53-54` + `test_snapshots.py:208` |
| **缺 end 必须拒绝** | 手工删掉 entry 的 `end` 后 `undo(require_end=true)` → `SnapshotError("This checkpoint has no recorded turn end. …")`；`preview_restore_to` → `"These checkpoints have no recorded turn end. Use Git to restore reviewed files."` | `202-203`、`280-282`、`293-294`、`304-305`；`test_workbench.py:286` |
| **跨 session 重叠拒绝** | 另一个 session 的 entry 时间窗相交且 commit 不同 → `AmbiguousAuthorship`，文案逐字 | `217-223`；`test_workbench.py:231` |
| **turn 后改动拒绝** | 本轮后手改同一文件 → `"These files changed after this session's turn: … Nothing was restored. Review the current diff first."`（只列前 10 个，逗号+空格） | `231-234`；`test_workbench.py:211` |
| 部分恢复 | `restore_paths` 只回指定文件，检查点仍在 | `310-314`；`test_gitflow.py:141` |
| tools_gate 时序 | 记录两个时刻：`checkpoint_async` 返回后立刻发第一次 model call 成功；第一条 bash 在 Event set 之前**阻塞**（用 mock 让 git sleep 300ms），之后成功 | `checkpoint_async` `156-175` + `agent.py:1476-1478`；`test_snapshots.py:144` |
| 失败降级 | git 不可用（PATH 去掉 git）→ `checkpoint()` 返回 None 且 `disabled` = `"undo is off for this session: git is not installed"` | `177-190` |
| 锁可重入 | 同一线程里 `diff()` 调 `_commit()` 不死锁（`_held`） | `64-87` |

### 3.4 `mcp`：假服务器跑握手 / 分页 / -32601

夹具一：`tests/fixtures/fake_mcp_stdio.py`（stdin 逐行读 JSON，按方法应答），覆盖：

| 用例 | 假服务器行为 | 断言 |
|---|---|---|
| 握手 | 应答 `initialize` → 记下收到的 `protocolVersion`/`clientInfo`；再收 `notifications/initialized` | 客户端发出的版本是 `2025-06-18`、`clientInfo.name=="freehand"`；顺序正确（`202-212`） |
| 分页 | `tools/list` 第一页 `nextCursor:"p2"`，第二页无 cursor | 请求第一页**不带** `cursor`、第二页 `{"cursor":"p2"}`；工具合并；`nextCursor` 空即停（`238-247`） |
| 分页上限 | 永远返回 `nextCursor` | 恰好 50 次请求后停 |
| server→client 请求 | 在等答案期间发 `{"id":9,"method":"sampling/createMessage"}` | 客户端回 `{"error":{"code":-32601,"message":"not supported by this client"}}` 并**继续等**；`ping` 回 `{"result":{}}`（`224-229`） |
| 通知无 id | 发 `{"method":"notifications/progress"}` | 不回、丢弃 |
| 错 id | 发 `{"id":999,"result":{}}` | 丢弃，继续等 |
| `error` | 回 `{"error":{"message":"bad args"}}` | 抛 `McpError("bad args")` |
| 死进程 | 读到 EOF | `"the server stopped (exit status N)"` + `"; it said:\n…"`（`test_mcp.py:92`） |
| 垃圾 stdout | 打印 `hello` | 进 errors，出现在 `said()` 尾巴；不阻断后续合法消息 |
| 超时 | 不应答 | `"no answer from the server in 120 seconds"`（测试注入 50ms） |
| `result_text` | content 含 text/image/resource/resource_link/未知 | 图片落盘 `image-1.png`、路径写进文本；未知 part → JSON；空则 `structuredContent` 缩进 1（`402-434`、`test_mcp.py:160`） |
| `note()` | 两个服务器 | 逐字：`<mcp_servers>\nMCP servers the person has set up, reached from bash: …\n- files\n- docs\n</mcp_servers>`；无服务器时**整段不出现**（`test_mcp.py:169`） |

夹具二：`Http` 用本地 `TcpListener` 假服务器（Rust 测试里一手写 HTTP/1.1 响应即可）：

- `application/json` 单条应答 → `inbox` 取到；
- `text/event-stream`，两个事件（一个带 `data:` 多行）→ 空行处 flush；
- 响应头带 `Mcp-Session-Id` → 下一个请求带上它；
- 握手返回 `protocolVersion:"2024-11-05"` → 后续请求带 `MCP-Protocol-Version: 2024-11-05`；
- 404/500 → `"the server answered HTTP 500: <detail[:500]>"`；
- 连接拒绝 → `"could not reach <url> (…)"`；
- 应答里只有服务器请求、没有我们的 result → `"the server's answer did not hold the reply that was asked for"`。

持久模式（仅 POSIX）：起 daemon → `ping/tools/call/stop` 四个 op；配置改动后 socket 路径变化（用同一个
`ServerSpec` 改 `args` 断言路径不同），否则会连到旧进程。

### 3.5 `export`：产物快照（结构等价，不是字节等价）

| 用例 | 断言 |
|---|---|
| 基本导出 | 固定 journal fixture → 断言节点顺序与文本（user → assistant → bash），`<title>`、`<h1>`、footer 版本号与时间只校验格式 |
| rewind 折叠 | journal 含 `rewind users=1` → 第一个 user 及其后内容全部消失，后续 user 保留（`95-100`） |
| 悬空 tool_call | journal 末尾只有 `tool_call` 无 `tool_result` → 补发且 `stopped=false`；若下一条是 `interrupt` → `stopped=true`（`109-112`） |
| 0.1 前截断 | `args` 是半截 JSON 且 `transcript.json` 有完整版 → 用完整版；没有 → `_partial:true` 且值截到能解析处（`44-53`） |
| 旧 assistant 4000 | 文本恰 4000 且 transcript 有更长版 → 不标 partial |
| 图片 | `images/0001.png` + user `images:2` → 第一张进第一个 user、第二张进第二个 user；>8MB 或 mime 未知 → `""`（`243-251`） |
| bash 截断 | 1000 行输出 → 首 200 + `… 600 lines …` + 末 200（`305-308`） |
| bash 无 `$ ` 前缀 | 输出文件首行不是命令 → 丢第一行（`175`） |
| stats | `cost_known=false` → `unknown`；`auth=chatgpt` → 标签 `Cost at API prices` + `≈`；`input=0` → `Cached` 为 `–` |
| apply_patch | `+{adds} −{dels}` 用 U+2212；失败追加 `<pre>` 错误；文件列表来自 result 或 patch 头 |
| 空 trial | 只有 `changes`/`step`/`turn_end`/`reasoning` → 不进 HTML（`561` 规格） |
| CSS | `CSS` 常量与上游逐字节一致（golden 文件） |

建议：`tests/fixtures/export/*.jsonl` + `*_expected.html`，比较前把版本号/时间/`data:` base64 归一化；
markdown 部分用 HTML 解析器比对节点（`<p>` 文本、`<table>` 行列数、`<del>` 存在），不做字节比较。

### 3.6 `gitflow`：临时 git 仓库 + 13 行决策表

| 用例 | 断言 |
|---|---|
| 决策表 13 行 | 表驱动（对齐 `test_gitflow.py:54` 的实现方式）：每行一个 `state` → 断言 `(label, action, hint)` 三元组**逐字** |
| `web_url` | `git@github.com:o/r.git`、`https://github.com/o/r`、`ssh://git@host:22/o/r` → `https://github.com/o/r`；`file:///tmp/x`、`/local/path` → None（`test_gitflow.py:62`） |
| `default_branch` | 有 `refs/remotes/origin/HEAD` → 用它的后段；没有 → `main` 优先于 `master` |
| `commit_all` | 空 message → `"Write a commit message."`；正常 → HEAD 前进 |
| `push` 三分支 | 无 branch → 文案；有 remote 无 upstream → `--set-upstream origin <b>`；有 upstream → 裸 `push`（断言 argv） |
| `create_pr` 无 gh | 返回 `{url: "<web>/compare/<default>...<branch>?expand=1", created:false}`；无 web → 400 文案 |
| `create_pr` 有 gh | `--head/--base`；标题空 → `--fill`；title 300 截断、body 20000 截断；url = 输出里最后一个 https 词 |
| `new_worktree` | 分支已存在 → 409；`base` 以 `-` 开头 → 400；同名分支两次 → 目标目录不同（ns 后缀） |
| `merge_back` 冲突 | 制造冲突 → 409 长文案 + 工作区**干净**（`merge --abort` 生效） |
| `merge_back` 前置 | worktree 有未提交 → 409 `"Commit the worktree's changes first: only commits are merged."`；main 有改动 → 带 `main` 路径的文案 |
| PR 缓存 | 连续两次 `summary(pr=true)` 只跑一次 `gh`；`TTL` 过后再跑；`forget_pull_request` 立即失效 |

### 3.7 `connections`

| 用例 | 断言 |
|---|---|
| `identity` | `auth=auto` + 官方 base + Responses → mode 仍是 `auto`；换成自定义 base → 物化为 `api_key`；换 `api_key_env` 或 `gateway` → 身份不同（`30-38`） |
| `label` | gateway → `"Gateway"`；命中 `SERVICES`（比 `identity()[:3]`）→ 该 preset 的 label；否则 `"Current connection"` |
| `materialize` 惰性 | 只有扁平设置、无 `connections` 时调 `overview()` → 返回含 `current` 档案**但不落盘**（比较 `config.json` mtime） |
| 上限 | 100 个档案后新增 → `"At most 100 connections may be saved."`；`materialize` 里 `len==100` 且缺 active → `"Choose an active connection in config.json before adding another."` |
| 自定义连接密钥隔离 | 无 `api_key_env`、无 gateway、`cid != "current"` → env 名为 `FREEHAND_CONNECTION_<CID>_API_KEY`（`170-171`） |
| 默认模型校验 | 存活动连接或 `default=true` 且 config 无 model 且 provider 默认模型为空 → 400 `"Choose a default model before using this connection for new conversations."`（chat provider 的 `DEFAULT_MODELS` 是 `None`，`session.py:29`） |
| key 互斥 | `key` + `remove_key` 同时给 → 400 `"Choose either replacing or removing the key."` |
| delete | 删活动连接 → 409 `"Choose another default connection before deleting this one."`；无 confirm → 400 |
| `validate` | anthropic + `auth=none` → 文案；chatgpt + 自定义 base → 文案；`api_base` 尾部斜杠被去掉 |
| `credential` | `none` → source `none`；ChatGPT 登录 → `sign-in`（无登录则 `""`）；环境变量 → `environment`；存档 key → `saved` |
| `models` 不泄漏 | 活动连接有 gateway/accounts/model_defaults 时，构造出的 cfg 不含它们；`ui.list_models` 抛异常 → 502 且文案不含原文（`203-226`） |
| 写盘失败 | mock `write_settings` 抛 OSError → 500 `"Could not save the connection. A submitted credential change may already be saved; check disk permissions and try again."` |

### 3.8 `meter` / `stats`

meter（不依赖 TTY，纯函数）：

| 用例 | 断言 |
|---|---|
| `bar_width` | 71→0；72→12；89→12；90→16；99→16；100→24；139→24；140→32；wide 同边界 → 16/24/40/48（`105-111`） |
| `edge` | `f<16` → `a`；`f=16` → `a`；`f=30` → `a+pull`；`f=44` → `b`；`f=90` → 阻尼项接近 0（`157-167`） |
| line vs block | `pct=0.4` 时 line 至少 1 格；block 用 `PARTS` 八分之一格（`196-207`、`222-243`） |
| `footer` | 末尾 `%` 右对齐 3 位（`248`） |
| `tint` | 同色相；超色域时 chroma 递减而不是返回 None（`62-71`） |
| `Slam.done` | 215 帧后 true；`clock` 以 30fps 计（`143-148`） |

stats：

| 用例 | 断言 |
|---|---|
| Freehand 汇总 | `cost_known=false` → 该行 cost 不计、`unpriced += input` |
| Codex | 一个 rollout 有 3 个 token_count，最后一个 total=1000 → 取 1000（不是 3000）；`calls=3` |
| Claude Code | 同一 `(message.id, requestId)` 出现两次 → 只计一次；`input = input + cache_read + cache_creation` |
| 报表格式 | 宽度 = max(名字) 下限 8；`input` 以 `M` 保留 2 位、`output` 3 位；`cached` 百分比或 `-`；`+ unpriced` 只在有 unpriced 时出现 |

### 3.9 回归矩阵（防「顺手改好」）

| 层 | 手段 |
|---|---|
| L1 纯函数 | meter 的 `bar_width/edge/tint`、stats 的 `estimate`、gitflow 的 `quick_action/web_url`、connections 的 `identity` → 表驱动 |
| L2 文件系统 | workbench_state（sqlite 文件字节）、snapshots（git_dir 结构、`info/exclude` 内容）、export（HTML）→ 临时 HOME 下跑，断言产物 |
| L3 进程 | `git`/`gh`/`open`/编辑器 → mock `Command` 层，断言 argv 与环境变量（尤其 `GIT_*` 清空、`GIT_LITERAL_PATHSPECS=1`） |
| L4 端到端 | 用 `web/` 原前端打 `POST /api/workbench/*`（对应 `test_web_workbench.py` 的 14 条场景），断言前端状态而非只看 JSON |

---

## 4. 最容易写错的 5 点（含后果）

### 4.1 `tools_gate`：模型先跑、bash 后等

`checkpoint_async()` 返回的 Event 被赋给 `agent.tools_gate`（`control.py:669-671`，`finally` 里清空 `725`），
`tool_bash` 入口 `gate.wait(0.2)` 循环并检查取消（`agent.py:1476-1478`）。语义是：

```
turn 开始 → 立刻 async 快照（不阻塞首字） → 模型立刻被请求
        → 模型发第一条 bash 时，若快照未完成则每 200ms 等一次 → 快照完成 → 执行命令
```

三种写错的写法及后果：

| 错误写法 | 后果 |
|---|---|
| 在 turn 开始**同步**做快照 | 首字延迟 = 全目录 `git add -A` 时间（大仓库秒级），用户以为卡死 |
| 在 bash **执行时**顺手做快照 | 第一条命令已经改过文件，快照记录的是「已被改」的状态 → undo 回到错误基线，且「本轮新增文件」判定全错 |
| 不在 `finally` 清空 `tools_gate` | 第二轮 bash 等一个已 set 的旧 Event（无害）或等一个永不 set 的（**死锁**）；取消时也不释放 |
| 用 `gate.wait(0.2)` 之外的阻塞（`wait()` 无超时） | 用户在等待期间按 Esc，取消不了；上游每 200ms 检查一次取消（`agent.py:1476-1478` 的循环） |

守护测试：§3.3 的「tools_gate 时序」一条，必须同时断言「model call 不等」与「bash 等」。

### 4.2 `cost_known` 单向 + `plain = inp - cached - written`

- `cost_known` 一旦为 false **永不恢复**（`agent.py:1353-1356`，没有任何地方置回 true）。之后即使换成有价模型，
  UI 也**完全不显示**成本段（不是显示 `$0.00`）：`ui.cost_text` 返回 `""`，状态行整段省略，导出显示 `unknown`，
  `stats` 计入 `unpriced`（规格 §7.3 的六处）。
- 累计的 `input_tokens` 是**原值（含 cached）**，定价时才 `plain = max(inp - cached - written, 0)`
  （`agent.py:772-773`）。

后果：若把累计值改成「净输入」，则 `stats` 的 `cached%` 会 >100%、导出/状态行/usage 三处数字互相矛盾；
若把 `cost_known` 做成「每次响应重新计算」，会出现「上一轮 unknown、这一轮有价」的成本跳变，`stats` 的
`unpriced` 失去意义。

`meter` 与此无关：**它不算 token/cost**（`meter.py` 全文没有任何 usage 字段），`context_share` 在 `ui.py:202-205`，
数据源是 `agent.meta`。把定价逻辑塞进 meter 会造成两套口径。

### 4.3 作者归属不是时间戳

`safe_changes()` 判定「哪些文件是这一轮改的」，用的是**turn 边界 + 跨 session 重叠检查**，不是 mtime：

1. 每个 checkpoint 必须有 `end`（turn 结束时的 commit，`finish()` 回填，`snapshots.py:192-199`）；
   缺 `end` → 返回 `None` → 上层**宁可拒绝**恢复（`280-282`、`293-294`、`304-305`）；
2. 同目录其它 session 的 checkpoint 与本轮时间窗重叠 → 抛 `AmbiguousAuthorship`（`217-223`）；
3. 本轮结束后文件又被改过（`last.end..now`）→ 拒绝并列前 10 个文件（`231-234`）。

写错的后果：

| 错误写法 | 后果 |
|---|---|
| 按文件 mtime 判断「本轮改过」 | 并行 session / 同秒写入 / `touch` 会静默把别人的改动算成本轮，undo 时删掉用户新写的文件 |
| 直接 `git checkout <commit> -- .` | 覆盖本轮之后用户的所有编辑（包括另一个窗口刚保存的） |
| 缺 `end` 时「猜一个」或用 `time` 字段代替 | 老会话（0.1 前）会把后续所有编辑当作本轮改动，一次 undo 回到几小时前 |

守护测试：§3.3 的三条「拒绝」用例，断言的是**拒绝**与**文案**，不是「恢复成功」。

### 4.4 `confirm is True` 是严格布尔，GET 侧却全是字符串

Python 里 `data.get("confirm") is True`（`514`、`528`、`595`、`634`、`639`、`660`、`673`、`676`、`704`）
**只认 JSON `true`**：`1`、`"true"`、`"1"`、`"yes"` 全部不通过。而同一份 `data` 在 GET 侧用的是字符串语义
（`data.get("pr") != "0"`、`data.get("staged") == "1"`，`369`、`398`）。

Rust 若统一写一个 `fn as_bool(v)`（`"true"`/`1`/`"1"` 都算真），后果是**二次确认被绕过**：

- `P6 purge`（永久删除会话）、`P5 cleanup`（删除工作区）、`P16 promote(move)`（移动整个工作目录）、
  `P17 discard/worktree-remove/branch-delete`（丢改动、删分支）、`P1 connection delete`（删连接）
  ——这些 destructive 操作都只靠 `confirm is True` 把关。
- 同时 `P4 restore` 的 `confirm` 是**字符串等于 id**（`465`、`477`），不是 bool。同一个字段名两种语义，
  必须按 action 分别解析，不能共用一个 `confirm: bool`。

守护测试：每个 destructive action 各加一条「`confirm: "true"` / `1` → 拒绝」的负例。

### 4.5 `workbench_state` 的逐子键 seq：last-write-wins 会吞草稿

`patch()` 对**对象值**不是整值覆盖，而是：读旧 JSON → 逐子键 `newer(key+"\x1f"+name)` → 合并 →
`json.dumps`（`56-72`）。seq 记录在 `revisions(key, client)`，判定是 `old >= seq` → 丢弃（`49-50`）。

写错的后果：

| 错误写法 | 后果 |
|---|---|
| 整值覆盖（last-write-wins） | 两个标签页各写各的 `freehand.drafts`，后写的把先写的草稿整片删掉（`56-57` 的注释就是为这个写的） |
| 用 `>` 代替 `>=` | 同 seq 重发（网络重试、`pagehide` flush 与 150ms 去抖同时触发）会重复应用，`null` 删除标记可能被复活 |
| 不区分 client 存 seq | 两个标签页共用一个计数器，A 的 seq 高就永久压制 B 的所有写入 |
| `client=""` 也写 revisions | CLI/桌面写入会污染浏览器那一路的 seq，导致浏览器下次保存被静默丢弃 |
| 把 48MB/96MB 检查放在事务外 | 超限后部分键已落盘，前端以为「保存了一半」，下次整体重发时子键合并出脏数据 |

守护测试：§3.2 的「两标签页」「乱序」「重放」「`client=""`」「事务性」五条。

### 4.6 次级坑速查（不是前五，但都会咬人）

| # | 坑 | 事实 | 后果 |
|---|---|---|---|
| G1 | GET 侧裸 `ValueError` → **500**，POST → 400 | `server.py:752-763` vs `989-992`；`workbench.py:412` 的 `int(after)` | 复刻或明确改口径；否则「参数错」返回不同状态码 |
| G2 | `freehand.seen` 被写成非 JSON 时 `GET usage` **500** | `workbench.py:324` 直接 `json.loads` | Rust 用 `unwrap_or_default()` 会把 500 变成功，掩盖脏数据 |
| G3 | `advanced` 会返回 `request_extra` | `180-183` 白名单含它，与 `351` 注释矛盾 | 改掉会破坏前端「高级设置」回显；照抄并加注释 |
| G4 | 路径必须 `resolve()` 后在 root 之下 | `workbench.py:43-49` | 只做字符串 `starts_with` 会被 `..`、symlink、Windows 大小写绕过 |
| G5 | `files`/`skills`/`workspaces` 全跳过 symlink | `workbench.py:360`、`379`、`314` | Rust `read_dir` 默认会跟链接，需 `symlink_metadata` |
| G6 | `script` 的 `command` 不允许换行 | `workbench.py:167` | 相当于「一行一条命令」的注入边界 |
| G7 | `save_scripts` 空列表 = 删除该 project 键 | `172-175` | 写成「存空列表」会让配置永久留垃圾 |
| G8 | `endpoint()` 的 http 只允许 loopback | `137-138` | 放宽会把 API key 发到明文远端 |
| G9 | `remote-add` 的 url 过 `endpoint()` 只对 https | `666-667` | scp 形态 `user@host:repo` 不过 endpoint（上游如此），别顺手加 |
| G10 | `git-diff` 的 untracked 分支**不**调 git | `399-406` | 它直接读文件加 `+`，所以 1MB 检查用的是文件大小而不是 diff 大小 |
| G11 | `parse_mcp` 的 `NAME=VALUE` 允许空 value | `149`（`item.split("=",1)[0]` 非空即可） | 要求 value 非空会让 `--env X=` 报错，与上游不同 |

---

## 5. 落地顺序与门槛

| 步 | 内容 | 门槛 |
|---|---|---|
| 1 | `fs.rs` + `process.rs` + `env.rs`（`inside/inventory/run/git/git_status/endpoint/parse_mcp/locked`） | L3：mock argv 与环境变量；`git_status` 对 rename/中文/无 upstream 三个夹具零差异 |
| 2 | `error.rs` + `params.rs` + `action.rs`（两张表 + 两个子枚举） | 计数断言 **19/18**/22/4（0.1.3 口径）；未知 action 404、未知子 op 400 |
| 3 | `state.rs`（sqlite） | §3.2 全绿，尤其事务回滚与 `BEGIN IMMEDIATE` 并发 |
| 4 | `snapshots`（在 session crate） | §3.3 全绿；L2 断言 git_dir 结构与项目仓库不被写 |
| 5 | 19 个 GET handler | §3.1 GET 表逐行；`git-summary`/`scripts` 的无 session 分支 |
| 6 | **18** 个 POST handler（0.1.3 新增 `limits-install`；0.1.4 的 `put-back` 属 server 的 session 路由，不在本表） | §3.1 POST 表；destructive 的 `confirm` 负例 |
| 7 | `gitflow` + `connections` | §3.6、§3.7；13 行决策表逐字 |
| 8 | `export` + `stats` + `mcp` + `meter` | §3.4、§3.5、§3.8；L4 用原前端回放 `test_web_workbench.py` 的 14 条场景 |

与 `docs/05-plan.md` 的 M8 对应：第 1–7 步即 M8 主体，第 8 步中的 `mcp`/`meter` 分别落 M4/M3，`stats` 落 M4。
**M8 的验收口径以本文 §0.1 为准**（0.1.3：19 个 GET + 18 个 POST action 在 workbench，另 2 条 POST 属 server；按旧"全站 POST"算法是 18+2=20），否则「19 条全绿」这句话没法复现。

---

附：本文件为只读调研产物，未修改 `E:\Agent\FreeHand` 下任何源码，也未在 `freehand-rs` 里创建源码文件。
