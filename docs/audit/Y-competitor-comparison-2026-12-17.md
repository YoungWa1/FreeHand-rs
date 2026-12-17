# Y · FreeHand Rust 移植与同类竞品对比（2026-12-17 复评）

> 接续 12-16 的 [V · 竞品对比](V-ports-comparison-2026-12-16.md)（以及更早的 U 报告）。本轮变化：本仓库在 12-16 完成全仓库逐行审计 X（109 条发现、四批修复）并发布 v0.1.5.34 / v0.1.5.35（含关于页更新下载的断点续传重试修复）；同时 GitHub 上又出现一个新的极小同类项目 `DarkWanderer/freehand-rs`。
> 数据来源：GitHub REST API（2026-12-17，各仓 metadata/releases/search）+ 本地仓库实测（`git`、`wc`、`cargo`/`xtask` 门禁）；竞品数字沿用 V 报告实测（本轮只刷新元数据，未重新克隆编译）。

## 0. 结论

| 项目 | 定位 | 实测规模（本节/沿用 V） | 综合（主观 10 分） | 一句话 |
|---|---|---|---:|---|
| **C 本仓库** `YoungWa1/FreeHand-rs` | 上游 **0.1.5** 字节等价移植 + Windows 优先桌面 | Rust **161,404 行**（源码 103,363 + 测试）；**1,856 个 `#[test]`**（123 个 workspace 测试目标 + desktop 11 全通过）；**11 个安装包 Release**（v0.1.5.25–35） | **8.9**（↑ 8.7） | 等价/测试/Windows 交付最强；审计 X 后更新链与健壮性补齐，仍未签名 |
| **D** `hubbyhh6523/freehand-rs` | **0.1.5** 全量 Rust 重写、单 crate、单二进制 | Rust 86,496 行；478 测试属性；1 个 release（v0.1.5@12-15） | **7.4** | 最接近 C 的等价型竞品；最轻的“无 Python CLI+Web”，无 CI/parity/自有桌面 |
| **E** `zcg/handfree` | **0.1.5** 独立品牌 Rust 实现（0.3.24） | Rust 59,716 行；328 测试；静态二进制 3 MB(Linux)/6 MB(Win)；5★ | **8.0** | 产品化/轻量最好，CI+连续 release；无桌面、无 Copilot、行为偏离上游 |
| **F** `spgsroot/FreeHand-rs` | **0.1.2** 全量原生重写（WASM 前端、签名更新） | ~178k 行；547 测试；12-05 后停更 | **7.0** | 验证报告最扎实，但停在 0.1.2 且无原生 Windows |
| **G** `Ydjin1984/freehand-rs` | **0.1.3** 俄语 Windows 原生、TUI 优先 | 21,926 行；199 测试；v1.5.0；12-10 后停更 | **6.0** | 轻、TUI 细；web/desktop/ACP 未开工 |
| **H** `mattritchey/freehand-rust` | 上游 fork + 两个 Rust 实验 crate | ~5.9k 行；27 测试；12-10 后停更 | **3.5** | 研究方法论（held-out/防作弊）有价值，不是产品 |
| **I** `iamsamyiok/freehand-rs` | FreeHand 理念的再创作 | 3,034 行；**0 测试**；v0.5.0；12-15 | **4.5** | 产品点子库（路由池/预算/并行子任务/审批门），不做上游等价 |
| **J（新）** `DarkWanderer/freehand-rs` | 极简“单 loop + bash + 全量 transcript” Rust agent（受上游启发） | 10 个 `.rs`（约 46 KB 仓）、含 benches/文档，**无 release、0★**；12-09 后无更新 | **3.0** | 教学/原型级最小 harness（无沙箱无审批），不追上游兼容 |
| 参考 | `zylbeyondlimits/freehand-rs` | macOS-first CLI 改写（12-03 后停更） | — | 本仓库既定“只读参考” |
| 上游 | `microsoft/FreeHand` | Python 0.1.5；**12,661★ / 1,026F**，12-17 仍在推送 | — | 所有镜像都在追它 |

