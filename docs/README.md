# FreeHand Rust 重构文档

面向：负责把 `microsoft/FreeHand`（Python）重写为 Rust 的实现者。目标读者应当能只读本套文档就写出等价实现，不需要反复翻 Python 源码；需要精确到某一行时，文档给出文件名与行号。

## 当前状态（2026-12-31）
- 2027-01-02 独立源码评审 F1–F9 全量修复并发布 **v0.2.2.6**（台账 `docs/07` 359、`docs/16` §7.54；全量 2,518 passed / 0 failed / 5 ignored（153 结果集）、验收 101 auto-pass / 18 manual / 0 auto-fail；见 `CHANGELOG.md` 0.2.2.6）。
- 2026-12-31 第七轮源码审查修复并发布 **v0.2.2.1**（标签 `v0.2.2.1` → `d6d542c`，Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1；台账 `docs/07` 356–358、`docs/16` §7.53、`docs/18` L-136/L-137/L-138）：R7-01 会话锁按平台接线、R7-02 私有原子写、providers P2（TLS 根证书/失败降级/OAuth 回调/超时上限登记）、R7-07/08 启动与长会话优化、R7-09 桌面 IPC mock 补齐（桌面 59/59）、R7-03/04 `A-M9-06` 结构化校验 + runner 崩溃判定 + 验收阈值收紧（本机 101 auto-pass / 18 manual / 0 auto-fail，119 条）、parity guard recorded 219/45（报告哈希 `274dae68…`）、R7-06 发布闸门与性能 fail-closed、R7-05 文档台账同步。静态 `#[test]` 2,402（不含 gates）/2,425（含 gates）；全量 `cargo test --workspace --no-fail-fast` **2,445 passed / 0 failed / 0 ignored（151 结果集）**。
- 2026-12-30 上游 0.2.2 同步并发布 **v0.2.2**（更新清单已 ed25519 签名，安装包无 Authenticode；Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2，标签 `v0.2.2` → `aab8bba`；台账 `docs/07` 352–355、`docs/16` §7.52、差异 `docs/18` L-133/L-134/L-135）：`vendor/freehand-0.2.2` 入库（357 个文件）、`UPSTREAM.lock` 重钉 **0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5…`**；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION`、workspace Cargo、`desktop/package.json` `version`/`freehandProductVersion`、`tests/fixtures/version.json` 升 0.2.2；`docs/27` 符号表按 0.2.2 重生成（268 节）；前端 `patches/web-ui.json` `against` 0.2.2；静态 `#[test]` 2,387 不含 gates / 2,405 含 gates（分 crate：agent 316、cli 332、control 45、core 189、extras 52、providers 345、routing 20、server 394、session 130、tui 278、workbench 286、gates 18）；验收实跑 **90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence / 0 auto-fail**（`A-M8-07` 夹具已更 0.2.2，`A-M9-06` 由 0.2.2 parity 报告恢复实判）；`parity/reports/parity-0.2.2-2026-12-30.json` 124/124（0 fail / 0 drift），`parity/guard/manifest.json` 重录（217 文件）；安装包 `FreeHand_0.2.2_x64-setup.exe` 157,951,867 B（SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`，built_at 2026-12-30T20:38:22+08:00），源码包 `freehand-rs-src-0.2.2.zip` 16,377,119 B（SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`），`update-manifest.json`(192 B)+`.sig`(128 B) 已签名上传。
- 2026-12-30 文档一致性补齐（第四轮独立审查 R4-01～R4-05，台账 `docs/07` 349）：补录 v0.2.0.7 发布记录（CHANGELOG、`docs/25` §10）；README 与 `docs/25` 的当前测试数更新为全量 2,335/145、桌面 49/49、前端 25/25；gates 计数更正为 5 个（含 gates 2,314）；`docs/18` 顶部注明编号不复用并登记 L-132（`file:` URL query/fragment 差异）；`docs/25` §10 为 `v0.2.0` 标签缺失加注。
- 2026-12-30 全量修复实现（台账 `docs/07` 351）：验收门禁去掉 existence（73 条 → 44 条真实 auto-pass + 29 条明确 manual；总计 90 auto-pass(static 19/runtime 71) + 29 manual + 新增 `--strict-all`）；macOS CI 全量测试、Windows 平台验收/安装器 Web 预检、Linux musl 发布冒烟、`perf.yml` 定时性能工作流与 `tools/perf/perf-suite.mjs`；发布脚本支持可选 Authenticode 签名（`signtool`）、`package-source -Commit`（发布提交后打包）、`-ApiBase` 本地 mock 发布流（13/13）；gates 自身 18 项（含新门禁 11 项），静态 2,310 不含 gates / 2,328 含 gates；全量 **2,349 passed / 0 failed / 0 ignored（145 结果集）**。
- 2026-12-30 第四轮审查后续修复（台账 `docs/07` 350；R4-06～R4-09、O-1）：补建本地标签 `v0.2.0`；`file:` URL 剥离 `?query`/`#fragment` 对齐上游；`freehand-gates` 统计只数行首属性（gates 自身 7 个，含 gates 2,317）并新增 README 声明计数/前端/桌面/全量一致性校验与豁免清单审阅哈希钉；`parity/reports` 纳入守卫清单（recorded 216 文件）；`release.ps1` 改为草稿发布 + 上传后校验 + 拒绝覆盖。
- 2026-12-30 上游 0.2.0 → 0.2.1 同步并发布 v0.2.1（无签名；台账 `docs/07` 346–348、`docs/16` §7.51、差异 `docs/18` L-129/L-130/L-131；Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.1）：`vendor/freehand-0.2.1` 入库、`UPSTREAM.lock` 重钉 **0.2.1 / 62 文件 / 29,195 行 / tree `39d18259…`**；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION`、workspace Cargo 版本、`desktop/package.json` `version`/`freehandProductVersion`、`tests/fixtures/version.json` 均升 0.2.1；`docs/27` 符号表按 0.2.1 重生成；前端 `web/` 41 文件（10 全等 + 29 补丁含 14 locale 品牌改名 + 2 本地新增）；验收 90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence / 0 auto-fail（`A-M9-06` 由 0.2.1 parity 重录恢复）；`parity/reports/parity-0.2.1-2026-12-30.json` 124/124（0 fail / 0 drift），`parity/guard/manifest.json` 重录；安装包 `FreeHand_0.2.1_x64-setup.exe` 157,769,438 B（SHA256 `86fa79c61f9baac61e83f6e9f954d6a86e6a0176b29c421c62f2bc8d1ba66c99`，built_at 2026-12-30T15:31:29+08:00），源码包 `freehand-rs-src-0.2.1.zip` 13,639,660 B（SHA256 `82182dbef1a849898deead3a817d3f24fb327161370065d585b4e03dba99d334`）。
- 2026-12-29 v0.2.0.8 安全加固、控制层抽取与等价强类型化并发布（无签名，台账 `docs/07` 345）：审批门按命令位置判定并默认开启；Windows 凭据默认 DPAPI 加封；trace 权限收紧；safepath 目录句柄化；抽出 `freehand-control` crate，CLI 的 ACP/live 不再依赖 `freehand-server`，tui/server/workbench 可选 feature；配置键/Settings、ItemKind、EventKind 等价强类型化；`APP_VERSION = 0.2.0.8`；安装包 `FreeHand_0.2.0.8_x64-setup.exe` 156,911,714 B（SHA256 `b9448169…bac5`），源码包 `freehand-rs-src-0.2.0.8.zip` 10,429,365 B（SHA256 `da64c768…4856`）；GitHub Release `v0.2.0.8`。
- 2026-12-29 v0.2.0.6 点击「插入」后「插入」与「撤回」按钮都置灰并发布（无签名，台账 `docs/07` 344）：成功后保持禁用（消息已交给当前回复，不能撤回或修改），只有未真正出队失败时恢复；`APP_VERSION = 0.2.0.8`；安装包 `FreeHand_0.2.0.6_x64-setup.exe` 156,873,248 B（SHA256 `52dacd44…7c99`），源码包 `freehand-rs-src-0.2.0.6.zip` 10,316,840 B（SHA256 `6a91527f…20b1`）；GitHub Release `v0.2.0.6`。
- 2026-12-29 v0.2.0.5 修复安装器误删 `freehand-rs.exe` 并发布（无签名，台账 `docs/07` 343）：安装段 `Delete "FreeHand-rs.exe"` 与统一运行时 `freehand-rs.exe` 大小写同名，把刚复制的运行时删掉，导致桌面壳复用旧开发版服务（旧页面）；删除该行后安装目录保留运行时。`APP_VERSION = 0.2.0.5`；安装包 `FreeHand_0.2.0.5_x64-setup.exe` 156,873,071 B（SHA256 `cc825a1c…8832`），源码包 `freehand-rs-src-0.2.0.5.zip` 10,313,215 B（SHA256 `eb95e215…d4b3`）；GitHub Release `v0.2.0.5`。
- 2026-12-29 v0.2.0.4 界面去掉「排队/插入」字样并发布（无签名，台账 `docs/07` 342）：发送按钮提示 Send (Enter)、运行中提示 `Enter sends after this session · Esc stops`、排队消息头 `Sends after this session`；只保留排队消息行「插入」按钮（撤回左侧）；`APP_VERSION = 0.2.0.4`。安装包 `FreeHand_0.2.0.4_x64-setup.exe` 156,873,073 B（SHA256 `3769927d…cc5a`），源码包 `freehand-rs-src-0.2.0.4.zip` 10,311,613 B（SHA256 `964fd660…c78a`）；GitHub Release `v0.2.0.4`。
- 2026-12-29 v0.2.0.3 移除已下线的常驻层模块并发布（无签名，台账 `docs/07` 341）：删除对应 crate（100 项测试）、`freehand-rs` 常驻层子命令族、桌面壳菜单/面板窗口与测试、设计稿；文档按 0.1.6.15 对照清理；静态 `#[test]` 2,149（−104；全树 2,160）；全量 2,174 passed / 0 failed / 0 ignored（138 个结果集）；桌面 37/37；前端 25/25；前端输入框默认排队（去掉 Queue/Insert 切换）、排队消息行增加「插入」；`APP_VERSION = 0.2.0.3`。安装包 `FreeHand_0.2.0.3_x64-setup.exe` 156,873,081 B（SHA256 `4bb0c02a…3fe6`），源码包 `freehand-rs-src-0.2.0.3.zip` 10,311,095 B（SHA256 `44040407…b1e6`）；GitHub Release `v0.2.0.3`。
- 2026-12-28 v0.2.0.2 修复桌面自动更新（无签名，台账 `docs/07` 339–340、差异 `docs/18` L-128）：更新器以 `Start-Process -Verb RunAs -ArgumentList '/S'` 静默安装（UAC 确认后不再弹交互向导/“卸载旧版/覆盖安装”对话框），`installer.nsi` 的 `.onInstSuccess` 在静默安装成功后经 explorer 重启应用；`APP_VERSION = 0.2.0.2`；安装包 `FreeHand_0.2.0.2_x64-setup.exe` 157,898,104 B（SHA256 `b6b1e3e8…dd2a`），源码包 `freehand-rs-src-0.2.0.2.zip` 10,631,265 B（SHA256 `26c77505…1d35`）；GitHub Release `v0.2.0.2`。
- 2026-12-28 v0.2.0.1 修复与发布（无签名，台账 `docs/07` 337–338、差异 `docs/18` L-126/L-127）：6 个 auth 测试显式屏蔽宿主 `FREEHAND_ENCRYPT_AUTH`；OAuth loopback 回调响应半关闭写端避免 RST 丢响应（`freehand-providers/src/oauth_close.rs`）；文档计数/状态清理（`#[test]` 2,253 不含 `freehand-gates`、全树 2,264）；`APP_VERSION = 0.2.0.1`（`VERSION`/`PRODUCT_VERSION` 保持 0.2.0）。安装包 `FreeHand_0.2.0.1_x64-setup.exe` 157,898,012 B（SHA256 `73ec395d…7d95`），源码包 `freehand-rs-src-0.2.0.1.zip` 10,627,054 B（SHA256 `41c3b1c1…d916`）；GitHub Release `v0.2.0.1`。
- 2026-12-28 上游 0.2.0 差分重录与等价修补（台账 `docs/07` 336、差异 `docs/18` L-125）：修复 `E:/Agent/FreeHand/.venv`（Python 3.13.9 + prompt_toolkit/rich/anthropic/pillow），从 git 历史恢复 parity 台架并以 0.2.0 上游重录 124 条基线，生成 `parity/reports/parity-0.2.0-2026-12-28.json`（124/124，0 fail / 0 drift，来源与 `UPSTREAM.lock` 一致）；移植版补上 `--effort persistent`、`TICKET_TTL_S=1800`、导出 HTML 样式空行（及测试/夹具/验收期望），`A-M9-06` 恢复 auto-pass（验收 46 实判 / 73 existence / 0 manual / 0 auto-fail）；语料守卫清单重录。

