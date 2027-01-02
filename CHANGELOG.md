# 变更记录（CHANGELOG）

按版本倒序。更细的台账（条目编号、证据与验证）见 `docs/07-reconciliation.md` 与 `docs/16-upstream-tracking.md`。

## 0.2.2.6（2027-01-02，独立源码评审 F1–F9 全量修复）

- 测试与门禁：`find_requires_one_match` 不再硬编码年份（改为从生成 id 取 `&name[..4]` 前缀）；验收门禁 A-M9-05 的静态检查覆盖 `live.rs` 与 `live/*.rs`（`paste_image` 在 2026-12-31 拆分后位于 `live/turn.rs`），不再误报；`test_stopped_receipt_is_already_idle_and_can_rewind` 在 rewind 前等待 checkpoint 的 turn-end 落盘（最多 5s），消除并行负载下的偶发 409。
- 安全与健壮性：终端门禁状态表在 `pending.len() >= 64` 时清理非活跃终端并在 `close` 时移除（`pty::terminal_ids`）；HTTP 鉴权的 `Bearer` scheme 与 `application/json` media type 改为 ASCII 大小写不敏感（RFC 9110，同步 `request_pipeline` 断言与模块文档）；`in_scoped_temp` 在 Unix 上要求 temp 下 `freehand-*`/`fh-*` 条目的属主为当前用户；命令门禁对动态命令名（`$x`/`${x}`/`$(...)`/反引号）携带破坏性参数（`-rf`/`-Recurse -Force`/`/s /q`/`of=/dev/…`）fail-closed（`x=rm; $x -rf /`）；CLI 原生更新强制 Ed25519 清单签名（`FREEHAND_UPDATE_PUBKEY` 或内置发布公钥、`<manifest>.sig`，缺失/不符/被篡改均拒绝并新增测试），`freehand-cli` 增加 `ring` 依赖。
- 运维：新增 `scripts/clean-test-cache.ps1` 清理 `debug/build/freehand-*` 的旧哈希目录（默认保留 7 天，`-WhatIf` / `-KeepDays`）。
- 版本与文档：`APP_VERSION` / `freehandProductVersion` = 0.2.2.6；README `#[test]` 计数 2,483→2,485（不含 gates）/2,512→2,514（含 gates）；`docs/10` 的 freehand-cli 测试数 342→343。
- 验证：`cargo test --workspace --no-fail-fast` 2,518 passed / 0 failed / 5 ignored（153 结果集）；`fmt` / `clippy -D warnings -D clippy::undocumented_unsafe_blocks` / 静态门禁 / 验收门禁（101 auto-pass、18 manual、0 auto-fail）通过。

- 发布（2027-01-02）：标签 `v0.2.2.6` → `40d92e8`，GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.6；安装包 `dist/installer/FreeHand_0.2.2.6_x64-setup.exe` 158,088,155 B（SHA256 `74b4395fe467190bf851f2c2b90da2ad626e8ad6e7770792162ad4225fb36037`）；源码包 `dist/freehand-rs-src-0.2.2.6.zip` 16,610,651 B（SHA256 `2d88bb6c00a279a2c540483a8f1af8a8f995baf65a1cb28358515268dd378879`，commit `40d92e8`，2418 文件）；`update-manifest.json` 196 B + `update-manifest.json.sig` 128 B（ed25519，仓库外私钥）；四资产回读 size/digest 一致后 draft→published；安装包无 Authenticode 签名。发布闸门：完整门禁/测试/打包在同一次运行中全部通过（fmt/clippy/全量测试/验收/package-exe/版本校验），`git push` 因凭据交互挂起后手动完成；续跑使用 `-SkipBuild -SkipTests -AllowSkipGate`（原因记录于 `dist/release-gate.json`）。

## 0.2.2.5（2026-12-31，独立评审 P2/P3 批次）

- 低危与治理项：`safepath` Windows 去掉 `FILE_SHARE_DELETE` 并处理 `FILE_ATTRIBUTE_READONLY` 删除/覆盖，Unix `open_write_at` 以 `O_NONBLOCK`+`fstat` 校验普通文件/nlink 并先删后建（防硬链接写穿与 FIFO 阻塞），`remove` 对缺失 root 幂等；hooks 临时文件 Unix 0600；`acquire_path` Windows 瞬时共享冲突在预算内重试；`secrets` 宽松 helper 文档警示；`--serve`/`--report`/`--doctor` 使用无副作用只读状态读取（`load_state_ro`）并在 JSON/输出暴露 `config_error`，`serve` 连接名额 CAS 预留；`setup` 配置写入失败时明确告知“密钥已保存、配置未写”；`html_preview` 服务时校验 grant TTL + 常量时间比较；SSE `hello.state` 与 `seq` 取自同一订阅锁内快照；gates `runner` 不再把 `# TODO` 算通过、Node 非零退出恒判失败；`perf-suite` 必带 `--baseline` 或显式 `--record-only`，bootstrap 记录不得作比较锚点，基线中消失的工作负载记为回归；行数豁免清单移除已回落到 1000 行内的 `workbench/mcp.rs`。
- 补充（重构/性能/治理）：拆分全部巨型文件（行数豁免清单由 28 项缩到仅 `freehand-cli/src/lib.rs` 1 项，所有拆分后的入口与新增子模块均 ≤1000 行）：turn/agent/send_client、send/ws/oauth/anthropic/chat、cli auth/diagnostics/headless/live + 统一 `argv_scan`、tui app/input/render、snapshots/export/get、control mod/session/turn、server routes_settings/routes_search/pty、session store、core copilot；providers `deployment()` 与 Anthropic relay 去重；恒真 helper 测试改 `#[ignore]`（`--include-ignored` 驱动）、`upstream_source_manifest` 改显式 ignore 与 `FREEHAND_UPSTREAM_0_1_5`；gates 增 `acceptance-baseline.json` 按 id 档位回归检查、`desktop_dist_ready` 改校验 `desktop/dist/build-manifest.json` 内容哈希（新增 `desktop/scripts/write-build-manifest.mjs`）；性能：compaction 回滚快照延迟 clone、图片冻结只读快路径、`usage_checkpoint` 流式 SHA-256 不克隆 transcript、流式路径不再同时驻留原始 body 与解析后事件（Responses/Chat/Anthropic 增量状态）、`StallStream.observed` 8 MiB 上限。

- 版本与文档：`APP_VERSION`/`freehandProductVersion` = 0.2.2.5；README/docs/10 测试计数同步为树内实测（`#[test]` 2,483 不含 gates / 2,512 含 gates；桌面 65/65）。

- 发布（2027-01-02）：标签 `v0.2.2.5` → `0ec9e22`，GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.5；安装包 `dist/installer/FreeHand_0.2.2.5_x64-setup.exe` 158,080,323 B（SHA256 `c95a3e96c12df8731941ad0513711039bea646cfa4435cf9ea8e1808bd886c7d`，built_at 2027-01-02T08:16:14+08:00）；源码包 `dist/freehand-rs-src-0.2.2.5.zip` 16,602,838 B（SHA256 `6aa9d7d84699ae425eebe34fdfa7905982a66c34f5818d663bf9326b0e2fd91f`，commit `0ec9e22`，2417 文件）；`update-manifest.json` 196 B（SHA256 `9403817a6ef35127793cff634a67bb75b086ac644658a3846d78c8cdfec1ed48`）+ `update-manifest.json.sig` 128 B（SHA256 `23958c1ab34e890ce450ce90e00e3259c5f986dd08f87a7926206c5df3c38909`，ed25519，仓库外私钥）；四资产回读 size/digest 一致后 draft→published；安装包无 Authenticode 签名（SmartScreen 提示，请核对 SHA256）；发布闸门按 `-SkipTests -AllowSkipGate` 跳过全量/验收（原因记录于 `dist/release-gate.json`：本机低完整性环境无法运行依赖 MSYS bash/PTY/桌面的环境性用例；fmt/clippy -D warnings/静态门禁/parity guard/gates 单测/各 crate 单元测试/桌面 65/65/前端 25/25 已实跑通过）。

## 0.2.2.4（2026-12-31，独立评审 P2 批次）

- 正确性与边界：`safepath` Windows 只读属性/目录共享语义、Unix 硬链接与 FIFO（见 0.2.2.5 合并项）；`hooks` Unix 超时杀进程组此前已在 0.2.2.2 落地；`mcp_oauth` 不匹配 state 的回调回 400 并继续等待、`refresh` 持锁；桌面更新器签名清单 64-hex 校验与不回退未签名摘要、临时目录清理跳过符号链接/junction、curl/powershell 使用 SystemRoot 绝对路径、`file-thumbnail` 限定当前会话目录；`web.rs open_browser` 改用 `shell_open`；`package-exe.ps1` 对命令行 PFX 密码告警。
- 测试与门禁：`perf-suite` 自测更新（9/9）；README 同节计数矛盾清理；`gates` 证据文案按实测退出码列表推导。

## 0.2.2.3（2026-12-31，独立评审 P1 批次：可靠性与边界收敛）

