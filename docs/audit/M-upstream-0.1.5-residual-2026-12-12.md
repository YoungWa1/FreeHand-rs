# M · 0.1.5 残余差异复核（2026-12-12，以代码与可复现行为为准）

> 对象：`E:\Agent\freehand-rs`，HEAD `23a2ba2`（工作树干净；`J` 为未跟踪的旧审计）。
> 上游：`E:\Agent\FreeHand\FreeHand-0.1.5`（`src/freehand`，46 文件 / 22,141 行）。
> 方法：
> 1. 先复核 `J` §5 三个“未核完”项（均已落地，见 §1）；
> 2. 从上游 AST 抽出全部面向用户的字符串，按“≥24 字符连续片段”到 `crates/**/*.rs` 查找差集（272 条），逐条人工甄别，剔除分片/平台/网页模板噪音；
> 3. 对每个疑点回到上游函数与 Rust 调用链实读，能跑的行为用现有二进制复现。
> 结论：**“5 个 0.1.5 行为缺口已全部关闭”成立；但仍有 2 个高影响缺口和 8 组中低影响差异。**
> 其中 §2.1（ChatGPT 登录没接入模型调用）和 §2.2（跨 API 切模型）不是 0.1.5 新增功能，而是整条路径缺失，之前文档把它们当成“已接线”。

---

## 1. 先确认：`J` 的 3 个“未核完”已经对齐

| 项 | 上游 | Rust | 结论 |
|---|---|---|---|
| headless 的 workdir 从 `config.json` 读 | `ui.py:3311-3320` | `cli/src/headless.rs:430-438`：`cfg["workdir"]`，空则 `current_dir` | 已对齐 |
| 压缩 fallback 提示 | `ui.py:119-123` | `workbench/src/export.rs:755-770`，`live.rs:1309` 调用 `compaction_note_with` | 已对齐 |
| `connections.identity/status` 的 `key_env` 与 profile 归一化 | `connections.py:38-110,315-345` | `workbench/src/workbench/mod.rs` 的 `identity`/`config_of`/`materialize`，`routes_settings.rs` 的 `key_env` | 已对齐（空 env 名见旧 `G4`，已修） |

其余已复核仍成立：本地地址 3 次上限与原句、图片正则 `\b`、`/mouse` 捕获、滚轮 ±3、折行复制/边缘滚动、WS 停摆看门狗、MCP EOF 重入队、401 未点名 key 的句子、空 env 名拒绝。

---

## 2. 高影响缺口

### 2.1 P0 · ChatGPT 订阅登录完全没有接入模型调用

**上游**：每次调用前 `Agent.credentials` 取 token（`runtime/agent.py:1098-1130`）；`session.credentials_problem` 在
`session.py:386-410` 先认 `auth.Store().has_login()`（`runtime/auth.py:178`）；Responses 走 `plan` 分支强制流式
（`runtime/providers.py:324-340`）。

**Rust**：

- `freehand-agent/src/send_client.rs:458-489` 构造 `SendClient` 时只读 `stored_key`（`auth.json` 的 `api_keys`），
  没有 `accounts`/`access_token`；`request()`（`:228-250`）构造 `SendConfig` 时也不设置 `api_key`。
- `freehand-cli/src/acp.rs`、`live.rs:1009`、`hub.rs:328` 全部走这条构造路径。
- `freehand-agent/src/send_client.rs:555-614` 的 `credentials_problem` 没有 `mode == "google"` 和
  “`provider == responses && mode ∈ {auto,chatgpt} && has_login()`”两个分支。
- `freehand-cli/src/headless.rs:328,409` 在任何请求前用这个不完整判定，直接退出 2。
- 全仓库没有任何地方设置 Responses 的 `plan`/`kind` 字段（`responses.rs:26` 读它，但写入者不存在）。

**已复现**（现有 `target/debug/freehand.exe`，`freehand --version = 0.1.5`）：

```text
# FREEHAND_HOME 下 auth.json 只有一条 plan_usage=true 的 ChatGPT 登录，无 OPENAI_API_KEY
$ FREEHAND_HOME=... freehand -p "say hi"
Not signed in. One of these sets Freehand up:
  freehand login             sign in with ChatGPT (uses your Plus or Pro plan)
  ...
exit=2
```

