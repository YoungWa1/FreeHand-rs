# 上游更新时如何调研（已实施：当前基准 0.2.0）

> **2026-12-27 更新：`UPSTREAM.lock` 已升到 **0.2.0**（57 文件 / 27,297 行 / tree `324c0af9…`，`vendor/freehand-0.2.0`）；0.2.0 的差异报告与逐文件清单见 `docs/audit/upstream-update-0.2.0.md`、`docs/18` L-124、台账 `docs/07` 333。**
>
> **2026-12-23 更新：桌面壳已由 Tauri 迁移为 **Electron + TypeScript**（`desktop/src/*.ts`），`UPSTREAM.lock` 仍钉 0.1.6；下文涉及 `desktop/src-tauri`、`tauri.conf.json` 的条目为历史记录，现行桌面校验见 `docs/25` §6 与 `docs/26` §5。**

> 状态：`UPSTREAM.lock` 已落地；现行门禁为 `cargo test -p freehand-gates --test gates repository_static_checks_pass` / `cargo test -p freehand-gates --test gates acceptance_gate_passes` / `cargo run -p freehand-gates -- guard`（原 Python 工具 2026-12-18 归档，`docs/18` L-87）。2026-12-07 按本文纪律把基准从 0.1.1 升到 0.1.3，2026-12-11 升到 0.1.5，**2026-12-21 当前基准为 0.1.6（51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d…`）**；升级记录见 §7.38。本文保留早期“做不到”的记录作为历史，**以 §7 的当前结论为准**。

## 0. 现状（不好听但真实；0.1.1 时代的历史记录，见 §6/§7 的当前状态）

| 能力 | 现状 |
|---|---|
| 上游是否有 git 历史 | **没有**。`E:\Agent\FreeHand` 是源码快照（早先 `.git` 损坏后被删除），所以我**无法 diff** |
| 是否有锚点文件 | **没有** `UPSTREAM.lock`；只有零散文档写着 `0.1.1` 与审计报告里提到的 `b185820` |
| 是否自动监测上游 | **没有**。没有任何 CI、定时任务或脚本盯着上游仓库 |
| 唯一能发现语义漂移的机制 | `tools/gen_fixtures.py --check` —— 夹具由上游实跑生成，上游行为变了它就会失败。但**只覆盖已生成夹具的那些契约** |

换句话说：**今天如果上游发布 0.2.0，我不会知道。** 除非有人告诉我，或者我自己重新克隆上游跑一遍夹具。

## 1. 如果被要求调研更新，我会怎么做（四层）

### L1 机械信号（先跑，成本最低）

```powershell
& .venv\Scripts\python.exe tools\gen_fixtures.py --check   # 上游行为是否变了
& .venv\Scripts\python.exe tools\selfcheck.py --strict      # 文档行号/符号是否漂移
cargo test --workspace --exclude freehand-desktop           # 我们这边是否还绿
```

- `--check` 失败 → 说明**模型可见字节**（请求体、流事件、transcript、状态行、定价、tool_specs）变了，这是硬信号，必须处理；
- `selfcheck` 的 `source-ref` 会报"符号不在 ±80 行"，说明文档行号腐烂。

### L2 差异调研（需要先恢复上游 git）

现在做不到，因为快照没有历史。要恢复：

1. 重新 `git clone https://github.com/microsoft/FreeHand`；
2. 找到我们快照对应的 commit（按 `__version__` + 文件哈希比对，或按审计记录的 `b185820`）；
3. `git diff <锚点>..<新版>`，按模块归类：`runtime/providers.py`、`runtime/agent.py`、`session.py`、`server.py`、`cli.py`、`ui.py`、`tui.py`……

### L3 语义影响评估（按"是否模型可见"分类）

| 变更类型 | 影响 | 处理 |
|---|---|---|
| 请求体字段/顺序、流事件、transcript 形状、状态行、错误文案 | **破坏逐字节对账** | 必须复刻；夹具重生成；相关 `A-*` 重新勾 |
| 新增 provider / 命令 / 路由 / 配置键 | 范围扩大 | 作为新需求进 `10`，评估是否本次做 |
| 内部重构（函数拆分、命名、性能） | 不改变可见内容 | 只需更新文档行号锚点 |
| Bug 修复 | 看是否改变可见输出 | 改成"复刻新行为"，台账记一条 |

### L4 决策与台账

每条变更走一遍：**复刻 / 修复 / 推迟**，写进 `docs/07-reconciliation.md`，同步 `10` 的要求与 `11` 的验收编号。这是唯一能防止"改了代码但文档还写着旧行为"的做法。

## 2. 做不到的部分（不能装作能做；历史判断，部分已由 §6 的机制缓解）

1. **新功能不可见**：夹具只记录"已存在的契约"，上游新增一个 provider 或一条路由，`--check` 不会报错。只有读 diff 才能发现。
2. **发布说明没人读**：我没有订阅 upstream release / issues 的机制。审计报告里引用的 issue #9/#11/#15/#19/#24 全靠人工翻。
3. **行号会腐烂**：上游一改，文档里 1,600 多处 `file.py:line` 大面积失效。`selfcheck` 只能报告漂移，**建议**的"符号锚定 + 自动重定位"尚未实现。
4. **没有回归保护**：如果上游行为和我们的夹具同时被改（例如上游改了自己的 JSON 拼写，而夹具被重新生成），`--check` 会显示"通过"，但它的含义已经变了。

## 3. 建议的机制（历史提案；`UPSTREAM.lock` 已落地，其余仍待讨论）

| 项 | 内容 | 成本 |
|---|---|---|
| `UPSTREAM.lock` | 记录 commit、版本、抓取日期、`src/freehand` 的树哈希 | 半小时 |
| `tools/upstream.py check` | 克隆/拉取上游，比对 `UPSTREAM.lock`，输出"是否有变化" | 半天 |
| `tools/upstream.py report` | 按模块归类 diff，标出"触及模型可见字节"的文件，产出待评估清单 | 1–2 天 |
| `tools/reanchor.py` | 行号失效时按符号重新定位并批量更新文档 | **已实现（2026-12-09）**：`report` 默认只读、`--check` 供 CI、`--write` 就地改数字；只改"引用的符号在文件中唯一"的条目，歧义只报告不猜。2026-12-09 实跑：1644 处中 642 ok / **229 drift**（与 `selfcheck` 的 note 数一致）/ 166 ambiguous。**`--write` 尚未执行**，批量改写需先人工抽检 |
| CI / 定时 | 每周跑 `--check` + `selfcheck`，异常即报 | 取决于运行环境 |

## 4. 一个顺理成章的用法

"读上游 diff、按模块分类、判断是否影响模型可见字节、产出待评估清单" —— 这件事本身非常适合交给 **FreeHand 自己**跑：给它 diff 与 `docs/02-*` 的契约清单，让它产出分类报告。审计已经证明它能做这类工作（3 路并行、带 `file:line` 的报告）。

需要讨论的点：**要不要把上游跟踪做成这套仓库的一部分**，还是继续"有人提就人工调研"。前者需要上面第 3 节的工作量，后者就是现在这样。

## 5. 人工提供上游快照（当前工作方式）

约定：需求方**不定时**把上游源码下载回来，我据此调研。为了让"放进来就能研究"，固定如下路径与流程。

### 5.1 放哪里

```
E:\Agent\upstream\FreeHand-<版本或日期>\
    src\freehand\...
    pyproject.toml
```

- 目录名带版本/日期，便于多次对比（例如 `FreeHand-0.2.0`、`FreeHand-20261210`）；
- **不要覆盖** `E:\Agent\FreeHand` —— 那是当前移植的基准快照，覆盖会让所有对账失去参照；
- 若拿到的是 zip，解压到上述目录即可，不需要 git。

### 5.2 我拿到后会做什么

```powershell
# 1. 变更清单：哪些文件动了、哪些触及模型可见契约、哪些文档受影响
& .venv\Scripts\python.exe tools\upstream_diff.py --base E:\Agent\FreeHand --new E:\Agent\upstream\FreeHand-0.2.0

# 2. 语义验证：夹具由上游实跑生成，行为变了它会失败
& .venv\Scripts\python.exe tools\gen_fixtures.py --check

# 3. 文档锚点漂移
& .venv\Scripts\python.exe tools\selfcheck.py --strict
```

`upstream_diff.py` 的输出已经把变更分成两类：

| 类别 | 含义 | 处理 |
|---|---|---|
| **触及模型可见契约** | `providers.py`/`agent.py`/`session.py`/`server.py`/`cli.py`/`ui.py`/`compaction.py`/`calltrace.py`/`meters.py`/`harbor.py` 等 | 会让验收对账失效，必须逐条处理并重生成夹具 |
| 其余 | 内部重构、注释、无关模块 | 只需更新文档里的 `file.py:line` 锚点 |

### 5.3 之后

每条变更在 `docs/07-reconciliation.md` 记一条判定（**复刻 / 修复 / 推迟**），并同步 `docs/10` 的要求与 `docs/11` 的验收编号。若上游版本跨得大，可考虑把 `E:\Agent\FreeHand` 整体升级到新快照 —— 那是**一次重大决策**，需要先跑完全部夹具与对账，确认哪些 `A-*` 会失效。

### 5.4 仍然缺的

即便有了这条人工通道，以下仍需人工判断，脚本给不出答案：

- 上游**新增**的 provider / 命令 / 路由：不在夹具里，只能读 diff 发现；
- 上游是否把某个我们"为对齐而复刻"的已知 bug 修掉了 —— 这会让"复刻"变成"应改为跟随"；
- 判据本身的语义变化（例如它改了 `A-M3-04` 那种归一化口径）。

## 6. 把"上游会变"变成主动约束（2026-12-04 起）

前面几节讲的是"上游变了怎么调研"。重构本身更该有的意识是：**让上游变化在伤害你之前先报警**。已落地的两条：

### 6.1 基准锚点 `UPSTREAM.lock`

`tools/upstream_lock.py` 对 `E:\Agent\FreeHand\src\freehand` 全部 `.py` 取指纹（逐文件 sha256 + 总树哈希），写入 `UPSTREAM.lock`。当时的值（历史）：

```
version 0.1.1 · 40 files · 18,428 lines · tree ac16b3f14522d2ff
```

**当前锁值（2026-12-07）**：

```
version 0.1.3 · 45 files · 20,558 lines · tree 2bb5b71bdec8dec6 · captured 2026-12-07
```

**为什么需要它**：夹具由这份源码实跑生成、文档引用它的行号、验收结论也是在它上面得出的。如果它被**悄悄**改动（比如为了修测试直接改上游、或某人把新版覆盖进来），所有这些东西会一起失去意义，**却没有任何东西会失败**。

校验：

```powershell
& .venv\Scripts\python.exe tools\upstream_lock.py --verify
```

漂移时的输出（用副本实测）：

```
baseline CHANGED since it was pinned:
  locked: 0.1.1 40 files ac16b3f14522d2ff
  now:    0.1.1 40 files 8359b1f804e827c5
  changed: runtime/providers.py
Every fixture, doc line reference and acceptance result assumed the locked state.
```

### 6.2 它已接进 `selfcheck.py`

`selfcheck --strict` 现在会重算树哈希并与锁比对，不一致直接算 problem。也就是说**基准被改动这件事，提交前就会挡住**。

### 6.3 由此产生的两条纪律

1. **不许为了"让测试过"改上游**。改上游等于改基准：必须同时重生成夹具、重跑全部对账、在台账记一条——否则就是自欺。
2. **升级基准是一次正式动作**，不是覆盖文件：先用 `tools/upstream_diff.py` 出变更清单 → 跑 `gen_fixtures --check` 看语义变化 → 逐条决策 → 再更新 `UPSTREAM.lock` 并记录新版本。

3. **逐条复核 [18-implementation-differences.md](18-implementation-differences.md)**：那张表登记的是"同一行为、Rust 与 Python 写法不同"的点（子进程创建标志、SDK 拼出的 URL、两次运行入口、注入路径、锁语义等）。升级时若不知道某段怪代码是语言约束，就会把它当缺陷改坏；反之把真正的行为差异当成实现差异放过，等价性就无从谈起。上游对应行为变了 → 改代码并更新该条；只是行号/位置变了 → 只更新该条引用。

### 6.4 仍未被覆盖的

- 上游**新增**功能（新 provider / 命令 / 路由）不在夹具里，锁也看不出"新增了一个文件"以外的东西 —— 仍需读 diff；
- 锁只能证明"基准没变"，不能证明"我们对它的理解是对的"；
- 文档里 1600 多处 `file.py:line` 在基准升级后会大面积失效，`selfcheck` 的 `source-ref` 能报告漂移（2026-12-07 实测 1,641 处中 **223 处**超出 ±80 行），但**自动重锚定尚未实现**。

---

## 7. 2026-12-07：正式升级到 0.1.3（基准已切；Rust 已按 0.1.3 语义移植到当前 HEAD，等价未证明）

需求方确认上游已发布 **v0.1.3**。按 §6.3 的纪律执行：

| 步骤 | 结果 |
|---|---|
| 抓取/归档 | `E:\Agent\freehand-v0.1.3.zip`（GitHub v0.1.3，`__version__ = "0.1.3"`）解包到规范路径 `E:\Agent\FreeHand`；旧 0.1.1 快照完整归档到 `E:\Agent\upstream\FreeHand-0.1.1`，未删除。另有只读副本 `E:\Agent\upstream-v0.1.3\FreeHand-0.1.3` 用于核对"原样上游" |
| 变更清单 | `tools/upstream_diff.py --base E:\Agent\upstream\FreeHand-0.1.1 --new E:\Agent\FreeHand`：**新增 5 / 删除 1 / 修改 21** |
| 模型可见文件 | `cli.py`、`runtime/agent.py`、`runtime/compaction.py`、`runtime/providers.py`、`server.py`、`session.py`、`ui.py` 共 7 个；全部需要逐条复刻与重新验收 |
| 新增模块 | `copilot_bridge.py`、`html_preview.py`、`limits.py`、`modelmetadata.py`、`runtime/copilot.py`；原始 v0.1.3 删除 `runtime/wincompat.py`（本地补丁已恢复） |
| 补丁重应用 | Windows 兼容层（`runtime/wincompat.py` 恢复 + `cli.py` 去 Windows 拒绝守卫 + `agent.py`/`inputs.py`/`mcp.py`/`daemon.py` 走兼容层 + `session.py` 的 `trash` fcntl 保护）、`session.py` 的 `opencode-go` 预设、`providers.py` 给 `opencode.ai` 加 `x-opencode-session`；UA 项上游已自带，按"上游已修"处理。详见 `docs/13-upstream-patches.md` §5 |
| 重锁 | `UPSTREAM.lock`：0.1.3 / **45 文件 / 20,558 行** / tree `2bb5b71bdec8dec6`，captured 2026-12-07；2026-12-07 实跑 `selfcheck --strict` 报 `baseline matches the lock (0.1.3, 45 files)` |
| 夹具 | `tools/gen_fixtures.py` 重生成 **12 份 / 62,968 字节**（另有 1 份不由生成器管理的 `harbor_cost.json`）；`version.json = 0.1.3`、`long_context_above.json = 272000`、`default_config.json` 的 `config` **34 键 / `_doc` 32 条**（新增 `service_tier`，`auth` 增加 `google`，`max_turns` 文案改变）；`tools/acceptance.py` 的 `_doc` 判据从 31 改为 32 |
| 前端 | `crates/freehand-server/web/` 的 24 个文件从 0.1.3 同步并重建 `MANIFEST.json`；`selfcheck` 报 `24 vendored frontend files match the manifest` |
| 验收工具（2026-12-07 实跑；2026-12-08 复跑见 §7.2 第 7 条） | `python tools/acceptance.py --strict` 退出 0：**69 auto-pass / 0 auto-fail / 47 manual / 3 unknown**（合计 119 条），`strict: PASS`。`auto-pass` 仅是机械判定，不等于完整 `cargo test`，manual/unknown 的理由逐条写在输出中 |
| 文档锚点 | `python tools/selfcheck.py --strict` 退出 0、`no problems found`；note 显示 **1,641 处 `source-ref` 中 223 处**符号超出 ±80 行（0.1.1 基准时为 139 处）。`no problems found` 只表示脚本未把漂移当失败——**本套文档的 `file.py:line` 目前不可信，请按函数名定位** |

