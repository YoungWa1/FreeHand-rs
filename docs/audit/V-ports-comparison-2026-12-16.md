# V · FreeHand Rust 移植竞品对比（2026-12-16 复评）

> 是对 12-15 的 [U · 外部两个 Rust 移植项目比较](U-external-ports-comparison-2026-12-15.md) 的更新：本项目当时“无远端/无 CI/无 Release”，
> 一夜之间补齐了公开仓库、CI、Release 链；同时 GitHub 上 12 月又冒出 4 家直接竞品。本表只读源码/元数据（GitHub API 2026-12-16 +
> 本地浅克隆 `--depth 1` 统计），**不编译不运行竞品**；数字以本次实测为准，README 自述另列。

## 0. 结论

| 项目 | 定位 | 实测规模 | 综合（主观 10 分） | 一句话 |
|---|---|---|---:|---|
| **C 本仓库** `YoungWa1/FreeHand-rs` | 上游 **0.1.5** 字节等价移植 + Windows 优先桌面 | Rust **152,171 行**（源码 94,304）+ 上游 JS 1.04 MB；**1,800 测试 / 1,825 实跑通过** | **8.7** | 等价与测试最强、Windows 交付最完整（NSIS/自更新/桌面）；文档与 parity 包袱偏重 |
| **D** `hubbyhh6523/freehand-rs` | **0.1.5** 全量 Rust 重写、单 crate、单二进制 | Rust 86,496 行；478 测试属性（自述 454）；web 40 文件 1.07 MB | **7.4** | 最接近 C 的等价型竞品；快而小，但无 CI、无 parity 台架、桌面继续用 Electron |
| **E** `zcg/handfree` | **0.1.5** 的独立品牌 Rust 实现（自有版本 0.3.24） | Rust 59,716 行；328 测试属性；静态二进制 3 MB(Linux)/6 MB(Win) | **8.0** | 产品化最好（CI+发布流+静态 musl+PowerShell 原生），但有意识放弃桌面/Copilot/图标并改写前端策略 |
| **F** `spgsroot/FreeHand-rs` | **0.1.2** 全量原生重写（WASM 前端、签名更新） | Rust 178k 行（12-15 报告）；547 测试 | **7.0** | 体量与文档最重、性能报告最扎实；停在 0.1.2、无 Windows、12-05 后停更 |
| **G** `Ydjin1984/freehand-rs` | **0.1.3** 俄语 Windows 原生移植（自有版本 1.5.0） | Rust 21,926 行；199 测试；11 unsafe | **6.0** | 纯 Windows、无 Git Bash（PowerShell），TUI 成熟；web/desktop/ACP 未开工，12-10 后停更 |
| **H** `mattritchey/freehand-rust` | 上游 fork + 两个 rust 实验 crate（机器转写） | Rust ~5.9k 行；27 测试；主体仍是 Python 0.1.3 | **3.5** | 研究方法论（录例+held-out+防作弊）有价值；不是产品 |
| **I** `iamsamyiok/freehand-rs` | “FreeHand 理念”的**再创作**极简 harness（自有 0.5.0） | Rust **3,034 行**；**0 测试**；6 MB 单 exe | **4.5** | 不是等价移植：路由池/熔断/预算/并行子任务/审批门等产品特性，缺回归网；适合当产品点子库 |
| 参考 | `zylbeyondlimits/freehand-rs` | macOS-first CLI 改写（12-03，420 KB）；本仓库既定“只读参考” | — | 已停更，不作基准 |

上游 `microsoft/FreeHand` 仍是最活跃的：12,402 stars / 1,004 forks，**今天（12-16）仍在推送**（#715 Anthropic cache 预热、#716 semver 安全修复）
——所有 Rust 竞品都在追上游，谁不跟版本谁掉队（F 0.1.2、G 0.1.3、H 0.1.3；C/D/E 跟到 0.1.5）。

---

## 1. 规模、结构、依赖对照

