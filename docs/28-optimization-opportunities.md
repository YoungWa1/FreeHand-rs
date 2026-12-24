# 28 · 脱离上游约束后的优化机会清单

> **2026-12-23 更新：桌面壳已由 Tauri 改为 **Electron + TypeScript**，`freehand-desktop-core` 与 `desktop/src-tauri` 已删除；下文 2026-12-18 前后关于 Tauri/desktop-core 的优化项为历史，其中 shell.log 轮转、更新校验等已在 Electron 壳（`desktop/src/main.ts`/`updates.ts`）重新实现。**

> 面向：决定“不再以逐字节等价上游 Python 0.1.6 为硬约束”之后，下一步做什么。
> 性质：**建议稿，未实施**。每条给出证据（文件/数字）、方案、收益、代价与风险，便于逐条拍板。
> 范围外：**超长文件与高注释密度不动**（需求方已明确保留）；上游等价相关文档、符号映射表本次仅作为可选清理对象列出。

## 0. 一页结论

| 优先级 | 主题 | 代表项 | 投入 | 收益 |
|---|---|---|---|---|
| 已完成 | 工具链去 Python 依赖 | 2026-12-18 已由 `cargo run -p freehand-gates --`（check/acceptance/guard）取代旧 Python 门禁 | 中 | 本地/CI 无条件可跑，去掉 setup-python |
| P0 | 测试与 CI 结构 | 1,959 用例/130 个测试结果集、热构建约 3 分钟；桌面纯逻辑只能在 Windows 测 | 中 | CI 加速、跨平台覆盖 |
| P1 | 拆掉 parity 包袱 | `vendor/` 7.9 MB、`parity/` 1.6 MB、行号→符号映射、`patches/`+MANIFEST 字节门禁 | 中 | 仓库/维护成本显著下降，前端可直接改 |
| P1 | 运行时热点 | transcript 整份重写（§1.1 常驻 runtime 已完成） | 小~中 | 长会话/多工具轮次更快、写放大更低 |
| 已完成 | 产品缺口 | Web 端 ChatGPT 登录、Windows MCP/ACP、后台自动更新与 ed25519 签名清单（2026-12-18 R2–R6） | 中~大 | 用户可见功能补齐 |
| 已完成 | 安全与桌面体验 | 凭据 DPAPI、更新签名、token 不落 URL（日志脱敏）、shell.log 轮转（2026-12-18/21） | 中 | 更稳的发布与隐私 |
| P2 | 文档与仓库治理 | `docs/` 3.1 MB / 33k 行（含大量历史审计与上游对照） | 小 | 新人上手成本下降 |

---

## 1. 性能与资源（有实测依据）

现状基准（`docs/benchmarks.md`，2026-12-15，Windows release）：

| workload | 中位数 |
|---|---:|
| `freehand --version` | 12.7 ms |
| `headless_reply` | 136.1 ms |
| `headless_bash` | 454.9 ms（其中约 300 ms 是 Git Bash 启动） |
| `web_start` | 121.8 ms |
| `web_ping` | 11.0 ms |
| 常驻内存（web daemon / headless 峰值） | 10.2 MiB / 26.8 MiB |
| 二进制/安装包 | 2026-12-15 历史（0.1.5 时代）：`freehand.exe` 22.0 MB；`freehand-desktop.exe` 12.2 MB；安装包 12.1 MB。**2026-12-24 现状**：Electron + TypeScript 壳（`freehand-rs.exe` + Electron 运行时）；安装包 `FreeHand_0.1.6.13_x64-setup.exe` 168,780,338 B（约 161 MiB），0.1.6.11（Tauri 壳）为 13.7 MB。**体积预算**：安装包上限 200 MB（告警线），超出须在发布说明写明原因 |

