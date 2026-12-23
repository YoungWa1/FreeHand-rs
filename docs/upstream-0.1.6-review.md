# 上游 0.1.6 源码级审查（Rust 重写的 parity 对照基准）

> **产出**：`E:\Agent\FreeHand-rs\docs\upstream-0.1.6-review.md`
> **被审源码**：`E:\Agent\FreeHand-rs\vendor\freehand-0.1.6\src\freehand\`（只读；下文所有 `文件:行号` 都相对于
> `vendor/freehand-0.1.6/`，例如 `src/freehand/runtime/agent.py:1869`）
> **基准指纹**：`UPSTREAM.lock` = 0.1.6 / 51 文件 / 23,718 行 / tree `eb75c2b3fe7b1b5d…`（2026-12-21 钉住）
> **审查日期**：2026-12-23
> **审查方式**：直接通读上游 `.py`（不看 Rust 代码反推上游），本文只描述**上游是什么**；「与 Rust 可能不一致」一节
> 才提到 Rust，且每条都给出上游 `文件:行号` 以便核对。

## 0. 怎么用这份文档

### 0.1 三级记账记号

本文给每条行为打三种记号，供 parity 核对时决定"能不能改"：

| 记号 | 含义 | 判据 |
|---|---|---|
| **【P-必须】** | 逐字 / 逐字节对齐。改了就是协议或可见行为的变化 | 出现在**模型可见**的请求体、返回给模型的文本、transcript.json、prompt.md、status 行；或**磁盘契约**（文件名、目录、JSON 形态）；或**前端协议**（SSE 事件名与字段、HTTP 路由与 envelope） |
| **【P-语义】** | 语义必须一样，形态可以变（等价改写允许） | 状态机的分支条件、重试/超时/取消的判定、顺序与优先级；只要求"同样的输入得到同样结论"，不要求代码形状 |
| **【自由】** | 实现自由，Rust 侧可另做 | 内部数据结构、函数拆分、线程模型、语言级写法（`docs/18` 的 L-xx 已登记的那类） |

### 0.2 优先级记号（第 7 节的「待核对清单」用）

- **H**：影响模型可见字节或数据正确性，错了会静默毁掉会话/请求。
- **M**：影响用户可见行为或错误恢复路径。
- **L**：边角，只影响极端输入。

### 0.3 覆盖度（本次实际通读）

| 模块 | 状态 |
|---|---|
| `runtime/agent.py`（2,099 行） | 逐段通读 ✅ |
| `runtime/providers.py`（1,946 行） | 逐段通读 ✅ |
| `runtime/compaction.py`（261 行） | 通读 ✅ |
| `runtime/imagefiles.py` / `shellenv.py` / `progress.py` / `calltrace.py` | 通读 ✅ |
| `session.py`（1,115 行） | 通读关键段：配置继承、`create`、`context_block`、`info`/`first_user_text`/`clip_title`、`project_files`/`skills`/`front_matter`/`trust` ✅ |
| `prompt.md` | 通读 ✅ |
| `runtime/auth.py`（565 行） | 只读结构与契约标记（`Store`、`access_token`、`error_code`、`_NoRedirect`、`opener`） |
| `attachments.py` / `safepath.py` | 未逐行（由 0.1.6 更新报告覆盖，`docs/audit/upstream-update-0.1.6.md`） |
| `cli.py` / `ui.py` / `tui.py` / `server.py` / `control.py` / `workbench.py` / `mcp.py` / `hooks.py` / `inputs.py` / `export.py` / `snapshots.py` / `gitflow.py` / `acp*.py` | **未覆盖**（本次只到核心 runtime） |

**本次覆盖的文件**（`vendor/freehand-0.1.6/src/freehand/` 下）：
`runtime/agent.py`、`runtime/providers.py`、`runtime/compaction.py`、`runtime/imagefiles.py`、`runtime/shellenv.py`、
`runtime/progress.py`、`runtime/calltrace.py`、`runtime/auth.py`（部分）、`session.py`、`prompt.md`、
`__init__.py`、`__main__.py`。

**未覆盖、留待下一轮**（第 5 节列了它们的职责边界，但没有逐行审查）：四个前端的全部实现
（`cli.py`、`ui.py`、`tui.py`、`server.py`、`control.py`、`desktop/`）、`workbench*.py`、`mcp.py`、`acp*.py`、
`hooks.py`、`inputs.py`、`usercommands.py`、`snapshots.py`、`gitflow.py`、`export.py`、`stats.py`、`meter.py`、
`connections.py`、`daemon.py`、`suggestions.py`、`terminals*.py`、`style.py`、`terminal_theme.py`、`limits.py`、
`attachments.py`、`safepath.py`、`html_preview.py`、`brand.py`、`modelicons.py`、`modelmetadata.py`、
`integrations/harbor.py`、`runtime/{copilot,pylaunch,tcp,wsclient}.py`。

---

## 1. 上游整体形状：一个 runtime，四个前端

上游的顶层事实（**读源码即得，不是设计文档的转述**）：

1. **只有一个工具**：`bash`。工具规格在 `runtime/agent.py:308`（`_tool_specs`），只有 `command` 与可选的
   `timeout_s`；没有任何 patch/read/write 工具。"模型自己编辑 transcript" 是它唯一的上下文管理手段
   （`prompt.md:1` 与 `runtime/agent.py:1-17` 的模块 docstring 都这么说）。
2. **一个循环**：`Agent.run_turn`（`runtime/agent.py:1869-2070`）是唯一的 ReAct 循环。headless 入口 `run`
   （`:1797`）、交互入口 `submit`（`:1825`）、web/桌面入口 `control.py` 都只是"往 items 里塞一条用户消息，然后调
   `run_turn`"。
3. **一个会话目录**（下称 *session dir*，默认 `$FREEHAND_SESSION` 或 `/freehand`，`runtime/agent.py:76`）是运行时
   全部状态。文件清单见 §2.1。
4. **四个前端**：`cli.py`（终端）、`ui.py`/`tui.py`（终端渲染）、`server.py`+`control.py`（web/桌面共用的
   HTTP+SSE 层）、`desktop/`（Electron 壳）。它们不碰模型协议，只调 `Agent` 的公开方法（`submit`、`queue_message`、
   `cancel`、`interrupted`、`switch_api`、`add_user_context`）。

### 1.1 模块职责表（`src/freehand/`）

| 文件 | 行数 | 职责（取自源码 docstring） | 本次审查 |
|---|---|---|---|
| `runtime/agent.py` | 2,099 | ReAct 循环、会话目录读写、重试/取消/计费、bash 工具执行、压缩编排 | ✅ 全文 |
| `runtime/providers.py` | 1,946 | 四种API 形态（Responses / Chat / Anthropic / Copilot）的请求体、流解析、摘要回填、跨格式转换 | ✅ 全文 |
| `runtime/compaction.py` | 261 | 滚动摘要的估算、切点、提示词、溢出识别 | ✅ 全文 |
| `runtime/imagefiles.py` | 212 | 本地图片冻结成 `freehand-image:<sha>`、请求前展开 | ✅ 全文 |
| `runtime/shellenv.py` | 43 | `shell_environment_policy` 的环境过滤 | ✅ 全文 |
| `runtime/progress.py` | 52 | 进度提醒的预算与文本 | ✅ 全文 |
| `runtime/calltrace.py` | 182 | 每次请求/响应/编辑的无损记录（在会话目录**外**） | ✅ 全文 |
| `runtime/auth.py` | 565 | ChatGPT 登录、token 刷新、`Store`、`error_code`、禁重定向 opener | 部分 |
| `runtime/{copilot,pylaunch,tcp,wsclient}.py` | — | Copilot 子进程桥、Python helper 启动、TCP、自写 WebSocket | 未覆盖 |
| `session.py` | 1,115 | 会话目录生命周期、设置读写、新会话配置继承、首段上下文（环境/AGENTS.md/skills） | ✅ 关键段 |
| `prompt.md` | 1 | 系统提示词原文（1,152 字节） | ✅ |
| `cli.py`/`ui.py`/`tui.py` | 1,397/3,422/1,826 | 终端交互 | 未覆盖 |
| `server.py`/`control.py` | 1,318/1,329 | web/桌面 HTTP + 会话驱动 | 未覆盖 |
| `workbench*.py`/`mcp.py`/`hooks.py`/`inputs.py`/… | — | 文件/Git/终端工作台、MCP、hooks、输入解析 | 未覆盖 |

---

## 2. 核心运行时（`runtime/agent.py`）

### 2.1 会话目录契约【P-必须】

`Agent.__init__`（`runtime/agent.py:722-783`）创建三个目录：`log/`、`.state/`、`log/outputs/`。完整布局：

```
<session dir>/
  prompt.md                 系统提示词；启动时读一次（agent.py:936 load_prompt）
  config.json               运行时设置；启动时读一次（agent.py:913 load_config）；每个键在文件内 `_doc` 里自述
  task.md                   headless 的任务陈述，成为第 1 条 user 消息（agent.py:1797-1812）
  transcript.json           {"items": [ ... ]}；每轮重写（agent.py:1022）
  session.json              会话元信息（session.py:579 create）
  messages.json             人类消息记录（给列表排序用；session.py:615 info 读它）
  image-blobs/<sha256>      冻结的图片（imagefiles.py:16,100）
  log/journal.jsonl         逐条事件（agent.py:908 journal）
  log/harness.log           log() 的时间戳行（agent.py:789）
  log/outputs/t<t>_c<k>.txt 每条 bash 的完整输出（agent.py:1586）
  log/result.md             finish() 写的 `# <status>\n\n<summary>\n`（agent.py:1770）
  .state/meta.json          计数器/哈希（agent.py:1092）
  .state/transcript.last_good.json  API 已接受过的最后一份 transcript（agent.py:1022）
  .state/last_error.txt     崩溃 traceback（agent.py:2072）
  .state/session.lock       POSIX flock 会话锁（agent.py:1742）
```

`calltrace` 的记录**不在**会话目录里（`runtime/calltrace.py:38` `trace_dir`：若父目录叫 `sessions` 则写
`<父>/../trace/<id>`，否则写同级隐藏目录 `.<name>.trace`）——这是刻意的：trace 里装着模型删掉的上下文，
模型不能在那里找到它（`calltrace.py:1-30`）。**这条是安全边界，不是风格。**

`write_json`（`agent.py:350`）：`json.dumps(data, indent=1, ensure_ascii=False) + "\n"`，写 `.tmp` 后 `os.replace`
（原子）。**transcript.json 的字节形状由此确定：`indent=1`、非 ASCII 原样输出、末尾一个换行、`.tmp` 同目录
重命名。**【P-必须】

### 2.2 `DEFAULT_CONFIG`（`agent.py:195-279`）

36 个键，全部有 `_doc` 自述（模型可读：这些键的语义是**模型行为**的一部分）。必须记住的几条：

| 键 | 默认 | 语义要点 | 出处 |
|---|---|---|---|
| `model` | `gpt-6-astra` | 发给 API 的逻辑名 | `:196` |
| `api_base` | `https://api.openai.com/v1` | 含版本段，POST `{api_base}/responses` | `:197` |
| `provider` | `openai-responses` | `openai-responses` / `anthropic` / `openai-chat` / `copilot`；同时是 transcript.json 的原生格式 | `:198` |
| `api_key_env` | `OPENAI_API_KEY` | 环境变量名；未设=不发 Authorization | `:199` |
| `auth` | `auto` | `auto/chatgpt/api_key/google/none` 的裁决见 `plan_signs`（`:700`） | `:200` |
| `stream` | `True` | ChatGPT 登录强制流式（`providers.py:331 body` 里 `or plan`） | `:201` |
| `prompt_cache_key` | `True` | 发 session_id 作为 `prompt_cache_key` 与 `session_id` 头 | `:202` |
| `reasoning_effort` | `high` | 每次调用的 effort | `:203` |
| `keep_reasoning_items` | `True` | 保留加密 reasoning item | `:207` |
| `compaction` | `dict(compaction.DEFAULTS)` | 见 §2.10 | `:209` |
| `workdir` | `/app` | bash 的 cwd 与相对路径基准 | `:210` |
| `bash_timeout_s` | `120` | bash 默认超时 | `:211` |
| `cache_keepalive_s` | `240` | Anthropic 缓存保温（见 §2.9） | `:212` |
| `tool_output_max_chars` | `40000` | 工具结果在 transcript 里中段截断 | `:214` |
| `image_max_bytes` | `4000000` | 人类消息附图的冻结上限 | `:215` |
| `status_line` | `True` | 每轮后追加一行状态（模型可见） | `:216` |
| `max_turns` | `1000` | **每次 run/每条用户消息**的循环上限 | `:217` |
| `max_cost_usd` | `None` | 超预算停 | `:218` |
| `request_max_retries` | `4` | HTTP 请求层重试（0-100） | `:225` |
| `stream_max_retries` | `5` | 流层重连（0-100） | `:226` |
| `unbounded_connection_retries` | `True` | 断网可无限等 | `:227` |
| `stream_idle_timeout_ms` | `300000` | 无数据多久算卡死 | `:228` |

**`load_config` 的两条易漏语义**（`agent.py:913-934`）：
1. 文件不存在时**写回** `DEFAULT_CONFIG`（`:918`）。
2. 文件存在但 `not data.get("api_key_env")` 时，`cfg["api_key_env"] = None`（`:931-933`）——**不是**退回默认的
   `OPENAI_API_KEY`。理由写在注释里：哪个 key 变量由地址决定（`providers.key_env`，`providers.py:1914`）。
3. 解析失败时**不改动**现有 `cfg`，只压一条 note：`[harness] config.json is not valid JSON ({exc}); the previous
   settings stay in effect.`（`:927-928`）。
4. 校验点只有两条：`compaction.validate`（`compaction.py:43`）与 `progress_updates` 必须是 bool（`:921`）。

**合并**：`cfg = dict(DEFAULT_CONFIG); cfg.update(data)`（`:929-930`）——用户键覆盖默认，未知键**保留**。

### 2.3 prompt 拼装【P-必须】

三层，按顺序叠加：

1. **`<session dir>/prompt.md`**，读一次（`agent.py:936-948`）。文件不存在时写 `b"You are a coding agent.\n"`。
   读入后做两次文本替换：`{transcript_path}` → `<session dir>/transcript.json`，`{image_part}` → 当前 provider 的
   写法（`"an input_image part"` / `"an image_url part"` / `"an image block"`，见 `providers.py:216,862,1237`
   的 `image_part` 类属性）。
2. **进度块**：`cfg.progress_updates is True` 时追加 `progress.PROMPT`（`progress.py:7-16`，逐字，含
   `## Progress updates` 标题）。
3. **会话创建时**的附加（`session.py:579 create`）：
   - web/桌面（`web=True`）追加 `session.DISPLAY_NOTE`（`session.py:36-42`）；
   - 交互会话追加 `session.INTERACTIVE_NOTE`（`session.py:44-45`）。

`prompt.md` 原文（`prompt.md:1`，1,152 字节）是**模型可见的硬契约**：两段话 + `{transcript_path}`/`{image_part}`
占位符 + "After each turn the framework appends one line ... reply without calling a tool: that reply ends the task"。
改一个字就改模型行为。

**切换 API 会重载 prompt**（`agent.py:950-977` 的 `switch_api` 调 `load_prompt()`）：因为 `{image_part}` 变了。

**首条用户消息前的 `<context>` 块**（`session.py:1077-1101` `context_block`）：由 `session.create` 的调用者
（CLI/web）拼在第一条消息前面，结构为：

```
<context>
<environment>
cwd: … / os: … / shell: … (commands run in bash -lc) / date: YYYY-MM-DD / git repository: …
</environment>
<user_instructions path="…/$FREEHAND_HOME/AGENTS.md">
…（>40000 字符时截断并加 "\n…[truncated; full file: <path>]"）
</user_instructions>
<project_instructions path="…">…</project_instructions>   ← 从仓库根到 cwd 逐级的 AGENTS.md（或回退名）
<skills>
Instructions the person keeps for particular kinds of task, one file each. Read a file when your task matches its description.
- <name>: <description> (<path>)
</skills>
<mcp …>…（mcp.note，本次未覆盖）
</context>
```

- 只列 `model_invocation` 为真的 skill（`session.py:1071`：`disable-model-invocation: true|yes|1` 排除）。
- `project=False`（未信任目录）时**不读**项目 AGENTS.md 与项目 skills（`session.py:1084-1090`）。
- 空项不出现（"Nothing is added for what is not there"，`session.py:1081`）。
- 浮点/日期格式：`os` 行 macOS 用 `platform.mac_ver()[0]`，其余 `"{system} {release}"`（`session.py:1005-1015`）。

**新会话的 `prompt.md` 落盘**在 `session.create`（`session.py:589-591`）：先写 `PROMPT.read_text()`，再按
`web`/`interactive` 追加。**顺序：DISPLAY_NOTE 在前，INTERACTIVE_NOTE 在后。**

### 2.4 工具规格【P-必须】

`tool_specs(user, *, interactive=True)`（`agent.py:281-306`）：