| 维度 | **C 本仓库** | D hubbyhh | E handfree | F spgsroot | G Ydjin | H mattritchey | I iamsamyiok |
|---|---|---|---|---|---|---|---|
| 基线 | **0.1.5**（vendored 46 文件 + `UPSTREAM.lock` 指纹 + parity 语料 1.6 MB） | 0.1.5（`a5e3ebe`；只有 BASELINE.md，无 vendored/parity 语料） | 0.1.5（`5f69ac9`；PORTING.tsv，无 parity 台架） | 0.1.2 | 0.1.3 | 0.1.3（Python 产品未动） | 理念移植，非等价 |
| 结构 | 9 crate + desktop + xtask（max 单文件 3.1k） | **单 crate** `freehand`（86k 行挤一层） | 单 crate `handfree`（60k 行） | 单 crate + wasm + desktop + harbor | workspace（fh-*） | 上游 + 2 个独立 crate | 单 crate |
| Edition / 工具链 | 2021 / 钉 1.100.1 | 2021 | **2024 / MSRV 1.88** | 2024 / 1.98 | 2021 / 1.88 | 2024 / 1.97 | 2021 |
| 行数（Rust） | **152,171**（源码 94,304 + 测试 57.9k） | 86,496 | 59,716 | ~178k（U 报告） | 21,926 | ~5.9k | 3,034 |
| 测试属性 / 实跑 | **1,800 静态 / 1,825 通过**（121 个测试二进制，0 ignored） | 478（自述 454） | 328（自述未列总数） | 547 | 199 | 27 | **0** |
| unsafe / unwrap+expect | 57 / 4,006（大量在测试；`-D undocumented_unsafe_blocks`） | 73 / 1,942 | 106 / 524 | 未复测 | 11 / 335 | — | 0 / 8 |
| HTTP/传输 | reqwest 0.12 rustls + tokio-tungstenite rustls | reqwest 0.12 rustls + tokio-tungstenite 0.30 rustls | 手写 HTTP/SSE（“no SDKs”），三协议 | reqwest 0.13 native-tls + tungstenite | 自建 | ureq + pyo3 | reqwest rustls |
| 桌面 | **Tauri 2 + 自写 NSIS**（FreeHand-rs 品牌、完成页运行复选框、数据目录迁移） | **沿用上游 Electron**（脚本把 Rust CLI 塞进壳） | **无**（明说 out of scope） | Tauri + 签名 updater | **无**（未开工） | 无 | 无（仅 `--serve` 页面） |
| 前端 | 上游 0.1.5 JS 25 文件 1.04 MB，**4 文件登记补丁**（分段/中文/更新按钮/品牌） | 上游 JS 40 文件 1.07 MB（沿用，未见补丁登记机制） | 21 文件 0.94 MB（“browser page ported”，自定） | **Rust→WASM 重写 71k 行** | 无 web | 上游 | 无（serve 内置） |
| 平台 | **Windows 优先**（Git Bash 工具、ConPTY+Job Object、NSIS、PowerShell 兼容）+ Unix 分支；Linux CI | linux-musl / windows-gnu / aarch64-musl 交叉构建；桌面仍 Electron | Windows + Linux static；Windows 用 PowerShell（**不用 Git Bash**）+ Job Object；无桌面 | **仅 macOS/Linux**（“Native Windows: coming soon”） | **仅 Windows**（PowerShell，不用 Git Bash） | 上游（mac/Linux） | Windows exe + 源码跨平台 |
| CI / 发布 | **5 个 job**（check/gates/deny/desktop/parity）\+ 6 个 GitHub Release（v0.1.5.21–26） | 仓库**无** `.github`；1 个 release（v0.1.5） | **CI + release 两工作流**；持续 tag（v0.3.23/24…） | 4 条 workflow；有 signed updater | ci.yml + release.yml；v1.5.0 | 无 | build.yml；v0.5.0 |
| 自更新 | “检查更新”默认读本项目 GitHub 最新 Release，下载后 **SHA-256 摘要校验**再装；关于页/菜单有安装按钮；无签名 | 未提及（依赖 Electron 自带机制？） | 一键安装脚本 `releases/latest/download` | **签名 updater**（Tauri plugin） | 安装脚本+Releases SHA256 | 无 | Releases |
| 文档 | docs 33,361 行 / 3.1 MB（规格+手册+台账+审计+`docs/28` 优化清单）；208 处上游符号映射 | 1,068 行（BASELINE/REWRITE/PHASE1-2/RESULTS） | 1,103 行 md + 中文 + 安装/迁移文档 | 4.8k 行（含性能/内存/live 验收） | 3,289 行（俄语；PLAN/PARITY/MAP） | ~60 行 | 435 行 + 教程 |
| 许可/归属 | MIT；vendor 上游 + `THIRD_PARTY_NOTICES` | MIT | MIT + `LICENSE-FreeHand` + NOTICE | MIT | MIT + NOTICE | MIT | MIT |
| 活跃度（12-16） | **今日仍在提交**；6 release；1 star / 0 fork | 今日 push（12-15 建仓，单 commit 历史） | 今日 push，版本 0.3.24 | 12-05 后停更 | 12-10 后停更 | 12-10 后停更 | 12-15 最后 push |

---

## 2. 分项评述

### D · hubbyhh6523/freehand-rs —— “另一个 C，但更轻”
- **定位**：README 直言 “Full Rust rewrite of microsoft/FreeHand v0.1.5 — single binary, behavior-compatible”，与 C 的目标最重合：
  CLI/TUI/Web/MCP/ACP、会话/认证/快照文件格式可与 Python 原版互操作（同 `FREEHAND_HOME`），web 资产内嵌、单二进制约 16 MB。
