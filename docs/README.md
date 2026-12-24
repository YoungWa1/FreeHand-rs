# FreeHand Rust 重构文档

面向：负责把 `microsoft/FreeHand`（Python）重写为 Rust 的实现者。目标读者应当能只读本套文档就写出等价实现，不需要反复翻 Python 源码；需要精确到某一行时，文档给出文件名与行号。

## 当前状态（2026-12-23）

- 2026-12-24 迭代（`docs/30` 第一至十批及补完，完成状态见 `docs/30` §九、台账 `docs/07` 289～299）：审批门绕过加固与桌面首次启动默认 deny、更新通道收紧（无签名不自动安装、打包态忽略本地 feed）、私钥卫生与 `desktop/build` 入库、发布脚本 `-DryRun`、SSE 空行分帧与 `docs/18` 修正；静态测试 1,960、桌面 34/34；第四批含 bash 默认剔除密钥环境变量、桌面默认 DPAPI、actions 固定 SHA、contract.draft 归档、0.1.6.13 基准与 server 复用 core::jsonpy；第五批 `freehand-server` 4 处共享 Tokio runtime（`crates/freehand-server/src/runtime.rs`）；第六批 `blocking::Client` 按超时复用（`workbench/src/http_client.rs`、`cli/auth.rs`）与 `live.rs` worker 共享 runtime；第七批 TUI 上下文压缩 slam 动画（`TranscriptEdit` 事件、`App::slam`、4 行 stage 与结果行入 log）；第八批 Electron 体积分析（`docs/28` §1.1.1）与 200 MB 打包告警；第九批 `electronLanguages` 仅打包 zh-CN/en-US、`Find-VsDevCmd` 优先 vswhere（`env.ps1`）并接入构建脚本、08/09/19/21 四个历史文档归档 `docs/archive/`。
- 版本：`PRODUCT_VERSION = 0.1.6`，`APP_VERSION = 0.1.6.13`；桌面壳 `desktop/package.json` 的 `version = 0.1.6`、`freehandProductVersion = 0.1.6.13`。GitHub Release `v0.1.6.12` / `v0.1.6.13` 已发布（Electron + TypeScript 桌面壳、无签名清单）；`v0.1.6.13` 修复 Electron 自动更新在无签名清单时回退 Release 资产 SHA-256（安装包 168,780,338 B，SHA256 `04a176a7…d47e`，见 `docs/07` 286）。
- 桌面壳：**Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`；electron-builder 解包 + `desktop/installer.nsi` NSIS 安装包；Rust 统一运行时 `freehand-rs.exe` 与 `web/` 随包分发）。原 **Tauri v2** 壳与 `freehand-desktop-core` crate 已于 2026-12-23 删除（`8d5c031`）；文档中仍写 Tauri 的 `05/08/09/10/12/archive/audit` 等章节为历史口径，**现行桌面说明以 `docs/25` §6、`docs/26` §5、`README` 为准**。
- 上游基准：`UPSTREAM.lock` = 0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d7b19e89cbde07c4b10fa67a8d886dd083287d921d6e6a359`（`vendor/freehand-0.1.6`）。
- 门禁（2026-12-24）：`fmt`、`clippy -D warnings`、`cargo test -p freehand-gates --test gates repository_static_checks_pass`、`parity_guard_passes`、`acceptance_gate_passes`（**119 条：25 条实判 auto-pass + 94 条 existence 证据档 + 0 auto-fail**）；前端 `node --test tools/web-tests/*.test.mjs` **25/25**；桌面 `npm test --prefix desktop` **34/34**；Rust 全量 `cargo test --workspace --no-fail-fast` **1,988 passed / 0 failed / 0 ignored（132 个测试结果集）**；静态 `#[test]` 1,960。
- 差分证据：`parity/reports/parity-0.1.6-2026-12-21.json` 124/124（0 fail / 0 drift），`A-M9-06` auto-pass。
- 现行命令入口见 `docs/25` §1/§5；原 Python 工具（`tools/*.py`）已于 2026-12-18 归档（`docs/18` L-87）。本套文档中的历史章节保留当时口径，**以本块与各文档顶部/末尾的“当前”说明为准**。

## 文档地图