- 基础规格 `_tool_specs(user)`（`:308-331`）：`type: "function"`、`name: "bash"`、`description` 里含
  `f"...as {user}..."`（`user` = `getpass.getuser()`，失败回落 `"the current user"`，`:769-773`）、
  `parameters = {type: object, properties: {command: {type: string}, timeout_s: {type: integer, description:
  "seconds before the command is killed"}}, required: ["command"], additionalProperties: false}`（`:308-331`）。
- **`interactive=True` 时**再追加一个**必填**的 `description` 字符串参数（`:285-305`），文案是一长段
  （"Required: a clear, concise description of what this command does…"）。**该参数是模型可见文本，逐字。**
- `interactive=False`（headless / Harbor）**不含** description 参数（`:283-284`）——这是 0.1.6 的 #795。
- 每次都新建列表：`Agent.tools` 属性（`:785-786`）每次都调 `tool_specs(self.user, interactive=self._interactive)`；
  `tool_specs` 每次重新调 `_tool_specs`（`:283`）再往新列表上 `params["required"].append("description")`（`:304`），
  **所以 `required` 不会在多次调用之间累积**（共享一份 spec 就会越加越长）。

**工具参数校验**（`agent.py:384-395` `invalid_arguments` + `:376` `REQUIRED_ARGS`）：
- `args` 不是对象 → `"{name}: arguments must be a JSON object; nothing was run"`；
- 缺必填字符串 → `"{name}: missing or invalid argument(s) {k}; nothing was run. Received: {json[:500]}"`；
- `bash.timeout_s` 不是 int/float/纯数字字符串 → `"bash: timeout_s must be a number of seconds; nothing was run"`。

`NO_RESULT`（`:377`）与 `UNPAIRED`（`:379-381`）是**冻结字符串/正则**：前者是崩溃补回的 tool 结果文本，后者是
"tool call 没有 result" 的 API 报错识别式（Responses / Messages / Chat 四家措辞）。

### 2.5 循环：`run_turn` 的状态机【P-语义 + P-必须(状态名/文案)】

入口：`run_turn(interactive)`（`agent.py:1869-2070`）。它返回 `(status, summary)`。**status 的取值集合是协议**：

| status | 触发 | 出处 |
|---|---|---|
| `"done"` | headless：模型回复且没调工具 | `:2069` |
| `"replied"` | 交互：同上（`submit` 会把 `done` 改成 `replied`，`:1843-1844`） | `:2069` |
| `"stopped_max_turns"` | `turn - start_turn >= max_turns` | `:1882-1883` |
| `"stopped_max_cost"` | `_budget_stop()` 返回非空 | `:1884-1885, 1907-1908` |
| `"context_full"` | overflow 且强制压缩也不能救 / `context_length_exceeded` 类报错 | `:1923-1929, 1980-1986` |
| `"stopped_usage_limit"` | `code == USAGE_LIMIT_CODE` | `:1977-1979` |
| `"stopped_refusal"` | 分类器拒绝（`handle_refusal` 非 None） | `:1997-2001` |
| `"error"` | 其余 `ModelError` / `NeedLogin` / 连续 3 次空回复 | `:1922, 1930-1938, 2010-2012` |

循环体顺序（**顺序本身是语义**，`agent.py:1880-2069`）：

1. **预算检查**：`m["turn"] - start_turn >= int(cfg["max_turns"] or 10**9)` → `stopped_max_turns`；
   紧跟 `_budget_stop()` → `stopped_max_cost`（`:1882-1885`）。
2. `_check_cancel()`（`:1886`）。
3. `load_transcript_if_edited()`（`:1887`）—— **每轮开头先收编辑**。
4. `_images.capture(self)`（`:1888-1892`）：把本地图片路径冻结成 `freehand-image:<sha>`；变了就 `save_transcript`。
5. `flush_notes()`（`:1893`）把排队的 harness note 变成 provider 记法。
6. 取 inbox：`for text, images in self.take_pending()` 追加用户消息、journal `user{queued:true}`、observe
   `delivered`（`:1894-1900`）。若此刻正在"强制摘要后的回滚态"，消息同时进 `rollback[0]`。
7. `m["turn"] += 1`（`:1901`）—— **turn 在压缩之前自增**。
8. 若 `rollback is None`：记 `before = (self.items, self.edited_pending)`，调 `compact_context()`；成功则
   `rollback = before`（`:1902-1906`）。
9. `_budget_stop()` 再看一次（压缩可能已经花了钱，`:1907-1908`）。
10. 进度提醒：`progress.note()` 非空 → `append_note(note)`、journal `progress_reminder{count}`、`save_transcript`
    （`:1909-1914`）。
11. `observe("model_call", turn=…)`；若压缩启用则 `checkpoint = compaction.usage_checkpoint(self)`（`:1915-1916`）。
12. `resp = call_model()`（`:1918`）；`ModelError` 的恢复分支见 §2.7。`_auth.NeedLogin` → `error`。
13. `self.edited_pending = False`（**API 接受了我们发出去的东西**，`:1990`）。
14. 若 `resp["_steered"]` 非空 → `steered(...)`（`:1991-1992`）。
15. `account(resp)`（`:1993`），`rollback = None`（`:1994`），写 `meta["compaction_usage"]`（`:1995-1996`）。
16. `handle_refusal(resp)`（`:1997-2001`）：拒绝 → 存盘、返回 `stopped_refusal`，**整条响应不保留、不执行、
    不重试、不换模型**（`:1001-1020`）。
17. `new_items, calls, reply = provider.digest(resp, keep_reasoning_items)`（`:2002`）。
18. **空回复重试**（`:2003-2018`）：`not calls and not reply.strip() and resp.status != "incomplete"` 时，
    不追加空 assistant 消息，只保留 `new_items` 里 `role == "user"` 的项（被 steer 进去的人的话），
    `empty_replies += 1`；日志写 `… retrying in 0.2s ({n}/2)`；`n >= 3` → status `error`，summary
    `"the model returned no assistant text or tool calls in 3 consecutive responses; no final answer was received"`。
19. `self.items.extend(new_items)`（`:2023`）；`status == "incomplete"` → 压 note
    `[harness] the model response was cut off: {json.dumps(incomplete_details)}`（`:2024-2025`）。
20. 依次执行 `calls`（`:2030-2056`）：`json.loads(arguments)` 失败 → 结果
    `"{name}: arguments are not valid JSON ({exc})"`；否则 `invalid_arguments`；`name == "bash"` 走 `tool_bash`，
    其它 → `"unknown tool {name}"`；工具抛异常 → `"{name}: the tool call failed ({Class}: {exc})"` 并 journal
    `tool_error`。每次调用的 journal 顺序：`tool_call{tool,args}` → 执行 → `items.append(provider.tool_result(...))`。
21. Copilot 特例：`context_est = last_context_tokens + compaction.estimate(items[response_start:])`（`:2058-2059`）。
22. `load_transcript_if_edited(when="mid-turn")`（`:2060`）—— 本轮 bash 里改过 transcript 就地采用。
23. `flush_notes()`（`:2061`）—— 保证落盘的 transcript.json **正好等于下一次请求**。
24. `status_line` 开启时 `append_note(self.status_line())`（`:2062-2063`）。
25. `save_transcript(); save_meta()`（`:2064-2065`）；`log(status_line()[10:] + " | {n} tool calls | {m} items")`
    —— **注意 `[10:]` 砍掉的是 `"[harness] "` 这 10 个字符**（`:2066`）。
26. 终止判定：`not calls and resp.status != "incomplete"` → 返回 `replied`/`done`（`:2068-2069`）。
    注意**被输出上限截断的回复不算结束**，会给模型再来一次调用。

**`submit` 的外壳**（`agent.py:1825-1855`）：
`sync()` → `reset_cancel()` → `_check_cancel()` → `load_transcript_if_edited(when="between turns")` → `flush_notes()`
→ 追加 user 消息（`provider.user([{input_text}, *images])`）→ journal `user{text, images:n}` → `status="running"`
→ `save_transcript()` → `run_turn(interactive)` → `done` 改 `replied`；`Cancelled`/`KeyboardInterrupt` 时
**先在锁内**调 `interrupted()` 再抛出（`:1845-1849`，注释解释了为什么必须在锁内）；最后
`status = "idle" if status in ("replied","done") else status`、`finish_summary = None if replied/done else summary`、
`save_meta()`。

**`run`（headless，`agent.py:1797-1812`）**：`_session_lock()` → `start()`；首次运行把 `task.md`（缺失则
`"No task given."`）包成一条 user 消息 → `save_transcript()` → `log("start: model=… effort=… api=…")`；
否则 `log("resumed at turn N (M items)")`。跑 `run_turn(interactive=False)` → `finish(status, summary)`。
**退出码：`status in ("error","stopped_usage_limit")` 时 1，否则 0**（`:1812`）。

**`interrupted()`（`agent.py:1857-1867`）**：给每个"开了没关"的 tool call 补一条
`"[interrupted by the user before this finished]"` 结果（provider 侧形状由 `provider.tool_result` 决定），压 note
`"[harness] the user interrupted your previous turn."`，journal `interrupt`，`status = "idle"`、清 cancel、
存 transcript 与 meta。

**`finish`（`agent.py:1770-1778`）**：`meta.status`、`meta.finish_summary`、写 `log/result.md` =
`"# {status}\n\n{summary}\n"`、journal `finish{status, summary[:2000]}`、存 transcript 与 meta、
`log("finished: {status} after {turn} turns, ${cost:.2f}")`（cost 未知时写 `cost unknown`）。

### 2.6 transcript 编辑语义【P-必须】

transcript.json 的形态：`{"items": [ ... ]}`，**也接受裸数组**（`agent.py:1097-1102` `_transcript_items`，
`session.py:644 _transcript_items`）——即模型把整个文件改成 `[ ... ]` 也要能读。

**`load_transcript_if_edited(when=...)`（`agent.py:1035-1073`）**，逐条：

1. 文件不存在 → 直接返回。
2. `sha(raw) == self.transcript_sha` → 没变，返回（哈希是**原始字节**的 sha256，`:339`）。
3. `tail = self.items[self.saved_len:]`（`:1045`）—— **本轮已经追加但还没落盘的部分**。
4. 解析失败 → 压 note `"[harness] transcript.json was edited but could not be loaded ({exc}); the previous
   transcript is used."`，并**把 transcript_sha 设为新字节的哈希**（`:1046-1051`）——避免反复报同一份坏文件。
5. 成功：`old = self.items[:saved_len]`；`trace.edit(turn, when, old, items)`；`self.items = items + tail`；
   `transcript_sha = 新哈希`；`edited_pending = True`；`meta["transcript_edits"] += 1`。
6. note 文本：`"[harness] loaded your edited transcript.json ({before} -> {len(items)} items{kept})."`，其中
   `kept = "; the {len(tail)} items of the current turn were appended after them"`（`:1059-1060`）。
7. 估算：`t0 = context_est or last_context_tokens`；`t1, i0, i1 = estimate_tokens(t0, old, items)`；
   `context_est = t1`（`:1063-1064`）。
8. "看图"判定：`when != "between turns"` 时 `viewed = viewed_images(old, items)`（`:1067`）。
9. journal `transcript_edit{when, items_before, items_after, tail, bytes_before, bytes_after, tokens_before,
   tokens_after_est, images_before, images_after, viewed}` + 同名 observe（`:1067-1073`）。

**`save_transcript(good=True)`（`agent.py:1022-1033`）**：
- 先 `self.items = _images.capture(self)`（把本地图片冻结）；
- `meta["transcript_edit_pending"] = self.edited_pending`；
- `raw = write_json(transcript.json, {"items": items})`，记 `saved_bytes`、`transcript_sha = sha(raw)`、
  `saved_len = len(items)`、`meta["transcript_sha"]`；
- **只有当 `good and not edited_pending`** 才把刚写的文件复制成 `.state/transcript.last_good.json`（`:1030-1032`）。
  即：被 API 接受过、且没有未验证的编辑，才能当"最后可用"。

**"模型看图"的判定**（`agent.py:489-513` `viewed_images`）：
- 用 `_edit_tokens`（`:466-487`）把两份 transcript 拍平为 `("t",文本)` / `("i",图片数据)` / `("u",用户消息自有字段)`
  / `("o",其它自有字段)` 四类 token；
- 新增图片（`after` 里有、`before` 里没有的 `"i"`）非空才算；把图片**换掉**（旧图移除+新图加入）也算；
- 去掉图片 token 后，`after` 的序列必须是 `before` 的子序列，且多出的只能是文本（累计 ≤ `VIEW_LABEL_CHARS = 400`
  字符，`:431`）或 `"u"` 类（用户消息壳）；否则返回 `None`；
- 返回每张新图的 `{"kb":…, "w":…, "h":…}`（`image_size`，`:443-464`，按 PNG/GIF/JPEG 头解析）。
- **`_edit_tokens` 的一条重要等价**：字符串 content 与"单元素 text 块列表"算同一个文本（`:473-477`），
  所以模型把一种写法改成另一种**不算改了上下文**。

**估算公式**（`agent.py:419-427` `estimate_tokens` + `:400-417` `text_size`）：
`text = max(t0 - images_before*1500, 0)`；`estimate = round(text * chars_after/chars_before + images_after*1500)`；
`t0 == 0 or chars_before == 0` 时返回 `None`。`text_size` 统计的是**去掉图片数据后的 JSON 字符数**（图片占
几百 KB base64 但只算 1500 token，"算上下文不能按字节"）。

**跨进程同步 `sync()`（`agent.py:1075-1090`）**：读 `.state/meta.json` 的 `transcript_sha`；与本进程相同就没事；
不同时若磁盘 transcript 的 sha 等于**对方**的 sha，则 `load_state()` 并 `context_est = None`；否则说明有人在
离线改文件，留给 `load_transcript_if_edited` 当"编辑"处理。

**tool pair 修复**（`agent.py:989-999` + provider 的 `pair_calls`）：崩溃后重启时（`start()` 里
`if resumed: self.repair_tool_pairs()`，`:1793-1794`）给没有结果的调用补 `NO_RESULT`，并压 note
`"[harness] {added} tool call(s) had no result because the agent process stopped before they returned; each got an
error result. Re-run them if still needed."`，journal `tool_result_repair`。

### 2.7 错误处理、重试与恢复【P-语义 + P-必须(文案)】

#### 2.7.1 错误分类

| 类型 | 出处 | 含义 |
|---|---|---|
| `ModelError(status, body)` | `agent.py:560-585` | 致命失败；`status == 0` 表示"连不上"（不是服务拒绝）；`code = auth.error_code(body)` |
| `HTTPStatusError(status, body, retry_after)` | `providers.py:150-156` | 服务回了非 2xx |
| `StreamFailure(code, body, retry_after)` | `providers.py:54-69` | HTTP 200 之后流里报错（`response.failed` / `error` 事件） |
| `StreamInterrupted` | `providers.py:71-73` | 流在完成前结束了 |
| `StreamStalled`（TimeoutError 子类） | `providers.py:75-77` | 连接靠 keep-alive 活着但没有任何回复数据 |
| `Cancelled` | `agent.py:691-693` | 人按了停 |
| `SessionBusy` | `agent.py:695-697` | 另一个 Freehand 进程正在跑这个会话 |

#### 2.7.2 三层重试预算

1. **请求层** `_send_request`（`agent.py:1215-1247`），预算 `request_max_retries`（默认 4，`:225`）：
   - `HTTPStatusError`：`status < 500` 或 `code in NON_RETRYABLE_CODES` 或 `compaction.overflow(err)` 或已用完 →
     抛出；否则等 `retry_after if not None else retry_delay(attempt)`，`layer="request"` 退避。
   - 网络类：`not network_error(exc)` → 抛出；`SSLCertVerificationError` → 立刻 `ModelError(0, …)`（不重试）；
     **响应已开始**（`_response_started`）→ `StreamInterrupted`；本机地址被拒（`refused_here`）时最多试
     `LOCAL_REFUSED_TRIES = 3` 次（`:619`）就 `_gave_up(local=True)`；否则 `retry_delay(attempt)`，
     本机地址时 `max_retries=min(limit,2)`。
2. **流/整体层** `call_model`（`agent.py:1307-1400`），预算 `stream_max_retries`（默认 5，`:226`）：
   - JSON 解析失败：最多重来 1 次（`unreadable > 1` 才抛），`ModelError(200, "the API returned a response that could
     not be parsed ({exc})")`。
   - `HTTPStatusError`：401 且 `kind in ("chatgpt","google")` 且还没刷新过 → 强制刷新 token 重来一次（`:1340-1342`）；
     `code in NON_RETRYABLE_CODES` → 抛；**只有** `status in (408,409)`、429 且 `code in ("rate_limit_exceeded",
     "rate_limit_error")`、429/5xx 且带 `retry_after`，才继续重试（`:1345-1349`）。
   - `StreamFailure`：`code in NON_RETRYABLE_CODES` / `image_input_error(body)` / `compaction.overflow` /
     (`edited_pending` 且 `rejects_transcript_edit()`) → 抛；`server_overloaded` / `policy_capacity_unavailable`
     且无 `retry_after` → 抛。`ModelError.status = 429 if code == USAGE_LIMIT_CODE else 200`（`:1361`）。
   - `StreamInterrupted` / 其它网络错：`refused_here` → 立刻 `_gave_up(local=True)`；**连接失败**
     （`connection_failure`：ConnectionError / gaierror / ENETDOWN / ENETUNREACH / EHOSTUNREACH，`:680-684`）
     且 `unbounded_connection_retries` 为真时，**不计入** `limit`，等待
     `min(5.0 * 2**min(n,4), 60.0)`（`CONNECTION_RETRY_DELAY_S = 5.0`，`:79`；指数封顶 4 → 5,10,20,40,60,60…），
     `layer="connection"`。
   - 用尽预算：若最后一次走的是 WebSocket 且没关过 → 打印 `"Falling back from WebSockets to HTTPS transport."`、
     `retries = 0` 再试（`fallback_http`，`:1187-1191`）；否则 `_gave_up(last)` 抛 `ModelError`。