- **优点**：86.5k 行集中在单 crate，交付形态极简（没有 C 的 9 crate + desktop + xtask 层次）；跨构建验证了
  linux-musl / windows-gnu / aarch64-musl；454–478 测试；**今日仍在修 bug**（最新提交 “fix(web): heal a busy state whose idle event was lost”）；
  `RESULTS.md` 展开了大 session（10 万消息）恢复的 2.7× 性能/内存量化（自评指标未达 5×，诚实记录）。
- **短板**：**仓库无 CI workflow**；没有 vendored 上游/parity 语料（不能重跑等价台架，只能自测）；桌面仍是上游 **Electron** 壳而非 Tauri；
  **单 crate 86k 行**的可审阅性差；1,942 处 unwrap/expect；无安装器/品牌化/自更新说明；1 个 release。
- **对 C 的威胁**：若用户只要“无 Python 的 freehand CLI+Web+Electron 壳”，D 更小更快；但 Windows 桌面安装体验与等价可验证性 C 明显更强。

### E · zcg/handfree —— “把 FreeHand 做成真正的小产品”
- **定位**：独立品牌/版本（0.3.24，edition 2024、MSRV 1.88），跟 0.1.5；核心、providers、会话、浏览器页面、ACP 移植完成；
  **明确不做** Electron 桌面、Copilot provider、模型品牌图标；Windows 默认用 **PowerShell** 而非 Git Bash，并原生用 Job Object 杀进程树。
- **优点**：单文件静态二进制（Linux ~3 MB / Windows ~6 MB）远小于 C（22 MB CLI + 12 MB 壳 + 12 MB 安装包）；
  有 CI + release 双工作流、连续版本发布、中文 README、安装脚本、`LICENSE-FreeHand`+NOTICE 归属规范；
  “no Python runtime, no virtualenv, no service”的产品叙事清晰；Cargo 依赖干净（edition 2024）。
- **短板**：无桌面 → Windows 用户只有终端/浏览器；不做 Copilot → 与上游能力面有缺口；**106 unsafe / 524 unwrap**；
  前端“自定”弱化了与上游 UI 的逐字节一致性；自行改 shell 默认（PowerShell）属于行为偏离；仍偏“新项目”而非 0.1.5 可对账移植。

### F · spgsroot/FreeHand-rs —— “最重的原生重写 + 最完整的验证报告”
- 维持 U 报告结论：178k 行、547 测试、Rust→WASM 重写 71k 行前端、Tauri + 签名 updater；
  性能/内存与 live 验收报告是同类中最扎实的；但停在 **0.1.2**、**无原生 Windows**、12-05 后停更，先发优势已耗尽。
- 对 C 的借鉴仍是：签名的更新链、成对性能/内存报告格式、面向用户的安全文档。

### G · Ydjin1984/freehand-rs —— “俄语 Windows 原生、TUI 优先”
- 21.9k 行、199 测试、workspace（fh-core/providers/shell/store…），**只做 Windows**，无 Python/WSL/Git Bash（用 pwsh）；
  自述 parity：10 组部分、3 组未开始（**ACP、web/desktop/workbench**），export/stats/gc/trace 部分；
  自有版本 1.5.0、releases + `dist/free-windows-x86_64.zip` + SHA256、CI/release 工作流。
- 优点：轻、Windows 体验/TUI 细节（Vim、鼠标、Markdown 表格、拖放）与人机本地化（俄语文档/界面）是 C 没有的；
  局限：基线 0.1.3、缺前台半壁（web/desktop）、12-10 后停更、11 unsafe 虽少但平台窄。
### H · mattritchey/freehand-rust —— “研究方法”
- 维持 U 报告：上游 Python 0.1.3 fork + 两个 Rust 实验 crate（机器转写 provider 经 pyo3 回接；OpenAI-only 最小 TUI 原型），
  27 测试、464 录制 + 301 held-out 的差分门禁与“防抄录”静态检查值得借鉴；不是可交付移植。

### I · iamsamyiok/freehand-rs —— “FreeHand 理念的产品化再创作”
- 3,034 行、**0 测试**、6 MB 单 exe；多 provider 路由池（优先级/熔断/日预算/成功率自学习重排）、85%/70% 双层压缩、
  并行子任务、危险命令审批门、MCP client、`--setup` 向导、`--doctor/--report/--serve` 仪表盘。
- 不是同类（不追上游等价、不保留文件/协议兼容），产品功能点丰富但有回归风险（无测试），只能作为**功能点子库**参考。