### 1.1 模型调用的一次性开销：每次请求新建 runtime 与阻塞线程（P1，小改动）
- **证据**：`crates/freehand-agent/src/send_client.rs:284` 每次 `request()` 在 `spawn_blocking` 里
  `tokio::runtime::Builder::new_current_thread().enable_all().build()` 新建 runtime，再 `block_on` 发请求；
  `ReqwestHttp::new` 是零成本结构体，真正的 `reqwest::Client` 已在 `transport.rs:597` 用 `OnceLock` 复用（连接池没问题）。
- **方案**：进程内保留一个常驻的模型请求执行器（一个长驻 `current_thread` runtime 的阻塞线程 + mpsc 投递，
  或 `OnceLock<Handle>` 共用 runtime），取消语义仍用 `CancellationToken`；顺带把 `SendClient` 的生命周期简化为可 `Send` 的 handle。
- **收益**：每次模型调用省一次线程创建 + runtime 构建/销毁（约 0.1–1 ms 量级），工具循环里几十次调用累计可见；线程栈复用。
- **代价/风险**：低。只动 `send_client.rs` 一处内部实现，不改 wire 行为。
- **进展（2026-12-24，IT-11）**：`send_client.rs` 已共享 runtime；`freehand-server` 的 `control/suggest.rs:196,293`、`control/turn.rs:739`、`http/routes_workbench.rs:216` 四处每次新建 `current_thread` runtime 也已改为进程级共享 runtime（`crates/freehand-server/src/runtime.rs`，`OnceLock<Result<Runtime, String>>`，2 worker multi-thread，`block_on` 仍在阻塞线程驱动 future；`freehand-server` 全套测试通过）。第六批：`blocking::Client` 已按超时复用（`crates/freehand-workbench/src/http_client.rs` 供 `mcp.rs`/`catalog.rs`；`crates/freehand-cli/src/auth.rs::request_models` 独立按超时缓存）；`live.rs:1625` worker 改用 `freehand_server::runtime::block_on`；`routes_settings.rs::guarded_discovery_client` 因每次 DNS pin 与不跟重定向策略仍保持新建。剩余：Electron 安装包体积分析（约 161 MiB）、transcript append-only 与其它热点实测。

### 1.1.1 Electron 体积构成与预算（2026-12-24 实测）
- **解包目录 `desktop/dist-app/win-unpacked` 385 MB**：`freehand-desktop.exe` 239 MB（Chromium/Electron 运行时）、`locales` 49 MB、`freehand-rs.exe` 25 MB、`dxcompiler.dll` 25 MB、`resources.pak` 13 MB、`icudtl.dat` 11 MB、`LICENSES.chromium.html` 5.5 MB、`vk_swiftshader.dll` 5.3 MB、`d3dcompiler_47.dll` 4.6 MB、`ffmpeg.dll` 3.0 MB、`web` 与 `resources` 各 1.2 MB；NSIS 压缩后的 `FreeHand_0.1.6.13_x64-setup.exe` 为 168.8 MB。0.1.6.11（Tauri 壳）安装包为 13.7 MB，切换 Electron 后膨胀约 12 倍。
- **结论**：体积主要来自 Electron/Chromium 自身，Rust 运行时仅 25 MB。**2026-12-24 已实施**：`desktop/package.json` 的 `build.electronLanguages = ["zh-CN", "en-US"]`（`desktop/test/shell.test.mjs` 断言）；下一版 electron-builder 打包只带这两个 locale（预计裁掉 `locales` 约 40 MB 以上）。其余 Chromium 渲染/图形 DLL 不建议手工删除；保留 `LICENSES.chromium.html` 以满足合规。
- **预算/告警**：安装包上限 200 MB（约 209,715,200 B）；`desktop/scripts/package-exe.ps1` 打包结束超过 200 MB 时打印黄色警告（不阻断），超限须在发布说明写明原因（`docs/25` §6）。