上游同样输入会把 access token 作为 Bearer 发往 Responses 并正常开局。`freehand check` 反而能用 token
（`cli/src/diagnostics.rs:941-964`），所以现象是不一致的：检查通过、真正跑会话说没登录。

**影响**：订阅用户 `freehand login` 成功后，`-p`/网页/ACP 的新会话无法使用；TUI 回合会以无 Authorization 的请求
得到 401（`failure_text` 的 “none was sent” 句子），而不是使用订阅。
**修复落点**：构造客户端时按 `plan_signs`/`credentials` 取 `Store::access_token`，设置 `SendConfig.api_key` 与
`cfg["plan"]=true`；`credentials_problem` 补 `google` 与 `has_login` 两个分支（直接复用 `diagnostics.rs:460-525`
的完整版本，避免第三份实现）。
**建议测试**：临时 `FREEHAND_HOME` + 假 token 的 record/replay 客户端，断言首个请求带 `Authorization: Bearer`、
`plan=true`；以及 headless 不再以 2 退出。

### 2.2 P1 · `/model` 跨 API（网关 GPT↔Claude）不转换 transcript

**上游**：`Agent.switch_api`（`runtime/agent.py:931-958`）用 `providers.convert` 转换 `transcript.json`，追加
`[harness] the person switched the model from … API format; earlier reasoning could not be carried over.`，
写 journal `api_switch`；`control.configure`（`control.py:1090-1105`）与
`ui.py` 的 `/model` 都调用它。

**Rust**：

- `freehand-providers/src/convert.rs:731` 的 `convert()` **没有任何生产调用者**（只有测试/模块内部）。
- `freehand-tui/src/commands.rs:610` 的 trait 默认 `switch_api` 返回 `Ok(None)`，`freehand-cli/src/live.rs` 的
  `LiveSession` **没有覆盖它**；`/model` 于是只 `set_model`（`commands.rs:1424-1447`）。
- `freehand-server/src/control.rs:2152-2175` 的 `apply_setting("model")` 只写 `gateway_route`/`model_changes`，
  不转换 transcript，也不写 `api_switch` journal。
- `journal.rs:195` 认识 `api_switch`，但没有写入者。

**影响**：通过一个网关把模型从 GPT 切到 Claude（0.1.5 明确支持的场景）后，配置里的 `provider` 变了，
但 `transcript.json` 还是 Responses 形状；下一次请求会被 Anthropic 以 400 拒绝，且会话里没有“已转换、旧推理
未保留”的说明。网页和 TUI 都受影响。
**修复落点**：在 agent/session 层实现 `switch_api`（转换失败的原句 `a session cannot move from X to Y; start a
new one with /new`），TUI 与 `control.apply_setting` 都走它；补一条“网关 GPT→Claude”的端到端测试（断言
transcript 形状、harness note、journal 字段）。

---

## 3. 中影响差异

### 3.1 P1 · TUI `/login` 少了三条路与登录后的接管

上游 `ui.py:2599-2648,2758-2773`：

- 第 5 行 `Continue with GitHub Copilot`（“your Copilot subscription; requires the optional official SDK”）；
- “Another service” 包含 `KEY_SERVICES` 全部 20 项（含 Bedrock / Bedrock (OpenAI API) / Azure OpenAI /
  Azure Foundry Claude），以及 `GOOGLE_SERVICES` 的 `vertex` / `vertex-claude`，后者走 `login_google`；
- `adopt_credentials()`：登录后若当前空会话仍不可用，则新建/切换一个可用会话并提示
  `This session now uses {model} ({provider}).`；
- 登录中显示 `Waiting for the sign-in in your browser`、把 URL 单独一行打印并放进剪贴板
  （`The link is on the clipboard too.`），远程/容器环境给 ssh/端口提示。

Rust：`freehand-cli/src/live.rs:729-787` 只有 4 个选项；`key_services()`（`:828-846`）只有 16 项，缺
`bedrock`、`bedrock-openai`、`azure`、`azure-claude`、`vertex`、`vertex-claude`；`commands.rs:1594-1610` 无
Copilot 行；全仓库没有 `adopt_credentials`/`login_google`；`live.rs:735-739` 用 `silent_notify`，没有等待、
链接、剪贴板与远程提示。

