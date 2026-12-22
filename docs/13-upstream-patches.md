# 上游 Python 侧改动清单（对齐基准 0.1.6）

我们的仓库 `freehand-rs` 主体是 Rust 代码与文档；对齐基准是仓库内 `vendor/freehand-0.1.6` 的原始 **v0.1.6** 快照（旧 0.1.5 快照的补丁见 §7，0.1.6 见 §8）。Windows 原生与 OpenCode 行为作为本项目保留的扩展落在 Rust 侧，不回写上游基准。指纹见 `UPSTREAM.lock`（0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d7b19e89cbde07c4b10fa67a8d886dd083287d921d6e6a359`，captured 2026-12-21）。

> 这些改动都是有意的扩展，不是移植本身。Rust 版（Phase 1）要么复刻同样的行为，要么在规格里显式标注"不再需要"。
> 状态列中的"保留"指本项目仍按需求维持的 Rust 侧扩展；"上游已修"指原补丁项已被上游自身实现，不再由我们维护。0.1.4 及更早的章节保留为历史记录。

## 1. Windows 原生运行 —— 保留（0.1.4 重应用）

| 文件 | 改动 | 0.1.3 状态 |
|---|---|---|
| `runtime/wincompat.py` | **重新新增**：`popen_kwargs()`（`CREATE_NEW_PROCESS_GROUP`）、`kill_tree()`（`taskkill /F /T`）、`find_bash()`（定位 Git for Windows 的 bash）、`default_workdir()` | 保留；0.1.3 上游已删除该文件，本地恢复 |
| `cli.py` | 删掉 `sys.platform == "win32"` 且非 `-h/--help/--version` 时的拒绝守卫；无 bash 时降级为警告 | 保留；原始 v0.1.3 仍有守卫 |
| `runtime/agent.py` | 工具执行改用兼容层（shell 解析、cwd 默认值、4 处进程终止） | 保留；`wincompat` 导入与 `kill_tree/default_workdir/find_bash/popen_kwargs` 调用在位 |
| `inputs.py` | `!command` 与剪贴板取图里的 bash/进程组 | 保留；`find_bash()` + `popen_kwargs()` |
| `session.py` | `trash()` 等处未加保护的 `import fcntl` 改为模块级可空引用（`fcntl = None` 回退） | 保留；原始 v0.1.3 仍为裸 `import fcntl` |
| `mcp.py` / `daemon.py` | 子进程 `start_new_session` 改为兼容层 | 保留；两处均调用 `wincompat.popen_kwargs()` |

**为什么**：上游在 `win32` 直接拒绝运行（要求 WSL2），而本项目的目标是 Windows 原生。
**验证**：`freehand web --background` 在 Windows 返回可用 URL；`/api/ping` 正常；0.1.4 的鉴权是 Bearer+ticket（见 #196）。`bash -lc` 走 Git Bash。

## 2. 新增供应商 `opencode-go` —— 保留（0.1.4 重应用）

| 文件 | 改动 | 0.1.3 状态 |
|---|---|---|
| `session.py` `SERVICES` | 新增 `opencode-go`：`provider=openai-chat`、`api_base=https://opencode.ai/inference/go/v1`、`api_key_env=OPENCODEGO_API_KEY`、`model=deepseek-v4.1-flash` | 保留；原始 v0.1.3 无此预设 |

**为什么**：需求方要求接入该网关。
**验证**：本地基准树 `session.py:62-63` 存在该预设；0.1.3 夹具的凭据列表口径已按新基准重录（`docs/16` §7）。凭据行数现状：上游原样 0.1.3 是 **24** 行（2 + 20 `KEYS` + 2 Vertex），Rust 是 **25** 行（多出 `opencode-go` 一条，属设计内的 A 类保留）；旧记录"25 vs 18"已过期。

## 3. 请求头 `User-Agent` / `Accept` —— 上游只补了 UA；**是否足够未验证，待用户确认**