排序：**C (8.9) > E (8.0) > D (7.4) > F (7.0) > G (6.0) > I (4.5) > H (3.5) ≈ J (3.0)**。

---

## 1. 本轮变化：本仓库（C）相对 12-16 V 报告的增量

- **全仓库逐行审计 X 落地**（`docs/audit/X-line-audit-and-iteration-2026-12-16.md`、`X-raw-2026-12-16/`）：6 个子 agent 分块 + 自动扫描共 109 条（高 16 / 中 47 / 低 46），四批修复全部完成并附回归测试：
  - 数据安全：快照键剥离 Windows verbatim；会话创建冲突不再覆盖；transcript 读错不覆盖真实文件；原子写 + 跨进程锁统一（会话/设置/路由状态/桌面状态/快照索引/catalog/history/calltrace）；
  - 取消/子进程：ACP prompt 运行中并发处理 `session/cancel`、去掉 120s 静默失败；`!command` 补全 Stop、Unix 进程组、输出上限；取消 turn abort subtask；`git ls-files` 流式读；
  - 网络边界：`Retry-After`/`stream_idle_timeout_ms` 上限；响应体/流 64 MiB 上限；WS 握手超时；Client 缓存；SSRF 守卫拒绝 IPv4-mapped IPv6 并钉解析 IP；
  - 桌面：服务重启端口热更新；更新检查/安装移出 UI 线程；`desktop-state.json` 统一锁 + 原子写；URL/feed/版本/安装器路径严格校验；
  - 门禁：`tools/selfcheck.py` 13 项 + `tools/acceptance.py`/`acceptance/*.py`（119 条判据）全部移植为 `cargo xtask check` / `cargo xtask acceptance --strict`（不依赖 Python）；`xtask/src/util.rs` 去重。
- **发布**：12-17 连续发布 v0.1.5.34（X 修复）与 v0.1.5.35（修复“关于 → 安装更新”在慢网/断流下必失败：安装包下载改为 `curl -C -` 断点续传 + 低速 20s 自动重启 + 最多 40 次重试，完成后再做 SHA-256 校验）。目前已累计 11 个安装包 Release（v0.1.5.25–35）。
- **规模与测试**：Rust 161,404 行（源码 103,363），`#[test]` 函数 1,856（`xtask check` 校验）；全量 workspace 测试 123 个目标 0 失败、desktop 11 通过、`clippy -D warnings`、`fmt` 通过；`xtask acceptance --strict` 69 auto-pass / 0 auto-fail / 47 manual / 3 unknown。
- **仍存在的短板**（与 V 相同）：自动更新无密码学签名（仅 HTTPS + GitHub 发布摘要 SHA-256）；Web 端 ChatGPT 登录未实现；persistent MCP/ACP 私有 MCP 上游 POSIX-only；二进制 22 MB CLI + 12 MB 壳偏大；文档体量约 2 万行/34 份审计；单维护者风险；桌面仅验证 Windows（Linux 仅 CLI/extras CI）。

## 2. 各竞品动态（12-17 GitHub API）

| 项目 | ★ / F | 最近推送 | 最近 release | 变化 |
|---|---|---|---|---|
| microsoft/FreeHand（上游） | 12,661 / 1,026 | 12-17 02:05Z | — | 仍是最活跃，所有竞品都在追它 |
| **C 本仓库** | 1 / 0 | **12-17 03:47Z** | **v0.1.5.35（12-17）**，连续 34/35 | 审计 X 修复、xtask 去 Python、更新下载断点续传 |
| D hubbyhh6523 | 0 / 0 | 12-16 12:59Z | v0.1.5（12-15） | 继续单 crate 维护；无 CI 无新 release |
| E zcg/handfree | **5 / 0** | 12-16 04:43Z | v0.3.24（12-16） | 仍是星标最多的 Rust 重写；持续小步 release |
| F spgsroot | 0 / 0 | 12-05 | 无 GitHub release | 停更 |
| G Ydjin1984 | 0 / 0 | 12-10 | v1.5.0（12-10） | 停更 |
| H mattritchey | 0 / 0 | 12-10 | 无 | 停更 |
| I iamsamyiok | 0 / 0 | 12-15 | v0.5.0（12-12） | 停更 2 天 |
| J DarkWanderer（新） | 0 / 0 | 12-09 | 无 | 12-09 建仓即停；10 个 rs 文件的极简原型 |