- 网络与认证：OAuth `login`/`logout` 在 `auth.lock` 内读-改-写（防并发刷新丢失轮换 refresh_token），阻塞客户端禁重定向，`revocation_endpoint` 仅接受与 auth base 同源的 https 地址，`FREEHAND_AUTH_BASE` 拒绝非回环 http，`open_url` 仅放行 http(s)，错误消息/`requests.jsonl` 统一脱敏 URL userinfo（`ModelError` 构造层）。
- Agent：`meta.json` 单调性/ journal 下限校验与 `transcript_edit_tail` 形状过滤（预算与轮次计数不可被模型回改；`meta_reverted` 入 journal）；Copilot `persist_turn_end` 安全切片；Anthropic keep-alive 生命周期绑定到 response；subtask `--print=<task>` 单参数、输出/摘要上限、自动创建 cwd；`redact_env_secrets` 改用 `vars_os` 并优先替换最长密钥；failover `cooldown_s:0` 单次调用内不重复选择已 Switch 失败的路线`hooks` Unix 进程组与 `failover` 初始路由修复见 0.2.2.2。
- 控制面/后端：Hub 淘汰以 `Arc::strong_count==1` 保护已取出 Controller 并循环降到阈值；PTY 写不再持 process 锁、终端表遍历先快照释放锁；`!command` shell 运行中禁止删除会话/undo/rewind；CSP `frame-src` 收紧为 `'self' blob:` + 精确预览源。
- 工作台/会话：`gitenv` 发现命令净化 `GIT_*` 并覆盖 `diff.*`/`core.pager`；workbench 写入与连接保存前校验 `compaction`；MCP 行/事件/通道上限与单请求总 deadline；快照 `diff`/`restore` 校验 commit、`diff_report` 用 `:(literal)`、超时杀进程树、`snapshot_gc` stdin 线程化、`warm-index.lock` 清理；catalog 锁迁入 home 并限长响应；`session_search` 内部小写化；导出仅读取会话内路径。
- CLI/桌面/更新器：Rust 构建不再自动走 pip/managed 更新路径（`is_native_build`），`auto_update` 默认关闭（需显式 true）；桌面签名清单不回退、临时下载清理与绝对路径加固、缩略图目录白名单。

## 0.2.2.2（2026-12-31，独立评审 P0 批次：护栏可信 + 并发正确）

- 审批门：启动器通过 `FREEHAND_GATE_POLICY` 向 gate 传入不可变策略快照（gate 不再重读模型可写的 `extras.json`），移除 `FREEHAND_EXTRAS_YOLO` 环境变量授权，gate 子进程剥离内部变量；`freehand-core::gate` 重写 shell/Windows 命令分类（引号与 ANSI-C `$'..'` 解码、子 shell/复合命令/保留字、多赋值、带值选项包装器 `sudo -u`/`env -u`/`time -o`/`timeout`/`nice`/`setsid`/`watch`/`su -c`、stdin 喂 shell 与进程替换 fail-closed、Windows `del /s`/PowerShell 别名与前缀/`format E:`/`cmd /c"..."`、设备路径归一化），去掉去引号递归造成的误报；Web/工作台终端行门统一为 `TerminalGate`（控制序列污染→下一次提交 fail-closed），工作台缺失 `extras.json` 的默认与路由层一致为启用 deny。
- 终端与显示：TUI 输出边界清洗（仅保留合法 SGR，丢弃 OSC/CSI/控制字符，`status_line_row` 状态机，粘贴/历史过滤 C0），`expand_pastes` 单趟扫描防死循环与重复展开。
- 并发与数据完整性：`lock.rs` 进程级持有表（`busy`/重复获取不再打开新句柄释放 Windows 锁）；snapshot `guard()` fail-closed 返回错误；`hooks` Unix `process_group(0)` 与超时兜底；failover `active_client()` 不再抢占 sticky；非 failover 路由池预算在状态锁内预留（`record_reserved`）。
- Providers：WS `response.incomplete/failed` 状态与详情透传（不再硬编码 completed）；SSE `error` 作为终态；Windows 系统证书库（ROOT/CA，用户与本机）接入 rustls 根；证书错误按 source 链与去 URL 文本判定。
- 门禁：`A-M4-09` 不再在 release 路径跳过 130 断言且证据从实测推导；`runner::run_command_timeout` 统一带超时杀树运行外部命令（修复 `acceptance_gate_passes` 挂死）；`guard --record` 在 CI 下拒绝。
- 版本：`APP_VERSION`/`freehandProductVersion` = 0.2.2.2（后续 0.2.2.3–0.2.2.5 依次叠加）。

## 0.2.2.1（2026-12-31，第七轮源码审查修复）

- 运行时修复：Windows 会话锁按平台接线（`session_lock_path_in`）；`auth.json`/ChatGPT 令牌私有原子写 `write_private_atomic`；统一 TLS 根证书 loader（webpki + Unix bundle + `SSL_CERT_FILE`/`SSL_CERT_DIR` fail-closed）、`build_client` 失败返回终态 `ssl_cert` 不降级、OAuth 回调并发/超时与 RNG 收紧、保留 Retry-After 300s / timeout 3600s 防护并登记；skills 头部有界读；transcript 编辑恢复单实现与 `step_len` 接线；failover 状态事务 `spawn_blocking`；`context_prompt` 虚拟尾注；审批门 NVMe/物理盘、casefold、状态读取重试、extras.json 保存锁；启动/长会话优化（预解析不建 Tokio、build_id 缓存、ACL 缓存/跳过、history LRU、pending_returns 去重限 64、Hub 空闲淘汰）。
- 门禁/证据链：`A-M9-06` 结构化校验与负例、`exec_cargo` 非零/缺汇总即 error、验收阈值 119 / Windows auto≥85 manual≤34 / 非 Windows ≥78/≤41、`UPSTREAM.lock` lines 校验、guard 纳入模型数据文件（recorded 219/45）、128 个 parity 元数据源字段更正、报告 provenance 恢复（hash `274dae68…`）；P0-IPC 7 项映射桌面 mock（electron ipc-main 10 项，桌面 59/59）并修正 0.2.2 关窗到托盘语义。
- 发布/CI/性能：`release.ps1` 正式模式拒绝无记录 `-SkipTests/-SkipBuild`（需 `-AllowSkipGate -Reason` 并落记录）；CI 新增 `tools`/`release-preflight` 并补齐 Node/jsdom/desktop 依赖；`perf-suite` fail-closed、阈值 15%+绝对余量、环境校验增强、冷启动标注；`perf.yml` Ubuntu+Windows 矩阵；新增 `benchmarks/perf-baseline-0.2.2-win-release.json` 实测基线。
- 文档/台账：README、CHANGELOG、docs/07、docs/10、docs/11、docs/16、docs/17、docs/18（L-132/L-136/L-137/L-138）、docs/25、docs/26、docs/README、parity/reports/README 同步；`env.ps1` 临时目录优先 E 盘；测试数 2,402/2,425（gates 23）；全量 `cargo test --workspace --no-fail-fast` 2,445 passed / 0 failed / 0 ignored（151 结果集）；验收本机 101 auto-pass / 18 manual / 0 auto-fail（无交互桌面约 94/25）。安装包未做 Authenticode（风险接受，下次发布前仍待决策）。
- 发布：标签 `v0.2.2.1` → `d6d542c`；GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2.1；`dist/installer/FreeHand_0.2.2.1_x64-setup.exe` 158,007,888 B（SHA256 `80a23e0b78a2e9098f5b1e88d73c55d2b1e0365f2cf407d063a0c26940e1cf6c`）；`dist/freehand-rs-src-0.2.2.1.zip` 16,431,842 B（SHA256 `fd10cf44797999b0cf458d80ee0a3327d7a3dfac7dfe4523c7320943a9b5f1c6`）；`update-manifest.json` 196 B（SHA256 `65b7a292368beebfa4f668ea03e186fbe80c350e1bc73a891b60e01bcc5ae565`） + `update-manifest.json.sig` 128 B（SHA256 `180e507966a2313b587e28b669adb2f07a78be2a8a6b7efd38bba3ce1db17105`）（既有 ed25519 密钥签名，上传回读 size/digest 一致）。

## 0.2.2（2026-12-30，上游同步，更新清单已签名 / 安装包无代码签名）