**Rust 侧已改（2026-12-07 常量层）**：`freehand-core::VERSION` → 0.1.3；`DEFAULT_CONFIG` 增加 `service_tier: null` 与对应 `_doc`，改写 `auth` / `max_turns` 文案；测试中的版本字面量同步为 0.1.3。**2026-12-08 之后已提交的移植见 §7.3（本句保留为当时的快照）。**

### 7.1 parity 台架重录（2026-12-07）

- 用例已补齐并重录基准：`cli` 15 + `http` 34 + `session` 5 + `fuzz` 40 = **93 条**（`parity/cases/*.json` 与 `parity/baselines/`）。
- 重录后自检 **63/93 通过**；其余 30 条正在由源码侧修复，**不得记为已通过**。
- 失败集中在：`CLI` 的版本、`help --fork-session`、`doctor`/`check`、状态行单位 K 与 `replied-done`、未知命令 exit 2；`HTTP` 的 build 标识、`state.connection`、credentials 25 vs 18（旧记录；按 `docs/13` §2 的现行口径应为 **25 vs 24**，实际以 parity-run 复跑为准）、model icon 头顺序、`history/chars`、session models 502、`connection_name`、`state.account`、agent message title。
- **口径冲突（已解决）**：0.1.4 重录后台架已改 Bearer/UTF-8，基线锚定 `UPSTREAM.lock` 0.1.4；124/124（0 fail / 0 drift），见 `parity/reports/parity-0.1.4-2026-12-09.json`。

### 7.2 未闭合项（不能称为 0.1.3 等价）

1. **CLI 已收口并提交**（`a47cfc1`：14 命令参数面（0.1.4 为 15，含 `acp`）、live check、sessions/web/gc、fork、usercommands、mcp `_daemon`），但仍有 `four_entry_smoke`/`web_command` 的环境受限失败（桌面窗口、后台 daemon 生命周期），未归零；
2. **Copilot 已接线，Vertex/Bedrock/Azure 仍只到预设层**：`freehand-core::copilot` 传输层（`18a7258`）、`Provider::Copilot`（`a38f29a`）、agent 发送/取消/凭据（`5438b56`）、CLI/Server/Session 用户面（`b8b9cef`：login/logout/status、settings credentials/sign-in、models/check）已提交；本机无 Copilot SDK/凭据，真实登录未验证（用同协议 fake adapter 进程端到端验证）。Vertex 的 Google gcloud 登录、Bedrock/Azure 的 provider/auth 逻辑仍只有预设表；
3. **构建/测试**：2026-12-08 已能构建 release（`freehand.exe --version = 0.1.3`，构建用时 3m35s）；全量 `cargo test -j1 --workspace --exclude freehand-desktop` 实跑 **1394 passed / 51 failed / 5 ignored**，失败集中在沙箱禁止 bash 子进程（`0xC0000142`）、python piped stdio、以及 export/mcp 的既有环境项——**不能声称 `cargo test` 全绿**，需在非沙箱/完全权限环境复跑确认；
4. **0.1.3 安装包已产出**：`dist/installer/FreeHand_0.1.3_x64-setup.exe`（10,514,873 B，SHA256 `e930485d…f7071d`，zlib、per-user 安装）；静默安装后 `freehand.exe --version = freehand 0.1.3`、文件齐全；静默卸载后仅残留 `uninstall.exe`（沙箱删除限制，需完全权限复测）。版本号全链路已同步上游 0.1.3（含 Cargo.lock 的 desktop 条目与打包脚本默认不递增）；
5. **parity 台架已全绿（124/124，0 fail / 0 drift）**：2026-12-08 20:00 实跑，上游锁 0.1.3 + 本仓库 release `freehand 0.1.3`；用例从 94 扩到 124（`cli 39 / http 40 / session 5 / fuzz 40`），台架修了 help 解析、embed Python 启动、git 仓库隔离、宿主产物归一化（build 指纹、pid、崩溃码、MCP 命令形态、doctor 运行时行等）；`cli-check`（真实联网）与 `cli-headless-bash`（沙箱阻断 Git Bash、崩溃文本非确定）已退役并写入 NOTES。**注意**：parity 是「登记输入上的可观测结果一致」，不等于全部上游行为等价（见 docs/17 的限度）；
6. **手工验收与 `A-M9-06`**：`A-M9-06` 已按需求方 2026-12-09 的决定从"WSL2 基线对账"改为 **Windows 原生对账**（证据 = Windows 上跑出的 parity 报告，见 §7.4）；其余手工验收项仍是 `docs/11` 的 47 条 manual + 3 条 unknown；
7. **验收工具**：`tools/acceptance.py --strict`（2026-12-08 实跑）已恢复 **69 auto-pass / 0 auto-fail / 47 manual / 3 unknown，`strict: PASS`**（`A-M4-02` 判据已更新为 0.1.3 的真删测试，`A-M8-01` 已改为 19/18）；
8. **文档 `file.py:line` 锚点大面积漂移**（2026-12-08 实跑 1,644 处中 **229 处** note；2026-12-07 为 223 处），自动重锚定未实现；本次只同步口径段落，**受影响处的行号一律以函数名为准**。

### 7.3 2026-12-08：Rust 按 0.1.3 语义移植并提交

以下以提交事实为准（`git log`：`2ed0a07`、`2357f8b`、`dd363d8`、`9d76aa2`、`81dafe3`、`1f69a14`、`e7edcbd`、`b5d3f65`）：

| 模块 | 已提交内容 | 证据 |
|---|---|---|
| core | `modelmetadata`（bundled snapshot + 生成的期望） | `2ed0a07` |
| providers P0 | UA `freehand/<VERSION>`、`service_tier`、tool content、images、effort、materialize；A 类补丁（`x-opencode-session`、`opencode-go`、`/inference/go/openai/v1`）保留 | `2357f8b`、`transport.rs:47/380-381`、`send.rs:339` |
| agent P0 | per-run `max_turns`、transcript-edit 拒绝分级、image rejection 恢复 | `dd363d8` |
| session | 0.1.3 存储语义、presets、派生 model/service helpers | `9d76aa2` |
| workbench | `limits`、`model-metadata`、`limits-install`；action 表 **19 GET / 18 POST** | `81dafe3`、`workbench/mod.rs:123`、`workbench/post.rs:54-76`、`tests/workbench_get.rs:174`、`tests/workbench_post.rs:255-256` |
| server | 路由、state/settings/models、文件预览、MCP guard、HTML 预览 | `1f69a14`、`server/src/html_preview.rs` |
| TUI | 模型自带 effort 档位与切换收敛 | `e7edcbd` |

**结论（2026-12-08 20:00）**：**基准 0.1.3 已落地；Rust 侧核心模块与 Copilot 用户面已按 0.1.3 移植并提交（HEAD `b8b9cef` 起）；release 可构建且 `freehand.exe --version = 0.1.3`；0.1.3 安装包已产出并做过静默安装验证；parity 台架 124/124 全绿（0 fail / 0 drift）。** 仍不能声称“0.1.3 全量等价”：Vertex gcloud 登录/ Bedrock/Azure provider 逻辑未移植；全量 `cargo test` 的 51 条沙箱环境失败尚未在非沙箱/完全权限环境复跑；WSL2 零回归与桌面窗口/指针类手工验收未做。

### 7.4 2026-12-09：托管服务收口、命令窗口缺陷修复、实现差异登记

本轮按 §6.3 与 docs/10 §14.3 的下一步推进，**基准未变**（`UPSTREAM.lock` 是 0.1.4 / 47 文件 / tree `11401dfd44a2bf5d…`）。

| 项 | 内容 | 证据 |
|---|---|---|
| Vertex / Bedrock / Azure / Foundry | 登录（`--region`/`--resource`/`--deployment`、`AWS_REGION`/`AWS_DEFAULT_REGION` 优先、区域与资源名校验）、`service_of` 的 host 精确匹配、`current_service` 对 Azure 地址的判定、Anthropic 的 SDK 路径（`/v1/messages?beta=true`）与模型列表路径（`/v1/models?limit=1000`）均按上游 0.1.3 实现 | `crates/freehand-cli/src/auth.rs`、`crates/freehand-session/src/presets.rs`、`crates/freehand-providers/src/{provider,send}.rs`、`tests/{bedrock_azure,credentials,derived,settings_routes}.rs` |
| 页面连接面板 | `connections` action 输出上游结构：六个托管服务的 `places`/`address`/`deployment`/`signin`、`copilot` 预设（五个内置行 + 23 个服务行）、`items[].models`；保存时校验未填充地址、Copilot 不收 key、Vertex 的 Claude 地址、`models` 操作与 `check_required` | `crates/freehand-workbench/src/workbench/{get,post}.rs`、`tests/workbench_{get,post}.rs` |
| 运行命令弹控制台窗口（用户需求） | 根因：`Command::creation_flags` 是**赋值**，`bash.rs` 先设 `CREATE_NO_WINDOW` 再设 `CREATE_NEW_PROCESS_GROUP`，后者覆盖前者，每条命令弹一个 Git Bash 控制台窗口；`mcp.rs` 同型缺陷。修复：合并为一次 `CREATE_NO_WINDOW \| CREATE_NEW_PROCESS_GROUP`，并补齐 `icacls`/`cmd start`/`update`/剪贴板漏网站点；`tools/selfcheck.py` 新增 `console-window` 防回归 | `crates/freehand-agent/src/bash.rs`、`crates/freehand-workbench/src/mcp.rs`、`crates/freehand-cli/src/{auth,oauth,update}.rs`、`crates/freehand-tui/src/clipboard.rs`、`tools/selfcheck.py` |
| 实现差异登记（新文档） | Rust 与 Python "同一行为、不同写法"的点独立成表（L-1…L-11），每条给"上游升级时怎么复核"；升级纪律已接进 §6.3 与 `AGENTS.md` | `docs/18-implementation-differences.md` |
| 测试隔离 | `Hub::make_controller` 现在把注入的 `settings_path` 交给 `Controller`（此前只注入 home），否则测试会读到机器上的 `config.json`，`session_titles` 让 web turn 多出一次标题调用 | `crates/freehand-server/src/{hub,control}.rs`、`tests/turn_engine.rs` |

**实跑（2026-12-09，完全权限、默认并行）**：**全量 `cargo test --workspace --exclude freehand-desktop` = 104 target / 1567 passed / 0 failed / 5 ignored**；**parity 124/124（0 fail / 0 drift）**，报告 `parity/reports/parity-0.1.3-2026-12-09.json`；`tools/acceptance.py --strict` = **70 auto-pass / 0 auto-fail / 46 manual / 3 unknown**（`A-M9-06` 已按 Windows 口径 auto-pass）；**0.1.3 安装包已用当前代码重出**（`dist/installer/FreeHand_0.1.3_x64-setup.exe`，SHA256 `6d11ea0a…`）。本轮修掉两个真实缺口：journal `transcript_edit` 的 `viewed` 未接线（parity 发现），以及全量并行下三个测试侧阻塞（GBK 读回、全局剪贴板并发、`ConnectionReset`）。**仍未闭合**：安装/卸载与桌面窗口/指针类手工验收（`docs/11` 的 46 条 manual + 3 unknown）。技术债 `routes_settings.rs` 的本地服务表已在 2026-12-09 统一到 `presets::SERVICES`。

### 7.5 2026-12-09：验收口径变更——「WSL2 零回归」改为 **Windows 原生**

需求方决定：本项目目标平台是 Windows 原生（上游在 `win32` 直接 `return 2`），因此 **`A-M9-06` 不再要求 WSL2 发行版**，改判"**Windows 上 L1–L4 与上游零差异**"：

- 上游侧 = `docs/13` 的 wincompat 补丁版 Python，锁在 `UPSTREAM.lock` 0.1.3；
- 本端口侧 = Windows 上构建的 `freehand.exe`；
- 证据 = `parity/reports/` 最新全量报告：`fail=0 / baseline_drift=0`、四套件（cli/http/session/fuzz）齐全；
- 判定 = `tools/acceptance/m9.py` 的 `_windows_zero_regression` 机械读取报告：缺失 → `manual`，不绿 → `auto-fail`，全绿 → `auto-pass`（runtime 档）。

同步改动：`docs/11` §3/§5.10、`docs/10` R-M9-07 与 §13/§14.2/§14.3、`docs/05` 的 R-M9 段、`docs/12` 的 P0-BE-05、`docs/01` 的夹具环境说明、`tools/acceptance/m9.py` 与 `tools/acceptance.py` 的注释。WSL2/Linux 的剩余用途只有两个：理解上游原始（POSIX）行为、生成/复核夹具。

### 7.7 2026-12-09：本机构建环境的 Low 完整性标签（已绕开，可复核）

**症状**：`cargo test` 里所有**真跑子进程**的用例失败，且链接器报 `LNK1104`：

| 用例 | 失败文本 |
|---|---|
| `terminal_routes::closing_a_terminal_removes_it_and_its_process_tree` | `PING.EXE still runs` |
| `tools_gate`（3 条） | 命令从未被执行 |
| `freehand-agent` 的 copilot 两条 + `copilot_provider` | `The Copilot adapter stopped` |
| `windows_process_tree`（2 条） | `gc.txt=None`（python 孙进程没写文件） |
| `freehand-workbench::mcp`（3 条） | `PermissionError: [Errno 13] … log.jsonl` |
| `four_entry_smoke::m7_startup_…` | `/api/models` 20s 内没回答 |

**根因（icacls 实测）**：`E:\Agent` 整棵树带 `Mandatory Label\Low Mandatory Level:(OI)(CI)(NW)`，继承给 `target` 与工具链下的每个 exe。这些 exe 以 **Low IL** 运行（`cmd.exe` 在 System32、是 Medium，所以同一条写命令它反而成功），于是：写不了 Medium 的 `%TEMP%`（`LNK1104`、Python `PermissionError`）、MSYS 的 bash 建不了 `\BaseNamedObjects`（`0xC0000022`）、写不了 Medium 的 `CARGO_TARGET_DIR`（`os error 5`）。改标签需要管理员，本机非管理员（目录级与文件级 `icacls /setintegritylevel` 都是 `Access denied`）。

**修复（不装软件、不改系统、不需管理员）**：

| 项 | 做法 |
|---|---|
| Rust 工具链 | 复制到 Medium 树：`%LOCALAPPDATA%\rust-env\{cargo-home,rustup}`（内容与 `E:\Agent\.cargo-home`、`.rustup` 一致） |
| Python / NSIS | 复制到 `%LOCALAPPDATA%\runtime-medium\{py-embed,py-embed-parity,nsis-3.13}` |
| 构建产物 | `CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target` |
| 临时目录 | 反用 Low 目录 `E:\Agent\.tmp-build`（Low 与 Medium 进程都可写） |
| 一个入口 | `env.ps1` 统一发现并打印；`build.ps1`、`build-desktop.ps1`、`package-exe.ps1` 自动引用它（release/bundle 候选路径都认 `CARGO_TARGET_DIR`） |

**为什么“时好时坏”**：旧 `target` 里残留的 exe 一旦被 cargo 重新链接就带上 Low 标签；曾经一次全绿是还没重链的旧产物。不是代码回归。