3. **等待时间**：`retry_delay(attempt) = 0.2 * 2**min(attempt,32) * uniform(0.9,1.1)`（`agent.py:676-677`）。
   `_backoff`（`:1170-1185`）：若配置了 `retry_budget_s` 且"已等 + 本次"超预算 → 返回 False（放弃）；
   否则 `log("model call failed ({reason}); retrying in {wait:g}s ({layer} retry {attempt+1})")`、observe
   `retry{reason,status,wait_s,attempt,detail[:2000],layer,max_retries,retry_at,waiting_for_network}`、
   `_sleep(wait)`（可被取消）、累加 `_retry_waited`；`status == 429 or >= 500` 时记
   `meta["throttle_waits"]` / `meta["throttle_wait_s"]`。

**`NON_RETRYABLE_CODES`（`agent.py:82-90`，18 个）** 是冻结集合：`subscription_sharing_usage_limit_exceeded`、
`subscription_sharing_user_not_eligible`、`subscription_sharing_unsupported_capability`、
`subscription_sharing_route_not_supported`、`subscription_sharing_invalid_user`、`chatpass_v2_scope_not_authorized`、
`chatpass_v2_invalid_authorization_context`、`insufficient_quota`、`quota_exceeded`、`usage_limit_reached`、
`billing_hard_limit_reached`、`invalid_api_key`、`authentication_error`、`permission_error`、
`invalid_request_error`、`context_length_exceeded`、`model_not_found`、`content_policy_violation`、`invalid_prompt`。

#### 2.7.3 失败之后的恢复分支顺序（`agent.py:1917-1987`）【P-语义：顺序不可换】

`ModelError` 被抛出后，按**这个顺序**判定，第一条命中就吞掉异常继续循环：

1. `status == 400` 且 body 命中 `\beffort\b|\breasoning_effort\b` → `error`（改对话救不了）。
2. `compaction.overflow(exc)`：`rollback is None` 且 `compact_context(force=True)` 成功 → 记 `rollback`、`continue`；
   否则 `context_full`，summary = `"the context no longer fits the model's window{ of N} tokens (last request: {n:,}
   tokens before this turn)"`。
3. `rollback is not None` 且 `exc.rejects_transcript_edit()` → 把 items/edited_pending 换回压缩前、`context_est`
   重算、journal `transcript_revert{reason:"compaction",…}`、存盘、返回 `error`，summary 前缀
   `"The service rejected the compacted conversation. Restored the original and stopped to avoid repeated summary
   charges. "`。
4. `edited_pending` 且 `rejects_transcript_edit()` 且 `transcript.last_good.json` 存在 → 读回 last_good，
   note `"[harness] the API rejected your edited transcript ({reason}); the last accepted transcript was restored.
   Error: {body[:1500]}"`（`reason` = `"HTTP 400"/"HTTP 422"/"stream validation"`），journal `transcript_revert`，
   `edited_pending = False`，存盘 → `continue`。
5. `status == 400` 且 `UNPAIRED.search(body)` 且 `repair_tool_pairs()` 补了东西 → `continue`。
6. 图片被拒（`status in (400,422)` 且 body 有 `image|vision|multimodal` 或 `image_input_error`，或
   `status == 200` 且 `image_input_error`）且 `provider.strip_images(items)` 删掉了东西 → 压一条 note
   （400/422 时：`"[harness] the API rejected an attached image (HTTP {status}), so every image attached so far was
   removed from your transcript. Inspect such files with bash before viewing them. Error: {body[:1000]}"`）、
   journal `image_strip`、存盘 → `continue`。
7. `status == 400` 且 body 命中 `reasoning|encrypted|thinking|signature|thought` 且 `strip_reasoning(items)` 删了东西
   → note `"[harness] the API rejected earlier reasoning items (HTTP 400), so they were removed from your transcript.
   Error: {body[:1000]}"`、journal `reasoning_strip` → `continue`。
8. `code == USAGE_LIMIT_CODE` → `stopped_usage_limit`，summary
   `"Usage limit reached on your ChatGPT plan (or on Freehand's share of it). Manage usage: {auth.USAGE_URL}"`。
9. `code == "context_length_exceeded"` 或 body 命中
   `context (length|window)|maximum context|prompt is too long|input token count.*exceeds|exceeded the model's
   context size` → `context_full`（同 2 的 summary 文案）。
10. 兜底：`error` + `failure_text(exc)`。

**`rejects_transcript_edit()`（`agent.py:570-585`）** 的三条判据：
- `status == 400` → True（任何 400 都可能是编辑造成的）；
- `status == 422` → 必须是内容结构诊断：`error_detail(body)` 里既要有
  `\b(?:messages|input)(?:\[\d+\]|\.\d+)(?:\.content)?(?=\s|:|$)` 又要有
  `\b(?:missing field|invalid type|unknown variant|unknown field)\b`；
- `status == 200` 且 `code in ("validation_error","invalid_request_error")` → 需
  `"no tool call found for function call output"` 或 `UNPAIRED` 命中（网关把拒绝放在流里）。

#### 2.7.4 `failure_text(err)`：给人/给模型看的句子【P-必须】

`agent.py:1266-1305`。规则：
- `detail = error_detail(exc.body)`（status 0 时直接用 body）；**若 `detail` 不以 `.`/`!`/`?` 结尾且不是以
  `https?://\S+$` 结尾的链接，就补一个 `.`**（`:1273`）。
- `retried = ", still after retrying for {retried_s:.0f}s" if retried_s else ""`。
- 分支（按 status）：
  - `0` → `"No answer from {host}{retried}: {detail}"`
  - `401` + copilot → `"GitHub Copilot sign-in was not accepted. Run `freehand login copilot` to sign in again."`
  - `401` + 没发过 key（`not chatgpt and not env`）→ `"{host} asked for an API key and none was sent (HTTP 401):
    {detail} Name the variable that holds the key for this address with --api-key-env (or \"api_key_env\" in
    config.json)."`
  - `401` 其它 → `"{host} did not accept the ChatGPT sign-in|API key (HTTP 401): {detail} {Run `freehand login`
    to sign in again. | Check the key in $ENV, or save a new one with `freehand login`}"`
  - `402` 或 `code == "insufficient_quota"` → `"{host} says the account has no credit or quota left (HTTP {status}): …"`
  - `403` → `"{host} refused the request (HTTP 403): {detail}"`
  - `404` → `"{host} does not know the model {model!s} or the address (HTTP 404): {detail} Pick another model with
    /model, or check api_base."`
  - `413` → `"The request is too large for {host} (HTTP 413): {detail}"`
  - `429` → `"{host} is limiting requests from this account (HTTP 429){retried}: {detail}"`
  - `>=500` → `"{host} is failing (HTTP {status}){retried}: {detail}"`
  - `200` → `"{host} sent a reply that could not be read{retried}: {detail}"`
  - 其它 → `"{host} answered HTTP {status}: {detail}"`
- **`error_detail` 的取数规则**（`:632-657`）：`json.loads` 后若是 list 取第一个；`{"error": X}` 的 `X` 若是
  dict 依次找 `message` / `detail` / `error_description`，若是 str 走 `_innermost`；`{"detail": str}` 也接受；
  非 JSON 时取 `<title>`（≤200 字符）或剥标签后 400 字符；都没有则 `"no details"`。
  `_innermost`（`:659-674`）：把网关塞在 message 里的整段 JSON 再解一次，只要能拿到更里层的 message 就用它。
- **`image_input_error(body)`**（`:587-595`）：显式 `invalid_request_error` + message 整串匹配
  `could not process (?:the )?image[.!]?`，或 body 命中
  `input_image image_url normalization error|invalid_image(_x)?|invalid image|image data … invalid|valid image|decode`。

#### 2.7.5 连接问题文案 `_connection_problem`

`agent.py:597-617`：`StreamInterrupted` → `"the connection was cut before the reply was finished"`；
`StreamStalled` → `"the service did not answer in time ({exc})"`；超时 → `"the service did not answer in time"`；
`URLError` 的 reason 是 `ConnectionRefusedError` → `"the connection was refused (is the service running at that
address?)"`；`gaierror` → `"the service's address could not be found (DNS); check the network or api_base"`；
其它 `URLError` → `"could not reach the service: {reason}"`；`ConnectionError/HTTPException` →
`"the connection failed ({Type}: {exc})"`。
`_gave_up(local=True)` 的文案（`:1261-1264`）是一整段 `"nothing is listening at {netloc} (the connection was
refused). That address is on this machine: start the server there (a gateway such as LiteLLM, or Ollama), or point
api_base at the right port. Not retried for longer, because waiting does not start a server"`。

#### 2.7.6 读流的中断/卡死判定（`providers.py`）

- `response_timeout(agent) = max(0.001, stream_idle_timeout_ms/1000)`（`providers.py:174-176`）。
- `KEEPALIVE_GRACE = 4`（`:182`）：`stall_timeout = response_timeout * 4`（`:185-187`）——**有心跳的流给 4 倍**；
  心跳指 `data: {"type":"ping"|"keepalive"}`（`_KEEPALIVE_DATA`，`:555`）。
- `_StallWatch`（`:558-624`）在线程里盯着"socket 是否还有非心跳的数据"，超时后 abort socket，让读循环抛
  `StreamStalled`。
- `_post`（`:670-699`）：`Content-Type` 含 `event-stream`，或 body 里 `stream` 为真且 Content-Type 不含 `json`
  → 走流式读；否则读整个 JSON。**3xx → `HTTPStatusError(code, "The API returned a redirect. Configure the final
  API address instead.")`**（`_REDIRECT_ERROR`，`:147`）；其它 `HTTPError` → `HTTPStatusError(code, body,
  _retry_after(headers))`。`_retry_after`（`:158-172`）：先按数字解析，否则按 HTTP 日期算差值，负数归 0，非有限值
  返回 None。

### 2.8 取消（`Agent.cancel` / `_check_cancel` / `_sleep`）【P-语义】

`agent.py:805-849`：
- `_cancel` 是 `threading.Event`，`_cancel_lock` 保护它和 `_proc`/`_abort` 的注册（`:728-731`）。
- `cancel()`（`:819-841`）：置位；若 `_proc` 存在 → `os.killpg(proc.pid, SIGKILL)`；若 `_abort` 存在 → 调它
  （切断还没收到响应头的 socket）；否则若 `_resp` 存在 → 尝试 `resp.fp.raw._sock.shutdown(SHUT_RDWR)`，失败再
  `resp.close()`（**两套机制是不同传输形态的兜底**）。
- `_check_cancel()`（`:843-845`）：置位即抛 `Cancelled`。调用点遍布：循环每步、每次重试前、每次流事件
  （`_on_stream` 首行，`:893-895`）、每个 tool call 前（`:2031`）、每个 tool 后（`:1647`）等。
- `_sleep(seconds)`（`:847-849`）：`_cancel.wait(seconds)` 为真 → 抛 `Cancelled`（**可取消的退避**）。
- `_set_abort`（`:809-817`）：注册中断器时若已取消，**立刻**调它。
- 取消后的收尾见 §2.5 的 `interrupted()`；**取消时 bash 的输出不发给模型**（`tool_bash` 在
  `_check_cancel()` 处抛，`:1647` 的注释写明）。
- `queue_message` / `unqueue` / `take_pending` / `steered`（`:851-891`）：steer 只用于**纯文本**消息；
  有图片排队时不允许后者超车（`:855-859`）；`unqueue` 在"可能已经被 live transport 取走"时返回 False。

### 2.9 计费、成本与缓存保温【P-必须(数字)】

- `PRICING`（`agent.py:102-162`）：每百万 token 四档 `{input, cached_input, cache_write, output}`，部分模型有
  `long` 与 `long_above`。`LONG_CONTEXT_ABOVE = 272_000`（`:101`）；`_rates(inp)`（`:1411-1414`）：
  `pricing_per_token` > `PRICING[base_model(model)]` > `cached_pricing(model)`（`models.json`，`:164-179`）；
  输入 token 超过 `long_above`（缺省 272000）时**整单**用 `long` 档。
- `base_model(model)`（`:181-193`）：去 `@` 后缀、取 `/` 后最后一段、去 `:` 后缀；先查表；否则按族前缀
  `claude- gemini- deepseek- kimi- qwen glm- minimax- grok-` 截取；再否则找最长 `-<key>` 后缀。
- `account(resp)`（`:1416-1465`）：
  `plain = max(inp - cached - written, 0)`；`cost = plain*input + cached*cached_input + written*cache_write(缺省
  input) + out*output`；无费率时若 usage 里有 `cost_usd` 就用它，否则 `cost = 0` 且 `meta["cost_known"] = False`。
  累加 `input_tokens/cached_tokens/cache_write_tokens/output_tokens/reasoning_tokens`，
  `cost_usd = round(…, 6)`。非 keepalive 时另外：`model_calls += 1`；
  `last_context_tokens` = Copilot 的 `_provider_context_tokens`（>0 时）否则 `inp`；`context_est = None`；
  `model_latency_s = round(… + _latency_s, 1)`；journal `model_call{request, model, request_model, [purpose:
  "compaction"], status, input_tokens, cached_tokens, cache_write_tokens, output_tokens, reasoning_tokens,
  cost_usd, latency_s, incomplete}`（`:1440-1465`）。
- `_budget_stop()`（`:1467-1477`）：`max_cost_usd is None` → None；`cost_known` 为假 →
  `"Cannot enforce max_cost_usd={limit}: past spending is unknown. Start a new session with known pricing
  (pricing_per_token) and a remaining budget. Setting prices now cannot recover past costs."`；
  `cost_usd >= limit` → `"max_cost_usd={limit} reached"`。
- **缓存保温**（Anthropic 专属，`agent.py:1671-1740` + `providers.py:1579-1587`）：条件很苛刻，逐条是：
  1. `_wait_command` 里：`cfg.cache_keepalive_s`（默认 240）必须是 `int|float` 且 `0 < v < 300`（`:1673-1675`）；
     `_last_wire` 存在（上一次调用是 `stop_reason == tool_use` 且缓存有命中，`providers.py:1562-1570`）；
     `0 < cached_input < cache_write`（否则不值得，`:1679-1680`）。
  2. 循环上限 `cache_keepalive_max`（缺省 200 次，`:1685`）；每次在 `_cache_t0 + interval` 到期时
     `p.wait(timeout=due)`；醒来后重算"再刷一次的成本 vs 省下的写成本"：`stop_at = cost_usd +
     last_cache_tokens * (write - read)`，`_cache_t0` 距今已 ≥300s 也放弃（`:1686-1705`）。
  3. `_refresh_cache`（`:1707-1739`）：后台线程发 `max_tokens=0` 的非流式请求
     （`providers.py:1579-1587`），带 `_SocketTracker`，随时可被取消或被杀；失败只记 journal
     `cache_keepalive{ok:false,status}`，并在 400/404/422 后本会话关闭保温（`_keepalive_off`）。
  4. 成功：`account({"usage": usage}, keepalive=True)` → journal `cache_keepalive{ok:true, hit, input_tokens,
     cached_tokens, cache_write_tokens, output_tokens, cost_usd}`，累加 `cache_keepalives` /
     `cache_keepalive_cost_usd`；若 `cached < _last_cache_tokens` 或写/输出非 0 → `_last_wire = None`。
  **【P-语义】这些数值与门限都得一样**，否则会出现"实际多花钱/没保住缓存"的差别。

### 2.10 上下文压缩（`runtime/compaction.py` + `agent.py:1483-1584`）

**默认关闭**：`DEFAULTS = {"enabled": False, "threshold_tokens": None, "reserve_tokens": 16384,
"keep_recent_tokens": 20000}`（`compaction.py:13`）。**关着的时候仍会在溢出时兜底**
（`agent.py:1486-1490`：把 `threshold_tokens` 置 None 再算阈值，即"窗口边缘的最后一招"）。

- `validate`（`compaction.py:59-88`）：只允许 `{enabled, threshold_tokens, reserve_tokens, keep_recent_tokens,
  model_overrides}`；`enabled` 必须 bool；token 预算必须 Python int 且 `threshold` 为正、其余非负，上限
  `2**53-1`；`model_overrides` 键必须形如 `provider/model`、值只许三个预算键。