### 1.2 Transcript 每轮整份重写（P1，中改动）
- **证据**：`crates/freehand-session/src/transcript.rs` / `store.rs`：每轮 `save_transcript` 序列化整份
  `transcript.json`、算 sha256、再原子复制到 `transcript.last_good.json`，然后写 `meta.json`。上下文越大，
  每轮写入 O(n)，并长期占用双份磁盘。
- **方案**：改为 **append-only 事件/条目日志 + 定期快照**（如 `transcript.log` 追加每轮新增 items，每 N 轮或手动压缩时写快照）；
  对外 `/api/state`、导出、迁移仍能按需合成 `transcript.json`（保留旧格式读兼容）。若暂时不想改格式，可先把
  `last_good` 的复制改为 hardlink/写时复制（Windows 用 `ReplaceFile`/卷影语义），减少一份全量写入。
- **收益**：长会话（数百轮、万级 items）写放大与延迟显著下降；对 SSD 寿命更好。
- **代价/风险**：中。磁盘格式属于兼容面，需要迁移与回滚测试；建议先做 `last_good` 优化，再评估日志化。
- **进展（2026-12-24，IT-11 评估）**：`save_transcript` 已有两项不改格式的减写——内容未变的保存跳过整份重写（`skipped_write_stats`），`transcript.last_good.json` 用硬链接/回退复制（`link_over`，`docs/02` §2.1）；按 `docs/benchmarks.md` 2026-12-18 长会话基准（0.1.5.44 冷恢复 `cold_ms` 已非瓶颈），**append-only 事件日志评估后暂不实施**：保持 `transcript.json` 与上游字节互操作与原子替换语义，避免迁移/回滚与双写复杂度；重启条件为出现 10 万消息级真实会话或冷恢复成为可感知瓶颈。

### 1.3 会话列表/搜索/文件遍历（P1→P2）
- **证据**：`store::list` 逐 session 读 `session.json` 和 `.state/meta.json`（已避免解析 transcript，这是之前的优化）；
  `routes_search.rs`、`routes_files.rs` 的目录遍历走 `spawn_blocking`（无并发上限）；大目录/大仓库下每个请求可能起一个阻塞线程。
- **方案**：① 会话索引文件（或直接用已链接的 `rusqlite` 建 `sessions-index.db`，写 session 时增量更新）；② 目录遍历加
  并发闸门（信号量）与结果 TTL 缓存；③ 搜索走 ripgrep 子进程或增量索引（可选）。
- **收益**：侧栏百级会话打开更快、搜索不抢占请求线程；资源曲线可预期。
- **代价/风险**：低~中；索引需处理手工删目录/外部写入的失效。

### 1.4 前端资源与首屏（P2）
- **证据**：`crates/freehand-server/web/` 共约 1.1 MB，`app.js` 304 KB、`workbench.js` 165 KB，无压缩；
  目前由 `static.rs` 启动时读入内存快照（体积本身对启动影响不大，主要是浏览器解析/执行）。
- **方案**：脱离上游后可直接改文件并用 esbuild 打包：minify + 按设置页/工作台拆包懒加载；CSS 合并去重；
  给静态文件加内容哈希和长缓存（现在 `Cache-Control: no-store`，可改为 immutable + 版本查询）。
- **收益**：WebView2/浏览器首屏解析更快、局域网/本机页面切换更顺；也顺带去掉了 `patches/web-ui.*` 与 MANIFEST 重算流程。
- **代价/风险**：低~中；需要引入 node/esbuild 构建步骤（Node 本机已有）。

### 1.5 其它值得记的小项
- `html_preview.rs` 是手写的线程每连接 HTTP/1.1 服务（上限 32）：脱离约束后可换成 axum 小路由 + 共享监听器，
  减少协议边界维护面，性能持平或更好（P2）。
- `freehand.exe` 22 MB：release 已开 `lto="thin"`、`codegen-units=1`、`strip=true`；可试 `panic="abort"` 与
  `opt-level="s"` 做体积对比（预计省几 MB，但 panic 信息变少，收益有限，P2）。