GitHub 搜索 `freehand-rs in:name`（按更新排序）共 5 个主名仓库：D、I、G、J、参考项目；另加 E/F/H/C，总体格局与 V 报告一致，没有出现能挑战 C 的等价型新项目。

## 3. 分项对比（更新后）

### 3.1 等价移植与验证
- C 仍领先：vendored 上游 0.1.5 + `UPSTREAM.lock` 指纹 + parity 语料 1.6 MB + 1,856 测试；X 审计把 16 条高严重度（数据损坏/取消失效/SSRF/panic/死锁等）全部修掉并补回归测试。
- D 是最接近的等价竞争对手（0.1.5、478 测试属性），但无 CI、无 parity 语料、单 crate 可审阅性差；E 跟 0.1.5 但为独立产品有意识偏离（PowerShell 默认、不做 Copilot/桌面）；F/G/J 分别停在 0.1.2/0.1.3/启发式重写。
- 新项目 J（DarkWanderer）只有 10 个 Rust 文件的最小 agent（单 loop/单 bash/全量 transcript，无沙箱无审批），价值在对照阅读而非交付。

### 3.2 平台与交付
- C：Windows 优先（Tauri 2 + 自写 NSIS + 安装完成页运行复选框 + 旧品牌数据迁移）；x64 安装包 12.16 MB + CLI 22 MB；关于页/菜单更新链：检查 GitHub 最新 Release → 校验资产 SHA-256 → 安装；本轮 0.1.5.35 起下载可断点续传+低速重启，适配本机到 GitHub 资产约 100 KB/s/偶发断流的现实网络。
- E：单文件静态二进制 3/6 MB（Linux musl / Windows PowerShell+Job Object），CI+release 工作流最顺；但无桌面，需要用户自备终端/浏览器。
- F：Tauri + 签名更新 + WASM 前端是唯一比 C 强的更新安全形态，但停在 0.1.2、无原生 Windows。
- D：Electron 沿用上游壳，Rust CLI 塞进去，无安装器说明或自动更新。
- G/I：G 只有 TUI+Windows；I 只有 6 MB 单 exe+`--serve` 仪表盘，无桌面 UI。

### 3.3 产品化与轻量
- I 的点子最多（多 provider 路由池/熔断/日预算/并行子任务/审批门/`--setup`/`--doctor`/`--serve`），但 **0 测试**；C 已把其中大部分以可选层 `freehand-rs` 实现（路由池请求级故障转移、审批门、`--setup/--doctor/--routes/--report/--serve`、并行 subtask），且保持上游命令面不变。本轮 X 审计还修掉了审批门 fail-open、向导 EOF 误默认、`--serve` 单线程 DoS、doctor 恒真等，产品层质量明显提升。
- E 的“no Python runtime, no venv, no service”叙事 + 中文 README + 安装脚本仍是轻量用户最容易上手的组合，C 在这一点的门槛是体积和文档体量。
- D 的单 crate 86k 行是极简工程（合并一次 `cargo build` 就够），但缺少分层和门禁，长期维护风险高。

### 3.4 更新链安全（C 当前最大短板）
- F 有密码学签名 updater（唯一）；C 只有 HTTPS + GitHub Release `digest`（SHA-256）校验，0.1.5.35 修完下载健壮性后，**签名仍是下一项应补的安全能力**（本轮范围外；`docs/28` 已列）。
- E 用安装脚本拉 latest（等价于无签名）；D/G/I 无自动更新。

## 4. 评分（10 分制，主观）