- `settings(cfg)`（`:90-96`）：`{**DEFAULTS, **value}`，再叠加 `model_overrides["{provider}/{model}"]`。
- `threshold(cfg, resolved)`（`:98-105`）：有 `context_window`（int>0）时 `limit = max(1, window - reserve_tokens)`，
  有固定阈值则 `min(fixed, limit)`，否则 `limit`；无窗口时只有 `fixed`。
- `estimate(value)`（`:116-129`）：递归**字符数**（Python `len`，CJK 按 1）求和，图片类型固定 4800，跳过键
  `id/signature/encrypted_content/thought_signature`；结果 `(chars + 3) // 4`。
- `fingerprint`（`:131-132`）：`sha256(json.dumps(value, ensure_ascii=False, sort_keys=True))`。
- `usage_checkpoint(agent)`（`:135-137`）：`{"count": len(items), "prefix": sha(items), "request":
  sha([model, provider.name, prompt, tools])}`；`context_tokens(agent)`（`:140-149`）在基线仍匹配时用
  `baseline.tokens + estimate(items[count:])`，否则 `estimate(prompt) + estimate(tools) + estimate(items)`。
  **这是"真实计费 token 锚点 + 增量估算"的混合。**
- `calls_and_results(item)`（`:151-168`）：同时认 Responses（`function_call`/`function_call_output`）、
  Chat（`role: "tool"` + `tool_calls`）、Messages（`tool_use`/`tool_result` 块）三种形态。
- `user_start(item)`（`:170-173`）：`role == "user"` 且没有 tool 结果，且文本不以 `[harness]` 或 `PREFIX` 开头。
- `prepare(items, keep_tokens)`（`:175-208`）：
  1. 首项若是上一轮的摘要（`PREFIX`…`SUFFIX`）→ `start = 1`、`previous` = 摘要正文。
  2. 线性扫一遍，记录可作切点的下标 `valid`：`i >= start`、**没有 pending 的未应答调用**、不是 tool 结果、
     且（是 user_start 或 是 assistant 且不是"接在 reasoning/function_call/assistant 之后"的延续项）。
  3. **任何未应答调用（`pending` 非空）→ 直接返回 None（不压缩）**（`:192-193`）。
  4. 从尾部向前累加 `estimate` 直到 ≥ `keep_tokens`，得到 `target`。
  5. `candidates = [i for i in valid if start < i <= target]`；空 → None。
  6. `cut = candidates[-1]`；`turn_start` = 区间内最后一个 user_start；若 `cut` 不是 user_start 且
     `turn_start < cut` → `split = True`，history = `items[start:turn_start]`、prefix = `items[turn_start:cut]`、
     kept = `items[cut:]`；否则 history = `items[start:cut]`、kept = `items[cut:]`。
- `serialize(items, provider)`（`:210-241`）：Chat/Anthropic 先转 Responses 形态（**只为摘要提示词**，不改保留项）；
  跳过 `reasoning`；`function_call` → `"[Assistant tool call]: {name}({arguments})"`；
  `function_call_output` → `"[Tool result]: " + output`（>2000 字符截到 2000 并追加
  `"\n[... {n} more characters truncated]"`）；其余 `"[{Role.title()}]: {content}"`（`role` 默认 `"user"`）。
  段落以 `"\n\n"` 连接。
- `prompt(items, provider, previous, split)`（`:244-249`）：
  `"<conversation>\n" + serialize + "\n</conversation>\n\n"`，有 `previous` 时加
  `"<previous-summary>\n…\n</previous-summary>\n\n"`，最后接 `FORMAT`（`:18-30`）或 `SPLIT_FORMAT`（`:32-33`）。
  `SYSTEM`（`:16-17`）是摘要请求的 system prompt。
- `overflow(exc)`（`:251-261`）：body 命中 `rate limit|too many requests|throttl` → **False**（限流不是溢出）；
  否则 `status == 413` 或 `code == "context_length_exceeded"` 或一串正则
  （`context[_ ](length|window)…exceed|limit`、`exceeds…context window`、`maximum context`、`prompt (is) too long`、
  `input token count…exceeds`、`maximum prompt length`、`exceeded model token limit`、`context window exceeds`、
  `reduce the length of the messages`、`exceeds the available context size`、`exceeded the model's context size`）。

**`compact_context(force=False)`（`agent.py:1483-1583`）** 的骨架：
1. `opts = settings(cfg)`；`before = context_tokens(self)`；`limit = threshold(cfg, opts if opts["enabled"] else
   {**opts, "threshold_tokens": None})`；`not force and (limit is None or before <= limit)` → False。
2. `prepared = prepare(items, opts["keep_recent_tokens"])`，None → False。
3. 记下 `original`、`original_cfg`、`last_context`、`context_est`、`original_sha`；
   `reason = "overflow" | "threshold" | "fallback"`；observe `compaction_start{tokens_before, reason}`。
4. 摘要请求：`_summary_request = compaction.SummaryRequest(self)`（`compaction.py:37-60`：把 `cfg`/`items`/`prompt`
   /`tools`/`request_ends` 换成自己的，其它属性**透传**给真 Agent——**取消要能打到同一条流上**）。
   - 顺序：先 `history`（`split=False`），再 `prefix`（`split=True`，前缀加
     `"## Current Task (Early Messages)\n"`，`:1540`）。
   - 每段：`_budget_stop()` 检查（`:1512-1513`）；`request.items = [provider.user([{input_text: prompt}])]`；
     `cap = int(original_cfg.max_output_tokens or 16384)`，有 `context_window` 时
     `cap = min(cap, window - estimate(request.items) - estimate(request.prompt) - 1024)`；`cap < 256` → 抛
     ValueError `"not enough context space to generate a summary"`（`:1516-1522`）。
   - `request.cfg` 去掉 `request_extra` 里会冲突的键（`tools, tool_choice, parallel_tool_calls, messages,
     input, system, instructions, max_tokens, max_completion_tokens, max_output_tokens, response_format, text`，
     `:1523-1529`），并设 `max_output_tokens=cap, mid_turn_steering="off", parallel_tool_calls=True`。
   - `call_model()` → `account(resp)` → 恢复 `last_context_tokens/context_est` → `digest(resp, False)`；
     **拒绝条件**：`status != "completed"` 或 有 tool call 或 回复去掉空白为空 或 `refusal` 或
     `stop_reason == "refusal"` 或 output 里有 refusal 块 → 抛 ValueError
     `"the summary was empty, incomplete, refused, or contained tool calls"`（`:1534-1539`）。
   - `summary = "\n\n".join(parts)`。
5. 失败（`ModelError|NeedLogin|ValueError|OSError`）→ `compaction_event("compaction_failed", error=…)`，返回
   False（**异常正文不进模型上下文**）；`finally` 里恢复 `last_context_tokens/context_est` 并 `save_meta()`。
6. 成功：Anthropic 时 `kept` **先浅拷贝**再 `strip_reasoning`（原件要留给归档与回滚，`:1556-1559`）；
   `replacement = [provider.user([{input_text: PREFIX + summary + SUFFIX}]), *kept]`；
   `not summary or estimate(replacement) >= estimate(original)` → `compaction_failed`，False。
7. **并发编辑优先**：`load_transcript_if_edited()`；`transcript_sha != original_sha` →
   `compaction_failed{error:"the transcript changed while summarizing; kept the edit"}`，False。
8. 归档 `log/outputs/compaction-{turn:04d}-{uuid8}.json`（写 `{"items": original}`）；`trace.edit(turn,
   "compaction", original, replacement)`；`items = replacement`；`request_ends = []`；删 `meta.compaction_usage`；
   `context_est = context_tokens(self)`；`edited_pending = True`；存盘；observe+journal `compaction{tokens_before,
   estimated_tokens_after, old_items, new_items, archive, reason, fallback}`；True。

**摘要注入文本的格式**（`PREFIX`/`SUFFIX`，`compaction.py:14-15`）：`PREFIX + summary + SUFFIX`。
**`PREFIX` 是压缩后识别"首项是摘要"的标记，改一个字就会让下次压缩不认它。**

### 2.11 bash 工具（`agent.py:1586-1740`）【P-必须】

`tool_bash(args, k)` 的每一步（`:1589-1669`）：

1. **等待 snapshot gate**：`tools_gate` 非 None 时循环 `wait(0.2)`，期间 `_check_cancel()`（`:1591-1594`）。
   （给 UI 留的"先拍快照再执行"闸门。）
2. `cmd = str(args["command"] or "")`（`:1595`）。
3. **timeout**：`args.timeout_s` 为 None 时取 `cfg.bash_timeout_s or 120`（`:1596-1598`）；`int(float(x))` 失败 →
   `"bash: timeout_s must be a number of seconds, got {json[:200]}; the command was not run"`；
   越界（`<1` 或 `>86400`）→ `"bash: timeout_s must be between 1 and 86400 seconds, got {n}; the command was not
   run"`（`:1599-1604`）。
4. `cwd = cfg.workdir or "/app"`，`mkdir(parents=True, exist_ok=True)`（`:1605-1606`）。
5. 输出文件 `log/outputs/t{turn:03d}_c{k}.txt`（`out_path`，`:1586-1587`）。
6. 环境：`shellenv.filter_env(os.environ, cfg.shell_environment_policy)` 后**强制** `FREEHAND_SESSION =
   str(self.h)`（`:1608-1610`）。
7. `pre_bash_hook` 返回非空 → 结果 `"bash: blocked by hook: {blocked}"`，**不执行**（`:1611-1614`）。
8. shell 取 `which("bash")` → `which("sh")` → `"bash"`（`:1619`）。
9. 先写 `"$ {cmd}\n"` 到输出文件，再 `Popen([shell, "-lc", cmd], cwd, stdout=文件, stderr=STDOUT,
   stdin=DEVNULL, start_new_session=True, env)`（`:1621-1625`）——**`start_new_session` 让 `killpg` 能杀整组**。
10. 注册 `self._proc` 后若已取消 → 立刻 `killpg(SIGKILL)`（`:1626-1632`）。
11. `_wait_command(p, timeout)`（`:1633`）：`TimeoutExpired` → `killed = True` 并 `killpg`；`KeyboardInterrupt` →
    `killpg` 后**原样抛出**（`:1637-1648`）；`finally` 清 `_proc`。
12. `_check_cancel()`：如果是被 `cancel()` 杀的，**这里就抛**——输出不给模型（`:1668`）。
13. `post_bash_hook(cmd, rc, dur)`（异常吞掉，`:1673-1677`）。
14. 读输出：≤ 4,000,000 字节全读；否则读前 2,000,000 + `\n…[{size-4_000_000} bytes omitted here; full output:
    {outfile}]…\n` + 后 2,000,000（`:1678-1687`）。UTF-8 解码 `errors="replace"`；开头若正好是 `"$ {cmd}\n"` 则剥掉。
15. `meta.bash_calls += 1`；journal `tool_result{tool:"bash", exit_code, killed, duration_s, chars, output}`（`:1690-1693`）。
16. 中段截断：`truncate_middle(text, cfg.tool_output_max_chars or 40000, str(outfile))`（`:1694`）——见下面公式。
17. 尾行：`killed` → `"[killed after {timeout}s timeout]"`，否则 `"[exit {rc}, {dur:.1f}s]"`（`:1695`）。
    返回 `(shown.rstrip("\n") + "\n" if shown.strip() else "") + tail`（`:1696`）——**空输出时不加前导换行**。

**`truncate_middle(text, limit, full_path)`（`agent.py:550-558`）**：
`limit <= 0` 或 `len(text) <= limit` → 原样；否则
`head = limit // 2`，`tail = limit - head`，`removed = len(text) - head - tail`，
`text[:head] + f"\n…[{removed} chars truncated{'; full output: ' + path if path}]…\n" + text[-tail:]`。
**逐字：省略号是 U+2026 两个，方括号内是 `{n} chars truncated; full output: {path}`。**

**环境过滤（`runtime/shellenv.py:16-43`）**：
- `env_policy` 为空/非 dict → 原样继承（`dict(env)`）；
- `inherit`: `none` → 空 + `set`；`core` → 只留 `CORE_ENV`（`shellenv.py:12-14`：HOME/LANG/LC_ALL/LC_CTYPE/LOGNAME/
  PATH/SHELL/TERM/TMPDIR/USER/TZ/FREEHAND_HOME/FREEHAND_SESSION）；`all`（缺省）→ 全继承；
- `ignore_default_excludes` 缺省 **True**（不排除）；显式为 False 时排除 `*KEY* *SECRET* *TOKEN*`；
- 再叠 `exclude`，`include_only`，最后 `set`（值非 None 的 `str()`）。匹配大小写不敏感（`p.upper()` +
  `fnmatchcase`）。

### 2.12 观测面：journal / meta / observe / calltrace【P-必须(字段名)】

- `journal(kind, **fields)`（`agent.py:908-911`）：一行 JSON，`{"ts": round(time.time(), 3), "turn": meta.turn,
  "kind": kind, **fields}` 追加到 `log/journal.jsonl`（`ensure_ascii=False`）。**`ts`/`turn`/`kind` 三个键的
  顺序与命名是前端/导出的契约。**
- 已知 `kind`：`user`（`text, images, queued?, steered?, context_only?`）、`assistant{text}`、`tool_call{tool, args}`、
  `tool_result{...}`、`tool_error`、`tool_result_repair{added}`、`model_call{...}`、
  `model_call{purpose:"compaction"}`、`reasoning{text}`、`transcript_edit{...}`、`transcript_revert{reason?, error}`、
  `compaction_start{tokens_before, reason}`、`compaction{...}`、`compaction_failed{error}`、`image_strip{error}`、
  `reasoning_strip{error}`、`api_switch{model, before, after, items_before, items_after}`、`interrupt`、
  `turn_end{status, summary}`、`finish{status, summary}`、`progress_reminder{count}`、`cache_keepalive{...}`、
  `refusal{details, discarded_blocks}`、`input_transformations{entries}`。
- `observe(kind, **data)`（`:797-803`）：给进程内 observer（显示层）；**observer 抛异常必须被吞掉**
  （`except Exception: pass`，注释："a display problem must never stop the agent"）。
- `meta` 初始键集（`:739-748`）：`turn, t0, status, finish_summary, model_calls, input_tokens, cached_tokens,
  cache_write_tokens, output_tokens, reasoning_tokens, cost_usd, last_context_tokens, model_latency_s,
  throttle_waits, throttle_wait_s, tool_calls, bash_calls, patches, images, restarts, crashes, transcript_edits,
  config_reloads, prompt_reloads, src_hash, transcript_sha, version, cost_known, session_id, auth`。
  `session_id = uuid4().hex`。`save_meta` 追加 `elapsed_s = round(now() - t0, 1)`（`:1092-1095`）。
  `start()` 里 `meta["src_hash"] = src_hash(RUNTIME_DIR)`（`:358-365`：按相对路径排序遍历、跳过 `__pycache__`，
  对**路径+内容**做 sha256）。
- `load_state()`（`:1123-1148`）：meta 不是 dict → `{}`；`turn` 不是 int 或 <0 → `_recover_turn()`（`:1104-1121`：
  扫 `log/outputs/t<n>_c<k>.txt` 与 `journal.jsonl` 里最大的 int `turn`）；`edited_pending` 从
  `meta["transcript_edit_pending"]` 恢复；transcript 解析失败 → 用 `transcript.last_good.json` 且 `transcript_sha=""`；
  `saved_len = len(items)`；**`items` 非空但 meta 里没有 `cost_usd` → `meta["cost_known"] = False`**
  （"Missing spend isn't zero spend"，`:1142-1143`）；返回 `bool(meta or items)`。
- calltrace（`runtime/calltrace.py`）：`blobs.jsonl`（每个不同 JSON 值一次，键是 sha256）+ `requests.jsonl`
  （`kind`: `request`/`response`/`edit`/`summary`/其它）。`request` 行是**增量**形式：
  `{n, kind, ts, turn, frame, key, keep, add, items, sha, bytes, [cache_points]}`，其中 `frame` 是把 item 列表
  挖掉（`HOLE = "<items>"`）后的请求体，`keep` 是"与上一次请求前缀相同的 item 数"，`sha` 是真正要发的字节的
  sha256（`json.dumps(sent)`，`ensure_ascii=True` 缺省）。`response` 行把 `output` 换成一串 blob 哈希（`:110-112`）。
  `edit` 行：`{kind, ts, turn, when, removed, added, after}`（`:117-122`）。
  `Reader.check(n)`（`:180-181`）用 `sha` 校验重建出的请求**逐字节等于发出去的**。
- `_on_stream(kind, data)`（`agent.py:893-906`）：先 `_check_cancel()`；`_compacting` 时**只看不记**；累积
  `response.reasoning_summary_text.delta` 到 `_summary`，在 `response.reasoning_summary_part.done` 时把
  `_summary[:20000]` 压进 `_pending_summaries`（失败尝试的想法不能留在会话里）→ `_send_once` 成功后写
  journal `reasoning{text}`；最后才转给 `stream_listener` 与 `observe("stream", event=kind, data=data)`。

### 2.13 图片（`runtime/imagefiles.py`）【P-必须】

- 冻结格式：`PREFIX = "freehand-image:"`（`:15`）、目录 `image-blobs/`（`:16`）、`MAX_BYTES = 20_000_000`（`:17`）。
  `_store`（`:100-117`）：`folder.mkdir(mode=0o700)`，文件夹是 symlink 就报错；文件以 sha256 命名、临时文件
  + `os.replace` 原子发布；返回 `PREFIX + digest`。
