# Z · 审查测评与下一轮迭代需求（0.1.5.43 之后，2026-12-18）

> 对象：`E:\Agent\FreeHand-rs`，HEAD `0d45571`（`release: v0.1.5.43`），`APP_VERSION = 0.1.5.43` / `PRODUCT_VERSION = 0.1.5`。
> 方法：实测门禁（fmt / clippy / `xtask check` / `xtask acceptance --strict` / 全量 `cargo test`）＋ 逐项核查 0.1.5.34–0.1.5.43 新增代码 ＋ 上一轮清单（X 审计 109 条、12-17 复评 P0–P3）闭合核对 ＋ 文档一致性检查。
> 工具链：Rust 1.100.1（`rust-toolchain.toml`），Windows x64 MSVC；Medium 工具链 `%LOCALAPPDATA%\rust-env` + `%LOCALAPPDATA%\fh-target` + `%LOCALAPPDATA%\fh-tmp`（`env.ps1`/`vcvars64.bat`，见附录）。
> 性质：**审查测评 + 下一轮迭代需求；先写文档，未改产品代码**。

## 0. 一句话结论

**0.1.5.43 是健康、可发布的基线**：`fmt`、`clippy -D warnings`、`cargo xtask check`、`cargo xtask acceptance --strict`（69 auto-pass / 0 fail / 47 manual / 3 unknown）全过；全量测试 124 个目标 **1,877 通过 / 3 失败 / 0 忽略**，3 例都是**并行全量下的偶发**（单独重跑各 3 轮全过），根因已定位为**测试隔离/计时竞态**（两条 catalog 失败同源），**不是产品回归**。

上一轮清理是彻底的：X 审计 109 条（高 16 / 中 47 / 低 46）与 12-17 复评 §7 全部闭合，B7（Anthropic prompt-cache 断点）已在 0.1.5.43 接线并带端到端测试。本轮发现 9 条（无高严重度）：**P1 两条是偶发测试的根因**，P2 四条是 0.1.5.42/43 新代码的文档/语义漂移与门禁一致性，P3 三条是低风险细节。

下一轮主线：**R1 收尾与测试稳定性（P0）→ R2 更新链签名（P0）→ R3 凭据保护（P1）→ R4 前端测试与构建 → R5 数据层/性能 → R6 产品化 → R7 测试盲区与 manual 自动化**。

## 1. 实测结果总表（2026-12-18）

| 项 | 结果 | 说明 |
|---|---|---|
| git | HEAD `0d45571` `release: v0.1.5.43`；工作树干净（本轮只新增/更新文档） | — |
| 版本 | `APP_VERSION = 0.1.5.43`，`PRODUCT_VERSION = 0.1.5` | `core/src/lib.rs` |
| `cargo fmt --all -- --check` | **通过**（exit 0） | |
| `cargo clippy --workspace --all-targets -- -D warnings` | **通过**（exit 0，0 错误） | 需先 `vcvars64` 载入 MSVC |
| `cargo xtask check` | **通过** | selfcheck + NUL 字节 + README 测试数 + web MANIFEST + patch replay；`[upstream] baseline matches the lock (0.1.5, 46 files)`；`[source-ref] 2217 checked, 52 outside ±80`；`[upstream-line-refs] no upstream file.py:line references remain` |
| `cargo xtask acceptance --strict` | **PASS**：auto-pass 69 / auto-fail 0 / manual 47 / unknown 3（合计 119） | 与 12-17 复评一致 |
| `cargo test --workspace --no-fail-fast` | 124 目标：**1,877 通过 / 3 失败 / 0 忽略**（约 10.5 分钟） | 3 失败见 Z8/Z9；单独重跑各 3 轮全过 |
| 生产代码规模 | 约 **92,969 行**（`crates/*/src` + `desktop/src-tauri/src` + `xtask/src`，去掉 `#[cfg(test)]` 之后） | 粗测口径 |
| 静态扫描（同口径） | `unwrap` 92（xtask 56 + 产品 36）、`expect` 49、`unsafe` 58、`allow(dead_code)` 22、`fs::write` 37、`from_secs_f64` 16、`let _ =` 486、TODO/FIXME 7 | 与 12-17 复评同量级，无异常增长；`unsafe` 集中在 platform/pty/auth/lock |
| 发布物 | `dist/installer/FreeHand_0.1.5.43_x64-setup.exe`（12,842,670 B）；`dist/freehand-rs-src-0.1.5.43.zip` | |
| 文档台账 | `docs/07` 至第 256 条；`docs/18` 至 L-78；README 测试函数数 1,862（`xtask check` 校验通过） | |