**顺带修的产品缺陷**：`/api/models` 的 Chat 发现（`chat_discovery`）原本没有超时，服务不可达时会把首帧请求挂到客户端超时（实测 20s+）；现在与 `models_now` 同样 6s 预算，超时回退目录。

**验证**：上述用例全部通过；全量 `cargo test --workspace --exclude freehand-desktop` 在 Medium 环境复跑结果见 `docs/10` §14.3。

**换机/复核**：`icacls <repo> | findstr Mandatory`。若为 Low IL，按上表复制工具链到 Medium 树；若将来有管理员权限，`icacls E:\Agent /setintegritylevel (OI)(CI)Medium /T` 可一次性修好，`env.ps1` 会自动回落到 `E:\Agent` 下的原件。

### 7.8 2026-12-09：新会话“没有模型”（模型列表 502，已修）

**用户报告**：“新开会话，根本没模型，我配置的模型怎么用不了”。

**复现**：用安装版的真实 `config.json`/`auth.json` 起本地服务，同一个会话：

| 路由 | 结果 |
|---|---|
| `GET /api/models`（未开始会话）× 目录 | 200，列表来自目录 |
| `GET /api/sessions/{sid}/models`（已开会话） | **502 `discovery_network`** |
| 同一 `api_base` + key 直连 | 200，能列出模型 |

**根因**：`local_discovery`（`routes_settings.rs`）是移植时的占位实现——注释写着 *“this build performs no per-service request”*，对 Chat provider 一律 `Err(DiscoveryFailure::network())`。而上游 `ui._fetch_models`（`ui.py:3053-3057`）的 Chat 分支真的调 `auth.list_models(key, api_base)` 并返回列表。结果：**每个新 Chat 会话的模型选择器都是空的**，即使目录里/配置里都有模型；页面只能看到 502。

**修复**：Chat 分支真正请求——`discover_openai_compatible_models`（原先只给 `/api/models` 用）在 6s 预算内执行，成功返回列表；失败按 `connections.discovery_error` 的映射分类（`from_status`：401 unauthorized、403 forbidden、404/405 unsupported、408/504 timeout、其余 http；连接失败 network、超时 timeout），不再是统一 network。`/api/models` 的“未开始会话用目录”行为保持不变。

**验证**：真实配置 → `GET /api/sessions/{sid}/models` 由 502 变为 **200 / 37 个模型 / current=deepseek-v4.1-flash**；新增单测 `chat_discovery_reads_both_shapes_and_classifies_rejections`（本地 mock HTTP，覆盖 `data`/`models` 两种响应形状、401→unauthorized、关闭端口→network），不依赖外网。

**仍存在的简化（已登记 docs/18 L-14）**：Chat 以外的发现分支（官方 Responses plan、Anthropic 有 key、gateway）目前仍返回 network 502 而不真正请求；升级上游时按 L-14 复核。

### 7.9 2026-12-09：安装包内嵌了旧后端（已修）

**现象**：用户装上 17:35 的安装包，新会话仍然 400 `openai-chat needs api_base`、模型列表为空。

**核对**：安装目录 `freehand.exe` 是 **14:28**（旧），`freehand-desktop.exe` 是 17:35（新）。

**根因**：`package-exe.ps1` 把后端路径硬编码成 `$repoRoot\target\release\freehand.exe`；台账 189 把 `CARGO_TARGET_DIR` 移到了 Medium 树，`cargo build --release` 写到 `%LOCALAPPDATA%\fh-target\release`，包却从仓库里旧的 `target\release` 取后端。

**证据**：`7z x` 解包得到 `freehand.exe = 21045248`（14:28），而新构建是 `21068288`（17:43）。

**修复与验证**：`$rustBackend` 认 `CARGO_TARGET_DIR`；重出包后解包即 `21068288`，用**包内** exe 以真实配置新建会话：`api_base`/`auth`/`api_key_env` 齐全，`/api/sessions/{id}/models` = 200/37，消息收发正常。安装包 SHA256 `88764e93…`。

**纪律**：每次出包都用 `7z l/x` 核对包内 `freehand.exe` 的大小与时间，不以“setup.exe 生成成功”为准。

### 7.10 2026-12-09：回复"最后一次性出现"（流式事件被丢弃，第一层已修）

**现象**：发消息后等待期间没有"正在回复"提示，回复整段出现。

**同条件双端对比**（同 home、同 provider/模型、同一句 hi）：上游 3.08s 起连续 `reasoning`/`text` delta（每 0.03–0.1s）；Rust 版 0 个 delta，只有 `user` → `model_call` → 静默 → `turn_end`。

**第一层根因/修复**：`control.rs::observed_event` 只放行 `model_call`/`tool_start`/`tool_end`/`retry`，丢弃整个 `("stream", …)` 类；上游 `control.py:429-438` 映射为 `text`/`reasoning`/`block_end`。已补 `stream`（三类）与 `compaction_start`/`transport_fallback`，加单测；实测事件变为 29 个（23 reasoning + 4 text + 3 block_end），结构与上游一致。

**第二层（未做，见 `docs/18` L-15）**：这些 delta 仍全部集中在 turn 结束时到达——`transport::post_json_with_config` 用 `reply.text()` 读完整个响应才解析，是伪流式；上游 urllib 逐行读、逐事件回调。要真正逐字输出需把读取层改增量（`post_stream` + `SseBuffer` + provider 解析器事件驱动），改动在 parity 覆盖的核心，需单独一轮并复跑 parity/全量。

### 7.11 2026-12-09：逐文件逐行差距审查（五域）

**做法**：按 `docs/audit/README.md` 把上游 0.1.3 的 45 个 Python 文件分给五个域，逐文件对照 `crates/*`，报告落在 `docs/audit/`。结论 **1 P0 / 5 P1 / 10 P2**（去重），台账 193。

**P0**：`Hub::create` 手写复刻 `session.create` 但漏写 `prompt.md`，网页/桌面新会话的 system prompt 退化为 `"You are a coding agent."`；CLI 建的同目录会话不受影响，所以问题只在“网页里不如终端听话”时暴露。

**P1**：`gitflow.new_worktree`/`branch_name` 未移植（worktree 会话 501）；`hooks.py` 整块缺失（`pre_bash` 静默不拦截）；steer 只排队、`WsConn` 生产未接线；TUI 无 `@file`/图片路径补全；`/theme` 只存值、无 OSC 11。

**已确认不是缺口**：compaction/progress/OAuth/fork 均已接线；`FREEHAND_LOCK` 按 41/182 不实现；MCP persistent（AF_UNIX）与 harbor 集成是平台/可选差异，登记在 `docs/18` L-17。

**升级纪律补充**：以后升上游，除 `docs/18` 的 L 表外，还要重跑本审查的机械检查——上游顶层符号 → Rust 符号缺失清单、用户可见字符串缺失清单、`grep` 五类“刻意缺席”注释；三者能覆盖“模块写了但没接线”的大部分情况。

**修复结果（2026-12-09）**：P0 已修（`prompt.md` 单一来源 + server 写入）；worktree 新建、hooks、`!command` 共享
三项 P1 已修并有回归测试；过期 501 清单/注释已清理。仍剩：Responses WebSocket 生产接线（steer）、TUI `@file`
补全、`/theme`/OSC 11。新增差异登记 `docs/18` L-16…L-21。

**2026-12-09 追加（TUI 输入/主题）**：`inputs.FileIndex/InputCompleter/find_images` 与 `style` 的调色板/背景判定已按上游
移植；参考仓库只借结构，不借行为。`docs/18` 新增 L-22（regex 无 lookahead 的消费式改写）与 L-23（Rust TUI 无颜色层，
`/theme` 只能选对值）。着色层是唯一仍未闭合的 TUI 行为差异，台账 194。

### 7.12 2026-12-09：基准升级到 0.1.4（47 文件 / 21,888 行）

- `E:\Agent\FreeHand` 现为 `__version__ = "0.1.4"`：新增 `acp.py`、`acp_mcp.py`、`web/auth.js`，核心文件均有改动。
  `UPSTREAM.lock` 已重钉为 0.1.4 / 47 文件 / 21,888 行 / tree `11401dfd44a2bf5d…`。
- **旧 124/124 parity、旧夹具、旧 `file.py:line` 引用都只对 0.1.3 成立**；0.1.4 的 parity 必须重录，验收结论在重跑前为空。
- 差异与修复清单见 `docs/audit/G-upstream-0.1.4.md`；参考项目审查见 `docs/audit/F-reference.md`。
- 本轮已落地：Anthropic `joined_results`、Mistral 托管 DeepSeek effort、overflow 文案、skills
  `disable-model-invocation`、TUI 终端控制序列清洗。**未做**：ACP、ticket 鉴权、快照三方合并/冲突、
  web 资产升级、Copilot 明文存储同意、MCP alive/socket 归属等（见 G 文档优先级）。

### 7.13 2026-12-09：0.1.4 对齐与 parity 124/124

- 0.1.4 换树冲掉了本地补丁；已按 `docs/13` §6 重新应用（Windows 兼容、`opencode-go`、`x-opencode-session`、
  `os.getuid` 守护），`UPSTREAM.lock` 重钉。
- **鉴权改为 0.1.4 模型**：Bearer + `/api/ticket`（30 分钟、路径限定），静态文件在鉴权之前、Host 检查之后；
  cookie 不再读取；`/api/sessions/{sid}` 返回 `asset_ticket`；web 资产升级到 0.1.4（含 `auth.js`，25 文件）。
- **parity 台架**：客户端从 Cookie 改为 `Authorization: Bearer`，上游 stdio 强制 UTF-8；基线按 0.1.4 重录。
  **124/124 pass，0 fail / 0 drift**（`parity/reports/parity-0.1.4-2026-12-09.json`）。
- **安装包**：`dist/installer/FreeHand_0.1.4_x64-setup.exe`，10.85 MB，SHA256 `6a64c84555f463912126138ff0605515a52abffb2eb3866129901e5610daa5d7`。
- **ACP 已实现**：initialize/session/new/load/prompt/cancel 与 `session/update`，clap 命令真实可用；私有 MCP broker 未实现（`docs/18` L-24）。
- **平台 N/A / 已等价**：ACP 私有 MCP、MCP persistent/alive/socket 依赖 `fcntl`/`AF_UNIX`，上游自身在 Windows 不可用；agent `state_loaded` 与 Rust 的 `Agent::open` 两阶段设计等价（`docs/18` L-24/L-25）。
  已完成快照三方合并/冲突/`force`/`put_back`、Copilot 明文同意、MCP `_literal`、overflow 不重试。

### 7.14 2026-12-11：基准切到 0.1.5 并收口行为差异

- 当时基准为 `FreeHand-0.1.5` 快照（2026-12-21 已由 `vendor/freehand-0.1.6` 取代，见 §7.38）；`UPSTREAM.lock` 当时重钉为
  **0.1.5 / 46 文件 / 22,141 行 / tree `cee8090e57fdf417`**。`tools/upstream_lock.py` 与
  `tools/selfcheck.py` 的默认路径也指向该目录。
- 已补：关闭 compaction 时的窗口边缘 `fallback`、允许 `input[0]` 等无 `.content` 的 422 transcript-edit、
  SSE 仅 keep-alive 时的停顿检测、跨进程 session lock、OpenCode `x-opencode-session`、
  TUI 终端控制序列清洗、快照临时失败重试。
- 定向验证：`freehand-agent` lib 44、`agent_session` 16、session 锁/存储、providers 的停顿与头用例、
  TUI 清洗、workbench 快照恢复均通过；CLI/server 的持锁入口 `cargo check` 通过。
- 本机 `E:\Agent` 的 Low IL 会让部分 `bash -lc` 测试在 workspace 构建目录下以 `-1073741502` 退出；
  这是环境限制，不能据此声称当前树全量 workspace 全绿。
- 仍保留的差异：Windows 原生与 OpenCode 是用户需求下的 Rust 侧扩展；MCP persistent/alive/socket 属平台支持面；
  自绘 TUI 没有上游 mouse rich-wrap 复制选区。详见 `docs/13` §7 与 `docs/18` L-6/L-16/L-17/L-29/L-30。

### 7.15 2026-12-12：0.1.5 残余差异全量修复

- 审计见 `docs/audit/M-upstream-0.1.5-residual-2026-12-12.md`：在 `J`/`L` 的 5 个行为缺口之外，确认并修复
  **ChatGPT 登录未接入模型调用、跨 API `/model` 不转换 transcript、TUI 登录/登出缺项、连接失败文案、
  ACP 帧上限/忙锁/回放、快照嵌套仓库保护、`service_tier` 校验、终端清理与后台空闲判据**。
- 新增 `freehand-providers/src/chatgpt.rs`（token 刷新与 `auth.json` 字节）；`Agent::switch_api` /
  `switch_api_in_dir`；`Question::Text`；`Store::check_restore`；`pty::running_owned/close_owned`。
- 新增测试：`chatgpt::tests` 4 条、`a_chatgpt_login_is_a_credential_and_plan_signs`、
  `switch_api_converts_the_transcript_and_journals_the_change`、
  `advanced_accepts_service_tier_and_validates_its_name`、
  `restore_refuses_to_erase_a_nested_git_repository`；全 workspace `cargo test` 通过；
  `tools/selfcheck.py --strict` 清零。
- 保留：Harbor adapter、ACP session MCP、POSIX 权限/进程组、Anthropic SDK 错误包装（`docs/18`）。
- 安装包：`dist/installer/FreeHand_0.1.5.1_x64-setup.exe`（12,139,909 B，SHA256
  `dbf5dabfbae6efa8afc1fb5bb3610f2a8a06f2d07d7fa6680334c14f51ae5e69`），后端 release 由当前提交重建，
  不再使用 `desktop/src-tauri/binaries` 下 2026-12-08 的旧 sidecar。



### 7.16 2026-12-12：安装耗时 5 分钟以上的定位与修复

- **现象**：`FreeHand_0.1.5.1_x64-setup.exe` 双击后，复制阶段很快，但整体要 5 分钟以上才结束。
- **根因**：`desktop/src-tauri/nsis/installer.nsi` 安装段结尾的
  `${GetSize} "$INSTDIR" "/S=0K"` 会递归统计整个安装目录，用于写可选注册表值 `EstimatedSize`。安装目录
  `%LOCALAPPDATA%\FreeHand` 下还有桌面端数据 `.freehand-home`；其中
  `snapshots/<repo>/objects` 实测有 **98,330 个文件**（`find ... -type f | wc -l`），`du -sh` 对该子树 20 秒
  仍未返回。安装器于是把大部分时间花在目录遍历，而不是文件复制。
- **修复**：删除 `${GetSize}`/`IntFmt`/`WriteRegDWORD "EstimatedSize"` 三行；`EstimatedSize` 是可选值，缺省
  不影响安装、卸载和“应用和功能”里的条目。不要改成对 `$INSTDIR` 的其它全树扫描。
- **产物**：`dist/installer/FreeHand_0.1.5.2_x64-setup.exe`，12,138,865 B，SHA256
  `8350485ade575499f973add892029627360cbcdf4f5da7014293ae02cd9dc36f`。0.1.5.1 仍含旧扫描，禁用。
- **复核**：重新打包后，安装计时应回到文件复制速度；若仍慢，先查杀毒软件实时扫描，再查安装脚本是否又引入
  了对安装目录（含 `.freehand-home`）的递归操作。台账 209。


### 7.17 2026-12-12：Python 运行时深度等价修复

- 审计见 `docs/audit/N-py-parity-deep-audit-2026-12-12.md`。核心是补完 **turn 生命周期**：
  `messages.json` record、snapshot `end`、`changes` journal/事件、`_wait_snapshot`；真实会话不再出现
  “journal 0 changes、没有 messages.json、/undo 报 no recorded turn end”。