- `capture(agent)`（`:182-192`）：把用户消息（**只有 `role == "user"` 且 content 是 list 的消息**，`:171-174`）
  里的本地路径/`file:` URL 换成快照引用；HTTP(S)/data 等其它 scheme 不动（`freeze` 返回 None，`:183-186`）；
  `image_max_bytes` 与 `MAX_BYTES` 取小。
- `outgoing(agent, provider)`（`:194-212`）：请求前把 `freehand-image:<sha>` 展开成 `data:<mime>;base64,…`
  （Anthropic 是 `image.url` 形式）；校验 digest 正则 `[0-9a-f]{64}`、目录/文件非 symlink、内容 sha 仍等于 digest。
- `local_data`（`:83-98`）：`file:` URL（只接受空 host 或 localhost，路径必须以 `/` 开头）、NUL 字节拒绝、
  解析后路径**必须在** `workdir` / 系统 temp / `/tmp` / (`home/images` 且非 symlink) 之内，
  否则 `"image is outside the working, attachment and temporary directories."`。
- `_read`（`:71-81`）：不存在/非普通文件 → `"image does not exist or is not a regular file."`；超限 →
  `"image is too large."`；帧结构不完整（`_looks_complete`：PNG 校验每个 chunk 的 CRC 并要 IDAT+IEND、JPEG 要
  `FFDA` 后有 `FFD9`、GIF 要 `0x2C` 帧 + `00 3B`、WEBP 要 RIFF 长度与 `VP8 `）→
  `"not a supported PNG, JPEG, GIF or WEBP image."`。
- **失败不阻塞**：转换失败时把该 part 换成 `{"type": "input_text"|"text", "text": "[harness] image not sent: " +
  reason}`（`_replace`，`:137-180`），保留原有 `cache_control`。`detail` 只在 `auto|low|high` 时保留。
- `image_mime`（`:20-31`）：按**签名**判型（PNG/JPEG/GIF87a/GIF89a/RIFF+WEBP），不看扩展名。

---

## 3. Providers（`runtime/providers.py`）

### 3.1 provider 接口（`providers.py:1-19` 的 docstring 就是契约）

| 方法 | 语义 |
|---|---|
| `image_part`（类属性） | 这个 API 里"图片"的叫法，用来填 prompt 的 `{image_part}` |
| `user(parts)` | 从 Responses 风格 parts（`input_text`/`input_image`）造一条 user 消息 |
| `note(text)` / `add_note(agent, text)` | harness note / 状态行；`add_note` 决定它落在哪里 |
| `tool_result(call_id, text)` | 一条工具结果 |
| `digest(resp, keep_reasoning)` | `(要追加的 items, tool calls, 回复文本)` |
| `open_calls(items)` | 还没有结果的 call id |
| `pair_calls(items, text)` | 就地给缺结果的调用补结果，返回补了几条 |
| `strip_images(items)` / `strip_reasoning(items)` | 被拒后的降级删除，返回删了几条 |
| `send(agent, token, kind)` | 一次模型调用；返回**归一化响应**或抛异常 |

**归一化响应**（`providers.py:11-17`）的键：`output`（provider 原生输出）、`usage`（Responses 形状：
`input_tokens` 含 cached、`input_tokens_details.{cached_tokens,cache_write_tokens}`、`output_tokens`、
`output_tokens_details.reasoning_tokens`）、`status`（`"completed"` / `"incomplete"`）、`incomplete_details`、
`model`；另外 `_latency_s`（`agent.py:1205` 写入）、`_steered`（仅 WS）、`input_transformations`（仅 Anthropic）、
`refusal`、`stop_reason`（仅 Anthropic）、`_provider_context_tokens` / `_provider_context_window`（仅 Copilot）。
**这套键名是 agent 与 provider 的内部协议。**

另有三个全局：`get(name)`（`:1907-1912`，未知名字抛 `ValueError: unknown provider 'x'; choose one of …`）、
`key_env(cfg, provider)`（`:1914-1923`）、`api_key(env_name)`（`:1925-1937`：env 优先，其次 `auth.json` 里
`freehand login <provider>` 存的，`strip()`）、`request_key(env_name)`（`:1939-1946`：非 ASCII 可打印 →
`NeedLogin("Invalid API key for {env}; check the value for unexpected characters.")`）。

**`key_env` 的裁决**（`:1914-1923`）：配置里写了 `api_key_env` 就**按名字用**；没写时，只有当 `api_base`
（去尾 `/`）**等于** provider 自己的 `api_base` 才用 provider 的默认变量名（`OPENAI_API_KEY` /
`ANTHROPIC_API_KEY` / `COPILOT_GITHUB_TOKEN`），否则返回 `None`（**别家的 key 不发到别家的地址**）。

### 3.2 Responses（`providers.py:211-495`）【P-必须】

**请求体（`body(agent, plan)`，`:309-330`）**——键序就是 python dict 的插入序，**逐字节对账时就是它**：

```
model          = deployment(cfg["model"], cfg["accounts"])      # :1170-1180，网关前缀映射
instructions   = agent.prompt
input          = sendable(imagefiles.outgoing(agent, "openai-responses"))
                 ↓ 其中 type ∈ UNSENT_ID = ("message","reasoning","function_call") 的 item 去掉 "id"（:299-302）
tools          = agent.tools
parallel_tool_calls = bool(cfg.get("parallel_tool_calls", True))
reasoning      = {"effort": cfg.reasoning_effort or "medium"}   # reasoning_summary 有值时再塞 "summary"
store          = False
include        = ["reasoning.encrypted_content"]
stream         = bool(cfg.get("stream", True)) or plan         # ChatGPT 登录强制 true
service_tier   = cfg.service_tier                 （非 None 才出现）
reasoning.summary = cfg.reasoning_summary         （有值才出现）
prompt_cache_key = agent.meta["session_id"]       （cfg.prompt_cache_key 默认 True）
max_output_tokens = int(cfg.max_output_tokens)     （有值且 not plan 才出现；plan 时被拒）
```

**请求头（`send`，`:331-362`）**：`Content-Type: application/json`；有 token 时 `Authorization: Bearer {token}`；
`prompt_cache_key` 为真时 `session_id: str(uuid.UUID(session_id))`（**带连字符的标准 UUID 形式**，meta 里存的是
`uuid4().hex`）。URL = `cfg.api_base.rstrip("/") + "/responses"`。`agent.sending(body, "input")` 在真正发送前
把请求记为 trace 的第 n 条（`:1402-1405`）。

**流式读取 `read_stream`（`:102-129`）**：逐事件；`data == "[DONE]"` 停；JSON 解不开就跳过；
`kind = d["type"] or event or ""`；先 `listener(kind, d)`；
- `response.output_item.done` → 收集 `(output_index, item)`（缺 index 用"当前长度"）；
- `response.completed` / `response.incomplete` → `final = d["response"]`，若有收集到 items 就按 index 排序覆盖
  `final["output"]`，**立刻返回**；
- `response.failed` → `StreamFailure(err.code, json.dumps({"error": err}))`；
- `error` → `StreamFailure(d.code or d.error.code, data)`；
- 流结束还没 completed → `StreamInterrupted("the stream ended before response.completed")`。

`check_json_reply(data, complete)`（`:132-145`）：非 dict → `StreamInterrupted("the API returned X instead of a
response object")`；有 `data["error"]` → `StreamFailure`；`complete(data)` 假 → `StreamInterrupted("the API returned
an unfinished response: …")`。Responses 的 `complete` 是 `status in ("completed","incomplete") and isinstance(
output, list)`（`:358-360`）。

**`digest(resp, keep_reasoning)`（`:249-270`）**：
- `reasoning` → 只有在 `keep_reasoning and it.get("encrypted_content")` 时保留，且**只留键**
  `type, id, summary, encrypted_content, content`；
- `message` 且 `role == "user"` → 原样（被 steer 进来的人的话）；
- 其它 `message` → `{"type":"message","role": role or "assistant","id":…,"content":[…]}`，文本累加进 reply；
- `function_call` → 只留 `type, id, call_id, name, arguments`；
- 其它 → 原样；
- `calls` = 每个 `function_call` 的 `{call_id, name, arguments or "{}"}`（**按 output 顺序**）。

**`pair_calls(items, text)`（`:228-245`）**：把缺结果的 `call_id` 补成 `{"type":"function_call_output","call_id":c,
"output":text}`，**插在该调用所在的"call/output 串"末尾**（遇到非 call/output 之前）。

**`strip_images` / `strip_reasoning`（`:275-301`）**：`input_image` part 换成
`{"type":"input_text","text": IMAGE_REMOVED}`（`:207` 的常量：
`"[harness] an attached image was removed because the API rejected it as invalid image data]"`，**注意与
imagefiles 的 "image not sent:" 文案不同**）；reasoning item 直接删。
`sendable`（`:303-307`）**不发送**没有 `encrypted_content` 的 reasoning item（但**留在 transcript 里**）。

**WebSocket steer（`:364-494`）**：仅在 `steerable(agent)` 为真时启用——`cfg.mid_turn_steering` 不为
off、agent 是可输入界面、没被 `_ws_off`、且（`on` 或 `host == api.openai.com` 且 `model` 匹配
`gpt-(?:[6-9]|\d{2,})(?:[.\-]|$)`，`:364-377`）。协议：`{"type":"response.create", …body}`，中途消息发
`{"type":"response.steer","previous_response_id":…,"input":text}`；`response.steer.accepted`/`failed` 维护 pending/accepted；
`response.created` 若 `current` 非 None 是接续（把 accepted 的文本作为 user 消息插进 output，并记进 `_steered`）；
最后把链上各响应合成一条（`output` 全部，取最后一个的 status/usage，前面的 `agent.account(last)`）。**遇到
tool call 就不接续**（`state["open"] = False`），剩下的进程内 inbox 留到下个调用。
失败降级：`HandshakeError` 401/429/≥500 → 抛 `HTTPStatusError`；其它 → `fallback_http` 改用 HTTP SSE。

### 3.3 Chat Completions（`providers.py:849-1154`）【P-必须】

**transcript 形态**：`messages` 列表（不含 system，system 来自 `prompt.md`，`body` 第一项
`{"role":"system","content":agent.prompt}`，`:979`）。

- `user(parts)`（`:858-868`）：全是 `input_text` 时**压成一个字符串**（`content: "..."`）；否则 list，图片 →
  `{"type":"image_url","image_url":{"url": …}}`，其它 → `{"type":"text","text":…}`。
- `note(text)` = `{"role":"user","content":text}`（`:869-870`；Chat 没有 developer/system 可用）。
- `tool_result` = `{"role":"tool","tool_call_id":…,"content":…}`（`:875-876`）。
- `digest`（`:891-899`）：`output` 是单条 assistant message dict；`keep_reasoning=False` 时删
  `reasoning_content/reasoning/reasoning_details`；`calls` 从 `tool_calls[].function.{name,arguments}` 取。
- `strip_images`（`:905-917`）：`image_url|input_image|image` → `{"type":"text","text": IMAGE_REMOVED}`；
  `strip_reasoning`（`:919-926`）：删三个 reasoning 键。
- `tools(specs)`（`:928-931`）：包成 `{"type":"function","function":{name,description,parameters}}`。

**`body(agent)`（`:974-1016`）**：
- `host, raw, slug = _chat_target(api_base, model)`（`:709-714`）。
- `send_reasoning, fill_empty = _chat_sends_reasoning(cfg.send_reasoning 默认 "auto", host, slug, items)`
  （`:716-731`）：
  - `interleaved` = host 命中 `_INTERLEAVED_HOSTS`（deepseek.com、moonshot.ai/cn、kimi.ai/com、bigmodel.cn、
    z.ai、minimax.io/cn、minimaxi.com、aliyuncs.com、qwencloud.com）或 slug 命中 `_INTERLEAVED_RE`
    （deepseek-reasoner/r*/v3.2/v4+/flash、kimi-k2..9、glm-4.5..9/5+、minimax-m2..9、qwen3+、qwq）或
    items 里有 `reasoning_details`；或 host 含 `openrouter.ai`。
  - `fill_empty` = host 是 deepseek/moonshot/kimi/bigmodel/z.ai 或 slug 匹配
    `^(deepseek-(reasoner|r\d|v[4-9])|kimi-k[2-9]|glm-)`。
  - 配置 `send_reasoning` 为 `on/true/always` → `(True, fill_empty)`；`off/false/never` → `(False, False)`；
    `auto` → `(interleaved or openrouter, fill_empty)`。
- 遍历 `normalize_parts(imagefiles.outgoing(agent, "openai-chat"))`：
  - **`normalize_parts`（`:933-972`）** 修的是"模型手改出来的畸形 part"：`input_text`/`output_text` →
    `text`；`image_url`/`input_image`/`image` 归一成 `{"type":"image_url","image_url":{"url":…,"detail"?}}`；
    取不出 URL → `{"type":"text","text":"[harness] image not sent: missing or invalid image URL or source."}`；
    保留 `cache_control`。**transcript 里保留用户的原始写法，只在发送时归一。**
  - `assistant`：`send_reasoning` 假时删掉三个 reasoning 键；**`content` 为空且没有 `tool_calls`（也没有要发的
    reasoning）→ 整条跳过**（"nothing to send (a cut-off reply); most APIs reject it"）；`content is None` →
    `""`；`send_reasoning and fill_empty and tool_calls and 缺 reasoning_content` → 补 `reasoning_content = str(
    m.get("reasoning") or "")`；mistral 家族改 `tool_call.id`（`_mistral_id`，`:801-813`：9 位字母数字或 sha 前缀，
    去重）。
  - `tool`：`content` 是 list 时压成 `_plain`（多数网关只接受字符串）；mistral 家族改 `tool_call_id`。
  - 其它：mistral 家族在 `user` 紧跟在 `tool` 后时**插入** `{"role":"assistant","content":"Done."}`（`:1005-1006`）。
- OpenRouter + anthropic 模型：`_chat_mark_anthropic_cache`（`:834-847`）给首尾消息的最后一个 block 打
  `cache_control: {"type":"ephemeral"}`。
- body 键：`model = deployment(...)`、`messages`、`tools`、`stream`；`stream` 时（且没被
  `_no_stream_options` 否掉）加 `stream_options: {"include_usage": True}`；`max_output_tokens` 有值时键名按模型
  分：`max_completion_tokens`（slug 以 `o1/o3/o4/gpt-5/gpt-6` 开头）否则 `max_tokens`；
  然后 `body.update(_chat_effort(cfg.reasoning_effort, host, slug))`；**最后 `body.update(cfg.request_extra or {})`
  ——用户显式字段永远赢**（`:1013-1015`）。

**`_chat_effort`（`:733-799`）是逐家的 effort 字段映射表**（必须逐条一致，否则某些模型会 400）：
openrouter → `{"reasoning":{"effort": eff}}`；`*.mistral.ai` + `deepseek-v4*` → `reasoning_effort`；
deepseek.com 或 slug `deepseek-reasoner|v3.2|v4*` → `{"thinking":{"type":"disabled"}}` 或
`{"thinking":{"type":"enabled"}, ["reasoning_effort": eff]}`（v4/flash 才有 effort）；kimi（host 或 slug `kimi-k2*`/
`kimi-k3*`）→ k3：`reasoning_effort`（off → `{}`）；k2.7 → `thinking enabled`；k2.5/k2.6 → `thinking disabled|enabled`；
glm（bigmodel.cn/z.ai 或 `glm-4.5|4.6|4.7|5*`）→ `glm-5.3+` 永远 `enabled`（off 也给 enabled），`glm-5.2` 且非 off →
enabled+effort，其余 `thinking disabled|enabled`；minimax-m4 只看 effort 是否在 `low/medium/high/xhigh/max`；
minimax：m3.1 → `reasoning_effort`（off→`{}`）、m3 → `thinking disabled|adaptive`、m2.x → `{}`；qwen（aliyuncs /
qwencloud）→ `enable_thinking` bool +（qwen3.8/qwen4 才有 effort）；mistral：`mistral-large-4` → effort（off→`{}`）；
`mistral-medium-26/3` → `reasoning_effort`（off→"none"）；groq + gpt-oss/qwen3 → effort（qwen3 的 off 是 "none"）；
generativelanguage 或 `gemini-2.5/3/4|o1|o3|o4|gpt-5|gpt-6|grok-3-mini|grok-4|qwen3|qwen4` → `reasoning_effort`
（google host 且 off → `{}`）。

**`send`（`:1018-1044`）**：没有 `api_base` → `HTTPStatusError(400, {"error":{"message":"openai-chat needs
api_base, e.g. https://openrouter.ai/api/v1"}})`；OpenRouter 额外发 `x-session-id` 头；URL `{api_base}/
chat/completions`；若 400 且 body 里有 `stream_options` 且确实发了它 → `_no_stream_options = True` 重发一次。
不流式的服务回一条 JSON，走 `from_json` + `check_json_reply`（要求 `choices[0].message` 是 dict 且有
`finish_reason`）。