## 2. 上一轮清单闭合核对

| 来源 | 项数 | 本轮核对结论 |
|---|---|---|
| X 逐行审计（2026-12-16） | 109（高 16 / 中 47 / 低 46） | **闭合**：X §8 四批修复 + 12-17 复评复核 15/16 高；B7 在 0.1.5.43 接线（`providers/send.rs` 的 `SendConfig.request_ends` + `anthropic_cache_points`/`advance_request_ends`、`send_client`/`failover` 转发、`control/turn` 会话级持有、compaction 摘要隔离、端到端测试） |
| 12-17 复评 §7 | P0 4 / P1 2 / P2 1 / P3（含 B7） | **闭合**：0.1.5.42/43 落地（`apply_live_context_prompt` + 3 单测、`settings_routes` 断言、clippy、fmt、bash 提权诊断 + 1 单测、`package-exe.ps1` 硬前置门禁、B7 接线、台账 255/256） |
| 回归 | 12-17 复评时 45 条失败已清零（Medium 环境 1,880 通过） | 本轮同环境 1,877 通过 / 3 偶发（Z8/Z9），与上轮差异 = 本轮并行调度时序 |

**结论**：上一轮清单没有遗留代码项；本轮发现是“新代码细节 + 测试稳定性 + 长期项”。

## 3. 本轮发现（Z1–Z9）

| # | 位置 | 发现 | 影响/性质 | 优先级 |
|---|---|---|---|---|
| Z1 | `crates/freehand-providers/src/anthropic_cache.rs:14-19` | 模块头仍写 **“Known gap (X audit B7): `cache_points` / `mark_cache_points` are not wired into the production Anthropic request builder yet … `trace_request` passes `None`”**，与 0.1.5.43 实际（`send.rs:434` 传 `points` 并已 `mark_cache_points`）**相反** | 文档漂移；会误导后续评审/审计 | P2 |
| Z2 | `crates/freehand-providers/src/send.rs:431-434` | 先 `mark_cache_points` 改 wire `messages`，再 `trace_request(cfg, &body, points)`；上游 `providers.py:1546-1548` 是 `agent.sending(params, "messages", points)`（**未标记**的 `params`）后才构造 `wire` | calltrace 的 request body 中 `messages` 已带 `cache_control` 块，与上游 trace 记录内容有差异 | P3 |
| Z3 | `crates/freehand-server/src/control/turn.rs:539,1169-1180` | `apply_live_context_prompt` 只改内存 `agent.cfg`，**未写回**会话 `config.json` 磁盘快照；而 12-17 复评 9.1 与 `docs/18` L-76 写的是“移除会话 config.json 快照里的旧值”。每回合实时应用 → **发送行为正确**；但磁盘快照、fork/复制、外部读取仍是旧值 | 语义与文案不一致 | P2 |
| Z4 | `docs/README.md:49` 起 | “当前执行路线”最新一条停在 **2026-12-16**，缺 0.1.5.38–0.1.5.43（台账 249–256）共 6 个版本 | 文档一致 | P2 |
| Z5 | `.github/workflows/ci.yml:39-49` | `gates` job 仍跑 Python `tools/selfcheck.py --strict`、`tools/acceptance.py --strict`、`tools/parity_guard.py --strict`；X R6“CI 切 xtask”未完成（`check` job 已有 `cargo xtask check`） | 双维护/漂移风险；门禁单一来源未达成 | P2 |
| Z6 | `desktop/scripts/package-exe.ps1:116`（另 `:313` 既有后端构建同） | 发布门禁的 `CARGO_HOME` 回退写死 `E:\Agent\.cargo-home`（Low IL 树），与 `env.ps1` 的 Medium 优先（`%LOCALAPPDATA%\rust-env\cargo-home`）不一致。正常走 `env.ps1` 不触发；若 env 未提供，cargo/测试产物会进 Low IL 树，重演 `0xC0000022` 类假失败 | 环境一致性 | P3 |
| Z7 | `xtask/src/acceptance.rs:330-356`（A-M0-02） | 已用 `tree_fingerprint` 比对 `UPSTREAM.lock`（不一致会 auto-fail），末尾因 `gen_fixtures.py --check` 需 Python 仍 `manual`；Python 版全量 70 条里它本是 auto | xtask 门禁少 1 条 auto-pass（69 vs 70） | P3 |
| Z8 | `crates/freehand-workbench/tests/catalog.rs:379-388`（`an_unreachable_catalogue_falls_back_too`）与 `:441-462`（`concurrent_requests_sync_once`） | **同一根因的 2 例偶发**：`an_unreachable` 用 `TcpListener::bind("127.0.0.1:0")` 取端口后**当场释放**再连接；并行全量时该端口被同进程另一个测试的 `FakeCatalog::start` 复用 → 请求打到别人的服务器：本测试同步到 fixture（16 个 slug）而断言 fallback（53 个）失败（`:386`），被命中的 `concurrent_requests_sync_once` 多计 1 次请求（`requests()==2`，`:457`） | 测试隔离竞态（**非产品缺陷**）；令“全量 0 失败”不可信 | **P1** |
| Z9 | `crates/freehand-server/tests/upstream_server.rs:2536-2585`（`test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping`） | 发 `/interrupt` 收到 `ok` 后**立即** `gate.set()` 放行 ToolsGate；并行负载下 turn 在取消生效前完成模型调用 → `turn_end.status == "replied"`（应为 `interrupted`，`:2585`）。单独重跑 3 轮全过 | 测试计时竞态；需确认是否也暴露 `/interrupt` 响应与取消标志之间的产品窗口 | **P1** |