- `freehand web --background` 的守护进程日志已有 `LOG_MAX_BYTES` 轮转（`web.rs::rotate_log`）；**桌面壳 `shell.log` 没有轮转**
  （`desktop/src-tauri/src/main.rs:123 shell_log` 直接 append），长期使用会无限增长。补一个 1 MB×2 的轮转即可（P2，小改动）。

---

## 2. 去掉“上游等价”的历史包袱（最大的一类收益）

这些是刻意为了逐字节对齐而存在的成本。若不再对齐上游，可按顺序清理：

| 项 | 现状（证据） | 建议 | 收益 |
|---|---|---|---|
| Vendored 上游 | `vendor/freehand-0.1.5/` 7.9 MB（Python 源码 + 测试 + web） | 移到独立归档仓库或 git 历史 tag；本仓库不再内嵌 | clone 体积、语言统计、搜索噪声大降 |
| Parity 台架 | `parity/` 1.6 MB 录例/guard；`tools/parity*.py`、`parity_modelcalls.py`、`parity_guard.py`；`UPSTREAM.lock` | 保留 **fixture 驱动的单元测试**（不依赖上游源码），归档需要真上游进程的 parity 工具 | 测试更可移植、CI 无需上游/Python |
| 行号→符号映射 | `docs/27-upstream-symbol-map.md`（2,125 行）+ `tools/upstream_symbols.py`；注释里 ~3,300 个上游符号引用 | 注释改为描述“本实现的行为/不变量”，不再引用上游符号；映射表归档 | 注释自解释，不再绑定已移除的 vendor |
| 前端字节门禁 | `patches/web-ui.patch` + `patches/web-ui.json` + `MANIFEST.json` + `acceptance.check_web_parity` + `selfcheck.check_web_manifest` | 删除 patch/MANIFEST 机制，直接改 `web/`，改为常规前端测试 | 改一行 UI 不再需要重放补丁/重算哈希/双门禁 |
| Python 兼容层 | `freehand-core/src/jsonpy.rs` 410 行、`py.rs` 206 行、`jsonnum.rs`、`text.rs` 的 Python `repr`/转义/`retry_delay_base` 等；多处 `#[allow(dead_code)]` | 新代码统一 `serde_json`；`jsonpy` 仅在“读旧文件/导出兼容”路径保留，标为 legacy；新磁盘格式用 serde 默认拼写 | 少 600+ 行高维护代码；浮点/转义 clone 不再需要逐位测试 |
| Python 工具链 | `tools/` 共 10,256 行 Python（含 3.1k 行 acceptance），本机无 Python 时 `selfcheck`/`acceptance` 直接跑不了 | 重写为 `cargo run -p freehand-gates --`（或 Node，本机已有 Node）单二进制；合并 selfcheck+acceptance 共同扫描逻辑；CI 不再 `setup-python` | 门禁到处可跑、启动快、能单元测试 |
| 双版本号轨道 | `VERSION`/`PRODUCT_VERSION = 0.1.5` 与 `APP_VERSION = 0.1.5.25` 并存；测试大量断言 `"0.1.5"` | 统一为一个版本号（建议直接跳到 `1.0.0` 或继续 `0.x.y` semver），CLI/关于/导出/User-Agent 同源；旧字段做读兼容 | 心智/测试简单；不再需要打包脚本改源码常量 |

**建议的顺序**：先做工具链去 Python 与前端去 patch 流程（独立、低风险），再归档 `vendor/`/`parity/` 与注释符号引用（大范围机械改动，单独一个提交），
`jsonpy` 与磁盘格式放最后（涉及读兼容）。

---

## 3. 产品与体验缺口（不再受上游限制）

1. **Web 端 ChatGPT 登录**（P1）：现在只有 CLI 有（README 已知缺口）。可复用 `cli/src/oauth.rs`/`auth.rs` 的回环回调与 PKCE，
   在设置→账号里做设备码/回环登录；桌面壳已有 loopback 服务，容易接。