| 文件 | 原改动 | 0.1.3 状态 |
|---|---|---|
| `runtime/providers.py` | 曾新增模块常量 `USER_AGENT`，在 `Responses.send` / `Chat.send` 的 headers 加 `User-Agent`（浏览器串）与 `Accept: application/json` | **上游只覆盖了 UA，且不是同一个 UA**：原始 v0.1.3 的 `_post()` 在缺 header 时加 `User-Agent = agent.user_agent`（`providers.py:613-617`），而 `agent.py:705` 的值是 `f"freehand/{VERSION}"`；**没有 `Accept` 头**。本地基准树中不再有 `USER_AGENT` 常量与额外 `Accept` 头 |

**背景**：`opencode.ai` 在 Cloudflare 后面，2026-12-03 实测对 `Python-urllib/3.x` 直接返回 **HTTP 403 error code 1010**；当时的实测对照（台账 62）是"浏览器 UA + `Accept: application/json` → 200"。上游把 UA 从 `Python-urllib` 换成了 `freehand/<VERSION>`（当前为 `freehand/0.1.5`） —— 这是**另一个 UA**，不是当年实测有效的浏览器 UA。

**Rust 现状（跟随 0.1.5）**：`crates/freehand-providers/src/transport.rs:38-47` 的 `USER_AGENT = concat!("freehand/", env!("CARGO_PKG_VERSION"))`（即 `freehand/0.1.5`），`:374-381` 对每个请求注入；**无显式 `Accept`**（`:224`、`:374`、`:512` 断言它不存在）。线上 reqwest 仍会自动补 `Accept: */*`，这是已登记的偏离 U-7（`transport.rs:458-464`）。

**判定、未验证项与回退方案（待用户确认）**：

- 按"上游已修"退役旧补丁（台账 178、本文 §5）**只是代码跟随，不是证据**：仓库内没有任何用 `freehand/0.1.5` UA 访问 `opencode.ai` 的实测记录；本机 TLS 出网被环境阻断，**本轮无法复测**（见 `E:\Agent\fh-audit\user-vs-upstream.md` §4.1）。
- 风险面：opencode-go 是需求方指定的网关，若 403/1010 复发，网页端所有对话都会失败（比缺陷 145 更严重）。
- **回退方案（若复发）**：① 把 `transport.rs:47` 的 `USER_AGENT` 换成浏览器串（如 `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36`）；② 在 `:374-381` 的默认头里显式插入 `Accept: application/json`（显式值会覆盖 reqwest 默认的 `*/*`）；③ 在本文单列 **U-8：为 opencode.ai 保留浏览器形 UA，故意偏离 0.1.3**，并在 `docs/07` 记台账。三处改动都在 providers crate 内，不改模型可见的请求体。
- **待用户确认**：在可联网环境跑一次 `GET https://opencode.ai/inference/go/v1/models` 与一次真实 chat completions。200 → 本节升格为"实测通过"；403 → 按上述回退并标 U-8。

**影响面**：仅请求头，不改变模型可见的请求体，因此不影响 M1/M2 对账。

## 4. 会话路由头（OpenCode）—— 保留（0.1.4 重应用）

| 文件 | 改动 | 0.1.3 状态 |
|---|---|---|
| `runtime/providers.py` `Chat.send` | 按 host 分流：`openrouter.ai` → `x-session-id`；`opencode.ai` → `x-opencode-session`；其余不加 | 保留；原始 v0.1.3 只有 `x-session-id`，`x-opencode-session` 由本地补丁加回（本地基准树 `runtime/providers.py:959`） |

**为什么**：OpenCode 网关按会话路由，缺该头返回 HTTP 400「Request is missing x-opencode-session and cannot be routed efficiently」。
**验证**：桩掉 `Chat.body` 并拦截 `_post`，三种 base 的头分别符合预期（原记录见台账第 64 条）；0.1.3 重录后 parity 的 HTTP 用例仍在收敛中（见 `docs/16` §7）。