- 上游 `microsoft/FreeHand` 0.2.1 → **0.2.2** 同步收尾：`vendor/freehand-0.2.2` 入库（357 个文件），`UPSTREAM.lock` 重钉 **0.2.2 / 62 文件 / 29,785 行 / tree `1f4a9ef5fc4210526f502439ad456066c124060ca3496047355df835e1032fdf`**；`docs/27` 符号表按 0.2.2 重生成（268 节）；`VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.2，workspace `Cargo.toml`/`Cargo.lock` = 0.2.2，`desktop/package.json` `version`/`freehandProductVersion` = 0.2.2，`tests/fixtures/version.json` = 0.2.2（`docs/18` L-133）。
- 0.2.2 要点（按树内已同步实现核对）：16 种语言（`Settings → Appearance` 语言选择并跟随浏览器语言；14 个 `locale-*.js` + en/zh）；Windows 桌面关闭窗口进托盘、托盘菜单与 `Ctrl+Q` 完全退出；终端回复中 Web 链接可点击（SSH/无桌面时复制地址），终端无文本粘贴可附剪贴板图片；连接名称/自定义图标徽标、加载后的本地回复图片随会话保留；持久 MCP 服务器按仓库/文件夹隔离（显式 `cwd` 优先，原生 Windows 仍每次调用启动）；文件 undo 限额延续（跳过 >10 MiB 与部分下载、单轮 100 MiB 预算、每会话 100 检查点、30 天过期）；rewind 默认只回退对话，`Revert file changes` 预览受影响文件、`Put them back` 恢复整文件；`Progress updates`/`Proactive questions`/`Next question` 设置作用于新会话、已打开与恢复的会话；终端问题卡片不丢草稿、F2（`keys.answer` 可配）切换、true colour 默认；Web/桌面 Activity 待答标记与实时阶段、Try again 进度；Markdown 链接/图片/表格/搜索高亮改进；OpenAI Responses `gpt-6.3-astra` 固定 instructions 前置；工具调用执行前保存并在结果产出时记录 `save_mid_turn`；上下文满时不运行/重放不完整输出并区分 413 与上下文溢出、不因 `Retry-After` 重试上下文错误；headless 任务记录与检查点、关闭期间被编辑 transcript 的恢复；Stop 归还排队消息、首条消息带 shell 命令保留新输入、失败命令回到原会话；附件/草稿/会话排序与首条消息连接选择；ChatGPT/Copilot 登录去重与取消隔离；Git 面板 feature branch push 与 rename unstage；Chat Completions 工具调用索引区分、OpenRouter 费用与额度耗尽不重试；`/undo` 快照检查失败报告；TLS 1.2+（WebSocket 与 HTTPS 代理）、provider 主机名严格匹配、editor 命令与 HTML 预览地址限制；桌面打包依赖 `tar` 8.2.3 / `minimatch` 11.0.31（`desktop/package.json` overrides 与 lock 同步）；移除 `custom_context` 设置（`docs/18` L-134）。
- 配置 schema 差异（`docs/18` L-135）：上游 `docs/config.schema.json` 0.2.2 将 `bash_timeout_s` 定为 `minimum: 1, maximum: 86400`（0.2.1 为 `minimum: 0` 无上限），新增 `keys.answer` 并删除 `custom_context`；本仓库不 vendor 上游 `docs/` 与 schema 文件，运行时校验（`freehand-workbench/src/workbench/post/advanced.rs` 的 1–86400 秒）已一致，无 schema 文件可改。
- 门禁/文档与验证：`tests/fixtures/version.json` 变更后更新 `golden_hashes.json` 与 `parity/guard/manifest.json`（`guard --record`，217 文件）；README/docs/10 测试计数更新为树内实测（静态 `#[test]` 2,387 不含 gates / 2,405 含 gates；分 crate：agent 316、cli 332、control 45、core 189、extras 52、providers 345、routing 20、server 394、session 130、tui 278、workbench 286、gates 18）；parity 用上游 0.2.2 重录 124 条基线并生成 `parity/reports/parity-0.2.2-2026-12-30.json`（124/124，0 fail / 0 drift），`A-M9-06` 恢复 auto-pass；验收 **90 auto-pass（static 19 / runtime 71）/ 29 manual / 0 existence / 0 auto-fail**；全量 `cargo test --workspace --no-fail-fast` **2,426 passed / 0 failed / 0 ignored（150 个结果集）**、前端 25/25、桌面 49/49、fmt/clippy/三门禁通过；`docs/07` 352–355、`docs/16` §7.52、`docs/18` L-133/L-134/L-135。
- 发布：`dist/installer/FreeHand_0.2.2_x64-setup.exe` 157,951,867 B（SHA256 `f09b3837a0976220e27418cfac46e655d355d717217a965c49eab82520068978`，built_at 2026-12-30T20:38:22+08:00）；源码包 `dist/freehand-rs-src-0.2.2.zip` 16,377,119 B（SHA256 `e59b47edfb310ab0f94d4906ecf3cff86ce7f195b682033dfaf11882fc4825f3`）；`update-manifest.json`（192 B，SHA256 `14aecd54df88a152d42bde8f74844153094061fd030ed78edeb136a7a6eee8b3`）+ `update-manifest.json.sig`（128 B，SHA256 `38d62b727d0e38430905aa2111c4fd4ccaf9b85008f81c491c0ff70669562f36`）已 ed25519 签名并随 Release 上传校验；GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.2，标签 `v0.2.2` → `aab8bba`；安装包/运行时未做 Authenticode（SmartScreen 首次运行会提示，请核对 SHA256）。

## 历史归档：v0.2.1 之后的全量修复草稿（已并入 0.2.2，2026-12-30）

- 验收机械化：去掉 `existence` 档，73 条 → 44 条真实 auto-pass（1 static + 43 runtime）+ 29 条明确 manual；总计 **90 auto-pass（static 19 / runtime 71）+ 29 manual + 0 existence + 0 auto-fail**；新增 `--strict-all` 与门禁运行时真实执行 `cargo test`/`node --test`、7 组 122 个 golden 哈希校验。
- CI/性能：macOS CI 升级全量测试；新增 Windows 平台验收/安装器 DryRun job、Linux musl 发布冒烟；新增 `tools/perf/perf-suite.mjs` 离线基准套件（p50/p95、RSS、基线阈值退出码 3）与 `.github/workflows/perf.yml` 定时性能工作流。
- 发布/签名：`package-exe.ps1` 支持可选 Authenticode 签名（`-SignPfx`/`-SignCertThumbprint`/`-TimestampUrl`/`-RequireSigning`，签后才写 version.json）；`package-source.ps1 -Commit` 从已提交树打包，`release.ps1` 改为 commit/push 后生成源码包；`release.ps1` 增加 `-ApiBase` 可测覆盖与本地 mock 发布流测试（13/13）。
- 全量测试 2,349 passed / 0 failed / 0 ignored（145 个结果集）；静态 `#[test]` 2,310（不含 `freehand-gates` 的 18 个开发者工具测试，含 gates 2,328）；验收 90 auto-pass / 29 manual；parity guard 216 文件。

## 0.2.1（2026-12-30，上游同步，无签名发布）

- 上游 `microsoft/FreeHand` 0.2.0 → **0.2.1** 同步并完成提交前审查修复：`vendor/freehand-0.2.1` 入库，`UPSTREAM.lock` 重钉 **0.2.1 / 62 文件 / 29,195 行 / tree `39d18259fe87ff09709896dd7956582f207587b9f816290824504f334206720e`**；`docs/27` 符号表按 0.2.1 重生成。
- 版本：`VERSION`/`PRODUCT_VERSION`/`APP_VERSION` = 0.2.1，workspace `Cargo.toml`/`Cargo.lock` = 0.2.1，`desktop/package.json` `version`/`freehandProductVersion` = 0.2.1，`tests/fixtures/version.json` = 0.2.1（`APP_VERSION` 回归与上游一致的三段）。
- 0.2.1 主要内容：`request_user_input: false`；侧栏项目重命名/搜索与 `web_sidebar_limits`；运行时长/待答徽标；Markdown 预览与源切换；外部文件 Show in folder / Copy path；桌面右键菜单与任务栏计数；自动更新默认开启与退出后后台安装（`managed.py`/`pip_updates.py`/`tool_updates.py`）；Try again 改为 `/api/resume` 续跑；TUI F2 答题与撤回；`session_search.py` 本地 SQLite 投影与 `snapshot_gc.py` 快照回收；14 个 `web/locale-*.js` 语言包。8 个 crate 与 `web/`、`desktop/` 源码、前端补丁（29 个文件含 14 locale 品牌改名，`web/` 共 41 文件）已同步。
- 门禁/文档：`freehand-gates` 验收锚点随 0.2.1 重构更新（P0-DR-05 `agent/submit.rs`、A-M6-07 `StaticFiles::lookup`、A-M9-05 `submit_with_images`）、`docs/10` 测试计数、README 静态 `#[test]` 计数、`parity/guard/manifest.json` 重录；验收 46 auto-pass（实判）/ 73 existence / 0 manual / 0 auto-fail；差异登记 `docs/18` L-129/L-130/L-131、台账 `docs/07` 346–348、`docs/16` §7.51。
- 提交前审查修复：更新器子进程超时与强杀（600s/30s/15s）、pip site-packages 布局探测、Hub 单一 SearchIndex 与 SQLite 5s busy_timeout、`gc` safepath 归属与链接不跟随、extras 空值内部更新变量、搜索/TUI 测试稳定性。全量测试 2,335 passed / 0 failed / 0 ignored（145 结果集）。
- 发布：`FreeHand_0.2.1_x64-setup.exe` 157,769,438 B（SHA256 `86fa79c61f9baac61e83f6e9f954d6a86e6a0176b29c421c62f2bc8d1ba66c99`，built_at 2026-12-30T15:31:29+08:00）；源码包 `freehand-rs-src-0.2.1.zip` 13,639,660 B（SHA256 `82182dbef1a849898deead3a817d3f24fb327161370065d585b4e03dba99d334`）；无签名清单；GitHub Release https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.1，标签 `v0.2.1` → `5a06d1d`。
- parity 0.2.1 重录：`parity/reports/parity-0.2.1-2026-12-30.json` 124/124（0 fail / 0 drift，来源与 `UPSTREAM.lock` 0.2.1 一致），124 条 `parity/baselines` 与 `parity/guard/manifest.json` 重录，`A-M9-06` 恢复 auto-pass。