- 同时补 `tool_output` 实时输出、TUI rewind/`!`/Ctrl+G/词编辑/粘贴折叠/banner/长 turn 通知、模型列表的
  connection 保存与实时发现、`theme`/`editor_mode` 设置键、退出清理、`freehand models` 回写缓存。
- 新增端到端用例 `a_turn_records_its_message_checkpoint_end_and_changes`；全 workspace `cargo test` 通过；
  `selfcheck --strict` 无问题。
- 四项保留已补：external watcher（含单测）、OSC 11 + `CSI ?997` 动态主题、输入框 Shift 选区/Ctrl-C/X、扩展语法着色。仍非完整 pygments 词法分析器。
- 安装包：`dist/installer/FreeHand_0.1.5.7_x64-setup.exe`（12,209,850 B，SHA256
  `2912e5fe65e0e1764bf6c0a003525ec643bbbc5abe6aadd0e73b807348f13530`）。
### 7.19 2026-12-12：上游 `test_server.py` 迁移与 0.1.5.8

- `crates/freehand-server/tests/upstream_server.rs` 以同名函数迁移上游 `tests/test_server.py` **49/50** 条；剩余
  `test_the_web_command...` 属 CLI 进程生命周期，由 `crates/freehand-cli/tests/web_command.rs` 覆盖，说明见
  `docs/audit/upstream-server-test-map.md`。
- 迁移中修复：`user` 事件 `n` 统一 0 基；`context_only` 共享命令映射 `shared`；`delivered` 转成
  `user{queued:true}` 并保存图片；`unqueue` 按 queue_id/文本撤回；排队图片路径与命名；首轮/慢快照会话可见；
  失败回合不启动 follow-up；个人 shell 可被 interrupt 终止；ticket TTL 可注入。
- 验证：`upstream_server` 49 passed；`turn_engine` 20、`terminal_routes` 12、`session_routes` 23、
  `session_actions` 18、`rewind_actions` 12、server lib 31 全绿。
- 安装包：`dist/installer/FreeHand_0.1.5.8_x64-setup.exe`（12,220,208 B，SHA256
  `87a5cf453cd743725d4db00b0421c8182f148ba45942fd6710bf5f9dc08dfab0`）。
### 7.20 2026-12-12：MCP/WS/Harbor 收口与 0.1.5.9

- persistent MCP daemon：child 存活检测、idle 死亡退出、陈旧 state 重启、原子 state、Windows detached/句柄继承清理；
  新增 4 条崩溃/idle 测试。
- WS：`HTTPS_PROXY/HTTP_PROXY/ALL_PROXY/NO_PROXY`、CONNECT、IPv6 authority、Basic 认证；`ws_fallback`/`ws_socket` 全绿。
- Harbor：容器内 Rust 入口 `freehand -p ... --harbor-root` 与 `tools/harbor/run.sh`；宿主仅保留 Harbor 必需的 Python
  `BaseAgent` shim（插件 API 本身是 Python）。
- turn activity：`freehand-core/src/activity.rs::doing` 及两条测试。
- 审计缺口闭环：hooks、skill、snapshot、workbench state、transcript-edit token 估算、steering 图片顺序。
- 安装包：`dist/installer/FreeHand_0.1.5.9_x64-setup.exe`（12,218,247 B，SHA256 `0f3fecdcb42a426456d354d2fefb68e722d9aed0e94e2e8fef5939d740c86cb2`）。



### 7.18 2026-12-12：上游测试断言反查出的行为洞

- 审计见 `docs/audit/O-upstream-0.1.5-source-hole-audit-2026-12-12.md`。以 1,415 条上游测试为索引，补：
  401 刷新重试、TUI `/login` 提示、`messages.json` 的 null commit、`changes` 200 上限、watcher 初始大小、
  `!` 流式输出、ctrl+O 运行中全量、占位符内部删除、编辑器光标参数、retry 倒计时/fallback、中断不等快照、
  rewind note 形状。
- 后续又补 ACP session MCP 最小实现、persistent MCP loopback daemon、Markdown 表格/ShellMark/Waiting；仍保留 ACP 私有 broker 完整语义与 Harbor 的 Python 入口。


### 7.19 2026-12-12：上游测试驱动验收矩阵

- 实跑 `cargo test`（0 failed）、`tools/parity.py --all`（124/124，0 drift）、`tools/acceptance.py --strict`（PASS）。
- 上游 1,411 条顶层测试到 Rust 测试名的词元映射：139 direct / 446 partial / 826 none；web JS 462 与 infra 46 分离后，
  rust-core 903 条中 120 direct / 354 partial / 429 none。
- 结论：可执行证据全绿，但测试名级护栏不足；优先补 `test_server.py`、`test_tui_fixes.py`、
  `test_hardening.py`、`test_runtime.py`、`test_connections.py` 的同名/近名测试。
- 报告：`docs/audit/upstream-acceptance-matrix-2026-12-12.md`、`upstream-matrix-2026-12-12.csv`。

### 7.21 2026-12-13：安装包不带 `web/`，桌面窗口只剩 403 文案

- 现象：安装版窗口的全部内容就是 ``Open Freehand with the address `freehand web` printed; this one carries no
  sign-in.``，标题栏与菜单正常，`shell.log` 里 `page load: Started/Finished` 也都正常。
- 定位：安装目录 `%LOCALAPPDATA%\FreeHand` 里**没有 `web/`**；`.freehand-home\web.log` 写着
  `freehand-server: cannot read the page directory …\web: 系统找不到指定的路径。`。`static_files` 因此为空，
  `server.rs` 的 `fallback` 在 `/` 上匹配不到静态项，落到鉴权分支返回 **403 + `auth::GET_DENIED` 纯文本**，
  WebView 把这段纯文本当文档渲染出来。同一端口上 `GET /api/state`（Bearer）仍是 200，所以这是"API 活着、
  页面不在"，既不是白屏也不是鉴权失效。
- 根因：`installer.nsi` 只 `File` 了 shell / backend / icon；`package-exe.ps1` 从不复制
  `crates/freehand-server/web`；`tauri.conf.json` 也没有 `resources`。运行期两条查找路径都不是"安装后"能用
  的：`hub::default_web_dir()` 是 `<exe 同级>/web`，CLI 兜底 `env!("CARGO_MANIFEST_DIR")/../freehand-server/web`
  是编译期路径，只在构建机成立。
- 修复：打包脚本暂存 `crates/freehand-server/web` 到 release 目录、缺 `web\index.html` 直接失败；`installer.nsi`
  安装段加 `SetOutPath "$INSTDIR\web"` + `File /r`、卸载段 `RMDir /r "$INSTDIR\web"`；两个 `tauri.*.conf.json`
  补 `bundle.resources`（`../../crates/freehand-server/web/**/* → web/`）。
- 验证：安装版 `freehand.exe` 与 `crates/freehand-server/web` 同目录起 `freehand web --json --no-open`，
  `GET /?token=…` 从 403 变 **200 / 6,670 B `text/html`**；重打包后 release 目录里 `web/` 有 26 个文件，用新编译的
  `freehand.exe` 复跑同样 200 且 `web.log` 为空。
- 安装包：`dist/installer/FreeHand_0.1.5.10_x64-setup.exe`（12,604,420 B，SHA256
  `6155c94a0f0aeff26c89b0b6a5194c27476aa4c5e83e94e3c3214e2644f399c6`）。
- 复发判据：装完打不开页面 → 先看 `<安装目录>\web` 是否存在、`web.log` 有没有 `cannot read the page directory`。

### 7.22 2026-12-14：首评缺陷修复、模型调用差分台架与三项收口

- 来源：独立源码测评（`E:\Agent\FreeHand-rs-源码级测评-2026-12-14.md`）+ 复评（`…-修复与复评-2026-12-14.md`）。
- 修复：WS 帧按 `providers.py:402-403` 改写；`send_with_steer` 用 `select!` 让"停止"中止在途 HTTP；
  `Retry-After` 打通到 `ModelFailure`；流尾 flush；头后断流归 stream 层；`connection-models` 接上 `models_reply`；
  workbench 串行锁接线；`store_image` 改为 `max(stem)+1` + `create_new`；快照仓库补跨进程 `freehand.lock`；
  CLI 密钥输入关回显；终端进入失败恢复；SSE 监听队列有界；日志脱敏 `token=`；错误体递归上限；
  非流式 body 读错不再吞成空串；删死字段 `ModelFailure.retryable`。
- 收口三项：`open-folder` 改用 `ShellExecuteW`（`freehand_core::win::shell_open`，Windows 上不再调 `xdg-open`，
  也不再经 `cmd /c start`，因此没有 shell 再解析路径）；`web.json` 复用 `auth::restrict`，Windows 上用
  `icacls /inheritance:r` 收紧 ACL；模型发现请求加地址闸门（拒绝 link-local/元数据/未指定/多播/广播与
  `metadata.*` 主机名，解析后按 IP 判定，且不跟随重定向）。
- 证据链：新增 `tools/parity_modelcalls.py` + `crates/freehand-providers/examples/parity_stream.rs`，把上游
  `providers.iter_sse` / `read_stream` / `Chat.read_stream`（Windows 上可直接 import，win32 守卫只在 CLI 入口）
  与移植侧装配器在**同一份 SSE 字节**上差分：**44/45 一致（含 WebSocket 真实帧与 Anthropic relay），1 条已登记差异（BOM），0 条未解释**；台架当天抓到并

**门禁分级（2026-12-14）**：这套 conformance 只在 tag 与 workflow_dispatch 时跑；每次 push 的门是 fmt/clippy/全量测试 + selfcheck/acceptance（docs/17 §5.6）。
  修掉"流失败丢 code"与"流失败被渲染成 `HTTP 200: …`"两个真实缺陷（`docs/18` L-34/L-35）。
- `tools/selfcheck.py` 的 0x0C 字节修正后，抄袭门禁恢复执行（参考树缺失时输出 note，不再静默）；parity 报告
  写入 `runtimes` 与 `generated_at`。
- 门禁：`fmt` / `clippy -D warnings -D clippy::undocumented_unsafe_blocks` / `selfcheck --strict` /
  `acceptance --strict`（70 auto-pass / 0 auto-fail / 46 manual / 3 unknown）全绿；全量测试 **1,749 项 =
  1,691 passed / 51 failed / 7 ignored**，51 条全部是本机 MSYS bash 不可用（`0xC0000142`）的环境失败。

### 7.23 2026-12-14：L3 契约与错误模型（评审 #1 / #13 / #4）

**改了什么**：`ModelError` 改成 tagged enum（`Transport` / `Status` / `Stream`），`status()` 降为投影；`code` 由变体携带，删除 `stream_failure_code` 的文本反猜；`retry` 的三层预算收进 `enum Layer` + `struct RetryPolicy`；`run_turn` 的 110 行恢复 if 链抽成纯函数 `classify_recovery -> Vec<Recovery>`；新增 `tools/contract_extract.py` 与 `docs/archive/contract.draft.md`。

**为什么不算行为改变**：`display_message()`、`status()` 的 0/200 投影、`layer` 推导、恢复分支顺序与「修不出东西就落到下一分支」的语义全部逐条保留；`stream_failure_code` 的删除只去掉一条在真实数据上永远命不中的猜测（它的输入是渲染后的句子，不是 JSON）。

**上游升级时复核**：① 上游 `HTTPStatusError`/`StreamFailure`/`StreamInterrupted` 的字段是否变化；② `agent.py:1701-1766` 的恢复分支顺序；③ `agent.py:1097-1120` 的层预算与 `retry_budget_s`。

**验证**：`cargo fmt --check`、`clippy -D warnings` 绿；`cargo test --workspace --exclude freehand-desktop` 与基线同一批失败（全部为本机环境）。

### 7.24 2026-12-14：结构收敛（分层倒置、`TurnCtx`、阻塞收口、锁顺序）与文档归档

**改了什么**
1. `#32` 分层倒置：`freehand-session` 不再依赖 `freehand-agent`。会话 transcript 的读写（`TranscriptStore`、
   `save_transcript`、`Edited`、`last_good`、临时文件/硬链接）搬到 `freehand-session::transcript`；缩进 JSON
   写入器搬到 `core::jsonpy::dumps_indent`；`agent::transcript::*` 保留 re-export 以免调用点变化。
2. `TurnCtx` 内部拆成 `TurnIo`/`TurnState`/`TurnEnv`（公共签名不变），删掉 `call_model`/`compact_context` 的
   两处 `mem::take` 借还。
3. server：`spawn_blocking` 与 500 envelope 收进 `http/blocking.rs`（`io`/`run`/`mapped`）；`Hub::controller_async`
   把首触的磁盘检查 + 构造放进一个阻塞任务；`server.rs` 路由表拆成 7 组后 `merge`。
4. `core/lock.rs`：`LockKind`/`order()`/`LockTimeouts`/`acquire_ordered` + debug 逆序断言（release 不生效）。
5. tui/cli：`EventKind` 枚举统一事件名分派（wire 名不变）。
6. 文档：`#40` 第一批归档（`docs/02-runtime-{session-auth,providers}.md` → `docs/archive/`，原位存根）。

**为什么不算行为改变**：以上全部是**搬移/换口径**，可观测面没有变化——`transcript.json`/`last_good` 的字节、
写入顺序与 fsync、`meta.json` 键序、SSE 帧、错误 envelope、状态码、事件名与路由集合都逐项保留；`docs/18`
L-46..L-52 逐条记了差异与"为什么等价"。唯一新增的是 release 不生效的锁顺序诊断。

**上游升级时要复核什么（增/删/改三向）**
| 上游变化 | 复核点 |
|---|---|
| `session.py` 的写盘（`_write_json`、`save_transcript`、`last_good`、临时文件与硬链接）增删任何一步 | `session/src/transcript.rs`；`docs/18` L-47 |
| `agent.py` `run_turn` 新增/删除可变状态或注入项 | `turn.rs` 的 `TurnState`/`TurnEnv`/`TurnIo`；`docs/23` §1；`docs/18` L-48 |
| `control.py` 的 `get_session` 惰性/缓存语义、Flask 视图的同步假设 | `hub.rs::controller_async`；`docs/18` L-49 |
| 上游新增锁层或调整获取顺序 | `core/lock.rs` 的 `LockKind`/`order`；`docs/23` §9；`docs/18` L-46 |
| 上游新增/改名流式事件 | `tui/src/event_kind.rs` 的变体与 `as_str()`；`docs/18` L-50 |
| 上游改 `docs/02-*` 对应源码（`session.py`/`providers.py`） | 归档件在 `docs/archive/`，以 `vendor/freehand-<UPSTREAM.lock.version>` 原件为准；契约以 `docs/03-interfaces-*.md` 为准 |
| 上游改默认 message mode 或 busy 判定 | `control/turn.rs::send`；`docs/18` L-52 |

**验证**：`cargo fmt --check`、`clippy -D warnings -D clippy::undocumented_unsafe_blocks` 绿；
`cargo test --workspace --exclude freehand-desktop` 与基线同一批失败（本机环境）；
`selfcheck --strict` / `acceptance --strict` 通过，`parity_modelcalls.py` 44/45 + 1 登记差异 + 0 未解释。

### 7.25 2026-12-14：上游锚点健康度实测与处置口径

**做了什么**：把"上游升级跟踪"从口头机制变成可复现的测量——`python tools/upstream_lock.py`（重算
`UPSTREAM.lock`：0.1.5 / 46 文件 / 22,141 行）、`python tools/reanchor.py --check --show 400`（逐条比对
`docs/**` 里的 `*.py:行号` 与引号内符号），并把全部无法核对的条目落成清单
`docs/audit/upstream-anchor-drift-2026-12-14.md`。