## 5. 0.1.3 重应用（2026-12-07，历史；后续见 §7 的 0.1.5 与 §8 的 0.1.6）

按 `docs/16-upstream-tracking.md` §6.3 的纪律执行，不是覆盖文件了事：

| 步骤 | 结果 |
|---|---|
| 归档旧基准 | `E:\Agent\FreeHand`（0.1.1）完整复制到 `E:\Agent\upstream\FreeHand-0.1.1`，未删除 |
| 换基准 | 从 `E:\Agent\freehand-v0.1.3.zip`（GitHub v0.1.3）解包到规范路径 `E:\Agent\FreeHand`，`__version__ = "0.1.3"` |
| 重新应用补丁 | 按上表执行：保留三项（Windows 兼容层、`session.py` 的 `fcntl` 保护 + `opencode-go` 预设、`providers.py` 的 `x-opencode-session`）；UA/Accept 项只跟随上游 UA（`freehand/<VERSION>`、无 `Accept`），**是否足以避开 opencode.ai 的 403 未验证、待用户确认**，见 §3 |
| 重锁 | `UPSTREAM.lock`：0.1.3 / **45 文件 / 20,558 行** / tree `2bb5b71bdec8dec6`，captured 2026-12-07；`selfcheck --strict` 报 `baseline matches the lock (0.1.3, 45 files)` |
| 夹具 | `tools/gen_fixtures.py` 重生成 **12 份 / 62,968 字节**（另有 1 份不由生成器管理的 `harbor_cost.json`）；`version.json = 0.1.3`、`long_context_above.json = 272000`、`default_config.json` 的 `config` **34 键 / `_doc` 32 条**；`tools/acceptance.py` 的 `_doc` 判据改为 32 |
| 自检（2026-12-07） | `python tools/selfcheck.py --strict` 退出 0、`no problems found`（`source-ref` 1,641 处中 **223 处**符号超出 ±80 行，属 note 不算失败）；当时 `python tools/acceptance.py --strict` 退出 0、`strict: PASS`（69 auto-pass / 0 auto-fail / 47 manual / 3 unknown，合计 119 条）。**2026-12-08 复跑为 68 auto-pass / 1 auto-fail / 47 manual / 3 unknown**：唯一 auto-fail 是 `tools/acceptance/m4.py` 仍期望 0.1.1 的 `sessions rm` trash 测试名（属工具待更新，见 `docs/07` 台账） |
| 构建（2026-12-08 更新） | 2026-12-07 记录的 `rustc` 临时归档目录「拒绝访问」已不再是当前事实：实现代理通过 `E:\Agent\fh-audit\run-cargo.ps1`（私有 `CARGO_HOME`/`RUSTUP_HOME`/`TMP` + MSVC 注入）成功编译并执行测试。但**提交后未做全量 `cargo test` 复跑**，不能声称测试全绿，也**没有 0.1.3 新安装包**（最新产物是 0.1.35 安装包与旧 release 二进制） |
| `opencode-go` 地址修正（2026-12-07） | 预设里的 `api_base` 原为 `https://opencode.ai/inference/go/v1`，那是**模型目录**而不是补全端点。网关自己的模型列表（`/inference/go/v1/models`）把 OpenAI 兼容端点写成 `https://opencode.ai/inference/go/openai/v1`，`recommended_api = chat-completions`，`compatibility.reasoning_field = reasoning_content`。照旧值发请求只会得到 `HTTP 400 openai-chat needs api_base`（缺少可用 base）或 404。已把基准树 `session.py` 与 Rust 侧两份预设（`freehand-server` 的 `routes_settings.rs`、`freehand-workbench` 的 `get.rs`）统一改为 `/go/openai/v1`，并同步 `settings_routes.rs` 断言；可用模型为 `deepseek-v4.1-flash`（1M 上下文，支持视觉）与 `deepseek-v4-pro`（1M 上下文，纯文本） |