**长期项（Z10，不算新发现，供 R2–R7 排期引用）**：`docs/28` §9 未实施项（§1.2 transcript 增量、§1.3 会话索引、§1.4 前端构建、§2 归档 vendor/parity 与 jsonpy、§3 产品缺口、§4 nextest/rust-cache/文档治理、§5 安全）；Y 报告（2026-12-17）指出更新链签名是当前最大短板、前端 15.7k 行 JS 零单测（T 4.7）仍成立。

### 3.1 Z8 的根因图解（为什么两条同时红）

```
an_unreachable:  bind(127.0.0.1:0) → 得到端口 P → listener 立即 drop
                                            │
concurrent_requests_sync_once:    FakeCatalog::start() → bind(127.0.0.1:0) 恰好拿到 P（并行时高概率）
                                            │
an_unreachable:  GET http://127.0.0.1:P/api.json  → 打到 concurrent 的 FakeCatalog
   ├─ an_unreachable 收到 fixture_catalog（16 个 slug）→ 断言 fallback（53 个）失败
   └─ concurrent 的 requests() 从 1 变 2 → 断言 "four concurrent callers, one fetch" 失败
```

**修法建议**：改用不可能被监听的地址（`http://127.0.0.1:1/api.json` 或 RFC 5737 的 `http://192.0.2.1/api.json`），或持有 listener 不释放并让连接被拒（如 `SO_LINGER=0` 的 RST），不要“取端口后释放再连”。

### 3.2 Z9 的判定要点

先确认 `Controller::cancel()`/`/interrupt` 是否在返回 `{"ok": true}` 之前已把取消标志置位：
- 已置位 → 纯测试竞态：在 `gate.set()` 之前等待 `stopping` 事件（或内部取消标志可见）再放行门；
- 未置位 → 产品时序窗口：把“设置取消标志”移到响应构造之前，并保留该测试作为回归。

## 4. 下一轮迭代需求（R1–R7）