| 文档 | 内容 | 何时读 |
|---|---|---|
| [25-build-test-release.md](25-build-test-release.md) | **环境、构建、测试、打包、依赖手册**：本机工具链与 Low IL、`env.ps1`/`build.ps1` 用法、测试环境与排障、NSIS 打包与版本号、依赖约束、CI 对照 | 要编译/测试/出安装包时 |
| [26-security.md](26-security.md) | **用户向安全模型**：能力边界（无沙箱）、信任文件夹、凭据与权限、web 鉴权/预览源、桌面导航守卫、更新与外部请求清单 | 部署/使用/评审安全时 |
| [27-upstream-symbol-map.md](27-upstream-symbol-map.md) | **上游符号映射表**：Rust 注释里的 `agent.Agent.run_turn` 等符号 ↔ vendored 0.1.6（2026-12-22 重生成） 的 `file.py:行号`；由 `cargo test -p freehand-gates --test gates repository_static_checks_pass` 的 `upstream-line-refs` 检查防止注释退回漂移行号（旧 Python 工具已归档） | 追上游升级、定位移植落点时 |
| [28-optimization-opportunities.md](28-optimization-opportunities.md) | **脱离上游约束后的优化机会清单（建议稿）**：性能热点、parity 包袱清理、产品缺口、工程/CI、安全加固、落地迭代顺序与风险 | 规划下一步优化时 |
| [29-iteration-2026-12-22.md](29-iteration-2026-12-22.md) | **2026-12-22 迭代文档**：上一轮迭代项与完成状态 | 查历史迭代时 |
| [30-iteration-2026-12-24.md](30-iteration-2026-12-24.md) | **2026-12-24 迭代文档**：6 份并行审查汇总出的 IT-1～IT-13、决策项与本轮完成状态 | 查当前迭代时 |
| [upstream-0.1.6-review.md](upstream-0.1.6-review.md) | **0.1.6 上游审查长文**（约 123 KB）：逐模块行为复核 | 复核 0.1.6 行为时 |
| [audit/Z-review-and-next-iteration-2026-12-18.md](audit/Z-review-and-next-iteration-2026-12-18.md) | **审查测评与下一轮迭代需求（0.1.5.43 之后，2026-12-18）**：实测基线、上轮清单闭合核对、本轮发现 Z1–Z9（含 3 例偶发测试的根因）、R1–R7 迭代需求与执行顺序 | **下一轮开工前 / 接手第一周** |
| [audit/upstream-update-0.1.6.md](audit/upstream-update-0.1.6.md) | **0.1.6 升级差异总览（2026-12-21）**：新增/变更模块、常量与模块落点 | 看 0.1.6 迁移时 |
| [audit/0.1.6-file-by-file-refactor.md](audit/0.1.6-file-by-file-refactor.md) | 0.1.6 逐文件账本（51 文件） | 升级复核时 |
| [audit/README.md](audit/README.md) | 全部审计报告索引（含 `P`–`Z` 独立审查与 0.1.6 文档） | 找某次审计时 |
| [benchmarks.md](benchmarks.md) | **性能/内存基准**：现行脚本为 `tools/bench-long-session.mjs` 与 `tools/bench-compare.mjs`（旧 `tools/bench.py` 已归档，见 `docs/18` L-87）；2026-12-15 结果表与局限 | 判断性能回归时 |
| [00-overview.md](00-overview.md) | 原项目架构解剖、crate 划分、文件映射、技术选型、不变量 | 开工前必读 |
| [01-alignment.md](01-alignment.md) | 对齐与验收：差分测试体系、四级对齐、fixture 机制、验收命令 | 写第一行代码前 |
| [02-runtime-providers.md](archive/02-runtime-providers.md)（已归档，原位存根） | SSE 解析、四类 provider、格式转换、重试、calltrace | 历史参考（现行门禁见 `docs/25` §5） |
| [02-runtime-agent-loop.md](02-runtime-agent-loop.md) | Agent 状态机、transcript 生命周期、bash 执行、状态行、重试与取消 | 写 runtime 时 |
| [02-runtime-session-auth.md](archive/02-runtime-session-auth.md)（已归档，原位存根） | 会话磁盘布局、设置优先级、context 块、登录与压缩 | 历史参考（现行门禁见 `docs/25` §5） |
| [03-interfaces-cli.md](archive/03-interfaces-cli.md)（已归档） | 15 顶层命令 + mcp 6 二级动作、headless、退出码、环境变量 | 写 CLI 时 |
| [03-interfaces-tui.md](archive/03-interfaces-tui.md)（已归档） | ratatui 界面：键位、斜杠命令、流式渲染、降级 | 写 TUI 时 |
| [03-interfaces-server.md](archive/03-interfaces-server.md)（已归档） | 57 条路由、SSE、静态快照、Bearer/ticket 鉴权 | 写 Web 后端时 |
| [03-interfaces-desktop-tauri.md](archive/03-interfaces-desktop-tauri.md)（已归档） | **历史**：Electron→Tauri v2 迁移；2026-12-23 已迁回 Electron + TypeScript，现行壳见 `desktop/src/*.ts` | 历史参考 |
| [04-modules-extras.md](04-modules-extras.md) | workbench / snapshots / export / mcp / meter / gitflow / connections | 写外围时 |
| [05-plan.md](05-plan.md) | 里程碑、每阶段验收门槛、风险与回滚 | 排期时 |
| [06-playbook.md](06-playbook.md) | 实现总纲：顺序、跨模块契约、验证流水线 | 动手前 |
| `archive/06-impl-*.md`（已归档，共 9 份；索引见 [archive/README.md](archive/README.md)） | 逐模块实现手册（怎么原样实现、怎么验证） | 写某个模块时 |
| [07-reconciliation.md](07-reconciliation.md) | 三方对照规程与已知差异台账 | 改文档/实现后 |
| [08-phase0-frontend-desktop.md](archive/08-phase0-frontend-desktop.md) | **历史（2026-12-23 起桌面壳已改为 Electron + TypeScript）**：阶段调整：先做前端与桌面端（当时为 Tauri），再启动 Rust 重构 | 历史参考 |
| [09-phase0-plan.md](archive/09-phase0-plan.md) | **历史（Tauri 时期）**：Phase 0 详细方案、IPC 契约、进度与实测结论；现行 Electron 壳见 `desktop/`、`docs/25` §6、`docs/26` §5 | 历史参考 |
| [10-master-plan.md](10-master-plan.md) | **总纲：一条主线、顺序、逐项要求** | **第二个读** |
| [11-acceptance.md](11-acceptance.md) | **验收标准：每项怎么验、判据、证据** | **第三个读** |
| [16-upstream-tracking.md](16-upstream-tracking.md) | 上游跟踪：基准锁、升级流程、未闭合项 | 升级上游时 |
| [17-parity-strategy.md](17-parity-strategy.md) | parity 台架策略与"全绿"的限度 | 判断等价性时 |
| [18-implementation-differences.md](18-implementation-differences.md) | **Rust ↔ Python 方法差异登记表（语言约束，不是缺陷）** | **写"看起来怪"的代码、或追上游升级前** |
| [19-vs-upstream-0.1.1.md](archive/19-vs-upstream-0.1.1.md) | **历史（2026-12-10）**：与 0.1.1 快照的逐域还原度对照、未还原点清单（2026-12-10 复核） | 判断"到底还原了多少"时 |
| [20-full-equivalence-implementation.md](20-full-equivalence-implementation.md) | 全量等价实现程序与关闭记录 | 判断“还差什么”时 |
| [21-self-iteration-plan.md](archive/21-self-iteration-plan.md) | 0.1.5 时期的历史迭代计划（已被 audit/Z 取代） | 历史参考 |
| [22-rust-idiom-equivalence.md](22-rust-idiom-equivalence.md) | **Rust 无法照搬时怎么等价实现**：判定四步、16 个案例、反模式、验证配方 | **动手前 / 判断"是否等价"时** |
| [audit/P-independent-review-2026-12-13.md](audit/P-independent-review-2026-12-13.md) | 独立源码审查：实证缺陷、门禁现状、评分、修复记录 | 接手第一周 |
| [audit/Q-upstream-equivalence-2026-12-13.md](audit/Q-upstream-equivalence-2026-12-13.md) | **对照上游 0.1.5 的等价性审查**：46 文件矩阵、已验证点、差异分类、parity 复跑路径 | **判断"是否完全等价"时** |
| [audit/S-scorecard-followup-2026-12-13.md](audit/S-scorecard-followup-2026-12-13.md) | 外部评分卡（R）的修复对照：控制流偏差、触发型缺陷、P2、仍未闭合项 | 接手修复时 |
| [audit/T-independent-review-2026-12-15.md](audit/T-independent-review-2026-12-15.md) | 独立源码审查（2026-12-15）：环境修复、实跑结果、发现项与修复（build.ps1、测试隔离、预览源并发、桌面导航边界） | 接手第一周 |
| [audit/U-external-ports-comparison-2026-12-15.md](audit/U-external-ports-comparison-2026-12-15.md) | 外部两个 Rust 移植（mattritchey/freehand-rust、spgsroot/FreeHand-rs）与本仓库的三方比较：规模、等价性方法、平台、测试、评分与可借鉴项 | 判断竞品/选型时 |
| [audit/V-ports-comparison-2026-12-16.md](audit/V-ports-comparison-2026-12-16.md) | **竞品复评（2026-12-16）**：本仓库 + 6 家同类 Rust 移植（hubbyhh6523、zcg/handfree、spgsroot、Ydjin1984、mattritchey、iamsamyiok）的规模/测试/平台/CI/更新链/文档实测对照、评分与可借鉴项 | 判断定位/竞争与选型时 |
| [audit/W-live-acceptance-checklist-2026-12-16.md](audit/W-live-acceptance-checklist-2026-12-16.md) | **交付/真实冒烟验收清单**：NSIS/便携/Linux musl/install.sh、桌面安装更新、可选层向导/审批/路由、长会话与成对基准、文档一致性 | 发布前核对时 |
| [23-equivalence-state-machines.md](23-equivalence-state-machines.md) | **控制流级对照**：67 个上游分支 → Rust 落点、判定、证据 | **判断分支是否等价时** |
| [24-refactoring-rationale.md](24-refactoring-rationale.md) | **两天重构思路总整理（2026-12-14 ~ 12-15）**：批次轨迹、按主题的纵向线索、协作方式、经验教训、复现配方、未决项 | **接手/复盘/追上游升级前** |

## 当前执行路线

**2026-12-23 Electron + TypeScript 桌面壳迁移与 0.1.6.12/0.1.6.13（台账 `docs/07` 283–285，`docs/18` L-102 附注）**：桌面壳由 Tauri v2 迁回 Electron + TypeScript（`8d5c031`：`desktop/src/*.ts` → `dist/*.js`，electron-builder 解包 + `desktop/installer.nsi` NSIS；删除 `desktop/src-tauri` 与 `crates/freehand-desktop-core`；验收门禁 P0-*/A-M7 锚点同步；前端 `web-src` 增补 transcript 模块）；`e7b3116` 修复解包产物找不到 `freehand-rs.exe`（`findFreehand` 回退 + 构建脚本把运行时/页面复制进 `win-unpacked` 与 Medium 副本）；`v0.1.6.12` 按用户要求无签名发布（仅 `.exe` + 源码 zip，自动更新回退 Release 资产 `sha256`）；随后 `updates.ts` 的 `autoUpdateDecision`/`backgroundDownload` 补齐无签名清单回退（`8ef7102` 台账 285），版本升至 `0.1.6.13`。