**影响**：TUI 里无法登录 Copilot；无法从界面配置 Vertex/Bedrock/Azure；登录后仍可能停留在“没有凭据”的旧会话，
用户必须自己 `/new`。这属于 0.1.5 的可见路径，不只是文案。

### 3.2 P1 · TUI `/logout` 不撤销 ChatGPT refresh token

上游 `ui.py:2808-2814` 调 `auth.logout(store)`（撤销 + 清除），并按三种结果提示。Rust `live.rs:710-718`
固定 `revoked: false`，注释也写明“this build has no token revocation endpoint yet”；但 CLI 的
`auth.rs:1421` 已经会撤销。**影响**：界面退出只删本地 token，服务端授权仍有效，提示永远是
“revocation was not confirmed”。

### 3.3 P1 · status 0 的连接失败文案没有移植 `_connection_problem`

上游 `runtime/agent.py:583-605` 把异常翻译成：

- `the connection was cut before the reply was finished`
- `the service did not answer in time` / `the service did not answer in time (only keep-alives …)`
- `the connection was refused (is the service running at that address?)`
- `the service's address could not be found (DNS); check the network or api_base`
- `could not reach the service: …` / `the connection failed (Type: …)`

Rust `freehand-providers/src/transport.rs:612-620` 只给 reqwest 原文加 `(the request timed out)` /
`(the connection could not be made)`；`failure_text.rs:62,77-79` 对 `status == 0` 直接使用这段原文。于是用户看到的是
`No answer from host: error sending request for url …` 之类，而不是上游那句可操作的话。WS 的
`the WebSocket stalled: …` 也缺少上游 `the service did not answer in time (…)` 的外层。
**修复**：在 agent 侧（或 transport 的 `ModelError` 构造处）集中做一次分类翻译，保持 `failure_text` 的表不变。

### 3.4 P1 · ACP 的健壮性与回放

| 上游 | Rust | 影响 |
|---|---|---|
| `acp.py:147-153` prompt 前检查凭据 → `Authentication required. Run freehand login in a terminal first.` | `acp.rs:379-402` 不检查，交给 `Controller::send`，得到 409 的普通句子（且受 §2.1 影响） | 编辑器看到错误的错误码/句子 |
| `acp.py:343-346` `locked_elsewhere()` → `Session is running in another Freehand process.` | `acp.rs:289-304` 无此检查 | 两个进程可同时打开并驱动同一会话 |
| `acp.py:335-337` 加载正在跑 prompt 的会话 → 拒绝 | `acp.rs:288-292` 直接 `interrupt()` 旧会话再加载 | 用户在别处运行的回合被静默取消 |
| `acp.py:445-448` 单条消息 >16 MiB → `ACP message exceeds 16 MiB.` | `acp.rs:135-138` 用 `lines()` 无上限读取 | 无界内存；恶意/异常客户端可打爆 |
| `acp.py:203-216` replay 同时回放图片与 tool_start/tool_end | `acp.rs:315-327` 只回放 user/assistant/thought 文本 | 编辑器重新载入会话时丢工具调用和图片 |
| `acp.py:262-264` 重复 outstanding id → -32600 | `acp.rs` 顺序处理，无 pending 表 | 协议兼容性略差（影响小） |
| `acp_mcp.py` 全部（session MCP） | 非空 `mcpServers` 直接拒绝（`acp.rs:7-8,259-267`） | 已在 `docs/18` 记为平台差异；需确认是否仍接受 |

### 3.5 P1 · 快照恢复缺“嵌套 Git 仓库”预检

上游 `snapshots.py:522-555` 在 `_restore` 前逐路径检查 `.git`（含目标目录内递归、不跟随链接），发现嵌套仓库就
拒绝：`Cannot restore files: nested Git repository at {path}. … No files were changed; checkpoints were kept.`，
并把 `OSError` 变成 `Cannot check restore paths: …`。

Rust `freehand-workbench/src/snapshots.rs:346-386` 的 `restore` 直接 `remove_dir_all` 目标目录、然后 `git checkout`；
没有预检、没有这两句。**影响**：一次 `/undo` 可能删掉工作区里的嵌套仓库（子模块/独立仓库）且不可恢复。
建议直接把 `_check_restore` 移植成 `Store::check_restore(&[Change])`，在 `restore()` 开头调用，并补嵌套仓库与
不可读路径两个测试。