**`from_json` / `read_stream`（`:1046-1154`）**：
- `from_json` 映射：`content`、`tool_calls`、`reasoning_content`、`reasoning_details`；
  `finish_reason == "length"` → `status: "incomplete"` + `incomplete_details: {"reason":"length"}`；
  `refusal` 字段或 `finish_reason == "content_filter"` → `refusal: {"type":"refusal"}`。
- `usage(u)`（`:1063-1076`）：`prompt_tokens` → `input_tokens`；`prompt_tokens_details.cached_tokens` 或
  `prompt_cache_hit_tokens` → `cached_tokens`；`cache_write_tokens`；`completion_tokens`；`completion_tokens_details.
  reasoning_tokens`；`u["cost"]`（数字）→ `cost_usd`。
- `read_stream`（`:1078-1154`）：SSE 累积；`[DONE]` 停；chunk 里有 `error` → `StreamFailure`；
  `delta.reasoning_content|reasoning` → 首次时先发 `response.reasoning_summary_part.added`，再逐段发
  `response.reasoning_summary_text.delta`；`delta.content` → `response.output_text.delta`；`delta.tool_calls`
  按 `index` 累积 `id`/`name`/`arguments` 并**保留厂商扩展字段**（如 Gemini 的
  `extra_content.google.thought_signature`）；`finish_reason`；**结束时**依次发
  `response.reasoning_summary_part.done`（如有 reasoning）、`response.output_item.done`、`response.completed`；
  **没有 `[DONE]` 且没有 finish_reason → `StreamInterrupted("the stream ended before its final chunk")`**；
  `content = content or ("" if calls else None)`；缺 id 的 tool call 补 `call_{n}`。

### 3.4 Anthropic（`providers.py:1156-1612`）【P-必须】

- 常量：`MAX_TOKENS = 128000`（`:1156`）；`CACHE_BREAKPOINTS = 4`（`:1157`，含顶层自动断点）；
  `SYSTEM_MESSAGES`（`:1159-1160`，支持"对话中 system 消息"的模型名单）；`NO_ADAPTIVE_THINKING`（`:1189-1190`）。
- `claude_name(model)`（`:1163-1167`）：取 `claude-` 起的那段；`deployment(model, accounts)`（`:1170-1180`）：
  `{"gw-": "team-a"}` 把 `gw-gpt-6-astra` 送成 `gw/gpt-6-astra@team-a`。
- `takes_system(model)`（`:1182-1187`）：在名单里，或匹配 `^claude-(?:opus|sonnet|haiku|fable)-(?:[6-9]|\d{2,})`。
- **走官方 `anthropic` SDK**（`:1196-1219`、`:1491`）：`client.beta.messages.stream(**wire)`；
  `follow_redirects=False`；loopback 不走系统代理（`mounts`）；`google=True` 时用 `AnthropicVertex`；
  `max_retries=0`；`timeout=response_timeout(agent)`。
- `user(parts)`（`:1231-1239`）：`input_image` 且是 data URL → `{"type":"image","source":{"type":"base64",
  "media_type":…,"data":…}}`；其余 → `{"type":"text","text": part.text or ""}`。
- `note(text)`（`:1241-1243`）是 `{"role":"user","content":[{"type":"text","text":text}]}`；
  **`add_note`（`:1245-1256`）**：模型吃 system 消息时，上一条是 `role:"system"` 的字符串 → 追加到它（`\n` 连接）；
  上一条是 `user` → 新增 `{"role":"system","content":text}`；否则 → 普通 user note。
- `pair_calls`（`:1258-1277`）：缺的 `tool_use` 在 assistant 之后插一条 user 消息，块为
  `{"type":"tool_result","tool_use_id":…,"content":text,"is_error":True}`。
- `cache_points(ends, messages)`（`:1279-1306`）：给"最近三次请求各自结束的位置"打显式断点，数量受
  `CACHE_BREAKPOINTS - 1 - 已有断点数` 限制；候选消息必须 `role in (user, assistant)`、content 非空 list、
  最后一个块不是 `thinking/redacted_thinking`、不是空 text、且**没有**已有 `cache_control`；取 `min(end-1,
  len-2)` 再向前找。
- `digest`（`:1315-1326`）：`clean_block` 去掉值为 None 的键；`keep_reasoning=False` 时去 `thinking`/`redacted_thinking`；
  calls 从 `tool_use` 块取，`arguments = json.dumps(block["input"])`；**`stop_reason in ("max_tokens","refusal")`
  时每个 call 带 `invalid = "the response was cut off before this call was complete; it was not run"`**（这种调用
  不执行，`agent.py:2061` 取 `call["invalid"]`）；只要 blocks 非空就返回一条 `{"role":"assistant","content":blocks}`。
- `sendable`（`:1365-1392`）：`thinking` 必须有 `signature`，`redacted_thinking` 必须有 `data`，`text` 必须非空；
  过滤后 content 为空的消息**整条丢掉**；content 为空字符串也丢。
- `joined_results`（`:1394-1408`）：连续"只有 tool_result 的 user 消息"在发送时合并成一条；transcript 保持一条一个结果。
- `tools(specs)`（`:1410-1414`）：`{"name","description","input_schema": parameters,"eager_input_streaming": True}`。
- `materialize_images(items, workdir)`（`:1426-1458`）：`valid_image_source` 合格的直接放行；
  否则读 `block["path"]` 的本地文件（`imagefiles.local_data`）转 base64；失败 → `{"type":"text","text":"[harness]
  image not sent: " + reason}`（保留 `cache_control`）。**只在线上做，坏附件不会毒化后续轮次。**
- **`params(agent)`（`:1460-1489`）**：
  ```
  model           = deployment(model, accounts)
  max_tokens      = cfg.max_output_tokens or (64000 if NO_ADAPTIVE_THINKING 命中 else 128000)
  system          = agent.prompt
  messages        = materialize_images(joined_results(sendable(outgoing(items))))
                    ，再按 takes_system 把"孤立的 system 消息"改成 user 文本（:1468-1472）
  tools           = anthropic 形态（Eager input streaming）
  cache_control   = {"type":"ephemeral"}                         ← 顶层自动断点
  thinking        = {"type":"disabled"}                          当 effort ∈ ("none","off") 且非 old
                  | {"type":"adaptive"，有 reasoning_summary 时加 "display":"summarized"}
  output_config   = {"effort": effort}                           （有 thinking 时）
  tool_choice     = {"type":"auto","disable_parallel_tool_use":True}   仅 parallel_tool_calls 为假
  ```
- `usage(data)`（`:1572-1577`）：`input_tokens = input_tokens + cache_read + cache_creation`，
  `input_tokens_details.{cached_tokens: cache_read, cache_write_tokens: cache_creation}`，`reasoning_tokens` 恒 0。
- `send` 的返回（`:1549-1570`）：`status = "incomplete"` iff `stop_reason in ("max_tokens",
  "model_context_window_exceeded")`；`incomplete_details = {"reason": stop, ["stop_details": …]}`；
  `refusal` 仅 `stop_reason == "refusal"`。
- **流结束但 `stop_reason` 缺失 → `StreamInterrupted("the stream ended before message_stop (no stop_reason)")`**
  （`:1543-1546`，读流被截断时 SDK 会拼出没有 stop_reason 的消息，**不能当回复留下**）。
- `relay(agent, event, kinds)`（`:1589-1612`）：Anthropic 事件 → Responses 事件名：
  `content_block_start(thinking)` → `response.reasoning_summary_part.added`；
  `content_block_delta(text_delta)` → `response.output_text.delta{delta}`；
  `content_block_delta(thinking_delta)` → `response.reasoning_summary_text.delta{delta}`；
  `content_block_stop` → `response.reasoning_summary_part.done`（thinking）或 `response.output_item.done`；
  `message_stop` → `response.completed`。**其它事件类型只做 `_check_cancel()`。**

### 3.5 Copilot（`providers.py:1614-1684`）

继承 `Chat`，`name = "copilot"`，`api_base = https://api.githubcopilot.com`，`api_key_env = COPILOT_GITHUB_TOKEN`。
`send`（`:1648-1684`）拒绝 `gateway`、自定义 `api_base`、`auth not in (None,"auto")`、`request_extra`、
`max_output_tokens`（`HTTPStatusError(400, "Copilot uses the official SDK sign-in; custom endpoints, authentication
modes, request_extra and max_output_tokens are not supported.")`）。body 是 `{model, prompt: agent.prompt,
items: imagefiles.outgoing(agent,"copilot"), tools, effort}`。`_provider_context_window` → `meta["copilot_window"]
= {model, limit}` 并 `apply_window(agent)`（`:1626-1642`：`cfg.context_window = min(limit, ceiling)`，ceiling 来自
配置的 `context_window`，且**只对同一 model+window 记 `_applied`**，避免旧测量变成永久上限）。

### 3.6 会话中途换 API：`convert(items, src, dst)`（`providers.py:1686-1905`）

`convert`（`:1897-1903`）：`src == dst` 且是已知 provider → 原样；否则 `to_responses[src]` 再 `from_responses[dst]`；
任一未知 → `None`（调用方据此抛 `ValueError("a session cannot move from {old} to {new}; start a new session with
/new")`，`agent.py:957-958`）。

| 转换 | 规则（必须逐条一致） |
|---|---|
| `to_responses`（`:1797-1836`，来自 Messages） | `system` → developer 消息；assistant 的 `text` → `output_text`，`tool_use` → `function_call{call_id: block.id, name, arguments: json.dumps(input or {})}`（**文本在此之前先单独成 message**）；user 的 `tool_result` → `function_call_output`（文本取 `_plain`），**有图片时再补一条只含图片的 user 消息**；其它块走 `_responses_parts` |
| `to_anthropic`（`:1738-1772`，来自 Responses） | `function_call` → `tool_use`（`input` = `json.loads(arguments)`，非对象或失败 → `{}`）；`function_call_output` → `tool_result`；`reasoning` **跳过**；`developer`/`system` → `{"role":"system","content":_plain}`；user/assistant 走 `_anthropic_parts`；连续 assistant 合并到上一条 |
| `_anthropic_id`（`:1695-1707`） | 合法（`^[a-zA-Z0-9_-]{1,64}$` 且未占用）原样；否则 `re.sub(r"[^a-zA-Z0-9_-]","_",s)[:48].strip("_") or "call"` + `_` + sha256 前 12 位，截到 64 |
| `responses_to_chat`（`:1838-1870`） | `reasoning` 跳过；`function_call` → `tool_calls[]`（同一条 assistant 追加）；`function_call_output` → `role:tool`；developer/system → `chat.note(_plain)`；user → 字符串或 `chat.user(_responses_parts)`；assistant 文本并入上一条 assistant（若它没有 tool_calls） |
| `chat_to_responses`（`:1872-1895`） | system/developer → developer；user 字符串→ `input_text`；assistant 文本 → `output_text` 消息，之后每个 `tool_calls[]` → `function_call`；`role:tool` → `function_call_output` |
| `_anthropic_parts`（`:1716-1736`） / `_responses_parts`（`:1774-1795`） | text/input_text/output_text/refusal 归一；`input_image`/`image_url` 与 `image` 互转；**URL 以 `imagefiles.PREFIX`（`freehand-image:`）开头时保留为 url source**，否则必须是 data URL，否则变成 `_OTHER_URL_IMAGE`（`:1691`：`"[harness] an image that was not inline data was left out when the transcript changed format"`） |

**`switch_api`（`agent.py:950-977`）** 的配套动作：`load_transcript_if_edited(when="between turns")` → `convert` →
`cfg.update(model, provider, **settings)` → 关旧 provider → `provider = get(provider)` → `load_prompt()`（重填
`{image_part}`）→ `request_ends = []`、`_last_wire = None`、`_keepalive_off = False`、`edited_pending = False` →
若原有 items 则压 note（`"[harness] the person switched the model from {prev} to {model}. {transcript_path} was
converted to the {FORMAT_NAMES[provider]} API format; earlier reasoning could not be carried over."`）→ journal
`api_switch` → 存 transcript 与 meta。

### 3.7 `iter_sse`（`providers.py:79-100`）【P-必须】

逐行 `decode("utf-8","replace").rstrip("\r\n")`；空行 → 若有 data 则 yield `(event, "\n".join(data))` 并重置；
以 `:` 开头 → 跳过；`field, _, value = line.partition(":")`，`value` 若以空格开头就去掉一个空格；
`event` 存字段名，`data` 累积。**结尾残留的 data 也会 yield**。**不剥 UTF-8 BOM**（`docs/18` L-36 已登记：
BOM 会让首个字段名变成 `\ufeffevent`/`\ufeffdata` 而被忽略）。

---

## 4. 会话层（`session.py`）

### 4.1 会话目录与 `session.json`【P-必须】

`create(cwd, *, interactive, overrides=None, project=True, worktree=None, web=False)`（`session.py:579-607`）：
- 目录名 `sid = time.strftime("%Y%m%d-%H%M%S") + "-" + uuid4().hex[:6]`，放在 `$FREEHAND_HOME/sessions/`（`:150`）。
- `cwd is None` 时 `project = False`，cwd 取 `$FREEHAND_HOME/workspaces/<sid>`（`:584-587`）。
- 写 `prompt.md`（PROMPT + `DISPLAY_NOTE if web` + `INTERACTIVE_NOTE if interactive`，`:589-591`）。
- 写 `config.json`（`json.dumps(config, indent=1) + "\n"`，`:600`）。
- `config.setdefault("project_instructions", trust(trusted_in) is True if project else False)`（`:597`）——
  **信任决定在会话开始时定死**；`not project` 时 `workdir=cwd`、`project_instructions=False`（`:598-599`）。
- 写 `session.json`：`{"id", "cwd", "project": str(cwd) if project else None, "created":
  time.strftime("%Y-%m-%dT%H:%M:%S%z"), "interactive": interactive}`（`:601-602`）；worktree 时 `project` 改为主仓路径
  并加 `worktree: {branch, base}`（`:603-605`）。

`info(d)`（`session.py:615-642`）派生：`turns`（meta.turn，缺 0）、`updated`（meta 的 mtime，无 meta 时 session.json
的 mtime）、`asked`（`messages.json` 最后一条的 `time`，否则 `updated`）、`has_messages`、`title`（`title` 或
`first_user_text`）、`path`、`meta`。`all_sessions`（`:684-693`）：只列"有 turns 或有 messages"的，按 `asked` 倒序。
`first_user_text`（`:656-671`）：第一条 user 消息的文本，**取 `</context>` 之后**的部分（`rsplit("</context>",1)[-1]`），
取首行，`clip_title` 裁到 80（在 `> limit//2` 的空格处断，否则硬切，末尾 rstrip ` ,;:-` 后加 `…`，`:673-682`）。

### 4.2 `new_config` 的继承矩阵（`session.py:537-576`）【P-必须】

```
settings = load_settings()
gw = settings["gateway"] if (dict 且 api_base 非空) else None
overrides 里显式给了 provider → gw = None
name = route.provider or overrides.provider or settings.provider or "openai-responses"
config = {provider: name, model: DEFAULT_MODELS[name], reasoning_effort: "high",
          workdir: str(cwd), auth: "auto", api_key_env: None, retry_budget_s: None}
if provider 有默认 api_base: config["api_base"] = 它
same = bool(route) or (settings.provider or "openai-responses") == name
config.update({k: v for k, v in settings.items()
               if k in USER_SETTINGS and (same or k not in PROVIDER_SETTINGS)})
config.update(route or {})
if interactive: config.update(max_turns=None, reasoning_summary="auto"); config.setdefault("progress_updates", True)
config["gateway"] = gw; config["connection_id"] = settings.get("active_connection") or "current"
config["model_defaults"] = {k: overrides.get(k, config.get(k))
                            for k in (reasoning_effort, context_window, max_output_tokens, image_max_bytes,
                                      request_extra, service_tier)}
config.update(model_changes(config, model))   # :277-299，按模型改 effort 列表等
config.update(overrides or {})
config.setdefault("context_window", context_window(model) if model else None)
config["reasoning_effort"] = fit_effort(config["reasoning_effort"], model_efforts(config))
config["api_key_env"] = providers.key_env(config, providers.get(config["provider"]))   # 最后才定
```

**`same` 这一条是"为什么新会话有/没有 api_base"的唯一裁决点。**（`docs/18` L-13 已登记 Rust 的复刻位置。）

### 4.3 其它必须知道的约束

- `USER_SETTINGS`（`session.py:46-51`）与 `PROVIDER_SETTINGS`（`:53-54`）**是两个列表，内容随版本变**——
  继承矩阵的输入。
- `DEFAULT_MODEL = "gpt-6.1-sol"`（`:29`）；`DEFAULT_MODELS = {responses: DEFAULT_MODEL, anthropic:
  "claude-opus-5-5", chat: None, copilot: "auto"}`（`:30-31`）。**注意 `agent.py` 的 `DEFAULT_CONFIG.model`
  是 `gpt-6-astra`，而会话默认模型是 `gpt-6-sol` 系列——两个默认值不同，别搞混。**