## 0.2.0.7（2026-12-29，无签名发布；2026-12-30 补录）

- 本版当时未写 CHANGELOG 条目（第四轮独立审查 R4-01 补录）：`release: v0.2.0.7 (unsigned)` 提交 `3d2eca3` 把 `APP_VERSION` 由 0.2.0.6 改为 0.2.0.7 并打标签 `v0.2.0.7`；安装包 `dist/installer/FreeHand_0.2.0.7_x64-setup.exe` 156,872,429 B，SHA256 `e8b811779566123d93ee3147fae9793fc1ae0de51c423d2de920f35aa8605991`（built_at 2026-12-29T11:42:51+08:00，取文件 mtime）；无源码 zip 记录。同日被 0.2.0.8 取代；其源码状态为 0.2.0.6（`be815bf`）之后、0.2.0.8 的安全加固/控制层抽取/等价强类型化（`2a11f94` 起）之前的过渡版本。

## 0.2.0.8（2026-12-29，无签名发布）

- 安全：审批门按命令位置判定（不再误伤参数里的字样），并对命令替换与深度嵌套 fail-closed；默认开启（deny）。Windows 凭据默认 DPAPI 加封（`FREEHAND_ENCRYPT_AUTH=0` 可关）；trace 目录 `0700`/文件 `0600`；`safepath` 写删改为目录句柄相对操作（Unix `openat`/`unlinkat`/`fstatat`，Windows `NtCreateFile` + `RootDirectory`）。
- 结构：抽出 `freehand-control` 控制层 crate（控制器、Hub、SSE、HTML 预览、`run_shell`/运行中 shell 表、终端挂点）；`freehand-cli` 的 ACP 与交互会话改用控制层，不再依赖 `freehand-server`（新增 `control` feature；`tui` 不再隐含 server）；`server`/`workbench`/`tui` 均为可选 feature。
- 等价强类型化（只读侧，不改变线上字节与磁盘格式）：配置键常量 `freehand_core::keys` + `Settings` 只读视图（全仓 231 处裸键替换）；`meta`/`item::key` 键常量；`item::ItemKind`；providers/ws 的 SSE 事件名比较统一为 `freehand_core::event_kind::EventKind`（含 20 个新增 provider 事件名）。
- 构建：`env.ps1` 的 `CARGO_TARGET_DIR` 默认优先与 Agent 同级的 `fh-target`（本机 `E:\fh-target`）。
- 测试：全量 `cargo test --workspace --no-fail-fast` 2,182 passed / 0 failed / 0 ignored（140 个结果集）；桌面 `npm test --prefix desktop` 37/37；前端 25/25；fmt / clippy / 三门禁通过。
- 版本：`APP_VERSION = 0.2.0.8`，`desktop/package.json` `freehandProductVersion = 0.2.0.8`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.8_x64-setup.exe` 156,911,714 B，SHA256 `b94481692ddbfda9692584c0f09750a1cfa0d3fee4611ab0e174d05833f2bac5`（built_at 2026-12-29T15:09:41+08:00）；源码包 `dist/freehand-rs-src-0.2.0.8.zip` 10,429,365 B，SHA256 `da64c7684d79ebfd2cb3b6389b2a8826708583135052beb5346b73b72b5e4856`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.8`，标签 `v0.2.0.8`。

## 0.2.0.6（2026-12-29，无签名发布）

- 前端：点击排队消息行的「插入」后，「插入」与「撤回」（take back）两个按钮都置灰（disabled；CSS `button:disabled`），成功后保持禁用——消息已交给当前回复，不能再撤回或修改；只有消息尚未真正离开队列（读图 / unqueue 失败）时才恢复两个按钮。
- 测试：全量 `cargo test --workspace --no-fail-fast` 2,174 passed / 0 failed / 0 ignored（138 个结果集）；桌面 `npm test --prefix desktop` 37/37；前端 25/25；fmt / clippy / 三门禁通过。
- 版本：`APP_VERSION = 0.2.0.6`，`desktop/package.json` `freehandProductVersion = 0.2.0.6`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.6_x64-setup.exe` 156,873,248 B，SHA256 `52dacd44df56e5fe429d3473a6d68fd7c0f3207af331a439aa0874686cf07c99`（built_at 2026-12-29T10:37:01+08:00）；源码包 `dist/freehand-rs-src-0.2.0.6.zip` 10,316,840 B，SHA256 `6a91527ff030583a7b6d4338f103c82b0637c7a973b8fb9cf18fbf1d174420b1`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.6`，标签 `v0.2.0.6`。

## 0.2.0.5（2026-12-29，无签名发布）

- 修复安装器把安装目录里的统一运行时 `freehand-rs.exe` 误删：安装段的 `Delete "$INSTDIRFreeHand-rs.exe"`（本意清理改名前的旧壳）在 Windows 上不区分大小写，与 `freehand-rs.exe` 是同一个文件，`File /r` 复制后立刻被删；删除该行并加注说明。0.2.0.3/0.2.0.4 安装目录因此缺运行时，桌面壳只能复用旧的开发版服务（旧页面：仍有 Queue/Insert 切换、排队消息行没有「插入」），CLI 快捷方式也失效；本版安装后恢复。
- 测试：全量 `cargo test --workspace --no-fail-fast` 2,174 passed / 0 failed / 0 ignored（138 个结果集）；桌面 `npm test --prefix desktop` 37/37；前端 25/25；fmt / clippy / 三门禁通过。
- 版本：`APP_VERSION = 0.2.0.5`，`desktop/package.json` `freehandProductVersion = 0.2.0.5`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.5_x64-setup.exe` 156,873,071 B，SHA256 `cc825a1c6eb929e1f388d02c07b2c1f6cc2b6efe0b6479b66bc51d27f8078832`（built_at 2026-12-29T10:15:37+08:00）；源码包 `dist/freehand-rs-src-0.2.0.5.zip` 10,313,215 B，SHA256 `eb95e2155eba337cad34ee8b1d4e6f4139e2d65f0f7174a125f4f0b48da9d4b3`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.5`，标签 `v0.2.0.5`。

## 0.2.0.4（2026-12-29，无签名发布）

- 前端：界面不再出现「排队/插入」字样——发送按钮提示改为 Send (Enter)，运行中提示条改为 `Enter sends after this session · Esc stops`，排队消息头改为 `Sends after this session`；只保留排队消息行「插入」按钮（位于「撤回」左侧：`unqueue` 后以 `mode=steer` 立即插入当前回复）。0.2.0.3 的前端改动（去掉输入框 Queue/Insert 切换、默认排队、排队消息行增加「插入」）已含在内。
- 测试：全量 `cargo test --workspace --no-fail-fast` 2,174 passed / 0 failed / 0 ignored（138 个结果集）；桌面 `npm test --prefix desktop` 37/37；前端 25/25；fmt / clippy / 三门禁通过。
- 版本：`APP_VERSION = 0.2.0.4`，`desktop/package.json` `freehandProductVersion = 0.2.0.4`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.4_x64-setup.exe` 156,873,073 B，SHA256 `3769927d274774a3680300e311ec45efaf24a790fdd5c272c634f23ec033cc5a`（built_at 2026-12-29T09:48:26+08:00）；源码包 `dist/freehand-rs-src-0.2.0.4.zip` 10,311,613 B，SHA256 `964fd660e6eb51c12bdc039036262ba7d7b379b8109ba28972df4a32e8a8c78a`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.4`，标签 `v0.2.0.4`。

## 0.2.0.3（2026-12-29，无签名发布）

- 移除已下线的常驻层模块（工单/授权/调度 + 回环面板）：删除对应 crate（100 项测试，约 17k 行）、`freehand-rs` 的常驻层子命令族、`freehand-extras` 的相关测试、桌面壳菜单/面板窗口（`desktop/src/superagent-core.ts`、`desktop/src/superagent-ui.ts`、`desktop/test/superagent.test.mjs`）与设计稿；Cargo workspace 成员 12 → 11；文档按 0.1.6.15 对照收敛（仅保留 0.1.6.15 已有的历史提及）。
- 测试：静态 `#[test]` 2,149（−104；不含 `freehand-gates` 的 11 个开发者工具测试，全树 2,160）；全量 `cargo test --workspace --no-fail-fast` 2,174 passed / 0 failed / 0 ignored（138 个结果集）；桌面 `npm test --prefix desktop` 37/37；前端 25/25；fmt / clippy / 三门禁通过。
- 前端：运行中发送默认排队（不再有 Queue/Insert 切换，移除 `#insert-mode`）；排队消息行在「撤回」前增加「插入」（取出队列后以 steer 立即插入当前回复）；i18n、`web/MANIFEST.json` 与 `patches/web-ui.patch` 同步。
- 版本：`APP_VERSION = 0.2.0.3`，`desktop/package.json` `freehandProductVersion = 0.2.0.3`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.3_x64-setup.exe` 156,873,081 B，SHA256 `4bb0c02ac9acccb151d3f6e257074ccbc5eb571320381a217d5eaa4487543fe6`（built_at 2026-12-29T09:32:53+08:00）；源码包 `dist/freehand-rs-src-0.2.0.3.zip` 10,311,095 B，SHA256 `440404077b40ad9cb4f7ab94f778eb680630415906972818772ce757bc69bb0d`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.3`，标签 `v0.2.0.3`。