**2026-12-21 / 2026-12-22 0.1.6 升级与收尾（台账 `docs/07` 269–272，`docs/18` L-93～L-97）**：0.1.6.0 上游升级（vendor 0.1.6 / 51 文件 / 23,718 行）；R4 复评收尾（OAuth 回调、`upstream_root`、foldRun、`TrustedOrigin`、acceptance unknown 清零）；0.1.6.1 修复桌面检查更新 TypeError，并让 Tauri IPC 携带可信 Origin（仅 `/?desktop=1` 的 CSP 放行 Tauri IPC，普通页面与上游逐字节一致）；0.1.6.2 补齐 48 条中文提示；0.1.6.3 重录 0.1.6 parity（124/124，0 fail / 0 drift，A-M9-06 → auto-pass）、内嵌 model-icons、依赖安全修复（serde_json 1.0.157 / serde 1.0.230）；R5 复评收尾（`--doctor` 版本口径、README 测试数、parity 报告状态、历史标签）。

**2026-12-17 0.1.5.38–0.1.5.43 批次摘要**（台账 `docs/07` 249–256）：0.1.5.38–40 思考语言设置（0.1.5.41 撤回）；0.1.5.39–40 Web UI 思考/正文原生插入 live 回合原位、只读选中复制、每次模型调用前关闭动作组（思考→动作组交替）；0.1.5.41–42 上下文提示词 `context_prompt`（设置→上下文选项卡，≤8192 B，每回合注入、不写 transcript）；0.1.5.42/43 12-17 复评全量修复（`values` 断言、clippy `single_element_loop`、`cargo fmt`、`apply_live_context_prompt` 清空移除 + 3 单测、`package-exe.ps1` 硬前置门禁、bash 提权诊断、B7 prompt-cache 接线 + 端到端测试）；0.1.5.43 去掉每回合体高度上限（整页单一滚动）。验证：fmt / clippy / `xtask check` / `acceptance --strict`（69/0/47/3）通过，全量 124 目标 1,880 通过。

**2026-12-18 审查测评 → R1 全量修（Z1–Z9 + 消息滞留修复）**：先测 0.1.5.43 基线——`fmt`、`clippy -D warnings`、`cargo test -p freehand-gates --test gates repository_static_checks_pass`、`cargo test -p freehand-gates --test gates acceptance_gate_passes`（当时 69/0/47/3）通过，全量 124 目标 1,877 通过 / 3 偶发（`catalog` 端口复用 2 例 + `upstream_server` interrupt/gate 时序 1 例，已定位并修复）。发现 Z1–Z9 后按 R1 全量修：① **消息滞留根因修复**（“发消息无影无踪，再发一条才出来”）：`control/turn.rs` 把收尾（等快照 + 报告变更）移到最后一次取队列之前、收尾后再取一次 inbox/deferred 并继续下一轮，`finish_turn` 的 `take_pending` 收进锁内；新增回归测试 `turn_engine::a_message_sent_while_the_turn_is_settling_starts_the_next_turn`（修复前失败、修复后通过）。② Z1 模块文档、Z2 calltrace 时点、Z3 context_prompt 文案、Z4 README 批次摘要、Z5 CI gates 切 xtask、Z6 打包门禁 CARGO_HOME、Z7 A-M0-02 auto-pass（→ 70/0/46/3）、Z8 catalog 端口竞态、Z9 interrupt 测试竞态全部修完。验证：`fmt`/`clippy -D warnings`/`xtask check`/`acceptance --strict`（70/0/46/3 PASS）通过；全量结果见 `docs/audit/Z` §9.1。详见 `docs/audit/Z-review-and-next-iteration-2026-12-18.md` 与台账 `docs/07` 第 258 条。随后按 R2–R7 全量修：R2 更新链 ed25519 签名（`update-manifest.json` + `.sig`，桌面壳验签后安装）、R3 DPAPI 凭据保护（`freehand_core::secrets`）、R4 前端 i18n Node 测试（`tools/web-tests/i18n.test.mjs`）+ CI `js` job、R5 长会话基准（`benchmarks/long-session-2026-12-18.json`）、R6 calltrace 保留期/上限（14 天 / 512 MiB）+ `freehand-rs --clear-trace`、`withGlobalTauri: false`（shim 改用 `__TAURI_INTERNALS__`，更新对话框文案双语）、R7 `--clear-trace` 测试与 P0-BE-01..07 自动化（`freehand-gates acceptance` 的 `web_boot` 与 `bash_boot` 运行时检查，76 auto-pass / 40 manual）；详见 `docs/audit/Z` §9.2 与台账第 259–262 条。


**2026-12-18 复评 R2 收尾修**（台账 `docs/07` 265，`docs/18` L-85）：修复复评报告（`E:\Agent\FreeHand-rs-复评-2026-12-18-r2.md`，8.6/10）的 6 条低优先级发现——`web --stop` 最多三次探测、仅连接被拒/非本服务才删 `web.json`；桌面更新遇 HTTP 416 续传拒绝时删除残片从头重下（实测 curl 对 416 返回 exit 0 伪成功，改以 `--write-out %{http_code}` 判别）；修复 8 个 Markdown 文件被转义吞掉的字符并新增双侧「Markdown 无控制字符」门禁；`docs/26` 修正 Web ChatGPT 登录陈述并补齐出站/Git 覆盖说明；`ask` 提示转义命令控制字符；清理根目录 `.tmp-wt*.log`。另修 `gate_hook` 启动器测试共用临时目录的偶发失败。验证：fmt / clippy -D warnings / 全量 123 目标 1,907 passed / `xtask check` / `acceptance --strict`（76/0/40/3）/ JS 7/7。

**2026-12-16 Web UI 运行态分段 + 中文贯彻（对上游 0.1.5 的登记偏离）**：用户截图反馈 FreeHand 自带 Web UI“完成后分段、运行中不分段，且设置简体中文未贯彻运行态”。根因均在上游 `web/app.js`/`i18n.js`（与 `vendor/freehand-0.1.5` 逐字节相同）：运行中 `foldRun(live)` 只收工具组、过程文字留块外上方；`liveLabel()` 用模型 description；`running · …` 硬编码且 `.step` 被 i18n 排除。按需求方“按建议修”：运行中改走与完成后相同顺序（过程文字+步骤按序进体、结尾流式答案留外上方、live 体贴底滚动）；块头固定本地化 `Working`/`Stopping…`（工作中/正在停止…）；`i18n.js` 补时长/运行/步骤状态 pattern 并只放开 `.step .status`（模型标题仍原文）。补丁与复核：`patches/web-ui.patch` + `patches/web-ui.json`；`A-M6-09` 改为“上游原文+补丁==本目录”，`selfcheck` 报未登记漂移；`MANIFEST.json` 重算；`docs/18` L-68、`docs/16` §7.33、`docs/11`/`docs/17` 同步；台账第 241 条。真实 Edge CDP 冒烟（运行中/完成后 DOM、中英文往返、历史回放）通过；`selfcheck --strict` 通过、A-M6-06/A-M6-09 auto-pass。

**2026-12-16 全量修复批**：按源码审查清单修复——删掉 `acp.rs` 里两处内嵌 NUL 字节并加门禁；桌面壳加严格 CSP、每个 IPC 命令做调用方 origin 守卫（`trusted_caller` + `guarded_command!`）、`install_update` 本地路径限制为 home/temp 下的安装器文件、`report` 固定写 home；`send_client` 的 WS 状态锁换 `tokio::sync::Mutex`（去掉 4 处 `await_holding_lock`）；`retry::delay_base` 委托 `freehand_core::text::retry_delay_base`；parity fixture 缺失改为失败、依赖缺失的 SKIP 在 `FREEHAND_REQUIRE_DEPS=1` 下改为失败；CI 固定 1.100.1、加 desktop 测试与 `cargo-deny`；README 测试数改由 `selfcheck` 校验；清理 `%SystemDrive%`/verify-out/日志等残留；**Rust 注释中的 3,345 处上游 `file.py:行号` 全部收敛为符号名**（映射表见 `docs/27`，工具 `tools/upstream_symbols.py`）。桌面 IPC 命令对外名恢复为页面调用的原名（`check_updates` 等），内部实现改为 `*_impl`，并加回归测试锁住 shim 的 invoke 名与注册表一致。