- 指令文件查找 `project_files(cwd)`（`:983-1001`）：从仓库根（`git_root`，无则 cwd）到 cwd **逐级**找
  `AGENTS.md`，再按 `instruction_fallbacks`（缺省 `["CLAUDE.md"]`，设置里可改；**只接受纯文件名**：无分隔符、
  非隐藏、不含 `\`）找；每层只取命中第一个；返回**由外到内**。
- `git_root`（`:952-959`）跑 `git -c core.fsmonitor=false rev-parse --show-toplevel`，**`core.fsmonitor=false`
  是安全项**（仓库 .git/config 能指定命令）。
- `trust(cwd)`（`:966-972`）：`settings["projects"][project_key(cwd)]`，`"trusted"`/**`"untrusted"`** 映射成
  bool，其它值当"还没问过"（None）；`project_key` 是 git 根或 cwd 的绝对路径（`:961-963`）。
- `skills(cwd, project=True)`（`:1055-1069`）：目录顺序 = `$FREEHAND_HOME/skills`，然后（project 时）git 根与 cwd
  各自的 `.agents/skills` 与 `.freehand/skills`；**同名后者覆盖前者**；只读 `*/SKILL.md` 的 front matter（前 8000
  字符，`:1023-1043` 只认 `key: value`、`>`/`|` 续行、引号，不读其它 YAML）；`name` 缺省用目录名；
  `description` 压空白截 500；`model_invocation` 由 `disable-model-invocation` 决定（`true/yes/1` → False）。

---

## 5. 其余模块（未逐行审查，只给边界）

| 模块 | 边界（读 docstring 与调用关系得出的） | 备注 |
|---|---|---|
| `cli.py` | 交互式会话、headless、子命令（`login`/`models`/`web`/`mcp`/`acp`/`sessions`/…） | 本次未读 |
| `ui.py` / `tui.py` | 终端回放与底部实时区、选择器 | 本次未读 |
| `server.py` / `control.py` | web/桌面 HTTP + SSE；`control.Agent` 包装（驱动 turn、事件）。**`Agent` 的公开方法是唯一接口** | 本次未读 |
| `workbench*.py` / `gitflow.py` / `snapshots.py` / `safepath.py` | 文件、Git、终端、快照、路径安全 | 本次未读 |
| `mcp.py` / `acp*.py` / `hooks.py` | MCP 客户端与 daemon、ACP、生命周期 hooks | 本次未读 |
| `inputs.py` / `usercommands.py` / `attachments.py` | 输入解析、斜杠/技能命令、附件预算 | 本次未读 |
| `export.py` / `stats.py` / `meter.py` / `connections.py` / `daemon.py` / `suggestions.py` / `terminals*.py` / `style.py` / `terminal_theme.py` / `limits.py` / `modelmetadata.py` / `modelicons.py` / `brand.py` / `html_preview.py` | 导出、用量、页脚计量、连接管理、后台守护、建议、PTY、配色、用量限制、模型元数据、图标、品牌、HTML 预览 | 本次未读 |
| `runtime/{copilot,pylaunch,tcp,wsclient}.py`、`integrations/harbor.py`、`copilot_bridge.py` | Copilot 子进程桥、Python helper 启动、TCP、自写 WS、Harbor 适配 | 本次未读 |

**这几块的 parity 风险提示**：`server.py`/`control.py` 的 SSE 事件名与字段、`export.py` 的导出字节、
`workbench.py` 的路由与状态码、`cli.py --help` 的文案，都在**模型不可见但用户可见**的面上，属于【P-必须】的
"接口契约"类，不能按"内部实现"对待。

---

## 6. Parity 要点清单（按"必须逐字"分类）

### 6.1 模型看到的字节（请求体）【P-必须】

- [ ] Responses body 的键与顺序：`model, instructions, input, tools, parallel_tool_calls, reasoning, store,
      include, stream`，其后**按条件** `service_tier` → `reasoning.summary` → `prompt_cache_key` →
      `max_output_tokens`（`providers.py:317-330`）。
- [ ] Responses 请求头 `session_id` 是**带连字符的 UUID**（`providers.py:334-339`）。
- [ ] `UNSENT_ID` 去 id（`providers.py:299-302`）；`sendable` 滤掉无 `encrypted_content` 的 reasoning
      （`:303-307`）。
- [ ] Chat body 的键顺序：`model, messages, tools, stream`，然后 `stream_options`（条件）、`max_*`（条件）、
      effort 字段（`_chat_effort` 的品牌分支）、最后 `request_extra` 覆盖（`providers.py:1008-1015`）。
- [ ] Anthropic `params` 的键与条件（`providers.py:1460-1489`），含 `cache_control.ephemeral` 顶层自动断点、
      `thinking`、`output_config`、`tool_choice`。
- [ ] `tools` 文案：bash 的基础 description（含 `{user}` 替换）、interactive 时追加的 `description` 参数
      （`agent.py:285-306, 308-331`）；`interactive=False` 时不带（`agent.py:283-284`）。
- [ ] prompt 的最终文本 = `prompt.md`（占位符已替换）+ `progress.PROMPT`（条件）+ 会话创建时的
      `DISPLAY_NOTE`/`INTERACTIVE_NOTE`（`agent.py:936-948`，`session.py:36-45, 585-588`）。
- [ ] `status_line` 文本（`agent.py:1759-1768`），含 `:,` 千分位、`${:.2f}`、`{:.1f} min elapsed`、`cost_known`
      缺省时的整段省略。
- [ ] 每轮追加的 harness note 文案：编辑已加载 / 未能加载 / 编辑被拒回滚 / 图片被删 / reasoning 被删 /
      tool 对修复 / 被中断 / API 切换 / 被截断 / 空回复…（§6.2 单列）。
- [ ] `bash` 结果文本：`shown.rstrip("\n") + "\n"`（非空时）+ `[exit {rc}, {dur:.1f}s]` / `[killed after
      {timeout}s timeout]`（`agent.py:1667-1669`）；中段省略 marker（`agent.py:550-558`）。
- [ ] 压缩：`PREFIX + summary + SUFFIX` 的注入形态；`SYSTEM`/`FORMAT`/`SPLIT_FORMAT` 原文；serialize 的三种行前缀
      （`compaction.py:16-33, 210-241`）。

### 6.2 冻结字符串（改一个字就坏）

| 串 | 出处 |
|---|---|
| `NO_RESULT = "[harness] this tool call has no result: the agent process stopped before it returned"` | `agent.py:377` |
| `IMAGE_REMOVED = "[harness] an attached image was removed because the API rejected it as invalid image data]"` | `providers.py:207` |
| `"[harness] image not sent: " + reason` | `imagefiles.py:155`（`_replace` 的异常分支） |
| `"[harness] an image that was not inline data was left out when the transcript changed format"` | `providers.py:1691` |
| `"[interrupted by the user before this finished]"` | `agent.py:1861` |
| `"[harness] the user interrupted your previous turn."` | `agent.py:1862` |
| `"[harness] loaded your edited transcript.json ({before} -> {n} items{kept})."` | `agent.py:1059-1060` |
| `"[harness] transcript.json was edited but could not be loaded ({exc}); the previous transcript is used."` | `agent.py:1047-1048` |
| `"[harness] the API rejected your edited transcript ({reason}); the last accepted transcript was restored. Error: {body}"` | `agent.py:1943-1944` |
| `"[harness] the API rejected an attached image (HTTP {status}), so every image attached so far was removed from your transcript. Inspect such files with bash before viewing them. Error: {body}"` | `agent.py:1961-1963` |
| `"[harness] the API rejected earlier reasoning items (HTTP 400), so they were removed from your transcript. Error: {body}"` | `agent.py:1971-1972` |
| `"[harness] {n} tool call(s) had no result because the agent process stopped before they returned; each got an error result. Re-run them if still needed."` | `agent.py:992-994` |
| `"[harness] the person switched the model from {prev} to {model}. {transcript_path} was converted to the {API} API format; earlier reasoning could not be carried over."` | `agent.py:969-972` |
| `"[harness] the model response was cut off: {json(incomplete_details)}"` | `agent.py:2024-2025` |
| `"[harness] config.json is not valid JSON ({exc}); the previous settings stay in effect."` | `agent.py:926` |
| `"bash: blocked by hook: {blocked}"` / `"bash: timeout_s must be …"` / `"unknown tool {name}"` / `"{name}: arguments are not valid JSON ({exc})"` / `"{name}: arguments must be a JSON object; nothing was run"` / `"{name}: missing or invalid argument(s) {k}; nothing was run. Received: {json[:500]}"` / `"{name}: the tool call failed ({Class}: {exc})"` | `agent.py:384-395, 1610, 1596-1601, 2030-2056` |
| `"[exit {rc}, {dur:.1f}s]"` / `"[killed after {timeout}s timeout]"` | `agent.py:1668` |
| `"the model returned no assistant text or tool calls in 3 consecutive responses; no final answer was received"` | `agent.py:2011-2012` |
| `\n…[{removed} chars truncated; full output: {path}]…\n` | `agent.py:558` |
| `\n…[{n} bytes omitted here; full output: {outfile}]…\n` | `agent.py:1659` |
| `"The service rejected the compacted conversation. Restored the original and stopped to avoid repeated summary charges. "` | `agent.py:1937-1938` |
| `"max_cost_usd={limit} reached"` / `"Cannot enforce max_cost_usd=…past spending is unknown. …"` | `agent.py:1474-1476` |
| `"Usage limit reached on your ChatGPT plan (or on Freehand's share of it). Manage usage: {USAGE_URL}"` | `agent.py:1978-1979` |
| `"the context no longer fits the model's window{ of N} tokens (last request: {n:,} tokens before this turn)"` | `agent.py:1928-1929, 1985-1986` |
| `failure_text` 全表（§2.7.4）与 `_connection_problem` 全表（§2.7.5） | `agent.py:597-617, 1266-1305` |
| `"[harness] the user hasn't heard from you in a while. …"`（progress 提醒） | `progress.py:25-29` |
| `"Falling back from WebSockets to HTTPS transport."` | `agent.py:1189` |

### 6.3 transcript / 文件字节【P-必须】

- [ ] `transcript.json` = `{"items": [...]}`，`indent=1`、`ensure_ascii=False`、末尾 `\n`、`.tmp` 原子替换（`agent.py:350-356, 1026-1027`）。
- [ ] `meta.json`、`config.json`、`session.json` 同用 `write_json`（`agent.py:1095`，`session.py:600-606` 此处是
      `json.dumps(..., indent=1) + "\n"`）。
- [ ] `log/result.md` = `"# {status}\n\n{summary}\n"`。
- [ ] `log/outputs/t{turn:03d}_c{k}.txt` 文件名与首行 `"$ {cmd}\n"`（`agent.py:1586-1587, 1614`）。
- [ ] `journal.jsonl`：`{"ts":…,"turn":…,"kind":…}`，`ensure_ascii=False`，字段名见 §2.12。
- [ ] `harness.log`：`"%H:%M:%S {msg}"`（`agent.py:790-791`）。
- [ ] `compaction-{turn:04d}-{uuid8}.json` 归档文件名与内容 `{"items": original}`（`agent.py:1570-1571`）。
- [ ] `image-blobs/<sha256>`；`freehand-image:` 前缀；`chmod 0700` 目录（`imagefiles.py:15-16, 100-117`）。
- [ ] `calltrace` 的两个文件与行内字段（§2.12 末）——**以及"trace 在会话目录之外"这条安全约束**。

### 6.4 状态机 / 控制流语义【P-语义】

- [ ] `run_turn` 的 26 步顺序（§2.5），尤其：`turn += 1` 在 `compact_context` **之前**；
      `edited_pending = False` 紧跟 `call_model` 成功之后；`rollback` 的生命周期；`status_line` note 在
      `save_transcript` **之前**（`agent.py:2093-2096`）。
- [ ] 恢复分支的 10 条判定顺序（§2.7.3）。
- [ ] 三层重试的预算来源与"什么算一次"（§2.7.2）：请求层 4、流层 5、连接失败**不计入**流层预算。
- [ ] `Local refused` 3 次（`agent.py:619`）；`411`/`429`/`5xx` 的 retry_after 门（`agent.py:1345-1349`）。
- [ ] 空回复 3 次（`agent.py:2010-2012`）；被截断的回复**不结束回合**（`agent.py:2068-2069`）。
- [ ] 压缩 8 步与"并发编辑优先"（§2.10）。
- [ ] bash 17 步（§2.11），尤其 `start_new_session` + `killpg`、`stdin=DEVNULL`、`-lc`。
- [ ] 取消的传播点与 `interrupted()` 的收尾（§2.8、§2.5）。
- [ ] 会话锁是**每个 session dir 一把**、跨进程（`agent.py:1742-1757`，`fcntl.flock(LOCK_EX|LOCK_NB)`；
      `fcntl is None` 时直接 yield）。
- [ ] `switch_api` 的 9 个动作（§3.6 末）。

### 6.5 前端协议面（本次未读，但属【P-必须】）

- `server.py`/`control.py` 的 HTTP 路由与 SSE 事件名/字段（本次未审，需另一轮）。
- `export.py` 的输出字节；`workbench.py` 的路由/状态码；`cli.py` 的 `--help` 文案与子命令集。

---

## 7. 与当前 Rust 实现可能不一致的地方（按源码推断 + 待核对清单）

> **说明**：本轮没有逐行比对 Rust 源码；下面每一条都是**从上游源码读出的"容易做错"的点**，加上 `docs/18`
> 已登记的**有意差异**。抽样核对过的几条（标 ✅）在 Rust 侧找到的是逐字复刻，列出来是为了**留作回归锚点**，
> 不是因为怀疑它错了。

### 7.1 H — 必须先核对（错了会静默毁掉会话或请求）

| # | 上游事实 · 出处 | 为什么要核对 · Rust 落点线索 |
|---|---|---|
| H1 | `run()` 退出码只在 `status in ("error","stopped_usage_limit")` 时为 1（`agent.py:1812`）；`submit()` 把 `done` 改 `replied`、`meta.status` 在 replied/done 时归 `idle`（`:1846-1852`） | 状态名与退出码是 headless `--json`、ACP、server 的公共契约。核对 `freehand-agent/src/turn.rs` 的 `TurnEnd` 变体到字符串的映射、`freehand-cli/src/headless.rs` 的退出码、`acp.rs` 的 stopReason |
| H2 | `load_config` 里 `not data.get("api_key_env")` → `cfg["api_key_env"] = None`（`agent.py:931-933`）——**不是**回落 `OPENAI_API_KEY` | 漏了会让"没写 key 变量的 config"悄悄用上默认变量，把 `OPENAI_API_KEY` 发到别家地址。核对 `freehand-agent`/`freehand-session` 的 config 读取路径与 `providers.key_env`（`providers.py:1914-1923`） |
| H3 | `write_json` 的字节形状：`indent=1`、`ensure_ascii=False`、末尾 `\n`、`.tmp` + `os.replace`（`agent.py:350-356`） | `transcript.json` 是模型直接编辑的文件，**字节形状变了模型看到的就变了**。`docs/18` L-10/L-58 已记录写盘优化（无变化不写）；核对"跳过写"时 `saved_bytes/saved_sha/saved_len/meta.transcript_sha` 仍推进（`agent.py:1026-1033`） |
| H4 | `last_good` 只在 `good and not edited_pending` 时更新（`agent.py:1030-1032`） | 关系到"被 API 拒后回滚`能不能回滚到**正确**的那份。核对 `freehand-session/src/transcript.rs::save_transcript` 与 `good=false` 的调用点（`crash`） |
| H5 | Responses/Chat/Anthropic 请求体的**键顺序与条件字段**（§3.2-§3.4） | 逐字节对账靠它。M：`deployment()` 前缀映射 (`providers.py:1170`)、`UNSENT_ID`、`sendable`、`max_output_tokens` 只在非 plan 时发 (`:327-329`) |
| H6 | `tool_specs(interactive=…)`：**headless 不带 bash 的 `description` 参数**（`agent.py:281-306`, `_interactive` 由 `run_turn(interactive)` 设，`:1871`） | 0.1.6 #795。核对 `freehand-core/src/tools.rs::tool_specs_with` ✅ 与 `Agent._interactive` 等价物在**每轮**是否按 `run_turn(interactive)` 更新（不是创建时定一次） |
| H7 | `PREFIX`/`SUFFIX`/`SYSTEM`/`FORMAT`/`SPLIT_FORMAT` 的逐字文本（`compaction.py:13-34`） | 改 `PREFIX` 会让"首项是摘要"识别失败。核对 `freehand-agent/src/compaction.rs` ✅（前 5 个常量已见逐字复刻） |
| H8 | `truncate_middle`：`head = limit // 2`、`tail = limit - head`、marker 是 `\n…[{removed} chars truncated; full output: {path}]…\n`（`agent.py:550-558`） | 边界 (`limit` 奇数/偶数)、marker 的两个 U+2026。核对 `freehand-agent/src/bash.rs` |
| H9 | bash 4MB 门：`size - 4_000_000` 的省略字节数 + 前后各 2,000,000（`agent.py:1678-1687`） | 差 1 字节就与上游不同。核对 `freehand-agent/src/bash.rs` |
| H10 | `bash` 结果：`(shown.rstrip("\n") + "\n" if shown.strip() else "") + tail`（`agent.py:1669`） | 空输出时**不能**多一个前导换行。核对 `bash.rs` 的最后一段拼装 |