- 2026-12-27 上游 0.1.6 → 0.2.0 同步（台账 `docs/07` 333、差异 `docs/18` L-124）：`vendor/freehand-0.2.0` 入库、`UPSTREAM.lock` 重钉为 **0.2.0 / 57 文件 / 27,297 行 / tree `324c0af9…`**；差异报告 `docs/audit/upstream-update-0.2.0.md`（6 个新增模块、31 个修改模块）；实现与前端对齐 0.2.0（多问题工具、MCP OAuth、persistent reasoning、`/model` 跨连接、侧栏搜索、`-p --json error_code` 等）；静态 `#[test]` 2,253（+177），全量 **2,277 passed / 0 failed / 0 ignored（150 个测试结果集）**；`fmt`/`clippy`/静态门禁/验收门禁（45 实判 / 73 existence / 1 manual A-M9-06 / 0 auto-fail）/parity guard 通过；前端 25/25、桌面 45/45。
- 2026-12-28 产品版本随上游升为 0.2.0 并发布 v0.2.0（无签名，台账 `docs/07` 334）：安装包 `FreeHand_0.2.0_x64-setup.exe` 157,898,151 B（SHA256 `081a9e8e573c2cce41569b8505b38ffe41066b2960d265a0ec8102af42384c6b`）；源码包 `freehand-rs-src-0.2.0.zip` 10,573,532 B（SHA256 `c6b5adeee8a37e81f56858b1facd4033d6d068458d3f376a6704dada23df7af8`）；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0`。
- 2026-12-25 源码级审查 F1–F5 并行修复（台账 `docs/07` 327、差异 `docs/18` L-122）：F1 `looks_complete` 截断 GIF/JPEG 不再越界 panic；F2 会话 `images`/`queued-images` 路由加 20 MB 上限与 413；F4 附件解码前预检 40 MP 并显式设置 `image::Limits`；F5 删除会话加 tombstone + `folder_gate` 竞态修复。新增 17 项回归（core +3、server +10 等），静态 `#[test]` 2,047；变更 crate 定向 **618 passed / 0 failed（47 个结果集）**；全量 `cargo test --workspace --no-fail-fast` **2,074 passed / 1 failed / 0 ignored（143 个结果集；唯一失败为既有桌面冒烟在无 GUI 自动化会话的环境限制）**；`fmt`、`clippy -D warnings`、静态/验收/parity guard 三件套通过。
- 2026-12-24 迭代（`docs/30` 第一至十批及补录，完成状态见 `docs/30` §九、台账 `docs/07` 289～321）：审批门绕过加固与桌面首次启动默认 deny、更新通道收紧（无签名不自动安装、打包态忽略本地 feed）、私钥卫生与 `desktop/build` 入库、发布脚本 `-DryRun`、SSE 空行分帧与 `docs/18` 修正；静态测试 1,959、桌面 34/34；第四批含 bash 默认剔除密钥环境变量、桌面默认 DPAPI、actions 固定 SHA、contract.draft 归档、0.1.6.13 基准与 server 复用 core::jsonpy；第五批 `freehand-server` 4 处共享 Tokio runtime（`crates/freehand-server/src/runtime.rs`）；第六批 `blocking::Client` 按超时复用（`workbench/src/http_client.rs`、`cli/auth.rs`）与 `live.rs` worker 共享 runtime；第七批 TUI 上下文压缩 slam 动画（`TranscriptEdit` 事件、`App::slam`、4 行 stage 与结果行入 log）；第八批 Electron 体积分析（`docs/28` §1.1.1）与 200 MB 打包告警；第九批 `electronLanguages` 仅打包 zh-CN/en-US、`Find-VsDevCmd` 优先 vswhere（`env.ps1`）并接入构建脚本、08/09/19/21 四个历史文档归档 `docs/archive/`。
- 版本：`PRODUCT_VERSION = 0.2.2`，`APP_VERSION = 0.2.2`（2026-12-30 随上游 0.2.2 同步并发布 v0.2.2；此前 0.2.1 等历史见 `docs/25` §10）；桌面壳 `desktop/package.json` 的 `version = 0.2.2`、`freehandProductVersion = 0.2.2`（最新已发布 `v0.2.2`，更新清单已签名、安装包无 Authenticode，https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2）。GitHub Release `v0.1.6.12` / `v0.1.6.13` / `v0.1.6.14` / `v0.1.6.15` 、`v0.2.0`（2026-12-28，无签名，安装包 157,898,151 B，SHA256 `081a9e8e…4c6b`，见 `docs/07` 334）、`v0.2.0.1`（2026-12-28，无签名，安装包 157,898,012 B，SHA256 `73ec395d…7d95`，见 `docs/07` 338）、`v0.2.0.2`（2026-12-28，无签名，安装包 157,898,104 B，SHA256 `b6b1e3e8…dd2a`，见 `docs/07` 340）与 `v0.2.0.3`（2026-12-29，无签名，安装包 156,873,081 B，SHA256 `4bb0c02a…3fe6`，见 `docs/07` 341）、`v0.2.0.4`（2026-12-29，无签名，安装包 156,873,073 B，SHA256 `3769927d…cc5a`，见 `docs/07` 342）、`v0.2.0.5`（2026-12-29，无签名，安装包 156,873,071 B，SHA256 `cc825a1c…8832`，见 `docs/07` 343）与 `v0.2.0.6`（2026-12-29，无签名，安装包 156,873,248 B，SHA256 `52dacd44…7c99`，见 `docs/07` 344）已发布（Electron + TypeScript 桌面壳、无签名清单）；`v0.1.6.13` 修复 Electron 自动更新在无签名清单时回退 Release 资产 SHA-256（安装包 168,780,338 B，SHA256 `04a176a7…d47e`，见 `docs/07` 286）。
- 桌面壳：**Electron + TypeScript**（`desktop/src/*.ts` → `dist/*.js`；electron-builder 解包 + `desktop/installer.nsi` NSIS 安装包；Rust 统一运行时 `freehand-rs.exe` 与 `web/` 随包分发）。原 **Tauri v2** 壳与 `freehand-desktop-core` crate 已于 2026-12-23 删除（`8d5c031`）；文档中仍写 Tauri 的 `05/08/09/10/12/archive/audit` 等章节为历史口径，**现行桌面说明以 `docs/25` §6、`docs/26` §5、`README` 为准**。
- 上游基准：`UPSTREAM.lock` = 0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`（`vendor/freehand-0.2.2`；2026-12-30 由 0.2.1 升级，差异 `docs/18` L-133/L-134/L-135、台账 `docs/07` 352–353；`vendor/freehand-0.2.1`、`vendor/freehand-0.2.0` 为历史基线）。
- 门禁（2026-12-31 R7 修复后）：验收实跑 **101 auto-pass / 18 manual / 0 existence / 0 auto-fail / 0 unknown**（119 条；无交互式桌面时桌面项按跳过记 manual）；静态门禁、parity guard（recorded 219 文件 / 45 cases，heldout 1/13）通过；Rust 全量 **2,445 passed / 0 failed / 0 ignored（151 结果集）** 与三门禁通过、前端 25/25、桌面 59/59；静态 `#[test]` 现为 2,402（不含 gates）/ 2,425（含 gates）。
- 差分证据：最新报告为 `parity/reports/parity-0.2.2-2026-12-30.json`（上游 0.2.2 / tree `1f4a9ef5…`，124/124，0 fail / 0 drift），`A-M9-06` auto-pass；历史 0.2.1 报告保留备查。
- 现行命令入口见 `docs/25` §1/§5；原 Python 工具（`tools/*.py`）已于 2026-12-18 归档（`docs/18` L-87）。本套文档中的历史章节保留当时口径，**以本块与各文档顶部/末尾的“当前”说明为准**。