**2026-12-15 第十七批：修复 WebView2 “无法创建数据目录”**：`auth::restrict(home, true)` 的目录 ACL 漏了 `(OI)(CI)`，安装器完成页提权拉起的壳创建 `.webview-data`/`shell.log` 时拿到只有 Administrators/SYSTEM 的默认 DACL，WebView2 无法创建 `EBWebView`。已改为目录授予 `用户/SYSTEM/Administrators:(OI)(CI)F`（`docs/18` L-65，新增 1 测，总测试 **1,797**），安装器不再自动拉起应用；本机现场重建 `.freehand-home` 并实测桌面端创建 `EBWebView` 成功（坏目录留在 `.freehand-home.broken-acl-20261215` / `.freehand-home.r15-bad-webview-acl`）。重出 **`FreeHand_0.1.5.17_x64-setup.exe`**（12,071,960 B，SHA256 `e9c2be8b…4e8fd57`）；0.1.5.16 已被取代。见台账 237。

**2026-12-15 第十六批：修复装后启动失败（os error 5）**：0.1.5.15 装后启动报 `could not open …\web.log: 拒绝访问 (os error 5)`——`%LOCALAPPDATA%\FreeHand\.freehand-home` 整个目录被此前的沙箱/异账户身份写坏 ACL，当前管理员连读都读不了。已把坏目录改名隔离为 `.freehand-home.broken-acl-20261215`（数据保留）；`cli/src/web.rs` 新增日志回退（`web.log`→`web-fallback.log`→`Stdio::null`，`docs/18` L-64，新增 1 测，测试总数 1,796）；安装器补清旧每用户安装残留；重出 **`FreeHand_0.1.5.16_x64-setup.exe`**（12,071,576 B，SHA256 `7c5c888b…06a291b`）。已装的 0.1.5.15 在隔离坏 home 后即可正常启动；重装 0.1.5.16 需人工点 UAC。见台账 236。

**2026-12-15 第十五批：安装包改为管理员运行**：按需求方“安装包要有管理员运行”，`installer.nsi` 改为全机器安装（`RequestExecutionLevel admin`、`%ProgramFiles%\FreeHand`、HKLM 卸载项、所有用户快捷方式），`tauri.conf.json` 的 `installMode` 同步 `perMachine`；旧的每用户安装会在升级时先静默卸载。首个管理员包 `FreeHand_0.1.5.15_x64-setup.exe`（12,071,194 B，SHA256 `9092bb30…0029d13`）已被 0.1.5.16 取代。见台账 235。

**2026-12-15 两天总整理**：新增 [24-refactoring-rationale.md](24-refactoring-rationale.md)——把 12-14（契约反抽、错误模型、去重复、五路并行到结构收敛）与 12-15（拍板 #8/#22/#29/#33 → portable-pty/crossterm+arboard/Job Object/killpg/输入层解耦/文档归档 → “修所有”：BOM 对齐 45/45、Medium IL 下全量 0 失败、`/api/models` 去 O(n²)、带图 steer 历史修正）两天按**主题**串起来，给出改动五分类、协作规则、踩坑教训与可复现门禁配方；本 README 的文档地图、状态表、`docs/07` 台账 234、`docs/10` §14、`docs/16` §7.30、`docs/23`/`docs/18` 指针与复评报告 §24 同步更新。

**2026-12-15 第十三批：修所有**：撤销 BOM 剥离对齐上游（parity **45/45**、0 登记/0 未解释）；51 条失败确认为 Low IL 下 Git Bash 不可用，改用 Medium 完整性 + `GIT_CEILING_DIRECTORIES` 复跑：**1,795 = 1,788 通过 / 0 失败 / 7 ignored**；修 `/api/models` efforts 的 O(n²)（5,261 模型目录 >60s → 0.55s）与带图 steer 提升为下一轮时历史丢 `images`/`pictures`；测试时序修正。`docs/18` L-61..L-63、`docs/16` §7.29。

**2026-12-15 第十二批：复核后收口**：PTY 补回 Unix `killpg`（对齐 `terminals.py:98-108`）与 Windows Job Object（`KILL_ON_JOB_CLOSE`，实测孤儿孙进程被清）；#29 输入层解耦（`tui/src/terminal_input.rs` 纯 Parser + `cli/src/tui/platform.rs` 平台层逐块 SAFETY，`cli/src/tui.rs` unsafe 17→0）；#40 全面归档 03-interfaces-* 与 06-impl-* 共 13 件（docs 顶层 21,823→9,647 行，`archive/README.md` 15 件索引）。差异 `docs/18` L-55/L-56/L-59/L-60，`docs/23` §10 更新，`docs/16` §7.28 记录 51 条环境失败与 parity 1 条登记差异的实测说明。

**2026-12-15 第十一批：拍板后实施**：#22 `pty.rs` 平台层换 `portable-pty 0.9`（1429→882 行、unsafe 29→0）；#29 剪贴板原生层换 `arboard`、终端尺寸与 Unix raw mode 换 `crossterm`（事件读取/Windows raw mode 保留手写，原因见 `docs/18` L-56）；#8 保留 `arbitrary_precision` 并补 `core::jsonnum` + 入站 typed + 数字形态矩阵；#33 实测写放大后只加“无变化不写”（7 次/4,832 B → 6 次/3,908 B）。差异 `docs/18` L-55..L-58，状态机表新增 `docs/23` §10，拍板记录与升级复核 `docs/16` §7.27。

**2026-12-14 第十批：锁 API 收口与上游锚点体检**：`core::lock::try_acquire_ordered` 接入 session/agent 的非阻塞会话锁；cli 事件分派全部走 `EventKind`；server 再收 9 处同步 IO，turn worker 异常不再静默；`UPSTREAM.lock` 重钉、`reanchor.py` 体检（1,500 参考点 / 658 可核对 / 174 需人工）落成 `docs/audit/upstream-anchor-drift-2026-12-14.md`，处置口径 `docs/16` §7.25。差异 `docs/18` L-53/L-54。

**2026-12-14 第九批：结构收敛与文档归档**：`freehand-session` 不再依赖 `freehand-agent`（transcript 存储下沉、`core::jsonpy::dumps_indent`）、`TurnCtx` 拆 `TurnIo`/`TurnState`/`TurnEnv`、server 阻塞收口到 `http/blocking.rs` + `controller_async`、路由表拆组分 `merge`、`core/lock.rs` 的 `LockKind`/`acquire_ordered` 接到 providers/cli/workbench、`EventKind` 统一事件名、测试 helper 抽层、`docs/02-runtime-*` 两件归档到 `docs/archive/`。差异 `docs/18` L-46..L-52，上游复核 `docs/16` §7.24，状态机表 `docs/23` 已同步。

**2026-12-14 第八批：并行第二轮**：`agent/src/meta.rs`（31 键常量 + `MetaSnapshot`，`meta.json` 字节不变）、server 8 个路由文件的错误返回统一为 `Result<Response, RouteError>`（约 110 处，envelope 不变）、`core/lock.rs` 新增 `LockKind`/`order`/`acquire_ordered` 与 debug 逆序断言（调用方未动）。全量测试 1,767 项 = 1,709 通过 / 51（环境）/ 7 ignored。

**2026-12-14 第七批：五路并行重构**：5 个子代理分 crate 并行（agent/core、providers、server、cli/tui/desktop、workbench/session），主 agent 统一编译/测试/修错。落地：Usage 解析强类型化、CONNECT 隧道分块读（`Prefixed<S>`）、`Hub::controller_async`、SSE 事件 `Arc<Value>` + hello 同锁、CLI 配置委托 session（修 `context_window` 漂移）、快照暂存 `git add -u`+字面量路径、`SafePath`。差异登记 `docs/18` L-41..L-45；全量测试 1,760 项 = 1,702 通过 / 51（环境）/ 7 ignored。