### C · 本仓库（相对 U 报告的增量）
- **仓库/发布**：从“本地无远端”变为公开 `YoungWa1/FreeHand-rs`（语言统计 Rust 占 ~90%，`vendor/` 标 linguist-vendored），
  5 job CI（fmt/clippy/test/xtask/gates/deny/desktop/parity）、**6 个 Release**（v0.1.5.21–26，均带安装包+源码 zip+SHA256）、
  `tools/release.ps1` 一条命令发布、`tools/upstream_symbols.py` 符号映射、`xtask check` Python-free 门禁。
- **桌面与更新**：Tauri 2 壳（导航守卫 + IPC 调用方守卫 + 严格 CSP + 权限清单回归测试）、品牌 `FreeHand-rs`、
  完成页“运行 FreeHand-rs”复选框（explorer 降权重启）、NSIS 安装器（升级兼容旧品牌）、
  关于页/菜单“检查更新→安装更新”（GitHub 最新 Release + 资产 SHA-256 校验，无签名）。
- **Web UI**：在“上游零改动”与用户需求之间取“登记补丁”方案（app.js/i18n.js/workbench.js/index.html 四文件，
  A-M6-09 与 xtask 重放校验），实现运行中分段自动展开/结束折叠、中文化运行态、安装更新按钮、品牌改名。
- **性能**：`docs/benchmarks.md`（version 12.7 ms、headless_reply 136 ms、web_ping 11 ms、常驻 10.2 MiB）
  \+ `docs/28` 优化清单（常驻 runtime、desktop-core 抽离、shell.log 轮转已落地；transcript 增量、会话索引、前端构建待做）。
- **仍然的短板**：`docs/` 33k 行/`vendor` 7.9 MB/`parity` 1.6 MB 体量大，新人门槛高；等价测试/parity 维护成本高；
  桌面更新链无密码学签名（只 GCM/HTTPS+SHA256）；网络/下载在同步 Tauri 命令里阻塞主线程且 curl 无超时（`docs/28` 审查已登记）；
  二进制 22 MB（+12 MB 壳）比 E/D 大一个量级；只有 Windows 桌面交付验证（Linux 桌面 CI 不编）；单 maintainer 风险。

---

## 3. 功能覆盖矩阵（据各仓 README/源码关键字，仅作粗粒度）

| 能力 | C 本仓库 | D hubbyhh | E handfree | F spgsroot | G Ydjin | I iamsamyiok |
|---|---|---|---|---|---|---|
| 上游等价基线 | 0.1.5 + vendored + 指纹/parity | 0.1.5（自述） | 0.1.5 | 0.1.2 | 0.1.3 | 无（理念） |
| CLI / headless | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| TUI | ✅（自带上色/中文） | ✅ | ✅ | ✅ | ✅（最丰富交互之一） | ❌（无全屏 TUI 说明） |
| Web UI + 服务 | ✅（上游 JS + 4 补丁） | ✅（内嵌上游） | ✅（自定页面） | ✅（WASM 重写） | ❌ | 简版 `--serve` |
| 桌面壳 | ✅ Tauri 2 + NSIS 安装包 | ⚠ Electron 壳 | ❌ | ✅ Tauri + 签名更新 | ❌ | ❌ |
| Windows 原生体验 | ✅ Git Bash 工具、ConPTY/Job、NSIS、PowerShell 回退 | ⚠ 交叉编译可跑，桌面 Electron | ✅ PowerShell+Job，**无 Git Bash** | ❌ “coming soon” | ✅ pwsh（无 Git Bash） | ✅ exe |
| 三协议 providers | Responses / Anthropic / Chat | 自述同 | 同（无 Copilot） | 自述同 | Chat/Anthropic/Responses | 多协议路由池 |
| Copilot provider | ✅ | 提及 | ❌ out of scope | ✅ | 提及 | ❌ |
| MCP / ACP / Workbench / 快照导出 | ✅ 全量 | 自述 MCP/ACP 同 | MCP/ACP，无桌面/workbench 说明 | 部分（U 报告） | MCP 有，ACP/web 无 | MCP client，无 ACP |
| 更新链 | 检查+下载+SHA256 校验（无签名） | 未说明 | 安装脚本拉 latest | **签名 updater** | Releases+zip | Releases |
| 测试/回归网 | **1,825 实跑通过** | 478 属性 | 328 属性 | 547 | 199 | **0** |

---

## 4. 横向评分（10 分制，主观；依据见 §1–§3）

