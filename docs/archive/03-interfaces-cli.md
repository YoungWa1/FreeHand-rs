# freehand CLI 移植规格（Python argparse → Rust clap）

来源：`E:\Agent\FreeHand\src\freehand\`。
本文所有格式串与行号均取自 `cli.py`（1362 行）、`__init__.py`、`__main__.py`、`hooks.py`、`usercommands.py`、`suggestions.py`、`brand.py`、`stats.py`，并标注了被调用的 `session.py` / `ui.py` / `runtime/*` 锚点。
这是工作笔记，不是文档：能照抄的字面量一律照抄，含空格数。

---

## 0. 阅读结论（先看这段）

- **命令数**：顶层子命令 **15** 个：`login logout status models sessions trace skills mcp acp web stats doctor gc update check`。
  `add / call list remove tools` 不是顶层命令，是 `freehand mcp <action>` 的二级动作（`action ∈ {list, add, remove, tools, call, _daemon}`）。用户清单里的 20 个名字 = 15 顶层 + 5 个 mcp 二级（+1 隐藏 `_daemon`）。
- **没有 `add` 顶层命令**，也没有 `brand`/`stats` 之外的子命令别名。**不存在 `freehand add`**；如需求方坚持，必须显式决定（建议在 Rust 侧报 `unrecognized subcommand`，行为与 Python 一致）。
- **`--help` 由 argparse 自动生成**；本规格给出结构与文案，但不逐字节复制 argparse 的用法行换行——Rust 侧用 clap 的默认版式即可，只需保证「子命令集合、help 文本、默认值显示」三项等价。
- 本文件里的 `<...>` 是占位，`⌐` 标记 Python 格式串。
- 颜色：**这条 CLI 路径上没有任何 ANSI 着色**。`doctor`/`check`/`status` 的 `✓ ✗ !` 是裸字符；只有 headless stderr 的 rich 渲染与 `tui.select` 有颜色（见 §3.6、§4）。

---

## 1. 全局：程序身份、版本、顶层参数

### 1.1 程序名与版本

| 项 | 值 | 出处 |
|---|---|---|
| 程序名 (`prog`) | `freehand` | `cli.py:1002` |
| 包名 | `freehand`；发行名 `DIST = "freehand-ai"` | `cli.py:21` |
| `__version__` | `0.1.4` | `__init__.py:3` |
| `runtime/agent.py:VERSION` | `0.1.4`（必须与上一致） | `agent.py:72` |
| `--version` 输出 | `freehand 0.1.4` + 换行 | `cli.py` |
| 安装源（update 用） | `SOURCE = "git+https://github.com/microsoft/FreeHand"` | `cli.py:22` |
| 仓库检测用模型 | `CHECK_MODEL = "gpt-6.1-sol"` | `cli.py:23` |

Rust 侧建议：`clap` 的 `#[command(name = "freehand", version = "0.1.4", about = ...)]`，version 只保留一处常量；`agent.py:VERSION` 对应的运行时版本放到共享 `const VERSION: &str`。

### 1.2 顶层 description（`--help` 首段）

`cli.py:1002-1003`：
> An agent harness that leaves the decisions to the model. Run without a command for an interactive session in the current directory.

两个句子直接拼在 description 里（用空格连接，非换行）。

### 1.3 顶层选项（全部无短选项，除 `-p`/`-c`）

| 选项 | dest | 类型/取值 | 默认 | 语义 | 行号 |
|---|---|---|---|---|---|
| `--version` | — | flag | — | 打印 `freehand 0.1.4`，exit 0 | — |
| `-p`, `--print` | `task` | `META=TASK`，字符串 | `None` | headless 跑一个任务；`-p -` 从 stdin 读；活动 → stderr，最终 summary → stdout | 1005-1006 |
| `--json` | `json` | flag | `false` | 仅配合 `-p`：stdout 一行一个 JSON 事件，最后 `result` | 1007-1008 |
| `-c`, `--continue` | `cont` | flag | `false` | 继续本目录最近一个会话；配合 `-p` 时 TASK 成为它的下一条消息 | 1009-1010 |
| `--resume` | `resume` | `nargs="?"`, `const=""` | `None` | 按 ID 前缀恢复；不带值时从本目录交互挑一个 | 1011-1012 |
| `--fork`, `--fork-session` | `fork` | flag（两个长名同 dest） | `false` | 配合 `--resume`/`-c`：在副本里继续，原会话不动 | 1013-1014 |
| `--model` | `session_model` | 字符串 | `None` | 本会话模型 | 1015 |
| `--effort` | `session_effort` | `none\|low\|medium\|high\|xhigh\|max` | `None` | 本会话推理强度；`none` 表示关闭 thinking | — |
| `--provider` | `provider` | `openai-responses\|anthropic\|openai-chat\|copilot` | `None` | 模型 API | — |
| `--api-base` | `api_base` | 字符串 | `None` | API base URL | 1021 |
| `--api-key-env` | `api_key_env` | 字符串 | `None` | 持有 key 的环境变量名 | 1022 |

子命令解析器 `sub = parser.add_subparsers(dest="command")`（1023）——**无 `required`**，所以省略子命令 = 交互会话或 `-p`。

注意 `--provider` 顶层与 `models`/`check` 子命令的 `--provider` 同名但为独立解析器；`check` 的三个连接参数用 `default=argparse.SUPPRESS`（1116-1118），即「没传就没有该属性」，Rust 侧用 `Option<T>` 等价。

### 1.4 顶层重建出的运行时配置

`cli.py:1137-1147`：
```
cwd = Path.cwd()
overrides = {model / reasoning_effort / provider / api_base / api_key_env}  # 只放值为真的项
if args.provider == "openai-chat" and not (args.api_base and args.session_model):
    stderr: "--provider openai-chat needs --api-base and --model (for example --api-base
             https://openrouter.ai/api/v1 --model <model id> --api-key-env OPENROUTER_API_KEY)."
    return 2
if args.task is not None: return run_print(...)
return run_interactive(...)
```
默认值来源（`session.py:395-430` `new_config`）：`config.json` 的 settings → gateway 路由 → provider 默认（`openai-responses`）→ overrides；`model` 默认 `gpt-6.1-sol`，anthropic 默认 `claude-opus-5-5`，copilot 默认 `auto`（`session.py:29`）。

### 1.5 参数预处理（两个 Python 特有行为，必须移植）

**(a) 首词当消息** `first_message()`（`cli.py:473-489`）：
扫描 argv，遇到 `--` 停止；遇到以 `-` 开头的参数就跳过（`VALUE_OPTIONS = {"-p","--print","--model","--effort","--provider","--api-base","--api-key-env"}` 跳 2，其余跳 1），`--resume` 额外再看后面一个非 `-` 且非子命令的词；遇到子命令名则停止；遇到第一个非选项、非子命令的词 —— 把它从 argv 中删掉并作为 `args.first`（会话首条消息）。
于是 `freehand "fix the failing test"` ≡ 交互会话 + 首消息。
若同时给了 `-p`：`parser.error("give the task once: after -p, or as '...' without -p")`（1126-1127），argparse 退出码 2。
> 关键：`args.first` 与 `args.task` 互斥。

**(b) `mcp add` 的 `--` 预切分** `parse()`（`cli.py:492-501`）：
若 argv 中存在 `--`、下标 > 0、且 `--` 之前出现过 `mcp`：先按 `argv[:cut]` 正常解析，若 `action == "add"` 则把 `argv[cut+1:]` 原样塞进 `args.argv`。否则普通解析。
（原因：Python < 3.12 的 argparse 在选项之后遇 `--` 会拒绝。）
Rust/clap 侧用 `trailing_var_arg` + `allow_hyphen_values` 或 `raw` 参数实现；**必须保证 `freehand mcp add NAME -- cmd --flag x` 中 `cmd --flag x` 完整落到 `argv`。**

**(c) Windows 早退**（`cli.py:992-1001`）：
`sys.platform == "win32"` 且 argv 不含 `-h/--help/--version` 时，向 stderr 打印 5 行并 `return 2`：
```
Freehand does not run natively on Windows yet (it requires POSIX bash).
Run Freehand inside WSL2 instead:
  1. PowerShell: wsl --install
  2. Inside WSL2: curl -LsSf https://raw.githubusercontent.com/microsoft/FreeHand/main/install.sh | sh
```
> Rust 版是原生 Windows 二进制，这条**不能照搬**。建议：删除该分支，或在 Rust 侧改成检查 `bash` 是否可用的 warning（供决策方确认）。

### 1.6 启动期 settings 校验

`cli.py:1128-1134`：`args.command != "web"` 时先 `session.read_settings()`；抛 `SettingsError` 则 stderr 打印 `str(exc)` 后 `return 2`。
`read_settings` 的错误文案（`session.py:126-149`）：
- `{path} cannot be read ({exc}).`
- `{path} is not valid JSON (line {l}, column {c}: {msg}). Fix it, or move the file away to start from the defaults.`
- `{path} must hold a JSON object ({{...}}), not {type}. Fix it, or move the file away to start from the defaults.`
- `{path}: {compaction 校验错误}`
`web` 例外：浏览器恢复面板必须能在坏 config 下打开。

### 1.7 常量表（`cli.py:25-46`）

`KEY_SERVICES`：service → (label, provider, api_key_env)

| service | label | provider | env |
|---|---|---|---|
| openai | OpenAI | openai-responses | OPENAI_API_KEY |
| anthropic | Anthropic | anthropic | ANTHROPIC_API_KEY |
| openrouter | OpenRouter | openai-chat | OPENROUTER_API_KEY |
| gemini | Google Gemini | openai-chat | GEMINI_API_KEY |
| deepseek | DeepSeek | openai-chat | DEEPSEEK_API_KEY |
| kimi | Moonshot Kimi | openai-chat | MOONSHOT_API_KEY |
| kimi-cn | Moonshot Kimi (CN) | openai-chat | MOONSHOT_API_KEY |
| qwen | Alibaba Qwen | openai-chat | DASHSCOPE_API_KEY |
| qwen-cn | Alibaba Qwen (CN) | openai-chat | DASHSCOPE_API_KEY |
| zai | Z.ai GLM | openai-chat | ZAI_API_KEY |
| zhipu | Zhipu GLM (CN) | openai-chat | ZHIPU_API_KEY |
| minimax | MiniMax | openai-chat | MINIMAX_API_KEY |
| minimax-cn | MiniMax (CN) | openai-chat | MINIMAX_API_KEY |
| xai | xAI | openai-chat | XAI_API_KEY |
| groq | Groq | openai-chat | GROQ_API_KEY |
| mistral | Mistral | openai-chat | MISTRAL_API_KEY |
| bedrock | Amazon Bedrock | anthropic | AWS_BEARER_TOKEN_BEDROCK |
| bedrock-openai | Bedrock (OpenAI API) | openai-chat | AWS_BEARER_TOKEN_BEDROCK |
| azure | Azure OpenAI | openai-responses | AZURE_OPENAI_API_KEY |
| azure-claude | Azure Foundry Claude | anthropic | ANTHROPIC_FOUNDRY_API_KEY |

`session.SERVICES` 共 **23** 项，多带 `api_base` / `model`，例如 `deepseek → https://api.deepseek.com/v1, deepseek-v4-pro`、`opencode-go → https://opencode.ai/inference/go/openai/v1, deepseek-v4.1-flash`；`login <svc>` 会把它们写进默认 provider。另有 `GOOGLE_SERVICES` 2 项（`vertex`、`vertex-claude`），不存 key，只设置项目/地址；`copilot` 走官方 SDK 登录。Rust 需要**同一张表**，两种用途（CLI 的 label/env + session 的 base/model）。

其他字符串常量：`UNTRUSTED_HEADLESS`（`cli.py:43-44`）、`CHECK_TASK`（`cli.py:45-46`）、`PROMPT` = `freehand/prompt.md`（`cli.py:20`）。

---

## 2. 子命令逐条规格

通用约定：
- 解析失败（argparse.error）：stderr 打印 `usage: ...` + `freehand: error: <msg>`，**exit 2**（clap 默认一致）。
- `-h/--help`：stdout，exit 0。
- 下面「stdout」行都是 `print()` 的结果，即每行以 `\n` 结尾；`print()` 不带 `end`。

### 2.1 `login`

```
freehand login [SERVICE] [--key-env NAME] [--default] [--new-account] [--port N] [--no-browser]
```

| 参数 | 类型 | 默认 | 重复 | 说明 | 行号 |
|---|---|---|---|---|---|
| `service`（位置，可选） | enum：`chatgpt` + `copilot` + 全部 KEY_SERVICES + GOOGLE_SERVICES | `chatgpt` | — | `chatgpt` 走浏览器；`copilot` 走官方 SDK；`vertex*` 走 Google Cloud 登录；其余存 API key | — |
| `--key-env NAME` | string | 无 | 否 | 把 key 存到任意变量名下（网关场景） | 1028-1029 |
| `--default` | flag | false | 否 | 设为新会话的 provider | 1030 |
| `--new-account` | flag | false | 否 | 注册另一个 ChatGPT 账号 | 1031 |
| `--port` | int | `auth.DEFAULT_PORT = 1455` | 否 | 本地回调端口（help 里硬写 "default 1455"） | 1032, `auth.py:40` |
| `--no-browser` | flag | false | 否 | 只打印链接不打开浏览器 | — |
| `--allow-plaintext` | flag | false | 否 | copilot：同意把登录信息存文件而非系统钥匙串 | — |
| `--region` / `--resource` / `--deployment` / `--project` | string | 无 | 否 | bedrock/azure/vertex 预设的地址占位 | — |

**行为分支**
1. `key_target(args)`（`cli.py:89-93`）：`--key-env` 优先 → `(name, None, name)`；否则查 `KEY_SERVICES[service]`。命中即走 API-key 路径。
2. API-key 路径 `login_key()`（122-139）：
   - 提示串 `⌐ f"{label} API key (not shown): "`；tty 用 `getpass`，非 tty 读 stdin 第一行（`read_secret`, 81-86）。
   - 空输入 → stderr `No key given; nothing was saved.`，exit **1**；EOF/^C → 打印空行，exit 1。
   - `save_key()`（96-119）写入 `auth.json`（`Store.set_api_key`），并决定是否设为默认：
     `others = store.has_login() or 任一 KEY_SERVICES 的 env 有值`；`current = settings.provider or "openai-responses"`；
     `same_service = current == provider and 除 model 外 extra 全等`；`default || (!same_service && !others)` 时 `set_default_provider`。
   - **stdout（API-key 路径）逐行**：
     ```
     ⌐ f"Saved in {store.path} (only your account can read it). It is used when {name} is not set in the environment."
     ⌐ f'Name it in the settings that use it: "api_key_env": "{name}".'        # 仅 --key-env / provider 为 None 时
     ⌐ f"New sessions use {label}" + (f" (removed the previous provider's {', '.join(dropped)} from {settings_path})." | ".")
     ⌐ f"Use it with `freehand {flags}`, or make it the default: `freehand login {service} --default`."
        # flags = f"--provider {provider}" + (f" --api-base {preset['api_base']} --api-key-env {name}" 若 preset 有 api_base)
        # 仅当「还有别的默认 provider」时（other_default=True）
     ```
     exit 0。
3. ChatGPT 路径 `cmd_login()`（154-181）：
   - `remote_sign_in(port)`（142-151）命中 SSH（`SSH_CONNECTION` / `SSH_TTY`）或容器（`/.dockerenv`、`/run/.containerenv`）→ 向 **stderr** 打印一条中文语义提示（英文原文见 146-150），并令 `--no-browser` 等效。
   - `auth.login(...)`；`AuthError` → stderr `⌐ f"Sign-in failed: {exc}"`，exit 1。
   - stdout：
     ```
     ⌐ f"Signed in with ChatGPT as {email or subject}."
     # 若 acct 无 plan_usage：
     Plan usage was not granted, so Freehand cannot use your ChatGPT plan with this sign-in. Run `freehand login` again and allow it, or use your own API key (`freehand login openai`).
       → 然后 exit 1（不再打印后面两行）
     # 若是该账号首次登录（first）：
     (空行)
     You're using your ChatGPT plan
     Freehand's requests count toward your ChatGPT plan usage. You can cap Freehand's weekly share or check your usage at https://chatgpt.com/settings/usage
     (空行)                                  # 源串以 \n 结尾 + print 的 \n
     ⌐ plan_line() = "Using ChatGPT plan · Manage usage: https://chatgpt.com/settings/usage"
     ```
   - `--default` → `session.set_default_provider("openai-responses")`。exit 0。
   - `auth.login` 内部还会 `notify(...)` 打印两行到 stdout（`auth.py:347`）：
     `Continue with ChatGPT in your browser. If it does not open, visit:` 然后 URL 单独一行。


> **0.1.4 登录分支**：`copilot` 走 `login_copilot`（官方 SDK，先询问是否接受明文存储；非 TTY 需 `--allow-plaintext`）；
> `vertex` / `vertex-claude` 走 `login_google`（只设置项目和地址，token 来自 `gcloud auth application-default login`）；
> `bedrock`/`azure` 用 `--region`/`--resource`/`--deployment` 填充地址占位。

**退出码**：0 成功；1 无 key / 登录失败 / 无 plan_usage。

### 2.2 `logout`

```
freehand logout [SERVICE] [--key-env NAME]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `service` | enum `chatgpt`+KEY_SERVICES | `chatgpt` | 1036 |
| `--key-env NAME` | string | 无 | 1037 |

**stdout**（184-199）：
- API-key 路径：
  `⌐ f"Removed the saved {label} API key."` 或 `⌐ f"No {label} API key is saved."`（`Store.set_api_key(name, None)` 返回是否变更）
- ChatGPT 路径：
  - 无 active 或 无 refresh_token → `Not signed in.`
  - `auth.logout(store)` 返回 true → `Signed out; the refresh token was revoked.`
  - false → `Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in ChatGPT Settings > Security and login > Sign in with ChatGPT.`
**退出码恒 0。**

### 2.3 `status`

```
freehand status
```
无参数。**stdout 逐行**（202-231）：
```
Signed in with ChatGPT as {email or subject}                     # 若已登录
⌐ plan_line()                                                    # 若 acct.plan_usage
Plan usage is not enabled for this sign-in; run `freehand login` again and allow it.
⌐ f"Access token: {'valid for %d min' % (left // 60) if left > 0 else 'expired'} (refreshed automatically)"
                                                                 # left = expires_at - now
Not signed in with ChatGPT (`freehand login`).                   # 否则
⌐ f"API key {name}: {where}"                                     # where ∈ {environment, saved}，environment 优先
No API keys (`freehand login openai`, `freehand login anthropic`, or the environment).   # 一个都没有时
⌐ f"Provider of new sessions: {settings.provider or 'openai-responses'}" + (" (through the gateway in config.json)" 若有 gateway)
⌐ f"Credentials: {store.path}"
```
`names` = `KEY_SERVICES` 的 env 名并集 ∪ `auth.json` 里已存的键（`sorted`）。
**退出码**：`0 if signed_in or found else 1`。

### 2.4 `models`

```
freehand models [--provider P] [--sync] [--catalog-url URL]
```
| 参数 | 类型/取值 | 默认 | 行号 |
|---|---|---|---|
| `--provider` | `openai-responses\|anthropic\|openai-chat\|copilot` | 无 → 用 settings/默认 provider | — |
| `--sync` | flag | false | 1043-1044 |
| `--catalog-url` | string | 无 | 1045 |

**`--sync` 分支**（237-247）：`session.sync_catalog(url=args.catalog_url or None)`
- 异常 → stderr `⌐ f"Could not sync model catalog: {exc}"`，exit 1
- `count > 0` → `⌐ f"Synced {count} model entries into {auth.home()/'models.json'}."`
- `count == 0` → `Catalog sync is disabled (`model_catalog_url` is empty/null) or returned no entries.`
- exit 0

**列表分支**（248-277）：
- provider 名 = `--provider` or settings.provider or `openai-responses`；`mine` = 该 provider 就是 settings 的默认（决定是否用 settings 的 api_base/api_key_env）。
- base 解析顺序：gateway.api_base → (mine ? settings.api_base) → provider 默认。空 → stderr `This provider has no address of its own: set "api_base" in config.json.`，exit 1。
- ChatGPT sign-in 且无 gateway：`auth.list_models(token, base)` + `session.refresh_models(...)`；anthropic 用 `session.refresh_models(key, base, provider)`。
- 无 key 且 base 是 provider 自身地址 → stderr `session.credentials_problem({...})` 或 `⌐ f"Set {env}."`，exit 1。
- 异常 → stderr `⌐ f"Could not list models: {exc}"`，exit 1。
- **stdout 每行**：`⌐ m["slug"]`，若 `name != slug` 则 `⌐ f"{slug}  ({name})"`（两个空格）。
- exit 0。

### 2.5 `sessions`

```
freehand sessions [list|export|rm] [ID] [--all] [--limit N] [-o|--output FILE] [--html] [-y|--yes]
```
| 参数 | 类型/取值 | 默认 | 行号 |
|---|---|---|---|
| `action`（位置1） | `list\|export\|rm` | `list` | 1048 |
| `id`（位置2） | string | 无 | 1049 |
| `--all` | flag | false | 1050 |
| `--limit` | int | `30` | 1051 |
| `-o`, `--output` | string | 无 | 1052 |
| `--html` | flag | false | 1053 |
| `-y`, `--yes` | flag | false | 1054 |

**list**（577-588）：
```
rows = session.all_sessions()
未给 --all 时过滤 r.cwd == str(Path.cwd())
for r in rows[:limit]:
    ⌐ f"{r['id']}  {when}  {model_calls:>4} calls  {input_tokens/1e6:>6.2f}M in  {(title or '(untitled)')[:60]}{where}"
      when  = time.strftime("%Y-%m-%d %H:%M", localtime(r["updated"]))
      where = f"  {r['cwd']}" if --all else ""
空态：rows 为空时 —— 未给 --all → "No sessions here yet."；给了 --all → "No sessions yet."
```
注意 `--limit` 默认 30（不是无限）。`r['title']` 来自 `session.info()`（`session.py:488`，缺省用首条用户文本）。**退出码 0**。

**export**（559-568）：`session.find(id)`（唯一前缀匹配）；没匹配 →
stderr `⌐ f"No single session matches {args.id!r} (see `freehand sessions`)."`，exit 1。
- `html = --html or (output 且 output 以 .html/.htm 结尾)`；`export_html(d)` 或 `session.export_markdown(d)`。
- 有 `--output`：写文件后 `⌐ f"Exported to {output}"`；否则把整个导出文本原样 print（多行，无额外包装）。
- exit 0。

**rm**（569-576）：
- 未给 `-y`：`input(f"⌐ Delete session {d.name} ({session.info(d).get('title') or 'untitled'})? [y/N] ")`，输入 `.lower() != "y"` → exit 1（stdout 无额外行）。
- 删除 `shutil.rmtree(d)` + `shutil.rmtree(calltrace.trace_dir(d), ignore_errors=True)`，然后 `⌐ f"Deleted {d.name}"`，exit 0。
> Rust 侧交互提示写到 stdout 且不带换行（`input` 的 prompt 行为），读完 stdin 一行。

### 2.6 `trace`

```
freehand trace [ID] [--request N] [--verify] [-o|--output FILE]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `id`（位置） | string | 无 → 本目录最近会话 | 1057 |
| `--request` | int | 无 | 1058 |
| `--verify` | flag | false | 1059 |
| `-o`, `--output` | string | 无 | 1060 |

**定位会话**（596-604）：`session.find(id)`；无 id 时 `session.for_cwd(cwd, interactive_only=False)[0]`。
未找到 → stderr：有 id 时 `⌐ f"No single session matches {id!r} (see `freehand sessions`)."`；无 id 时 `No session here yet (pass a session ID).`，exit 1。
无 trace（`Reader.requests` 为空）→ stderr `⌐ f"{d.name} has no call trace: sessions record one from this version of Freehand on."`，exit 1。

**`--request N`**（609-620）：
- N 不在集合 → stderr `⌐ f"No request {N}; this session has 1 to {max}."`，exit 1。
- 输出 `json.dumps(r.body(N), indent=1, ensure_ascii=False) + "\n"`。
- 有 `-o`：写文件 + `⌐ f"Request {N} written to {output}"`，若 `r.check(N)` 为假再追加 `" (it does NOT match the recorded hash)"`；否则写 stdout 原始 JSON（`sys.stdout.write`）。
- exit 0。

**`--verify`**（621-625）：
`⌐ f"{len(requests)-len(bad)} of {len(requests)} requests rebuild exactly as sent"` + （有坏的话）`⌐ f"; these do not: {', '.join(bad)}"`。
exit `1 if bad else 0`。

**默认汇总**（626-645）：
```
⌐ f"{d.name} · {len(r.requests)} requests ({failed} failed) · {edits总数} context edits · trace {size:.1f} MB"
⌐ f"{'#':>4}  {'turn':>4}  {'items':>5}  {'new':>4}  outcome"          # 表头，固定字面量
逐请求：
  （先输出该 turn-1 的 edit 行）
  ⌐ f"      edit ({ev['when']}): {len(ev['removed'])} items removed, {len(ev['added'])} written, {len(ev['after'])} in the transcript after it"
  ⌐ f"{n:>4}  {rec['turn']:>4}  {rec['items']:>5}  {len(rec['add']):>4}  {what}"
    what = ok 时  ⌐ f"ok · {input_tokens:,} in, {output_tokens:,} out"
           失败时  ⌐ f"failed: {status or error_type or 'no answer'}"
           无记录  "no outcome (cut short)"
固定尾行：freehand trace ID --request N prints a request exactly as sent; --verify checks them all.
```
exit 0。

### 2.7 `skills`

```
freehand skills
```
无参数（1062）。`trusted = session.trust(cwd) is True`；`found = session.skills(cwd, project=trusted)`。
**stdout**（648-662）：
```
每个：⌐ f"{s['name']}  {s['description'][:100]}"  然后下一行 ⌐ f"    {s['path']}"   （4 空格缩进）
空：  No skills. A skill is a directory with a SKILL.md that opens with `name:` and `description:`, in:
      然后对每个 session.skill_dirs(cwd, project=trusted) 打印  ⌐ f"  {d}"
未信任时追加一行：This folder is not trusted, so its own skills are left out.
```
exit 0。

### 2.8 `mcp`（父命令 + 6 个二级动作）

```
freehand mcp [ACTION] ...
```
`p = sub.add_parser("mcp", ...)`，`p.set_defaults(func=cmd_mcp)`，`m = p.add_subparsers(dest="action")`（1063-1065）。
`action = args.action or "list"`（673）。**`freehand mcp` 不带动作 = `list`。**

settings 源：`session.read_settings()["mcp_servers"]`；`known = mcp.servers(settings)`（只保留 dict 且含 command 或 url 的项）。

#### 2.8.1 `mcp list`（1066）
无参数。**stdout**（674-681）：
```
每个：⌐ f"{name}  {mcp.describe(spec)}{tag}"      tag = " (persistent)" 若有 persistent
空：  No MCP servers. Add one with `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url URL`.
```
`mcp.describe`（`mcp.py:63-66`）：有 url → url；否则 `command` + 空格 + `args...`。exit 0。

#### 2.8.2 `mcp add`（1067-1076）
```
freehand mcp add NAME [--url URL] [--header NAME=VALUE]... [--env NAME=VALUE]... [--persistent] -- COMMAND [ARGS...]
```
| 参数 | 类型 | 默认 | 重复 | 行号 |
|---|---|---|---|---|
| `server`（位置，metavar NAME） | string | — | 否 | 1068 |
| `--url` | string | 无 | 否 | 1069 |
| `--header` | `NAME=VALUE` | `[]` | **可重复（append）** | 1070-1071 |
| `--env` | `NAME=VALUE` | `[]` | **可重复（append）** | 1072-1073 |
| `--persistent` | flag | false | 否 | 1074-1075 |
| `argv`（位置，`nargs="*"`, metavar COMMAND） | string[] | `[]` | — | 1076 |

校验与文案（682-702）：
- 任一 header/env 不含 `=` → stderr `⌐ f"{bad[0]!r} is not NAME=VALUE."`，exit **2**
- 名字不匹配 `[A-Za-z0-9][A-Za-z0-9_.-]*` → stderr（原文，反引号分段）：
  A server's name is letters, digits, `_`, `.` and `-`.
  exit 2
- `bool(url) == bool(argv)`（都有或都没有）→ stderr `Give either --url URL or, after `--`, the command that starts the server.`，exit 2
- 落盘 spec（696-698）：
  - url：`{"url": ..., "headers": {...} 若有}`
  - command：`{"command": argv[0], "args": argv[1:], "env": {...} 若有, "persistent": true 若 --persistent}`
  `session.save_setting("mcp_servers", {**raw, name: spec})`
- **stdout 两行**：
  ```
  ⌐ f"Added {server}: {mcp.describe(spec)}"
  New sessions are told about it; `freehand mcp tools {server}` checks that it answers.
  ```
- exit 0。

#### 2.8.3 `mcp remove`（1077）
```
freehand mcp remove NAME
```
不在 `raw`（原始 settings dict）→ stderr `⌐ f"No MCP server is called {server!r}."`，exit 1。
`session.save_setting("mcp_servers", 去掉该键)` → stdout `⌐ f"Removed {server}."`，exit 0。

#### 2.8.4 `mcp tools`（1080-1083）
```
freehand mcp tools NAME [TOOL] [--json] [--timeout S]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `server`（位置） | string | — | 1081 |
| `tool`（位置，可选） | string | 无 | 1082 |
| `--json` | flag | false | 1083 |
| `--timeout` | float | `120.0` | 1089-1090（加在 tools 与 call 上） |

`spec = known.get(server)`；不存在 → stderr
`⌐ f"No MCP server is called {server!r}" + (f"; there are: {', '.join(known)}." | "; none is set up (`freehand mcp add`).")`，exit **2**。

**stdout**（733-749）：
- `--json`：`json.dumps(tools, ensure_ascii=False, indent=1)` 单次 print（多行）。
- 指定 tool：`⌐ f"{tool['name']}\n{description.strip()}\n\nInput schema:\n" + json.dumps(inputSchema, ensure_ascii=False, indent=1)`；
  找不到 → stderr `⌐ f"{server} has no tool {tool!r}; it has: {', '.join(names)}."`，exit 1。
- 否则每个工具一行：`⌐ f"{t['name']}  {first[:160]}"`（first = description 去空白后第一行）；
  空 → `⌐ f"{server} offers no tools."`。
- `mcp.McpError` → stderr `⌐ f"{server}: {exc}"`，exit 1。其余 exit 0。

#### 2.8.5 `mcp call`（1084-1090）
```
freehand mcp call NAME TOOL [ARGUMENTS] [--timeout S]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `server` | string | — | 1086 |
| `tool` | string | — | 1087 |
| `arguments`（位置，可选） | string | `"{}"` | 1088 |
| `--timeout` | float | `120.0` | 1089-1090 |

- `arguments == "-"` → 从 stdin 读全部文本（719）。
- JSON 解析失败 → stderr `⌐ f"The arguments are not valid JSON ({exc})."`，exit 2
- 非 object → stderr `The arguments must be a JSON object, e.g. '{"path": "README.md"}'`（原文含反斜杠转义，实为 `The arguments must be a JSON object, e.g. '{"path": "README.md"}'.`，726），exit 2
- 结果：`print(mcp.result_text(result))`（`mcp.py:402-434`：文本 part 直出；image/audio 存 `freehand-mcp-*` 临时目录并输出 `[image (mime) saved to path]`；resource 出 text 或 `[resource uri]`；无内容但有 structuredContent → JSON）。
- exit `1 if result.get("isError") else 0`。

#### 2.8.6 `mcp _daemon`（1078-1079，`help=argparse.SUPPRESS`）
```
freehand mcp _daemon NAME
```
`return mcp.serve_daemon(name, spec)`（`mcp.py:290`，idle 超时后台 stdio 服务）。**必须在 clap 里保留但隐藏**（`hide = true`），否则 persistent 模式失效。

### 2.9 `web`

```
freehand web [--port N] [--no-open] [--background] [--daemon] [--json]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `--port` | int | `0`（任意空闲端口） | 1092 |
| `--no-open` | flag | false | 1093 |
| `--background` | flag | false | 1094-1096 |
| `--daemon` | flag，**SUPPRESS** | false | 1097 |
| `--json` | flag | false | 1098-1099 |

分支（756-793）：
1. `--daemon` → `daemon.serve(Path.cwd())`（125-165）：写 `$FREEHAND_HOME/web.json`（mode 0600）含 `{url, token, pid, build, version, started}`，空闲 `IDLE_S` 秒后退出。
2. `--background` → `daemon.ensure(cwd)`：
   stdout **一行 JSON**：`{"url": ..., "version": ..., "reused": bool, "stale": bool}`（`daemon.py:76-121`；`reused`=复用既有服务，`stale`=旧 build 但正在忙所以保留）；
   `RuntimeError` → stderr `str(exc)`（`the background server did not start; see {log_path}: <日志末 5 行>`），exit 1。成功 exit 0。
3. 普通：`server.make_server(cwd, port)`；`OSError` → stderr `⌐ f"Could not listen on 127.0.0.1:{port} ({exc})."`，exit 1。
   - `--json` → `⌐ json.dumps({"url": url, "version": __version__})` 一行，flush。
   - 否则 stdout 两行：
     ```
     ⌐ f"Freehand {version} is at {url}"
     It answers this machine only, and only someone with this address. Ctrl-C stops it.
     ```
     然后 `webbrowser.open(url)` 除非 `--no-open`。
   - `serve_forever()`；^C 捕获后：中断 hub 里所有 controller、join worker（15s 超时）、`server_close()`，**exit 0**。
> `--json` 与 `--background` 的 JSON 字段不同（前者 `url/version`，后者 `url/version/reused/stale`），不要统一。

### 2.10 `stats`

```
freehand stats [--days D] [--by-model]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `--days` | float | `7` | 1102 |
| `--by-model` | flag | false | 1103 |

**stdout**（953-961）：
```
⌐ f"Token use in the last {days:g} days (Freehand sessions; Codex and Claude Code from their local logs)"
然后逐行 stats.report(by, by_model)（见下）
若 by 为空：Nothing recorded in this period.
```
`stats.report()`（`stats.py:134-150`）表格规范（**Rust 侧最易走样**）：
- 分组键：`by_model` 时 `f"{tool} · {model}"`（中间是 ` · `），否则 `tool`；组按 `input` 降序。
- `width = max(所有组名长度 + [8])`。
- 表头一行：
  ```
  ⌐ f"{'':{width}}  sessions   calls     input  cached    output  est. cost at API prices"
  ```
  即 width 个空格 + 两个空格 + `sessions` + 三空格 + `calls` + 五空格 + `input` + 两空格 + `cached` + 四空格 + `output` + 两空格 + `est. cost at API prices`。
- 数据行：
  ```
  ⌐ f"{name:{width}}  {len(sessions):>8}  {calls:>6}  {input/1e6:>7.2f}M  {cached:>6}  {output/1e6:>7.3f}M  {cost}"
     cached 字段 = 100*cached/input 取 0 位并加 "%"，input 为 0 时 "-"
     cost = f"${cost:,.2f}" + (" + unpriced" 若 unpriced>0)
  ```
  列宽固定：`>8`、`>6`、`>7.2`、`>6`、`>7.3`；金额千分位两位小数。
exit 0。

### 2.11 `doctor`

```
freehand doctor
```
无参数（1105-1106）。零 API 调用。
**stdout**（822-873）：
```
首行：⌐ f"Freehand {version} doctor ({sys.platform}, Python {python_version})"
每项：⌐ f"  {mark} {label:<16} {detail}"
      mark = "✓" if passed is True else "!" if passed is None else "✗"
      注意：label 左对齐 16 宽；passed=False 时整体 ok=False
```
项与 detail（顺序固定）：
1. `git`：存在 → `git --version` 的输出原文（strip 后）；不存在 → passed=None，detail `not found (/undo snapshots disabled)`
2. `shell`：`which("bash") or which("sh")`；无 → `neither bash nor sh found on PATH`
3. `credentials`：`configured` 或 `not configured — run `freehand login` or set an API key`
4. `auth.json` / `web.json`（文件存在才输出）：`⌐ f"mode {oct(mode)}"` + 若 `(mode & 0o077) != 0` 追加 `" (too open; run `chmod 600 {fp}`)"`；passed = 权限是否 0600 级
5. `proxy`：`HTTP(S)_PROXY/ALL_PROXY/NO_PROXY` 有值则 `k=v, k=v`，否则 `none`（passed=True）
6. `tools`：`⌐ f"editor={editor}, clipboard={clip}, node={'yes' if which('node') else 'no'}"`，`editor = VISUAL or EDITOR or "unset"`；`clip` = macOS `osascript`，否则 `which("wl-paste") or which("xclip") or "none"`
7. `disk`：`sizes = {sessions,trace,snapshots,trash,web.log}` 各自字节；
   `parts = "k {size}, k {size}"`（只列非 0）；detail = `⌐ f"{total} ({parts})"` 或 `0 B (empty)`；`total > 1e9` 时 passed=None 并追加 ` — run `freehand gc``
   `_fmt_bytes`（814-819）：`< 1024` 或 GB → 返回 `⌐ f"{n} B"`（整数原样）；否则 `⌐ f"{n:.1f} {unit}"`，unit 依次 `KB/MB/GB`。
**退出码**：`0 if ok else 1`（只有 `✗` 才置错，`!` 不算）。

### 2.12 `gc`

```
freehand gc [--days D] [--dry-run]
```
| 参数 | 类型 | 默认 | 行号 |
|---|---|---|---|
| `--days` | float | `30` | 1108-1109 |
| `--dry-run` | flag | false | 1110 |

清理五类（876-950），顺序固定：`trash/*`（mtime < cutoff）→ `trace/<id>`（会话已不存在，标 `(orphaned)`）→ `sessions/<id>/log/outputs`（meta 或目录 mtime < cutoff）→ `snapshots/<repo>`（`workdir` 文件指向的路径不存在，标 `(missing workdir)`；活跃仓库跑 `git --git-dir=<repo> gc --auto --quiet`，60s 超时，dry-run 不跑）→ `web.log.*` 轮转日志。
**stdout**：
```
每条：⌐ f"  {'would remove' if dry else 'removed'} {label} ({_fmt_bytes(size)})"      # 两空格缩进
有动作：最后一行 ⌐ f"{'Would free' if dry else 'Freed'} {_fmt_bytes(freed)}."
无动作：⌐ f"Nothing to clean (threshold: {days:g} days)."
```
exit 恒 0。

### 2.13 `update`

```
freehand update
```
无参数（1112-1113）。`update_command(prefix=Path(sys.prefix), package_file=Path(freehand.__file__))`（964-973）：
- 安装路径不含 `site-packages` → **源码 checkout**：`None`
- `{prefix}/uv-receipt.toml` 存在 → `["uv","tool","upgrade","freehand-ai"]`
- `{prefix}/pipx_metadata.json` 存在 → `["pipx","upgrade","freehand-ai"]`
- 否则 → `[sys.executable, "-m", "pip", "install", "--upgrade", "--force-reinstall", "git+https://github.com/microsoft/FreeHand"]`

**stdout/退出码**（976-987）：
- checkout：`⌐ f"Freehand {version} runs from a source checkout at {parents[2]}; update it with git pull."`，exit 0
- 可执行不在 PATH 且不是绝对路径：stderr `⌐ f"Freehand was installed with {cmd[0]}, which is not on PATH. Run: {' '.join(cmd)}"`，exit 1
- 正常：`⌐ f"Freehand {version}: {' '.join(cmd)}"` 然后执行子进程，**exit code = 子进程 exit code**。
> Rust 侧无 `sys.prefix`/`__file__` 概念：建议按「二进制所在目录是否有 uv-receipt.toml / pipx_metadata.json」判断，并在无法判断时退化为打印手动指引（需决策）。

### 2.14 `check`

```
freehand check [SERVICE] [--provider P] [--api-base URL] [--api-key-env NAME] [--model M] [--effort E]
```
| 参数 | 类型/取值 | 默认 | 行号 |
|---|---|---|---|
| `service`（位置，可选） | 全部 KEY_SERVICES（**不含 chatgpt**） | 无 | 1115 |
| `--provider` | `openai-responses\|anthropic\|openai-chat\|copilot`，`SUPPRESS` | 无 | — |
| `--api-base` | string，`SUPPRESS` | 无 | 1117 |
| `--api-key-env` | string，`SUPPRESS` | 无 | 1118 |
| `--model` | string | 无（ChatGPT 上退化为 `CHECK_MODEL=gpt-6.1-sol`，再退化到模型列表首项） | 1119 |
| `--effort` | `low\|medium\|high` | `low` | — |

> `--effort` 这里是 **3 档**（与顶层 5 档不同），不要合并。

**行为**（290-393）：用临时目录建 session（`prompt.md` 拷贝、`task.md` = `context_block(work, project=False)` + `CHECK_TASK`、`config.json` 带 `workdir`），跑真 agent（`max_turns=6`），再断言元数据。

**stdout 逐行**，两种开头：
- ChatGPT 路线（`use_chatgpt`：provider=responses、api_base 是默认、有 refresh_token、未覆盖 api_key_env）：
  ```
  ⌐ f"Freehand {version} check: Sign in with ChatGPT as {email or subject}"
  ⌐ f"  {plan_line()}"
    This sends a few small requests on your ChatGPT plan.
    （列模型失败）⌐ f"  ✗ listing models failed: {exc}"   → exit 1
  ⌐ f"  {'✓' if ok else '✗'} {len(slugs)} models available: {', '.join(slugs[:12]) or 'none'}"
  ```
- 其他 provider：
  ```
  ⌐ f"Freehand {version} check: {provider} at {base}"
  ⌐ f"  {'✓'|'✗'} {n} models listed (sample: {', '.join(slugs[:6]) or 'none'})"
  ⌐ f"  · model list skipped ({exc})"      # 例外时的原始行，无 ✓/✗，改用 "·"
  ```
- 无 model 可用 → stderr `Pass --model MODEL (none configured and model list returned none).`，exit 1。
- 共同部分：
  ```
  ⌐ f"  model for the run: {model} (reasoning effort {effort})"
  ⌐ f"  {mark} agent run: status {status} after {model_calls} model calls" + (非 done 时 ⌐ f" — {finish_summary[:600]}")
  ⌐ f"  {mark} streaming: {completed} completed responses, {total} events"
  ⌐ f"  {mark} function tool call (bash) accepted and executed"
  # ChatGPT：
  ⌐ f"  {mark} encrypted reasoning round trip: {detail}"
  ⌐ f"  {mark} developer-role status messages accepted ({n} in the transcript)"
  # 其他：
  ⌐ f"  {mark} multi-turn tool + status round trip accepted ({model_calls} model calls)"
  ⌐ f"  tokens: input {input_tokens:,} (cached {cached_tokens:,}), output {output_tokens:,}"
  All checks passed.       /       Some checks failed.
  ```
  `mark` = `✓`/`✗`（`report()`，299 行；格式为 `⌐ f"  {'✓' if passed else '✗'} {text}"`）。
  `encrypted reasoning round trip` 走 `reasoning_round_trip()`（49-74），失败详情 `no encrypted reasoning item was returned` 或 `failed: {exc}`；成功 `⌐ f"{len(kept)} item(s) returned and accepted on the next request"`。
**退出码**：`0 if ok and rc == 0 else 1`（rc 是 agent 自己的 0/1）。

---

### 2.14b `acp`（0.1.4 新增）

```
freehand acp [--model M] [--effort E] [--provider P] [--api-base URL] [--api-key-env NAME]
```

`acp` 是一个 newline-delimited JSON-RPC 的 ACP v1 agent，走 stdio，供编辑器和其它客户端使用；它不打印人类可读输出。
参数只作为新会话的 overrides（`session_model` / `session_effort` / `provider` / `api_base` / `api_key_env`），
交给 `acp.run(overrides)`。协议细节见 `docs/acp.md` 与 `crates/freehand-cli/src/acp.rs`。

`initialize` 回报 `protocolVersion`、`agentInfo`、`loadSession`/`promptCapabilities`；`mcpServers` 非空返回
`-32602`，且 `mcpCapabilities.http=false`（私有 MCP broker 依赖 `fcntl`/`AF_UNIX`，Windows 上不可用，见
`docs/18` L-24）。会话方法：`session/new`、`session/load`（replay journal）、`session/prompt`、`session/cancel`；
更新事件：`agent_message_chunk`、`agent_thought_chunk`、`tool_call`、`tool_call_update`。

### 2.15 无子命令：交互会话（`run_interactive`, `cli.py:687-710`）

```
freehand [--resume [ID]] [-c] [--fork] [--model M] [--effort E] [--provider P] [--api-base U] [--api-key-env V]
```
- 非 tty：stderr `The interactive session needs a terminal; use `freehand -p "<task>"` for scripts.`，**exit 2**（527-529）。
- `-c` / `--resume`：`pick_session(cwd, wanted, latest)`（504-523）：
  - 有 wanted：在 `sessions_dir()` 下按前缀匹配，0 个 → stderr `⌐ f"No single session matches {wanted!r}."`；多于 1 → stderr `⌐ f"{wanted!r} is ambiguous."`；均返回 None（转去新会话）。
  - 无 wanted 且 `-c`：`for_cwd(cwd)[0]`，无 → stderr `No earlier session in this directory; starting a new one.`
  - 无 wanted 且 `--resume`（交互挑）：`tui.select("Resume a session", ui.session_rows(found), subtitle="Esc starts a new session")`，Esc → None。
- `--fork` 且选中了会话：stderr `⌐ f"Forked {before} into {d.name}."`。
- 新会话且 `session.trust(cwd) is None`：`ask_trust(cwd)`（396-408）用 `tui.select` 问
  `Do you trust the files in this folder?`，两行选项 `Yes, I trust this folder` / `No`，subtitle 为 `{project_key}\n Either way, commands run with your permissions: Freehand has no sandbox. Use a container for code you do not trust.`；
  用户 Esc → 返回 0（什么都不建）。
- `ui.Interactive(d, cwd, first=args.first, overrides).run()` 的返回值即进程退出码。
- 续跑时 bound 覆盖（provider/api_base/api_key_env）→ stderr `Ignored for a resumed session: ...`，其余 override 仅写入 `app.agent.cfg`。

> 交互态整体（prompt_toolkit TUI、slash 命令、`!command`、`/undo` 快照等）不在本文件范围；Rust 侧若只移植 headless + 子命令，交互入口应保留「非 tty → exit 2」这一条以保持脚本兼容。

## 3. 非交互入口（headless / `-p`）

### 3.1 参数与入口

`freehand -p "<task>" [--json] [-c|--resume ID] [--fork] [--model ...] ...`（`cli.py:569-570` → `run_print`, 411-467）。
- `task.strip() == "-"` → `task = sys.stdin.read()`（418-419）。
- strip 后为空 → stderr `No task: give it after -p, or use `-p -` and write it to standard input.`，**exit 2**（420-422）。

### 3.2 会话选择

- `--resume ID`：`session.find(ID)`（唯一前缀）；无匹配 → stderr `⌐ f"No single session matches {resume!r} (see `freehand sessions --all`)."`，**exit 2**。
- `-c` / `--resume`（无 ID）：`session.for_cwd(cwd, interactive_only=False)[0]`；没有 → stderr `No earlier session in this directory; starting a new one.`，然后新建。
- 续跑时会话「绑定」了 provider/api_base/api_key_env：若 overrides 含这三者，stderr 打印
  `⌐ f"Ignored for a resumed session: {flags}."`（`flags` = `--provider, --api-base` 形式，`, ` 连接），其余 override（model、effort）只作用于本次运行。

### 3.3 新会话

```
trusted = session.trust(cwd) is True
若未信任且（有 project_files 或 有项目级 skills）：
    stderr: UNTRUSTED_HEADLESS 一行
d = session.create(cwd, interactive=False, overrides=overrides)
agent = runtime.Agent(d); agent.load_config()
problem = session.credentials_problem(agent.cfg)
若 problem：
    rmtree(session 目录) + rmtree(calltrace.trace_dir(d))
    stderr: problem（多行原样）
    若 --json: stdout ⌐ json.dumps({"type":"result","status":"error","summary":problem})  一行，flush
    return 2
(d / "task.md").write_text(context_block(cwd, project=trusted) + task.strip() + "\n")
rc, summary = ui.run_headless(d, console=stderr-console, json_out=...)
```
`UNTRUSTED_HEADLESS` 原文（`cli.py:43-44`）：
> This folder is not trusted, so its AGENTS.md and project skills are left out. To load them, run `freehand` here once and trust the folder.

`task.md` 内容 = `context_block(...)` + 任务文本 + `\n`；`context_block`（`session.py:1054-1076`）形如
`<context>\n<environment>...</environment>\n<user_instructions path="...">...</user_instructions>\n<skills>\n- name: desc (path)\n</skills>\n<mcp_servers>...</mcp_servers>\n</context>\n\n`。

### 3.4 运行与 `result.md`

`ui.run_headless`（`ui.py:3032-3081`）→ `Agent.run()`（`agent.py:1604-1619`）读 `task.md`、逐轮跑到模型不再调工具，然后 `Agent.finish(status, summary)`（`agent.py:1583-1591`）**写 `⌐ (log_dir)/result.md`，内容固定为**：
```
# {status}

{summary}
```
（即 `f"# {status}\n\n{summary}\n"`，`agent.py:1586`）。`status` 取值集合：`done` / `replied` / `error` / `stopped_usage_limit` / `stopped_max_turns` / `stopped_refusal` / `interrupted` / `running` / `idle`。
> **没有顶层 `result.md`、也没有「把 summary 写进 result.md 再打印」的机制。** `result.md` 只在会话目录的 `log/` 下。

### 3.5 结束时打印什么

`ui.run_headless` 末尾（3071-3081）：
- `--json` 分支：**正向**输出一条 `result` 事件，之后 `return rc, ""`（所以 cli 层不再打印 summary）：
  ```
  ⌐ {"type":"result","status":status,"summary":summary,"session":"<abs path>","model":cfg.model,
     "usage":{"model_calls","tool_calls","input_tokens","cached_tokens","cache_write_tokens","output_tokens","cost_usd"}}
  ```
- 非 json：先 `renderer.gap("done")`，再向 **stderr** 打印一行（dim 样式、`soft_wrap`）：
  ```
  ⌐ f"{status_text(agent)} · {status} · session {session_dir}"
  status_text = f"{model} · {effort} · context {used}/{window} ({pct}%) · session in {kinput}{cached} out {koutput}{cost}"
     cached = ⌐ f" ({100*cached/input:.0f}% cached)"（input 为 0 时无）
     cost   = ⌐ f" · {cost_text}"，cost_text: chatgpt 认证 ⌐ f"≈${cost:.2f}" + （长格式时 " at API prices"）；否则 ⌐ f"${cost:.2f}"
     kfmt 是 K/M 缩写（ui.py 内部）
  ```
  然后 `return rc, str(summary or "")`。
- cli 层（`cli.py:464-467`）：
  ```
  if summary:  print(summary, file=sys.stdout if rc == 0 else sys.stderr)
  ```
  即**最终回答走 stdout（成功）或 stderr（失败）**，紧跟在会话末行之后——注意末行在 stderr、回答在 stdout，两流分离是设计（`x=$(freehand -p ...)` 只拿回答）。
- ^C：`run_headless` 捕获 `KeyboardInterrupt` → 中断 agent、`finish("interrupted", "interrupted by the user")`，**exit 130**（3063-3068）。

### 3.6 headless 的 stderr 活动流（`Renderer`，`ui.py:603+`）

Rust 侧不必像素级复刻 rich 版式，但必须保留以下**语义线**（否则用户看到的节奏完全不同）：
- 线程符号常量（`ui.py:89`）：`DOT="●"`、`PIPE=" │"`、`BRANCH=" ├─ "`、`CLOSE=" ╰─ "`。
- 回复：Markdown 按块渲染，首行 ` ├─ `，续行 ` │  `；块间空行。
- 退理（reasoning）：`⌐ Text(line, style="dim italic")` 前缀 ` │ `；`thinking` 模式 `titles|full|off`，默认 `titles`。
- bash 工具：`$ <command>` 头，输出以 ` │    ` 缩进；结束时打印 exit 状态行（失败 `err` 样式）。
- 结束时 `gap("done")` 打印 ` │` 或空行再收尾。
- 活动行（spinner）：「Thinking / Writing / Running / Retrying in Ns · 原因 / Waiting for <host> to answer」，无字节返回超 5s（`WAIT_NOTE_S`）才切到 Waiting。
- 颜色：主题来自 `settings.theme`（`style.detect`），默认按终端能力降级；**stdout 永不着色**。

### 3.7 `--json` 事件流（`ui.py:2994-3029`）

第一行固定：
```
{"type":"session","schema":1,"id":"<session id>","path":"<abs>","version":"0.1.4","resumed":bool}
```
之后每行一个事件，`ensure_ascii=False`（中文不转义），`flush` 每条：
| type | 字段 |
|---|---|
| `text` | `delta` |
| `reasoning` | `delta` |
| `model_call` | `turn` |
| `tool_start` | `name`, `args` |
| `tool_end` | `name`, `result`（字符串化） |
| `context_edit` | 透传 `transcript_edit` 的字段 |
| `retry` / `transport_fallback` / `compaction_start` / `compaction` / `compaction_failed` | 透传 |
最后 `result`（见 3.5）。`JSON_SCHEMA = 1`，事件含义或字段变化时必须递增。

---

## 4. 环境变量清单

| 名称 | 作用 | 默认 | 出处 |
|---|---|---|---|
| `FREEHAND_HOME` | 所有状态的根（sessions/trace/snapshots/trash/auth.json/config.json/models.json/web.json/web.log） | `~/.freehand` | `auth.py:57`；`session.py:3,309,825` |
| `FREEHAND_SESSION` | 运行时把「当前会话目录」传给子进程（bash 工具环境里也保留） | 运行时默认 `/freehand` | `agent.py:73,1492`；`shellenv.py:12` |
| `FREEHAND_AUTH_BASE` | 登录/刷新用的 OAuth base | `https://auth.openai.com` | `auth.py:61` |
| `FREEHAND_WEB_IDLE_S` | `web --daemon` 空闲退出秒数（测试用） | `600` | `daemon.py:26` |
| `FREEHAND_WEB_BUILD` | 覆盖 build id（测试用） | 由包内文件哈希生成 | `daemon.py:36-37` |
| `FREEHAND_CONNECTION_<CID>_API_KEY` | 连接（connections）自动生成的 key 变量名 | — | `connections.py:171` |
| `OPENAI_API_KEY` | responses provider key | — | `providers` + `KEY_SERVICES` |
| `ANTHROPIC_API_KEY` | anthropic key | — | 同上 |
| `OPENROUTER_API_KEY` / `GEMINI_API_KEY` / `DEEPSEEK_API_KEY` / `MOONSHOT_API_KEY` / `DASHSCOPE_API_KEY` / `ZAI_API_KEY` / `ZHIPU_API_KEY` / `MINIMAX_API_KEY` / `XAI_API_KEY` / `GROQ_API_KEY` / `MISTRAL_API_KEY` | 各 chat provider key | — | `cli.py:25-42` |
| 任意 `NAME`（`--key-env NAME` / `"api_key_env": "NAME"`） | 自定义 key 变量 | — | `cli.py:89-93`、`session.py:280` |
| `SSH_CONNECTION`, `SSH_TTY` | 判定远程机，改登录提示 | — | `cli.py:145` |
| `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` | 仅 `doctor` 展示；HTTP 栈自身也读 | — | `cli.py:861-862` |
| `VISUAL`, `EDITOR` | 仅 `doctor` 展示 | `unset` | `cli.py:864` |
| `SHELL` | 环境块里的 shell 名；`doctor`/`environment()` 用 | `sh` | `session.py:815` |
| `HOME`, `PATH`, `LANG` 等 | 子进程环境；`shellenv.CORE_ENV` 白名单含 `FREEHAND_HOME`,`FREEHAND_SESSION` | — | `shellenv.py:11-13` |
| `DEFAULT_ENV_EXCLUDES` = `*KEY*`,`*SECRET*`,`*TOKEN*` | `shell_environment_policy.ignore_default_excludes=false` 时过滤 | 默认不过滤 | `shellenv.py:13,31-32` |

`auth.Store` 路径：`$FREEHAND_HOME/auth.json`（mode 0600），内含 `{"active": sub, "accounts": {sub: {...}}, "api_keys": {ENV_NAME: key}}`；另有 `host_id`（`urn:uuid:` 形式）、`auth.lock`（`fcntl.flock`）。
`config.json`：`$FREEHAND_HOME/config.json`（`session.settings_path`）。`models.json`：`$FREEHAND_HOME/models.json`。

---

## 5. 各命令依赖的内部接口（Rust 侧切面）

### 5.1 `session`（`session.py`）
| 函数 | 语义 |
|---|---|
| `sessions_dir() -> Path` | `$FREEHAND_HOME/sessions` |
| `settings_path() -> Path` | `$FREEHAND_HOME/config.json` |
| `read_settings() -> dict` | 读 config.json；缺失返回 `{}`；坏文件抛 `SettingsError`（文案见 §1.6） |
| `load_settings() -> dict` | 同上但吞掉 `SettingsError` 返回 `{}` |
| `write_settings(data)` / `save_setting(key, value)` | 加锁、原子写、`sync_connection` |
| `gateway() -> dict \| None` | `settings.gateway`，须含 `api_base` 才算 |
| `gateway_route(model, gw) -> dict` | 依模型名路由到 responses / anthropic / chat |
| `set_default_provider(name, extra) -> list[str]` | 切默认 provider，返回被移除的旧键（用于提示） |
| `credentials_problem(cfg) -> str \| None` | 无凭据时的**人话**原因（多行，见 `session.py:290-297`） |
| `models_cache()` / `refresh_models(token, base, provider)` / `sync_catalog(url)` / `models_stale()` / `context_window(model)` | 模型目录 |
| `new_config(cwd, interactive, overrides)` | 组装新会话 config（默认/优先级见 §1.4） |
| `create(cwd, interactive, overrides, project, worktree, web) -> Path` | 建 `sessions/<YYYYmmdd-HHMMSS>-<6hex>/`，写 `prompt.md`、`config.json`、`session.json` |
| `info(d) -> dict` | `session.json` + `meta.json` → 增 `turns/updated/asked/has_messages/title/path/meta` |
| `all_sessions() -> list` | 有消息或有 turn 的会话，按 `asked` 倒序 |
| `find(prefix) -> Path \| None` | 唯一前缀匹配，否则 None |
| `for_cwd(cwd, interactive_only=True) -> list` | 本目录会话，按 `asked` 倒序 |
| `fork(d) -> Path` | 复制会话（标题加 ` (branch)`） |
| `trash(d)` | 移到 `trash/`（不真删） |
| `set_title(d, title)` / `auto_title(d)` / `clip_title(line, 80)` | 标题 |
| `export_markdown(d, max_output_lines=60) -> str` | `sessions export` 默认格式 |
| `git_root(cwd)` / `project_key(cwd)` | 项目根 / 信任键 |
| `trust(cwd) -> bool \| None` / `set_trust(cwd, bool)` | `settings.projects[key] ∈ {trusted, untrusted}` |
| `project_files(cwd)` / `skill_dirs(cwd, project)` / `skills(cwd, project)` / `front_matter(text)` | 上下文素材 |
| `context_block(cwd, max_chars=40000, project=True) -> str` | 首条消息的 `<context>` 块 |
| `own_command() -> str` | `freehand` 或 `"python" -m freehand` |
| 常量：`SERVICES`、`DEFAULT_MODEL="gpt-6.1-sol"`、`DEFAULT_MODELS`、`USER_SETTINGS`、`PROVIDER_SETTINGS`、`CONTEXT_WINDOWS`、`MODELS_TTL_S` | |

### 5.2 `runtime.auth`
`home()`、`auth_base()`、`Store{path, load, save, host_id, active, has_login, api_keys, set_api_key(name, Option<&str>) -> changed, access_token(force)}`、`login(store, new_account, port, open_browser, notify, timeout=600) -> (acct, first)`、`logout(store) -> bool`（是否确认吊销）、`list_models(token, api_base) -> [{slug, name}]`、`get_json(url, token)`、`AuthError`、常量 `DEFAULT_PORT=1455`、`USAGE_URL`。

### 5.3 `runtime.agent`（cli 只用少数几个）
`Agent(session_dir)`：`start()`、`run() -> i32`、`submit(text, images) -> (status, summary)`、`finish(status, summary)`（写 `log/result.md`）、`interrupted()`、`load_config()`、`meta`、`cfg`、`items`、`log_to_stderr`、`stream_listener`、`observer`、`credentials()`、`_send_once`、`provider.digest`、`_summary_request`（suggestions 用）。另有 `PRICING`、`base_model()`、`cached_pricing()`（stats 用）、`read_stream(resp)`（check 用）、`DEFAULT_CONFIG["api_base"] = "https://api.openai.com/v1"`、`VERSION`。

### 5.4 `ui`
`run_headless(session_dir, *, console, json_out=None, message=None, overrides=None) -> (rc, summary)`、`session_rows(found)`、`Interactive(d, cwd, first, overrides)`、`status_text(agent)`、`Renderer`、`JsonEvents`、`JSON_SCHEMA`。
`run_headless` 里还会 `hooks.attach(agent, session_dir, workdir)`（`ui.py:3251`）。

### 5.5 `hooks`（不是子命令，但两个入口都会挂）
`EVENTS = ("on_session_start","pre_bash","post_bash","post_turn")`；`DEFAULT_TIMEOUT_S=15.0`、`MAX_TIMEOUT_S=120.0`；`configured(event)` 从 `settings.hooks` 读（只认用户 `config.json`）；`run_event(event, payload, cwd, blocking)`：每条 hook 以 `shell=True` 执行，stdin 一行 JSON `{"event": ..., ...payload}`；`blocking`（仅 `pre_bash`）时第一个非零退出把 stderr（否则 stdout）前 1000 字符作为拒绝原因返回给模型；超时返回 `⌐ f"hook timed out after {t:g}s"`；`OSError` 返回 `⌐ f"hook could not run ({exc})"`。`attach()` 挂 `agent.pre_bash_hook` / `post_bash_hook` 并触发 `on_session_start`。
`post_bash` payload：`session, cwd, command, exit_code, duration_s(3 位小数)`；`pre_bash`：`session, cwd, command`。

### 5.6 `usercommands` / `suggestions` / `brand` / `stats`
- `usercommands`：`NAME` 正则 `[a-z0-9][a-z0-9_-]{0,39}`；`BUILTIN` = `init`、`review` 两段固定提示词；`command_dirs(cwd, project)` = `~/.freehand/commands` + `<repo|cwd>/.freehand/commands`；`available(cwd, project, taken)` 合并 builtin/skill/file（file 覆盖 skill 覆盖 builtin，同名后写覆盖）；`expand(cwd, "/name args")` 做 `$ARGUMENTS` 替换或追加。**只被 TUI/web 用**，CLI 子命令不调用。
- `suggestions`：一次后台单次预测（`TIMEOUT_S=15`、`MAX_CONTEXT_CHARS=10000`、最多 8 条 user/assistant 文本各 3000 字符）；状态 `pending/ready/empty/failed/cancelled` 持久化到文件；**只被 TUI/web 用**。
- `brand`：`MARK` 6 行盲文、`ALONG` 色标、`WIDTH=9`、`NAME="Freehand"`、`SLOGAN="Give the model a freehand!"`；`banner(palette, version, lines, drawn=True)` 输出 `Text` 行：`"  " + mark + "   " + beside`，首行 beside 是 `Freehand`（bold）+ `  v0.1.4`（dim）；不能画盲文时退化为 `"  " + ` 纯文本。**只被 TUI 欢迎屏用**，CLI 无引用。
- `stats`：`Totals` 累加器、`estimate(model,inp,cached,written,out)`、`freehand()/codex()/claude_code()` 三来源、`collect(days)`、`report(by, by_model)`（表格见 §2.10）。

### 5.7 其他被 CLI 直接调的模块
`export.export_html(d)`、`calltrace.trace_dir(d)` / `Reader(trace_dir){requests, responses, edits, body(n), check(n)}`、`mcp.servers(settings)` / `describe(spec)` / `open_client(name, spec, timeout)` / `result_text(result)` / `serve_daemon(name, spec)` / `expand(value)` / `McpError`、`daemon.serve(cwd)` / `ensure(cwd)`、`server.make_server(cwd, port)` / `address(httpd, hub)`、`runtime.providers`: `RESPONSES="openai-responses"`、`ANTHROPIC="anthropic"`、`CHAT="openai-chat"`、`get(name)`、`api_key(env)`、`read_stream`、`providers.DEFAULT` 各 `api_base`。

---

## 6. 退出码约定与错误输出格式

| 码 | 含义 | 出处 |
|---|---|---|
| `0` | 成功（含 `sessions rm` 用户答 N 以外的正常路径、`gc`、`doctor` 无 `✗`、`web` ^C 退出） | 各 cmd |
| `1` | 子命令级失败：登录失败/无 key、模型列表失败、会话不匹配（rm/export/trace）、MCP 不存在或调用返回 `isError`、`doctor` 有 `✗`、`update` 工具不在 PATH、`web` 监听失败、`status` 无任何凭据 | 见各节 |
| `2` | 用法/输入错误：argparse 解析错误、`-p` 空任务、`--resume` 找不到、`--provider openai-chat` 缺 api-base/model、`SettingsError`、`mcp add` 参数非法、`mcp call` JSON 非法、`mcp tools/call` 未知 server、无凭据的新 headless 会话、Windows 早退 | `cli.py:1001,1127,1134,1144,422,428,460,687,691,694,714,723,726` |
| `130` | headless 被 ^C 中断 | `ui.py:3068` |
| 子进程原码 | `update` 执行的升级命令 | `cli.py:987` |

**错误输出规则**
- 所有错误走 **stderr**，一行（`credentials_problem` 例外，它天然多行）。
- 不带 `error:` 前缀、不带 `ERROR`、不带颜色；不使用堆栈（`AuthError` / `McpError` / `OSError` 都转成一句话）。
- argparse 自身错误是唯一带 `usage:` + `freehand: error:` 前缀的；Rust 用 clap 默认版式即等价。
- 成功路径的**数据**走 stdout；进度与收尾状态走 stderr。
- Python `!r` 出现的两处（`{id!r}`）：Rust 侧用单引号包裹的 Debug 形式即可（`'abc'`），保持一致更安全。

---

## 7. 200 字摘要

FreeHand 的 CLI 是 argparse 单文件 1362 行：15 个顶层子命令（login/logout/status/models/sessions/trace/skills/mcp/acp/web/stats/doctor/gc/update/check），`mcp` 下再挂 list/add/remove/tools/call 与隐藏 `_daemon`。无子命令时进入交互会话或 `-p` headless；首词可当首条消息。headless 把 `context_block + task` 写入会话 `task.md`，跑完后由 `agent.finish` 写 `<session>/log/result.md`（`# status\n\nsummary\n`），摘要默认打到 stdout（失败转 stderr），收尾状态行打到 stderr，`--json` 时改写为逐行事件 + 末尾 `result`。退出码 0/1/2/130。全部状态在 `$FREEHAND_HOME`（默认 `~/.freehand`）。输出以「两空格缩进的清单行 + 固定列宽表格」为主，无 ANSI 颜色。

## 8. Rust 侧最易走样的 3 点

1. **`result.md` 的位置与内容**：它由 `Agent.finish` 写到 `<session_dir>/log/result.md`，格式 `# {status}\n\n{summary}\n`，**不是** CLI 层的输出文件，也不等于 stdout 内容。移植时若把它当成「`-p` 的产物」写到别处，或用 serde 美化格式写，会同时破坏 `sessions export`、`trace` 与既有会话的可读性。
2. **两条流的分工与 `--json` 的互斥**：headless 的最终回答在 stdout、活动与收尾状态在 stderr，且 `--json` 模式下 summary **不再单独打印**（`run_headless` 返回空串），与「`--json` 仍打印 summary」是最常见的错误简化。同理 `--json` 首行 `session` 事件带 `schema:1`，字段不能少（`path` 是绝对路径、`resumed` 必在）。
3. **argparse 的两个预处理**：`first_message`（首词 → 会话首消息，需按 `VALUE_OPTIONS` 跳过选项值并避开子命令名）与 `mcp add` 的 `--` 预切分（保证 `COMMAND [ARGS...]` 原样落到 `argv`，含 `--flag` 形式）。clap 默认会把 `freehand "fix it"` 当未知子命令、把 `--` 后的 `--flag` 吞掉或报错，必须显式实现 `trailing_var_arg` + 外部首词提取，且保持两者与 `-p` 的互斥报错（exit 2）。另外 `check --effort` 只有 3 档、顶层 `--effort` 有 5 档，别合并。