**2026-12-14 第六批：jsonpy 去重 + SQLite WAL + 构建卫生**：Python-JSON 拼写从两套收敛为一套（`tokens` → `jsonpy`），并以 CPython 生成的夹具（`tests/jsonpy_python.rs`）校验；workbench 的 SQLite 改 WAL + `synchronous=NORMAL` + `user_version`；新增 `rust-toolchain.toml` 与 `deny.toml`，清掉三个零使用的 `thiserror` 声明。

**2026-12-14 第五批：写盘收敛到 `fsutil`**：`freehand_core::fsutil` 新增 `write_atomic_unique`（`.{name}.{pid}.{seq}.tmp` + fsync + 失败清理），transcript、session、settings、`web.json`、`auth.json` 共 7 处写盘统一走它。同时更正上一批的说法：并非所有写盘都缺 fsync，`auth::write_private`、`chatgpt`、`catalog` 原本就有 `sync_all`。

**2026-12-14 第四批：Responses 单遍装配**：`responses_reply` 对同一份 SSE body 的三次解析（observer 转发、`assemble`、`responses_final_response`）合并为一次遍历，新增 `responses_stream::Assembler`（`feed`/`feed_payload`/`finish`），并顺带与上游对齐——终止事件之后的帧不再转发。删除 `responses_final_response`，新增 3 条测试（逐事件等于整体、终止后帧不读、中断消息不变）。

**2026-12-14 第三批：transcript 去克隆、SSE 解码合一、conformance 降级**：`save_transcript` 不再把整份 `items` 克隆成 `Value`（新增 `py_dumps_items`，借用切片直接写 `{"items": …}`，字节与旧路径逐一相同），`last_good` 改 `hard_link`（不支持时回落字节拷贝）；SSE 分帧从 4 份实现收敛为 `sse::Decoder`（`push`/`finish`），`iter_sse` 成为其整体缓冲包装，`send.rs` 的 `pending`+`frame_end` 删除，并新增「任意切分点得到同一事件序列」的属性测试；CI 门禁分级，`parity` 只在 tag / 手动触发时跑（`docs/17` §5.6）。全量测试 1,753 项 = 1,695 通过 / 51 失败（本机环境）/ 7 ignored。

**2026-12-14 第二批：L3 契约与错误模型**：按《无上游约束实现改进评审》§10.5 的顺序落地第一批——`ModelError` 改成 tagged enum（`Transport`/`Status`/`Stream`，`status()` 降为投影，`code` 不再从渲染文本反猜）、retry 三层预算收进 `enum Layer` + `struct RetryPolicy`、`run_turn` 的恢复 if 链抽成纯函数 `classify_recovery -> Vec<Recovery>`、新增 `tools/contract_extract.py` 与 `docs/archive/contract.draft.md`（1,696 个测试按 L1–L4 分层：L4 115 / L3 409 / L2 334 / L1 173 / 待人工 665）。行为等价不变：`display_message`、0/200 投影、恢复分支顺序逐条保留，见 `docs/18` L-40 与 `docs/16` §7.23。

**2026-12-14 首评修复与模型调用差分**：按独立源码测评修完 P0/P1/P2（WS 帧、取消、`Retry-After`、流尾 flush、`connection-models`、workbench 锁、图片覆盖、快照锁、密钥回显、终端恢复、SSE 有界、日志脱敏等），并收口三项：`open-folder` 改用 `ShellExecuteW`（Windows 不再 `xdg-open`/`cmd start`）、`web.json` 复用 `auth::restrict` 收紧 Windows ACL、模型发现请求加地址闸门（拒绝 link-local/元数据地址与重定向，回环与私网放行）。**新增模型调用层的机器差分**：`tools/parity_modelcalls.py` 对同一份 SSE 字节比较上游 `iter_sse`/`read_stream`/`Chat.read_stream`（win32 守卫只在 CLI 入口，纯函数在 Windows 上可 import），实跑 **44/45 一致 + 1 条登记差异（BOM）+ 0 未解释**，并进 CI。门禁：`fmt` / `clippy -D warnings` / `selfcheck --strict` / `acceptance --strict` 全绿；全量测试 1,749 项 = 1,691 passed / 51 failed（本机 MSYS bash 不可用的环境失败）/ 7 ignored。台账 218/219、`docs/18` L-34..L-39、`docs/16` §7.22。
**2026-12-13 独立源码审查与修复**：新增 [audit/P-independent-review-2026-12-13.md](audit/P-independent-review-2026-12-13.md)（约 520 行，含实证缺陷、门禁现状、评分、修复记录与两份对照审查）。当日已按报告修复：截断 GIF 头导致 `tokens::image_size` panic、`copilot_signin` 测试与 consent 行为漂移、TUI 命令分类正则因 look-around 无法编译（重定向被静默误判）、`last_good` 改为原子复制、桌面端启动失败改为对话框而非 panic、项目列表按路径身份去重（Windows 分隔符）、`cargo fmt`/`clippy -D warnings` 全绿、补 `rustfmt.toml`/`clippy.toml`/CI/release profile。门禁现状：`selfcheck --strict` no problems；`acceptance --strict` auto-pass 70 / auto-fail 0 / manual 46 / unknown 3（PASS）；全量测试 112 个二进制、1,734 项、0 failed、7 ignored（2026-12-13 实跑；不含桌面壳）。**上游 0.1.5 已在本机**（`E:\Agent\FreeHand-main\FreeHand-0.1.5`，`selfcheck` 校验 46 文件/tree 通过），但它是不带 Windows 补丁的干净版，在 `win32` 直接拒绝运行；`parity` 依赖的带补丁基线不在本机，因此仍只能引用历史报告——这是唯一未闭合的证据缺口，复跑路径见 `audit/Q` §6。


需求方已调整优先级：**先在现有 Python 项目上把前端做好、用 Tauri 做出桌面端（Phase 0），再启动 Rust 重构（Phase 1）**。详见 [08-phase0-frontend-desktop.md](archive/08-phase0-frontend-desktop.md)。

这套文档仍然是 Phase 1 的完整输入，只是不再是当前执行路径。

**0.1.6.3 安装包（当前，2026-12-22）**：`dist/installer/FreeHand_0.1.6.3_x64-setup.exe`，13,732,619 B，SHA256 `b19bb2db74f02ba6034ec65f5c859e0d4904dccb59345c5e92b1a1c3cb32c011`；包内 `freehand-rs 0.1.6.3 (embedded freehand core 0.1.6)`；标签 `v0.1.6.3 → 8725650`。
**0.1.6.2 安装包（保留）**：`dist/installer/FreeHand_0.1.6.2_x64-setup.exe`，13,600,096 B，SHA256 `845e1174ff47baea42d3eaa024a8a5109d77cd39cae3880a4dedc4613338a8ce`；标签 `v0.1.6.2 → 98e5359`。更早的安装包已不随仓库保留，见 `docs/25` §10。
**0.1.5.17 安装包（2026-12-15，管理员运行/全机器安装 + `web.log` 容错 + WebView2 数据目录 ACL 修复）**：`dist/installer/FreeHand_0.1.5.17_x64-setup.exe`，12,071,960 B，SHA256 `e9c2be8bd537ce4362cfbf36c3d60d94a4c7d74501b927e41ea615fde4e8fd57`。需求方要求安装包必须管理员运行：manifest 为 `requireAdministrator`，安装到 `%ProgramFiles%\FreeHand`，卸载信息写 HKLM（64 位视图），快捷方式写所有用户（`SetShellVarContext all`）；静默升级先卸掉旧的每用户安装并补清残留。本版修复：① `web.log` 打不开时回退 `web-fallback.log`（`docs/18` L-64）；② `auth::restrict` 对 home 目录授予 `用户/SYSTEM/Administrators:(OI)(CI)F`，子项自动继承用户完全控制，修复提权启动时 WebView2 “无法创建数据目录”（`docs/18` L-65）；③ 安装器完成页不再自动以管理员身份拉起 FreeHand。详见台账 235/236/237。