**实测结果（1,500 个参考点）**

| 类别 | 数量 | 含义 |
|---|---|---|
| ok | 658 | 符号在 `vendor/freehand-0.1.5` 的该位置附近能找到 |
| ambiguous（计入 drifted） | 174 | 引号里的符号在 0.1.5 里**找不到**：文档描述的是更早的上游形态（改名/删除/移动），或引号内是普通词 |
| `reanchor.py --write` 改写 | 0 | 工具只在能唯一定位时改写，不猜 |

分布集中在 `docs/03-interfaces-{tui,cli,server}.md`（9/8/6）与 `docs/04-modules-extras.md`、`04` 系列；
根因与 `docs/02-runtime-providers.md` 文件头的自述一致：那批文档写于 0.1.1/0.1.4，行号整体后移且部分符号在
0.1.5 中已不存在。

**处置口径（本轮起）**

1. **锚点是提示，不是判据**：判据永远是 `vendor/freehand-0.1.5` 原件 + `UPSTREAM.lock` 的哈希 + `parity` 台架
   与测试。锚点找不到符号时，**不改代码也不改测试**，先按 `docs/audit/upstream-anchor-drift-2026-12-14.md`
   核对上游现状。
2. **新增/修改文档时用符号名兜底**：写 `providers.py::_iter_sse`（符号）优先于写 `providers.py:1234`（行号）；
   行号只在"该符号只出现一次且短期内不会动"时使用。
3. **上游升级时（`UPSTREAM.lock` 变化的同一提交）必须做**：
   a. `python tools/upstream_lock.py`（重钉哈希）；
   b. `python tools/reanchor.py --check --show 400` 并更新 `docs/audit/upstream-anchor-drift-*.md`；
   c. `python tools/gen_fixtures.py --check`（夹具是否仍由生成器产出）；
   d. `python tools/parity_modelcalls.py`（模型调用差分：44/45 + 1 登记 + 0 未解释）；
   e. 按 `docs/23` 状态机表逐条对照分支（增/删/改都要在表里体现），再改代码。
   f. 前端：`patches/web-ui.json` 登记的文件（现为 `app.js`、`i18n.js`、`workbench.js`、`index.html`）在覆盖新上游 `web/` 后重放 `patches/web-ui.patch`，重算 `MANIFEST.json`；`A-M6-09` 与 `selfcheck` 会校验（见 §7.33、`docs/18` L-68）。
4. **174 条 ambiguous 的清理不是一次性任务**：每碰一个文档就顺带把其中的锚点换成符号名，不专门开"清理轮"，
   因为它们的价值低于代码/测试等价性。

**为什么不能自动修**：改行号或删符号需要判断"上游把这段搬到哪了"，工具只能给出候选（其中多数为空）；
在没有人工确认的情况下批量改写会把"文档错"变成"文档看起来对但实际错"，比留着更糟。

### 7.26 2026-12-14：锁 API 收口、事件分派收尾与上游锚点体检

**改了什么**：`core::lock::try_acquire_ordered`（非阻塞获取也进 debug 顺序栈）并接入
`session::store::trash_under`/`agent::lock_session`；cli 的事件名分派收尾（`headless::json_event`、`live::user_timeline`、
`diagnostics`）；server 再收 9 处 async 处理器里的同步文件读写，`control::turn` 的 worker 句柄保留、`JoinError` 打
stderr；`UPSTREAM.lock` 重钉，`reanchor.py` 体检结果落成 `docs/audit/upstream-anchor-drift-2026-12-14.md`（口径见 §7.25）。

**为什么不算行为改变**：非阻塞语义与 `WouldBlock` 文案不变（新增的只是 release 不生效的顺序诊断）；事件名对外字节
不变；server 的 9 处只是把同步 IO 从 async worker 挪进阻塞池；worker 异常时的 stderr 行只出现在原本**没有任何输出**
的路径上（`docs/18` L-53/L-54）。

**评估后不改的三项**（同样写进台账，避免下次重复评估）：
| 项 | 不改的理由 |
|---|---|
| #24 抽 `freehand-runtime` | 重复只存在于 cli 内部的“事件塑形”，且已由 `EventKind` 收敛；下沉到 `core::events` 收益等同而风险更低，等 server/workbench 出现同一塑形再建 crate |
| #23 Hub actor | `controller_async` 的缓存命中已是一把 `Mutex<HashMap>` + 一个 `Arc`；actor 化等于给每请求加 `mpsc`+`oneshot` 并把查找串行化，更慢。真正该降的是 `controller_snapshot()` 全表克隆 |
| `pty.rs` 用 `blocking::mapped` | `ActionError::unexpected` 的两键包体与 `reply::unexpected_error` 的三键包体不同，统一会改错误 envelope |

**上游升级时复核**：`core/lock.rs` 的新入口与 `LockKind`；`control/turn.rs` 的 spawn 段；`docs/23` §9.7；
cli 三个文件里的 `EventKind` 分派（新增事件名先加变体）。

### 7.27 2026-12-15：用户拍板（#8/#22/#29/#33）与四项实施/评估

**拍板记录**（问答，2026-12-15）
| 项 | 用户选择 | 实际做法 |
|---|---|---|
| #8 删 `arbitrary_precision` | **保留特性** | 走“保留特性、收紧边界”：`core::jsonnum` + 入站 typed + 数字矩阵（`docs/18` L-57） |
| #22 PTY 换库 | **换 `portable-pty`** | `pty.rs` 平台层重写，unsafe 归零（L-55） |
| #29 crossterm/arboard | **迁移** | 剪贴板原生层 + 终端尺寸 + Unix raw mode 迁移；事件读取/Windows raw mode 因 crossterm 0.29 能力不足保留（L-56） |
| #33 transcript append-only | **保持整文件重写** | 先量再优化：实测 3.5 次/turn、~2.4 KB/turn，只加“无变化不写”（L-58） |

**为什么不算偏离上游**：四项里只有两处是**朝向上游**的行为修正——`ws::token_count`/`anthropic::block_index` 的 "
`1.0`/`1e3` 取数对齐 Python `int()`（L-57）；Unix 终端尺寸判定对齐 `shutil.get_terminal_size` 读 stdout（L-56）。
其余是内部实现替换；新增的边界差异（portable-pty 无 Job Object、Unix 信号退出码、指数拼写规范化、跳过写不刷新 "
mtime）逐条记在 `docs/18` L-55..L-58，并在 `docs/23` §10 标为 `~`。

**上游升级时复核（增/删/改）**
| 上游变化 | 复核点 |
|---|---|
| 终端启动/清理/尺寸语义（`workbench.py` 的 terminal 部分） | `server/src/pty.rs` 平台层；`docs/18` L-55；`docs/23` §10 |
| 剪贴板链、raw mode、按键表（`ui.py`/`inputs.py`/`tui.py`） | `tui/src/clipboard.rs`、`tui/src/input.rs`、`cli/src/tui.rs`；`docs/18` L-56 |
| 错误体/usage/索引的数字取数（`providers.py`/`agent.py`） | `core/src/jsonnum.rs`、`providers/src/error.rs` 的 typed 结构；`docs/18` L-57；矩阵 `core/tests/number_fidelity.rs` |
| transcript 保存时机与 `last_good` 语义（`session.py`） | `session/src/transcript.rs::save_transcript` 的跳过条件；`docs/18` L-58 |
| `json.dumps` 数字格式变化（若上游改 Python 版本或序列化器） | 重跑 `number_fidelity.rs` 与 `parity_modelcalls.py`；指数拼写差异见 L-57 |

**验证**：`cargo fmt --check`、`clippy -D warnings -D clippy::undocumented_unsafe_blocks` 绿；全量测试 1,790 项 =
1,732 通过 / 51 失败（与基线同一批）/ 7 ignored；`selfcheck --strict`/`acceptance --strict` 通过；
`parity_modelcalls.py` 44/45 + 1 登记差异 + 0 未解释。

### 7.28 2026-12-15：复核后收口——Unix killpg、Windows Job Object、输入层解耦、文档全面归档

**用户拍板（2026-12-15 第二轮问答）**：① #29 剩余两块走“输入层解耦”（不硬迁 crossterm）；② #40 全面归档
03-interfaces-* 与 06-impl-*；③ 修回 Unix 进程组 kill；④ 补回 Windows Job Object。

**改了什么**
1. **PTY**：Unix `terminate` 改回 `killpg(SIGHUP)` → 等 2s → `killpg(SIGKILL)`（对齐 `terminals.py:98-108`；`libc` 作
   unix 目标依赖）；Windows 补回 Job Object（`CreateJobObjectW` + `KILL_ON_JOB_CLOSE`，spawn 后立即
   `AssignProcessToJobObject`，`terminate` 时 `TerminateJobObject`；失败回退 `taskkill`）。`windows-sys 0.61.2` 作
   windows 目标依赖。
2. **TUI 输入层**：`tui/src/terminal_input.rs`（纯 `Parser`，475 行、0 unsafe、4 条单测）；`cli/src/tui/platform.rs`
   （平台层，259 行，17 个 `unsafe` 块逐块 `// SAFETY:`）；`cli/src/tui.rs`（驱动层，548 行，`unsafe` 0）。
3. **文档**：13 个 03/06 文件归档到 `docs/archive/`（原位存根、`archive/README.md` 15 件索引）；`tools/acceptance.py`
   的 `doc_routes()` 改读 archive 路径。

**为什么不算偏离上游**：Unix killpg 与上游信号序列一致（修正了上一轮的退步）；Windows Job Object 恢复旧 Rust 行为
（上游不支持 Windows 终端，`terminals.py:20-21`）；输入层解耦是纯结构搬移（tui 207→211 仅新增解析器单测，
cli `tui::` 11 passed 不变，golden 不变）；文档归档不改内容字节（sha256 相同）。**仍存在的差异**：Unix 信号退出码
`-signal→1`（portable-pty API 限制）、Windows ConPTY `INHERIT_CURSOR` 的 `ESC[6n` 握手处理、Unix 分支未编译验证
（`docs/18` L-55、L-59、L-60）。

**上游升级时复核**：`terminals.py:18-108` 的信号/超时/退出码语义（复核 `pty.rs` 平台层）；按键表与转义序列 →
`tui/src/terminal_input.rs`；crossterm 能力变化 → 是否可迁 `cli/src/tui/platform.rs` 的读取/raw mode；归档件以
`vendor/freehand-0.1.5` 原件为准。

**本轮验证与两项“未修”的说明**
- 全量测试 1,795 项 = 1,735 通过 / 53 失败 / 7 ignored；其中 51 条与基线同一批，另 2 条（`upstream_server` 的
  `test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping`、`test_images_sent_while_working_reach_the_next_call_and_history`）
  单独重跑各 3/3 通过，属满载下的 timing flake。
- **51 条为何不修**：根因是本会话沙箱令牌为 **Low Mandatory Level**（`whoami /groups` 实测）——MSYS Git Bash 在 Low IL
  下无法创建命名对象，报 `couldn't create signal pipe, Win32 error 5`（退出码 `-1073741502`）；所有依赖真实 bash 执行命令的
  测试（bash_tool、tools_gate、turn_loop、m3_end_to_end、headless_parity、terminal 等）因此失败。AGENTS.md 记载的解法是
  用 Medium IL 工具链副本 + `%LOCALAPPDATA%` 下的 target，但本会话对 `C:\Users\Admin\AppData\Local` **无写权限**
  （实测 Access denied），`runas /trustlevel` 亦不可用；代码层面不应改测试迁就环境。需在 Medium IL 的机器/会话上复跑。
- ~~**parity 1/45 为何不修**~~ **已修（2026-12-15 第二次拍板：修所有 → 对齐上游）**：移植侧 `sse.rs::parse_lines` 原先剥掉
  UTF-8 BOM（首事件不丢），上游不剥（首字段名变 `\ufeffevent`，丢首事件）。拍板改为**严格对齐上游**：撤销剥 BOM，
  单测改名 `a_leading_bom_makes_the_first_field_name_unknown_like_upstream`，`parity_modelcalls.py` 的登记项删除，
  结果 **45/45、0 登记差异、0 未解释**；`docs/18` L-36 改写、`docs/14` 第 20 条标注撤销、`docs/17` 更新。详见 §7.29。

### 7.29 2026-12-15（第二轮）：用户“修所有”——parity 45/45、51 条环境失败消除、两个 flake 的根因修复

**拍板变更**：2026-12-15 第一轮问答对 #8 的 BOM 偏离选了“保持现状（A）”；用户随后指示“修所有”，据此改为
**严格对齐上游**：撤销 `sse.rs::parse_lines` 的 UTF-8 BOM 剥离，单测改名
`a_leading_bom_makes_the_first_field_name_unknown_like_upstream`，`tools/parity_modelcalls.py` 的
`KNOWN_DIVERGENCES` 清空。重建 `parity_stream` 后实测 **45/45 cases match upstream, 0 registered divergence(s),
0 unexplained**。`docs/18` L-36 改为“已无差异”，`docs/14` 第 20 条标注撤销，`docs/17` 更新，`contract.draft.md` 由
`contract_extract.py --write` 重生成（1,741 tests / 1,786 lines）。

**51 条失败的根因与消除**：根因是会话令牌 `Mandatory Label\Low Mandatory Level`（`whoami /groups`）——MSYS Git
Bash 在 Low IL 下无法创建命名对象，报 `couldn't create signal pipe, Win32 error 5`（退出码 `-1073741502`）。在
**Medium IL**（完整权限）下运行，Git Bash 正常，51 条全部通过；剩余 2 条（`test_a_session_is_exported_and_deleted…`、
`test_a_new_folder_is_asked_about…`）是夹具目录落在外层 git 仓库 `E:\Agent` 内导致 `git ls-files`/项目名解析成
外层仓库——加 `GIT_CEILING_DIRECTORIES=E:\Agent` 后 **upstream_server 48 passed / 0 failed / 1 ignored**。

**两个 flake 的根因与修复**
1. **`four_entry_smoke::m7_startup_contract_…` 偶发 60 s 超时**：`/api/models` 的 efforts 计算对每个模型重新清洗
   整张 `efforts` 缓存（O(models × efforts)）。当沙箱 `models.json` 是同步过的完整目录（5,261 模型、2.1 MB）时，
    `/api/models` >60 s；实际模型目录就是 5,261 项，真实用户首屏也会中招。修复：`session::models::model_efforts_for`
   把两张表提到循环外（`server/src/http/routes_settings.rs::models_reply` 改用它）；实测同一 5,261 模型目录
   **200 / 0.55 s / 461 KB**。`docs/18` L-61。修复后该用例隔离 13/13、两次全量均通过。
2. **`upstream_server::test_images_sent_while_working_reach_the_next_call_and_history` 偶发失败**：① 测试假设
   延迟图片消息一定走“mid-turn delivered（`queued: true`）”路径，但默认 mode 为 steer 时若 turn 结束时 inbox 尚未
   被消费，worker 会把它提升为下一轮（`control.py:612-624` 的下一轮 user 事件）——测试改为接受两种上游形态并等
   投递之后的 `idle`；② 该路径下 Rust 只把 parts（image_url）交给下一轮、没解码回字节，导致模型能看到图但
   `history` 的 user 条目 `images: 0`、`pictures: []`（上游 `control.py:612-616` 会解码回字节）——**产品修正**：
   `control/turn.rs::queued_next` 解码 pending parts 为 `(name, bytes)` 再提交。`docs/18` L-62/L-63。修复后
   upstream_server 整套连续 5/5 通过。