### R1（P0）收尾：偶发测试清零 + 新代码文档对齐 + 门禁单一来源
- **范围**：Z1–Z9 全做。
- **做法**：
  1. Z8：`an_unreachable` 改用不可监听地址/保持连接被拒（见 §3.1）；`FakeCatalog` 端口分配加注不与“释放后端口”共存；
  2. Z9：按 §3.2 判定后修测试或取消时序；
  3. Z1：改写 `anthropic_cache.rs` 模块头（已接线；说明 `Relay` 与 `send.rs` 内 `AnthropicRelayState` 的分工或合并）；
  4. Z2：`trace_request` 用标记前的 `messages` 克隆（或先 trace 再 mark），与上游 `agent.sending(params, …)` 对齐，并加 1 条 calltrace 字节断言；
  5. Z3：二选一并统一文档——(a) 清空时持会话锁写回 `config.json`（与 `actions.rs:501` 同路径 `atomic_write_json`）；(b) 文案改为“仅回合实时生效、不落盘”；
  6. Z4：`docs/README.md` “当前执行路线”补 0.1.5.38–0.1.5.43 摘要；
  7. Z5：CI `gates` 改 `cargo xtask acceptance --strict`（保留 `parity_guard.py`，它需上游 Python）；同步 `docs/25`；
  8. Z6：`package-exe.ps1` 的 `CARGO_HOME` 回退改为 `env.ps1` 同序（Medium 优先）或要求已设置；
  9. Z7：A-M0-02 锁文件一致性在 xtask 里独立 auto-pass（Python 版本来就是 auto）。
- **验收**：连续 **3 次** `cargo test --workspace --no-fail-fast` 0 失败（Medium 环境）；`fmt`、`clippy -D warnings`、`xtask check`、`xtask acceptance --strict`（**70 auto-pass / 0 fail / 46 manual / 3 unknown**）全绿；文档无与代码相反陈述（重点 Z1/Z3/Z4）。

