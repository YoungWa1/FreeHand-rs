# 上游更新调研：0.1.5 → 0.1.6（2026-12-21）

> 新上游：`E:\Agent\FreeHand\FreeHand-0.1.6`（`__version__ = "0.1.6"`，CHANGELOG 2026-12-19）
> 旧基准：`E:\Agent\FreeHand-rs\vendor\freehand-0.1.5`（0.1.5 / 46 文件 / 22,141 行）
> 新基准：`E:\Agent\FreeHand-rs\vendor\freehand-0.1.6`（0.1.6 / 51 文件 / 23,718 行，`UPSTREAM.lock` 已重钉）
> 本文档为 `docs/audit/upstream-update-playbook.md` 要求的差异定位报告；逐文件账本见 `0.1.6-file-by-file-refactor.md`。

## 1. 总览

| 类别 | 数量 | 说明 |
|---|---|---|
| `.py` 文件 | 46 → 51（+5 / −0） | 新增 `attachments.py`、`safepath.py`、`runtime/imagefiles.py`、`runtime/pylaunch.py`、`runtime/tcp.py` |
| `.py` 行数 | 22,141 → 23,718（+1,577） | `__init__.py` 版本号 + 1 |
| 修改的 Python 模块 | 25 | `acp_mcp.py`、`cli.py`、`control.py`、`copilot_bridge.py`、`daemon.py`、`export.py`、`gitflow.py`、`hooks.py`、`inputs.py`、`integrations/harbor.py`、`mcp.py`、`runtime/agent.py`、`runtime/auth.py`、`runtime/copilot.py`、`runtime/providers.py`、`runtime/wsclient.py`、`server.py`、`session.py`、`snapshots.py`、`terminals.py`、`tui.py`、`ui.py`、`usercommands.py`、`workbench.py`、`__init__.py` |
| 前端文件 | 8 修改（+1,029 / −521） | `web/{app.css,app.js,i18n.js,index.html,panels.js,timeline.js,workbench.css,workbench.js}`；上游 web 共 25 文件 |
| 上游测试 | 约 20 个修改 + 15 个新增 | 新增：`test_aimlapi.py`、`test_api_redirects.py`、`test_asked_count.py`、`test_cache_keepalive.py`、`test_harbor_pricing.py`、`test_image_snapshots.py`、`test_large_attachments.py`、`test_local_action_boundaries.py`、`test_mcp_redirect.py`、`test_session_history.py`、`test_state_recovery.py`、`test_status_line_command.py`、`test_tcp.py` 等 |

> 注意：`FreeHand-0.1.6` 快照的 CHANGELOG 顶部仍有 `[Unreleased]` 两条（#772 消息中间 `/skill` 补全、#739 状态行命令），代码中已包含，按快照实际代码一并升级。

## 2. 机器可见/安全契约变化（必须复刻）

1. **API 密钥与重定向**（`runtime/providers.py`、`runtime/auth.py`、`mcp.py`）：
   - `api_key()` 去除首尾空白；`request_key()` 校验 ASCII 可打印，非法值抛 `Invalid API key for <env>; check the value for unexpected characters.`（NeedLogin，不重试）。
   - 自定义 `api_base` 只在等于 provider 自己的地址时才继承 provider 默认环境变量（Rust 的 `key_env` 已是该语义）。
   - 所有 API 请求（标准库 transport、Anthropic SDK `follow_redirects=False`、MCP HTTP）**不跟随 3xx 重定向**；API 3xx 变为 `HTTPStatusError(code, "The API returned a redirect. Configure the final API address instead.")`，MCP 给出 `the server redirected (HTTP {code}) to {where}; redirects are not followed, because the configured headers are for this address only. Check the complete endpoint with the service provider before changing the server's url`。
