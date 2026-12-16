# U · 外部两个 Rust 移植项目与本仓库的比较测评（2026-12-15）

对象：
- **A = `mattritchey/freehand-rust`**（本地 `E:\Agent\freehand-rust\freehand-rust-main`；GitHub 12-08 创建，12-10 最后 push，321 commits，fork of microsoft/FreeHand）
- **B = `spgsroot/FreeHand-rs`**（本地 `E:\Agent\freehand-rust\FreeHand-rs-main`；12-05 创建，12-05 最后 push，329 commits，fork of microsoft/FreeHand）
- **C = 本仓库 `E:\Agent\FreeHand-rs`**（2026-12-09 起，本地工作区，无远端）

方法：**只读源码与元数据**（GitHub API 取创建/push 时间、提交数、默认分支；本地 zip 解包后统计行数、测试、依赖、unsafe/panic 面、文档）。两个外部项目**未编译、未运行**（B 自述不支持原生 Windows，A 的 Rust 部分是独立 crate），所以它们的运行期质量只能按源码特征估计。

---

## 0. 一句话结论

| 项目 | 定位 | 完成度 | 主要短板 |
|---|---|---|---|
| **A** mattritchey/freehand-rust | 上游 Python 的 fork + `rust/` 下**两个实验 crate**（rust-anything 机器转写的 provider + 一个 OpenAI-only 的 runtime/TUI 原型） | 原型/研究（~5.9k 行 Rust，25–27 测）；产品主体仍是 Python 0.1.3 | 只覆盖单一 provider 与最小循环，无会话/Web/桌面/鉴权 |
| **B** spgsroot/FreeHand-rs | 上游 **0.1.2** 的**全量原生 Rust 重写**：CLI/TUI/Web/Desktop 全 Rust，Web 前端用 Rust→WASM 重写，带性能与 live 验收报告 | 高（178k 行 Rust，547 测，macOS/Linux） | 停在 0.1.2（上游已 0.1.5）；**不支持原生 Windows**；前端重写偏离上游；prod 面 unwrap/unsafe 偏多；12-05 后停更 |
| **C** 本仓库 | 上游 **0.1.5** 的**字节等价移植**：8 crate + Tauri 壳，保留上游 13k 行 JS 前端，vendored 上游 + 指纹 + parity 台架 | 高（Rust 源码 93k + 测试 57k，1,791 通过/7 ignored，Windows 优先含 NSIS） | 无公开远端/CI 未真跑；缺性能/内存基准报告；自更新弱于 B；文档体量偏大 |

---

## 1. 规模与形态对照