**最终验证（Medium IL + `GIT_CEILING_DIRECTORIES=E:\Agent`）**
- 全量测试：**1,795 项 = 1,788 通过 / 0 失败 / 7 ignored**（`test-run35.log`）；
- `cargo fmt --all --check`、`clippy --workspace --exclude freehand-desktop --all-targets --offline -- -D warnings -D
  clippy::undocumented_unsafe_blocks` 通过；
- `tools/parity_modelcalls.py`：**45/45 + 0 登记 + 0 未解释**；
- `tools/acceptance.py --strict`：**PASS**；`tools/selfcheck.py --strict`：**no problems**。

**上游升级时复核**：`ui._fetch_models`/`modelmetadata.efforts` → `models_reply`/`model_efforts_for`（L-61）；
`control.py:612-624` 的 pending 提升与带图消息 → `control/turn.rs::queued_next`（L-62）；`iter_sse` 的 BOM/字段解析 →
`sse.rs::parse_lines`（L-36）。**环境**：Low IL 下 bash 依赖用例必然失败，复跑请用 Medium IL；夹具需在 git 仓库之外
（或设 `GIT_CEILING_DIRECTORIES`）。

### 7.30 2026-12-15：重构思路总整理（指针）

两天的重构思路、批次轨迹、按主题的纵向线索（错误与重试 / 性能与 IO / 平台层 / 依赖方向）、协作规则、经验教训与可复现门禁
配方统一整理在 `docs/24-refactoring-rationale.md`。与上游跟踪直接相关的入口不变：
- 升级五步清单：§7.25（重钉 `UPSTREAM.lock` → `reanchor --check` → `gen_fixtures --check` → `parity_modelcalls.py` → `docs/23` 逐条对照）；
- 拍板与复核记录：§7.27（#8/#22/#29/#33 第一轮）、§7.29（第二轮 #29 解耦/#40 归档/killpg/Job Object + “修所有”：BOM 对齐 45/45、
  Medium IL 下 0 失败、`/api/models` 去 O(n²)、带图 steer 历史修正）；
- 差异登记：`docs/18` L-1..L-63（L-36 已改为“无差异”；L-61..L-63 为 12-15 新增）。

### 7.31 2026-12-15：独立源码审查（T）修复

`docs/audit/T-independent-review-2026-12-15.md` 的发现项已修：`build.ps1` 短参数透传（`-p`/`-D` 不再被 PowerShell 抢绑）；`env.ps1` 的 TMP 与 `upstream_server` 夹具避开 git 祖先（测试不再受外层仓库影响）；`html_preview.rs` 每连接线程 + 上限 32（新增停滞客户端回归测试）；桌面壳 `on_navigation` 限定服务 origin（`navigation_allowed` 单测）。不改变与上游的行为等价：上游 `html_preview.py` 是 `ThreadingHTTPServer` 形状，单线程阻塞是移植时引入的偏差，本次回到并发；桌面导航守卫是壳自身的安全收紧，页面脚本可见行为不变。验证：全量 1,791 通过 / 0 失败 / 7 ignored，门禁与 clippy 全绿。台账第 238 条。

### 7.32 2026-12-15：借鉴外部两移植的方法（基准、原生自更新、安全模型、差分守卫、TUI 块着色）

`docs/audit/U-external-ports-comparison-2026-12-15.md` 的比较之后，按“只借方法不抄代码”落地五项：`tools/bench.py` +
`docs/benchmarks.md`（性能/内存基准）、`FREEHAND_UPDATE_MANIFEST` 原生二进制自更新（SHA-256 校验 + 两步 rename）、
`docs/26-security.md`（用户向安全模型）、`tools/parity_guard.py` + `parity/guard/`（录例哈希、13 条留出用例、反作弊静态检查；
`parity_modelcalls.py` 58/58）、TUI 块着色（`classify_line`，docs/18 L-23/L-66/L-67）。与上游 `--help` 选项集、CLI 行为均无
变化（自更新仅环境变量启用）。验证：全量测试、fmt/clippy、selfcheck/acceptance、parity guard、modelcalls parity 全绿。台账第 239 条。

### 7.33 2026-12-16：Web UI 运行态分段与中文贯彻（首个登记的前端本地补丁）

需求方反馈截图：运行中工具步骤“不分段”，且设置里选了简体中文，运行态的块头和状态仍是英文。根因在上游 0.1.5 的
`web/app.js`（`foldRun` 的 live 分支只收 `WORK`；`liveLabel()` 用模型 `args.description`；`tick()` 硬编码 `running · …`，`.step` 被 `i18n.js` 排除），
不是 Rust 回归。按需求方“按建议修”落地：运行中采用与完成后相同的顺序（过程文字随其后的步骤进 `turn.live > .body`，最后一段流式/答案留体外上方）；
运行中块头用固定本地化文案 `Working`/`Stopping…`；`i18n.js` 本地化时长、运行状态与步骤状态（模型写的标题/描述仍原文）。
这是**有意偏离上游**：台账第 241 条、`docs/18` L-68（含上游升级复核点）。

**升级时怎么继续**（§7.25 的上游更新步骤新增 f，与 a–e 同批执行）：
1. 用新上游 `src/freehand/web/` 覆盖 `crates/freehand-server/web/`（保留 `auth.js`；`MANIFEST.json` 稍后重算）。
2. 在 `crates/freehand-server/web/` 下执行 `git -c core.autocrlf=false -c core.eol=lf apply --unsafe-paths ../../../patches/web-ui.patch`；
   若冲突，按 `docs/18` L-68 的复核点只重放 `foldRun`/`liveLabel`/`tick`（`app.js`）与 patterns/excluded/roots（`i18n.js`）。
3. 重算 `MANIFEST.json` 中 `app.js`、`i18n.js`、`workbench.js`、`index.html` 的哈希；跑 `python tools/selfcheck.py --strict` 与 `python tools/acceptance.py --strict`——
   `A-M6-09`（`check_web_parity`）会把上游原文拷到临时目录、应用 `patches/web-ui.patch` 后与本目录逐字节比较；打不上或结果不等即 auto-fail，提示先重放补丁；
   `selfcheck` 则报 MANIFEST 不符或“与上游不同却未登记”的文件。
4. 跑 Web 冒烟（运行中/完成后 DOM 顺序与中英文切换）及全量测试。
未动协议、SSE 事件、journal、状态机，`vendor/` 与 parity 台架不受影响。验证：真实 Edge CDP（`tools/web/lib/cdp.mjs` + 脚本化 provider）运行中
`工作中 · N 秒`/体顺序 `say→work→say→work`/运行行 `运行中 · N 秒`；完成后 `已工作 N 秒`、答案在体外；历史回放 `已工作 32 分 57 秒`、步骤状态 `102.4 秒`；
中英文往返正常。`selfcheck --strict` 通过；`A-M6-06`/`A-M6-09` auto-pass；`cargo test -p freehand-server --test upstream_server --test request_pipeline` 通过。
（原 `A-M2-06` 缺少 `providers.py:127` 片段的问题已随注释符号化修正为 `providers.read_stream`，manifest 已同步，不再失败。）

> 2026-12-16 补：live `<details>` 运行中必须自动展开（`box.open = true`），否则过程文字被收起的 details 藏住；结束时自动收起。见 `docs/18` L-68。


### 7.34 2026-12-18：复评 R2 收尾修复（N1–N6）

- 对照 `E:\Agent\FreeHand-rs-复评-2026-12-18-r2.md`（8.6 分）修复全部 6 条低优先级发现，并修掉一个 `gate_hook` 测试竞态：`web --stop` 探测分类 + 3 次重试；桌面更新识别 curl 对 HTTP 416 的 exit 0 伪成功并删除残片重下；修复 8 个 Markdown 文件被 Python 转义吞掉的字符（10 处）并加双侧「Markdown 无控制字符」门禁；`docs/26` 删陈旧条目并补齐出站/Git 覆盖说明；`ask` 提示转义控制字符；清理根目录未跟踪日志并加 `.gitignore`。
- 台账 `docs/07` 265；实现差异 `docs/18` L-85。验证：fmt / clippy -D warnings / 全量 123 目标 1907 passed / xtask check / acceptance --strict（76/0/40/3）/ JS 7/7。


### 7.35 2026-12-18：统一运行时、Web 滚动跟随修复与 R3 审查修复

- 依据 `E:\Agent\FreeHand-rs-源码级审查测评-2026-12-18-R3.md`（8.2 分）全量修复 R3-1…R3-7：① 统一运行时 `freehand-rs.exe`（核心 CLI 进程内链接；`parse_args` 在首个透传参数后不再认领包装层开关；`runs_task` 改用 `is_task_invocation` 扫描第一个非选项词，修复 `--json sessions`/`--json web --help` 被误判为任务；`FREEHAND_SUBTASK_CHILD=1` 的子任务不再次参与路由池；`--version`/`--help` 统一用 `freehand_core::APP_VERSION`/`PRODUCT_VERSION`；NSIS/打包/便携 zip/Linux 发布/`install.sh` 统一单运行时；删除死参数 `-LegacySidecar`）。② `app.js` 滚动跟随：`settle` 用 `nearBottom()`、`latestSettle` 入 `view`、`scrollend`/定时器回调清理。③ 收尾：README 测试数（树内 1913、实跑 1915 passed）、`docs/10` freehand-agent 244、重算 `web/MANIFEST.json` 的 `app.js`、重新生成 `patches/web-ui.patch`；`docs/18`/`docs/25`/`docs/26`/README 同步统一运行时描述。
- 台账 `docs/07` 266；实现差异 `docs/18` L-86。验证：fmt / clippy -D warnings（0 warning）/ 全量 126 段 1915 passed / 桌面 15 passed / xtask check / acceptance --strict（76/0/40/3）/ JS 7/7。


### 7.36 2026-12-18 晚：全量去 Python 化（R3 调研落地）

- 按 `FreeHand-rs-去Python化调研-2026-12-18.md` 的阶段 1–4 全量落地：`cargo run -p freehand-gates -- guard`（原 `tools/parity_guard.py`），语料 LF 固定（`.gitattributes`）并重记 `parity/guard/manifest.json`，固定用例快照 `parity/guard/corpus_cases.json`；删除假 Copilot 适配器，Copilot 测试改为对真实 Python 适配器（`FREEHAND_COPILOT_PYTHON`）的集成测试（缺环境/未登录 SKIP），纯逻辑与错误路径测试保留；`windows_process_tree.rs` 用 Windows PowerShell 中间层；全部 53 个 `.py` 与配套目录归档到仓库外 `E:\Agent\FreeHand-rs-python-archive\`；`freehand-gates acceptance` 改读 `tests/fixtures/GENERATORS.json` 并去掉 `gen_golden.py`/`build_fixtures.py` 检查；`ci.yml` 的 gates 用 `cargo test -p freehand-gates --test gates parity_guard_passes`、删除 `parity` 作业与 `setup-python`；`env.ps1` 删除 Python 探测；README/AGENTS/docs 同步。Copilot 是唯一需要外部运行时的**可选** provider：新增真正的 Rust 适配器 `freehand-copilot-bridge`（`crates/freehand-extras/src/bin/freehand_copilot_bridge.rs`），以 stdio JSON-RPC 2.0（`Content-Length` 帧）直连官方 Copilot CLI runtime（`copilot --headless --no-auto-update --stdio`），不再需要 Python SDK 适配器；未设置 `FREEHAND_COPILOT_PYTHON` 时 `freehand_core::copilot` 自动发现并启动 `freehand-copilot-bridge`（`FREEHAND_COPILOT_BIN` 可覆盖，`-c` 探测检查 `COPILOT_CLI_PATH` 或 PATH 上的 `copilot`）；设置时沿用解释器路径；`login` 设备码流程未实现，`call` 未做真实 runtime 端到端验证（运行时 112MB 下载超时）（`docs/18` L-87、`docs/26` §10）。
- 台账 `docs/07` 267；实现差异 `docs/18` L-87。验证：fmt / clippy -D warnings / 全量 1915 passed / 桌面 15 passed / `xtask check` / `freehand-gates acceptance --strict`（76/0/40/3）/ `freehand-gates guard --strict` OK / JS 7/7；仓库内 `find . -name '*.py'`（排除 vendor/target）为空。

### 7.37 2026-12-19：编号保留（无独立条目）

- 编号 7.37 保留以避免既有引用错位；0.1.6 基准升级记录见 §7.38。

### 7.38 2026-12-21：基准升级到 0.1.6

- **新基准**：`E:\Agent\FreeHand\FreeHand-0.1.6`（`__version__ = "0.1.6"`，2026-12-19）；`vendor/freehand-0.1.6` 已录入，`UPSTREAM.lock` 重钉为 **0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d…`**（`captured 2026-12-21`）；旧 `vendor/freehand-0.1.5` 删除（历史仍由本文件与 `docs/audit/` 保留）。
- **差异调研**：`docs/audit/upstream-update-0.1.6.md`（总览与逐模块行为变化）、`docs/audit/0.1.6-file-by-file-refactor.md`（51 文件账本）；新增 5 个模块 `attachments.py`、`safepath.py`、`runtime/imagefiles.py`、`runtime/pylaunch.py`、`runtime/tcp.py`，修改 25 个 Python 模块与 8 个 Web 文件（前端 +1,029/−521）。快照中 CHANGELOG `[Unreleased]` 的两项（#772 行内 `/skill` 补全、#739 状态行命令）按代码实际一并升级。
- **Rust 实现**：见 `docs/audit/upstream-update-0.1.6.md` §3 的模块落点表；版本 `VERSION/PRODUCT_VERSION = "0.1.6"`、`APP_VERSION = "0.1.6.3"`（0.1.6.1 修复桌面检查更新；0.1.6.2 补齐中文模式下未翻译的界面提示；0.1.6.3 完成 0.1.6 parity 重录、模型图标内嵌与依赖安全修复）、Cargo workspace 与 Tauri 配置 0.1.6。
- **前端**：25 个 `web/` 文件对齐 0.1.6；本地 6 个补丁文件（含 `suggestions.js`）以 3-way merge 重放并人工解决 `app.js` 7 处冲突（`replayRoot`/live body、`unreadRow`/品牌、hello snapshot + hadCursor、giveBack/ensureSession、busy 发送确认），`patches/web-ui.patch` 与 `MANIFEST.json` 已重算。
- **差异登记**：`docs/18` 新增 L-93（图片缩放无 Pillow 的 GIF/WebP 分支、TCP/pylaunch 平台等价、Copilot metadata RPC 容错、TUI 状态行/行内 skill 自绘实现）。
- **验证**：全量门禁与测试结果见本轮提交/交付记录。**2026-12-22 更新**：已从 git 历史临时重建归档 parity 台架，在临时上游 0.1.6 副本（`docs/13` wincompat+opencode-go）上重录 124 条基线并生成 `parity/reports/parity-0.1.6-2026-12-21.json`（124/124，0 fail / 0 drift，含来源字段）；`A-M9-06` 转 **auto-pass**（acceptance 119/0/0/0）。详见 `parity/reports/README.md`、`docs/18` L-97。
- **R4 收尾（2026-12-21）**：① OAuth 回调对空/超时请求静默断开，修复并行全量 `oauth_login` 偶发 404；② `upstream_root` 只认 `vendor/freehand-<UPSTREAM.lock.version>`；③ `foldRun` 常规分支返回 `outside`，新增 `tools/web-tests/turn-fold.test.mjs` 4 条 K-1 回归；④ acceptance 3 条 unknown 降级为带理由 manual（75/0/44/0）；⑤ Tauri `focus` 接入 `TrustedOrigin`；⑥ README 明确 parity 证据为 0.1.4/0.1.5 混合、无 0.1.6 报告。

### 7.39 2026-12-24：0.1.6.13 迭代修复（docs/30 第一批）