| 维度 | C 本仓库 | D hubbyhh | E handfree | F spgsroot | G Ydjin | H mattri | I iamsam | J DarkWanderer |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 上游等价/完整性 | **9.5** | 8.5 | 7.5 | 6.5 | 5.5 | 3.0 | 2.0 | 1.5 |
| 测试与验证 | **9.5** | 7.5 | 7.0 | 8.0 | 6.0 | 5.0 | 1.0 | 2.0 |
| 工程化（CI/发布/打包/门禁） | **8.8** | 6.0 | 8.0 | 7.0 | 6.5 | 3.0 | 4.0 | 2.0 |
| 平台与交付 | **9.0** | 8.0 | 8.5 | 4.0 | 6.5 | 2.0 | 6.0 | 3.0 |
| 文档与可维护性 | 7.5 | 6.0 | 8.0 | **8.5** | 7.0 | 4.0 | 5.0 | 3.5 |
| 活跃度/维护 | 8.8 | 8.0 | **8.5** | 3.0 | 4.0 | 3.0 | 6.0 | 2.0 |
| 体积/启动/轻量 | 5.0 | 7.5 | **9.0** | 5.0 | 7.5 | 6.0 | 8.0 | 8.5 |
| **综合** | **8.9** | 7.4 | 8.0 | 7.0 | 6.0 | 3.5 | 4.5 | 3.0 |

## 5. 该向竞品借鉴什么 / 不建议做什么

- **向 E（handfree）**：单文件静态 musl 分发与“免 Python/免服务”的一键安装叙事；C 可评估把 CLI `freehand` 的静态 musl 资产（CI 已有 Linux musl 构建）与便携 zip 作为 release 常驻资产。
- **向 F（spgsroot）**：ed25519 签名更新（补上 C 更新链最后的短板）、WASM/现代前端构建（C 的浏览器 UI 现为上游 JS + 4 个登记补丁）、性能/内存报告模板。
- **向 D（hubbyhh）**：大 session（10 万消息）恢复的量化基准与单二进制最小依赖理念；C 可把 s 会话恢复基准纳入 `benchmarks/`。
- **向 I（iamsamyiok）**：继续保持“可选层=产品化实验田”的边界（C 已采纳大部分），但不要牺牲等价测试网。
- **向 H/J**：H 的 held-out 防作弊差分门禁已部分被 `parity_guard.py` 吸收；J 提醒了“极简 core 可读性”的价值，但 C 的分 crate 结构已覆盖。
- **不建议**：为了轻量拆掉上游等价测试网或 vendor/parity；为了追上游把 C 变成“独立产品”丢掉互操作；在签名方案落地前默认静默安装更新。

## 6. 本轮数据快照（可复核）

- 上游：`microsoft/FreeHand` 12,661★ / 1,026F，pushed 2026-12-17T02:05:02Z。
- C：`YoungWa1/FreeHand-rs` 1★ / 0F，pushed 2026-12-17T03:47:27Z；releases：v0.1.5.35（12-17）、v0.1.5.34（12-17）、v0.1.5.32（12-16）… 共 11 个安装包；Rust 161,404 行（源码 103,363）；`#[test]` 1,856；docs md 约 19.9k 行（含 X 原始报告）；web 26 文件；workspace 测试 123 目标全绿 + desktop 11。
- D：`hubbyhh6523/freehand-rs` 0★，pushed 12-16，v0.1.5（12-15），Rust 86,496 行 / 478 测试属性（V）。
- E：`zcg/handfree` 5★，pushed 12-16，v0.3.24（12-16），Rust 59,716 行 / 328 测试（V）。
- F：`spgsroot/FreeHand-rs` 0★，pushed 12-05，无 release；~178k 行 / 547 测试（U/V）。
- G：`Ydjin1984/freehand-rs` 0★，pushed 12-10，v1.5.0；21,926 行 / 199 测试（V）。
- H：`mattritchey/freehand-rust` 0★，pushed 12-10；~5.9k 行 / 27 测试（V）。
- I：`iamsamyiok/freehand-rs` 0★，pushed 12-15，v0.5.0；3,034 行 / 0 测试（V）。
- J：`DarkWanderer/freehand-rs` 0★，created 12-09 / pushed 12-09，无 release；10 个 `.rs`、46 KB 仓、bench+docs，无上游兼容声明。