| 维度 | A mattritchey | B spgsroot | C 本仓库 |
|---|---|---|---|
| 基线 | 上游 **0.1.3**（`__version__`，pyproject） | 上游 **0.1.2**（整个仓库无 `0.1.5`/`0.1.4`/`0.1.3` 字样） | 上游 **0.1.5**（`UPSTREAM.lock` 钉住 46 文件/22,141 行 + vendored） |
| 主体语言 | Python 54.6k 行（上游）+ Rust 5.9k 行 | Rust 178k 行（Python 仅 1.5k：测试脚本/夹具） | Rust 150k 行（源码 93k + 集成测试 57k）+ 原样上游 JS 13.2k 行 |
| 结构 | 原仓库不变；新增 `rust/freehand-providers-rs`、`rust/freehand-rs` 两个独立 Cargo 工程 | 根包 `freehand`（单 crate 58k 行：cli/runtime/storage/tui/web/mcp）+ `freehand-web`（WASM，71k 行）+ `freehand-desktop`（Tauri，7.5k）+ `freehand-harbor`（PyO3 基准适配器，2.7k）+ `ci` | 8 crate：core / providers / agent / session / cli / tui / server / workbench（单 crate 最大 3.1k 行）+ desktop（Tauri）+ `web/`（上游 JS） |
| Edition / 工具链 | 2024，rust-version 1.97 | 2024，rust-version 1.98 | 2021，`rust-toolchain.toml` 钉 1.100.1 |
| 依赖风格 | `ratatui`+`crossterm`+`ureq`（同步 HTTP）；providers 用 `pyo3` 暴露成 Python 扩展 | `axum 0.8`、`reqwest 0.13`+**native-tls**、`tokio-tungstenite 0.29`+native-tls、`termwiz`、`pulldown-cmark`、`rusqlite`；浏览器侧 `wasm-bindgen`+`web-sys` | `axum 0.7`、`reqwest`+**rustls**、`tokio-tungstenite`+rustls-webpki、`portable-pty`、`windows-sys`/`libc`、`crossterm`、`arboard`；前端零新依赖（上游 JS） |
| 测试 | 27 个 test 属性；`rust-anything` 录 464 例 + 301 held-out 的 gate | 547 个 test 属性（60 个测试文件 + 若干 inline）；21 个测试用 golden/`include_str!`；8 组 fixtures；4 条 CI 工作流 | **1,757 个 test 属性 → 1,791 通过 / 7 ignored**（115 个测试二进制 + 内嵌单测）；`fmt`/`clippy -D warnings -D undocumented_unsafe_blocks` 零告警 |
| 平台 | 同上游（macOS/Linux，无原生 Windows） | **明确 macOS/Linux；"Native Windows: coming soon"** | **Windows 优先**（Git Bash、Win32 API、ConPTY + Job Object、`taskkill /T`、NSIS 安装包）并保留 Unix 分支 |
| 前端 | 沿用上游 JS | **全部用 Rust/WASM 重写**（`*_wasm.rs`，最大单文件 8.9k 行） | 沿用上游 `web/`（SHA256 清单校验未改动） |
| 桌面 | 无 | Tauri 2.13 + signed updater 插件 + 通知插件 | Tauri 2 + dialog/single-instance + 自写 NSIS 脚本 + 导航守卫 |
| 文档 | `rust/README.md` 约 60 行 | 4.8k 行 md：usage/gateway/security/web-ui/workbench + **迁移验收/性能/内存/live 验收报告** | 30k 行 md：规格 + 实现手册（归档）+ 逐条台账 + 独立审计；README 有完整手册 `docs/25` |
| 活跃度 | 12-08 建，12-10 最后 push；分支 `feat/live-thinking-toolcalls`、`improve/rust-run-bash` | 12-05 建、同日最后 push（329 commits 压缩的一天冲刺）；此后 10 天未更新 | 12-09 ~ 12-15 持续（本地单 commit 工作区，无远端） |
| 许可 | MIT（沿上游） | MIT | MIT |

---

## 2. 分项目剖析

### 2.1 A · mattritchey/freehand-rust —— "机器转写 + 原型 TUI"