## 文档地图

| 文档 | 内容 | 何时读 |
|---|---|---|
| [25-build-test-release.md](25-build-test-release.md) | **环境、构建、测试、打包、依赖手册**：本机工具链与 Low IL、`env.ps1`/`build.ps1` 用法、测试环境与排障、NSIS 打包与版本号、依赖约束、CI 对照 | 要编译/测试/出安装包时 |
| [26-security.md](26-security.md) | **用户向安全模型**：能力边界（无沙箱）、信任文件夹、凭据与权限、web 鉴权/预览源、桌面导航守卫、更新与外部请求清单 | 部署/使用/评审安全时 |
| [27-upstream-symbol-map.md](27-upstream-symbol-map.md) | **上游符号映射表**：Rust 注释里的 `agent.Agent.run_turn` 等符号 ↔ vendored 0.2.2（2026-12-30 重生成） 的 `file.py:行号`；由 `cargo test -p freehand-gates --test gates repository_static_checks_pass` 的 `upstream-line-refs` 检查防止注释退回漂移行号（旧 Python 工具已归档） | 追上游升级、定位移植落点时 |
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

更早的历史批次（2026-12-09 至 2026-12-18）已移入根 [CHANGELOG.md](../CHANGELOG.md) 的“历史批次摘要（自 docs/README 移入）”一节；台账编号见 [docs/07](07-reconciliation.md)。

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
| 5 | **决策七（2026-12-24）：CLI/Web 凭据默认不加密，桌面默认加密** | 选 A：CLI/Web 的 `FREEHAND_ENCRYPT_AUTH` 默认关闭（显式 `=1` 才用 DPAPI 信封），维持 `auth.json` 与上游字节契约；桌面打包版启动本地服务默认 `FREEHAND_ENCRYPT_AUTH=1`（显式 `0` 可关），默认保护凭据。 |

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