- 依据 `docs/30-iteration-2026-12-24.md` 与 6 份并行审查报告，落地 IT-1（审批门绕过加固、默认 deny、去 `FREEHAND_REAL_BASH` 导出、workbench/TUI 入口统一）、IT-2（无签名更新不自动安装、打包态忽略本地 feed、版本/tag 绑定）、IT-3（忽略规则与发布前私钥检查）、IT-4（`desktop/build` 入库）、IT-6（发布脚本 `-DryRun`/状态码/同名资产/版本一致性）、IT-7（SSE 空行分帧、`docs/18` L-104～L-107 与锚点修正）与 IT-8 文档同步。
- 台账 `docs/07` 289；实现差异 `docs/18` L-104～L-107。验证（2026-12-24 实跑）：fmt 通过、clippy 0 warning、全量 `cargo test --workspace --no-fail-fast` 1975 passed / 0 failed / 0 ignored（132 个结果集）、gates 3/3、桌面 34/34、前端 25/25。
- 第二批（IT-5 验收口径 + IT-12 CI）：`existence` 档不再计入 auto-pass（119 = 25 实判 + 94 existence + 0 auto-fail）；门禁新增空树负例 `gates_fail_on_an_empty_tree`；CI 输出 `SKIP count`、新增 macOS `cargo check --workspace` job；`linux-release.yml` 增加 `gates` job 并让 `musl` 依赖它。验证：gates 4/4、全量 1,987 passed / 0 failed / 0 ignored（132 结果集）、桌面 34/34、前端 25/25。
- 第三批（IT-9 治理 + IT-11 基准/体积 + IT-8 AGENTS 精简）：`LICENSE` 上游 microsoft/FreeHand MIT 归属；新增 `THIRD_PARTY_NOTICES.md`、`CHANGELOG.md`、`SECURITY.md`、`CONTRIBUTING.md`、`.github` PR/issue 模板；`tools/bench-long-session.mjs` 默认支持 `freehand-rs(.exe)`，`docs/benchmarks.md` 标明 `tools/bench.py` 已归档；`docs/28` 安装包体积现状（0.1.6.13 168.8 MB）与 200 MB 告警预算；`AGENTS.md` 本机环境段精简为摘要（细节见 `docs/25` §1）。
- 第四批（IT-10/IT-12 剩余/IT-7 一致性检查/IT-8-9 归档/IT-11 基准/IT-13 去重）：见 `docs/07` 292 与 `docs/30` §九；验证：全量 1,987 passed / 0 failed / 0 ignored（132 结果集）、gates 4/4、桌面 34/34、前端 25/25、clippy 0 warning、静态计数 1,959。
- 第五批（IT-11 共享 runtime）：新增 `freehand-server/src/runtime.rs` 进程级共享 Tokio runtime，替换 `control/suggest.rs`（2 处）、`control/turn.rs`、`http/routes_workbench.rs` 共 4 处每次新建 `current_thread` runtime；`freehand-server` 全套测试 0 failed。台账 `docs/07` 293。
- 第六批（IT-11 blocking Client 复用与 worker runtime）：`freehand-workbench/src/http_client.rs` 按 (timeout, UA) 复用（`mcp.rs`/`catalog.rs`），`freehand-cli/src/auth.rs::request_models` 按超时缓存，`live.rs` worker 改用共享 runtime；`routes_settings.rs` discovery 客户端保持每次新建（DNS pin）。台账 `docs/07` 294。
- 第七批（IT-7 TUI slam 动画）：`transcript_edit` 事件与 `App::slam` 状态、`footer_state` staging、4 行 stage 与结果行入 log、主循环动画 tick、`SLAM_FPS`/`SLAM_TOTAL`/`Slam::done` 接线；新增测试 4。验证：全量 1,987 passed / 0 failed / 0 ignored（132 结果集）、gates 4/4、静态 1,959。台账 `docs/07` 295。
- 第八批（IT-11 体积分析）：`docs/28` §1.1.1 记录 Electron 解包 385 MB 构成与 168.8 MB 安装包；`package-exe.ps1` 超过 200 MB 打印警告。台账 `docs/07` 296。
- 第九批（IT-8/9/11/12）：`electronLanguages` 限定 zh-CN/en-US；`env.ps1::Find-VsDevCmd`（vswhere 优先）接入 3 个构建脚本；`docs/08/09/19/21` 四个历史文档归档 `docs/archive/` 并更新引用与索引。台账 `docs/07` 297。
### 7.41 2026-12-25：审查 F1–F5 并行修复（台账 327）

- 修复：F1 `freehand-core/src/imagefiles.rs::looks_complete` JPEG/GIF 截断输入改 `checked_add`+`get` 有界切片（消除 panic）；F2 `freehand-server/src/http/routes_files.rs::g_image_at` G16/G17 复用 `read_capped(path, IMAGE_FILE_MAX)`（20 MB、413/404 分流）；F4 `freehand-core/src/attachments.rs::prepare` 先 `into_dimensions()` 预检 40 MP 再以显式 `image::Limits` 解码；F5 `freehand-server/src/{hub,hub_remove_tests}.rs` tombstone + `folder_gate` RwLock + `install_loaded` 锁内复核，删除竞态不再复活已删会话，Windows 共享拒绝短暂重试。
- 上游差异：F2 为有意安全加固（上游 `read_bytes()` 无上限），登记 `docs/18` L-122；F1/F4/F5 对齐上游等价语义，无新增语言差异条目。
- 验证：静态 `#[test]` 2,047（core +3、server +10 等，共 17 项回归）；变更 crate 定向 **618 passed / 0 failed / 0 ignored（47 个结果集）**；全量 **2,074 passed / 1 failed / 0 ignored（143 个结果集）**，唯一失败为既有桌面冒烟环境限制；`fmt`、`clippy -D warnings`、静态/验收/parity guard 三件套通过；未提交/未推送。

### 7.42 2026-12-27：上游 0.1.6 → 0.2.0 同步（台账 333，差异 `docs/18` L-124）

- 新上游 `E:\Agent\FreeHand\FreeHand-0.2.0`（`__version__ = "0.2.0"`，CHANGELOG 2026-12-26）；`vendor/freehand-0.2.0` 入库，`UPSTREAM.lock` 重钉为 **0.2.0 / 57 文件 / 27,297 行 / tree `324c0af9…`**。差异报告 `docs/audit/upstream-update-0.2.0.md`（按 playbook 生成：总览、6 个新增模块、31 个修改模块的逐文件/逐函数清单、CHANGELOG 主题）。
- 新增 6 个模块：`questions.py`（`request_user_input` 1–3 个问题工具，`Questions` 类）、`mcp_oauth.py`（MCP OAuth：RFC 9728/8414/7591/7636）、`runtime/osutil.py`（Windows 差异集中：Git Bash 定位、Job Object、文件锁、替换重试）、`winpty.py`、`updates.py`（每日 PyPI 更新检查）、`gitpaths.py`（Windows Git 参数长度分批）。
- 主要行为变化：多问题工具与 `Reply to <id>:` 回执（TUI/Web/桌面；headless 不变）；`/model` 跨连接选模型与价格行；`persistent` reasoning（`gpt-6.3-astra` + Responses API key）；Responses 流重复 output_index 去重（#533/#570）；`/add-dir` `/remove-dir`；侧栏搜索；模型目录每日同步；`freehand -p --json` 的 `error_code`；`on_session_end` hook；`instruction_fallbacks`；`-p --fork` 在副本上；export 的 rewind 裁切/图片绑定/折叠页；`snapshots` 的首快照后台准备与时限；security：`freehand models` 不把 Anthropic key 发往别处（#912/#913）。
- 落地：`freehand-core`（`shellenv.rs`、`fsutil::{read_text,read_bytes,rename_over}`、`imagefiles::capture_pending`、`lock::session_lock_path_in`（已于 R7-01 在 Windows 生产调用接线，见 `docs/18` L-136））、`freehand-providers`（`persistent.rs`、`responses_stream::ResponseItems`、`responses` 的 persistent/TIMING、`cleanup::prune_transformations`、`chatgpt` 读重试）、`freehand-agent`（`questions.rs`、`agent`/`turn` 的 persistent deadline/`_edit_tail`/`withdraw_pending`/`cut_items`、`hooks::on_session_end`）、`freehand-session`（`models`: `fit_effort`/`catalog_prices`/`catalog_due`/`apply_run_overrides`、`settings::additional_directories`、`skills::parse_header/skill_roots`、`store::copy_journal`）、`freehand-workbench`（`gitpaths.rs`、`snapshots`、`export/*`、`workbench/{post/terminal,get,gitops,tools}`、`limits`）、`freehand-server`（`control` 的 questions/`finish_work`/`return_waiting`、`routes_search` 的 sidebar/additional-directories、`routes_actions::p_answer`、`routes_session::warm_snapshot`、`pty::shell` windows_shell）、`freehand-cli`（`mcp_oauth.rs` + `discover.rs`、`updates.rs`、`headless::startup_error`/`fork_session`、`diagnostics::anthropic_key_problem`、`lib::{windows_problem,json_run}`）、`freehand-tui`（`log::{match_cells,highlight_matches}`、`layout::tab_line`、`ask::Tabs`、`commands/model` 价格行、`input` 的 F2/F3 答题盒、`render::says_once`、`clipboard::helper_input`）。
- 前端：9 个上游 `web/` 文件对齐 0.2.0，`web-src/*.ts` 同步，本地补丁重放，`MANIFEST.json` 与 `patches/web-ui.{json,patch}` 重算（`web-ui.json` 的 `against` 改为 0.2.0）。
- 门禁与文档：`docs/27` 符号表按 0.2.0 重生成（249 个文件 / 5,262 行符号）；`docs/11` 的 A-M3-07 改为 0.2.0 的 `mid_turn_edit_replaces_the_saved_history_and_keeps_only_the_unsaved_tail`；`file-length-allowlist.json` 基线按 0.2.0 同步后实际行数重钉（22 个既有超线文件增长，`mcp_oauth.rs` 拆出 `discover.rs` 后 823 行而不是登记）；`parity/guard/manifest.json` 重录（export 夹具随 0.2.0 行为更新）。
- 验证：静态 `#[test]` 2,253（+177；不含 `freehand-gates` 的 11 个开发者工具测试，含 gates 全树 2,264）；全量 `cargo test --workspace --no-fail-fast` **2,277 passed / 0 failed / 0 ignored（150 个测试结果集）**；`fmt --all --check`、`clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks`、静态门禁、验收门禁（45 实判 / 73 existence / 1 manual / 0 auto-fail）、parity guard 通过；前端 25/25、`build.mjs --check` 通过。
- **0.2.0 差分重录（2026-12-28 完成）**：修复 `E:/Agent/FreeHand/.venv`（复制嵌入式 Python 3.13.9 并安装 prompt_toolkit/rich/anthropic/pillow），从 git 历史 `d7c65f9` 恢复台架到临时工作根；以 0.2.0 上游 + 本机 Rust 构建重录 124 条基线，生成 `parity/reports/parity-0.2.0-2026-12-28.json`（124/124，0 fail / 0 drift，`upstream.version=0.2.0`、`tree_sha256` 与 `UPSTREAM.lock` 一致）；移植版补上 `--effort persistent`、`TICKET_TTL_S=1800`、导出 HTML 样式空行，并同步测试/夹具/验收期望；归一化覆盖本地页面补丁、`context_prompt`、CSP `frame-src` 与 `opencode-go` 凭据条目、可写子进程临时目录；`A-M9-06` 恢复 auto-pass（验收 46 实判 / 73 existence / 0 manual / 0 auto-fail）；语料守卫清单重录。详见 `parity/reports/README.md`。

### 7.43 2026-12-28：v0.2.0.1 修复与发布（台账 337，差异 `docs/18` L-126/L-127）

- 测试隔离：宿主 `FREEHAND_ENCRYPT_AUTH=1`（打包桌面壳会在子进程环境里设置）让 6 个断言默认明文字节的 auth 测试失败；`freehand-core/src/secrets.rs` 与 `freehand-cli/tests/{credentials,oauth_login}.rs`、`freehand-server/tests/settings_routes.rs`、`freehand-workbench/tests/workbench_post.rs` 改为用例内显式移除该开关并在结束时恢复（`PlaintextEnv` / 已有 `EnvGuard`）。
- loopback 回调健壮性（`docs/18` L-127）：`freehand-providers/src/oauth_close.rs::reply` 写完响应后半关闭写端并短暂排空，避免 Windows 高负载下关闭 socket 的 RST 丢掉客户端尚未读完的响应（`oauth_login` 的 `hit_path` 曾偶发空响应）；`oauth.rs` 保持 1397 行基线（逻辑放在新模块）。
- 版本分层（`docs/18` L-126）：`VERSION`/`PRODUCT_VERSION`/Cargo workspace 版本保持上游 track `0.2.0`，端口发布号 `APP_VERSION` = `0.2.0.1`，`desktop/package.json` `version` = `0.2.0`、`freehandProductVersion` = `0.2.0.1`。
- 文档过时清理：README/CHANGELOG/docs/25/docs/16 的 `#[test]` 计数口径（2,253 不含 `freehand-gates`，全树 2,264）、`docs/17` parity 当前状态（0.2.0 报告）、`docs/11` A-M9-06（0.2.0 报告）、`SECURITY.md` 维护线（0.2.x）、`docs/10` 的 M2/M4/M8 状态与测试数（providers 324、session 93、cli 312）。
- 验证：全量 `cargo test --workspace --no-fail-fast` **2,277 passed / 0 failed / 0 ignored（150 个测试结果集）**（在 `FREEHAND_ENCRYPT_AUTH=1` 宿主环境下实跑）；fmt/clippy/三门禁/前端 25/25/桌面 45/45 通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.1_x64-setup.exe`、源码包 `dist/freehand-rs-src-0.2.0.1.zip`（大小与 SHA256 以 CHANGELOG 与 `docs/25` 台账为准）。

### 7.44 2026-12-28：v0.2.0.2 修复桌面自动更新（UAC 确认后不安装；静默安装并自动重启）（台账 339，差异 `docs/18` L-128）

- 现象：桌面“关于 → 检查更新”下载完成并确认安装后，UAC 提示管理员权限；确认 UAC 后没有安装。
- 根因：`desktop/src/updates.ts::spawnDefaultInstaller` 用 `Start-Process -FilePath <installer> -Verb RunAs` 启动安装器但未传 `/S`，UAC 之后打开的是交互式 NSIS 向导；已有安装时 `.onInit` 还会先弹“是：先卸载旧版本 / 否：直接覆盖安装 / 取消：退出安装”对话框，用户确认 UAC 后并不会自动安装。
- 修复：传 `-ArgumentList '/S'` 走静默覆盖升级（`installer.nsi` 的 `IfSilent silent_upgrade` 跳过 MessageBox 并结束占用进程后覆盖）；`installer.nsi` 新增 `.onInstSuccess`，静默安装成功后用 explorer 以登录用户身份重新打开应用；`desktop/test/shell.test.mjs` 新增 1 条契约测试（`/S` 参数、`.onInstSuccess` 静默重启、`IfSilent silent_upgrade`）。
- 版本：`APP_VERSION = 0.2.0.2`，`desktop/package.json` `freehandProductVersion = 0.2.0.2`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 验证：`fmt`、`clippy -D warnings`、静态门禁、验收门禁（46 实判 / 73 existence / 0 auto-fail，`strict: PASS`）、parity guard、前端 25/25、桌面 46/46、全量 `cargo test --workspace --no-fail-fast` 2,277 passed / 0 failed / 0 ignored（150 个结果集）通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.2_x64-setup.exe` 157,898,104 B（SHA256 `b6b1e3e8a5f5a5887d690232620563a19aa756cb2429262e00a63a63227fdd2a`）、源码包 `dist/freehand-rs-src-0.2.0.2.zip` 10,631,265 B（SHA256 `26c775059faf679fbe23b1c5aa636229df2e8d49609da58d2c28b1d51ef71d35`）；GitHub Release `v0.2.0.2`（台账 340）。