2. **图片**（`attachments.py`、`runtime/imagefiles.py`、`runtime/providers.py`、`runtime/agent.py`）：
   - 输入单图 ≤20,000,000 B、每条消息 ≤8 张；准备/发送上限 `min(cfg.image_max_bytes, 4,000,000)`，最小预算 1024；超限 PNG/JPEG 在上一级（浏览器 canvas 或终端 Pillow 13）本地缩放，不改变原图。
   - 本地图片引用在 `save_transcript` / `swap_api` / `run_turn` 前冻结为 `freehand-image:<sha256>`（`<session>/image-blobs/<sha256>`，0700，原子发布）；请求前按 provider 展开为 data URL（Anthropic `image.url`）；损坏/缺失/超限/越界路径变为 `[harness] image not sent: <reason>` 文本，不阻塞后续请求；`project` 路径只允许工作目录/临时目录/`$HOME/images` 且校验 PNG/JPEG/GIF/WEBP 完整帧结构。
3. **Git/路径安全**（`workbench.py`、`gitflow.py`、`snapshots.py`、`safepath.py`、`cli.py`）：
   - 只读 git 命令带 `--no-optional-locks -c core.hooksPath=<null> -c log.showSignature=false`，禁用配置的 `filter.<name>.{clean,smudge,process}`（`required=false`）；`status_rows` 加 `--ignore-submodules=dirty`，被禁 filter 影响的文件标 `unchecked`。
   - `push` 先读 `push_plan`，确认目标 `expect`（`remote/branch`）一致后以显式 refspec `-- <remote> refs/heads/<branch>:refs/heads/<into>` 推送，附 `-c protocol.ext.allow=never --receive-pack=git-receive-pack`；remote/分支名拒绝 `-` 开头、`..`、未配置 remote 等；`create_pr`/`commit-push`/`push-auto` 透传 `expect`。
   - `safepath.check_within` 不跟随符号链接/Windows reparse point；`write_bytes` 遇链接先删再以普通文件写；`remove` 只删链接本身；`snapshots` 恢复前对每个目标 `check_within`（一个越界/链接则整体拒绝），`checkout` 路径用 `:(literal)`，删除空父目录不跟随链接；`sessions rm`/`gc`/workbench 删除全部走 safepath。
4. **成本/压缩/缓存**（`runtime/agent.py`、`runtime/providers.py`）：
   - `cache_keepalive_s`（默认 240，0 或 null 关闭）、`cache_keepalive_max`（默认 null）写入 DEFAULT_CONFIG；长 bash 命令期间每 `cache_keepalive_s`（0<v<300）在后台发 `max_tokens=0` 的非流式 Anthropic 请求刷新 prompt cache，受成本上限、缓存命中率、4 分钟窗口、取消/进程退出约束；记录 `cache_keepalives`/`cache_keepalive_cost_usd` 与 `cache_keepalive` journal 事件；400/404/422 后本会话停用。
   - `max_cost_usd`：`cost_known=false` 拒绝并说明历史花费未知；零预算在首个请求前停止；摘要拆分中途检查预算；`TurnEnd::MaxCost` 携带原因。
   - 压缩：Anthropic 压缩后 `kept` 副本去除 thinking；服务拒绝压缩后 history 时恢复压缩前 items/edited_pending、恢复 `context_est`、记录 `transcript_revert reason=compaction` 并停止；摘要空/不缩短判断基于去除后的替换列表。
5. **会话/历史/控制层**（`session.py`、`control.py`、`server.py`、`export.py`）：
   - `load_state` 缺 meta/非 dict 不早退；`_recover_turn` 从 `log/outputs/t<n>_c*.txt` 与 journal 恢复缺失/非法 turn；缺 meta 但有 transcript items → `cost_known=false`；`resumed = bool(meta or items)`。
   - `HistoryIndex` 增量索引（420 行 / 512 KiB 尾部，32 turns）提供 `history=recent|sent`、`before=turn:offset` 分页与 previews；`hello.snapshot` 用于连接期间快照过期/替换；`history`/`timeline` 支持记录子集与 rewound 偏移；`asked_count()` 快速计数；`state` 增加 `image_max_bytes`、`image_input_max`（20 MB）、`connection_names`；`remove()` 等待 snapshot 完成。
   - `fork`/`branch` 复制 `image-blobs`；messages 记录在回复结束占位落盘（`finish_text`），避免慢快照阻塞消息顺序。