### 7.2 M — 用户可见或恢复路径

| # | 上游事实 | 核对点 |
|---|---|---|
| M1 | `log(status_line()[10:] + " | {n} tool calls | {m} items")`（`agent.py:2066`）——`[10:]` 砍掉的是 `"[harness] "` | `freehand-agent/src/turn.rs:1176-1183` ✅ 已见 `status_line.get(10..)` |
| M2 | `_recover_turn()` 扫 `log/outputs/t(\d+)_c\d+\.txt` 与 `journal.jsonl` 里**最大的 int turn**（`agent.py:1104-1121`） | 崩溃恢复的 turn 号决定后续 `t{turn:03d}` 文件名。核对 `freehand-agent/src/agent.rs` 的恢复路径 |
| M3 | `load_state`：`items` 非空但 meta 无 `cost_usd` → `cost_known = False`；返回 `bool(meta or items)`（`agent.py:1142-1148`） | 影响 `max_cost_usd` 能不能执行（`_budget_stop`，`:1467-1477`） |
| M4 | `interrupted()` 的结果文本与 note（`agent.py:1857-1867`） | 核对 `agent.rs` / `turn.rs` 的 interrupt 收尾 |
| M5 | `viewed_images` 的 400 字符标签预算 + "after 去图后必须是 before 的子序列"（`agent.py:489-513`） | 它决定 journal 里 `viewed` 字段（UI 展示"模型看了图"）。核对 `freehand-core/src/tokens.rs::viewed_images` |
| M6 | `estimate_tokens` 用 Python `round()`（**ties-to-even**，`agent.py:426`） | `tokens.rs:86` 用 `round_ties_even` ✅。另：Rust `(text * a as i64) as f64` 有大数溢出可能（Python 无）——**L 级** |
| M7 | 连接重试延时 `min(5.0 * 2**min(n,4), 60.0)`；`LOCAL_REFUSED_TRIES = 3`；401 刷新只做一次（`agent.py:1355-1360, 619, 1340-1342`） | 核对 `freehand-agent/src/turn.rs` 的 `connection_delay`（`:1235`）、`retryable`（`:1427`）、`server_advises_another_batch`（`:1458`） |
| M8 | `rejects_transcript_edit` 的 422 双正则（`agent.py:570-585`） | `docs/18` L-29 已登记 Rust 用"消费分隔符"的替换写法；核对 `turn.rs:268` 的 `rejects_transcript_edit` |
| M9 | `error_detail` 的取数顺序与 `_innermost` 的网关嵌套解析（`agent.py:632-674`） | 失败文案的 90% 由它决定。核对 `freehand-providers/src/error.rs` |
| M10 | 空回复重试的日志写 `({empty_replies}/2)`（`agent.py:2013-2014`）——**显示 /2，实际阈值是 3** | 看起来像笔误的常量，别被"修正" |
| M11 | 交互会话的 config 默认：`max_turns=None`、`reasoning_summary="auto"`、`progress_updates` 默认 True（`session.py:561-563`） | 核对 `freehand-session/src/config.rs` |
| M12 | `turn += 1` 在 `compact_context` **之前**（`agent.py:1901-1906`） | 顺序反了会让"压缩事件的 turn 号/输出文件名 `compaction-{turn:04d}`"整体偏移 |
| M13 | `status_line` 的 cost 段在 `cost_known=False` 时**整段消失**（连 `" | "` 一起），不是打印 unknown（`agent.py:1761-1762`） | `statusline.rs` ✅ 已见同样注释；`finish()` 的 log 行却是 `"cost unknown"`（`agent.py:1777`）——**两处文案不同，别统一** |
| M14 | `queue_message` 的"有图片排队时不允许纯文本 steer 超车"（`agent.py:851-859`）；`unqueue` 在 steer 可能已取走时返回 False（`:870-880`） | 对应 `docs/18` L-21/L-62 的投递差异区域 |

### 7.3 L — 边角

| # | 上游事实 | 备注 |
|---|---|---|
| L1 | `image_size` 的 `kb = len(b64) * 3 // 4 // 1024`（`agent.py:445`） | 整数除法链 |
| L2 | `_chat_effort` 的二十来条品牌分支（`providers.py:733-799`） | 新增模型名会掉进"通用分支"，要按表逐条测 |
| L3 | `_mistral_id`：`clean[:9]` 或 `(clean+sha)[:9]`，冲突时 `sha256(cand+"x")[:9]`（`providers.py:801-813`） | 换 ID 会让"同一 turn 的 tool_call ↔ tool 结果"对不上 |
| L4 | `_anthropic_id`：`re.sub(...)[:48].strip("_") or "call"` + `_` + sha12，截 64（`providers.py:1695-1707`） | 同上 |
| L5 | `base_model` 的族前缀顺序（`claude-` 在 `gemini-` 之前…，`agent.py:188-193`） | 定价查表 |
| L6 | `iter_sse` 不剥 BOM；结尾残留 data 也会 yield（`providers.py:79-100`） | `docs/18` L-36 已登记 |
| L7 | `response_timeout` 下限 `max(0.001, …)`（`providers.py:176`）；`KEEPALIVE_GRACE = 4`（`:182`） | |
| L8 | `_retry_after` 的负值归 0、非有限值丢弃（`providers.py:158-172`） | |
| L9 | `imagefiles._looks_complete` 的四种格式帧校验（`imagefiles.py:54-69`） | 不完整的截图文件会被拒 |
| L10 | `shellenv.filter_env` 的大小写不敏感 `fnmatchcase(k.upper(), p.upper())`（`shellenv.py:35-38`） | |

### 7.4 `docs/18` 已登记的**有意差异**（不是 bug，但不能遗忘）

这些地方 Rust 与上游**确实不同**，是拍过板的：

| 登记 | 主题 | 与上游的关系 |
|---|---|---|
| L-4 | 一个入口拆成 `run()` / `run_interactive()` | 上游 `run`/`submit` 共用一段；属实现拆分 |
| L-6 | Windows 上加会话锁（上游只有 `fcntl`） | **新增语义** |
| L-8 | Copilot 走子进程桥而非内嵌 SDK | 平台限制 |
| L-10 / L-26 / L-27 / L-57 | `json.dumps` 的浮点写法、`str`/`bool` 的 Python 值语义、`jsonnum` | **字节级**对账的底座 |
| L-21 / L-62 | 忙碌期共享消息走 deferred，晚一轮投递 | **行为差**（内容不丢） |
| L-44 | 负 token 数被夹到 0 | 上游会自然进费率乘法 |
| L-58 | `save_transcript` 无变化不写 | 磁盘字节等价，mtime 不刷新 |
| L-88 / L-89 | `StreamFailure`/`StreamInterrupted` 化成 `ModelError(status=200)` | 上游是两个异常类 |
| L-68 | Web UI 中文与折叠行为 | **有意偏离**上游 0.1.5 的展示逻辑 |

### 7.5 Rust 独有的 opt-in 扩展（必须保证"未开启时与上游逐字节相同"）

- `FREEHAND_EXTRAS_ROUTING`（`freehand-agent/src/failover.rs`）：多路由失败转移——上游没有。"未设环境变量时模块不构造、
  核心客户端逐字节相同"（源码 docstring 如此声明）。
- `FREEHAND_SUBTASKS`（`freehand-agent/src/subtask.rs`）：`subtask` 工具——上游只有 bash。"未设时**不在工具列表里**，
  且模型调 `subtask` 仍然得到 `unknown tool subtask`"（同声明）。
- **这两条是 parity 的"污染面"**：任何新的默认行为都不能因为这两个模块而改变"环境变量未设"的路径。建议在
  第 8 节的核对里加一条：`grep -R "FREEHAND_EXTRAS_ROUTING\|FREEHAND_SUBTASKS" crates/*/src`，确认每个使用点都在
  `env` 门之后。

### 7.6 待核对清单（按优先级排序，可直接当工作单）

1. **H1** 状态名/退出码/`meta.status` 的三处映射（`agent.py:1812, 1850-1851, 1869-2070`）。
2. **H2** `load_config` 的 `api_key_env=None`（`agent.py:931-933`）。
3. **H3/H4** transcript 字节 + `last_good` 条件（`agent.py:350-356, 1022-1033`，`docs/18` L-58）。
4. **H5** 三个 provider 的请求体字段与顺序（`providers.py:309-330, 974-1016, 1460-1489`）。
5. **H6** `tool_specs(interactive)` 与 `_interactive` 的更新时机（`agent.py:281-306, 1871`）。
6. **H7** 压缩常量逐字（`compaction.py:13-34`）。
7. **H8/H9/H10** bash 的截断、4MB 门、返回拼装（`agent.py:550-558, 1678-1696`）。
8. **M2/M3** 崩溃恢复的 turn 号与 `cost_known`（`agent.py:1104-1148`）。
9. **M4/M5** 中断收尾与 `viewed_images`（`agent.py:1857-1867, 489-513`）。
10. **M7/M8/M9** 重试门、422 编辑拒识别、错误文本抽取（`agent.py:570-585, 632-674, 1340-1360`）。
11. **M10/M12/M13** `/2` 的日志、`turn += 1` 的顺序、两处 cost 文案的差异（`agent.py:2013, 1901, 1761 vs 1777`）。
12. **M11** 交互会话的 config 默认（`session.py:561-563`）。
13. **M14** inbox 超车与 `unqueue` 语义（`agent.py:851-891`）。
14. **L1-L10** 逐条（表在 §7.3）。
15. **§7.4 的有意差异**：每次升级上游前复核一遍（它们都带"上游升级时怎么复核"列，见 `docs/18`）。
16. **§7.5 的 opt-in 扩展**：确认未设环境变量时零影响。
17. **下一步**：`server.py`/`control.py` 的 SSE 事件与路由（本轮未审，见 §5）。

---

## 8. 本轮覆盖了什么、还没覆盖什么

**逐段通读（可作为 parity 基准）**：`runtime/agent.py`（全 2,099 行）、`runtime/providers.py`（全 1,946 行）、
`runtime/compaction.py`、`runtime/imagefiles.py`、`runtime/shellenv.py`、`runtime/progress.py`、
`runtime/calltrace.py`、`prompt.md`、`session.py` 的关键段（配置继承/`create`/`context_block`/`info`/指令与技能/
信任）、`runtime/auth.py` 的结构（`Store`/`access_token`/`error_code`/`_NoRedirect`）。

**还没覆盖（下一轮建议按这个顺序）**：
1. `server.py` + `control.py`（web/桌面 HTTP + SSE，用户可见面最大的未审区）
2. `ui.py` + `tui.py` + `cli.py`（终端渲染与交互）
3. `workbench.py` + `gitflow.py` + `snapshots.py` + `safepath.py` + `terminals.py`
4. `mcp.py` + `acp*.py` + `hooks.py` + `inputs.py` + `usercommands.py`
5. `export.py` + `stats.py` + `meter.py` + `connections.py` + `daemon.py` + `limits.py` + `modelmetadata.py`
6. `runtime/{copilot,pylaunch,tcp,wsclient}.py`、`copilot_bridge.py`、`integrations/harbor.py`、`attachments.py`、
   `snippets`/`suggestions.py`/`style.py`/`terminal_theme.py`/`modelicons.py`/`brand.py`/`html_preview.py`

**方法上的缺口**：本轮是"读上游写规范"，没有把每条与 Rust 代码逐行对撞；§7 的候选是**从上游的"易错点"出发**，
不是**从 Rust 的 diff 出发**。如果要做逐行对撞，建议按 §6 的 checklist 用 `tools/parity` 的夹具会话补成
"可执行的断言"。

---

## 9. 附录：符号索引（上游 `file:line` → 一句话 → Rust 落点线索）

| 上游 | 是什么 | Rust 线索 |
|---|---|---|
| `runtime/agent.py:195` `DEFAULT_CONFIG` | 36 键的默认值 + 自述 `_doc` | `freehand-core/src/config.rs`、`freehand-session/src/config.rs` |
| `:281` `tool_specs` / `:308` `_tool_specs` / `:384` `invalid_arguments` | 唯一工具 + 参数校验 | `freehand-core/src/tools.rs` ✅ |
| `:400/419/466/489` `text_size`/`estimate_tokens`/`_edit_tokens`/`viewed_images` | 编辑后的上下文估算与"看图"判定 | `freehand-core/src/tokens.rs` ✅ |
| `:550` `truncate_middle` | 工具输出中段截断 | `freehand-agent/src/bash.rs`（待核 H8） |
| `:560/570/587` `ModelError`/`rejects_transcript_edit`/`image_input_error` | 失败分类与"编辑被拒"识别 | `freehand-agent/src/turn.rs:268`、`freehand-providers/src/error.rs` |
| `:632/659` `error_detail`/`_innermost` | 错误文本抽取 | `freehand-providers/src/error.rs` |
| `:676/680/686` `retry_delay`/`connection_failure`/`network_error` | 重试判定 | `freehand-providers/src/retry.rs`、`turn.rs:1230-1470` |
| `:700` `plan_signs` | 什么时候用 ChatGPT 登录签请求 | `freehand-providers/src/chatgpt.rs`、`send.rs` |
| `:913/936` `load_config`/`load_prompt` | 配置与提示词加载（一次） | `freehand-agent/src/agent.rs:1522`（`load_prompt`） |
| `:950` `switch_api` | 会话中途换 provider | `freehand-agent/src/agent.rs:1325`（`switch_api_in_dir`） |
| `:1001` `handle_refusal` | 分类器拒绝 | `turn.rs:1199`（`refusal_details`） |
| `:1022/1035/1075` `save_transcript`/`load_transcript_if_edited`/`sync` | transcript 生命周期 | `freehand-session/src/transcript.rs`、`turn.rs:2805` |
| `:1123` `load_state` / `:1104` `_recover_turn` | 崩溃恢复 | `freehand-agent/src/agent.rs` |
| `:1170/1215/1307` `_backoff`/`_send_request`/`call_model` | 三层重试 | `turn.rs:1369-1470`、`send_client.rs` |
| `:1266` `failure_text` | 失败文案 | `freehand-agent/src/failure_text.rs` |
| `:1416` `account` / `:1467` `_budget_stop` | 计费与预算 | `turn.rs:2456/2959`、`freehand-core/src/pricing.rs` |
| `:1483` `compact_context` | 压缩编排 | `freehand-agent/src/compaction.rs` |
| `:1589` `tool_bash` / `:1671` `_wait_command` / `:1707` `_refresh_cache` | bash 与缓存保温 | `freehand-agent/src/bash.rs`、`turn.rs:2601-2680` |
| `:1759` `status_line` | 状态行 | `freehand-agent/src/statusline.rs` ✅ |
| `:1797/1814/1825/1857/1869` `run`/`add_user_context`/`submit`/`interrupted`/`run_turn` | 入口与主循环 | `turn.rs:739`、`agent.rs` |
| `providers.py:211` `Responses` / `:849` `Chat` / `:1222` `Anthropic` / `:1614` `Copilot` | 四种 API 形态 | `freehand-providers/src/{responses,chat,anthropic,copilot}.rs`、`send.rs` |
| `providers.py:102` `read_stream` / `:79` `iter_sse` / `:132` `check_json_reply` | Responses 流 | `responses_stream.rs`、`sse.rs`、`transport.rs` |
| `providers.py:1078` `Chat.read_stream` / `:1063` `Chat.usage` | Chat 流与用量映射 | `chat.rs` |
| `providers.py:1460` `Anthropic.params` / `:1279` `cache_points` / `:1589` `relay` | Claude 参数、断点、事件中继 | `anthropic.rs`、`anthropic_cache.rs` |
| `providers.py:1897` `convert` + `:1738/1797/1838/1872` 四个函数 | 跨格式转换 | `freehand-providers/src/convert.rs` |
| `providers.py:1914/1925/1939` `key_env`/`api_key`/`request_key` | key 的裁决与校验 | `send.rs`、`freehand-cli/src/auth.rs` |
| `providers.py:670` `_post` / `:558` `_StallWatch` / `:150` `HTTPStatusError` | 传输与卡死 | `transport.rs`、`error.rs` |
| `compaction.py:43/80/89/113/175/204/236/245` | 压缩的 validate/settings/threshold/estimate/prepare/serialize/prompt/overflow | `freehand-agent/src/compaction.rs` |
| `imagefiles.py:100/182/194/83/137` | 冻结/捕获/展开/本地读/替换 | `freehand-core/src/imagefiles.rs` |
| `shellenv.py:16` `filter_env` | 子进程环境过滤 | `freehand-core`（bash 环境） |
| `progress.py:7/25/34` `PROMPT`/`REMINDER`/`Reminder` | 进度提醒 | `freehand-agent/src/progress.rs` |
| `calltrace.py:38/55/68/117` | trace 目录/断点/写入/编辑 | `freehand-providers/src/calltrace.rs` |
| `session.py:537/579/1077/983/1055/966` | new_config/create/context_block/指令文件/技能/信任 | `freehand-session/src/{config,store,skills,paths}.rs` |
| `prompt.md:1` | 系统提示词原文 | `freehand-core/src/prompt.rs`、`freehand-session` 的会话 prompt |