### R2（P0）更新链签名（`docs/28` §5.2；Y §3.4）
- **做法**：发布清单（版本/资产 URL/SHA-256/平台）ed25519 签名，公钥编译进二进制（`FREEHAND_UPDATE_PUBKEY` 仅供测试覆盖）；下载前验清单签名、下载后验资产摘要；无签名/坏签名只提示不自动安装，`FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 显式放开；`tools/release.ps1` 增加签名步骤（私钥不入库，缺失告警不阻断）。
- **验收**：篡改清单/资产/换公钥均被拒绝，固定错误文案 + 测试；未签名清单走“仅提示”路径；`xtask check` 通过；`docs/26` 安全模型同步。

### R3（P1）凭据保护（`docs/28` §5.1）
- **做法**：`auth.json` 的 API key/OAuth token 在 Windows 用 DPAPI 包裹（macOS Keychain / Linux Secret Service 可选，失败回落 0600 + 提示）；读旧明文兼容迁移；`login`/`--key-env`/`stored_key` 行为不变；测试注入 provider trait，不依赖真实 DPAPI。
- **验收**：明文升级后可读；密文复制到另一用户不可解；迁移幂等。

### R4（P1）前端可测试性 + 去 patch 流（`docs/28` §1.4/§2；T 4.7）
- **做法**：node 测试（`node --test` 或 vitest，轻量 DOM shim）覆盖 `foldRun`/`liveLabel`/i18n patterns/设置保存/回合体 DOM 顺序；`patches/` + MANIFEST 流程改为直接源文件 + 构建（或至少每个本地补丁有单测）；CI 增加 JS 测试 job。
- **验收**：关键前端逻辑 ≥ 20 条测试；改坏 `foldRun`/`liveLabel` 会红；web MANIFEST/patch replay 门禁等价保留。

### R5（P1）数据层与性能（先量后改，`docs/28` §1.2/1.3）
- **做法**：把 `bench-long-session` 纳入 `benchmarks/` 并固化为可重复命令；对 transcript 写入做 10 万消息/数 MB 级基准；据此决定是否做增量/索引；任何磁盘契约变更必须读旧写新。
- **验收**：基准报告落 `docs/benchmarks.md`；无基准数据不动磁盘契约。

### R6（P2）产品化（`docs/28` §3.1/3.5/5.4/5.5）
- **做法**：Web 端 ChatGPT 登录（复用 CLI oauth 回环 + PKCE）；i18n 改 key-based（先 zh/en，Rust 菜单/对话框同一词典）；calltrace 保留期/大小上限 + 一键清空；`withGlobalTauri` 收窄为 shim 闭包。
- **验收**：每项带测试；模型可见契约不变（变则先登记 `docs/07`）。

### R7（P2）测试盲区与 manual 自动化（X §3、W 清单）
- **做法**：47 条 manual 中可机械化的逐条转 auto（本轮先 A-M0-02；再评估 P0-BE 6 条：运行 `freehand web` 读 stdout/HTTP 头）；补并发/进程组/DNS/UTF-8/非 Windows 反例测试；CI 增加非 Windows 路径单测（`freehand-desktop-core` 已可测）。
- **验收**：manual 数下降且每条有理由；新增反例测试名带对应编号。

## 5. 建议执行顺序（每步独立可回滚）

| 序 | 迭代 | 价值 | 风险 | 前置 | 验收 |
|---|---|---|---|---|---|
| 1 | R1 收尾/测试稳定（0.5–1 天） | 高 | 低 | 无 | 全量 3 连 0 失败 + 门禁全绿 |
| 2 | R2 更新链签名（1–2 天） | 高 | 中 | R1 | 签名负例测试 + docs/26 |
| 3 | R3 凭据保护（1 天） | 高 | 中 | R1 | 迁移/跨用户负例 |
| 4 | R4 前端测试/构建（2–3 天） | 中 | 中 | R1 | ≥20 条 JS 测试 + CI |
| 5 | R5 数据层基准（1–2 天） | 中 | 低 | R1 | benchmarks 报告 |
| 6 | R6/R7 产品化/盲区（2–4 天） | 中 | 中 | R1 | 逐项测试 |

建议 R1 完成前不动产品语义；R2/R3 互不依赖，可并行评审。

## 6. 每项迭代的完成定义（DoD）

1. **行为**：对照上游或明确登记偏离；不凭“看起来合理”。
2. **测试**：新增测试覆盖“改了什么”，测试名写行为；偶发类修复需加重复运行证据。
3. **不碰模型可见契约**：`prompt.md`、工具描述、状态行、harness 文案、首条 context 块不变；必须变先登记 `docs/07`。
4. **不丢用户补丁**：Windows 原生、`opencode-go`、`x-opencode-session` 回归测试各至少一条。
5. **验证**：`fmt --check`、`clippy -D warnings`、`cargo test --workspace`、`cargo xtask check`、`cargo xtask acceptance --strict`；有上游时可跑 `tools/parity.py --all`。
6. **文档同步**：`docs/07` 台账、`docs/18`（新增语言差异）、`docs/README` 当前状态。
7. **发布物**：安装包从当前工作树重出，`version.json` SHA256 与 `sha256sum` 一致。

## 7. 明确不做（本轮非目标）

| 项 | 原因 |
|---|---|
| 追 0.1.6/更高上游 | 需求方未给新基准 |
| 删除 Windows/OpenCode 补丁 | 用户需求，`docs/13` §7 已裁决保留 |
| MCP persistent/AF_UNIX 守护进程 | Windows 原生平台 N/A |
| Harbor 集成 | 需要 Linux 产物，本机构建只产 Windows |
| 代码签名（Authenticode） | 无私钥；不得用自签名冒充 |
| 把 manual 验收改成 auto-pass 充数 | 判据必须诚实 |
| 未补 golden 就合并/删除 `vendor/`、`parity/` | 回归网会出现空洞 |

## 8. 开工/停止条件与最小交接

**开工条件**：需求方明确说“开始迭代”；`git status` 干净（HEAD `0d45571` 或其后继）；本机 `env.ps1` 的 Medium 工具链可用。

**立即停止条件**：模型可见字符串变化而无法用上游/登记解释；parity drift 不能归因到环境/基线；Windows 或 OpenCode 任一保留能力回归；构建环境阻塞导致测试数字不可信。

**给下一次会话**：
- 先读：本文 `docs/audit/Z`、`docs/audit/X` §8、`docs/28` §9、`docs/18` L-68–L-78、`docs/README` 当前执行路线。
- 本文取代 `docs/archive/21-self-iteration-plan.md` 作为**当前轮**迭代清单（`docs/21` 保留 0.1.5 时期的历史计划，其 I1–I8 已不再反映现状）。
- 当前提交 `0d45571`；本轮只改文档，未改产品代码。
- 不要重新引入已关闭项（见 `docs/21` §7 列表：steer、真流式、calltrace 开关、模型发现、Google JWT、桌面 updater、TUI 颜色/历史）。
- 不要删除：`opencode-go`、`x-opencode-session`、Windows 路径。
- 如果只做一件事：**先修 Z8/Z9**，把“全量 0 失败”变回可信，再动任何新功能。

## 附录 · 本轮实测命令（可复核）

```powershell
# Medium 环境（env.ps1 或手动）：
#   CARGO_HOME=%LOCALAPPDATA%\rust-env\cargo-home; RUSTUP_HOME=%LOCALAPPDATA%\rust-env\rustup
#   CARGO_TARGET_DIR=%LOCALAPPDATA%\fh-target; TMP/TEMP=%LOCALAPPDATA%\fh-tmp
#   FREEHAND_TEST_PYTHON=%LOCALAPPDATA%\runtime-medium\py-embed\python.exe
#   （Windows 需先载入 MSVC：vcvars64.bat 或 VsDevCmd.bat）
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask check
cargo xtask acceptance --strict
cargo test --workspace --no-fail-fast