## 0.2.0.2（2026-12-28，无签名发布）

- 修复：桌面“关于 → 检查更新”下载后确认安装、UAC 提示管理员权限，确认后没有安装——`spawnDefaultInstaller` 的 `Start-Process -Verb RunAs` 未传 `/S`，UAC 之后打开的是交互式 NSIS 向导（已有安装时 `.onInit` 还会先弹“先卸载旧版/直接覆盖安装”对话框）；改为 `-ArgumentList '/S'` 走静默覆盖升级，并在 `installer.nsi` 新增 `.onInstSuccess`：静默安装成功后经 explorer 以登录用户身份重启应用（`docs/18` L-128、`docs/26` §5）。
- 测试：桌面 `npm test --prefix desktop` 46/46（新增 1 条契约测试：`/S` 参数、`.onInstSuccess` 静默重启、`IfSilent silent_upgrade`）；全量 `cargo test --workspace --no-fail-fast` 2,277 passed / 0 failed / 0 ignored（150 个结果集）；三门禁、fmt、clippy、前端 25/25 通过。
- 版本：`APP_VERSION = 0.2.0.2`，`desktop/package.json` `freehandProductVersion = 0.2.0.2`；`VERSION`/`PRODUCT_VERSION`/Cargo 版本保持 0.2.0。
- 安装包 `dist/installer/FreeHand_0.2.0.2_x64-setup.exe` 157,898,104 B，SHA256 `b6b1e3e8a5f5a5887d690232620563a19aa756cb2429262e00a63a63227fdd2a`（built_at 2026-12-28T20:41:20+08:00）；源码包 `dist/freehand-rs-src-0.2.0.2.zip` 10,631,265 B，SHA256 `26c775059faf679fbe23b1c5aa636229df2e8d49609da58d2c28b1d51ef71d35`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.2`，标签 `v0.2.0.2`。
- 升级提示：修复在 0.2.0.2 的更新器/安装器里；0.2.0.1 及更早版本的更新器仍会打开交互式向导，需手动下载一次 `FreeHand_0.2.0.2_x64-setup.exe` 安装；从 0.2.0.2 起的自动更新走静默安装并自动重启。

## 0.2.0.1（2026-12-28，无签名发布）

- 修复：6 个 auth 测试显式关闭宿主的 `FREEHAND_ENCRYPT_AUTH`（打包桌面壳会在子进程环境里设置它），在装有桌面版的机器上 `cargo test` 不再固定失败 6 项；OAuth loopback 回调响应写完后半关闭写端并短暂排空，避免 Windows 高负载下 RST 丢掉客户端尚未读完的响应（`freehand-providers/src/oauth_close.rs`，差异 `docs/18` L-127）。
- 版本：端口发布号 `APP_VERSION = 0.2.0.1`（四段：上游 track 0.2.0 + 构建号；`docs/18` L-126）；`VERSION`/`PRODUCT_VERSION`/Cargo workspace 版本保持 0.2.0；`desktop/package.json` `version = 0.2.0`、`freehandProductVersion = 0.2.0.1`。
- 文档清理：`#[test]` 计数口径写明（2,253 不含 `freehand-gates` 的 11 个开发者工具测试，含 gates 全树 2,264）、`docs/17`/`docs/11` 的 parity 当前状态改 0.2.0 报告、`SECURITY.md` 维护线 0.2.x、`docs/10` M2/M4/M8 状态与测试数（providers 324、session 93、cli 312）。
- 安装包 `dist/installer/FreeHand_0.2.0.1_x64-setup.exe` 157,898,012 B，SHA256 `73ec395df7c4c6895206f5f545049a853f0a2fc043431ecb861252f32e2c7d95`（built_at 2026-12-28T20:12:47+08:00）；源码包 `dist/freehand-rs-src-0.2.0.1.zip` 10,627,054 B，SHA256 `41c3b1c10c6a50d79555a695400e06f3799ac773551f71cac8e5eb9aae25d916`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0.1`，标签 `v0.2.0.1`。
- 测试：静态 `#[test]` 2,253（不含 `freehand-gates` 的 11 个）；全量 `cargo test --workspace --no-fail-fast` 2,277 passed / 0 failed / 0 ignored（150 个结果集，宿主 `FREEHAND_ENCRYPT_AUTH=1` 下实跑）；三门禁、fmt、clippy、前端 25/25、桌面 45/45 通过。
- 含 2026-12-28 上游 0.2.0 差分重录与等价修补（台账 `docs/07` 336）：修复 `E:/Agent/FreeHand/.venv` 依赖并从 git 历史恢复 parity 台架，用上游 0.2.0 重录 124 条基线、生成 `parity/reports/parity-0.2.0-2026-12-28.json`（124/124，0 fail / 0 drift，来源与 `UPSTREAM.lock` 一致），`A-M9-06` 恢复 auto-pass（验收 46 实判 / 73 existence / 0 manual / 0 auto-fail）；语料守卫清单重录。
- 等价修补：CLI `--effort` 增加 `persistent`、`TICKET_TTL_S` 600 → 1800、导出 HTML 样式表补回 `@media` 后的空行；同步测试、导出夹具与验收门禁期望。
## 0.2.0（2026-12-28，无签名发布）

- 产品版本随上游升为 **0.2.0**：`PRODUCT_VERSION`/`APP_VERSION` = 0.2.0，workspace/desktop semver 0.2.0；上游 0.1.6 → 0.2.0 同步（57 文件 / 27,297 行，`docs/18` L-124、台账 333）随之发布。
- 安装包 `dist/installer/FreeHand_0.2.0_x64-setup.exe` 157,898,151 B，SHA256 `081a9e8e573c2cce41569b8505b38ffe41066b2960d265a0ec8102af42384c6b`；源码包 `freehand-rs-src-0.2.0.zip` 10,573,532 B，SHA256 `c6b5adeee8a37e81f56858b1facd4033d6d068458d3f376a6704dada23df7af8`；GitHub Release `https://github.com/YoungWa1/FreeHand-rs/releases/tag/v0.2.0`，标签 `v0.2.0` → `262f5dd`。
- 测试：静态 `#[test]` 2,253（不含 `freehand-gates` 的 11 个开发者工具测试，含 gates 全树 2,264）；全量 `cargo test --workspace --no-fail-fast` 2,277 passed / 0 failed / 0 ignored（150 个结果集）；三门禁、fmt、clippy、前端 25/25 通过。

## 未发布（2026-12-27，上游 0.1.6 → 0.2.0 同步）

- 上游 `microsoft/FreeHand` 0.1.6 → **0.2.0**（2026-12-26）：`vendor/freehand-0.2.0` 入库、`UPSTREAM.lock` 重钉（57 文件 / 27,297 行 / tree `324c0af9…`），差异报告 `docs/audit/upstream-update-0.2.0.md`，差异登记 `docs/18` L-124，台账 `docs/07` 333，`docs/16` §7.42。
  - 新增/移植：`questions.py`（`request_user_input` 1–3 个问题工具 + `Reply to <id>:` 回执）→ `freehand-agent/src/questions.rs` + server `questions`/`answer`/`question_count`/`returned` + TUI F2/F3 答题盒；`mcp_oauth.py` → `freehand-cli/src/mcp_oauth.rs` + `mcp login/logout`；`updates.py` → `freehand-cli/src/updates.rs`；`gitpaths.py` → `freehand-workbench/src/gitpaths.rs`；`runtime/osutil.py`/`shellenv.py` 的 Windows 行为 → `freehand-core`；persistent reasoning（`gpt-6.3-astra`）→ providers + agent；Responses 流重复 output_index 去重（#533/#570）；`/model` 跨连接列表与价格行；`/api/sidebar`、`/api/additional-directories`、`/api/warm-snapshot`、`/api/sessions/{sid}/answer`；export 的 rewind 裁切/图片绑定/折叠页；`freehand -p --json` 的 `error_code` 与 `-p --fork`；`on_session_end` hook；`instruction_fallbacks`。
  - 前端：9 个上游 `web/` 文件对齐 0.2.0，`web-src/*.ts` 同步并重放本地补丁，`patches/web-ui.{json,patch}` 与 `MANIFEST.json` 重算。
  - 门禁/文档：`docs/27` 符号表按 0.2.0 重生成；`docs/11` A-M3-07 改指 0.2.0 测试；`file-length-allowlist.json` 基线按同步后实数重钉（`mcp_oauth.rs` 拆出 `discover.rs`，不登记）；`parity/guard/manifest.json` 重录。
  - 测试：静态 `#[test]` 2,076 → **2,253**（+177；不含 `freehand-gates` 的 11 个开发者工具测试，含 gates 全树 2,264）；全量 `cargo test --workspace --no-fail-fast` **2,277 passed / 0 failed / 0 ignored**（150 个测试结果集）。

## 未发布（2026-12-27，验收门禁实判升级）