**0.1.5.10 安装包（2026-12-13，桌面端页面缺失修复）**：`dist/installer/FreeHand_0.1.5.10_x64-setup.exe`，12,604,420 B，SHA256 `6155c94a0f0aeff26c89b0b6a5194c27476aa4c5e83e94e3c3214e2644f399c6`。此前的安装包**不带 `web/`**，装完窗口里只有一行 ``Open Freehand with the address `freehand web` printed; this one carries no sign-in.``（`freehand.exe` 找不到 `<exe 同级>\web` → `static_files` 为空 → `/` 落到鉴权分支返回 403 纯文本）。现由 `package-exe.ps1` 暂存页面、`installer.nsi` 安装/卸载 `$INSTDIR\web`、两个 `tauri.*.conf.json` 补 `bundle.resources`；漏页面会直接让打包失败。详见台账 217 与 `docs/16` §7.21。
**0.1.5.9 安装包（2026-12-12，MCP/WS/Harbor 收口）**：`dist/installer/FreeHand_0.1.5.9_x64-setup.exe`，12,218,247 B，SHA256 `0f3fecdcb42a426456d354d2fefb68e722d9aed0e94e2e8fef5939d740c86cb2`；包含 persistent MCP daemon 生命周期、WS HTTP 代理/IPv6、Harbor Rust 容器 runtime（`--harbor-root`）、turn activity 及 hooks/snapshot/workbench/transcript-edit 边界测试。
**0.1.5.8 安装包（2026-12-12，上游服务端测试迁移）**：`dist/installer/FreeHand_0.1.5.8_x64-setup.exe`，12,220,208 B，SHA256 `87a5cf453cd743725d4db00b0421c8182f148ba45942fd6710bf5f9dc08dfab0`；包含 `tests/test_server.py` 的 49/50 条同名 Rust 迁移测试及由此修复的 0.1 基 user 事件、shared 历史、delivered 队列图片、个人 shell 中断、ticket TTL 注入等行为。
**0.1.5 安装包（2026-12-12，深度等价修复）**：`dist/installer/FreeHand_0.1.5.7_x64-setup.exe`，12,209,850 B，SHA256 `2912e5fe65e0e1764bf6c0a003525ec643bbbc5abe6aadd0e73b807348f13530`；包含 turn 生命周期、tool_output、TUI rewind/`!`/模型发现、external watcher、动态主题、输入选区与扩展语法着色。
**0.1.5 安装包（2026-12-12）**：`dist/installer/FreeHand_0.1.5.2_x64-setup.exe`，12,138,865 B，SHA256 `8350485ade575499f973add892029627360cbcdf4f5da7014293ae02cd9dc36f`；后端由当前提交重编，并移除安装器对 `.freehand-home` 的全目录扫描（安装慢的根因，见台账 209）。
**0.1.4 安装包（2026-12-09）**：`dist/installer/FreeHand_0.1.4_x64-setup.exe`，10.85 MB，SHA256 `6a64c84555f463912126138ff0605515a52abffb2eb3866129901e5610daa5d7`；包内后端为 `freehand 0.1.4`（NSIS，per-user 免 UAC）。

**0.1.4 对齐（2026-12-09）**：ticket 鉴权 + web 0.1.4 资产 + 版本升级完成；本地上游补丁已按 `docs/13` §6 重应用；parity 台架改 Bearer/UTF-8 后 **124/124 pass（0 fail / 0 drift）**，报告 `parity/reports/parity-0.1.4-2026-12-09.json`。ACP v1 已实现（initialize/new/load/prompt/cancel/update）；ACP 私有 MCP 与 MCP persistent/alive/socket 属上游 POSIX-only，Windows 目标下 N/A（`docs/18` L-24/L-25）。

**基准变更（2026-12-09）**：`UPSTREAM.lock` 已从 0.1.3 升到 **0.1.4**（47 文件 / 21,888 行，新增 ACP 与 `web/auth.js`）。0.1.3 的 parity/夹具/行号引用全部需要重跑；差异与端口清单见 `docs/audit/G-upstream-0.1.4.md`，参考项目审查见 `docs/audit/F-reference.md`。

**基准版本（2026-12-07 起，历史）**：`UPSTREAM.lock` 已从 0.1.1 升到 **0.1.3**（45 文件 / 20,558 行 / tree `2bb5b71bdec8dec6`）。下游文档中的 `file.py:line` 引用大多仍指向旧基准，2026-12-08 实跑 `selfcheck --strict` 报 1,644 处中 **229 处**符号漂移（仅为 note，不使脚本失败；该数字随文档编辑变动，以最近一次实跑为准）；本次升级的差异清单与补丁重应用见 [13-upstream-patches.md](13-upstream-patches.md) §5，当前状态与未完成项见 [16-upstream-tracking.md](16-upstream-tracking.md) §7 和 [10-master-plan.md](10-master-plan.md) §14。

**2026-12-09 逐文件逐行审查**：五域报告见 `docs/audit/`，去重 **1 P0 / 5 P1 / 10 P2**（台账 193）。首要 P0 是网页/桌面新建会话漏写 `prompt.md`（system prompt 退化为一句兜底）；P1 是 worktree 新建 501、hooks 未实现、steer/WebSocket 未接线、TUI `@file` 补全缺失、`/theme` 空转。审查同时确认 compaction/progress/OAuth/fork 已接线、`FREEHAND_LOCK` 属已裁决不实现。**同日修复**：P0 网页会话漏写 `prompt.md`、worktree 新建 501、hooks 未实现、`!command` 共享失效；随后又补了 TUI `@file` 补全与消息内图片路径附件（上游 `inputs.py`），并把 `style.py` 的调色板/背景判定移植为 `freehand-tui/src/theme.rs`。~~仍剩：WebSocket/steer 生产接线、TUI 颜色层~~（均已关闭：见台账 201/204 与 `docs/20`）。

**Rust 侧同步进度（2026-12-09）**：已按 0.1.3 对齐并提交的模块：core 的 `modelmetadata` 与 Copilot 传输层、providers P0 与 `Provider::Copilot`、agent P0 与 Copilot 发送/取消/凭据、session 存储/派生层、workbench 的 `limits`/`model-metadata`（action 表 19 GET / 18 POST）、server 路由/state/settings/HTML 预览、TUI effort、当时的 14 命令参数与语义、Copilot 的 CLI/Server 用户面；**2026-12-09 又收口了 Vertex/Bedrock/Azure/Foundry 的登录与 provider/auth 逻辑、页面连接面板的 0.1.3 结构（`places`/`address`/`deployment`/`signin`、`copilot` 预设、`models` 操作与保存校验），并修复了“运行命令弹命令框”缺陷（`creation_flags` 覆盖 `CREATE_NO_WINDOW`，见 [18-implementation-differences.md](18-implementation-differences.md) L-1）**。release 可构建（`freehand.exe --version = freehand 0.1.3`），0.1.3 安装包已产出（`dist/installer/FreeHand_0.1.3_x64-setup.exe`，per-user 免 UAC；静默卸载残留 `uninstall.exe` 属沙箱限制，待完全权限复测）；parity 台架 124/124 全绿（2026-12-08，0 fail / 0 drift）。**尚未完成**：安装/卸载与桌面窗口/指针类手工验收（`docs/11` 的 46 条 manual + 3 条 unknown；需在安装版上执行）、代码签名（需私钥）。**2026-12-09 实跑（Windows 完全权限）**：全量 `cargo test --workspace --exclude freehand-desktop` = **104 target / 1567 passed / 0 failed / 5 ignored**；**parity 124/124（0 fail / 0 drift）**，报告 `parity/reports/parity-0.1.3-2026-12-09.json`；`acceptance.py --strict` = **70 auto-pass / 0 auto-fail / 46 manual / 3 unknown（strict PASS）**；**0.1.3 安装包已用当前代码重出**（`dist/installer/FreeHand_0.1.3_x64-setup.exe`，10.69 MB，SHA256 `6d11ea0a82844cb67cc57cefd5fcfeb7da6baf8698c25689c3cf910e4c6002d5`）。**验收口径变更（2026-12-09，需求方决定）**：`A-M9-06` 从「WSL2 上零差异」改为「**Windows 上** L1–L4 零差异」，证据是 Windows 上跑出的 parity 全量报告，由 `tools/acceptance/m9.py` 机械读取；WSL2/Linux 不再出现在任何验收判据里（只用于理解上游原始行为与生成夹具）。**`auto-pass` 不等于手工项通过；parity 全绿只覆盖登记输入，不等于 0.1.3 全量等价。** 语言实现差异见 [18-implementation-differences.md](18-implementation-differences.md)。