2. **Windows 上的持久 MCP / ACP 私有 MCP**（P1）：上游仅 POSIX，现在 Windows 有 ConPTY/Job Object/命名管道基础设施，
   可以补齐；这也是 Windows 用户最容易感知的差异。
3. **更新链产品化**（P1→P2）：
   - 现为“手动点检查 → 确认 → 下载 → 校验 GitHub 资产 sha256”。可加：启动后静默检查（可关）、后台下载完成后提示“重启安装”；
   - 发布签名：引入 ed25519/minisign 公钥写死在二进制里，Release 附 `.sig`，安装前验证（不再只依赖 GitHub API 摘要与 HTTPS）；
   - 安装包签名（Authenticode）减少 SmartScreen 提示（需要证书，流程问题不是代码问题）。
4. **桌面安装体验**（P2）：目前只有 perMachine NSIS（需要管理员 UAC）；可提供 per-user 安装/便携 zip 选项；
   WebView2 走 `downloadBootstrapper`（离线环境会失败），可提供 offline installer 选择。
5. **国际化**（P2）：现在 `i18n.js` 是“英文原文正则 → 中文替换”的词典；新增 UI 文案要同时加 pattern，且 Rust 侧对话框文字
   （菜单 `Check for Updates`、`Install update` 等）仍是英文硬编码。建议改 key-based（`data-i18n` 或 `t("key")`），
   Rust 侧菜单/对话框也走同一份词典（或至少 zh/en 两套常量），翻译回归可用快照测试。
6. **TUI**（P2）：语法高亮是近似分词器（`docs/18` L-23）；可换 `syntect` 或 `tree-sitter` 做真实高亮与更多主题；
   另外可做 TUI 与 Web 会话的实时同步（当前已有文件监听，但终端渲染是独立路径）。
7. **服务访问方式**（P2）：token 放在启动 URL query（`/?token=…`）会进浏览器历史/书签；脱离上游后可改：
   一次性 ticket 换 HttpOnly cookie，或自定义 `freehand://` 协议免随机端口（同时消掉 loopback 端口与 Host 白名单的复杂度）。

---

## 4. 工程、测试与 CI

| 项 | 现状 | 建议 | 收益 |
|---|---|---|---|
| 测试运行时长 | 1,822 用例 / 118 个测试二进制；热构建全量约 2–4 分钟（大量子进程、fake python、HTTP 夹具） | 引入 `cargo-nextest`（进程内并行 + 慢测试报告）；把必须起进程的用例聚成少量“场景”二进制；纯逻辑用属性/表驱动 | 开发反馈 3–5× 快 |
| 桌面壳测试只限 Windows | `freehand-desktop` crate 依赖 Tauri/WebView2，Linux CI 不编 | 把纯逻辑抽成 `freehand-desktop-core`（`navigation_allowed`、`feed_from_github_release`、`installer_path_allowed`、版本比较、`trusted_caller` 的纯判定），Linux CI 全测；Windows job 只留打包冒烟 | 跨平台回归，CI 快 |
| 依赖与构建缓存 | CI 已有 cargo-deny job；无 sccache/共享 target | 加 `Swatinem/rust-cache`/sccache；CI 测试 job 分 crate 并行 | CI 分钟数下降 |
| 发布流程 | 目前是会话式脚本 + API 手工步骤（打包→zip→commit→push→建 release→传资产） | 写 `tools/release.ps1`（或 cargo run -p freehand-gates --）一条命令：校验版本/测试/fmt/clippy→打包→sha256→push tag→API release→上传→输出摘要 | 可重复、可审计、不依赖记忆 |
| 仓库大小 | `.git` 14 MB；`vendor` 7.9 MB、`docs` 3.1 MB、`parity` 1.6 MB | 清理第 2 节的历史资产；`dist/` 与安装包不入库（已忽略） | clone/fetch 更快 |
| 文档治理 | `docs/` 33k 行 / 3.1 MB，含 2026-12 之前大量逐日审计与上游对照 | 保留：README/架构/使用/安全/构建发布/差异登记；将其余审计与上游对照迁到 `docs/archive/` 或独立历史分支；`AGENTS.md` 里本机特定路径（`E:\Agent`、Low IL）移到本机 notes | 新人先读 5 篇就够 |