6. **Copilot/Harbor**（`copilot_bridge.py`、`providers.py`、`integrations/harbor.py`）：
   - Copilot bridge 记录 `session.usage_info.tokenLimit`（最小值）与 `metadata.get_context_attribution`（失败忽略）的 `prompt_token_limit`/`total_tokens`，在结果中附 `_provider_context_window`/`_provider_context_tokens`；`Agent.account` 记 `meta.copilot_window` 并按用户 ceiling 应用 `cfg.context_window`；状态行/`context_est` 使用 Copilot 上下文。
   - Harbor 移除固定 `pricing_per_token`，使用模型价格表/覆盖值；`cost_known=false` 时 `cost_usd=None`（未知成本）；metadata 去掉 `t0`；headless/Harbor 的 bash 工具没有 `description` 参数。
7. **CLI/TUI/UI/hooks**（`cli.py`、`ui.py`、`tui.py`、`hooks.py`、`inputs.py`、`usercommands.py`）：
   - 状态行命令（`status_line`/`footer_command`，`{command,timeout_s=5,refresh_s}`）在 TUI footer 上方异步显示首行输出，保留 ANSI、剔除控制字符、按宽度裁剪；payload 字段固定（session,cwd,model,provider,effort,last_context_tokens,context_window,input_tokens,output_tokens,cost_usd,elapsed_s,status）；回合结束/模型/effort 变更后 trigger。
   - 正文中 `/skill`：`INLINE` 正则、`prose()` 排除 fenced/inline code、去重、leading skill 注入 `$ARGUMENTS` + 其余 skill 指示；TUI 中段只补全 skills、不重复已写。
   - 图片预算/张数/错误信息统一 `attachments`；`aimlapi` 预设（AI/ML API，openai-chat，`AIMLAPI_API_KEY`，`https://api.aimlapi.com/v1`，默认 `anthropic/claude-opus-5.5`）；`sessions rm` 无 `-y` 遇 EOF 报错；`invalid_prompt` 加入 `NON_RETRYABLE_CODES`；`image_input_error` 识别 `invalid_request_error` + `could not process image`。
8. **Web 前端**：同步上游 25 个文件并重放本地补丁（app.js 7 处冲突：`view.replayRoot`/live body、`unreadRow`/品牌、`hello.snapshot` + `hadCursor`、`giveBack/ensureSession`、busy 发送确认）；详见 §3。

## 3. Rust 落点与实施状态