### 7.46 2026-12-29：移除已下线的常驻层模块并发布 v0.2.0.3（台账 341）

- 按用户要求删除常驻层模块（工单/授权/调度 + 回环面板）：对应 crate（100 项测试、约 17k 行）、`freehand-rs` 子命令族、`freehand-extras` 相关测试、桌面壳菜单/面板窗口与测试、设计稿；Cargo workspace 成员 12 → 11；文档按 0.1.6.15 对照收敛。
- 前端：运行中发送默认排队（去掉 Queue/Insert 切换）；排队消息行在「撤回」前增加「插入」（取出队列后以 steer 立即插入当前回复）；`web/MANIFEST.json` 与 `patches/web-ui.patch` 同步。
- 验证：静态 `#[test]` 2,149（−104；不含 `freehand-gates`，全树 2,160）；全量 `cargo test --workspace --no-fail-fast` **2,174 passed / 0 failed / 0 ignored（138 个结果集）**；桌面 37/37；前端 25/25；fmt/clippy/三门禁通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.3_x64-setup.exe` 156,873,081 B（SHA256 `4bb0c02ac9acccb151d3f6e257074ccbc5eb571320381a217d5eaa4487543fe6`）、源码包 `dist/freehand-rs-src-0.2.0.3.zip` 10,311,095 B（SHA256 `440404077b40ad9cb4f7ab94f778eb680630415906972818772ce757bc69bb0d`）；GitHub Release `v0.2.0.3`。

### 7.47 2026-12-29：界面去掉「排队/插入」字样并发布 v0.2.0.4（台账 342）

- 发送按钮提示 Send (Enter)；运行中提示 `Enter sends after this session · Esc stops`；排队消息头 `Sends after this session`；只保留排队消息行「插入」按钮（撤回左侧）。
- 验证：全量 `cargo test --workspace --no-fail-fast` **2,174 passed / 0 failed / 0 ignored（138 个结果集）**；桌面 37/37；前端 25/25；fmt/clippy/三门禁通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.4_x64-setup.exe` 156,873,073 B（SHA256 `3769927d274774a3680300e311ec45efaf24a790fdd5c272c634f23ec033cc5a`）、源码包 `dist/freehand-rs-src-0.2.0.4.zip` 10,311,613 B（SHA256 `964fd660e6eb51c12bdc039036262ba7d7b379b8109ba28972df4a32e8a8c78a`）；GitHub Release `v0.2.0.4`。

### 7.48 2026-12-29：修复安装器误删 `freehand-rs.exe` 并发布 v0.2.0.5（台账 343）

- 根因：安装段 `Delete "$INSTDIRFreeHand-rs.exe"` 与统一运行时 `freehand-rs.exe` 在 Windows 上大小写同名，`File /r` 后运行时被删；安装目录缺运行时，桌面壳复用旧开发版服务（旧页面），CLI 快捷方式失效。
- 修复：删除该 Delete 行并加注；0.2.0.5 安装包含 `freehand-rs.exe`（7z 已验证）。
- 验证：全量 `cargo test --workspace --no-fail-fast` **2,174 passed / 0 failed / 0 ignored（138 个结果集）**；桌面 37/37；前端 25/25；fmt/clippy/三门禁通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.5_x64-setup.exe` 156,873,071 B（SHA256 `cc825a1c6eb929e1f388d02c07b2c1f6cc2b6efe0b6479b66bc51d27f8078832`）、源码包 `dist/freehand-rs-src-0.2.0.5.zip` 10,313,215 B（SHA256 `eb95e2155eba337cad34ee8b1d4e6f4139e2d65f0f7174a125f4f0b48da9d4b3`）；GitHub Release `v0.2.0.5`。

### 7.49 2026-12-29：点击「插入」后按钮置灰并发布 v0.2.0.6（台账 344）

- 点击排队消息行「插入」后「插入」与「撤回」都置灰（禁用）；成功后保持禁用；未真正出队失败时恢复。
- 验证：全量 `cargo test --workspace --no-fail-fast` **2,174 passed / 0 failed / 0 ignored（138 个结果集）**；桌面 37/37；前端 25/25；fmt/clippy/三门禁通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.6_x64-setup.exe` 156,873,248 B（SHA256 `52dacd44df56e5fe429d3473a6d68fd7c0f3207af331a439aa0874686cf07c99`）、源码包 `dist/freehand-rs-src-0.2.0.6.zip` 10,316,840 B（SHA256 `6a91527ff030583a7b6d4338f103c82b0637c7a973b8fb9cf18fbf1d174420b1`）；GitHub Release `v0.2.0.6`。

### 7.50 2026-12-29：安全加固、控制层抽取与等价强类型化并发布 v0.2.0.8（台账 345）

- 安全：审批门按命令位置判定并默认开启（命令替换/深度嵌套 fail-closed）；Windows 凭据默认 DPAPI 加封；trace 权限收紧；`safepath` 写删改为目录句柄相对操作（Unix `openat` / Windows `NtCreateFile`）。
- 结构：新增 `freehand-control` 控制层 crate；`freehand-cli` 的 ACP/live 不再依赖 `freehand-server`，`tui`/`server`/`workbench` 均为可选 feature；配置键常量 + `Settings`、`ItemKind`、`EventKind`（providers SSE 事件名）等价强类型化；`env.ps1` 默认使用 `E:\fh-target`。
- 验证：全量 `cargo test --workspace --no-fail-fast` **2,182 passed / 0 failed / 0 ignored（140 个结果集）**；桌面 37/37；前端 25/25；fmt/clippy/三门禁通过。
- 发布：安装包 `dist/installer/FreeHand_0.2.0.8_x64-setup.exe` 156,911,714 B（SHA256 `b94481692ddbfda9692584c0f09750a1cfa0d3fee4611ab0e174d05833f2bac5`）、源码包 `dist/freehand-rs-src-0.2.0.8.zip` 10,429,365 B（SHA256 `da64c7684d79ebfd2cb3b6389b2a8826708583135052beb5346b73b72b5e4856`）；GitHub Release `v0.2.0.8`。

### 7.51 2026-12-30：上游 0.2.0 → 0.2.1 同步与 v0.2.1 发布（台账 346–348，差异 `docs/18` L-129/L-130/L-131）

- 新上游 `E:\Agent\FreeHand\FreeHand-0.2.1`（`__version__ = "0.2.1"`，CHANGELOG 2026-12-28）；`vendor/freehand-0.2.1` 入库（362 个文件），`UPSTREAM.lock` 重钉 **0.2.1 / 62 文件 / 29,195 行 / tree `39d18259fe87ff09709896dd7956582f207587b9f816290824504f334206720e`**；`docs/27` 符号表按 0.2.1 重生成（267 节）。
- 版本：`VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.1，workspace `Cargo.toml` 与 `Cargo.lock` = 0.2.1，`desktop/package.json` `version`/`freehandProductVersion` = 0.2.1，`tests/fixtures/version.json` = 0.2.1（`APP_VERSION` 回归与上游一致的三段，沿用 `docs/18` L-126 分层）。
- 变更概要：0.2.1 新增 `managed.py`/`pip_updates.py`/`tool_updates.py`/`session_search.py`/`snapshot_gc.py`/`scripts/web_locales.py` 与 14 个 `web/locale-*.js`；包含 `request_user_input: false`、侧栏项目重命名/搜索、`web_sidebar_limits`、运行时长与待答徽标、Markdown 预览/源切换、外部文件 Show in folder/Copy path、桌面右键菜单与任务栏计数、自动更新默认开启与后台安装、Try again 改为 `/api/resume` 续跑、TUI F2 答题与撤回、终端 CJK 选区等。8 个 crate 与 `web/`、`desktop/` 源码已同步，前端 41 文件（10 全等 + 29 补丁含 14 locale 品牌改名 + 2 本地新增）。
- 门禁/文档：`crates/freehand-gates` 验收锚点随 0.2.1 重构更新（P0-DR-05 `agent/submit.rs`、A-M6-07 `hub.static_files.lookup(&original)`、A-M9-05 `submit_with_images`）、`docs/10` 测试计数同步、README 静态 `#[test]` 计数同步、`parity/guard/manifest.json` 重录；初版验收 45 auto-pass / 73 existence / 1 manual（`A-M9-06` 待 0.2.1 parity 重录），随后台账 347 用 0.2.1 上游重录并恢复 **46 auto-pass / 73 existence / 0 manual / 0 auto-fail**。
- parity 0.2.1 重录（2026-12-30，台账 347）：从 git 历史 `d7c65f9` 临时恢复台架，以 `FreeHand-0.2.1` + `E:/Agent/FreeHand/.venv` Python 3.13.9 + 工作树 debug `freehand.exe` 重录 124 条基线，生成 `parity/reports/parity-0.2.1-2026-12-30.json`（124/124，0 fail / 0 drift，来源字段与 `UPSTREAM.lock` 一致）；归一化在 0.2.0 基础上补充随机快照 commit id 与 crash seed 落盘等待，`parity/guard/manifest.json` 重录；详见 `parity/reports/README.md`。
- 其余版本字面量收尾已完成（`desktop/package-lock.json`、workbench export 夹具、providers UA、CLI diagnostics 与 server `upstream_0_2_0` 构造参数均跟随 0.2.1）；已按 0.2.1 源码重建并发布 v0.2.1：`FreeHand_0.2.1_x64-setup.exe` 157,769,438 B（SHA256 `86fa79c61f9baac61e83f6e9f954d6a86e6a0176b29c421c62f2bc8d1ba66c99`）、`freehand-rs-src-0.2.1.zip` 13,639,660 B（SHA256 `82182dbef1a849898deead3a817d3f24fb327161370065d585b4e03dba99d334`），无签名 Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.1，标签 `v0.2.1` → `5a06d1d`；提交前审查修复见台账 348。

### 7.52 2026-12-30：上游 0.2.1 → 0.2.2 同步与 v0.2.2 发布（台账 352–355，差异 `docs/18` L-133/L-134/L-135）

- 新上游 `E:\Agent\FreeHand\FreeHand-0.2.2`（`__version__ = "0.2.2"`，CHANGELOG 2026-12-30）；`vendor/freehand-0.2.2` 入库（357 个文件），`UPSTREAM.lock` 重钉 **0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`**。
- 版本：`VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.2，workspace `Cargo.toml`/`Cargo.lock` = 0.2.2，`desktop/package.json` `version`/`freehandProductVersion` = 0.2.2，`tests/fixtures/version.json` = 0.2.2；`docs/27` 符号表按 0.2.2 重生成（268 节）；前端 `patches/web-ui.json` `against` 0.2.2。
- 实现：各 crate 已按 0.2.2 同步（详见 `docs/18` L-133/L-134/L-135 与 `docs/07` 352–355）；差异表记录配置 schema `bash_timeout_s` 1..86400、`keys.answer`、移除 `custom_context`。
- 验收/证据：验收 **90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence / 0 auto-fail**，`A-M9-06` auto-pass；parity 用上游 0.2.2 重录 124 条基线，生成 `parity/reports/parity-0.2.2-2026-12-30.json`（124/124，0 fail / 0 drift），`parity/guard/manifest.json` 重录（217 文件）；全量 `cargo test --workspace --no-fail-fast` **2,426 passed / 0 failed / 0 ignored（150 结果集）**，fmt/clippy/三门禁通过，前端 25/25、桌面 49/49。
- 发布：v0.2.2（标签 `v0.2.2` → `aab8bba`，文档提交 `9fefd3e`）：`FreeHand_0.2.2_x64-setup.exe` 157,951,867 B（SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`）、`freehand-rs-src-0.2.2.zip` 16,377,119 B（SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`）、`update-manifest.json` 192 B + `.sig` 128 B 已 ed25519 签名上传；安装包/运行时无 Authenticode（风险接受）。
- 说明：草稿中的“parity 0.2.2 待重录 / `A-M9-06` manual / 旧版本字面量夹具待收尾 / `ColorDepth::Ansi` 未构造”等中间态均已在 352–355 解决；R7 第七轮源码审查修复见 `docs/07` 356 起与 `docs/16` §7.53。

### 7.53 2026-12-31：R7 第七轮源码审查全量修复与 v0.2.2.1 发布（台账 356–358；差异 `docs/18` L-136/L-137/L-138）

- 运行时：R7-01 会话锁统一平台路径并接线；R7-02 私有原子写；providers TLS 根证书/失败降级/OAuth 回调/超时上限登记；skills 有界读；transcript 编辑恢复单实现；failover 异步状态事务；虚拟尾注避免 transcript 克隆；审批门设备规则/casefold/状态读重试/extras 锁；启动/长会话优化。
- 门禁/证据链：`A-M9-06` 结构化校验、`exec_cargo` 崩溃判定、阈值 119/85-34/78-41、`UPSTREAM.lock` lines 校验、guard 219/45 纳入模型数据文件、128 个 parity 元数据源字段更正、报告 provenance 恢复（hash `274dae68…`）。
- 发布/CI/桌面/文档：release 正式模式拒绝无记录跳过（`-AllowSkipGate -Reason`）、perf fail-closed/15%+绝对余量 + 0.2.2 Windows 实测基线、CI 新增 tools/release-preflight 与依赖补齐、10 项桌面 IPC mock 测试（59/59）、文档/台账/parity README 回写；测试数 2,402/2,425（gates 23）；全量 `cargo test --workspace --no-fail-fast` 2,445 passed / 0 failed / 0 ignored（151 结果集）；验收本机 101 auto-pass / 18 manual / 0 auto-fail（无交互桌面时约 94/25）。
- 发布 v0.2.2.1（2026-12-31，台账 358）：标签 `v0.2.2.1` → `d6d542c`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1；安装包 `FreeHand_0.2.2.1_x64-setup.exe` 158,007,888 B（SHA256 `80a23e0b78a2e9098f5b1e88d73c55d2b1e0365f2cf407d063a0c26940e1cf6c`）；源码包 `freehand-rs-src-0.2.2.1.zip` 16,431,842 B（SHA256 `fd10cf44797999b0cf458d80ee0a3327d7a3dfac7dfe4523c7320943a9b5f1c6`）；`update-manifest.json` 196 B + `.sig` 128 B 已 ed25519 签名上传校验；安装包仍无 Authenticode。

### 7.54 2027-01-02：独立源码评审 F1–F9 全量修复并发布 v0.2.2.6

- 测试/门禁：`find_requires_one_match` 年份硬编码改 `&name[..4]`；验收 `A-M9-05` 静态检查覆盖 `live.rs` + `live/*.rs`（`Repo::source_text`）；`test_stopped_receipt_is_already_idle_and_can_rewind` rewind 前等待 checkpoint turn-end；docs/10 `freehand-cli` 测试数 342→343、README `#[test]` 2,483→2,485 / 2,512→2,514。
- 安全/健壮性：终端门禁状态表清理与 `close` 移除（`pty::terminal_ids`）；`Bearer`/`application/json` ASCII 大小写不敏感；`in_scoped_temp` Unix 属主校验；动态命令名+破坏性参数 fail-closed；CLI 更新强制 Ed25519 清单签名（`ring` + `<manifest>.sig`）。
- 运维：`scripts/clean-test-cache.ps1` 清理 `debug/build/freehand-*` 旧哈希目录。
- 验证：`cargo test --workspace --no-fail-fast` 2,518 passed / 0 failed / 5 ignored（153 结果集）；验收 101 auto-pass / 18 manual / 0 auto-fail。