---

## 5. 安全加固（脱离“行为必须与上游一致”后可做）

1. **凭据加密存储**（P1）：`auth.json`（0600）里是明文 API key 与 OAuth token。Windows 可用 DPAPI 或 Credential Manager
   包裹每个值；macOS Keychain / Linux Secret Service（可选，失败回落 0600）。保留明文导入兼容并给出迁移提示。
2. **更新源默认收紧**（P1）：`FREEHAND_UPDATE_FEED` / `$FREEHAND_HOME/update-feed.json` 现在接受任意 URL/本地路径；
   配合第 3 节的 ed25519 签名后，可规定“无签名清单只提示不自动安装”；环境变量覆盖仍保留显式 `FREEHAND_ALLOW_UNSIGNED_UPDATE`。
3. **token 生命周期**（P2）：服务 token 目前进程级固定；可加轮换（每小时/每次重启）与“记住此设备”一次性 ticket。
4. **调用追踪的隐私**（P2）：`calltrace` 把每次请求/响应（含完整对话）写到 `$FREEHAND_HOME/trace/…`，无保留期限。
   增加 `trace_keep_days`/大小上限、默认脱敏开关和一键清空入口。
5. **桌面权限面**：`withGlobalTauri: true` 把整个 `__TAURI__` 暴露给页面；可改为只在 shim 注入的闭包里调用
   （保留 `window.freehandDesktop`，去掉全局对象），进一步缩小页面可调用面。

---

## 6. 建议的落地顺序（若按“不管上游”推进）

### 迭代 A（1–2 天，低风险，立刻受益）
1. `tools/` 去 Python：先把 `selfcheck`/`acceptance` 里最常用的静态检查改写为 `cargo test -p freehand-gates --test gates repository_static_checks_pass`（或 Node 脚本），CI 去掉 `setup-python`。
2. 桌面纯逻辑抽 `freehand-desktop-core` + Linux CI 覆盖；加 `rust-cache`。
3. 统一版本号口径（`APP_VERSION` 成为唯一对外版本；`PRODUCT_VERSION` 仅在读旧文件兼容路径保留）。
4. `shell.log` 加轮转（小改动）。

### 迭代 B（3–5 天，中等改动）
5. 归档 `vendor/`、`parity/`、`docs/27`；删除依赖上游源码的 parity 工具，保留 fixture 单测。
6. 前端：删除 `patches/` + `MANIFEST` 门禁，改为直接编辑 + esbuild 构建（minify/懒加载）；
   i18n 改 key-based（先 zh/en），Rust 菜单/对话框文案同步本地化。
7. 更新链：ed25519 签名 + 启动静默检查 + 后台下载待安装；`FREEHAND_UPDATE_FEED` 仅 HTTPS。
8. 发布流程脚本化（一条命令出 installer + zip + GitHub Release）。

### 迭代 C（1–2 周，较大改动）
9. 模型请求常驻 runtime（§1.1）；`last_good` 写入优化（§1.2 第一步）。
10. 凭据加密（DPAPI/Keychain 可选）；token 放 fragment/一次性 ticket 或自定义协议。
11. Web 端 ChatGPT 登录；Windows MCP/ACP；TUI 高亮升级。
12. 若仍想要日志化 transcript / sqlite 会话索引，再单独立项（有迁移测试再做）。

---

## 7. 不建议做的事（避免负收益）
- 不要为了“精简”去拆超长文件或削减注释（需求方明确保留；收益是给评审者的可追溯性）。
- 不要把 `freehand.exe` 拆成多个二进制（单文件免安装是本项目分发优势；22 MB 可接受）。
- 不要在没有签名方案前把自动更新改成默认静默安装。
- 不要在拿掉 vendor 的同时删掉 fixture 单测（它们才是当前最稳的行为回归网）。