| 上游模块 | Rust 落点 | 状态 |
|---|---|---|
| `safepath.py` | 新 `freehand-core/src/safepath.rs` | 已实现（check_within/make_parents/write_bytes/remove + 单测） |
| `attachments.py` | 新 `freehand-core/src/attachments.rs` | 已实现（常量/budget/read/prepare PNG+JPEG；GIF/WebP 超限按 Python 3.10 分支报错，docs/18 登记） |
| `runtime/imagefiles.py` | 新 `freehand-core/src/imagefiles.rs` | 已实现（capture/outgoing/store/完整性/URL 白名单 + `agent.rs`/`turn.rs` 保存前捕获、`switch_api` 捕获、fork 复制） |
| `runtime/auth.py`/`providers.py` | `freehand-providers/src/{send,transport,convert,anthropic}.rs` | 已完成（重定向拒绝、key 校验/trim、imagefiles outgoing、convert 保留前缀、materialize local_data、keepalive transport；Copilot window 字段由 bridge 写入并由 `agent.rs` 读取） |
| `runtime/agent.py`/`compaction.py` | `freehand-agent/src/{agent,turn}.rs`、`freehand-session/src/transcript.rs` | 已完成（load_state 恢复/cost_known、budget_stop、压缩回滚、Anthropic strip reasoning、Copilot 窗口/context_est、tool_specs interactive、cache keepalive turn race；对应测试随 0.1.6 升级通过） |
| `control.py`/`server.py`/`export.py` | `freehand-server/src/{control/*,http/routes_session.rs,sse.rs,hub.rs}`、`freehand-workbench/src/export.rs` | 已完成（HistoryIndex/分页/hello snapshot/connection_names/asked_count/message finish_text） |
| `workbench.py`/`gitflow.py`/`snapshots.py`/`mcp.py` | `freehand-workbench/src/{workbench/mod.rs,gitflow.rs,snapshots.rs,mcp.rs}` | 已完成（read_git/filters/push_plan/expect/safepath/literal pathspec/MCP 禁重定向） |
| `hooks.py`/`inputs.py`/`usercommands.py`/`tui.py`/`ui.py`/`cli.py` | `freehand-agent/src/hooks.rs`、`freehand-cli/src/{live,headless,tui,auth}.rs`、`freehand-tui/src/*` | 已完成（status line/inline skills/attachments/request_key/aimlapi） |
| `copilot_bridge.py`/`harbor.py` | `freehand-extras/src/bin/freehand_copilot_bridge.rs`、`freehand-core/src/{copilot,pricing}.rs` | 已完成（usage_info/window/context attribution、模型定价/未知成本） |
| `web/*` | `crates/freehand-server/web/` + `patches/web-ui.patch`/`MANIFEST.json` | 已完成 3-way 合并且 7 个冲突人工解决；web-tests 11/11 通过（新增 K-1 foldRun/foldTurn 回归）；MANIFEST/补丁已重算 |
| 版本/基线 | `vendor/freehand-0.1.6`、`UPSTREAM.lock`、`Cargo.toml`、`core::VERSION/PRODUCT_VERSION/APP_VERSION`、`tauri.conf.json` | 已完成（0.1.6 / 0.1.6.0） |
| 夹具 | `tests/fixtures/default_config.json`（36 keys / 34 docs / compact 5208 / indented 5329）、`version.json`、export fixtures | 已完成（default_config/version/export 版本与生成器清单同步，`xtask guard --strict` 通过） |

## 4. 平台等价/差异登记（将写入 docs/18）

- `pylaunch.py`、`terminals.py`、`daemon.py`、`acp_mcp.py` 的 Python 启动加固：Rust 端口本身是原生二进制（统一运行时/portable-pty/原生 TCP MCP daemon），无 `python -m` 劫持面，登记为平台等价。
- `runtime/tcp.py` 多地址交错/取消连接：Rust reqwest 使用自身连接池与 DNS 策略，WS 连接已有 15s 握手/取消；登记为平台实现差异，不做自定义 Happy-Eyeballs。
- `attachments.prepare` 终端缩放：上游依赖 Pillow 13（Python≥3.11）；Rust 用 `image` 0.25 对 PNG/JPEG 本地缩放，GIF/WebP 超 4MB 返回与 Python<3.11 同类错误（`use a smaller image or attach it in the browser`）。
- `status_line` TUI 渲染、`/skill` 补全等在 Rust 自绘 TUI 中按可见行为复刻，具体差异登记 docs/18 L-9x。

## 5. 等价性证据状态（2026-12-22 更新）

- **已补齐（2026-12-22）**：`parity/reports/parity-0.1.6-2026-12-21.json` 已在 Windows 上重录并全量通过（124/124，0 fail / 0 drift）；124 条 `parity/baselines` 已重录为 `source.lock.version=0.1.6`，`A-M9-06` 转 auto-pass。重录使用临时重建的归档台架、临时上游副本（`docs/13` wincompat + opencode-go 补丁；vendor/UPSTREAM.lock 未改）与登记归一化（下游构建号 0.1.6.x、`index.html` 产品名、`context_prompt`），详见 `parity/reports/README.md` 与 `docs/18` L-97。
- 此前（2026-12-21）缺口记录：`parity/baselines` 为 0.1.4×128 + 0.1.5×3、无 0.1.6 报告；原因：上游 0.1.6 原生 Windows 拒绝启动、台架归档在仓库外。