| 维度 | C 本仓库 | D hubbyhh | E handfree | F spgsroot | G Ydjin | H mattri | I iamsam |
|---|---:|---:|---:|---:|---:|---:|---:|
| 上游等价/完整性 | **9.5** | 8.5 | 7.5 | 6.5 | 5.5 | 3.0 | 2.0 |
| 测试与验证 | **9.5** | 7.5 | 7.0 | 8.0 | 6.0 | 5.0 | 1.0 |
| 工程化（CI/发布/打包） | 8.5 | 6.0 | **8.0** | 7.0 | 6.5 | 3.0 | 4.0 |
| 平台与交付 | **9.0** | 8.0 | 8.5 | 4.0 | 6.5 | 2.0 | 6.0 |
| 文档与可维护性 | 7.5 | 6.0 | 8.0 | **8.5** | 7.0 | 4.0 | 5.0 |
| 活跃度/维护 | 8.5 | 8.0 | **8.5** | 3.0 | 4.0 | 3.0 | 6.0 |
| 体积/启动/轻量 | 5.0 | 7.5 | **9.0** | 5.0 | 7.5 | 6.0 | 8.0 |
| **综合** | **8.7** | 7.4 | 8.0 | 7.0 | 6.0 | 3.5 | 4.5 |

排序：**C 本仓库 (8.7) > E handfree (8.0) > D hubbyhh (7.4) > F spgsroot (7.0) > G Ydjin (6.0) > I iamsamyiok (4.5) > H mattritchey (3.5)**。
C 的领先来自“等价/测试/平台交付”三项；E 赢在轻量与产品化，D 是最便宜的同目标替代，F 的价值已锁在 0.1.2 与文档里。

---

## 5. 从竞品借什么 / 我们该补什么（与 `docs/28` 对齐）

**值得借（不改等价基线的前提下）**
1. **E 的发布体验**：static musl Linux 构建、`releases/latest/download` 安装脚本、短标签发布流、PowerShell 原生模式（可选而非默认）。
2. **F 的签名更新 + 成对性能/内存报告**：用 ed25519/minisign 替代“仅 SHA256”的更新信任；把 `bench.py` 扩成成对基线（C vs Python/上一版）。
3. **D 的“单二进制、内嵌 web”交付形态**：`freehand.exe` 22 MB 可接受，但可评估资源内嵌 + `opt-level`/`panic=abort` 压缩。
4. **H 的录例 + held-out + 防作弊门禁**：C 已有 parity 语料；把“实现里不得出现录制值”等静态检查并入 `xtask check`（脱离 Python 工具链）。
5. **I 的产品化点子**：`--setup` 向导、免费额度路由池、审批门——可作为 C 的“可选增强”而非等价层改动。

**C 当前优先级（从本次对比看）**
- P1：`check_updates`/`install_update` 改异步 + 超时 + 下载中提示（用户体感“卡/没反应”）。
- P1：更新链加数字签名（F 已做，C 只到哈希校验）。
- P1：Linux 桌面 CI（至少 `freehand-desktop-core` 已可测；把 Tauri 构建纳入或分平台）。
- P2：减小发布体积（前端 minify / 资源内嵌 / release profile 试验）。
- P2：清理等价包袱（`vendor/`/`parity/`/`jsonpy`/Python 工具链），见 `docs/28` 迭代 B。

---

## 6. 事实核对（2026-12-16，GitHub API + 本地浅克隆）

- 抓取时间：2026-12-16；API：`/repos/{owner}/{repo}`、`/releases`、`/search/repositories?q=freehand+rust`。
- C：`YoungWa1/FreeHand-rs`，fork=true（已覆盖为 Rust），size 13,563 KB，language=Rust，1 star，pushed 2026-12-16T08:20Z；
  releases 6（v0.1.5.21–26）；本地 `git status` 干净（提交 `04c5fd0`）；Rust 152,171 行（源码 94,304）、1,800 静态测试/1,825 实跑、121 测试二进制、unsafe 57。
- D：`hubbyhh6523/freehand-rs`，非 fork，created 12-15，pushed 12-16T03:52Z，size 2,919 KB，language=Rust，1 release v0.1.5；浅克隆 86,496 行、478 test 属性、无 `.github`。
- E：`zcg/handfree`，非 fork，created 12-08，pushed 12-16T04:43Z（最后提交 “0.3.24”），size 4,934 KB，Rust；59,716 行、328 test 属性、unsafe 106、CI 2 工作流、3 个近期 release（v0.3.23/24 等）。
- F：`spgsroot/FreeHand-rs`，fork，created 12-05，pushed 12-05T14:15Z，size 15,776 KB，Rust；指标沿用 U 报告（178k 行 / 547 测试 / 0.1.2）。
- G：`Ydjin1984/freehand-rs`，非 fork，created 12-08，pushed 12-10T20:47Z，size 1,714 KB，Rust；21,926 行、199 test 属性、unsafe 11、CI 2 工作流、v1.5.0。
- H：`mattritchey/freehand-rust`，fork，created 12-08，pushed 12-10T17:17Z，language=Python；沿用 U 报告。
- I：`iamsamyiok/freehand-rs`，非 fork，created 12-09，pushed 12-15T04:40Z，size 172 KB，Rust；3,034 行、0 test 属性、CI build.yml、v0.5.0。
- 参考：`zylbeyondlimits/freehand-rs`（12-03 后停更，420 KB）；`DarkWanderer/freehand-rs`（12-09 建，46 KB，空壳，未列入评分）。
- 上游：`microsoft/FreeHand`，12,402 stars / 1,004 forks，pushed 2026-12-16T07:15Z（活跃），HEAD 提交 “Keep the Anthropic prompt cache warm…”、“Use patched semver 7…”。