## 复现方式

在干净的上游 v0.1.3 检出上按第 1/2/4 节逐条应用；第 3 节**当前按上游跟随**（`freehand/<VERSION>`、无 `Accept`），若 `opencode.ai` 的 403/1010 复发，按 §3 的回退方案恢复浏览器 UA + `Accept: application/json` 并登记为 **U-8 显式偏离**。改完后必须重跑 `tools/upstream_lock.py --verify`（或 `selfcheck --strict`）、`gen_fixtures.py` 与 `acceptance.py --strict`，并在 `docs/07-reconciliation.md` 记一条台账。若上游后续自行加入 Windows 支持或会话头，应删除对应补丁并同样标注"上游已修"。

## 6. 0.1.4 重应用（2026-12-09）

0.1.4 换树后本地补丁全部丢失，已按 §1/§2/§4 重新应用，并新增 0.1.4 的 Windows 可移植性修复：

| 文件 | 改动 | 状态 |
|---|---|---|
| `cli.py` | 再次删除 `sys.platform == "win32"` 拒绝守卫 | 保留 |
| `runtime/agent.py` | 重新接 `wincompat`：`default_workdir`、`find_bash`、`popen_kwargs`、`kill_tree`（4 处） | 保留 |
| `inputs.py` | `!command` 的 bash 定位、进程组、`stop_shell` 走 `kill_tree` | 保留 |
| `mcp.py` / `daemon.py` | `start_new_session=True` → `**wincompat.popen_kwargs()` | 保留 |
| `runtime/auth.py` | `os.getuid()` 在 Windows 不存在：`hasattr(os,"getuid")` 守护（0.1.4 新增 0700 逻辑引入） | 保留 |
| `session.py` | `opencode-go` 预设恢复，位置按上游 SERVICES 顺序（deepseek 之后） | 保留 |
| `runtime/providers.py` | `x-opencode-session` 会话头恢复 | 保留 |

**验证**：`UPSTREAM.lock` 重钉 0.1.4 / 47 文件 / 21,888 行 / tree `11401dfd44a2bf5d…`；parity 台架改为 0.1.4 的 Bearer 鉴权与 UTF-8 stdio 后，
**124/124 pass，0 fail / 0 drift**（`parity/reports/parity-0.1.4-2026-12-09.json`）。


## 7. 0.1.5 重构（2026-12-11）—— 采纳行为，保留 Windows/OpenCode

0.1.5 上游把 Windows 兼容层与 OpenCode 支持**删除**（`runtime/wincompat.py` 删除、`cli.py` 恢复 win32 拒绝、`session.py` 移除 `opencode-go`、`providers.py` 移除 `x-opencode-session`）。本项目是重构而非照搬：**Windows 原生运行与 OpenCode 路由仍是用户需求，继续保留**；其余 0.1.5 行为按重构采纳。