### 3.6 P1 · 高级设置缺 `service_tier`（三处）

上游 `workbench.py:212-216` 的 `ADVANCED` 含 `service_tier`，`workbench.py:249-251` 校验（非空字符串、≤100、
无空白），`model_options` 的允许键也含 `service_tier`（`workbench.py:258-260`）。

Rust：

- `freehand-workbench/src/workbench/mod.rs:155-160` 的 `ADVANCED` **没有** `service_tier` →
  `post.rs:468-469` 直接 400 `Unknown advanced setting.`；
- `post.rs` 的 `validate_advanced` 没有 `service_tier` 分支 → 从其他路径写入时空串/带空格也会被接受；
- `post.rs:571-580` 的 `model_options` 允许键只有 4 个，缺 `service_tier`。

**影响**：网页 Settings 的 Advanced 无法设置 0.1.5 支持的 processing tier（如 `priority`），也无法按模型设置。
**建议测试**：POST advanced `{"service_tier":"priority"}` 成功；`""`/`"a b"` 400 且用上游原句；
`model_options: {model: {"service_tier":"priority"}}` 成功。

### 3.7 P2 · 删除会话 / 移动工作区没有终端占用保护

上游 `server.py:666-673`：删除会话前，若有该会话的集成终端仍在运行 → 409
`Close this conversation's integrated terminals before deleting it.`，然后关闭并移除这些终端；
`workbench.py:319-323`：移动/删除工作区前，若有终端以该 cwd 运行 → 409
`Close terminals in this working folder before moving or removing it.`

Rust：`freehand-server/src/hub.rs:377-394` 只查 session lock，注释说“this build starts no terminal”，但
`freehand-server/src/pty.rs` 已有 `owner` 字段和全局终端表；删除后没有按 owner 清理。
`freehand-workbench/src/workbench/post.rs` 的 workspace move/remove 也没有终端检查。
**影响**：删除会话/移动工作区后终端进程继续跑，用户看不到但它们仍持有 cwd/文件句柄。

### 3.8 P2 · 后台服务器空闲判据

`freehand-cli/src/web.rs:178-190` 明确写明：`Hub.idle_for` 的“有页面打开/有终端”一半没接，只用 `busy` 与请求
时钟。结果是页面一直开着、无请求时后台服务器仍会在 idle 后退出（上游不会）。影响小，但会让“后台服务器复用”
偶发失效；注释已承认，建议在 `Hub` 暴露 `listeners/terminals` 计数后补齐。

### 3.9 P2 · 文案与注释

- `freehand-server/src/control.rs:1121` 的用户可见 500 文案里有 18 个连续空格
  （`Service health                  in Settings`），上游是单空格。
- TUI 输入框没有上游的 `Ask anything · / commands · @ files` 占位（`tui.py:1268`），也没有
  `Cleared · ↑ brings it back`（`tui.py:902`）等小提示。
- `docs/16-upstream-tracking.md` §7.14 仍写“自绘 TUI 没有 mouse rich-wrap 复制选区”，该条已在 `b509af0` 关闭；
  `docs/07-reconciliation.md` 第 193 条写“OAuth 已接线”，与 §2.1 不符，需要改成“登录命令与 check 已接线，
  模型调用链未接线”。

---

## 4. 可选/平台差异（不建议按缺口计）

- `integrations/harbor.py`（232 行）未移植；`docs/04` §10.4 已判定为 benchmark 专用、依赖 Python 3.12 与
  `harbor` 包。若仍要保留 Harbor 评测，建议把 adapter 留在 Python 侧，只调用 Rust 的 `freehand` 入口。
- `acp_mcp.py`（session MCP）未实现，已在 `docs/18` 记录；这是编辑器侧能力，非核心会话。
- WS 代理 CONNECT 的专用错误文案（`wsclient.py:72-76`）——Rust 交给 reqwest 的系统代理，错误文本不同，
  行为路径可用。
- Anthropic SDK 的 `APITimeoutError`/`APIConnectionError` 包装（`providers.py:1565-1580`）在原生实现下
  变成 reqwest 文本，和 §3.3 同源。
- POSIX 会话/权限/0700、Windows 拒绝运行等，`docs/18` 已登记。