**历史基准（2026-12-11 收尾，已被 0.1.6 取代）**：`UPSTREAM.lock` 指向 **0.1.5 / 46 文件 / 22,141 行 / tree `cee8090e57fdf417`**。本轮补齐 compaction 关闭时的 window-edge fallback、422 的 `input[0]` 识别、SSE keep-alive 停滞检测、跨进程会话锁、TUI 控制序列清洗和快照临时失败重试；Windows 原生与 OpenCode 仍作为 Rust 侧扩展保留。定向测试通过，详细状态与仍属平台/架构差异的项见 [13-upstream-patches.md](13-upstream-patches.md) §7、[16-upstream-tracking.md](16-upstream-tracking.md) §7.14。

**0.1.5 安装包（2026-12-11，已被 0.1.5.2 取代；含安装慢的旧扫描，勿用）**：`dist/installer/FreeHand_0.1.5_x64-setup.exe`，12,051,117 B，SHA256 `91ba9cf639201d04f6ff7c6d64bf0e23d701365711046ae4abfd1400df9964a4`；包内后端 `freehand 0.1.5`。当时记录的 workspace 测试为 1626 passed / 0 failed，parity 124/124、0 drift（`parity/reports/parity-0.1.5-2026-12-11.json`）。该安装包由当前工作树重出，包内后端 `freehand 0.1.5`。

**0.1.4.1 安装包（历史）**：`dist/installer/FreeHand_0.1.4.1_x64-setup.exe`，11,911,786 B，SHA256 `6f1515881c32dc1e18543199ba5f8890f918d46af08dbc1b445ec36b035f8600`；包内后端 `freehand 0.1.4.1`。Cargo/Tauri semver 保持 0.1.4 以不破坏上游夹具；产品版本由 `freehand_core::PRODUCT_VERSION` 与 `package-exe.ps1 -ProductVersion` 提供。**2026-12-11 最终实跑**：`cargo test --workspace` 1626 passed / 0 failed / 5 ignored；parity **124/124，0 fail / 0 drift**（`parity/reports/parity-0.1.4-2026-12-11.json`）；`selfcheck --strict` no problems；`acceptance --strict` 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown。

模块级规格由源码逐行调研产出，正文里引用行号指向 `E:\Agent\FreeHand\src\freehand` 下的原始文件。

## 一句话定义这个项目

FreeHand 是一个**极简 agent harness**：约 200 词系统提示、**唯一的 bash 工具**、上下文（transcript）由模型自己编辑，界面只负责把上下文、token、成本、耗时计给你看。它刻意不做 plan 模式、todo 工具、子 agent、自动压缩、审批弹窗——这些"替模型做决定"的功能被明令禁止。

这句话决定了重构时的第一原则：

> **不得在移植期间"顺手改进"。** 模型的可见输入（`prompt.md`、工具描述、状态行、harness 提示、首条消息的上下文块）与协议行为必须逐字一致；否则 Rust 版与原版不可比较，性能/成本对比也就失去意义。

## 交付形态

**四类界面全部实现，没有可选项。** CLI、TUI、Web、Desktop 是同一套 runtime 的四个前端，共享 `freehand-core` / `freehand-providers` / `freehand-runtime` / `freehand-session`：