---

## 7. 增量复评：可选产品化层落地后（2026-12-16 晚，提交 `851a550`）

仅借 iamsamyiok 的点子，新增独立可选层 `freehand-rs`（`crates/freehand-extras`，0.58 MB/611,840 B，随安装器分发），核心 `freehand` 未动。与各竞品的“产品化/易用性”逐项对照：

| 产品化能力 | C 本仓库（+可选层） | E handfree | D hubbyhh | I iamsamyiok | G Ydjin | F spgsroot |
|---|---|---|---|---|---|---|
| 零配置安装 | ✅ NSIS（0.1.5.30，12.42 MB，含壳/CLI/可选层）+ 完成页“运行”复选框 | ✅ 一行安装脚本 + Releases | ⚠ 单文件/交叉构建，无安装器 | ✅ 6 MB exe + 向导 | ✅ zip + 安装脚本 | ⚠ Tauri 包 |
| 密钥/模型向导 | ✅ `freehand-rs --setup`：4 预设；密钥经既有 `freehand login --key-env` 写 `auth.json`；写 `extras.json` | ⚠ 文档步骤（环境变量/key 文件） | ❌ | ✅ `--setup`（写 `~/.freehand/keys.env`，含免费额度推荐） | ❌ | ❌ |
| 危险命令审批门 | ✅ 默认关，开启后经 `FREEHAND_BASH` 钩子拒绝 24 条内置规则 + 自定义子串（exit 126）；`--yolo`/env 放行；**不提问**（bash 工具 stdin 为空） | ❌ | ❌ | ✅ 15 条规则；**交互模式逐条确认**；headless 拒绝；`--yolo` | ❌ | ❌ |
| 路由池 | ✅ 优先级 → 成功率降级（≥5 次 <40%）→ 默认 → 平滑成功率；冷却 + 日预算；状态 `extras-state.json`；**失败只冷却不自动换路重试** | ⚠ 只支持三协议直连（无池） | ❌ | ✅ 路由池 + 错误分类重试 + 熔断 + 日预算 + 免费额度；自动重排 | ❌ | ❌ |
| 自检/统计 | ✅ `--doctor`（离线：核心/auth.json/路由密钥/审批门）、`--report`、`--routes`、`--route` | ❌ | ❌ | ✅ `--doctor`（含网络/免费额度新鲜度）、`--report`（遥测聚合）、`--serve` 仪表盘 | ❌ | ✅ 成对性能/内存报告（开发向） |
| 额外工具/能力 | 保持核心“唯一 bash 工具”哲学；无额外文件工具/子任务/MCP server | 核心同上游 | 核心同上游 | 文件三件套、`subtask` 并行、MCP client+server、skills 注入、hooks、`--serve` | TUI 交互更丰富（鼠标/表格/拖放） | WASM 前端、签名更新 |
| 回归网（含可选层） | **1,850 实跑通过**；可选层自带 25 测（含 gate 钩子集成） | 328 属性 | 478 属性 | **0** | 199 | 547 |
| 体积 | 核心 22 MB + 壳 12.2 MB + 可选层 0.58 MB + 安装包 12.42 MB | **3–6 MB 单文件** | ~16 MB 单文件 | **6 MB 单 exe** | 小 | 大 |
| 定位纯度 | 上游 0.1.5 字节等价 + 可选层（关闭即原样） | 0.1.5 重写、去桌面/Copilot | 0.1.5 重写 | 理念再创作，不等价 | 0.1.3 Windows 重写、缺 web/desktop | 0.1.2 重写 |

**结论（更新）**
- 产品化短板基本补齐：C 现在与 E/I 同列“有向导/审批/路由/自检”的第一梯队，同时保留 E/D/F/G 都不具备的优势——**1,850 用例回归网 + 上游等价可验证 + Windows 完整桌面交付**；综合自评由 8.7 微调为 **8.8/10**（新增维度“产品化/易用性”：C 8.0、E 8.5、I 7.0、D 5.5、F 7.0、G 6.0；总体排序不变：C > E > D > F > G > I > H）。
- I 仍领先的产品点（可选、未做）：**交互式确认**（受 bash 工具 null stdin 限制）、**失败自动换路/错误分类重试**（为免任务副作用重复，C 选择只冷却）、`--serve` 仪表盘、内置 MCP server、并行 subtask、免费额度路由；我们的实现更保守但可测、且默认不改变任何上游行为。
- E 仍领先：静态 3/6 MB 单文件、安装脚本；D 仍领先：最轻的等价替代；F 仍领先：签名更新与性能验收报告。这些按需求方“只借 iamsamyiok”的要求均未引入。