---

## 5. 建议的修复顺序

1. **§2.1 ChatGPT 凭据接入**（否则订阅用户完全不可用；改动集中在 `send_client.rs`，并复用
   `diagnostics.rs:460-525` 的完整 `credentials_problem`）。
2. **§2.2 跨 API 切换**（数据格式错误会造成 400，且丢 harness 说明）。
3. §3.5 快照嵌套仓库保护（有数据丢失风险）；§3.3 连接错误文案；§3.4 ACP 的 busy/大小/回放。
4. §3.1/3.2 TUI 登录/登出闭环；§3.6 service_tier 校验；§3.7 终端清理。
5. §3.8/3.9 与文档台账同步。

每条建议配一个能复现上游行为的测试；§2.1 与 §2.2 至少各一条端到端用例。修完后按 `AGENTS.md` 跑
`tools/selfcheck.py --strict` 与相关 crate 的 `cargo test`，并同步 `docs/07`、`docs/16`、`docs/18`。

---

## 6. 修复状态（2026-12-12，全部已实现）

| 项 | 实现 | 测试/验证 |
|---|---|---|
| §2.1 ChatGPT 登录接入模型调用 | 新增 `freehand-providers/src/chatgpt.rs`：读/写 `auth.json`（Python `indent=1` 字节）、300 秒刷新余量、`auth.lock` 双检、轮换 refresh token、terminal error 清 token；`SendClient` 每次调用取 token 并设 `plan`，`credentials_problem` 补 `has_login` 与 `google` 分支；`need_login` 原句直出且不重试 | `chatgpt::tests` 4 条；`a_chatgpt_login_is_a_credential_and_plan_signs`；全 workspace 测试 |
| §2.2 跨 API 切换 | `Agent::switch_api` / `switch_api_in_dir`：`convert()`、harness note、`api_switch` journal、`load_prompt`、transcript/meta 写回；CLI `/model` 与 server `apply_setting` 都接线 | `switch_api_converts_the_transcript_and_journals_the_change` |
| §3.1 TUI `/login` | 新增 Copilot 行与设备登录、Vertex/Bedrock/Azure 全部预设、Google 登录、places/deployment 的可见输入框（`Question::Text`）、登录 URL/等待行回显、`adopt_credentials` | `freehand-cli` / `freehand-tui` 测试 + 全 workspace |
| §3.2 TUI `/logout` | 改用 `tui_logout_chatgpt`（`oauth::logout`），提示能真实区分 revoked/not confirmed | CLI 测试 |
| §3.3 连接失败文案 | `connection_message` 按 `_connection_problem` 输出 refused/DNS/timeout/cut/broken；stall 与 WS stall 加 `the service did not answer in time (...)` | providers 既有回放测试已更新并通过 |
| §3.4 ACP | 16 MiB 帧上限、open 的 locked_elsewhere/正在跑 prompt 保护、prompt 前凭据检查、replay 回放图片与 tool_call/tool_call_update、64 上限只对新会话生效 | `freehand-cli` ACP 测试 |
| §3.5 快照嵌套仓库 | `Store::check_restore`：目标目录与父级递归检查 `.git`，不跟随链接，原句拒绝；`restore`/`apply_plan` 均调用 | `restore_refuses_to_erase_a_nested_git_repository` |
| §3.6 `service_tier` | `ADVANCED`、`validate_advanced`、`model_options` 允许键三处补齐 | `advanced_accepts_service_tier_and_validates_its_name` |
| §3.7 终端保护 | `pty::running_owned/close_owned`；`Hub::remove` 409 + 清理；`HubHost` 接 PTY 表，工作区移动/删除的 `idle_folder` 真正检查终端 | server/workbench 测试 |
| §3.8 后台空闲 | `Hub::open_pages/terminals_running` 纳入 idle 判据 | `freehand-cli` web 测试 |
| §3.9 文案 | `Service health` 空格、TUI 输入占位符 `Ask anything · / commands · @ files`、清空提示 `Cleared · ↑ brings it back` | TUI 测试 |

平台/可选差异（Harbor adapter、ACP session MCP、POSIX 权限/进程组、Anthropic SDK 错误包装）保持 `docs/18` 的登记，不计入本次修复。