**它做了什么**
- 仓库就是上游 Python 的 fork（版本 0.1.3），产品仍走 Python；Rust 只是 `rust/` 下的两块实验：
  1. `freehand-providers-rs`（~2.9k 行）：把 `runtime/providers.py` 的 transcript 转换部分用
     [rust-anything](https://github.com/erkamyaman/rust-anything) **生成/录制**成 Rust，并用 `pyo3` 暴露回 Python。
     README 写明门禁：464 条录制用例 + 301 条 held-out 输入必须逐字一致，外加 fmt/clippy/tests，且检查
     "没有把录制值写死进实现、没有运行时调用、没有启动外部程序"——这是**防退化的差分门禁**，方法论值得借鉴。
  2. `freehand-rs`（~2.6k 行 + 0.8k 测试）：`stream.rs`（SSE/Chat 读取）、`agent.rs`（约 200 行的最小循环）、
     `tools.rs`（bash）、`client.rs`（OpenAI 兼容）、`mock.rs`、`app.rs`（ratatui OpenCode 风格块渲染）。
     README：`cargo test` 25 个测试（Python parity、循环、屏幕、工具）；`--mock` 离线演示。

**评价**
- 优点：范围克制、目标明确（先验证"能不能把 provider 语义用机器转写保真"与"Rust 能不能撑起一个 TUI"），
  录例 + held-out + 防作弊检查的门禁思路清晰；`ureq` 同步客户端 + ratatui 的实现很小、可读。
- 局限：**只实现了 OpenAI 兼容 Chat 这一条路**（无 Responses/Anthropic/Google/Copilot、无鉴权/会话/压缩/快照/Web/桌面）；
  生成式转写（rust-anything）在"上游升级以后重录成本"与"生成代码的可审阅性"上有代价；它没有试图替换 Python 产品。
- 适合借鉴：*门禁形态*（录制语料 + 留出集 + "实现里不许出现录制值/运行时调用"的静态检查），可用于加强 C 的差分台架；
  TUI 的块级渲染细节可作 C 的 TUI 主题/上色项参考（C 自己承认 TUI 尚未上色）。

### 2.2 B · spgsroot/FreeHand-rs —— "全量原生重写，牺牲 Windows 与上游跟踪"

**它做了什么**
- 把上游 0.1.2 的 Python 运行时整体翻成 Rust：`src/` 下 `runtime`（auth/providers/compaction/sse/bash/shellenv/cancel/
  calltrace/user_hooks/benchmark）、`storage`、`tui`、`web`（HTTP + SSE + live + 静态资源）、`mcp`、`cli_*`；
  另有 `crates/freehand-web`（浏览器 UI 用 **Rust→WASM** 重写，wasm-bindgen + web-sys，71k 行）、
  `crates/freehand-desktop`（Tauri，自带 signed updater）、`crates/freehand-harbor`（PyO3，给外部 benchmark harness 用）。
- 质量证据：547 个测试属性、60 个测试文件、golden/`include_str!` 断言、8 组 fixture（chat_requests、anthropic、trace、
  copilot_runtime、tui_input、legacy_profile…）；4 条 GitHub Actions；`docs/security.md` 是一份完整面向用户的安全模型；
  `docs/rust-migration-acceptance.md` 给出 **Python/Electron vs Rust/Tauri 的成对性能与内存测量**（CLI `--version`
  −84.5% 墙钟、headless bash 往返 −55.7%、web 服务启动 −95.2%、headless 进程峰值 RSS −58.5%、Chrome 首字 −35.8%、
  桌面 shell RSS −36.2% 等，注明样本量与局限）；`rust-migration-live-acceptance.md` 给 8 个 live 场景的配对验收结果
  （DeepSeek 网关），并诚实写出"WebSocket upgrade 返回 405，未验证 live steering"。
- 安全：`src/web/http.rs` 明确写 Host/Origin/Content-Type/token 四重校验并用 `subtle::ConstantTimeEq`；
  凭据文件 0600；安全文档列出"无沙箱、模型命令以你权限运行、仓库内容是不可信输入、信任文件夹"等边界，与上游一致。
- 依赖取向：`axum 0.8`、`reqwest 0.13`+**native-tls**（Linux 上即 OpenSSL，Windows 上为 SChannel）、`termwiz`、
  `pulldown-cmark`、`rusqlite`、`wasm-bindgen`；edition 2024、rust-version 1.98。

**评价**
- 优点：**功能面完成度最高的一家**（CLI/TUI/Web/Desktop/MCP/Copilot/基准适配都在 Rust 里，还带 live 验收与性能报告）；
  文档面向用户与工程两侧都完整；性能/内存收益有可复现数据；桌面有 signed updater（C 的无签名自动安装默认拒绝）。
- 局限/风险：
  1. **平台**：原生 Windows 明确"coming soon"（源码里 windows 相关仅 27 处，多为注释/测试；没有 ConPTY/Job Object/安装包）。
     对一台 Windows 为主的环境，这是硬门槛。
  2. **上游版本**：停在 **0.1.2**（12-04），上游已 0.1.5；`0.1.3/0.1.4/0.1.5` 的修正（包括上游新增/改动）不在其中，
     也没有 vendored 上游与逐行等价台架——它是"以 0.1.2 为参考的重写"，不是"可复跑的等价移植"。
  3. **前端重写**：71k 行 `*_wasm.rs`（单文件最大 8.9k 行）替换 15k 行上游 JS，维护面、可审阅性与"与上游 UI 一致"的
     验证成本都显著上升；它只能靠自己的 golden 测，无法做与上游的字节比对。
  4. **生产面 panic/unsafe 偏多**：按源码切掉 `#[cfg(test)]` 后，`src + web + desktop` 约 **350 处** `unwrap/expect/panic!`
     与 **76 处** `unsafe`（C 分别是 44 与 54，且 54 中多为 `SAFETY:` 注释文本、真实块约 30；C 的 clippy 强制该 lint）。
     不是缺陷证明，但说明其错误处理与平台层的"纪律"弱于 C。
  5. **单 crate 巨型文件**：根包单 crate 58k 行，`src/web/http.rs`、WASM 巨文件等不利于隔离与审阅。
  6. **停更**：12-05 之后无提交（截至 12-15 共 10 天），且 329 commits 集中在一天内（"squash 式冲刺"），
     后续跟进上游的能力未知。

### 2.3 C · 本仓库（对照上一份 T 报告 8.3 / 10）

- **强在上游跟踪与等价性**：vendored 0.1.5 + `UPSTREAM.lock` 指纹（`selfcheck`/`acceptance` 机械校验）+ 124 条 parity
  回放 + 45/45 model-call parity + 文档里逐条 `file:line` 锚点与差异登记（`docs/18`）；B 完全没有这层。
- **强在测试与 Windows**：1,791 通过 / 7 ignored（约 B 的 3 倍）；Windows 的 bash/ConPTY/Job Object/NSIS/导航守卫/凭据
  ACL 一条链完整，且 `fmt`/`clippy -D warnings -D undocumented_unsafe_blocks` 零告警；B 无 Windows。
- **强在克制**：保留上游前端与 0.1.5 行为，8 crate 边界清楚（最大 3.1k 行），生产面 panic 面小（44 处，多为例外路径
  的 `expect`），unsafe 全带 SAFETY。
- **弱项**（B 明显更好）：缺性能/内存基准报告（只有"测试数/门禁"而没有"快多少"的可复现数据）；`freehand update`
  目前委托 pip/uv/checkout 指引，B 是原生二进制 + SHA256SUMS 校验 + 签名桌面 updater；用户向安全文档不如 B 成体系；
  仓库无远端、CI 未真跑（B 有 4 条 Actions 且公开）。

---

## 3. 横向评分（10 分制，主观；仅据源码/文档/元数据）

| 维度 | A mattritchey | B spgsroot | C 本仓库 |
|---|---|---|---|
| 与上游的等价性方法学 | 6.0（录例门禁好，但范围只 providers） | 5.0（重写 0.1.2，无等价台架） | **9.5** |
| 功能完成度（对上游 0.1.x） | 3.0（原型） | **8.5**（0.1.2 全覆盖） | 8.0（0.1.5 覆盖，已知 3 个缺口） |
| 平台覆盖 | 3.0（同上游） | 4.5（无原生 Windows） | **9.0**（Windows 优先 + Unix） |
| 测试与门禁 | 6.0 | 7.5 | **9.0** |
| 安全设计与文档 | 4.0 | 8.5 | 8.5 |
| 代码工程化/可维护性 | 7.0（小而清晰） | 6.5（巨型 crate/WASM；panic/unsafe 多） | **8.5** |
| 性能与可实测收益 | —（未测） | **9.0**（成对测量 + live 验收） | 6.0（未做基准） |
| 发布/交付与公开度 | 4.0 | **8.0**（CI、签名 updater、发布脚本） | 6.5（NSIS 已出，无远端/CI 实跑） |
| 文档（规格/用户/工程） | 4.0 | 8.0（用户文档 + 验收报告） | **9.0**（规格+台账+审计，体量偏大） |
| **综合** | **≈5.0** | **≈7.6** | **≈8.3** |

---

## 4. 相互借鉴（建议，不改本仓库当前设计约束）

**从 B 借**
1. **性能/内存基准报告**：用脚本化 loopback provider 成对测 CLI 启动、headless bash 往返、server 启动、页面首字、
   桌面启动与 RSS（B 的 `docs/migration-bench/` 与 `rust-migration-measurements.json` 就是模板，可复现、含样本量/局限）。
2. **自更新的原生路径**：`freehand update` 下载 release 二进制 + `SHA256SUMS` 校验再原子替换（我们的更新目前只是
   识别 installer receipt 或打印 `git pull`）；桌面端若引入签名 updater，可学 B 的"开发构建/未签名不自动安装"。
3. **面向用户的安全模型文档**（`docs/security.md` 的写法：能力边界、无沙箱、不可信仓库内容、`/undo` 不是备份、无遥测与
   外部请求清单）。我们的安全说明分散在 audit 报告里，缺一份用户入口。
4. **MCP / workbench 的浏览器侧行为**如有分歧，可对照 B 的测试清单查漏（但不采信其行为为基准——仍以上游为准）。

**从 A 借**
1. **录制语料 + held-out + 防作弊静态检查**的三件套门禁（B 与 A 都做了差分，A 的"实现里不许写死录制值/不许运行时调
   Python/不许 spawn 程序"尤其适合我们扩充 `tools/parity*` 时的反退化检查）。
2. TUI 的块渲染细节（thinking/tool/answer 折叠与展开）可作为补上"TUI 主题与上色"缺口的参考。

**不建议学**
- B 的"前端重写为 Rust/WASM"：与本仓库"与上游字节等价、前端原样保留"的核心约束冲突，验证成本高。
- B 的 native-tls：Windows/Linux 都多一层系统 TLS 依赖；我们保持 rustls 单栈。
- A/B 的 edition 2024 / 更高 rust-version：我们钉 1.100.1 的 lint 结论与 CI 一致性优先，无必要不升。

---

## 5. 事实清单（可核对）

- A：`__version__ = "0.1.3"`（`src/freehand/__init__.py`）；`rust/` 下 2 个 crate，Rust 5,920 行，27 个测试属性；
  依赖 `ratatui 0.29`、`crossterm 0.28`、`ureq 2`、`pyo3 0.30`；GitHub created 2026-12-08，pushed 2026-12-10，321 commits，分支
  `feat/live-thinking-toolcalls`、`improve/rust-run-bash`、`main`。
- B：`Cargo.toml` version `0.1.2`、edition 2024、rust-version 1.98；Rust 178,037 行（src 58,117 / freehand-web 71,499 /
  desktop 7,476 / harbor 2,654 / 其余 ci+构建）；547 个测试属性；依赖 `axum 0.8`、`reqwest 0.13 native-tls`、
  `tokio-tungstenite 0.29 native-tls`、`rusqlite 0.43 bundled`、`termwiz 0.23`、`wasm-bindgen 0.2`；GitHub created
  2026-12-05，pushed 2026-12-05，329 commits；README："Native Windows: coming soon"。
- C：`crates/*/src` + `desktop/src-tauri/src` = 92,957 行；`crates/*/tests` = 57,440 行；`web/*.js` = 13,175 行；
  1,757 个测试属性 → 实跑 1,791 通过 / 0 失败 / 7 ignored；生产面（切掉 `#[cfg(test)]` 后）`unwrap/expect/panic!` 44 处、
  `unsafe` 54 处（含 SAFETY 注释文字，实际块约 30）；`Cargo.lock` 573 包；上游 0.1.5（46 文件 / 22,141 行，vendored）。