- 验收门禁 `acceptance_gate_passes` 把 **21 条** `existence`（只核对测试/夹具存在）升级为**真实进程实判**（台账 `docs/07` 329，清单见 `docs/11` §8.1）：新增 `crates/freehand-gates/src/acceptance/` 下的 `checks_exec.rs`（沙箱 + 回环假模型 + 分派）与 `exec_cli.rs`/`exec_headless.rs`/`exec_session.rs`/`exec_web.rs`，门禁自己起 `freehand` 二进制（离线、无 GUI、不联网、不跑 cargo、不写仓库，只用系统临时目录做沙箱，耗时约 7 s → 10 s）：
  - `exec_cli`（`A-M4-06/07/09/10`、`A-M5-05`）：逐字节比较 stdout/stderr/退出码与 `--help`，四类退出码 0/1/2/130 实跑（130 走 debug 构建的中断计时器，并断言 `log/result.md`、`meta.crashes=0`、无 `last_error.txt`、journal 的 `interrupt`/`finish`）。
  - `exec_headless`（`A-M3-01..06`、`A-M4-01..05`、`A-M4-08`）：模型换成本机回环假服务器跑 `-p`，再读回 `transcript.json` / `log/journal.jsonl` / `log/result.md` / `.state/meta.json` / `task.md` / `config.json` 做字节、结构、计数与跨文件对账断言（`transcript_sha` 由门禁自己算 sha256 比对）。
  - `exec_web`（`A-M6-02`、`A-M6-04`、`A-M7-03`、`P0-SH-05`）：起真实 `web --background`，实测 `web.json` 的同 build 复用 / 异 build 替换，并连真实 SSE 端点读 `hello` 首帧与 `Last-Event-ID` 续传判定。
  - 汇总：**119 = 46 实判 auto-pass + 73 existence + 0 auto-fail**（原 25 + 94）；仍留在 `existence` 的 73 条逐类写明为什么（需要 GUI/安装器/上游 Python/TTY/实时时序/Windows 实机），不硬凑。
  - 文档同步：`docs/11`（逐条判定列 + §8.1）、`docs/25`、`docs/README`、`README.md`；未新增 `#[test]`，静态 `#[test]` 计数不变。

## 0.1.6.16（2026-12-27，无签名发布）

- 第二轮审查全量修复（R1–R9 / S-1–S-7）、第二轮复评加固（IT-13 行数门禁、验收门禁实判 46/73、桌面冒烟按环境跳过、旧 pid 行不杀、`restrict_once` 成功缓存）打包发布；安装包 157,580,537 B，SHA256 `5437a96be147a36265efdc64ed8875a3fda638aeda049b9ce570d9091728920f`；源码包 `freehand-rs-src-0.1.6.16.zip` 8,506,126 B，SHA256 `349181d2547e8bb723af8a7e1c3eaa8a439258c3af7958459fb284ef80bd47cf`。测试：静态 `#[test]` 2,076；全量 2,104 passed / 0 failed / 0 ignored。

## 0.1.6.15（2026-12-24，无签名发布）

- 修复 Windows 系统代理下无签名更新不启动下载：`desktop/src/updates.ts` 的 `curl` 下载优先用 `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` 环境变量，未设置时读取 WinINET `ProxyEnable`/`ProxyServer`（`reg query`）并注入子进程；连接类失败 3 次后快速报错。桌面测试 36/36，实测经系统代理下载 Release 资产 SHA256 一致。

## 0.1.6.14（2026-12-24，无签名发布）

- 迭代 `docs/30-iteration-2026-12-24.md` 第一批/第二批（台账 `docs/07` 289、290）：
  - 审批门：归一化 `$'…'`/`$IFS`、递归解释器链（`cmd /c`、`powershell -enc/-Command`、`bash -c`、`eval`、`xargs`）与组合开关，移除 `FREEHAND_REAL_BASH` 导出，workbench/TUI 入口统一，桌面首次启动默认 `deny`。
  - 更新通道：打包态忽略本地 feed 覆盖；无签名清单不自动下载/安装，仅手动确认并标注“未签名更新”；feed 版本必须匹配 release tag。
  - 发布与工程：`desktop/build` 入库；`release.ps1` 增加 `-DryRun`、`--fail-with-body`、同名资产替换、staged 安全检查与版本一致性校验；私钥卫生检查。
  - 门禁：验收 `existence` 档不再计入 auto-pass（119 = 25 实判 + 94 existence + 0 auto-fail）；空树负例；CI SKIP 计数、macOS 检查与 Linux 发布门禁。
  - 等价性/文档：SSE 混合换行分帧；`docs/18` 修正并补 L-104～L-107；`docs/07` 台账修复；治理文件与文档同步。

- 2026-12-24 第十批源码审查修复 19 条（B-1/H-1/H-2/M-1~M-6/L-1~L-10；台账 298）及补完：L-6 `auth.js` token 仅存 `sessionStorage` 并登记为第 15 个补丁文件、L-9 `package-source.ps1` 改 `git ls-files` 清单复制（299）。
- IT-10 凭据/环境：`bash` 默认剔除密钥环境变量、输出脱敏、桌面默认 DPAPI、CLI/Web 默认关闭（决策七，台账 305）、`restrict_owner` ACL 统一（303/L-112）。
- IT-13 结构拆分：workbench（mod/flow/gitops/post/export）、acceptance、routes_settings、live、tui（app tests/commands）、control/session、diagnostics（台账 302～316）；`docs/README` 历史批次移入 `CHANGELOG.md`（300）、`docs/30` 全篇收尾同步（317）；IT-11 transcript append-only 评估为暂不实施（301）。
- 新增 `docs/SuperAgent 接入 FreeHand-rs 设计方案.md`（只读设计稿，未实现；台账 318）。
- 无签名清单发布：不提供 `update-manifest.json`/`.sig`；桌面更新回退 Release 资产 SHA-256。
- 修复 `freehand-tui` 剪贴板临时目录在并行测试中重名导致的偶发失败（`TempDir::create` 加进程内原子序号）。
- 验证：全量 1,987 passed / 0 failed / 0 ignored（132 结果集）、静态 `#[test]` 1,959、gates 4/4、前端 25/25、桌面 36/36。

## 0.1.6.13（2026-12-23）

- Electron + TypeScript 壳无签名清单自动更新回退 Release 资产 SHA-256；全部中文文档；安装提示写明未做 Authenticode 签名与 SmartScreen 提示、安装前核对 SHA256。
- 安装包 `FreeHand_0.1.6.13_x64-setup.exe`（168,780,338 B，SHA256 `04a176a7f0b7fd03112b2fd3f6c010758e7d71270320e7cfb2df665d8f67d47e`）。

## 0.1.6.12（2026-12-23）

- Electron + TypeScript 桌面壳替代 Tauri v2（删除 Tauri 壳与 `freehand-desktop-core`）；无签名发布。
- 运行时/页面打入解包产物，`freehand-rs.exe` 为 sidecar；修复 Electron 壳自动更新仍要求签名清单的问题。

## 0.1.6.11（2026-12-23）

- 自动安装更新不再要求签名清单：有 `update-manifest.json(.sig)` 仍验签并用清单 SHA-256；无清单回退 Release 资产 `sha256`（须为 64 位 hex）；两者皆无仍拒绝自动下载。

## 0.1.6.10（2026-12-23）

- 前端 TypeScript 重构：源码迁入 `crates/freehand-server/web-src/*.ts`，`tools/web-types` 类型检查与类型擦除构建生成 `web/*.js`；补丁/MANIFEST/CI 同步。

## 0.1.6.9（2026-12-23）

- 输入栏插入/排队切换、自动标题补全、i18n 全量补齐；静态/验收/语料门禁迁入 `cargo test`（`freehand-gates`），移除 `xtask` crate。

## 0.1.6.5（2026-12-22）

- 验收矩阵全自动化（43 条 manual → 119 条自动检查器）；去掉运行中发消息确认弹窗；web 补丁/MANIFEST 同步。

## 0.1.6.3（2026-12-22）

- 0.1.6 parity 重录 124/124、`A-M9-06` auto-pass、模型图标内嵌、`serde` 安全升级、桌面许可与构建脚本。

## 0.1.6（2026-12-21）

- 上游基准升级到 0.1.6（`UPSTREAM.lock` 51 文件 / 23,718 行）；前端对齐与本地补丁重放；`docs/18` L-93 等差异登记。

## 历史批次摘要（自 docs/README 移入）

以下为 2026-12-09 至 2026-12-18 的批次摘要原文（旧版本号、历史基准与当时证据仅作记录；当前状态见 docs/README.md 与 docs/07-reconciliation.md）。

