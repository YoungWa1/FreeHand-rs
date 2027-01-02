# FreeHand-rs（FreeHand 的 Rust 重写）

这是对 [microsoft/FreeHand](https://github.com/microsoft/FreeHand) 0.2.2 的源码级 Rust 重写：一个把决策交给模型的
agent harness —— 只有一个 `bash` 工具、一份模型自己可编辑的 transcript，以及同一套运行时上的四个前端
（CLI、TUI、Web、Electron + TypeScript 桌面端）。

本仓库是移植项目，不是上游项目本身。测量所用的上游基线锁定在
[`UPSTREAM.lock`](UPSTREAM.lock)（0.2.2，62 个文件，29,785 行）。

## 统一运行时与产品化层（`freehand-rs`）

安装包只带一个运行时 `freehand-rs.exe`（`crates/freehand-extras`），它在进程内包含完整核心 CLI
（`freehand-cli` 作为库）：旁边没有单独的 `freehand.exe`。核心的命令面、协议与文件格式保持不变
（没有 `$FREEHAND_HOME/extras.json` 时就是核心原有行为），包装层开关增加产品化能力：

```powershell
freehand-rs --setup                 # 预设：含 OpenRouter-free（每日预算 50）与 ModelScope（每日预算 2000）
freehand-rs --doctor                # 本机自检（内嵌核心、auth.json、路由/密钥、审批门）
freehand-rs --routes                # 路由池 + 冷却/预算状态
freehand-rs --report                # 本机按路由计数 + 会话统计（无遥测）
freehand-rs --serve [PORT]          # 只读回环状态页（默认 http://127.0.0.1:8787/）
freehand-rs -p "task"               # 经已配置路由池运行；其余参数透传给内嵌核心
freehand-rs --yolo -p "task"        # 单次覆盖审批门（审批门启用时默认模式 "deny"；"ask" 在终端提示）
```

Copilot 是唯一需要外部运行时的可选 provider。原生 Rust 桥 `freehand-copilot-bridge`
（`cargo build -p freehand-extras` 构建，源码 `crates/freehand-extras/src/bin/freehand_copilot_bridge.rs`）
会从可执行文件同级目录被发现（可用 `FREEHAND_COPILOT_BIN` 覆盖），通过 stdio 上的 JSON-RPC 2.0 与官方
Copilot CLI 运行时通信（`copilot --headless --no-auto-update --stdio`，经 `COPILOT_CLI_PATH` 或 `PATH` 查找；
该运行时即 `github/copilot-cli` 发布包）。`FREEHAND_COPILOT_PYTHON` 仍接受官方 Python SDK 适配器
（`uv tool install --python 3.12 "freehand-ai[copilot]"`）。产品中其余部分不需要 Python。

`$FREEHAND_HOME/extras.json` 保存路由（priority、daily_budget、cooldown_s）、默认路由与审批设置，见
`docs/18` L-70 与 `docs/26` §10。路由池非空且未显式传 `--provider/--model` 时，`freehand-rs` 在核心启用请求级
故障转移：401/402/403/404 与配额/认证类错误按状态冷却路由，并在同一次模型调用内切到下一条可用路由；
429/5xx/连接失败沿用 turn 循环的重试预算，连续两次失败后冷却路由；400/413/415/422 与上下文/内容类错误
仍回到核心自身的恢复分支、不做改动；每次尝试都计入该路由的每日预算（非主路由必须有 `model`；只混用同一
transcript API 的路由；Copilot 不参与故障转移）。见 `docs/18` L-71。

**审批门是安全护栏，不是沙箱**：桌面打包版首次启动时若数据目录没有 `extras.json`，会写入默认配置
（`approval.enabled=true`、`mode="deny"`），已有配置不会被覆盖；升级后首次启动同样会补上。
CLI 或从源码运行且没有 `extras.json` 时保持核心原有行为（不装门），可用 `--setup` 或手写 `extras.json` 启用。
命中规则时默认 `deny` 直接拒绝（不提问），`--yolo` 仅本次放行；它不承诺系统级隔离，处理不可信代码请使用容器/虚拟机。

`--serve [PORT]`（默认 8787，也支持 `--serve=PORT` 或 `FREEHAND_RS_SERVE_PORT`）只绑定 `127.0.0.1`，提供
只读 HTML 状态页（`/`）与 JSON（`/api/status`、`/healthz`）：路由计数/预算/冷却、审批模式、会话汇总。
只响应 GET/HEAD，拒绝 Host 不是绑定回环地址的请求，且绝不暴露密钥值、prompt 或 transcript（`docs/18` L-73、`docs/26` §10）。

可选并行子任务：设置 `FREEHAND_SUBTASKS=1` 后模型工具表增加 `subtask`（默认仍只有 `bash`）。同一 turn 内多个
`subtask` 调用并行启动为新的 `freehand-rs -p <task> --json` 子进程（同工作目录/home，继承审批门与连接设置；
`FREEHAND_SUBTASK_CHILD=1` 避免再次参与路由池选择），并发/深度/超时上限由
`FREEHAND_SUBTASK_CONCURRENCY`（默认 4）、`FREEHAND_SUBTASK_MAX_DEPTH`（默认 2）、`FREEHAND_SUBTASK_TIMEOUT_S`
（默认 600，单次 `timeout_s` 1–3600）控制；超时与取消会杀掉子进程树，结果按模型调用原始顺序记录。

## 构建与测试

```powershell
. .\env.ps1                      # 在本机查找 cargo/MSVC/NSIS，不安装任何软件
pwsh -File build.ps1 build       # cargo build（workspace）
pwsh -File build.ps1 test        # cargo test（workspace）；短参数透传：test -p freehand-core
# 环境、构建、测试、打包与依赖的完整手册见 docs/25-build-test-release.md
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
node --test tools/web-tests/*.test.mjs                                                 # 前端测试（25 项）
npm test --prefix desktop                                                              # 桌面 Electron+TS：严格类型检查 + 49 项 Node 测试
cargo test -p freehand-gates --test gates repository_static_checks_pass                # 无 Python 静态门禁：结构/上游校验、NUL 字节、README 测试数、web 清单/补丁重放
cargo test -p freehand-gates --test gates acceptance_gate_passes                       # 验收：docs/11 119 条（本机实测 101 实判 + 18 manual；无交互式桌面时桌面项按跳过记 manual；--strict-all 需无 manual）
cargo test -p freehand-gates --test gates parity_guard_passes                          # 语料守卫：录制哈希、留出隔离、反作弊（无 Python）
```

桌面壳与安装包（Electron + TypeScript，electron-builder 解包 + NSIS）：

```powershell
npm ci --prefix desktop
pwsh -File desktop\scripts\build-desktop.ps1                 # 编译 Rust release 运行时 + Electron 解包应用（含运行时/web）
pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.2.2
# -> dist\installer\FreeHand_0.2.2_x64-setup.exe + version.json
```

> **安装包没有代码签名（Authenticode）**：本项目不做 Authenticode 签名（没有代码签名证书），安装包与其中的 `.exe` 签名均为空，
> Windows 首次运行会弹 SmartScreen「Windows 已保护你的电脑」。**请先核对 SHA256 再安装**：`Get-FileHash -Algorithm SHA256 dist\installer\FreeHand_0.2.2_x64-setup.exe`
> （或 `certutil -hashfile <文件> SHA256`）的 `Hash` 必须等于 Release 页与 `dist\installer\version.json` 里的 `sha256`，
> 一致后在 SmartScreen 里点「更多信息 → 仍要运行」。

## 目录在哪里

| 路径 | 内容 |
|---|---|
| `crates/freehand-core` | 纯辅助：配置、定价、tool spec、Python 兼容 JSON/浮点拼写、锁 |
| `crates/freehand-providers` | SSE、四类 provider 传输、格式转换、重试、calltrace |
| `crates/freehand-agent` | turn 循环、transcript、bash 工具、压缩、hooks、状态行 |
| `crates/freehand-session` | 会话目录布局、设置合并、附件 |
| `crates/freehand-routing` | 路由池配置、每日预算、冷却与失败分类（`--setup`/`--routes`/`--doctor` 的实现体） |
| `crates/freehand-gates` | 仓库门禁：静态检查、验收矩阵、语料守卫（`cargo test -p freehand-gates`） |
| `crates/freehand-cli` / `-tui` / `-server` / `-workbench` | 四个前端库 |
| `crates/freehand-extras` | 统一运行时二进制 `freehand-rs`（内嵌核心 CLI）+ 产品化层：`--setup` 向导、危险命令审批门、路由池、`--doctor/--report` |
| `desktop/` | Electron + TypeScript 桌面壳（`src/*.ts` → `dist/*.js`，`notice.html`、`installer.nsi`、`scripts/package-exe.ps1`）；`npm test` 跑更新/壳契约测试 |
| `docs/` | 架构、逐模块规格、验收标准、审计报告 |
| `tools/` | 基准、打包/发布脚本、前端测试（`tools/web-tests`）与 `crates/freehand-server/web-src` 的 TypeScript 工具链（`tools/web-types`）；静态/验收/parity 门禁在 `cargo run -p freehand-gates --` |
| `vendor/freehand-0.2.2/` | 上游基线本身（MIT，0.2.2 / 62 文件 / 29,785 行），用于无本机 checkout 时核对等价性 |

建议先读 [`docs/README.md`](docs/README.md)（文档地图）、[`docs/00-overview.md`](docs/00-overview.md)（架构）与
[`docs/22-rust-idiom-equivalence.md`](docs/22-rust-idiom-equivalence.md)（Rust 无法照搬 Python 时如何保持等价）。

## 当前状态

- **2027-01-02 发布 v0.2.2.6**（独立源码评审 F1–F9 全量修复：`session_store` 测试年份硬编码、验收门禁 A-M9-05 检查路径、flaky rewind 同步、终端门禁状态表回收、HTTP 鉴权大小写、temp 命名空间属主、动态命令门禁、CLI 更新签名、测试缓存清理脚本；标签 `v0.2.2.6` → `40d92e8`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.6；安装包 `FreeHand_0.2.2.6_x64-setup.exe` 158,088,155 B SHA256 `74b4395fe467190bf851f2c2b90da2ad626e8ad6e7770792162ad4225fb36037`，源码包 `freehand-rs-src-0.2.2.6.zip` 16,610,651 B SHA256 `2d88bb6c00a279a2c540483a8f1af8a8f995baf65a1cb28358515268dd378879`，`update-manifest.json` 196 B / `.sig` 128 B 已 ed25519 签名并上传回读校验；安装包无 Authenticode；全量 `cargo test --workspace --no-fail-fast` 2,518 passed / 0 failed / 5 ignored、验收 101 auto-pass / 18 manual / 0 auto-fail；发布闸门记录见 `dist/release-gate.json`）。
- **2027-01-02 发布 v0.2.2.5**（独立评审 0.2.2.2–0.2.2.5 修复与重构，标签 `v0.2.2.5` → `0ec9e22`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.5；安装包 `FreeHand_0.2.2.5_x64-setup.exe` 158,080,323 B SHA256 `c95a3e96c12df8731941ad0513711039bea646cfa4435cf9ea8e1808bd886c7d`，源码包 `freehand-rs-src-0.2.2.5.zip` 16,602,838 B SHA256 `6aa9d7d84699ae425eebe34fdfa7905982a66c34f5818d663bf9326b0e2fd91f`，`update-manifest.json` 196 B / `.sig` 128 B 已 ed25519 签名并上传回读校验；安装包无 Authenticode；发布闸门记录见 `dist/release-gate.json`）。

- **2026-12-31 独立评审全量修复（0.2.2.2–0.2.2.5）**：按独立源码评审报告分四批落地 P0–P3 修复与回归测试——审批门 `FREEHAND_GATE_POLICY` 不可变策略快照与环境变量 `--yolo` 去信任、`freehand-core::gate` 的 Unix/Windows 命令分类器重写（子 shell/复合命令/包装器/stdin/进程替换/ANSI-C/设备路径归一化，误报去除）、Web/工作台终端行门统一为 fail-closed `TerminalGate`、TUI 输出边界清洗与粘贴过滤、Windows 进程级锁持有表与快照 `guard()` fail-closed、WS `incomplete/failed` 状态透传与 SSE `error` 终态、Windows 系统证书库（ROOT/CA）接入与证书错误判定、OAuth 锁/同源端点/打开策略与 URL userinfo 脱敏、`gitenv` 净化与 MCP 上限/总 deadline、Hub 淘汰竞态与 PTY 写锁/表锁修复、`!command` 与删除/undo 互斥、CSP `frame-src` 收紧、`meta.json` 可信边界与 keepalive/subtask 修复、路由池预留事务与 Copilot 桥加固、safepath 只读/硬链接/FIFO、桌面更新器与缩略图白名单、gates 超时运行器/`A-M4-09`/`guard --record` CI 拒绝/runner/perf-suite 等；版本 `APP_VERSION`/`freehandProductVersion` = 0.2.2.5，`#[test]` 2,483（不含 gates）/2,512（含 gates），桌面 65/65并完成巨型文件拆分（行数豁免清单缩至仅 `freehand-cli/src/lib.rs` 1 项，拆分入口与新增子模块均 ≤1000 行）、`providers` `deployment()`/Anthropic relay 去重、CLI argv 扫描器统一、`acceptance-baseline.json` 按 id 档位回归检查、桌面 `build-manifest.json` 内容哈希、恒真 helper 测试改 `#[ignore]`、以及 compaction 回滚延迟快照/图片冻结快路径/`usage_checkpoint` 流式 SHA-256/流式不常驻 raw body/`StallStream` 缓冲上限的性能优化（本机低完整性环境下依赖 MSYS bash/PTY 的既有用例失败属环境原因，干净 CI 需复跑全量门禁与验收；明细见 CHANGELOG 0.2.2.2–0.2.2.5）。

- **2026-12-31 发布 v0.2.2.1**（第七轮源码审查修复，基于 `v0.2.2`；标签 `v0.2.2.1` → `d6d542c`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1；安装包 `FreeHand_0.2.2.1_x64-setup.exe` 158,007,888 B SHA256 `80a23e0b…1cf6c`，源码包 `freehand-rs-src-0.2.2.1.zip` 16,431,842 B SHA256 `fd10cf44…5f1c6`，更新清单已 ed25519 签名；安装包无 Authenticode）：会话锁按平台接线、`auth.json` 私有原子写、providers TLS/失败降级/OAuth 回调加固、启动与长会话优化、transcript 单实现、failover 异步事务；门禁/证据链加固（`A-M9-06` 结构化校验、runner 崩溃判定、验收阈值收紧、guard 219 文件）、发布闸门与性能 fail-closed/0.2.2 实测基线、桌面 IPC mock 10 项、文档台账同步。

- **2026-12-31 第七轮源码审查全量修复**（未发布；台账 `docs/07` 356–357、`docs/16` §7.53、差异 `docs/18` L-136/L-137/L-138）：修复 R7-01 Windows 会话锁接线、R7-02 `auth.json` 私有原子写、providers TLS 根证书/失败降级/OAuth 回调加固、skills 有界读、transcript 编辑恢复单实现、failover 异步状态事务与 `context_prompt` 虚拟尾注；加固 `A-M9-06` 与 `exec_cargo` 崩溃判定、验收阈值（119/85-34/78-41）、parity guard 纳入模型数据文件（recorded 219/45）、更新 128 个源字段；发布闸门拒绝无记录跳测、`perf-suite` fail-closed/15%+绝对余量并新增 0.2.2 Windows 实测基线；桌面新增 10 项 IPC mock 测试（59/59），验收映射后本机实测 101 auto-pass / 18 manual / 0 auto-fail，静态 `#[test]` 2,483（不含 gates）/2,512（含 gates）；全量 `cargo test --workspace --no-fail-fast` 2,445 passed / 0 failed / 0 ignored（151 个结果集）；文档/台账同步，发布/CI 闸门与 Authenticode 风险接受说明已落档。

- 2026-12-30 上游 0.2.1 → 0.2.2 同步并发布 **v0.2.2**（更新清单已 ed25519 签名，安装包无 Authenticode 证书；Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2，标签 `v0.2.2` → `aab8bba`；台账 `docs/07` 352–355、`docs/16` §7.52、差异 `docs/18` L-133/L-134/L-135）：`vendor/freehand-0.2.2` 入库（357 个文件），`UPSTREAM.lock` 重钉 **0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`**；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION`、workspace `Cargo.toml`/`Cargo.lock`、`desktop/package.json` `version`/`freehandProductVersion`、`tests/fixtures/version.json` 均升 0.2.2；`docs/27` 符号表按 0.2.2 重生成（268 节）；前端 `web/` 对齐 0.2.2 并由 `patches/web-ui.json`（`against` 0.2.2）登记重放；parity 已用上游 0.2.2 重录 124 条基线并生成 `parity/reports/parity-0.2.2-2026-12-30.json`（124/124，0 fail / 0 drift）；`A-M9-06` 恢复 auto-pass；安装包 `dist/installer/FreeHand_0.2.2_x64-setup.exe` 157,951,867 B（SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`，built_at 2026-12-30T20:38:22+08:00），源码包 `dist/freehand-rs-src-0.2.2.zip` 16,377,119 B（SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`）；`update-manifest.json` + `.sig` 已上传并回读校验；全量 2,426 passed / 150 结果集，验收 90 auto/29 manual/0 fail。
- 2026-12-30 上游 0.2.1 同步并发布 **v0.2.1**（无签名清单，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.1，标签 `v0.2.1` → `5a06d1d`）：`vendor/freehand-0.2.1` 入库，`UPSTREAM.lock` 重钉为 0.2.1 / 62 文件 / 29,195 行 / tree `39d18259…`；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION`、workspace Cargo 版本与 `desktop/package.json` 版本为 `0.2.1`；前端 `web/` 对齐 0.2.1（含 14 个 locale 包）并重放 `patches/web-ui.patch`；差异登记见 `docs/18` L-129、台账 `docs/07` 346–348、`docs/16` §7.51；parity 已用 0.2.1 上游重录（124/124，0 fail / 0 drift，`parity/reports/parity-0.2.1-2026-12-30.json`），`A-M9-06` 恢复 auto-pass。安装包 `dist/installer/FreeHand_0.2.1_x64-setup.exe` 157,769,438 B（SHA256 `86fa79c61f9baac61e83f6e9f954d6a86e6a0176b29c421c62f2bc8d1ba66c99`，built_at 2026-12-30T15:31:29+08:00）；源码包 `dist/freehand-rs-src-0.2.1.zip` 13,639,660 B（SHA256 `82182dbef1a849898deead3a817d3f24fb327161370065d585b4e03dba99d334`）。
- 测试：树内 `#[test]` 函数 2,485 个（不含 `freehand-gates` 的 29 个开发者工具测试，含 gates 全树 2,514；由 `cargo test -p freehand-gates --test gates repository_static_checks_pass` 校验）；2026-12-30 上游 0.2.2 同步、验收机械化/CI 性能/发布签名后全量 `cargo test --workspace --no-fail-fast` 实跑 **2,426 passed / 0 failed / 0 ignored**（150 个测试结果集）；此前 v0.2.1 发布时 2,335 passed；2026-12-29 清理后全量 `cargo test --workspace --no-fail-fast` 实跑 **2,174 passed / 0 failed / 0 ignored**（138 个测试结果集；宿主 `FREEHAND_ENCRYPT_AUTH=1`）；
  2026-12-27 上游 0.2.0 同步后全量 `cargo test --workspace --no-fail-fast` 实跑 **2,277 passed / 0 failed / 0 ignored**（150 个测试结果集；无可用 window station 时 Electron 桌面冒烟按 allow-list 打印 `SKIP` 后通过，一条 Unix-only 回归在 Windows 跳过）；此前 2026-12-25 源码级审查 F1–F5 修复新增 17 项回归（core +3、server +10 等），变更 crate 定向测试 **618 passed / 0 failed / 0 ignored**（47 个测试结果集），同日全量 `cargo test --workspace --no-fail-fast` 实跑 **2,074 passed / 1 failed / 0 ignored**（143 个测试结果集；唯一失败为无 GUI 自动化会话下 `freehand-cli` 桌面冒烟 `four_entry_smoke::entry_desktop_window_opens_and_the_backend_outlives_it` 的 Electron 启动环境限制 `0x80000003`，见 `docs/25`）；`fmt`/`clippy -D warnings`/静态门禁/验收门禁/parity guard 通过。2026-12-24 基线：`cargo test --workspace --no-fail-fast` 实跑 **2,058 passed / 0 failed / 0 ignored**（142 个测试结果集；清除桌面壳设置的 `FREEHAND_ENCRYPT_AUTH` 后实跑）；
  前端 `node --test tools/web-tests/*.test.mjs` **25/25**；桌面 Electron + TypeScript `npm test --prefix desktop`
  **65/65**（`desktop/src/*.ts` → `dist/*.js`，`npm run build` 为严格类型检查 + tsc 构建）；
  `fmt` / `clippy -D warnings` / `freehand-gates` 静态门禁、验收门禁（0.2.2 同步并重录 parity 后实跑 119 条：**90 条实判 auto-pass（static 19 / runtime 71）+ 29 条 manual（29 条交互式 GUI/安装器环境项）+ 0 existence + 0 auto-fail**；`--strict-all` 对 29 条 manual 返回失败）与 parity guard 通过；全量 **2,426 passed / 0 failed / 0 ignored（150 结果集）**、前端 25/25、桌面 59/59。
  （静态 `#[test]` 计数 2,485 = 2026-12-30 上游 0.2.2 同步后按树内实测；此口径不含 `freehand-gates` 的 29 个开发者工具测试，含 gates 全树 2,514。此前沿革：2026-12-23 移除 `desktop/src-tauri` 与 `freehand-desktop-core` 两个 Rust 桌面 crate
  后由 1,970 减去其 33 个测试属性，并加上 `freehand-agent/tests/lifecycle_probe.rs` 的 4 个会话生命周期回归测试与
  `freehand-extras` 的 1 个 `FREEHAND_BIN` 自指向回归测试（→ 2,030）；2026-12-24 迭代新增 18 个（审批门绕过样本 2、TUI `!command` 审批门 1、workbench 终端审批门 1、SSE 混合换行分帧 1、bash 默认剔除密钥环境变量 2、TUI 上下文压缩 slam 3、`live` `transcript_edit` 转发 1、google_auth 2、bash 输出脱敏 1、审查修复回归 4）；2026-12-25 F1–F5 回归 +17（→ 2,047）。）
- 等价性证据（2026-12-30 上游 0.2.2 重录）：`parity/reports/parity-0.2.2-2026-12-30.json` 记录了在 Windows 上用上游 0.2.2 重录的差分结果：
  **124/124 pass、0 fail、0 baseline drift**（cli 39 / http 40 / session 5 / fuzz 40），来源字段与 `UPSTREAM.lock` 一致
  （`upstream.version=0.2.2`、`tree_sha256=1f4a9ef5…`、`generated_at`、`source_digest`）；124 条 `parity/baselines` 均为 `source.lock.version=0.2.2`。
  重录使用从 git 历史 `d7c65f9` 临时恢复的 parity 台架、`E:/Agent/FreeHand/.venv`（Python 3.13.9）
  与上游 `FreeHand-0.2.1` 原生 Windows 运行，以及已登记的归一化（`FreeHand-rs` 产品名与本地页面脚本、`context_prompt`、
  CSP `frame-src` 顺序/精确预览端口、`opencode-go` 凭据条目、随机快照 commit id；子进程 TMP/TEMP 指向本机可写目录），
  并等待 crash seed 的 transcript 落盘后再终止以消除崩溃时序抖动，详见 `parity/reports/README.md`。
  限度：parity 只覆盖登记输入，不覆盖上游全部行为。历史 0.1.6 记录为 `parity-0.1.6-2026-12-21.json`（124/124）。
- 上游 0.2.2 已 vendor 并以指纹校验；Rust 注释用上游符号名（如 `agent.Agent.run_turn`）而不是漂移的行号，映射表见
  [`docs/27-upstream-symbol-map.md`](docs/27-upstream-symbol-map.md)，检查器为
  `cargo test -p freehand-gates --test gates repository_static_checks_pass`。等价性审计、控制流矩阵
  （[`docs/23-equivalence-state-machines.md`](docs/23-equivalence-state-machines.md)）与已知缺口见
  [`docs/audit/Q-upstream-equivalence-2026-12-13.md`](docs/audit/Q-upstream-equivalence-2026-12-13.md) 与独立审查
  [`docs/audit/P-independent-review-2026-12-13.md`](docs/audit/P-independent-review-2026-12-13.md)。
- 桌面发布/更新说明（2026-12-23）：桌面壳已为 **Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`，由
  electron-builder 产出解包应用，再由 `desktop/installer.nsi` 打进 NSIS 安装包，与 Rust `freehand-rs` 运行时同装；
  Tauri 壳与 `freehand-desktop-core` crate 已删除）。`v0.1.6.12`、`v0.1.6.13` 与 `v0.1.6.14` 与 `v0.1.6.15`（2026-12-24）按用户要求**无签名清单**发布（不提供 `update-manifest.json`/`.sig`）；`v0.2.0`（2026-12-28，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0`，安装包 157,898,151 B，SHA256 `081a9e8e573c2cce41569b8505b38ffe41066b2960d265a0ec8102af42384c6b`，源码包 `freehand-rs-src-0.2.0.zip` 10,573,532 B，SHA256 `c6b5adeee8a37e81f56858b1facd4033d6d068458d3f376a6704dada23df7af8`（同步上游 0.2.0：57 文件 / 27,297 行；questions 多问题工具、mcp login OAuth、persistent reasoning、/model 跨连接、web 前端对齐等，`docs/18` L-124；产品版本升 0.2.0）；`v0.2.0.1`（2026-12-28，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.1`，安装包 `FreeHand_0.2.0.1_x64-setup.exe` 157,898,012 B，SHA256 `73ec395df7c4c6895206f5f545049a853f0a2fc043431ecb861252f32e2c7d95`，源码包 `freehand-rs-src-0.2.0.1.zip` 10,627,054 B，SHA256 `41c3b1c10c6a50d79555a695400e06f3799ac773551f71cac8e5eb9aae25d916`（auth 测试环境隔离与 OAuth loopback 偶发空响应修复、文档计数/状态清理；`APP_VERSION` = 0.2.0.1，`VERSION`/`PRODUCT_VERSION` 保持 0.2.0）；`v0.2.0.2`（2026-12-28，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.2`，安装包 `FreeHand_0.2.0.2_x64-setup.exe` 157,898,104 B，SHA256 `b6b1e3e8a5f5a5887d690232620563a19aa756cb2429262e00a63a63227fdd2a`，源码包 `freehand-rs-src-0.2.0.2.zip` 10,631,265 B，SHA256 `26c775059faf679fbe23b1c5aa636229df2e8d49609da58d2c28b1d51ef71d35`（修复桌面自动更新：UAC 确认后静默安装并自动重启；`APP_VERSION` = 0.2.0.2）；`v0.2.0.3`（2026-12-29，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.3`，安装包 `FreeHand_0.2.0.3_x64-setup.exe` 156,873,081 B，SHA256 `4bb0c02ac9acccb151d3f6e257074ccbc5eb571320381a217d5eaa4487543fe6`，源码包 `freehand-rs-src-0.2.0.3.zip` 10,311,095 B，SHA256 `440404077b40ad9cb4f7ab94f778eb680630415906972818772ce757bc69bb0d`（移除已下线的常驻层模块并按 0.1.6.15 对照清理文档；运行中输入框默认排队、排队消息行增加「插入」；`APP_VERSION` = 0.2.0.3）；`v0.2.0.4`（2026-12-29，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.4`，安装包 `FreeHand_0.2.0.4_x64-setup.exe` 156,873,073 B，SHA256 `3769927d274774a3680300e311ec45efaf24a790fdd5c272c634f23ec033cc5a`，源码包 `freehand-rs-src-0.2.0.4.zip` 10,311,613 B，SHA256 `964fd660e6eb51c12bdc039036262ba7d7b379b8109ba28972df4a32e8a8c78a`（界面去掉「排队/插入」字样，只保留排队消息行「插入」按钮（撤回左侧）；`APP_VERSION` = 0.2.0.4）；`v0.2.0.5`（2026-12-29，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.5`，安装包 `FreeHand_0.2.0.5_x64-setup.exe` 156,873,071 B，SHA256 `cc825a1c6eb929e1f388d02c07b2c1f6cc2b6efe0b6479b66bc51d27f8078832`，源码包 `freehand-rs-src-0.2.0.5.zip` 10,313,215 B，SHA256 `eb95e2155eba337cad34ee8b1d4e6f4139e2d65f0f7174a125f4f0b48da9d4b3`（修复安装器误删 `freehand-rs.exe`：安装后桌面用安装目录的运行时与新页面；`APP_VERSION` = 0.2.0.5）；`v0.2.0.6`（2026-12-29，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.6`，安装包 `FreeHand_0.2.0.6_x64-setup.exe` 156,873,248 B，SHA256 `52dacd44df56e5fe429d3473a6d68fd7c0f3207af331a439aa0874686cf07c99`，源码包 `freehand-rs-src-0.2.0.6.zip` 10,316,840 B，SHA256 `6a91527ff030583a7b6d4338f103c82b0637c7a973b8fb9cf18fbf1d174420b1`（点击「插入」后「插入」与「撤回」按钮都置灰；`APP_VERSION` = 0.2.0.6）；`v0.1.6.16`（2026-12-27，无签名）`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.1.6.16`，安装包 157,580,537 B，SHA256 `5437a96be147a36265efdc64ed8875a3fda638aeda049b9ce570d9091728920f`（含 R1–R9/S-1–S-7 修复、IT-13 行数门禁、验收实判 46/73），源码包 `dist/freehand-rs-src-0.1.6.16.zip` 8,506,126 B，SHA256 `349181d2547e8bb723af8a7e1c3eaa8a439258c3af7958459fb284ef80bd47cf`；`v0.1.6.13`（2026-12-23 已发布：`https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.1.6.13`，安装包 168,780,338 B，SHA256 `04a176a7f0b7fd03112b2fd3f6c010758e7d71270320e7cfb2df665d8f67d47e`）修复 Electron 更新器：有签名清单时优先验签并用清单 SHA-256，否则回退
  GitHub Release 资产 `sha256`（两者皆无时拒绝自动下载/安装；本地安装器与非本项目 Release URL 仍需
  `FREEHAND_ALLOW_UNSIGNED_UPDATE=1`；签名清单版本旧于当前版本会被拒绝）。Web ChatGPT 登录与 ACP 私有 MCP 使用跨平台
  Rust 实现（Web 与 CLI 共用 OAuth 流程；会话 MCP 服务器持久化到 `.state/acp-mcp.json`，常驻 MCP 代理走回环守护进程），
  均不依赖 POSIX。TUI 颜色块取自上游调色板（`docs/18` L-23）；面向用户的安全模型见
  [`docs/26-security.md`](docs/26-security.md)。

## 许可证

MIT，见 [`LICENSE`](LICENSE)（含上游 microsoft/FreeHand 归属说明）。上游与第三方依赖声明见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)；版本变更见 [`CHANGELOG.md`](CHANGELOG.md)；安全边界与漏洞报告见 [`SECURITY.md`](SECURITY.md)；参与开发见 [`CONTRIBUTING.md`](CONTRIBUTING.md)。