| 0.1.5 变更 | Rust 处置 | 落点 |
|---|---|---|
| `providers.key_env(cfg, provider)`：只有 provider 自己的地址才回落到 `OPENAI_API_KEY`/`ANTHROPIC_API_KEY`，自定义网关必须显式命名变量 | **采纳** | `providers::send::key_env`、`SendConfig::api_key_env() -> Option`、`freehand-session::presets::key_env`、`new_config` 第 15 步 |
| Windows 原生（`wincompat`、win32 守卫、`kill_tree`/`find_bash`） | **保留**（上游删除，不采纳） | `freehand-agent::bash` 的 `locate_bash`/`kill_tree`、`freehand-core::win::command`；CLI 无 win32 拒绝 |
| `opencode-go` 预设与 `x-opencode-session` | **保留**（上游删除，不采纳） | `freehand-session::presets::SERVICES`、`providers::send::request_headers` |
| compaction 关闭时仍在窗口边缘强制回退，事件带 `reason="fallback"`/`fallback=true`，文案 “Context nearly full, compacted as a fallback” | **采纳** | `turn.rs::compact_context`、`workbench::export::compaction_note_with` |
| 422 的 transcript-edit 识别允许 `input[0]` 这类不含 `.content` 的路径 | **采纳** | `turn.rs::content_path_regex` |
| SSE 的 ping/keepalive 不重置回复停顿期限；连接只发保活数据时在 4 倍 idle 时限后报错并重试 | **采纳** | `providers::transport::StallStream`、`stall_timeout`、`KEEPALIVE_GRACE` |
| `Agent._session_lock` 防止两个 Freehand 进程同时写一个会话；submit/add_user_context/headless run 都在锁内 | **采纳** | `freehand-core::lock`；`Agent::lock_session`；CLI live/headless 与 server control 的轮次入口 |
| TUI 清掉模型或命令输出中的终端 CSI/OSC/C0 控制序列，避免清屏、剪贴板写入和 BEL 穿透 | **采纳** | `freehand-tui::log::clean_line` |
| 快照把一次 git 临时失败留到下一 checkpoint 重试；连续两次超时或缺少 git 才永久关闭 | **采纳** | `workbench::snapshots::checkpoint`、`open_under` |
| `Chat.normalize_parts` 把 `input_text`/`output_text` 改写为 `text` | **已存在，复核通过** | `providers::chat::normalize_parts` |
| TUI rich 换行标记/复制去 gutter | **架构差异** | 本项目 TUI 自绘，没有上游 mouse rich-wrap 复制选区路径；见 `docs/18` L-16 |
| MCP persistent/alive/socket 超时 | **平台差异** | 上游依赖 POSIX socket/锁；Windows 目标下不在当前支持面；见 `docs/18` L-17 |
| `VERSION = 0.1.5` | **采纳** | `freehand_core::{VERSION, PRODUCT_VERSION}`、workspace/desktop semver |

**本轮验证（2026-12-11 收尾）**：`freehand-session` 锁与存储测试通过；`freehand-agent` lib 44 条与 `agent_session` 16 条通过；providers 的 keep-alive 停顿与请求头用例、TUI 控制序列清洗、workbench 快照恢复用例通过；CLI/server 的生产持锁入口 `cargo check` 通过。更早的 workspace **1626 passed / 0 failed / 5 ignored**（parity 124/124，`parity/reports/parity-0.1.5-2026-12-11.json`）是在本轮上述补丁前运行的，不能作为当前树的最终全量证据。安装包 `dist/installer/FreeHand_0.1.5_x64-setup.exe`（12,051,117 B，SHA256 `a17592be…`）已由当前工作树重出，包内后端 `freehand 0.1.5`。


## 8. 0.1.6（2026-12-21）—— 基准升级；Windows 兼容层与 OpenCode 补丁继续保留

- 0.1.6 上游新增 `attachments.py`、`safepath.py`、`runtime/imagefiles.py`、`runtime/pylaunch.py`、`runtime/tcp.py`；变更总览见 `docs/audit/upstream-update-0.1.6.md`，逐文件账本见 `docs/audit/0.1.6-file-by-file-refactor.md`。
- 第 1/2/4 节的补丁（Windows 兼容层、`opencode-go` 预设、OpenCode 会话路由头）在 0.1.6 上**继续保留**（Rust 侧对应实现见 `docs/18` L-93/L-97）。
- 上游 0.1.6 在原生 Windows 拒绝启动；2026-12-22 重录 parity 时，在**临时上游副本**中重新应用第 1/2/4 节的补丁（未修改 `vendor/freehand-0.1.6` 与 `UPSTREAM.lock`），重录 124 条基线并生成 `parity/reports/parity-0.1.6-2026-12-21.json`（124/124，0 fail / 0 drift）。重录环境与归一化见 `parity/reports/README.md`。
- 基准指纹：`UPSTREAM.lock` = 0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d7b19e89cbde07c4b10fa67a8d886dd083287d921d6e6a359`（captured 2026-12-21）。