---

## 8. 第二次增量复评：请求级路由/分类重试/熔断落地后（提交 `595ed60`，0.1.5.31）

本轮把 §7 留下的“请求级分类重试 + 熔断 + 精确预算”完成（`freehand-routing` 共享库 + `freehand-agent::failover`，默认关闭，`FREEHAND_EXTRAS_ROUTING` 触发）。与 iamsamyiok 按项对照：

| 能力 | 本仓库（0.1.5.31） | iamsamyiok | 差距/取舍 |
|---|---|---|---|
| 分类重试 | Switch（401/402/403/404、额度/认证/模型码）：**同一次模型调用内**立即换路；Retry（429/408/409/425/5xx/连接，stream 层）：交回 turn 循环（默认 request 4 次 / stream 5 次预算、退避、`Retry-After`），同一路由连续 **2 次** Retry 失败即冷却并在下一次重试换路；Fatal（400/413/415/422、context/content 码）：原样返回 | 每请求 `Retry` 429/5xx/网络最多 3 次（2s/4s）；耗尽切下一家；`Switch` 401/403/404/402/**400/422** 立即冷却换路 | **基本对齐**；差异：我们把 400/422 留作 Fatal 让核心的图片/推理/压缩/回滚恢复分支继续工作（避免掩盖上下文错误），I 统一换路；我们 Retry 用 turn 预算（跨路由共享，4/5 次）而非每家独立 3 次，路由很多时切换次数受总预算约束 |
| 熔断（按状态冷却） | 401/403→1800s、402/404→3600s、429→600s、其余 Retry→300s；健康统计/`last_error`/`cooldown_until` 入 `extras-state.json`；`--routes/--report/--doctor` 可见 | 429→600s、402→3600s、401/403→1800s、404→3600s、其它→300s；状态 `~/.freehand/state.json` | **对齐**；我们额外区分 Fatal 不计路由病、stream 层不换路、粘性主路由（缓存亲和） |
| 请求级日预算 | 每次**尝试**（含失败）先 `begin_attempt` 计入 `calls_today`，选择时跳过已满；按请求，不再按进程 | 每次成功 `consume` 计数，`daily_budget*0.95` 阈值跳过 | **对齐**；我们按尝试计数更保守（失败尝试也占额度，防超发），阈值 100% 而非 95% |
| 优先级/自学习 | 优先级 → ≥5 样本且 <40% 降级 → 默认路由同优先级优先 → 平滑成功率 → 名称；**成功路由粘性**直到失败/预算/冷却；强模型靠 priority 手动设大 | 优先级 + strong(priority≥9) 永远最后 + ≥5 样本且<40% 降级；每请求重排（无粘性） | 我们多粘性与默认路由 tie-break（省 prompt cache），少“强模型档”专有语义（用 priority 表达） |
| 免费额度 | `--setup` 4 预设（OpenAI/Anthropic/OpenRouter/自定义），密钥走 `auth.json`；无免费渠道默认模型/配额引导 | `--setup` 直接推荐 OpenRouter/魔搭免费 key，写 `keys.env`；池可全是免费渠道 | **仍缺**（未做免费额度预设/引导） |
| 交互确认 / 仪表盘 / 其它 | 审批门只有 deny/yolo（bash 工具 stdin 为空）；无 `--serve`；核心保持单 bash 工具 | 交互逐条确认、`--serve` 仪表盘、并行 subtask、文件工具、MCP server、skills、hooks | 仍不借（按需求方“只借 iamsamyiok”的点子范围） |
| 回归网 | **1,867 实跑通过 / 1,842 静态**（routing 16、failover 8、override 1、extras 25 新测）；真实双假 provider 冒烟：A(model=m1,401)→B(model=m2,成功) | **0 测试**（仅 3 个 shell 脚本） | 我们明显领先 |

**评分更新（主观 10 分）**：C 的“产品化/易用性”由 8.0 → **9.0**，总体 **8.8 → 9.0**；排序不变：
**C (9.0) > E handfree (8.0) > D hubbyhh (7.4) > F spgsroot (7.0) > G Ydjin (6.0) > I iamsamyiok (4.5) > H mattritchey (3.5)**。

**结论**：iamsamyiok 当初相对我们最大的三项优势（分类重试、熔断、精确预算）现已补齐，且带 0.58 MB 可选层/默认关闭/完整回归网；我们仍保留等价核心与 Windows 交付。剩余差距主要在**免费额度引导**（向导不预设免费渠道/模型，需要用户自己填）以及产品功能面（交互确认、仪表盘、额外工具），前者若要做只需在 `setup.rs` 加预设与说明，不动核心。

---

## 9. 第三次增量复评：A+B 批次后（`0.1.5.32`，提交 `6cbea56`，Release v0.1.5.32）

本轮补齐了 §8 列出的剩余低中成本项：免费额度预设、审批门 `ask`、会话级 `--report`、Linux musl workflow + `install.sh`、Windows 便携 zip、长会话恢复基准 + `history` 缓存、成对基准比较 + live 验收清单。

| §8 差距项 | 0.1.5.32 状态 | 对比竞品 |
|---|---|---|
| 免费额度引导 | ✅ `--setup` 新增 `openrouter-free`（日预算 50、强制模型名）与 `modelscope`（默认模型、日预算 2000、强制模型名）；日预算写入 route | 与 iamsamyiok 的免费向导对齐（其写 `keys.env` 默认模型；我们写 `extras.json`+`auth.json` 并要求确认模型名，避免免费模型名过期） |
| 交互确认 | ✅ 审批门 `mode:"ask"`：真实终端 y/N，60s 超时拒绝，无 tty 拒绝，`--yolo` 跳过 | 与 iamsamyiok `confirm_interactive` 对齐（其无超时/仅读 stdin；我们超时安全默认拒绝，web/desktop 后台服务自动回退 deny） |
| `--serve` 仪表盘 | ❌ 未做（`--report` 可看统计；Web/TUI 自带状态界面） | 仅 iamsamyiok 有 |
| 额外工具/MCP server/并行 subtask | ❌ 未借（核心保持单 bash 工具） | 仅 iamsamyiok 有；属等价面外功能 |
| Linux 静态 musl + 一行安装 | ✅ 新增 `linux-release` workflow（musl target、tag 附 Release）+ `scripts/install.sh`（SHA256 校验、可设版本/目录） | 对齐 zcg/handfree、hubbyhh 的分发；待 CI 验证 |
| 便携 zip | ✅ Windows `tools/package-portable.ps1` 产出 `freehand-rs-portable-<ver>-win-x64.zip(.sha256)`（解压即用，免管理员） | 对齐 E/D 的“单文件/便携”分发（我们仍是多文件目录 + 22MB 主程序） |
| 长会话恢复优化 | ✅（部分）`control::history` mtime+len 缓存；`tools/bench-long-session.mjs` 实测 2000 消息 cold 116.6ms → warm 13.25ms（8.8×） | hubbyhh 的 2.7× 是 **100k 消息冷启动**（重构解析/构建）；我们的优势在**重复/刷新**热路径，冷启动只计 2000 消息，量级与场景不同，未做他们的冷优化 |
| 成对基准 + live 验收 | ✅ `tools/bench-compare.mjs`（A/B 中位与 %）+ `docs/audit/W-live-acceptance-checklist-2026-12-16.md` | 对齐 F 的成对报告 / E、I 的验收文档思路；数值仍少于 F 的 live 场景数 |
| 签名更新 | ❌ 仍未做（SHA-256 摘要校验仍依赖 GitHub release API） | 仍落后 F 的 signed updater |
| 体积/edition | 主程序 22 MB + 壳 12 MB + 安装包 12.0 MB；edition 2021 | E 3–6 MB 静态单文件、edition 2024 仍领先 |

**规模/回归网（2026-12-16 晚）**：Rust 源码+测试继续增长（每轮 +20~30 测）；本批新增 6 测 + 历史缓存 1 测 → **静态 `#[test]` 1,848、全量实跑 1,873（passed 1,876）/ 0 failed / 0 ignored**；Release **v0.1.5.32** 已发布（NSIS 12,559,410 B / portable 9,163,858 B / 源码 6,120,236 B，Linux 资产由 `linux-release` workflow 附上）。

**评分更新**：C 的“分发/轻量”5.0 → **6.5**（Linux musl CI + install.sh + 便携 zip，但主程序体积仍大）；“性能工程”7.0 → **8.0**（基准与热缓存 + 对比工具）；“产品化/易用性”9.0 → **9.3**（免费向导/ask/会话统计）。总体 **9.0 → 9.2**。
排序不变（仍 C 9.2 > E 8.0 > D 7.4 > F 7.0 > G 6.0 > I 4.5 > H 3.5）。

**仍值得做但未做**：签名更新（F 级，安全最大项）、冷启动大 session 重构（hubbyhh 的 100k 消息场景，需核心存储/解析优化）、`--serve` 仪表盘与并行子任务等产品面功能（仅 I 有，属可选项）、Web 资源内嵌减小分发体积。