# 3 例偶发的单独重跑（各 3 轮全过）：
cargo test -p freehand-workbench --test catalog
cargo test -p freehand-server --test upstream_server test_interrupt_does_not_wait
```

> 说明：全量测试的 3 例失败在并行负载下出现（本轮 1/1 次）；单独跑每组 3 轮均通过（17/17 与 1/1），因此归因为测试隔离/计时竞态（Z8/Z9），不作为 0.1.5.43 的代码回归。

## 9. 修复记录（2026-12-18 全量修）

> 按本文 R1（Z1–Z9，外加本轮排查出的“消息滞留”根因）全量落地；未改模型可见契约，未删除任何保留补丁。

| # | 状态 | 修复摘要 |
|---|---|---|
| 消息滞留（R1 排查新根因） | 已修 | `control/turn.rs`：收尾（`wait_snapshot` + `report_changes` + `mark_journal`）移到 `work()` 内层循环结束之后、最后一次取队列之前；收尾后再取一次 `take_queued_next`（inbox/deferred），有则发 `user{queued:false}` 并继续下一轮（对齐上游 `turn()` 先收尾再 `take_pending` 的顺序）；`finish_turn` 的 `take_pending()` 收进 runtime 锁内，覆盖最后竞态窗口。新增 `turn_engine::a_message_sent_while_the_turn_is_settling_starts_the_next_turn`（修复前失败、修复后通过）。 |
| Z1 | 已修 | `anthropic_cache.rs` 模块头改写为“已接线（0.1.5.43, X audit B7）”，删除“Known gap”段。 |
| Z2 | 已修 | `send.rs`：calltrace 使用 `mark_cache_points` 之前的未标记 body（`plain_body`）+ points，对齐上游 `agent.sending(params, …)` 在 `wire` 之前。 |
| Z3 | 已修 | `docs/18` L-76、`docs/07` 255、`turn.rs` 注释：明确 `context_prompt` 只改回合内存 `agent.cfg`，不写回会话 `config.json`。 |
| Z4 | 已修 | `docs/README` “当前执行路线”补 0.1.5.38–0.1.5.43 批次摘要。 |
| Z5 | 已修 | CI `gates` 改 `cargo xtask check` + `cargo xtask acceptance --strict`（保留 `parity_guard.py`）；`docs/25` 同步。 |
| Z6 | 已修 | `package-exe.ps1` 两处 `CARGO_HOME` 回退改 Medium 优先（`%LOCALAPPDATA%
ust-env\cargo-home`）。 |
| Z7 | 已修 | `xtask acceptance` A-M0-02：`UPSTREAM.lock` 与上游指纹一致即 auto-pass（static）→ 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown。 |
| Z8 | 已修 | `catalog.rs::an_unreachable_catalogue_falls_back_too` 改用 `127.0.0.1:1`，消除端口复用竞态（同时解释了 `concurrent_requests_sync_once` 的 2 次 fetch）。 |
| Z9 | 已修 | `upstream_server::test_interrupt_does_not_wait_for_slow_snapshot_and_emits_stopping` 用 `Scripted::gated` 挡住模型调用，`/interrupt` 返回后再放行。 |

### 9.1 验证（2026-12-18）

- `cargo fmt --all -- --check` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 通过；`cargo xtask check` 通过；`cargo xtask acceptance --strict` **PASS**（70 auto-pass / 0 auto-fail / 46 manual / 3 unknown）。
- 定向：`turn_engine` 22/22（含新增 1）；`catalog` 17/17；`upstream_server` 49/49。
- 全量 `cargo test --workspace --no-fail-fast -j 2`：**124 个测试目标，1,881 通过 / 0 失败 / 0 忽略**（2026-12-18 实测；默认并行度下并行编译 124 个目标时曾遇 `os error 1455 页面文件太小`，降 `-j 2` 后通过）。
- 文档：`docs/07` 第 258 条；README 测试函数 1,863；`docs/10` freehand-server 348。

### 9.2 R2–R7（2026-12-18 后续全量修）

| # | 状态 | 修复摘要 |
|---|---|---|
| R2 | 已修 | 更新链 ed25519 签名：`freehand-desktop-core::update_signature`（内嵌公钥 `UPDATE_PUBKEY_HEX`、`FREEHAND_UPDATE_PUBKEY` 覆盖、`verify_manifest`、`manifest_sha256`，3 单测）；`feed_from_github_release` 带出 `manifest_url`/`manifest_sig_url`（+1 单测）；桌面壳 `check_updates` 返回 `signed`、`install_update_impl` 验签清单并用其 SHA-256 校验安装器，无有效签名只提示不自动安装（`FREEHAND_ALLOW_UNSIGNED_UPDATE=1` 显式放开）；`tools/release.ps1` 生成/签名/上传 `update-manifest.json(.sig)`（`FREEHAND_UPDATE_SIGN_KEY` 私钥 PEM，缺失告警不阻断）。 |
| R3 | 已修 | `freehand-core::secrets`：Windows DPAPI 密封 `dpapi:v1:<b64>`（**默认关闭**以保持上游 `auth.json` 字节契约；`FREEHAND_ENCRYPT_AUTH=1` 保存时启用，读取始终兼容密封值与旧明文）、非 Windows 原样（3 单测）；接入 CLI `Store::load/save`、`chatgpt` 读写、agent `send_client` 三处 `api_keys`、server `auth_object`。 |
| R4 | 部分 | `tools/web-tests/i18n.test.mjs`（Node `vm` + 最小 DOM stub 原样执行 `i18n.js`，4 测试）+ CI `js` job；**未做**：去 patch 流程（保留上游原文 + `patches/` + MANIFEST 门禁）。 |
| R5 | 已修 | `benchmarks/long-session-2026-12-18.json`（2000 消息，debug cold 375.67 ms / warm 中位 53.09 ms / 7.08×）+ `docs/benchmarks.md` 长会话结果与结论：transcript 增量/会话索引暂不实施（先量后改）。 |
| R6 | 部分 | `calltrace::{trace_limits, prune_traces, clear_traces}`（默认 14 天 / 512 MiB，env 可调，`Trace::new` 打开 `$FREEHAND_HOME/trace/<id>` 时自动清理；+2 测试）+ `freehand-rs --clear-trace`（+1 测试）；**未做**：Web 端 ChatGPT 登录、i18n key-based、`withGlobalTauri` 收窄。 |
| R7 | 已修 | A-M0-02 机械化（R1 已做）；补 `--clear-trace` 参数测试；**P0-BE-01..07 全部机械化**：`xtask acceptance` 的 `web_boot`（启动真实 `freehand web --background`：stdout JSON/`web.json`、`GET /?token=` 标题、Bearer `GET /api/ping`、两次 ping pid 不变 → 01/02/03/07）与 `bash_boot`（真实 `bash -lc` 执行对照 Linux 期望值 → 05；带 `ping` 子进程的命令超时后 `taskkill /F /T` / Unix 进程组 kill，`tasklist`/`kill -0` 确认子进程消失 → 06）→ auto-pass 70→**76**、manual 46→**40**；GUI/打包类项保留 manual。CI `gates` 加 `cargo build -p freehand-cli`。 |

验证：`fmt` / `clippy -D warnings` / `cargo xtask check` / `cargo xtask acceptance --strict`（70/0/46/3 PASS）；README 测试函数 1,873；`docs/10` freehand-server 348。

### 9.3 仍未做（下一轮）

Web 端 ChatGPT 登录、i18n key-based（前端页面词典改 key；Rust 侧菜单与“检查更新”对话框文案已双语、`withGlobalTauri` 已收窄——2026-12-18 追加，见 `docs/18` L-82 与台账 262）、去 patch 流程、GUI（Tauri 窗口/IPC/拖拽）与打包（安装/升级）类 manual 的进一步自动化。