**2026-12-17 0.1.5.38–0.1.5.43 批次摘要**（台账 `docs/07` 249–256）：0.1.5.38–40 思考语言设置（0.1.5.41 撤回）；0.1.5.39–40 Web UI 思考/正文原生插入 live 回合原位、只读选中复制、每次模型调用前关闭动作组（思考→动作组交替）；0.1.5.41–42 上下文提示词 `context_prompt`（设置→上下文选项卡，≤8192 B，每回合注入、不写 transcript）；0.1.5.42/43 12-17 复评全量修复（`values` 断言、clippy `single_element_loop`、`cargo fmt`、`apply_live_context_prompt` 清空移除 + 3 单测、`package-exe.ps1` 硬前置门禁、bash 提权诊断、B7 prompt-cache 接线 + 端到端测试）；0.1.5.43 去掉每回合体高度上限（整页单一滚动）。验证：fmt / clippy / `xtask check` / `acceptance --strict`（69/0/47/3）通过，全量 124 目标 1,880 通过。
**2026-12-18 审查测评 → R1 全量修（Z1–Z9 + 消息滞留修复）**：先测 0.1.5.43 基线——`fmt`、`clippy -D warnings`、`cargo test -p freehand-gates --test gates repository_static_checks_pass`、`cargo test -p freehand-gates --test gates acceptance_gate_passes`（当时 69/0/47/3）通过，全量 124 目标 1,877 通过 / 3 偶发（`catalog` 端口复用 2 例 + `upstream_server` interrupt/gate 时序 1 例，已定位并修复）。发现 Z1–Z9 后按 R1 全量修：① **消息滞留根因修复**（“发消息无影无踪，再发一条才出来”）：`control/turn.rs` 把收尾（等快照 + 报告变更）移到最后一次取队列之前、收尾后再取一次 inbox/deferred 并继续下一轮，`finish_turn` 的 `take_pending` 收进锁内；新增回归测试 `turn_engine::a_message_sent_while_the_turn_is_settling_starts_the_next_turn`（修复前失败、修复后通过）。② Z1 模块文档、Z2 calltrace 时点、Z3 context_prompt 文案、Z4 README 批次摘要、Z5 CI gates 切 xtask、Z6 打包门禁 CARGO_HOME、Z7 A-M0-02 auto-pass（→ 70/0/46/3）、Z8 catalog 端口竞态、Z9 interrupt 测试竞态全部修完。验证：`fmt`/`clippy -D warnings`/`xtask check`/`acceptance --strict`（70/0/46/3 PASS）通过；全量结果见 `docs/audit/Z` §9.1。详见 `docs/audit/Z-review-and-next-iteration-2026-12-18.md` 与台账 `docs/07` 第 258 条。随后按 R2–R7 全量修：R2 更新链 ed25519 签名（`update-manifest.json` + `.sig`，桌面壳验签后安装）、R3 DPAPI 凭据保护（`freehand_core::secrets`）、R4 前端 i18n Node 测试（`tools/web-tests/i18n.test.mjs`）+ CI `js` job、R5 长会话基准（`benchmarks/long-session-2026-12-18.json`）、R6 calltrace 保留期/上限（14 天 / 512 MiB）+ `freehand-rs --clear-trace`、`withGlobalTauri: false`（shim 改用 `__TAURI_INTERNALS__`，更新对话框文案双语）、R7 `--clear-trace` 测试与 P0-BE-01..07 自动化（`freehand-gates acceptance` 的 `web_boot` 与 `bash_boot` 运行时检查，76 auto-pass / 40 manual）；详见 `docs/audit/Z` §9.2 与台账第 259–262 条。
**2026-12-18 复评 R2 收尾修**（台账 `docs/07` 265，`docs/18` L-85）：修复复评报告（`E:\Agent\FreeHand-rs-复评-2026-12-18-r2.md`，8.6/10）的 6 条低优先级发现——`web --stop` 最多三次探测、仅连接被拒/非本服务才删 `web.json`；桌面更新遇 HTTP 416 续传拒绝时删除残片从头重下（实测 curl 对 416 返回 exit 0 伪成功，改以 `--write-out %{http_code}` 判别）；修复 8 个 Markdown 文件被转义吞掉的字符并新增双侧「Markdown 无控制字符」门禁；`docs/26` 修正 Web ChatGPT 登录陈述并补齐出站/Git 覆盖说明；`ask` 提示转义命令控制字符；清理根目录 `.tmp-wt*.log`。另修 `gate_hook` 启动器测试共用临时目录的偶发失败。验证：fmt / clippy -D warnings / 全量 123 目标 1,907 passed / `xtask check` / `acceptance --strict`（76/0/40/3）/ JS 7/7。
**2026-12-16 Web UI 运行态分段 + 中文贯彻（对上游 0.1.5 的登记偏离）**：用户截图反馈 FreeHand 自带 Web UI“完成后分段、运行中不分段，且设置简体中文未贯彻运行态”。根因均在上游 `web/app.js`/`i18n.js`（与 `vendor/freehand-0.1.5` 逐字节相同）：运行中 `foldRun(live)` 只收工具组、过程文字留块外上方；`liveLabel()` 用模型 description；`running · …` 硬编码且 `.step` 被 i18n 排除。按需求方“按建议修”：运行中改走与完成后相同顺序（过程文字+步骤按序进体、结尾流式答案留外上方、live 体贴底滚动）；块头固定本地化 `Working`/`Stopping…`（工作中/正在停止…）；`i18n.js` 补时长/运行/步骤状态 pattern 并只放开 `.step .status`（模型标题仍原文）。补丁与复核：`patches/web-ui.patch` + `patches/web-ui.json`；`A-M6-09` 改为“上游原文+补丁==本目录”，`selfcheck` 报未登记漂移；`MANIFEST.json` 重算；`docs/18` L-68、`docs/16` §7.33、`docs/11`/`docs/17` 同步；台账第 241 条。真实 Edge CDP 冒烟（运行中/完成后 DOM、中英文往返、历史回放）通过；`selfcheck --strict` 通过、A-M6-06/A-M6-09 auto-pass。
**2026-12-16 全量修复批**：按源码审查清单修复——删掉 `acp.rs` 里两处内嵌 NUL 字节并加门禁；桌面壳加严格 CSP、每个 IPC 命令做调用方 origin 守卫（`trusted_caller` + `guarded_command!`）、`install_update` 本地路径限制为 home/temp 下的安装器文件、`report` 固定写 home；`send_client` 的 WS 状态锁换 `tokio::sync::Mutex`（去掉 4 处 `await_holding_lock`）；`retry::delay_base` 委托 `freehand_core::text::retry_delay_base`；parity fixture 缺失改为失败、依赖缺失的 SKIP 在 `FREEHAND_REQUIRE_DEPS=1` 下改为失败；CI 固定 1.100.1、加 desktop 测试与 `cargo-deny`；README 测试数改由 `selfcheck` 校验；清理 `%SystemDrive%`/verify-out/日志等残留；**Rust 注释中的 3,345 处上游 `file.py:行号` 全部收敛为符号名**（映射表见 `docs/27`，工具 `tools/upstream_symbols.py`）。桌面 IPC 命令对外名恢复为页面调用的原名（`check_updates` 等），内部实现改为 `*_impl`，并加回归测试锁住 shim 的 invoke 名与注册表一致。
**2026-12-15 第十七批：修复 WebView2 “无法创建数据目录”**：`auth::restrict(home, true)` 的目录 ACL 漏了 `(OI)(CI)`，安装器完成页提权拉起的壳创建 `.webview-data`/`shell.log` 时拿到只有 Administrators/SYSTEM 的默认 DACL，WebView2 无法创建 `EBWebView`。已改为目录授予 `用户/SYSTEM/Administrators:(OI)(CI)F`（`docs/18` L-65，新增 1 测，总测试 **1,797**），安装器不再自动拉起应用；本机现场重建 `.freehand-home` 并实测桌面端创建 `EBWebView` 成功（坏目录留在 `.freehand-home.broken-acl-20261215` / `.freehand-home.r15-bad-webview-acl`）。重出 **`FreeHand_0.1.5.17_x64-setup.exe`**（12,071,960 B，SHA256 `e9c2be8b…4e8fd57`）；0.1.5.16 已被取代。见台账 237。
**2026-12-15 第十六批：修复装后启动失败（os error 5）**：0.1.5.15 装后启动报 `could not open …\web.log: 拒绝访问 (os error 5)`——`%LOCALAPPDATA%\FreeHand\.freehand-home` 整个目录被此前的沙箱/异账户身份写坏 ACL，当前管理员连读都读不了。已把坏目录改名隔离为 `.freehand-home.broken-acl-20261215`（数据保留）；`cli/src/web.rs` 新增日志回退（`web.log`→`web-fallback.log`→`Stdio::null`，`docs/18` L-64，新增 1 测，测试总数 1,796）；安装器补清旧每用户安装残留；重出 **`FreeHand_0.1.5.16_x64-setup.exe`**（12,071,576 B，SHA256 `7c5c888b…06a291b`）。已装的 0.1.5.15 在隔离坏 home 后即可正常启动；重装 0.1.5.16 需人工点 UAC。见台账 236。
**2026-12-15 第十五批：安装包改为管理员运行**：按需求方“安装包要有管理员运行”，`installer.nsi` 改为全机器安装（`RequestExecutionLevel admin`、`%ProgramFiles%\FreeHand`、HKLM 卸载项、所有用户快捷方式），`tauri.conf.json` 的 `installMode` 同步 `perMachine`；旧的每用户安装会在升级时先静默卸载。首个管理员包 `FreeHand_0.1.5.15_x64-setup.exe`（12,071,194 B，SHA256 `9092bb30…0029d13`）已被 0.1.5.16 取代。见台账 235。
**2026-12-15 两天总整理**：新增 [24-refactoring-rationale.md](docs/24-refactoring-rationale.md)——把 12-14（契约反抽、错误模型、去重复、五路并行到结构收敛）与 12-15（拍板 #8/#22/#29/#33 → portable-pty/crossterm+arboard/Job Object/killpg/输入层解耦/文档归档 → “修所有”：BOM 对齐 45/45、Medium IL 下全量 0 失败、`/api/models` 去 O(n²)、带图 steer 历史修正）两天按**主题**串起来，给出改动五分类、协作规则、踩坑教训与可复现门禁配方；本 README 的文档地图、状态表、`docs/07` 台账 234、`docs/10` §14、`docs/16` §7.30、`docs/23`/`docs/18` 指针与复评报告 §24 同步更新。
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
**2026-12-13 独立源码审查与修复**：新增 [audit/P-independent-review-2026-12-13.md](docs/audit/P-independent-review-2026-12-13.md)（约 520 行，含实证缺陷、门禁现状、评分、修复记录与两份对照审查）。当日已按报告修复：截断 GIF 头导致 `tokens::image_size` panic、`copilot_signin` 测试与 consent 行为漂移、TUI 命令分类正则因 look-around 无法编译（重定向被静默误判）、`last_good` 改为原子复制、桌面端启动失败改为对话框而非 panic、项目列表按路径身份去重（Windows 分隔符）、`cargo fmt`/`clippy -D warnings` 全绿、补 `rustfmt.toml`/`clippy.toml`/CI/release profile。门禁现状：`selfcheck --strict` no problems；`acceptance --strict` auto-pass 70 / auto-fail 0 / manual 46 / unknown 3（PASS）；全量测试 112 个二进制、1,734 项、0 failed、7 ignored（2026-12-13 实跑；不含桌面壳）。**上游 0.1.5 已在本机**（`E:\Agent\FreeHand-main\FreeHand-0.1.5`，`selfcheck` 校验 46 文件/tree 通过），但它是不带 Windows 补丁的干净版，在 `win32` 直接拒绝运行；`parity` 依赖的带补丁基线不在本机，因此仍只能引用历史报告——这是唯一未闭合的证据缺口，复跑路径见 `audit/Q` §6。
需求方已调整优先级：**先在现有 Python 项目上把前端做好、用 Tauri 做出桌面端（Phase 0），再启动 Rust 重构（Phase 1）**。详见 [08-phase0-frontend-desktop.md](docs/archive/08-phase0-frontend-desktop.md)。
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
**基准版本（2026-12-07 起，历史）**：`UPSTREAM.lock` 已从 0.1.1 升到 **0.1.3**（45 文件 / 20,558 行 / tree `2bb5b71bdec8dec6`）。下游文档中的 `file.py:line` 引用大多仍指向旧基准，2026-12-08 实跑 `selfcheck --strict` 报 1,644 处中 **229 处**符号漂移（仅为 note，不使脚本失败；该数字随文档编辑变动，以最近一次实跑为准）；本次升级的差异清单与补丁重应用见 [13-upstream-patches.md](docs/13-upstream-patches.md) §5，当前状态与未完成项见 [16-upstream-tracking.md](docs/16-upstream-tracking.md) §7 和 [10-master-plan.md](docs/10-master-plan.md) §14。
**2026-12-09 逐文件逐行审查**：五域报告见 `docs/audit/`，去重 **1 P0 / 5 P1 / 10 P2**（台账 193）。首要 P0 是网页/桌面新建会话漏写 `prompt.md`（system prompt 退化为一句兜底）；P1 是 worktree 新建 501、hooks 未实现、steer/WebSocket 未接线、TUI `@file` 补全缺失、`/theme` 空转。审查同时确认 compaction/progress/OAuth/fork 已接线、`FREEHAND_LOCK` 属已裁决不实现。**同日修复**：P0 网页会话漏写 `prompt.md`、worktree 新建 501、hooks 未实现、`!command` 共享失效；随后又补了 TUI `@file` 补全与消息内图片路径附件（上游 `inputs.py`），并把 `style.py` 的调色板/背景判定移植为 `freehand-tui/src/theme.rs`。~~仍剩：WebSocket/steer 生产接线、TUI 颜色层~~（均已关闭：见台账 201/204 与 `docs/20`）。
**Rust 侧同步进度（2026-12-09）**：已按 0.1.3 对齐并提交的模块：core 的 `modelmetadata` 与 Copilot 传输层、providers P0 与 `Provider::Copilot`、agent P0 与 Copilot 发送/取消/凭据、session 存储/派生层、workbench 的 `limits`/`model-metadata`（action 表 19 GET / 18 POST）、server 路由/state/settings/HTML 预览、TUI effort、当时的 14 命令参数与语义、Copilot 的 CLI/Server 用户面；**2026-12-09 又收口了 Vertex/Bedrock/Azure/Foundry 的登录与 provider/auth 逻辑、页面连接面板的 0.1.3 结构（`places`/`address`/`deployment`/`signin`、`copilot` 预设、`models` 操作与保存校验），并修复了“运行命令弹命令框”缺陷（`creation_flags` 覆盖 `CREATE_NO_WINDOW`，见 [18-implementation-differences.md](docs/18-implementation-differences.md) L-1）**。release 可构建（`freehand.exe --version = freehand 0.1.3`），0.1.3 安装包已产出（`dist/installer/FreeHand_0.1.3_x64-setup.exe`，per-user 免 UAC；静默卸载残留 `uninstall.exe` 属沙箱限制，待完全权限复测）；parity 台架 124/124 全绿（2026-12-08，0 fail / 0 drift）。**尚未完成**：安装/卸载与桌面窗口/指针类手工验收（`docs/11` 的 46 条 manual + 3 条 unknown；需在安装版上执行）、代码签名（需私钥）。**2026-12-09 实跑（Windows 完全权限）**：全量 `cargo test --workspace --exclude freehand-desktop` = **104 target / 1567 passed / 0 failed / 5 ignored**；**parity 124/124（0 fail / 0 drift）**，报告 `parity/reports/parity-0.1.3-2026-12-09.json`；`acceptance.py --strict` = **70 auto-pass / 0 auto-fail / 46 manual / 3 unknown（strict PASS）**；**0.1.3 安装包已用当前代码重出**（`dist/installer/FreeHand_0.1.3_x64-setup.exe`，10.69 MB，SHA256 `6d11ea0a82844cb67cc57cefd5fcfeb7da6baf8698c25689c3cf910e4c6002d5`）。**验收口径变更（2026-12-09，需求方决定）**：`A-M9-06` 从「WSL2 上零差异」改为「**Windows 上** L1–L4 零差异」，证据是 Windows 上跑出的 parity 全量报告，由 `tools/acceptance/m9.py` 机械读取；WSL2/Linux 不再出现在任何验收判据里（只用于理解上游原始行为与生成夹具）。**`auto-pass` 不等于手工项通过；parity 全绿只覆盖登记输入，不等于 0.1.3 全量等价。** 语言实现差异见 [18-implementation-differences.md](docs/18-implementation-differences.md)。
**历史基准（2026-12-11 收尾，已被 0.1.6 取代）**：`UPSTREAM.lock` 指向 **0.1.5 / 46 文件 / 22,141 行 / tree `cee8090e57fdf417`**。本轮补齐 compaction 关闭时的 window-edge fallback、422 的 `input[0]` 识别、SSE keep-alive 停滞检测、跨进程会话锁、TUI 控制序列清洗和快照临时失败重试；Windows 原生与 OpenCode 仍作为 Rust 侧扩展保留。定向测试通过，详细状态与仍属平台/架构差异的项见 [13-upstream-patches.md](docs/13-upstream-patches.md) §7、[16-upstream-tracking.md](docs/16-upstream-tracking.md) §7.14。
**0.1.5 安装包（2026-12-11，已被 0.1.5.2 取代；含安装慢的旧扫描，勿用）**：`dist/installer/FreeHand_0.1.5_x64-setup.exe`，12,051,117 B，SHA256 `91ba9cf639201d04f6ff7c6d64bf0e23d701365711046ae4abfd1400df9964a4`；包内后端 `freehand 0.1.5`。当时记录的 workspace 测试为 1626 passed / 0 failed，parity 124/124、0 drift（`parity/reports/parity-0.1.5-2026-12-11.json`）。该安装包由当前工作树重出，包内后端 `freehand 0.1.5`。
**0.1.4.1 安装包（历史）**：`dist/installer/FreeHand_0.1.4.1_x64-setup.exe`，11,911,786 B，SHA256 `6f1515881c32dc1e18543199ba5f8890f918d46af08dbc1b445ec36b035f8600`；包内后端 `freehand 0.1.4.1`。Cargo/Tauri semver 保持 0.1.4 以不破坏上游夹具；产品版本由 `freehand_core::PRODUCT_VERSION` 与 `package-exe.ps1 -ProductVersion` 提供。**2026-12-11 最终实跑**：`cargo test --workspace` 1626 passed / 0 failed / 5 ignored；parity **124/124，0 fail / 0 drift**（`parity/reports/parity-0.1.4-2026-12-11.json`）；`selfcheck --strict` no problems；`acceptance --strict` 70 auto-pass / 0 auto-fail / 46 manual / 3 unknown。