| 界面 | 入口 | 技术 | 必交付内容 |
|---|---|---|---|
| CLI | `freehand <cmd>` | clap 4 | 15 个顶层命令 + mcp 6 个二级动作；headless 运行与 `--json` 事件流；退出码 0/1/2/130 |
| TUI | `freehand`（无子命令，TTY） | 自绘 ANSI + 原生控制台（Windows VT） | 键位、斜杠命令、流式渲染、Markdown/代码高亮、非 TTY 降级 |
| Web | `freehand web` | axum + **SSE** | GET 30 条 + POST 27 条路由（合计 57）、SSE 首帧与断线补发、静态资源内存快照；浏览器场景前端可零改动 |
| Desktop | 安装包 | **Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`，electron-builder + NSIS；Rust 统一运行时 sidecar） | 窗口/单实例/通知/拖拽（`webUtils.getPathForFile`）、更新检查与后台下载/重启提示；**自动更新校验**：优先验签 `update-manifest.json(.sig)`，无签名清单时回退 Release 资产 `sha256`，两者皆无拒绝安装；本地安装器/非 Release URL 仍需 `FREEHAND_ALLOW_UNSIGNED_UPDATE=1` |

原版 Electron 外壳曾在 2026-12-15 被 Tauri v2 取代；**2026-12-23 已迁回 Electron + TypeScript**（`8d5c031`），前端源码为 `web-src/*.ts`。以下关于 Tauri 适配层的段落为历史说明。

**关于"前端零改动"的准确边界**（此前文档表述过于笼统，已修正）：

- **浏览器场景**：前端可零改动——前提是后端 57 条路由、SSE、静态快照、Bearer/ticket 鉴权全部对齐。**2026-12-16 起的唯一例外**：`app.js`、`i18n.js`、`workbench.js`、`index.html` 有登记本地补丁（运行态分段+中文文案+关于页「安装更新」按钮；`patches/web-ui.patch`、`docs/18` L-68、台账第 241 条），这四份不再与上游 SHA256 全等，改由 A-M6-09 验“上游原文 + 补丁 == 本目录”；其余 21 个文件仍与上游逐一相等。
- **桌面场景**：页面通过 Electron preload 的 `window.freehandDesktop`（`desktop/src/preload.ts`，与前端 `app.ts` 约定一致）访问宿主能力：`platform`、`pickFolder`、`setShortcuts`、`saveAs`、`restartService`、`checkUpdates`、`installUpdate`、`saveUIState`、`ackUIState`、`lastFolder`、`rememberFolder`、`attention`、`focus`、`notify`、`pathFor`、`thumbnailFor`、`onCommand`；语言经 `language` IPC 上报。浏览器场景仍可零改动运行（登记补丁除外）。

前端最初不重写（零依赖、零构建步骤）；2026-12-23 起前端源码已迁入 `crates/freehand-server/web-src/*.ts`，经 `tools/web-types` 的 tsc 类型检查与构建生成 `web/*.js`（见 `docs/07` 第 279 条、`docs/18` L-101）；运行时契约仍以 Rust HTTP/SSE 为准。

## 规模与工作量参考

下表是 0.1.1 基准下的调研快照（当时 `src/freehand` 约 16.5k 行）；0.1.4 基准的权威规模见 `UPSTREAM.lock`：**47 文件 / 21,888 行**（含新增的 Copilot / HTML 预览 / limits / modelmetadata 等模块）。按模块：

| 模块 | 体量 | 职责 | 移植难度 |
|---|---|---|---|
| `runtime/agent.py` | 1701 行 / 97KB | 主循环、定价、配置、tool spec、transcript、bash 执行、状态行 | 高（核心） |
| `runtime/providers.py` | 82KB | 四类 provider 的请求构造与流式解析 | 高（协议细节多） |
| `runtime/auth.py` | 19KB | ChatGPT 登录、token 刷新、auth.json、模型目录 | 中 |
| `runtime/compaction.py` | 11KB | 上下文压缩（默认关闭） | 低 |
| `runtime/calltrace.py` | 9KB | 请求/结果/上下文编辑的审计轨迹 | 低 |
| `runtime/wsclient.py` | 9KB | WebSocket 传输 | 中 |
| `cli.py` | 60KB | 15 个顶层命令 + mcp 6 个二级动作 | 中（面广） |
| `tui.py` + `ui.py` | 240KB | prompt_toolkit + rich 交互界面 | 高（细节最多） |
| `server.py` + `control.py` | 125KB | 浏览器界面的 HTTP/WS 后端 | 中 |
| `session.py` | 47KB | 会话磁盘布局、设置合并、上下文块 | 中 |
| `workbench.py` | 38KB | 工作台状态机与数据契约 | 中 |
| `snapshots/export/gitflow/mcp/meter/...` | ~160KB | 快照、导出、git 辅助、MCP、计量 | 低-中 |

Rust 侧预计 2.0–2.6 万行（不含测试），其中 runtime 约 8–9k 行、界面层约 6–7k 行、外围约 6–8k 行。**不要按 1:1 行数换算**：Python 大量动态 dict 操作在 Rust 会变成显式枚举与 `serde_json::Value`，两侧行数不可直接比较。

## 社区现状（已调研，勿重复）

调研时间 2026-12-03。结论：**没有可直接使用的社区 Rust 实现**。

| 对象 | 状态 | 是否可复用 |
|---|---|---|
| GitHub 搜索 `freehand rust` | 命中的全是"手绘/笔迹"库（perfect-freehand 移植、RustyPad 等），与本项目无关 | 否 |
| `microsoft/FreeHand` 的 31 个 fork | 未逐一枚举（GitHub API 需鉴权），此项为**部分确认** | 未确认 |
| `zylbeyondlimits/freehand-rs` | **已有实现（2026-12-09 复核）**：63 文件，`src/` 约 400KB（单二进制 CLI + 自绘 TUI），MIT；定位 macOS-first，无 server/web/desktop；最后提交 2026-12-03。**不是**上游等价移植，而是按论文重写并“顺手修缺陷” | 设计可参考（`tui/file_index.rs` 的 `@` 补全、`tui/theme.rs`+`palette.rs` 的主题探测、`AUDIT_0_1_0.md` 的 37 点清单）；**不可作 parity 基准**，也不可整段照搬（行为与 0.1.3 不同、macOS-only） |

有价值的外部输入（仅作参考，**对齐基准仍然是 Python 代码**）：

1. **arXiv `2612.02442`《Freehand: The Bitter Lesson Comes to Agent Harnesses》** —— 项目的理论规格。论文与实现必有偏差，只用于解释"为什么这样设计"，不用于判定"行为是否一致"。
2. **`AUDIT_0_1_0.md`（37 点缺陷审计）** —— 第三方梳理的坑，可与 `07-reconciliation.md` 台账交叉验证；是否采纳需逐条回到源码确认。
3. **`RUST_ARCHITECTURE.md`** —— 依赖选型与我们接近（tokio / reqwest+rustls / ratatui / syntect 用 regex-fancy 免 Oniguruma），但平台目标是 macOS-first，与本项目"Windows 原生"相反；crate 划分可借鉴，平台结论不可照搬。

## 已决事项（需求方拍板，实现方照此执行）

| # | 决策 | 含义与代价 |
|---|---|---|
| 1 | **原生支持 Windows** | 属**能力扩张**。上游在 `win32` 直接 `return 2`，本实现必须真正在 Windows 原生跑，因此以下 POSIX 依赖必须替换：`bash -lc`（→ 原生命令执行或内置 shell 选择）、`os.killpg`（→ 进程组/作业对象终止）、`termios`（→ Windows Console API，OSC 11 探测不可用）、`fcntl` 会话锁（→ `LockFileEx`，**注意上游在 Windows 本就不加锁，此处是新增语义，须显式标注**）、剪贴板（pbcopy/wl-copy/xclip 均无 → OSC 52 + Win32 剪贴板 API）、剪贴板取图（上游只实现 darwin/linux）。验收标准见 [05-plan.md](05-plan.md) 的 Windows 专项。 |
| 2 | **跟随上游：前端不偏离原项目** | `web/` 保持上游原样，不为 Tauri 改造。文件拖拽通过**独立 shim 层**桥接（新增文件，不修改 `app.js`）：shim 监听 Tauri 的 `onDragDropEvent`，把路径注入成原前端期望的 `File`/`DataTransfer` 形状。若上游自身改了拖拽实现，本实现跟随上游，删除 shim。 |
| 3 | **workbench 计数以 0.1.3 为准：19 GET / 18 POST** | 0.1.3 新增 `limits`、`model-metadata`（GET）与 `limits-install`（POST），0.1.3 前端真实调用它们（`web/workbench.js`），所以分发表必须是 **19 GET / 18 POST**，回退成 17/17 会让这三个功能 404。旧口径"19 是全站 POST 总数"是 0.1.1 时代的算法（17 个 workbench + 2 条 Web 路由）；按同一算法，0.1.3 是 **18 + 2 = 20**。注意 `docs/03` 的 57 条路由编号（30 GET / 27 POST）是另一套全站计数，两者不要混用。 |
| 4 | **不交付任何重构代码** | 本目录只交付文档。所有实现细节以**规格 + 伪代码 + 逐字字符串**表达；验收机制（夹具生成器）以设计说明形式给出，不提供可运行脚本。 |

## 文档状态

本套文档的模块级规格来自对 Python 源码的逐行调研（8 路并行，全部用 `read` 读全文并标注行号），不是根据 README 或概括写成。凡是尚未从源码确认的点，均标注「待确认/待核对」，不写成断言。

已知的规格与源码之间的冲突，一律**保留冲突并标注**，不做"看起来合理"的调和——实现时以源码为准。

---

## 文档状态（最后一次与代码对齐）

| 文档 | 对齐日期 | 校验方式 |
|---|---|---|
| `00`–`06`（架构/规格/实现手册） | 2026-12-15 | 人工；03/06 的逐行转录件已归档到 `docs/archive/`（原位存根，索引 `archive/README.md`）；行号漂移由 `selfcheck` 提示 |
| `07`（台账）、`10`（总纲）、`16`（上游跟踪） | 2026-12-18 | `selfcheck --strict`（测试数/基线）；`reanchor.py --check` 锚点体检；台账 267、`docs/16` §7.36 |
| `11`（验收） | 2026-12-18 | `cargo test -p freehand-gates --test gates acceptance_gate_passes`（原 Python 版已归档，docs/18 L-87） |
| `27`（上游符号映射） | 2026-12-22 | 按 0.1.6 重生成（`tools/upstream_symbols.py --write-map` 从 git 历史恢复运行；53 模块，行数全部匹配） |
| `13`（上游补丁）、`25`（构建测试发布）、`26`（安全） | 2026-12-22 | 人工：基准 / 门禁 / parity / 发布标签 / 安全模型与 0.1.6 对齐 |
| `17`（parity 策略）、`19`–`21`（对照/计划） | 2026-12-22 | 历史报告 + 人工；`parity-0.1.6-2026-12-21.json` 124/124（0 fail/0 drift），`parity/reports/README.md` 记录重录环境与归一化 |
| `18`（实现差异） | 2026-12-22 | 人工；L-86..L-97（统一运行时、去 Python 化、R4/R5 修复、0.1.6 升级/parity 重录/依赖安全，含上游升级复核点） |
| `22`（Rust 等价方法论） | 2026-12-13 | 人工（案例来自本仓库实测） |
| `23`（状态机对照表） | 2026-12-15 | 人工逐条；两天内 67 → 81 分支（新增 §9 锁顺序、§10 终端 PTY） |
| `24`（重构思路总整理） | 2026-12-15 | 人工；数字均由 `docs/07`/`docs/16` 的实测记录复算 |
| `audit/P`（独立审查） | 2026-12-13 | `cargo fmt --check` / `clippy -D warnings` / 全量测试 |
| `audit/Q`（上游等价性） | 2026-12-13 | `UPSTREAM.lock` 校验 + 命令面/文案对照 + 全量测试 |

> 数字类结论只写在能被命令复算的地方；改动产品代码或测试后，先跑上表的校验命令再改本表。