## 8. 风险与迁移注意
- 磁盘格式（transcript/meta/auth）变更必须提供**读旧写新**的过渡期；`session.json`/`meta.json` 是用户数据，不可静默丢。
- 去掉 parity 后，需要把“关键不变量”改写成本仓库自己的测试断言（否则回归网出现空洞）；建议先补 golden 快照再删对照。
- 门禁工具放在 `crates/freehand-gates` 时，保持当前 `build.ps1` 的 MSVC/Low-IL 环境包装（那是本机可构建的关键，不可丢）。

---

（另：2026-12-16 产品改名 FreeHand-rs、安装完成页运行复选框、数据目录迁移见 `docs/18` L-69、台账 242。）

## 9. 实施进度（2026-12-16，按本清单开始落地）

已完成（本次提交）：
- **§1.1 模型请求常驻 runtime**：`freehand-agent/src/send_client.rs` 用 `OnceLock` 共享 multi-thread runtime 取代每次请求新建的 `current_thread` runtime（`request_runtime()`）。
- **§1.5 `shell.log` 轮转**：桌面壳 `shell_log` 在超过 1 MiB 时轮转为 `shell.log.1`（`freehand-desktop-core::rotate_log_if_big`）。
- **§4 桌面纯逻辑抽 crate**：新增 `crates/freehand-desktop-core`（`navigation_allowed`、`split_service_url`、`service_url_from_line`、`version_newer`、`feed_from_github_release`、`is_release_asset_url`、`installer_path_allowed`、日志轮转 + 11 个测试），Linux CI 可测；`desktop/src-tauri` 仅保留 Tauri/WebView 胶水。
- **§4 发布流程脚本化**：新增 `tools/release.ps1`：`-Version 0.1.5.26` 一条命令完成门禁检查 →（可选）测试 → NSIS 安装包 → 源码 zip → git 提交/推送（重试）→ GitHub Release（已存在则复用）→ 上传资产 → 打印 SHA256。凭据优先 `$env:GITHUB_TOKEN`，否则读 Git Credential Manager。
- **§2/§4 Python-free 门禁起步**：新增 `freehand-gates` crate（`cargo test -p freehand-gates --test gates repository_static_checks_pass`）：裸 NUL 字节、README 测试函数数、web MANIFEST 哈希、登记补丁可重放且逐字节一致；CI `check` job 已接入。`tools/selfcheck.py` 的 13 项检查已全部移植进 `freehand-gates` 静态门禁（`crates/freehand-gates/src/selfcheck.rs`）；`tools/acceptance.py` 与 `tools/acceptance/*.py`（18 个检查器、119 条判据，约 2900 行）也已移植为 `cargo test -p freehand-gates --test gates acceptance_gate_passes`（`crates/freehand-gates/src/acceptance.rs`）：`--strict` 通过，汇总 69 auto-pass / 0 auto-fail / 47 manual / 3 unknown（原 Python 版 70/0/46/3，差的 1 条是 `A-M0-02` 需要 Python 跑 `gen_fixtures.py --check`）。`parity*.py`、`gen_fixtures.py`、`contract_extract.py` 仍需上游 Python 作参照，保留 Python。

尚未实施（后续迭代）：§1.2 transcript 增量日志、§1.3 会话索引（先量后改：`docs/benchmarks.md` 长会话 2026-12-18 结论为暂不实施）、§1.4 前端构建/去 patch、§2 归档 `vendor/`/`parity/` 与 `jsonpy` 清理、§3 的 i18n key-based 等（Web 端 ChatGPT 登录已完成）、§4 的 cargo-nextest/rust-cache/文档治理。§5 安全项已按 2026-12-18（R2–R7）与 2026-12-21 全量审查修复落地。

> 2026-12-18（R2–R7）：§5.1 凭据 DPAPI 信封（`freehand_core::secrets`，默认关闭，`FREEHAND_ENCRYPT_AUTH=1` 启用）；§5.2 桌面更新链 ed25519 签名清单（`update-manifest.json` + `.sig`，无签名只提示不自动安装）；§5.4 calltrace 保留期/上限（14 天 / 512 MiB）与 `freehand-rs --clear-trace`；§5.5 `withGlobalTauri: false`（shim 改用 `__TAURI_INTERNALS__`，对话框文案双语）；前端 i18n 逻辑测试（`tools/web-tests`）+ CI `js` job；P0-BE-01..07 验收自动化（`web_boot` + `bash_boot`，acceptance 76 auto-pass / 40 manual）。

> 2026-12-16 增补（借 iamsamyiok/freehand-rs）：实现可选的 `freehand-rs` 包装层（`crates/freehand-extras`：`--setup` 向导、危险命令审批门、带冷却/预算/成功率的路由池、`--doctor/--routes/--report`），随安装器分发；核心 `freehand` 的命令面、协议、落盘零改动（`docs/18` L-70、`docs/26` §10）。其余竞品借鉴项（静态 musl、签名更新、单二进制内嵌、录例门禁并入 xtask 等）**按需求方要求不做**。

> 2026-12-16 续（第 2 项全量）：路由池升级为**请求级**故障转移——共享 `freehand-routing`（状态分类：Switch\/Retry\/Fatal、按状态码冷却、连续重试阈值、按请求计日预算）+ `freehand-agent::failover`（同 transcript API 过滤、粘性主路由、Switch 同调用内切换、Retry 交回 turn 预算、Fatal 不干预核心恢复、Per-route config 覆盖合并）；`freehand-rs` 自动启用（显式路由参数或 copilot 除外）。真实两假 provider 冒烟与全量测试通过；见 `docs/18` L-71、`docs/26` §10。

> 2026-12-16 审计修复（`docs/audit/X-line-audit-and-iteration-2026-12-16.md` §8）：6 个子 agent 逐行审计（109 条：高 16 / 中 47 / 低 46）后完成全量修复第一批——16 条高全部落地（快照 verbatim 键、create_at 不覆盖、transcript 读失败不覆盖、路由状态原子/锁、Retry-After/超时/响应上限、WebSocket 握手超时、ACP 并发取消、path_text/pid_alive/percent_decode、`!command` Stop/进程组/输出上限、SSRF 钉 IP、git ls-files 死锁、snapshots 索引原子、桌面端口热更新/更新异步/状态锁、subtask 中止等），并修复大部分中项（见 §8 已修复/未实施清单）。设计新增 6 个回归测试；README 测试函数数 1856。

> 2026-12-16 A+B 批次：① 可选层——免费渠道预设（OpenRouter 免费 / 魔搭，含模型必填 + 日预算）、审批门 `ask` 终端确认（60s 超时拒绝/无 tty 拒绝）、`--report` 会话统计；② 分发——Linux musl workflow + `scripts/install.sh` 一行安装、Windows 便携 zip；③ 性能——`tools/bench-long-session.mjs` 长会话恢复基准、`tools/bench-compare.mjs` 成对对比、`control::history` mtime+len 缓存。详见 `docs/18` L-72、`docs/07` 245、`docs/audit/W`。

> 2026-12-16 续（文档 §9 两项可选能力）：`freehand-rs --serve [PORT]` 回环只读状态页（HTML + `/api/status` JSON，Host 校验，无密钥）；核心环境变量开关 `FREEHAND_SUBTASKS=1` 提供 `subtask` 工具——同一 turn 多个子任务并发执行、深度限制/信号量/超时杀进程树、子代理为独立 `freehand -p --json` 会话，默认关闭不影响上游工具表与等价行为。见 `docs/18` L-73、`docs/07` 246。
